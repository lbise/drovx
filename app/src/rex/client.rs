//! drovx's Rex client: one connection to a Rex server, its workspaces (Rex sessions),
//! each workspace's tabs (Rex windows) and the panes (terminal blocks) of the tab on screen.
//! Nothing is created or started on its own: the person makes workspaces and panes.
//!
//! The protocol calls (`session.new_split`, `session.resize_pane`, ...) and the pointer handling
//! follow rex-rune's `src/app` (workspace.rs, splits.rs, panes.rs); the panes are drawn by its
//! terminal pane (`term.rs`). The look is drovx's: the theme's grounds, hairlines and accent.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rex_client::connection::{Command, DEFAULT_TAB_LABEL, HostCommand, HostConnection, HostModel, HumanClose, clipboard};
use rex_client::layout::{self, Divider, Placement};
use rex_client::settings::typography::Typography;
use rex_client::terminal::selection::Phase as SelectionPhase;
use rex_client::terminal_theme::TerminalTheme;
use rune::{Cursor, Cx, El, KeyEvent, Mods, Phase, PointerButton, TextEdit, TextStyle, Tx, Waker, col, el, row, text};
use serde_json::{Value, json};

mod shards;
pub use shards::Arrangement;
use shards::LocalTabs;

use super::keys;
use super::status::{self, Seen, Status};
use super::term::{self, CursorLook, GridLook, Metrics, MouseGesture, Term, TermColors};
use super::theme::{Palette, STILL};
use crate::State;
use crate::keymap;
use crate::theme::Theme;

/// The client's state for the built-in shards (`Client::snapshot`), which `@drovx/app`'s `rex()`
/// reads; the UI thread updates it when it changes.
pub static SNAPSHOT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The workspace list's width, in points, when its shard.json has none.
const SIDEBAR_W: f32 = 220.;
/// Keep the zoom control reachable even when zoomed in on a narrow window.
const LOCAL_MIN_W: f32 = 300.;
/// Space between a pane's edge and its grid.
const PAD: f32 = 8.;

/// Local tabs follow the window across servers; never send their IDs to Rex.
const SETTINGS_ID: &str = "drovx:settings";
const USAGE_ID: &str = "drovx:usage";
const LOCAL: [(&str, &str, &str); 2] = [(SETTINGS_ID, "Settings", "gear-six"), (USAGE_ID, "Usage", "gauge")];

/// A divider being dragged: the split it divides, and its ratio when the drag began and now.
pub struct DividerDrag {
    session: String,
    divider: Divider,
    start: f64,
    pub ratio: f64,
}

pub enum Dialog {
    Shards { pins: bool },
    HostError { target: String, message: String },
    ReturningToWarning,
    Close {
        question: String,
        consequence: &'static str,
        command: HostCommand,
        /// The connection it was asked on, when it must not outlive a reconnect.
        epoch: Option<u64>,
    },
    Rename { session: String, epoch: u64 },
}

/// Rex's session.set_label treats a blank name as a reset, not a rename.
fn workspace_name(input: &str) -> Result<&str, &'static str> {
    let name = input.trim();
    if name.is_empty() {
        Err("Enter a workspace name.")
    } else if name.chars().count() > 128 {
        Err("Use 128 characters or fewer.")
    } else if name.chars().any(char::is_control) {
        Err("Remove control characters from the name.")
    } else {
        Ok(name)
    }
}

/// A close Leo asked for, done at once: Rex ends the programs now. rex-rune's own
/// `HostCommand::Close` asks Rex to hold them a minute for an undo that drovx does not offer,
/// so a closed pane's program (a terminal-browser, say) went on running unseen.
fn close(kind: HumanClose, payload: Value) -> HostCommand {
    HostCommand::Request { method: kind.method().into(), payload }
}

enum Launch {
    Tab,
    Split(bool),
    Restart { block: String, conversation: Option<String>, cwd: Option<String> },
}

pub struct Client {
    pub remote: Option<crate::ssh::Tunnel>,
    x11: Option<HashMap<String, String>>,
    background: bool,
    pending: Option<(String, Option<String>, Launch)>,
    notice: String,
    host: Option<HostConnection>,
    /// The host worker's model as of the last poll.
    pub model: HostModel,
    pub terms: HashMap<String, Term>,
    /// Blocks this client took size ownership of, as rex-rune does for the panes it shows.
    claimed: HashSet<String>,
    /// Set by the wake threads: the model or a terminal has news.
    news: Arc<AtomicBool>,
    waker: Option<Waker>,
    /// The terminals' Kitty graphics as textures; without it their pictures are not drawn.
    images: Option<rune::ImageCache>,
    pub metrics: Metrics,
    theme: Option<TerminalTheme>,
    pub colors: TermColors,
    /// The pane area in window points.
    pub area: [f32; 4],
    pub drag: Option<DividerDrag>,
    pub dialog: Option<Dialog>,
    // Rune can write back to the field after the key that closed the dialog.
    name_edit: TextEdit,
    /// Closing a pane asks first (the settings' `confirm_close`).
    pub confirm_close: bool,
    navigation: u64,
    /// A row selects a tab and then a block. Don't autofocus the tab's previous chat in between.
    awaiting_pane: bool,
    local: LocalTabs,
    /// The window has the system's focus: the tab on screen is seen (Done reads Idle).
    window_focused: bool,
    /// The shard text field that has keyboard focus, if any.
    pub input_focus: Option<String>,
    navigation_focused: bool,
    /// Each tab's agent status, by tab, as of the last poll.
    statuses: HashMap<String, Status>,
    pane_status: HashMap<String, Status>,
    seen: Seen,
    /// The connection's `activity_epoch` the statuses were last read under.
    activity_epoch: u64,
}

/// `#rrggbb` as `0xrrggbb`.
fn hex(h: &str) -> u32 {
    u32::from_str_radix(h.trim_start_matches('#').get(..6).unwrap_or("0"), 16).unwrap_or(0)
}

/// drovx's theme as the terminals' colours: the panels' ground (`canvas`), the theme's text,
/// cursor and 16 ANSI colours.
fn terminal_theme(t: &Theme) -> TerminalTheme {
    TerminalTheme {
        background: Some(hex(&t.hex("canvas"))),
        foreground: Some(hex(&t.hex("text"))),
        cursor: Some(t.cursor.as_deref().map_or_else(|| hex(&t.hex("text")), hex)),
        palette: t.ansi.iter().take(16).enumerate().map(|(i, h)| (i as u8, hex(h))).collect(),
        scheme: Some(if t.dark { "dark" } else { "light" }),
        ..Default::default()
    }
}

impl Client {
    pub fn new() -> Client {
        Client {
            remote: None,
            x11: None,
            background: false,
            pending: None,
            notice: String::new(),
            host: None,
            model: HostModel::default(),
            terms: HashMap::new(),
            claimed: HashSet::new(),
            news: Arc::new(AtomicBool::new(true)),
            waker: None,
            images: None,
            metrics: term::metrics_for(14., &Typography::default()),
            theme: None,
            colors: TermColors::default(),
            area: [0.; 4],
            drag: None,
            dialog: None,
            name_edit: TextEdit::default(),
            confirm_close: true,
            navigation: 0,
            awaiting_pane: false,
            local: LocalTabs::default(),
            window_focused: false,
            input_focus: None,
            navigation_focused: false,
            statuses: Default::default(),
            pane_status: Default::default(),
            seen: Seen::default(),
            activity_epoch: 0,
        }
    }

    pub fn target(&self) -> &str {
        self.remote.as_ref().map_or("", |r| &r.host.target)
    }

    /// Rex block IDs are local to a server. Keep existing local drafts at their old paths.
    pub fn agent_id(&self, block: &str) -> String {
        match &self.remote {
            Some(r) => format!("ssh:{}:{}:{block}", r.host.target, r.host.port),
            None => block.to_owned(),
        }
    }

    /// Local tabs and window focus follow the window; all Rex state stays with its server.
    pub fn switch_to(&mut self, mut next: Client) -> Client {
        self.drag = None;
        // The sidebar diagnostic belongs to the window, not the server that opened it.
        next.dialog = self.dialog.take().filter(|d| matches!(d, Dialog::HostError { .. } | Dialog::ReturningToWarning));
        self.background = true;
        next.background = false;
        next.area = self.area;
        std::mem::swap(&mut self.local, &mut next.local);
        std::mem::swap(&mut self.window_focused, &mut next.window_focused);
        std::mem::swap(&mut self.input_focus, &mut next.input_focus);
        std::mem::swap(&mut self.navigation_focused, &mut next.navigation_focused);
        self.send(HostCommand::Visibility(false));
        next.send(HostCommand::Visibility(true));
        self.invalidate();
        next.invalidate();
        std::mem::replace(self, next)
    }

    pub fn connect(&mut self, waker: Waker) {
        self.background = self.remote.is_some();
        self.images = Some(rune::ImageCache::new(waker.clone()));
        self.waker = Some(waker);
        // Start the remote worker only once SSH has bound its socket. Otherwise the first
        // thing every host shows is ENOENT, and Rex backs off before it can connect.
        if self.remote.is_none() {
            self.attach(rex_client::transport::local_endpoint());
        }
    }

    fn attach(&mut self, endpoint: String) {
        let waker = self.waker.as_ref().unwrap();
        let host = HostConnection::spawn(endpoint, None, None, None, !self.background, self.theme.as_ref().map(TerminalTheme::args));
        host.model.lock().unwrap().background_programs = true;
        let (wake, news, w) = (host.wake.clone(), self.news.clone(), waker.clone());
        std::thread::spawn(move || {
            while wake.recv().is_ok() {
                news.store(true, Ordering::SeqCst);
                w();
            }
        });
        self.host = Some(host);
        self.invalidate();
    }

    /// Follows the text size, the code font and the theme: the grid's cell, the colours drawn
    /// around the frames, and the theme declared to Rex for every block.
    pub fn restyle(&mut self, font_size: f32, t: &Theme) {
        self.metrics = term::metrics_for(font_size, &Typography::default());
        let theme = terminal_theme(t);
        let palette = Palette {
            card: hex(&t.hex("canvas")),
            terminal_selection: hex(&t.hex("raised")),
            accent: hex(&t.hex("accent")),
            on_accent: hex(&t.hex("accent-text")),
        };
        self.colors = TermColors::of(Some(&theme), &palette);
        if self.theme.as_ref() != Some(&theme) {
            self.send(HostCommand::Theme(Some(theme.args())));
            self.theme = Some(theme);
        }
        let cell = self.metrics.cell;
        for t in self.terms.values_mut() {
            t.resize_if_owner(cell);
        }
    }

    fn send(&self, command: HostCommand) {
        if let Some(host) = &self.host {
            let _ = host.commands.try_send(command);
        }
    }

    /// Takes the worker's news: the model, new and gone terminals, their frames. True when
    /// anything shown may have changed.
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Some(update) = self.remote.as_ref().and_then(|r| r.updates.try_recv().ok()) {
            changed = true;
            match update {
                crate::ssh::Update::HostKey(result) => {
                    self.x11 = None;
                    let remote = self.remote.as_mut().unwrap();
                    remote.blocked = true;
                    remote.status = match result {
                        Ok(prompt) => {
                            remote.prompt = Some(prompt);
                            "Unknown SSH host key. Verify it in Settings → Hosts.".into()
                        }
                        Err(e) => e,
                    };
                }
                crate::ssh::Update::Status(status, x11) => {
                    self.x11 = x11;
                    let remote = self.remote.as_mut().unwrap();
                    remote.blocked = false;
                    remote.prompt = None;
                    remote.status = status;
                    if remote.status.is_empty() && self.host.is_none() {
                        let endpoint = remote.endpoint();
                        self.attach(endpoint);
                    }
                }
                crate::ssh::Update::Installed(result) => {
                    let Some((session, block, launch)) = self.pending.take() else { continue };
                    self.notice.clear();
                    match result {
                        Err(e) => self.notice = format!("Cannot install the agent host: {e}"),
                        Ok(path) if !self.background && self.model.connected && self.model.selected.as_ref() == Some(&session) && self.focused() == block => self.launch(launch, path),
                        Ok(_) => self.notice = "Pane changed. Choose New agent again.".into(),
                    }
                }
            }
        }
        if !self.news.swap(false, Ordering::SeqCst) {
            return changed;
        }
        let Some(host) = &self.host else { return true };
        // Drain even when hidden, and never clone clipboard contents into the UI snapshot.
        let Ok((copy, model)) = host.model.lock().map(|mut m| (m.clipboard.take(), m.clone())) else { return false };
        if let Some(copy) = copy
            && self.clipboard_focused()
            && clipboard::accepts(&model, &copy.session, &copy.block)
            && crate::agent::get(&self.agent_id(&copy.block)).is_none()
        {
            tx.copy(copy.text);
        }
        for (block, connection) in &model.terminals {
            let fresh = self.terms.get(block).is_none_or(|t| !Arc::ptr_eq(&t.connection.model, &connection.model));
            if fresh {
                let (wake, news, w) = (connection.wake.clone(), self.news.clone(), self.waker.clone());
                std::thread::spawn(move || {
                    while wake.recv().is_ok() {
                        news.store(true, Ordering::SeqCst);
                        if let Some(w) = &w {
                            w();
                        }
                    }
                });
                self.terms.insert(block.clone(), Term::new(connection.clone()));
            }
        }
        self.terms.retain(|block, _| model.terminals.contains_key(block));
        self.claimed.retain(|block| model.terminals.contains_key(block));
        let cell = self.metrics.cell;
        for t in self.terms.values_mut() {
            t.refresh();
            if let Some(text) = t.take_selected_text() && self.window_focused {
                tx.copy(text);
            }
            t.cache_images(self.images.as_ref());
            t.resize_if_owner(cell);
        }
        // Remote panes advertise themselves by label. Preserve forwards during a reconnect.
        if let Some(remote) = &mut self.remote && model.connected {
            let blocks = model.views.values().flat_map(|v| &v.windows).flat_map(|w| &w.layers).flat_map(|l| &l.blocks);
            let agents = blocks.filter(|b| b.label.as_deref() == Some(crate::agent::LABEL)).filter_map(|b| b.block_id.clone());
            remote.forward(agents.collect());
        }
        if let Some(Dialog::Rename { session, epoch }) = &self.dialog
            && (!model.connected || *epoch != model.connection_epoch || !model.sessions.iter().any(|w| w.session_id == *session))
        {
            self.set_dialog(None);
        }
        self.model = model;
        if !self.background {
            self.claim_visible();
        }
        self.track();
        true
    }

    /// The window gained or lost the system's focus: the tab on screen is seen, or no longer.
    pub fn window_focus(&mut self, focused: bool) {
        if self.window_focused != focused {
            self.window_focused = focused;
            self.invalidate();
        }
    }

    fn clipboard_focused(&self) -> bool {
        self.window_focused && !self.background && !self.local_active() && self.dialog.is_none()
            && self.input_focus.is_none() && !self.navigation_focused
    }

    // Local changes also affect the tab snapshot and which agent statuses count as seen.
    pub fn invalidate(&self) {
        if let Some(host) = &self.host && let Ok(mut model) = host.model.lock() {
            model.set_clipboard_focus(self.clipboard_focused());
        }
        self.news.store(true, Ordering::SeqCst);
        if let Some(w) = &self.waker {
            w();
        }
    }

    pub fn settings_active(&self) -> bool {
        self.local.active.as_deref() == Some(SETTINGS_ID)
    }

    pub fn local_active(&self) -> bool {
        self.local.active.is_some()
    }

    fn show_local(&mut self, id: &'static str) {
        if !self.local.builtins.contains(&id) {
            self.local.builtins.push(id);
        }
        self.local.active = Some(id.into());
        self.invalidate();
    }

    pub fn toggle_settings(&mut self) {
        if self.settings_active() {
            self.close_settings();
        } else {
            self.show_local(SETTINGS_ID);
        }
    }

    pub fn close_settings(&mut self) {
        self.close_local(SETTINGS_ID);
    }

    fn close_local(&mut self, id: &str) {
        self.local.close_shard(id);
        self.local.builtins.retain(|t| *t != id);
        if self.local.active.as_deref() == Some(id) {
            self.local.active = None;
        }
        self.invalidate();
    }

    fn show_rex(&mut self) {
        if self.local.active.take().is_some() {
            self.invalidate();
        }
    }

    pub fn current_tab(&self) -> Option<&str> {
        self.local.active.as_deref().or_else(|| self.model.window()?.window_id.as_deref())
    }

    /// Reads each tab's agent status from what its panes' programs report to Rex (the most
    /// urgent), Done lasting until the tab is seen (`status.rs`).
    fn track(&mut self) {
        let m = &self.model;
        if m.activity_epoch != self.activity_epoch {
            self.activity_epoch = m.activity_epoch;
            self.seen.forget();
        }
        let windows = m.views.values().flat_map(|v| &v.windows);
        let blocks = windows.clone().flat_map(|w| {
            w.layers.iter().flat_map(|l| &l.blocks).filter_map(move |b| {
                let id = b.block_id.as_deref()?;
                let state = m.activity.get(id)?.values().map(|r| r.state).max()?;
                Some((id, w.window_id.as_deref()?, state))
            })
        });
        let on_screen = m.window().filter(|_| !self.background && self.window_focused && !self.local_active()).and_then(|w| w.window_id.as_deref());
        self.pane_status = self.seen.update(blocks, on_screen, m.activity_reading);
        self.statuses = windows.filter_map(|w| {
            let panes = w.layers.iter().flat_map(|l| &l.blocks).filter_map(|b| self.pane_status.get(b.block_id.as_deref()?).copied());
            Some((w.window_id.clone()?, status::rollup(panes)))
        }).collect();
    }

    /// Tab `id`'s agent status (Idle when unknown).
    fn status_of(&self, id: &str) -> Status {
        self.statuses.get(id).copied().unwrap_or_default()
    }

    /// Takes size ownership of the panes on screen, once each, as rex-rune does: only the owner
    /// sizes a block, so the grid fits this window.
    fn claim_visible(&mut self) {
        if self.local_active() {
            return;
        }
        let Some(session) = self.model.selected.clone() else { return };
        let Some(window) = self.model.window() else { return };
        let blocks: Vec<String> = window
            .layers
            .iter()
            .flat_map(|l| &l.blocks)
            .filter_map(|b| b.block_id.clone())
            .filter(|b| !self.claimed.contains(b))
            .collect();
        if blocks.is_empty() {
            return;
        }
        self.claimed.extend(blocks.iter().cloned());
        self.send(HostCommand::Claim { session, blocks });
    }

    /// Every block of every workspace whose layout the client has read, and whether that is all
    /// of them (connected, with workspaces, each one read: Rex-rune reads them all in the
    /// background).
    pub fn blocks(&self) -> (HashSet<String>, bool) {
        let m = &self.model;
        let blocks = m.views.values().flat_map(|v| &v.windows).flat_map(|w| &w.layers).flat_map(|l| &l.blocks).filter_map(|b| b.block_id.clone()).collect();
        let complete = m.connected && !m.sessions.is_empty() && m.sessions.iter().all(|s| m.views.contains_key(&s.session_id));
        (blocks, complete)
    }

    /// The blocks of the tab on screen.
    pub fn shown(&self) -> HashSet<String> {
        self.model.window().filter(|_| !self.local_active()).into_iter().flat_map(|w| &w.layers).flat_map(|l| &l.blocks).filter_map(|b| b.block_id.as_ref().map(|id| self.agent_id(id))).collect()
    }

    pub fn focused(&self) -> Option<String> {
        self.model.focused().filter(|_| !self.local_active()).map(str::to_owned)
    }

    /// A pane visit may publish an intermediate tab. Wait for this visit's result,
    /// then give the keys to the actual selection, including after rejection.
    pub fn composer_target(&mut self) -> Option<String> {
        if self.awaiting_pane && self.model.connected
            && self.model.navigation_result.is_none_or(|(id, _)| id != self.navigation) {
            return None;
        }
        self.awaiting_pane = false;
        self.focused().map(|b| self.agent_id(&b))
    }

    /// A request about the workspace on screen.
    fn request(&self, method: &str, mut payload: Value) {
        let Some(session) = self.model.selected.clone() else { return };
        payload["session_id"] = json!(session);
        self.send(HostCommand::Request { method: method.into(), payload });
    }

    /// A new terminal's layout: the server's default shell, in drovx's theme.
    fn new_terminal(&self) -> Value {
        let mut layout = layout::shell_layout(None, self.theme.as_ref().map(TerminalTheme::args).as_ref());
        if let Some(env) = &self.x11 {
            layout["block"]["options"]["env"] = json!(env);
        }
        layout
    }

    /// A request that makes a terminal, started in the focused pane's folder when there is one.
    fn open_terminal(&mut self, method: &str, mut payload: Value) {
        let Some(session) = self.model.selected.clone() else { return };
        self.show_rex();
        payload["session_id"] = json!(session);
        self.send(match self.focused() {
            Some(block) => HostCommand::NewTerminal { method: method.into(), payload, cwd_from: block },
            None => HostCommand::Request { method: method.into(), payload },
        });
    }

    pub fn new_workspace(&mut self) {
        self.show_rex();
        self.send(HostCommand::CreateSession { label: None, shell: None, env: self.x11.clone() });
    }

    pub fn show(&mut self, session: String, window: Option<String>) {
        self.navigate(session, window, None);
    }

    fn navigate(&mut self, session: String, window: Option<String>, block: Option<String>) {
        self.show_rex();
        // A later visit queues behind a pane request; it doesn't cancel that request.
        self.awaiting_pane |= block.is_some();
        self.navigation += 1;
        self.send(HostCommand::Navigate { id: self.navigation, deadline: Instant::now() + Duration::from_secs(5), session, window, block });
    }

    pub fn new_tab(&mut self) {
        self.open_terminal("session.new_window", json!({"window_label": DEFAULT_TAB_LABEL, "layout": self.new_terminal(), "focus": true}));
    }

    /// An agent pane's layout: the block runs drovx's agent host as drovx installed it on the
    /// machine (`install.rs`), which starts Pi in it (in `cwd`, when given);
    /// the pane shows the chat once the host is up. The block is labelled an agent pane, and
    /// stays when its host ends: the chat says the agent ended, and a host that could not start
    /// leaves what it said.
    fn agent_layout(&self, command: Vec<String>, cwd: Option<&str>) -> Value {
        let mut layout = self.new_terminal();
        layout["block"]["label"] = json!(crate::agent::LABEL);
        layout["block"]["options"]["command"] = json!(command);
        layout["block"]["options"]["exit"] = json!({ "on_completion": false });
        if let Some(dir) = cwd {
            layout::with_cwd(&mut layout, dir);
        }
        layout
    }

    fn new_agent_layout(&self, program: String) -> Value {
        // An older host on the same Rex server ignores the environment variable; a new
        // command-line flag would prevent it from starting.
        let command = match crate::theme::Settings::read().default_model {
            Some(model) => vec!["/usr/bin/env".into(), format!("DROVX_DEFAULT_MODEL={}", json!(model)), program],
            None => vec![program],
        };
        self.agent_layout(command, None)
    }

    fn start_agent(&mut self, launch: Launch) {
        let Some(session) = self.model.selected.clone() else { return };
        if let Some(remote) = &self.remote {
            if self.pending.is_none() && self.model.connected {
                self.pending = Some((session, self.focused(), launch));
                self.notice = "Installing agent host…".into();
                remote.install();
                self.invalidate();
            }
        } else {
            self.launch(launch, crate::install::host_program());
        }
    }

    fn launch(&mut self, launch: Launch, program: String) {
        match launch {
            Launch::Tab => self.open_terminal("session.new_window", json!({"window_label": DEFAULT_TAB_LABEL, "layout": self.new_agent_layout(program), "focus": true})),
            Launch::Split(right) => self.split_layout(right, self.new_agent_layout(program)),
            Launch::Restart { block, conversation, cwd } => self.restart_agent(program, block, conversation, cwd),
        }
    }

    pub fn new_agent(&mut self) {
        self.start_agent(Launch::Tab);
    }

    /// The workspace `block` is in.
    fn session_of(&self, block: &str) -> Option<String> {
        self.model.views.iter().find(|(_, v)| v.windows.iter().flat_map(|w| &w.layers).flat_map(|l| &l.blocks).any(|b| b.block_id.as_deref() == Some(block))).map(|(id, _)| id.clone())
    }

    /// Starts the agent pane of `block` again, whose host is gone: a new agent pane takes its
    /// place, on `conversation` (else a new one) in `cwd` (else the home folder), and the old
    /// pane closes. Rex cannot start a block's program again, so the pane is a new block.
    fn restart_agent(&self, program: String, block: String, conversation: Option<String>, cwd: Option<String>) {
        let Some(session) = self.session_of(&block) else { return };
        let mut command = vec![program];
        if let Some(id) = conversation {
            command.extend(["--session".into(), id]);
        }
        let layout = self.agent_layout(command, cwd.as_deref());
        let split = json!({"session_id": session, "anchor_id": block, "direction": "horizontal", "side": "after", "layout": layout, "focus": true});
        self.send(HostCommand::Request { method: "session.new_split".into(), payload: split });
        self.send(close(HumanClose::Pane, json!({"session_id": session, "block_id": block})));
    }

    /// Splits the focused pane with a terminal, or an agent: `right` beside it, else below it.
    /// With no pane yet, it opens in a new tab.
    pub fn split(&mut self, right: bool, agent: bool) {
        if agent {
            self.start_agent(Launch::Split(right));
        } else {
            self.split_layout(right, self.new_terminal());
        }
    }

    fn split_layout(&mut self, right: bool, layout: Value) {
        let Some(block) = self.focused() else {
            return self.open_terminal("session.new_window", json!({"window_label": DEFAULT_TAB_LABEL, "layout": layout, "focus": true}));
        };
        let direction = if right { "horizontal" } else { "vertical" };
        self.open_terminal("session.new_split", json!({"anchor_id": block, "direction": direction, "side": "after", "layout": layout, "focus": true}));
    }

    /// The workspace's tabs, in the order the top bar shows them.
    fn tab_ids(&self) -> Vec<String> {
        let windows = self.model.view().into_iter().flat_map(|v| &v.windows).filter_map(|w| w.window_id.clone());
        windows.chain(self.local.tabs().map(|(id, ..)| id.to_owned())).collect()
    }

    fn show_tab(&mut self, id: String) {
        if id.starts_with(shards::PREFIX) {
            if self.local.tabs().any(|t| t.0 == id) {
                self.local.active = Some(id);
                self.invalidate();
            }
        } else if let Some(&(local, _, _)) = LOCAL.iter().find(|t| t.0 == id) {
            self.show_local(local);
        } else if let Some(session) = self.model.selected.clone() {
            self.show(session, Some(id));
        }
    }

    /// Shows tab `n` (from 1), if there is one.
    fn go_tab(&mut self, n: u8, tx: &mut Tx) {
        if let Some(id) = self.tab_ids().into_iter().nth(usize::from(n).saturating_sub(1)) {
            tx.blur();
            self.show_tab(id);
        }
    }

    fn step_tab(&mut self, forward: bool, tx: &mut Tx) {
        let ids = self.tab_ids();
        let Some(current) = self.current_tab() else { return };
        let Some(i) = ids.iter().position(|id| id == current) else { return };
        let next = if forward { (i + 1) % ids.len() } else { (i + ids.len() - 1) % ids.len() };
        tx.blur();
        self.show_tab(ids[next].clone());
    }

    pub(crate) fn return_from_warning(&mut self) {
        self.set_dialog(Some(Dialog::ReturningToWarning));
    }

    fn dismiss_dialog(&mut self) {
        if matches!(self.dialog, Some(Dialog::HostError { .. })) {
            self.return_from_warning();
        } else {
            self.set_dialog(None);
        }
    }

    fn set_dialog(&mut self, dialog: Option<Dialog>) {
        self.dialog = dialog;
        self.invalidate();
    }

    /// Closes the pane of `block` (the focused one when `None`), after asking when the settings
    /// say so: its program ends.
    pub fn close_pane(&mut self, block: Option<String>) {
        if block.is_none() && let Some(id) = self.local.active.clone() {
            return self.close_local(&id);
        }
        let (Some(session), Some(block)) = (self.model.selected.clone(), block.or_else(|| self.focused())) else { return };
        let command = close(HumanClose::Pane, json!({"session_id": session, "block_id": block}));
        if self.confirm_close {
            self.set_dialog(Some(Dialog::Close { question: "Close this pane?".into(), consequence: "The program in this pane will stop.", command, epoch: None }));
        } else {
            self.send(command);
        }
    }

    /// Closes tab `window` with every pane in it, after asking when the settings say so.
    pub fn close_tab(&mut self, window: String) {
        if window.starts_with(shards::PREFIX) || LOCAL.iter().any(|t| t.0 == window) {
            return self.close_local(&window);
        }
        let Some(session) = self.model.selected.clone() else { return };
        let command = close(HumanClose::Tab, json!({"session_id": session, "window_id": window}));
        if self.confirm_close {
            self.set_dialog(Some(Dialog::Close { question: "Close this tab?".into(), consequence: "All programs in this tab will stop.", command, epoch: None }));
        } else {
            self.send(command);
        }
    }

    fn ask_rename_workspace(&mut self, session: String) {
        if !self.model.connected {
            return;
        }
        let Some(w) = self.model.sessions.iter().find(|w| w.session_id == session) else { return };
        self.name_edit = TextEdit::new(&w.label);
        self.name_edit.anchor = 0;
        self.name_edit.focused = true;
        self.set_dialog(Some(Dialog::Rename { session, epoch: self.model.connection_epoch }));
    }

    fn accept_dialog(&mut self) {
        if let Some(command) = self.take_dialog_command() {
            self.send(command);
        }
    }

    fn take_dialog_command(&mut self) -> Option<HostCommand> {
        let dialog = self.dialog.take()?;
        let command = match dialog {
            Dialog::Shards { .. } | Dialog::HostError { .. } | Dialog::ReturningToWarning => None,
            Dialog::Close { command, epoch, .. } => epoch.is_none_or(|e| e == self.model.connection_epoch).then_some(command),
            Dialog::Rename { ref session, .. } => {
                let Ok(label) = workspace_name(&self.name_edit.text) else {
                    self.dialog = Some(dialog);
                    return None;
                };
                Some(HostCommand::Request { method: "session.set_label".into(), payload: json!({"session_id": session, "label": label}) })
            }
        };
        self.invalidate();
        command
    }

    pub fn ask_close_workspace(&mut self, session: String) {
        let label = self.model.sessions.iter().find(|s| s.session_id == session).map(|s| s.label.clone()).unwrap_or_default();
        self.set_dialog(Some(Dialog::Close {
            question: if label.is_empty() { "Close this workspace?".into() } else { format!("Close workspace “{label}”?") },
            consequence: "All programs in every tab of this workspace will stop.",
            command: close(HumanClose::Session, json!({"session_id": session})),
            epoch: Some(self.model.connection_epoch),
        }));
    }

    pub fn connection_error(&self) -> Option<&str> {
        if let Some(r) = &self.remote && !r.status.is_empty() {
            return (!matches!(r.status.as_str(), crate::ssh::CONNECTING | crate::ssh::CHECKING_HOST_KEY)).then_some(&r.status);
        }
        (!self.model.connected && self.model.status.starts_with("Disconnected · ")).then_some(&self.model.status)
    }

    /// The host, workspace and tab scope a block ID; a hosted pane can also report as Pi.
    pub fn group(&self, agent: &impl Fn(&str) -> Option<String>) -> Value {
        let m = &self.model;
        let workspaces: Vec<Value> = m
            .sessions
            .iter()
            .map(|w| {
                let tabs = m.views.get(&w.session_id).into_iter().flat_map(|v| &v.windows);
                let status = status::rollup(tabs.clone().filter_map(|t| t.window_id.as_deref()).map(|id| self.status_of(id)));
                let picked = !self.background && m.selected.as_ref() == Some(&w.session_id);
                let mut agents = Vec::new();
                let mut labels = HashMap::new();
                for (i, tab) in tabs.enumerate().filter(|_| m.connected) {
                    let Some(window) = tab.window_id.as_deref() else { continue };
                    for (j, pane) in tab.layers.iter().flat_map(|l| &l.blocks).enumerate() {
                        let Some(id) = pane.block_id.as_deref() else { continue };
                        let title = agent(&self.agent_id(id));
                        let hosted = title.is_some() || pane.label.as_deref() == Some(crate::agent::LABEL);
                        let Some(label) = status::agent_label(m, id, hosted, title, i + 1, j + 1) else { continue };
                        let focused = picked && self.current_tab() == Some(window) && tab.focused_block_id.as_deref() == Some(id);
                        *labels.entry(label.clone()).or_insert(0) += 1;
                        agents.push((i + 1, j + 1, id, window, label, focused));
                    }
                }
                let agents: Vec<_> = agents.into_iter().map(|(tab, pane, id, window, label, focused)| {
                    // Keep the distinguishing part visible even if the shared title is truncated.
                    let label = if labels[&label] > 1 { format!("{tab}.{pane} · {label}") } else { label };
                    json!({ "id": id, "tab": window, "label": label, "picked": focused,
                        "status": self.pane_status.get(id).map(|s| s.name()) })
                }).collect();
                json!({ "id": w.session_id, "label": w.label, "picked": picked, "status": status.name(), "agents": agents })
            })
            .collect();
        let status = self.remote.as_ref().map(|r| r.status.as_str()).filter(|s| !s.is_empty())
            .unwrap_or_else(|| if self.host.is_some() && !m.connected { &m.status } else { &self.notice });
        let mut group = json!({ "target": self.target(), "connected": m.connected, "status": status, "error": self.connection_error(), "workspaces": workspaces });
        if let Some(remote) = &self.remote
            && remote.blocked
        {
            group["blocked"] = true.into();
            group["hostKey"] = json!(remote.prompt);
        }
        group
    }

    /// The foreground server's tabs, with agent titles from their conversations.
    pub fn snapshot(&self, agent: impl Fn(&str) -> Option<String>) -> Value {
        let m = &self.model;
        let current = self.current_tab();
        let mut tabs: Vec<Value> = m
            .view()
            .map(|v| v.windows.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|w| {
                let id = w.window_id.clone()?;
                let mut panes = w.layers.iter().flat_map(|l| &l.blocks).filter(|b| b.block_id.is_some());
                let pane = panes.clone().find(|b| b.block_id == w.focused_block_id).or_else(|| panes.next());
                let block = pane.and_then(|b| b.block_id.as_deref());
                let title = block.and_then(|b| agent(&self.agent_id(b)));
                let (name, icon) = if title.is_some() || pane.and_then(|b| b.label.as_deref()) == Some(crate::agent::LABEL) {
                    ("Agent", "robot")
                } else {
                    terminal_label(block.and_then(|b| m.programs.get(b)).map(String::as_str))
                };
                // Keep explicit names, not Rex's default labels.
                let label = w.label.as_deref().filter(|l| !l.is_empty() && *l != DEFAULT_TAB_LABEL && !l.starts_with("Window ")).unwrap_or(name);
                Some(json!({ "id": id, "label": label, "icon": icon, "title": title, "picked": current == Some(id.as_str()), "status": self.status_of(&id).name() }))
            })
            .collect();
        for (id, label, icon, pinnable) in self.local.tabs() {
            tabs.push(json!({ "id": id, "label": label, "icon": icon, "picked": current == Some(id), "status": "idle", "local": true, "pinnable": pinnable }));
        }
        let mut snapshot = self.group(&agent);
        snapshot["tabs"] = Value::Array(tabs);
        snapshot["sidebar"] = json!(self.local.layout.selected);
        snapshot["sidebarVisible"] = json!(self.local.visible_pin().is_some());
        snapshot
    }

    /// Does what a built-in shard asked.
    pub fn act(&mut self, action: Action) {
        match action {
            Action::ShowWorkspace(id) => self.show(id, None),
            Action::ShowAgent { session, window, block } => self.navigate(session, Some(window), Some(block)),
            Action::HostError { target, message } => self.set_dialog(Some(Dialog::HostError { target, message })),
            Action::ShowTab(id) => self.show_tab(id),
            Action::Shard(action) => self.shard_action(action),
            Action::NewWorkspace => self.new_workspace(),
            Action::NewTab => self.new_tab(),
            Action::RenameWorkspace(id) => self.ask_rename_workspace(id),
            Action::CloseWorkspace(id) => self.ask_close_workspace(id),
            Action::CloseTab(id) => self.close_tab(id),
            Action::RestartAgent { block, conversation, cwd } => {
                let (blocks, _) = self.blocks();
                if let Some(id) = blocks.into_iter().find(|b| self.agent_id(b) == block) {
                    self.start_agent(Launch::Restart { block: id, conversation, cwd });
                }
            }
        }
    }

    /// A key press: the keymap's `action` for it, if any (`keymap.rs`), else the focused pane's.
    pub fn key(&mut self, ev: &KeyEvent, action: Option<keymap::Action>, tx: &mut Tx) -> bool {
        use keymap::Action as A;
        let Some(action) = action else { return self.type_key(ev, tx) };
        match action {
            A::Leader => return false,
            A::Shard(action) => self.shard_action(action),
            A::Settings => self.toggle_settings(),
            A::Usage if self.local.active.as_deref() == Some(USAGE_ID) => self.close_local(USAGE_ID),
            A::Usage => self.show_local(USAGE_ID),
            A::NewAgent => self.new_agent(),
            A::SplitAgentRight => self.split(true, true),
            A::SplitAgentDown => self.split(false, true),
            A::GoTab(n) => self.go_tab(n, tx),
            // The composer's (`Keymap::action` never gives them): the key is the pane's.
            A::ChatSend | A::ChatFollowUp | A::ChatStop | A::ChatRecall | A::ChatModel | A::ChatCycleModel | A::ChatThinking | A::ChatConversations | A::ChatSubagents | A::ChatPrevious | A::ChatNext | A::ChatLatest => return self.type_key(ev, tx),
            A::FocusWorkspaces => tx.focus("workspaces", true),
            A::NewWorkspace => self.new_workspace(),
            A::RenameWorkspace => {
                if let Some(id) = self.model.selected.clone() {
                    self.ask_rename_workspace(id);
                }
            }
            A::NewTab => self.new_tab(),
            A::SplitRight => self.split(true, false),
            A::SplitDown => self.split(false, false),
            A::ClosePane => self.close_pane(None),
            A::Zoom => {
                if let Some(block) = self.focused() {
                    self.request("session.zoom_block", json!({"block_id": block}));
                }
            }
            A::FocusLeft => self.focus("left"),
            A::FocusRight => self.focus("right"),
            A::FocusUp => self.focus("up"),
            A::FocusDown => self.focus("down"),
            A::NextTab => self.step_tab(true, tx),
            A::PreviousTab => self.step_tab(false, tx),
            A::Copy => {
                if let Some(text) = self.focused().and_then(|b| self.terms.get(&b)).and_then(Term::copy_text) {
                    tx.copy(text);
                }
            }
            A::Paste => {
                // Escape can move focus to the shell before the clipboard replies.
                if !crate::navigation_focused(tx) {
                    tx.request_paste();
                }
            }
            A::PageUp | A::PageDown => {
                let cell = self.metrics.cell;
                if let Some(t) = self.focused().and_then(|b| self.terms.get_mut(&b)) {
                    let page = t.visible_rows(cell).saturating_sub(1).max(1) as isize;
                    t.send(Command::Scroll(if action == A::PageUp { -page } else { page }));
                }
            }
        }
        true
    }

    fn focus(&self, direction: &str) {
        if !self.local_active() {
            self.request("session.focus_direction", json!({"direction": direction}));
        }
    }

    fn type_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        // An agent pane's keys are its composer's: one that reaches here gives it the focus.
        if let Some(block) = self.focused().map(|b| self.agent_id(&b)).filter(|b| crate::agent::get(b).is_some()) {
            tx.focus(crate::agent::composer_key(&block), false);
            return true;
        }
        let Some(t) = self.focused().and_then(|b| self.terms.get_mut(&b)) else { return false };
        // The physical key and its unshifted character name keys Rex has no text name for (`!`).
        let Some(payload) = keys::payload(ev, tx.physical_key(), tx.key_base(), keys::Action::Press) else { return false };
        // Sending a key changes nothing on screen until the program's echo arrives (a poll):
        // say so, or Rune redraws for the key and the echo waits behind that frame. Clearing a
        // selection does change the screen.
        if t.selection.is_none() && !t.selecting {
            tx.live_only();
        }
        t.clear_selection();
        t.send(Command::Key(payload));
        true
    }

    pub fn paste(&mut self, text: &str) {
        if self.focused().is_some_and(|b| crate::agent::get(&self.agent_id(&b)).is_some()) {
            return;
        }
        if let Some(t) = self.focused().and_then(|b| self.terms.get_mut(&b)) {
            t.send(Command::Paste(text.to_owned()));
        }
    }

    fn finish_drag(&mut self) {
        if let Some(drag) = self.drag.take() {
            self.send(HostCommand::Request {
                method: "session.resize_pane".into(),
                payload: json!({
                    "session_id": drag.session,
                    "direction": if drag.divider.horizontal { "horizontal" } else { "vertical" },
                    "before_block_id": drag.divider.before,
                    "after_block_id": drag.divider.after,
                    "ratio": drag.ratio,
                }),
            });
        }
    }
}

/// What the built-in shards ask of the client (`@drovx/app`).
#[derive(Clone, Debug)]
pub enum Action {
    ShowWorkspace(String),
    ShowAgent { session: String, window: String, block: String },
    HostError { target: String, message: String },
    ShowTab(String),
    Shard(keymap::ShardAction),
    NewWorkspace,
    RenameWorkspace(String),
    NewTab,
    /// Asks first: every program in it ends.
    CloseWorkspace(String),
    /// A tab and every pane in it (its close button in the top bar); asks first when the
    /// settings say so.
    CloseTab(String),
    /// The agent pane of `block`, whose host is gone, starts again on `conversation` in `cwd`.
    RestartAgent { block: String, conversation: Option<String>, cwd: Option<String> },
}

/// Use the process name, not a shell title or Rex's generated "program - directory".
fn terminal_label(program: Option<&str>) -> (&str, &'static str) {
    let name = program.unwrap_or("Terminal");
    let icon = match name {
        "vim" | "nvim" | "vi" | "helix" | "hx" | "nano" | "emacs" => "file-code",
        "git" | "lazygit" | "tig" => "git-branch",
        "ssh" | "mosh" => "plugs-connected",
        "top" | "htop" | "btop" => "chart-bar",
        "pi" | "claude" | "codex" | "opencode" => "robot",
        "terminal-browser" => "browser",
        _ => "terminal",
    };
    (name, icon)
}

fn small(s: &State) -> TextStyle {
    TextStyle::new((s.settings.font_size * 0.8).round(), 500.)
}

fn body(s: &State, weight: f32) -> TextStyle {
    TextStyle::new(s.settings.font_size, weight)
}

/// The window's Rex part: the workspace list (the built-in `workspaces` shard) beside the tab on
/// screen, which fills the rest (the tabs are in the top bar: [`tabs`]). The panes stay here, in
/// Rust.
pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let c = &s.rex;
    let min_width = if c.local_active() { LOCAL_MIN_W } else { 0. };
    let mut main = row().key("work-area").grow(1.).min_w(min_width).h_full().min_h(0.).clip_soft(0.);
    if c.local.active_shard().is_none() {
        main = main.child(col().key("panes").grow(1.).min_w(240.).h_full().min_h(0.).child(panes(s, cx)));
    }
    main = shards::views(main, s, cx);
    if s.leader && c.dialog.is_none() {
        main = main.child(leader_bar(s));
    }
    row().w_full().h_full().min_h(0.).child(sidebar(s, cx)).child(main)
}

/// Pinned over the whole window: neither the grid size nor the tab layout changes.
pub fn dialog(s: &State, dialog: &Dialog) -> El {
    let t = s.theme();
    let button = |label: &'static str, key: &'static str, ink: &str, hint: &str| {
        row()
            .key(label)
            .role("button")
            .label(label)
            .focusable(true)
            .press_on_return()
            .focus_ring(2., 2., t.c("accent"))
            .cursor(Cursor::Pointer)
            .px(12.).py(8.).gap(8.).items_center().radius(6.)
            .child(text(label).font(body(s, 600.)).color(t.c(ink)))
            .child(text(key).font(small(s)).color(t.c(hint)))
    };
    let error_title;
    let (key, role, title, content, accept) = match dialog {
        Dialog::HostError { target, message } => {
            error_title = format!("Connection failed: {}", if target.is_empty() { "Local" } else { target });
            let details = col().key("diagnostic").w_full().min_h(0.).shrink().scroll(Default::default())
                .child(text(message.clone()).w_full().font(body(s, 400.)).wrap_anywhere().selectable(true));
            let copy = message.clone();
            let action = button("Copy", "Enter", "text", "muted").fill(t.c("surface")).hover(t.c("hover")).autofocus()
                .on_press_tx(move |_: &mut State, tx| crate::copy_text(copy.clone(), None, tx));
            ("host-error", "dialog", error_title.as_str(), details, action)
        }
        // Rune polls after dismissal but restores focus at commit. Keep the dialog's
        // input and clipboard guard until that commit, even if the warning disappeared.
        Dialog::ReturningToWarning => return el().key("warning-return")
            .on_mount(|s: &mut State, _| s.rex.set_dialog(None)),
        Dialog::Shards { pins } => return shards::picker(s, *pins),
        Dialog::Close { question, consequence, .. } => (
            "close-dialog", "alertdialog", question.as_str(),
            text(*consequence).font(body(s, 400.)).color(t.c("muted")).w_full().wrap(),
            button("Close", "Enter", "danger", "danger").fill(t.c("danger-bg")).hover(t.c("danger").alpha(0.24)).autofocus(),
        ),
        Dialog::Rename { .. } => {
            let edit = &s.rex.name_edit;
            let input = rune::text_input(edit, body(s, 400.))
                .key("workspace-name").label("Workspace name").single_line().w_full().autofocus()
                .color(t.c("text")).caret(t.c("accent"), t.c("accent").alpha(0.32))
                .on_edit(|s: &mut State| &mut s.rex.name_edit)
                .on_submit(|s: &mut State, _| s.rex.accept_dialog());
            let mut field = col().w_full().gap(6.).child(
                el().w_full().px(10.).py(8.).radius(6.).fill(t.c("surface"))
                    .border(1., t.c(if edit.focused { "accent" } else { "border" })).child(input),
            );
            let name = workspace_name(&edit.text);
            if let Err(message) = name {
                field = field.child(text(message).font(small(s)).color(t.c("danger")).w_full().wrap());
            }
            let rename = button("Rename", "Enter", "accent-text", "accent-text").fill(t.c("accent"))
                .disabled(name.is_err()).opacity(if name.is_err() { 0.6 } else { 1. });
            ("rename-dialog", "dialog", "Rename workspace", field, rename)
        }
    };
    let (panel, cancel, accept) = match dialog {
        Dialog::HostError { target, .. } => (col().focus_return(format!("warning:{target}")).max_w(560.).shrink().min_h(0.), "Close", accept),
        _ => (col().max_w(400.), "Cancel", accept.on_press(|s: &mut State| s.rex.accept_dialog())),
    };
    let dialog = panel
        .key(key)
        .role(role)
        .label(title.to_owned())
        .modal(false, |s: &mut State| s.rex.dismiss_dialog())
        .w_full().padding(20.).gap(8.)
        .radius(6.).fill(t.c("card")).border(1., t.c("border"))
        .child(text(title.to_owned()).font(body(s, 600.)).color(t.c("text")).w_full().wrap_anywhere().max_lines(3))
        .child(content)
        .child(
            row().w_full().justify_end().gap(8.).mt(12.)
                .child(button(cancel, "Esc", "text", "muted").fill(t.c("surface")).hover(t.c("hover")).on_press(|s: &mut State| s.rex.dismiss_dialog()))
                .child(accept),
        );
    col().pin(Some(0.), Some(0.), Some(0.), Some(0.)).padding(16.).center()
        .fill(rune::Color::BLACK.alpha(0.48)).child(dialog)
}

/// While the leader waits for its key: what each key does, and how to back out. It floats over
/// the bottom of the panes, so their terminals keep their size.
fn leader_bar(s: &State) -> El {
    let t = s.theme();
    let cap = |k: String| el().px(5.).py(1.).radius(4.).fill(t.c("raised")).border(1., t.c("border")).child(text(k).font(small(s).mono()).color(t.c("text")));
    let mut grid = row().w_full().flex_wrap().gap(8.);
    for (keys, label) in s.keymap.leader_menu(|a| match a {
        keymap::Action::Shard(action) => s.rex.shard_available(action),
        _ => true,
    }) {
        let mut item = row().w(LEADER_ITEM_W).gap(4.).items_center();
        for k in keys {
            item = item.child(cap(k));
        }
        grid = grid.child(item.child(text(label).font(small(s)).color(t.c("muted")).ml(4.).grow(1.).min_w(0.).truncate()));
    }
    let leader = s.keymap.label(keymap::Action::Leader).unwrap_or_default();
    col()
        .key("leader-bar")
        .pin(Some(0.), None, Some(0.), Some(0.))
        .px(16.)
        .py(10.)
        .gap(10.)
        .fill(t.c("chrome"))
        .border_sides([1., 0., 0., 0.], t.c("border"))
        .child(
            row()
                .w_full()
                .gap(12.)
                .items_center()
                .child(text("Leader").font(body(s, 600.)).color(t.c("accent")))
                .child(el().grow(1.))
                .child(text(format!("Esc cancels \u{b7} {leader} again sends it to the pane")).font(small(s)).color(t.c("dim"))),
        )
        .child(grid)
}

/// The width of one action in the leader bar.
const LEADER_ITEM_W: f32 = 250.;

/// One boundary for both rows, even when the settings tab needs its minimum width.
pub fn sidebar_width(s: &State, cx: &Cx<State>) -> f32 {
    let width = s.builtin("workspaces").and_then(|sh| sh.manifest.width).unwrap_or(SIDEBAR_W);
    width.min((cx.window_size().0 - LOCAL_MIN_W).max(0.))
}

fn navigation_focus_changed(s: &mut State, _: bool, tx: &mut Tx) {
    s.rex.navigation_focused = crate::navigation_focused(tx);
    s.rex.invalidate();
}

fn sidebar(s: &State, cx: &mut Cx<State>) -> El {
    let t = s.theme();
    let sh = s.builtin("workspaces");
    let bar = col().key("workspaces").on_focus_within_change(navigation_focus_changed)
        .w(sidebar_width(s, cx)).clip_soft(0.).h_full().min_h(0.).fill(t.c("chrome")).border_sides([0., 1., 0., 0.], t.c("border"));
    match sh {
        Some(sh) if sh.failure().is_none() => bar.child(sh.script.view(cx)),
        other => {
            let list = s.rex.model.sessions.iter().map(|w| {
                let id = w.session_id.clone();
                let picked = s.rex.model.selected.as_deref() == Some(id.as_str());
                (w.label.clone(), picked, Action::ShowWorkspace(id))
            });
            bar.child(fallback(s, "Workspaces", other, list.collect()).col())
        }
    }
}

/// The workspace's tabs, in the top bar (`frame.rs`): the `tabs` shard.
pub fn tabs(s: &State, cx: &mut Cx<State>) -> El {
    let bar = row().key("tabs").on_focus_within_change(navigation_focus_changed).grow(1.).min_w(0.).h_full().clip_soft(0.);
    bar.child(match s.builtin("tabs") {
        Some(sh) if sh.failure().is_none() => sh.script.view(cx),
        other => {
            let current = s.rex.current_tab();
            let windows = s.rex.model.view().map(|v| v.windows.as_slice()).unwrap_or_default();
            let list = windows.iter().enumerate().filter_map(|(i, w)| {
                let id = w.window_id.clone()?;
                let label = w.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| format!("Tab {}", i + 1));
                Some((label, current == Some(id.as_str()), Action::ShowTab(id)))
            });
            let local = s.rex.local.tabs().map(|(id, label, ..)| (label.into(), current == Some(id), Action::ShowTab(id.into())));
            fallback(s, "Tabs", other, list.chain(local).collect()).row()
        }
    })
}

/// What stands in for a failed built-in shard: why, and its items as plain words to press, so a
/// broken shard never leaves you without a way to switch. Shortcuts work either way.
struct Fallback(Vec<El>);

impl Fallback {
    fn col(self) -> El {
        col().w_full().grow(1.).min_h(0.).padding(12.).gap(6.).children(self.0)
    }

    fn row(self) -> El {
        row().w_full().px(12.).py(6.).gap(12.).items_center().children(self.0)
    }
}

fn fallback(s: &State, what: &str, sh: Option<&crate::shard::Shard>, items: Vec<(String, bool, Action)>) -> Fallback {
    let t = s.theme();
    let why = sh.and_then(|sh| sh.failure()).unwrap_or_else(|| "not loaded".into());
    let mut out = vec![text(format!("{what} panel failed: {why}")).font(small(s)).color(t.c("danger")).max_w(480.).wrap_anywhere()];
    for (label, picked, action) in items {
        let action = std::cell::RefCell::new(Some(action));
        out.push(
            text(label)
                .font(body(s, if picked { 600. } else { 400. }))
                .color(if picked { t.c("text") } else { t.c("muted") })
                .cursor(Cursor::Pointer)
                .on_press_tx(move |s: &mut State, _: &mut Tx| {
                    if let Some(a) = action.borrow().clone() {
                        s.rex.act(a);
                    }
                }),
        );
    }
    Fallback(out)
}

/// What the pane area says when there is nothing to show.
fn empty(s: &State, line: &str, hint: &str) -> El {
    let t = s.theme();
    col()
        .w_full()
        .h_full()
        .center()
        .gap(6.)
        .child(text(line.to_owned()).font(body(s, 600.)).color(t.c("text")))
        .child(text(hint.to_owned()).font(small(s)).color(t.c("muted")))
}

/// The tab on screen: each pane at its place, a hairline between panes, the focused one outlined
/// in the accent when there are several; dividers drag to resize.
fn panes(s: &State, cx: &mut Cx<State>) -> El {
    let t = s.theme();
    let c = &s.rex;
    let area = el().key("rex-area").grow(1.).w_full().min_h(0.).fill(t.c("canvas")).clip_soft(0.).on_layout(|s: &mut State, r| s.rex.area = r);
    if c.settings_active() {
        return area.child(crate::settings::pane(s, cx));
    }
    if c.local.active.as_deref() == Some(USAGE_ID) {
        return area.child(match s.builtin("usage") {
            Some(sh) if sh.failure().is_none() => col().w_full().h_full().child(sh.script.view(cx)),
            other => empty(s, "Usage could not load", &other.and_then(|sh| sh.failure()).unwrap_or_default()),
        });
    }
    let Some(window) = c.model.window() else {
        let new = match s.keymap.label(keymap::Action::NewWorkspace) {
            Some(keys) => format!("{keys} makes one, with a terminal in it."),
            None => "The + in the workspace list makes one, with a terminal in it.".into(),
        };
        let (line, hint) = match (c.model.connected, c.model.sessions.is_empty()) {
            (false, _) => ("Connecting to Rex…", c.model.status.as_str()),
            (true, true) => ("No workspaces", new.as_str()),
            (true, false) => ("Pick a workspace", ""),
        };
        return area.child(empty(s, line, hint));
    };
    let preview = c.drag.as_ref().map(|d| (d.divider.key(), d.ratio));
    let (placements, dividers) = layout::placements(window, preview.as_ref().map(|(k, r)| (k.as_str(), *r)));
    let [_, _, aw, ah] = c.area;
    let focused = c.focused();
    let several = placements.len() > 1;
    let mut area = area;
    for p in &placements {
        let outlined = several && focused.as_deref() == Some(p.block.as_str());
        area = area.child(match s.agents.get(&c.agent_id(&p.block)) {
            Some(agent) => agent_pane(s, p, aw, ah, outlined, agent, cx),
            None => pane(s, p, aw, ah, outlined),
        });
    }
    for d in &dividers {
        area = area.child(divider(s, d, aw, ah));
    }
    area
}

pub fn focus_agent(s: &State, block: &str, tx: &mut Tx) {
    if s.rex.focused().as_deref() != Some(block) && let Some(term) = s.rex.terms.get(block) {
        let _ = term.connection.commands.focus();
        tx.focus(crate::agent::composer_key(&s.rex.agent_id(block)), false);
    }
}

/// An agent pane: the chat (its shard) in the pane's place; a press in it focuses the pane.
fn agent_pane(s: &State, p: &Placement, aw: f32, ah: f32, outlined: bool, agent: &crate::AgentPane, cx: &mut Cx<State>) -> El {
    let t = s.theme();
    let [x, y, w, h] = p.rect.map(|v| v as f32);
    let block = p.block.clone();
    let mut card = col()
        .key(format!("pane:{}", p.block))
        .absolute(x * aw, y * ah)
        .size(w * aw, h * ah)
        .min_h(0.)
        .clip_soft(0.)
        .fill(t.c("canvas"))
        // Rune targets this press handler even on selectable text. A blur and refocus loses the drag anchor.
        .preserve_focus_on_press(true)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            crate::nodes::finish_picker_click(s, tx);
            focus_agent(s, &block, tx);
        })
        .child(agent.conversation.beside(agent.shard.script.view(cx), s, w * aw, h * ah, cx.env().scale));
    if outlined {
        card = card.outline(1., -1., t.c("accent").alpha(0.7));
    }
    card
}

fn pane(s: &State, p: &Placement, aw: f32, ah: f32, outlined: bool) -> El {
    let t = s.theme();
    let c = &s.rex;
    let [x, y, w, h] = p.rect.map(|v| v as f32);
    let card = el().key(format!("pane:{}", p.block)).absolute(x * aw, y * ah).size(w * aw, h * ah).padding(PAD);
    let Some(term) = c.terms.get(&p.block) else {
        return card.child(empty(s, "Opening…", ""));
    };
    let focused = c.focused().as_deref() == Some(p.block.as_str());
    let look = GridLook { cursor: Some(if focused { CursorLook::Block } else { CursorLook::Hollow }), cursor_force: None, ime: None, colors: c.colors };
    let block = p.block.clone();
    let (b1, b2, b3) = (block.clone(), block.clone(), block.clone());
    let hover_block = block.clone();
    let hovered = s.links.pointer.filter(|_| s.links.ctrl && term.hovered).and_then(|(x, y)| {
        term.link_at(x - term.rect[0], y - term.rect[1], c.metrics.cell)
    });
    let grid = el()
        .w_full()
        .h_full()
        .instant_changes()
        .motion(STILL)
        .cursor(if hovered.is_some() { Cursor::Pointer } else if term.tracking() { Cursor::Default } else { Cursor::Text })
        .on_hover_change(move |s: &mut State, inside, _| {
            if let Some(t) = s.rex.terms.get_mut(&hover_block) {
                t.hovered = inside;
            }
        })
        .on_layout(move |s: &mut State, r| {
            let cell = s.rex.metrics.cell;
            if let Some(t) = s.rex.terms.get_mut(&b1) {
                t.rect = r;
                t.resize_if_owner(cell);
            }
        })
        .on_drag(move |s: &mut State, d: &mut rune::Drag, tx: &mut Tx| pointer(s, &b2, d, tx))
        .on_wheel(move |s: &mut State, e: rune::WheelEvent, _: &mut Tx| {
            let cell = s.rex.metrics.cell;
            let Some(t) = s.rex.terms.get_mut(&b3) else { return false };
            t.scroll -= e.dy / cell.1;
            let lines = t.scroll.trunc();
            t.scroll -= lines;
            if lines != 0. {
                let at = t.cell_at(e.x, e.y, cell);
                t.scroll_wheel(at, lines as i32, e.mods.shift);
            }
            true
        })
        .child(term::grid(&format!("g{block}"), term, &c.metrics, look, hovered.as_ref()));
    let mut card = card.fill(super::theme::rgb(term.body(&c.colors))).child(grid);
    if let Some(link) = hovered {
        card = card.child(crate::links::preview(s, &link.uri));
    }
    if outlined {
        card = card.outline(1., -1., t.c("accent").alpha(0.7));
    }
    // An agent pane whose host never served its socket and has exited: it could not start, and
    // its terminal shows what it said.
    let labelled = c.model.window().into_iter().flat_map(|w| &w.layers).flat_map(|l| &l.blocks).any(|b| b.block_id.as_deref() == Some(p.block.as_str()) && b.label.as_deref() == Some(crate::agent::LABEL));
    if labelled && term.status().status.starts_with("Process exited") {
        let words = "The agent host did not start: what it said is above. Close this pane, and start a new agent once it is fixed.";
        card = card.child(
            el().pin(Some(PAD), None, Some(PAD), Some(PAD)).px(10.).py(6.).radius(4.).fill(t.c("danger-bg")).child(text(words).font(small(s)).color(t.c("danger"))),
        );
    }
    if let Some(notice) = &term.notice {
        card = card.child(el().pin(None, None, Some(PAD), Some(PAD)).px(8.).py(4.).radius(4.).fill(t.c("warning-bg")).child(text(notice.clone()).font(small(s)).color(t.c("warning"))));
    }
    card
}

/// A press, drag and release on a grid: focuses the pane, goes to a program that tracks the
/// mouse (Shift keeps it local), else selects (double click words, triple lines). From
/// rex-rune's `panes.rs`, without copy mode and middle-click paste.
fn pointer(s: &mut State, block: &str, d: &mut rune::Drag, tx: &mut Tx) {
    let cell = s.rex.metrics.cell;
    let focused = s.rex.focused().as_deref() == Some(block);
    let button = match tx.button() {
        PointerButton::Primary => "left",
        PointerButton::Middle => "middle",
        _ => return,
    };
    let Some(t) = s.rex.terms.get_mut(block) else { return };
    let mods: Mods = tx.mods();
    let at = t.cell_at(d.x, d.y, cell);
    if d.phase == Phase::Down {
        if !focused {
            let _ = t.connection.commands.focus();
        }
        // Claim the entire gesture before a mouse-tracking program sees the press.
        t.pressed_link = None;
        if button == "left" && d.press_mods().ctrl && let Some(link) = t.link_at(d.x, d.y, cell) {
            t.pressed_link = Some(link);
            return;
        }
        if t.tracking() && !mods.shift && t.status().live {
            t.clear_selection();
            t.mouse = Some(MouseGesture { button });
            t.send_mouse("press", Some(button), at, mods);
            return;
        }
        t.mouse = None;
    }
    if t.pressed_link.is_some() {
        if d.phase == Phase::Up && let Some(link) = t.pressed_link.take()
            // After leaving the window Rune can deliver Up at the last known cell.
            && !d.cancelled() && s.links.ctrl && tx.is_hovered(&format!("pane:{block}"))
            && t.link_at(d.x, d.y, cell).as_ref() == Some(&link)
        {
            s.links.open(link.uri);
        }
        return;
    }
    if let Some(gesture) = t.mouse {
        match d.phase {
            Phase::Move if t.mouse_cell != Some(at) => t.send_mouse("motion", Some(gesture.button), at, mods),
            Phase::Up => {
                t.mouse = None;
                t.send_mouse("release", Some(gesture.button), at, mods);
            }
            _ => {}
        }
        return;
    }
    if button != "left" || (d.phase != Phase::Down && !t.selecting) {
        return;
    }
    let i = t.index(d.x, d.y, cell);
    let phase = match d.phase {
        Phase::Down => {
            t.begin_selection(i, d.clicks);
            SelectionPhase::Down(d.clicks)
        }
        Phase::Move => {
            t.extend_selection(i);
            SelectionPhase::Move
        }
        Phase::Up => SelectionPhase::Up,
    };
    t.selection_event(phase, d.x, d.y, cell);
    // The worker returns the final text with the release's frame, not the drag preview.
    if d.phase == Phase::Up {
        t.want_selected_text();
    }
}

/// A divider: a hairline, with a wider invisible handle that drags it.
fn divider(s: &State, d: &Divider, aw: f32, ah: f32) -> El {
    let t = s.theme();
    let [x, y, w, h] = d.rect.map(|v| v as f32);
    let r = d.ratio as f32;
    let dragging = s.rex.drag.as_ref().is_some_and(|g| g.divider.key() == d.key());
    let line = if dragging { t.c("accent") } else { t.c("border") };
    let handle = if d.horizontal {
        el().absolute((x + w * r) * aw - 4., y * ah).size(8., h * ah).child(el().pin(Some(3.5), Some(0.), None, Some(0.)).w(1.).fill(line))
    } else {
        el().absolute(x * aw, (y + h * r) * ah - 4.).size(w * aw, 8.).child(el().pin(Some(0.), Some(3.5), Some(0.), None).h(1.).fill(line))
    };
    let divider = d.clone();
    handle
        .key(format!("divider:{}", d.key()))
        .cursor(if d.horizontal { Cursor::ResizeColumn } else { Cursor::ResizeRow })
        .on_drag(move |s: &mut State, g: &mut rune::Drag, tx: &mut Tx| {
            let Some(session) = s.rex.model.selected.clone() else { return };
            if g.phase == Phase::Down || s.rex.drag.is_none() {
                s.rex.drag = Some(DividerDrag { session, divider: divider.clone(), start: divider.ratio, ratio: divider.ratio });
            }
            let [_, _, aw, ah] = s.rex.area;
            if let Some(drag) = &mut s.rex.drag {
                let [_, _, w, h] = drag.divider.rect;
                let moved = if drag.divider.horizontal { g.dx as f64 / (aw as f64 * w) } else { g.dy as f64 / (ah as f64 * h) };
                drag.ratio = (drag.start + moved).clamp(0.1, 0.9);
            }
            tx.instant();
            if g.phase == Phase::Up {
                s.rex.finish_drag();
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_is_scoped_to_the_client_and_preserved_by_agent_layouts() {
        let mut remote = Client::new();
        let local = Client::new();
        remote.x11 = Some(HashMap::from([("DISPLAY".into(), "localhost:11.0".into())]));
        let agent = remote.agent_layout(vec!["/bin/host".into()], Some("/work"));
        assert_eq!(agent["block"]["options"]["env"], json!({"DISPLAY":"localhost:11.0"}));
        assert_eq!(remote.new_terminal()["block"]["options"]["env"], agent["block"]["options"]["env"]);
        assert!(local.new_terminal()["block"]["options"].get("env").is_none());
        remote.x11 = None;
        assert!(remote.agent_layout(vec!["host".into()], None)["block"]["options"].get("env").is_none());
    }

    #[test]
    fn new_agent_commands_follow_the_saved_pin() {
        if !crate::shard_tabs::isolated() { return; }
        let client = Client::new();
        let command = || client.new_agent_layout("/bin/host".into())["block"]["options"]["command"].clone();
        let mut settings = crate::theme::Settings::read();
        settings.default_model = Some(("team/server".into(), "my-model".into()));
        settings.write().unwrap();
        assert_eq!(command(), json!(["/usr/bin/env", r#"DROVX_DEFAULT_MODEL=["team/server","my-model"]"#, "/bin/host"]));
        settings.default_model = None;
        settings.write().unwrap();
        assert_eq!(command(), json!(["/bin/host"]));
    }

    #[test]
    fn rename_targets_the_workspace_that_opened_the_dialog() {
        let mut c = Client::new();
        c.model.connected = true;
        c.model.sessions = serde_json::from_value(json!([{"session_id": "one", "label": "Old"}])).unwrap();
        c.model.selected = Some("one".into());
        c.act(Action::RenameWorkspace("one".into()));
        assert_eq!(c.name_edit.text, "Old");
        assert_eq!((c.name_edit.anchor, c.name_edit.focus), (0, 3));
        c.name_edit.text.clear();
        assert!(c.take_dialog_command().is_none());
        c.model.selected = Some("two".into());
        c.name_edit.text = "  New name  ".into();
        let Some(HostCommand::Request { method, payload }) = c.take_dialog_command() else { panic!("no rename request") };
        assert_eq!(method, "session.set_label");
        assert_eq!(payload, json!({"session_id": "one", "label": "New name"}));
        assert!(c.dialog.is_none());
    }

    #[test]
    fn workspace_names_follow_rex_limits_without_resetting_blank_names() {
        assert_eq!(workspace_name("  build tools  "), Ok("build tools"));
        assert!(workspace_name("  ").is_err());
        assert!(workspace_name("two\nlines").is_err());
        assert!(workspace_name(&"é".repeat(128)).is_ok());
        assert!(workspace_name(&"é".repeat(129)).is_err());
    }

    #[test]
    fn agent_rows_follow_reports_exits_and_reconnects_in_an_inactive_workspace() {
        use rex_client::connection::activity::{BlockEvent, parse_process, StatusRecord};
        let mut c = Client::new();
        let m = &mut c.model;
        m.connected = true;
        m.selected = Some("home".into());
        m.sessions = serde_json::from_value(json!([{"session_id":"dev","label":"Development"}])).unwrap();
        m.views.insert("dev".into(), serde_json::from_value(json!({"revision":1, "windows":[
            {"window_id":"split", "layers":[{"kind":"tiled", "blocks":[
                {"block_id":"a", "label":crate::agent::LABEL}, {"block_id":"b", "label":crate::agent::LABEL}]}]},
            {"window_id":"term", "layers":[{"kind":"tiled", "blocks":[{"block_id":"sh"}, {"block_id":"pi"}, {"block_id":"edit"}]}]}
        ]})).unwrap());
        let report = |state: &str| BlockEvent::StatusChanged { id: String::new(), record: StatusRecord::parse(&json!({"app":"pi", "title":"Reported", "state":state})) };
        m.apply_block_event("dev", "a".into(), report("working"));
        m.apply_block_event("dev", "b".into(), report("blocked"));
        m.programs.extend([("sh".into(), "zsh".into()), ("edit".into(), "nvim".into())]);
        m.apply_block_event("dev", "pi".into(), parse_process(&json!({"foreground":{"name":"pi"}})));
        let workspace = |c: &mut Client| {
            c.track();
            c.snapshot(|id| (id == "a").then(|| "Conversation".into()))["workspaces"][0].take()
        };
        let ws = workspace(&mut c);
        assert_eq!(ws["status"], "needs");
        assert_eq!(ws["agents"], json!([
            {"id":"a", "tab":"split", "label":"Conversation", "picked":false, "status":"working"},
            {"id":"b", "tab":"split", "label":"Reported", "picked":false, "status":"needs"},
            {"id":"pi", "tab":"term", "label":"Pi · 2.2", "picked":false, "status":null}
        ]));
        let same = c.group(&|_| Some("drovx".into()));
        assert_eq!(same["workspaces"][0]["agents"][0]["label"], "1.1 · drovx");
        assert_eq!(same["workspaces"][0]["agents"][1]["label"], "1.2 · drovx");
        c.model.apply_block_event("dev", "pi".into(), report("error"));
        c.model.apply_block_event("dev", "a".into(), report("idle"));
        let ws = workspace(&mut c);
        assert_eq!(ws["agents"][0]["status"], "done");
        assert_eq!(ws["agents"][2]["status"], "error");
        c.model.apply_block_event("dev", "pi".into(), BlockEvent::StatusRemoved { ids: vec![String::new()] });
        c.model.apply_block_event("dev", "pi".into(), parse_process(&json!({"foreground":{"name":"bash"}})));
        assert_eq!(workspace(&mut c)["agents"].as_array().unwrap().len(), 2);
        c.model.connected = false;
        assert_eq!(workspace(&mut c)["agents"], json!([]));
        c.model.connected = true;
        c.model.activity_epoch += 1;
        c.model.apply_block_event("dev", "b".into(), report("done"));
        c.model.apply_block_event("dev", "pi".into(), report("working"));
        let ws = workspace(&mut c);
        assert_eq!(ws["status"], "working");
        assert_eq!(ws["agents"][1]["status"], "idle");
        assert_eq!(ws["agents"].as_array().unwrap().len(), 3);
    }

    fn sidebar_shell() -> (rune::Runtime<State>, flume::Receiver<HostCommand>, flume::Receiver<HostCommand>) {
        use crate::shard_tabs::{settle, window};
        use rex_client::connection::TerminalSender;
        let mut rt = window();
        let (keys, received) = flume::unbounded();
        let (commands, navigation) = flume::unbounded();
        rt.update(|s, _| {
            let host = HostConnection { model: Default::default(), commands, wake: flume::unbounded().1 };
            let mut m = host.model.lock().unwrap();
            m.connected = true;
            m.visible = true;
            m.selected = Some("dev".into());
            m.sessions = serde_json::from_value(json!([{"session_id":"dev","label":"Development"}])).unwrap();
            m.views.insert("dev".into(), serde_json::from_value(json!({
                "revision":1, "windows":[
                    {"window_id":"terminal", "focused_block_id":"shell",
                     "layers":[{"kind":"tiled", "layout":{"block_id":"shell"}, "blocks":[{"block_id":"shell"}]}]},
                    {"window_id":"second", "focused_block_id":"other",
                     "layers":[{"kind":"tiled", "layout":{"block_id":"other"}, "blocks":[{"block_id":"other"}]}]},
                    {"window_id":"agent-tab", "layers":[{"kind":"tiled", "blocks":[{"block_id":"pi"}]}]}
                ]
            })).unwrap());
            m.programs.insert("pi".into(), "pi".into());
            for id in ["shell", "other"] {
                let mut terminal = link_term(600., 400.).connection;
                terminal.commands = TerminalSender::new(keys.clone(), "dev".into(), id.into());
                m.terminals.insert(id.into(), terminal);
            }
            drop(m);
            s.rex.host = Some(host);
            s.settings.hosts = crate::ssh::hosts(&json!([{"target":"lab"}])).unwrap();
            let mut c = Client::new();
            c.background = true;
            let mut tunnel = crate::ssh::Tunnel::stub(s.settings.hosts[0].clone());
            tunnel.status = "connection timed out\n".repeat(120) + "Last line";
            c.remote = Some(tunnel);
            s.background.insert("lab".into(), c);
            s.rex.invalidate();
        });
        settle(&mut rt);
        (rt, received, navigation)
    }

    #[test]
    fn sidebar_and_tab_focus_hold_off_terminal_clipboard_writes_until_return() {
        use crate::shard_tabs::{isolated, leader, press, settle};
        use rune::Key;
        if !isolated() { return; }
        let (mut rt, _, _) = sidebar_shell();
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        rt.window_focus(true);
        settle(&mut rt);
        let model = rt.state.rex.host.as_ref().unwrap().model.clone();
        let accepts = || clipboard::accepts(&model.lock().unwrap(), "dev", "shell");
        let queue = |text: &str| {
            model.lock().unwrap().clipboard = Some(clipboard::ClipboardCopy {
                session: "dev".into(), block: "shell".into(), text: text.into(),
            });
        };
        assert!(accepts());
        leader(&mut rt, "f");
        press(&mut rt, Key::Tab);
        press(&mut rt, Key::Enter);
        rt.click("Copy");
        settle(&mut rt);
        // Every target change stamps the event sequence, even if the gate only opens
        // between the dismissal callback and focus return in a single frame.
        let before = model.lock().unwrap().clipboard_after;
        model.lock().unwrap().received_event.store(before + 1, Ordering::SeqCst);
        press(&mut rt, Key::Escape);
        assert_eq!(model.lock().unwrap().clipboard_after, before, "clipboard reopened during dismissal");
        let diagnostic = clip.text().unwrap();
        assert!(diagnostic.ends_with("Last line"));
        for button in ["warning:lab", "agent-tab"] {
            assert!(rt.elements().iter().any(|e| e.focused && e.key.as_deref() == Some(button)));
            assert!(!accepts());
            // Simulate a write already in flight, bypassing the worker's focus check.
            queue("wrong");
            rt.state.rex.news.store(true, Ordering::SeqCst);
            settle(&mut rt);
            assert!(model.lock().unwrap().clipboard.is_none());
            assert_eq!(clip.text().unwrap().as_str(), diagnostic.as_str());
            // A late copy queued without a wake must not replay when the pane regains focus.
            queue("stale");
            press(&mut rt, Key::Escape);
            assert!(accepts());
            assert!(model.lock().unwrap().clipboard.is_none());
            assert_eq!(clip.text().unwrap().as_str(), diagnostic.as_str());
            if button == "warning:lab" {
                leader(&mut rt, "f");
                rt.key(KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } });
                settle(&mut rt);
            }
        }
        queue("fresh");
        rt.state.rex.news.store(true, Ordering::SeqCst);
        settle(&mut rt);
        assert_eq!(clip.text().unwrap().as_str(), "fresh");
    }

    #[test]
    fn sidebar_foreground_removal_keeps_copy_and_warning_enter_out_of_local_shell() {
        use crate::shard_tabs::{isolated, leader, press, settle};
        use rune::Key;
        if !isolated() { return; }
        #[derive(Clone, Copy, Debug)]
        enum Removal { Disconnect, Apply, Reload, RecoverAndReload }
        use Removal::*;
        for (reopen, removal) in [(false, Disconnect), (false, Reload), (false, RecoverAndReload),
            (true, Apply), (true, Disconnect), (true, Reload), (true, RecoverAndReload)] {
            let (mut rt, received, _) = sidebar_shell();
            let clip = rune::clipboard::memory();
            rt.use_clipboard(&clip);
            rt.window_focus(true);
            settle(&mut rt);
            let model = rt.state.rex.host.as_ref().unwrap().model.clone();
            let accepts = || clipboard::accepts(&model.lock().unwrap(), "dev", "shell");
            assert!(accepts());
            if reopen {
                // No agent rows to rescue focus when the only warning disappears.
                model.lock().unwrap().programs.clear();
                rt.state.rex.invalidate();
                press(&mut rt, Key::Text("x".into()));
            }
            rt.update(|s, _| assert!(s.activate("lab")));
            settle(&mut rt);
            leader(&mut rt, "f");
            if !reopen { press(&mut rt, Key::Tab); }
            press(&mut rt, Key::Enter);
            assert!(rt.elements().iter().any(|e| e.focused && e.key.as_deref() == Some("Copy")));
            if reopen {
                press(&mut rt, Key::Escape);
                assert!(rt.state.rex.dialog.is_none());
                let buttons: Vec<_> = rt.elements().into_iter().filter(|e| e.focusable).map(|e| (e.key, e.focused)).collect();
                assert_eq!(buttons, [(Some("warning:lab".into()), true)]);
            }
            assert!(!accepts());
            rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
            if matches!(removal, RecoverAndReload) {
                rt.state.rex.remote.as_mut().unwrap().status.clear();
                rt.state.rex.model.connected = true;
                rt.state.rex.invalidate();
            }
            match removal {
                Disconnect => rt.state.connection("lab", false),
                Apply => crate::request(crate::Request::Apply),
                Reload | RecoverAndReload => {
                    // The same poll reloads the isolated settings, which omit lab.
                    rt.state.seen = 1;
                    rt.state.found.lock().unwrap().1 = 2;
                }
            }
            settle(&mut rt);
            assert_eq!(rt.state.rex.target(), "");
            assert!(rt.presented("host-error").is_none() && rt.presented("warning:lab").is_none());
            let enters = || received.try_iter().filter(|cmd| matches!(cmd,
                HostCommand::Terminal { block, command: Command::Key(k), .. } if block == "shell" && k["key"] == "enter"
            )).count();
            assert_eq!(enters(), 0, "Enter reached local shell: reopen={reopen}, removal={removal:?}");
            assert!(accepts());
            press(&mut rt, Key::Enter);
            assert_eq!(enters(), 1);
            model.lock().unwrap().clipboard = Some(clipboard::ClipboardCopy {
                session: "dev".into(), block: "shell".into(), text: "fresh".into(),
            });
            rt.state.rex.news.store(true, Ordering::SeqCst);
            settle(&mut rt);
            assert_eq!(clip.text().unwrap().as_str(), "fresh");
        }
    }

    #[test]
    fn sidebar_keyboard_from_a_shell_pages_the_whole_error_and_returns_focus() {
        use crate::shard_tabs::{isolated, leader, press, settle};
        use rune::Key;
        if !isolated() { return; }
        let (mut rt, received, navigation) = sidebar_shell();
        let input = || received.try_iter().filter_map(|cmd| match cmd {
            HostCommand::Terminal { block, command: Command::Key(k), .. } => Some(json!([block, k["key"]])),
            HostCommand::Terminal { block, command: Command::Paste(_), .. } => Some(json!([block, "paste"])),
            _ => None,
        }).collect::<Vec<_>>();
        let ctrl = |c| KeyEvent { key: Key::Command(c), mods: Mods { ctrl: true, ..Mods::default() } };
        let paste = || KeyEvent { key: Key::Command('v'), mods: Mods { ctrl: true, shift: true, ..Mods::default() } };
        let clipboard = rune::clipboard::memory();
        clipboard.set_text("test paste");
        rt.use_clipboard(&clipboard);
        press(&mut rt, Key::Tab);
        assert_eq!(input(), [json!(["shell", "tab"])]);
        let focused = |rt: &rune::Runtime<State>, key| rt.elements().iter().any(|e| e.focused && e.key.as_deref() == Some(key));
        leader(&mut rt, "f");
        assert!(focused(&rt, "agent::pi"));
        press(&mut rt, Key::Tab);
        assert!(focused(&rt, "warning:lab"));
        press(&mut rt, Key::Enter);
        assert_eq!(rt.scroll_at_bottom("diagnostic"), Some(false));
        for _ in 0..10 {
            press(&mut rt, Key::PageDown);
            if rt.scroll_at_bottom("diagnostic") == Some(true) { break; }
        }
        assert_eq!(rt.scroll_at_bottom("diagnostic"), Some(true));
        press(&mut rt, Key::PageUp);
        assert_eq!(rt.scroll_at_bottom("diagnostic"), Some(false));
        press(&mut rt, Key::Escape);
        assert!(rt.presented("host-error").is_none());
        assert!(focused(&rt, "warning:lab"));
        press(&mut rt, Key::Text("x".into()));
        rt.key(ctrl('c'));
        rt.key(ctrl(' '));
        rt.key(ctrl(' '));
        rt.paste("text");
        settle(&mut rt);
        assert!(focused(&rt, "warning:lab"));
        assert_eq!(input(), Vec::<Value>::new());
        // Queue Escape before Rune delivers any clipboard reply to the next frame.
        rt.key(paste());
        press(&mut rt, Key::Escape);
        assert!(!focused(&rt, "warning:lab"));
        assert!(input().is_empty(), "a paste started on the warning reached the shell");
        rt.key(paste());
        press(&mut rt, Key::Tab);
        assert_eq!(input(), [json!(["shell", "tab"]), json!(["shell", "paste"])]);

        // Switch while the warning owns focus. Only the worker's response changes the model.
        leader(&mut rt, "f");
        press(&mut rt, Key::Tab);
        assert!(focused(&rt, "warning:lab"));
        rt.key(ctrl('9'));
        press(&mut rt, Key::Text("x".into()));
        assert!(focused(&rt, "warning:lab"), "a missing tab must not take focus");
        assert!(input().is_empty());
        rt.key(ctrl('2'));
        settle(&mut rt);
        let window = navigation.try_iter().find_map(|cmd| match cmd {
            HostCommand::Navigate { session, window, .. } if session == "dev" => window,
            _ => None,
        }).unwrap();
        assert_eq!(window, "second");
        rt.update(|s, _| {
            let mut m = s.rex.host.as_ref().unwrap().model.lock().unwrap();
            m.views.get_mut("dev").unwrap().active_window_id = Some(window);
            drop(m);
            s.rex.invalidate();
        });
        settle(&mut rt);
        assert!(!focused(&rt, "warning:lab"));
        for key in [Key::Text("l".into()), Key::Text("s".into()), Key::Enter, Key::Tab] { press(&mut rt, key); }
        assert_eq!(input(), ["key_l", "key_s", "enter", "tab"].map(|key| json!(["other", key])));
        assert!(rt.presented("host-error").is_none());

        // Shift+Tab from the first sidebar row reaches the header's last tab.
        leader(&mut rt, "f");
        rt.key(KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } });
        settle(&mut rt);
        assert!(focused(&rt, "agent-tab"));
        press(&mut rt, Key::Text("x".into()));
        rt.key(ctrl('c'));
        rt.update(|s, _| s.keymap = keymap::Keymap::build(&json!({"pane.paste":"leader+y"})));
        rt.key(ctrl(' '));
        rt.key(KeyEvent { key: Key::Text("y".into()), mods: Mods::default() });
        press(&mut rt, Key::Escape);
        assert!(!focused(&rt, "agent-tab"));
        press(&mut rt, Key::Enter);
        assert_eq!(input(), [json!(["other", "enter"])]);
        leader(&mut rt, "y");
        assert_eq!(input(), [json!(["other", "paste"])]);
        for shortcut in ["p", "n"] {
            leader(&mut rt, "f");
            leader(&mut rt, shortcut);
            assert!(!focused(&rt, "agent::pi"));
        }
        leader(&mut rt, "f");
        press(&mut rt, Key::Tab);
        press(&mut rt, Key::Enter);
        assert!(rt.presented("host-error").is_some());
        assert!(focused(&rt, "Copy"));
        // Remove the host after Enter on Copy is queued, before the frame routes it.
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        rt.state.connection("lab", false);
        rt.state.settings.hosts.clear();
        settle(&mut rt);
        assert!(rt.presented("host-error").is_none() && rt.presented("warning:lab").is_none());
        assert!(input().is_empty(), "removing the warning sent Enter to the shell");
        press(&mut rt, Key::Enter);
        assert_eq!(input(), [json!(["other", "enter"])]);
    }

    #[test]
    fn sidebar_status_changes_keep_scrolled_tabs_still_until_navigation() {
        use crate::shard_tabs::{isolated, settle, window_at};
        use rex_client::connection::activity::{BlockEvent, StatusRecord};
        if !isolated() { return; }
        let mut rt = window_at((760., 550.));
        let report = |state: &str| BlockEvent::StatusChanged { id: String::new(), record: StatusRecord::parse(&json!({"app":"pi", "title":"drovx", "state":state})) };
        rt.update(|s, _| {
            let m = &mut s.rex.model;
            m.connected = true;
            m.selected = Some("dev".into());
            m.sessions = serde_json::from_value(json!([{"session_id":"dev","label":"Development"}])).unwrap();
            m.views.insert("dev".into(), serde_json::from_value(json!({"revision":1, "active_window_id":"one", "windows":[
                {"window_id":"one"}, {"window_id":"two"}, {"window_id":"three"}, {"window_id":"four"},
                {"window_id":"five", "layers":[{"kind":"tiled", "blocks":[
                    {"block_id":"a", "label":crate::agent::LABEL}, {"block_id":"b", "label":crate::agent::LABEL}]}]}
            ]})).unwrap());
            m.apply_block_event("dev", "a".into(), report("working"));
            m.apply_block_event("dev", "b".into(), report("blocked"));
            s.rex.track();
            s.rex.invalidate();
        });
        settle(&mut rt);
        let first = rt.presented("one").unwrap().0;
        rt.update(|_, tx| tx.scroll_into_view_in("tabs", "five"));
        settle(&mut rt);
        let close = |rt: &rune::Runtime<State>| rt.elements().iter().filter(|e| e.key.as_deref() == Some("close") && e.rect[1] < 34.)
            .map(|e| e.rect).max_by(|a, b| a[0].total_cmp(&b[0])).unwrap();
        let before = close(&rt);
        assert!(rt.presented("one").unwrap().0[0] < first[0]);
        rt.update(|s, _| {
            s.rex.model.apply_block_event("dev", "a".into(), report("blocked"));
            s.rex.track();
            s.rex.invalidate();
        });
        settle(&mut rt);
        assert_eq!(close(&rt), before);
        for name in ["5.1 · drovx · Needs you", "5.2 · drovx · Needs you"] {
            assert!(rt.elements().iter().any(|e| e.label.as_deref() == Some(name)), "{name}");
        }
        rt.update(|s, _| {
            s.rex.model.views.get_mut("dev").unwrap().active_window_id = Some("two".into());
            s.rex.invalidate();
        });
        settle(&mut rt);
        assert!(rt.presented("two").unwrap().0[0] >= first[0]);
    }

    #[test]
    fn sidebar_routes_to_the_remote_split_and_clears_a_recovered_warning() {
        use crate::shard_tabs::{isolated, settle, window};
        if !isolated() { return; }
        let mut rt = window();
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        let (commands, received) = flume::unbounded();
        rt.update(|s, _| {
            s.settings.hosts = crate::ssh::hosts(&json!([{"target":"lab"}])).unwrap();
            let mut c = Client::new();
            c.background = true;
            c.remote = Some(crate::ssh::Tunnel::stub(s.settings.hosts[0].clone()));
            for status in [crate::ssh::CONNECTING, crate::ssh::CHECKING_HOST_KEY] {
                c.remote.as_mut().unwrap().status = status.into();
                assert!(c.connection_error().is_none());
            }
            c.remote.as_mut().unwrap().status = "ssh: lab timed out\nRetrying…".into();
            c.host = Some(HostConnection { model: Default::default(), commands, wake: flume::unbounded().1 });
            s.background.insert("lab".into(), c);
        });
        settle(&mut rt);
        let rect = |key: &str| rt.presented(key).unwrap().0;
        assert_eq!(rect("brand")[2], rect("workspaces")[2]);
        assert_eq!(rect("tabs")[0], rect("work-area")[0]);
        rt.click("warning:lab");
        settle(&mut rt);
        assert!(rt.presented("host-error").is_some());
        rt.update(|s, _| {
            let c = s.background.get_mut("lab").unwrap();
            c.remote.as_mut().unwrap().status = "SSH disconnected. Retrying…".into();
            c.invalidate();
        });
        settle(&mut rt);
        assert!(rt.presented("host-error").is_some());
        rt.click("Copy");
        settle(&mut rt);
        assert_eq!(clip.text().unwrap().as_str(), "ssh: lab timed out\nRetrying…");
        rt.update(|s, _| {
            let c = s.background.get_mut("lab").unwrap();
            c.remote.as_mut().unwrap().status.clear();
            let mut m = c.host.as_ref().unwrap().model.lock().unwrap();
            m.connected = true;
            m.selected = Some("other".into());
            m.sessions = serde_json::from_value(json!([{"session_id":"dev","label":"Development"}])).unwrap();
            m.views.insert("dev".into(), serde_json::from_value(json!({"revision":1, "windows":[
                {"window_id":"split", "focused_block_id":"first", "layers":[{"kind":"tiled", "blocks":[
                    {"block_id":"first"}, {"block_id":"second"}]}]}
            ]})).unwrap());
            m.programs.insert("second".into(), "pi".into());
            drop(m);
            c.invalidate();
        });
        settle(&mut rt);
        assert!(rt.presented("host-error").is_none());
        assert!(rt.presented("warning:lab").is_none());
        rt.click("agent:lab:second");
        settle(&mut rt);
        assert_eq!(rt.state.rex.target(), "lab");
        assert!(matches!(received.try_recv(), Ok(HostCommand::Visibility(true))));
        let HostCommand::Navigate { session, window, block, .. } = received.try_recv().unwrap() else { panic!("missing navigation") };
        assert_eq!((session.as_str(), window.as_deref(), block.as_deref()), ("dev", Some("split"), Some("second")));
        assert!(!received.try_iter().any(|cmd| matches!(cmd, HostCommand::Request { method, .. } if method == "session.focus_block")));
    }

    #[test]
    fn tabs_follow_the_focused_program_but_keep_custom_names() {
        let mut c = Client::new();
        c.model.selected = Some("session".into());
        c.model.views.insert("session".into(), serde_json::from_value(json!({
            "revision": 1,
            "windows": [
                {"window_id": "one", "label": "Shell", "focused_block_id": "editor",
                 "layers": [{"kind": "tiled", "blocks": [{"block_id": "shell"}, {"block_id": "editor"}]}]},
                {"window_id": "two", "label": "Window 12345678", "layers": [{"kind": "tiled", "blocks": [{"block_id": "agent"}]}]},
                {"window_id": "three", "label": "Build", "layers": [{"kind": "tiled", "blocks": [{"block_id": "shell"}]}]}
            ]
        })).unwrap());
        c.model.programs.insert("editor".into(), "nvim".into());
        c.model.programs.insert("shell".into(), "zsh".into());
        let snapshot = c.snapshot(|b| (b == "agent").then(|| "Chat".into()));
        let tabs = &snapshot["tabs"];
        assert_eq!(tabs[0]["label"], "nvim");
        assert_eq!(tabs[0]["icon"], "file-code");
        assert_eq!(tabs[1]["label"], "Agent");
        assert_eq!(tabs[1]["icon"], "robot");
        assert_eq!(tabs[2]["label"], "Build");
        assert_eq!(tabs[2]["icon"], "terminal");
    }

    fn link_term(width: f32, height: f32) -> Term {
        use rex_client::connection::{Connection, TerminalSender};
        let mut term = Term::new(Connection {
            model: Default::default(),
            commands: TerminalSender::new(flume::unbounded().0, "session".into(), "test".into()),
            wake: flume::unbounded().1,
        });
        term.rect = [0., 0., width, height];
        term
    }

    #[test]
    fn terminal_never_opens_the_visible_prefix_of_a_wrapped_host() {
        use ghostty_vt::terminal::ScrollViewport;
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions { cols: 19, rows: 2, max_scrollback: 100 }).unwrap();
        vt.vt_write(b"above\r\nhttps://example.com.au/path");
        let mut renderer = rex_client::terminal::Renderer::new().unwrap();
        let mut term = link_term(190., 40.);
        vt.scroll_viewport(ScrollViewport::Top);
        term.frame = Some(Arc::new(renderer.frame(&vt).unwrap()));
        assert!(term.link_at(5., 25., (10., 20.)).is_none());
        vt.scroll_viewport(ScrollViewport::Bottom);
        term.frame = Some(Arc::new(renderer.frame(&vt).unwrap()));
        assert_eq!(term.link_at(5., 5., (10., 20.)).unwrap().uri, "https://example.com.au/path");
    }

    #[test]
    fn wide_glyphs_do_not_split_a_wrapped_host() {
        let mut term = link_term(220., 40.);
        for cols in [21, 22] {
            let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions { cols, rows: 2, ..Default::default() }).unwrap();
            vt.vt_write("https://example.com.中国/path".as_bytes());
            term.frame = Some(Arc::new(rex_client::terminal::Renderer::new().unwrap().frame(&vt).unwrap()));
            for (x, y) in [(5., 5.), (5., 25.), (15., 25.)] {
                assert_eq!(term.link_at(x, y, (10., 20.)).unwrap().uri, "https://example.com.xn--fiqs8s/path");
            }
        }
    }

    #[test]
    fn terminal_separates_origins_and_never_borrows_an_osc_label() {
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions { cols: 60, rows: 5, ..Default::default() }).unwrap();
        vt.vt_write(b"ALLOWED_ORIGINS=https://one.example,https://two.example\r\n\
            /tmp/\x1b]8;;file:///tmp/x\x1b\\https://x.io\x1b]8;;\x1b\\/doc\r\n\
            https://good.example/\x1b]8;;https://label.example\x1b\\end\x1b]8;;\x1b\\\r\n\
            https://a.example,file:///tmp/report\r\n\
            ASPNETCORE_URLS=https://localhost:5001;http://localhost:5000");
        let mut term = link_term(600., 100.);
        term.frame = Some(Arc::new(rex_client::terminal::Renderer::new().unwrap().frame(&vt).unwrap()));
        let hit = |col: u16, row: u16| term.link_at(f32::from(col) * 10., f32::from(row) * 20., (10., 20.)).map(|l| l.uri);
        assert_eq!(hit(17, 0).as_deref(), Some("https://one.example/"));
        assert_eq!(hit(35, 0), None);
        assert_eq!(hit(38, 0).as_deref(), Some("https://two.example/"));
        assert_eq!(hit(19, 1), None);
        assert_eq!(hit(1, 2), None);
        assert_eq!(hit(22, 2).as_deref(), Some("https://label.example/"));
        assert_eq!(hit(5, 3).as_deref(), Some("https://a.example/"));
        assert_eq!(hit(30, 3), None);
        assert_eq!(hit(20, 4).as_deref(), Some("https://localhost:5001/"));
        assert_eq!(hit(45, 4).as_deref(), Some("http://localhost:5000/"));
    }

    #[test]
    fn ctrl_click_in_a_terminal_preempts_mouse_tracking() {
        use rex_client::connection::{Connection, Model, TerminalSender};
        if !crate::shard_tabs::isolated() { return; }
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions { cols: 24, rows: 16, ..Default::default() }).unwrap();
        vt.vt_write(b"see https://example.org/long-path\r\n\
            \x1b]8;;http://site.example/doc\x1b\\here\x1b]8;;\x1b\\\r\n\
            ftp://files.example\r\nhttp://plain.example\r\ngit+https://example.org\r\n\
            /tmp/https://site.test\r\nview-source:https://x.io\r\n\
            data:text/plain,https://data.example\r\nmagnet:?xs=https://other.example\r\n\x1b[?1000h\x1b[?1006h");
        vt.vt_write("║https://x.io║\r\n'https://a.io'\r\nhttps://b.io/O'Reilly".as_bytes());
        let frame = rex_client::terminal::Renderer::new().unwrap().frame(&vt).unwrap();
        let (send, recv) = flume::unbounded();
        let term = Term::new(Connection {
            model: Arc::new(std::sync::Mutex::new(Model {
                frame: Some(Arc::new(frame)), connected: true, control_connected: true, ..Default::default()
            })),
            commands: TerminalSender::new(send, "session".into(), "test".into()),
            wake: flume::unbounded().1,
        });
        assert!(term.tracking());
        let size = (640., 500.);
        let spec = rune::AppSpec::new("Test", size, crate::init, |s, _| {
            let block = s.rex.model.selected.clone().unwrap_or_else(|| "test".into());
            let p = Placement { block, rect: [0., 0., 1., 1.], layer_index: 0 };
            crate::links::window(el().size(640., 500.).child(pane(s, &p, 640., 500., false).absolute(s.rex.area[0], 0.)), s)
        });
        let mut rt = rune::App::new(spec).on_modifiers(crate::links::modifiers).headless_runtime(size, rune::Env::new(true, 1.));
        rt.state.rex.terms.insert("second".into(), Term::new(term.connection.clone()));
        rt.state.rex.terms.insert("test".into(), term);
        let settle = |rt: &mut rune::Runtime<State>| { for _ in 0..6 { rt.frame(0.05); } };
        settle(&mut rt);
        let [left, top, ..] = rt.state.rex.terms["test"].rect;
        let (cw, ch) = rt.state.rex.metrics.cell;
        let x = left + cw * 1.5;
        let y = |row: usize| top + (row as f32 + 0.5) * ch;
        let ctrl = |rt: &mut rune::Runtime<State>, ctrl| {
            rt.physical_input(rune::PhysicalInput::Modifiers(Mods { ctrl, ..Default::default() }));
            settle(rt);
        };
        let term = &rt.state.rex.terms["test"];
        let uri = |row| term.link_at(x - left, y(row) - top, (cw, ch)).map(|l| l.uri);
        assert_eq!(uri(12).as_deref(), Some("https://x.io/"));
        assert_eq!(uri(13).as_deref(), Some("https://a.io/"));
        assert_eq!(uri(14).as_deref(), Some("https://b.io/O'Reilly"));
        rt.pointer_move(x, y(2));
        settle(&mut rt);
        let preview = |rt: &rune::Runtime<State>| rt.elements().iter().any(|e| e.text.as_deref() == Some("http://site.example"));
        assert!(!preview(&rt));
        ctrl(&mut rt, true);
        assert!(preview(&rt));
        rt.update(|s, _| s.rex.model.selected = Some("second".into()));
        settle(&mut rt);
        assert!(preview(&rt));
        rt.update(|s, _| s.rex.model.selected = None);
        settle(&mut rt);
        rt.update(|s, _| s.rex.area[0] = 80.);
        settle(&mut rt);
        assert!(!preview(&rt));
        rt.update(|s, _| s.rex.area[0] = 0.);
        settle(&mut rt);
        for (row, count) in [(2, 0), (1, 1), (4, 2)] {
            rt.pointer_down(x, y(row));
            settle(&mut rt);
            assert_eq!(rt.state.links.opened.len(), count);
            rt.pointer_up(x, y(row));
            ctrl(&mut rt, false);
            ctrl(&mut rt, true);
        }
        rt.pointer_down(x, y(1));
        rt.pointer_up(x, y(2));
        rt.pointer_down(x, y(2));
        ctrl(&mut rt, false);
        rt.pointer_up(x, y(2));
        settle(&mut rt);
        ctrl(&mut rt, true);
        rt.pointer_down(x, y(2));
        rt.pointer_up(left - 2., y(2));
        rt.pointer_down(x, y(2));
        settle(&mut rt);
        rt.pointer_leave();
        rt.pointer_up(x, y(2));
        settle(&mut rt);
        rt.pointer_move(x, y(2));
        rt.pointer_down(x, y(2));
        rt.cancel_pointer();
        settle(&mut rt);
        assert_eq!(rt.state.links.opened, ["http://site.example/doc", "https://example.org/long-path", "http://plain.example/"]);
        let mouse = || recv.try_iter().filter_map(|cmd| match cmd {
            HostCommand::Terminal { command: Command::Mouse(m), .. } => Some(m["action"].as_str().unwrap().to_owned()),
            _ => None,
        }).collect::<Vec<_>>();
        assert!(mouse().is_empty());
        // A non-web URL with Ctrl, and a normal press on a web link, still belong to the program.
        for (row, offset) in [(3, 0.), (5, 4.), (6, 5.), (7, 12.), (8, 16.), (10, 11.), (2, 0.)] {
            ctrl(&mut rt, row != 2);
            let hit = x + offset * cw;
            rt.pointer_down(hit, y(row));
            rt.pointer_up(hit, y(row));
            settle(&mut rt);
            assert_eq!(mouse(), ["press", "release"]);
        }
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods { shift: true, ..Default::default() }));
        rt.pointer_down(x, y(4));
        rt.pointer_move(x + 4. * cw, y(4));
        rt.pointer_up(x + 4. * cw, y(4));
        settle(&mut rt);
        assert!(rt.state.rex.terms["test"].selection.is_some());
        assert!(mouse().is_empty());
        assert_eq!(rt.state.links.opened.len(), 3);
    }

    #[test]
    fn terminal_clipboard_is_delivered_once_only_while_focused() {
        use rex_client::connection::clipboard::ClipboardCopy;
        let size = (320., 240.);
        let spec = rune::AppSpec::new("Test", size, Client::new, |_, _| el());
        let mut rt = rune::App::new(spec).headless_runtime(size, rune::Env::new(true, 1.));
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        let mut model = HostModel {
            connected: true, visible: true, selected: Some("session".into()),
            sessions: serde_json::from_value(json!([{"session_id": "session", "label": "Workspace"}])).unwrap(),
            ..Default::default()
        };
        model.views.insert("session".into(), serde_json::from_value(json!({
            "revision": 1, "windows": [{"window_id": "one", "focused_block_id": "shell",
                "layers": [{"kind": "tiled", "blocks": [{"block_id": "shell"}]}]}]
        })).unwrap());
        let shared = Arc::new(std::sync::Mutex::new(model));
        rt.state.host = Some(HostConnection {
            model: shared.clone(), commands: flume::unbounded().0, wake: flume::unbounded().1,
        });
        rt.state.window_focus(true);
        let queue = |session: &str, block: &str| {
            shared.lock().unwrap().clipboard = Some(ClipboardCopy {
                session: session.into(), block: block.into(), text: "drovx-test".into(),
            });
        };
        let poll = |rt: &mut rune::Runtime<Client>, expected: &str| {
            rt.update(|c, tx| {
                c.news.store(true, Ordering::SeqCst);
                assert!(c.poll(tx));
            });
            assert_eq!(clip.text().as_ref().map(|s| s.as_str()), Some(expected));
            assert!(shared.lock().unwrap().clipboard.is_none() && rt.state.model.clipboard.is_none());
        };

        queue("session", "shell");
        poll(&mut rt, "drovx-test");
        clip.set_text("newer");
        poll(&mut rt, "newer");
        for (session, block) in [("other", "shell"), ("session", "other")] {
            queue(session, block);
            poll(&mut rt, "newer");
        }
        shared.lock().unwrap().visible = false;
        queue("session", "shell");
        poll(&mut rt, "newer");
        shared.lock().unwrap().visible = true;
        shared.lock().unwrap().views.get_mut("session").unwrap().windows[0].zoomed_block_id = Some("other".into());
        queue("session", "shell");
        poll(&mut rt, "newer");
        shared.lock().unwrap().views.get_mut("session").unwrap().windows[0].zoomed_block_id = None;
        rt.state.background = true;
        queue("session", "shell");
        poll(&mut rt, "newer");
        rt.state.background = false;
        rt.state.window_focus(false);
        queue("session", "shell");
        poll(&mut rt, "newer");
        rt.state.window_focus(true);
        poll(&mut rt, "newer");
        rt.state.toggle_settings();
        queue("session", "shell");
        poll(&mut rt, "newer");
        // A shard can uncover the terminal before the next poll.
        queue("session", "shell");
        rt.state.close_settings();
        poll(&mut rt, "newer");
        rt.state.ask_rename_workspace("session".into());
        assert!(rt.state.dialog.is_some());
        queue("session", "shell");
        poll(&mut rt, "newer");
        queue("session", "shell");
        rt.state.accept_dialog();
        poll(&mut rt, "newer");
        queue("session", "shell");
        rt.state.ask_rename_workspace("session".into());
        rt.state.set_dialog(None);
        poll(&mut rt, "newer");
        queue("session", "shell");
        poll(&mut rt, "drovx-test");
    }

    // Point REX_SERVER at a private Rex with one terminal displaying "hello world" on row 1.
    #[test]
    #[ignore = "needs a test REX_SERVER and isolated DROVX_HOME"]
    fn terminal_drag_copies() {
        assert!(rex_client::platform::local::env_endpoint().is_some() && crate::drovx_home().is_some());
        let size = (900., 420.);
        let spec = rune::AppSpec {
            setup: Some(|s: &mut State, wake| s.rex.connect(wake)),
            poll: Some(crate::poll),
            on_key: Some(crate::on_key),
            ..rune::AppSpec::new("Test", size, crate::init, crate::view)
        };
        let mut rt = rune::App::new(spec).on_key_capture(crate::on_key_capture).headless_runtime(size, rune::Env::new(true, 1.));
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        rt.window_focus(true);
        let tick = |rt: &mut rune::Runtime<State>| {
            std::thread::sleep(Duration::from_millis(8));
            rt.frame(1. / 60.);
        };
        let start = Instant::now();
        let (block, x, y, cw) = loop {
            tick(&mut rt);
            let c = &rt.state.rex;
            if let Some(block) = c.focused()
                && let Some(t) = c.terms.get(&block)
                && t.frame.is_some() && t.rect[2] > 0.
            {
                let (cw, ch) = c.metrics.cell;
                break (block, t.rect[0], t.rect[1] + ch * 0.5, cw);
            }
            assert!(start.elapsed() < Duration::from_secs(3), "no test terminal");
        };
        rt.pointer_down(x + 0.1 * cw, y);
        rt.pointer_move(x + 4.9 * cw, y);
        rt.pointer_up(x + 4.9 * cw, y);
        let settle = |rt: &mut rune::Runtime<State>| {
            let start = Instant::now();
            loop {
                tick(rt);
                let t = &rt.state.rex.terms[&block];
                if t.frame.as_ref().is_some_and(|f| f.selection_revision == t.selection_revision) {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(3), "selection did not settle");
            }
        };
        settle(&mut rt);
        assert_eq!(clip.text().as_ref().map(|s| s.as_str()), Some("hello"), "clipboard after release");
        clip.set_text("changed");
        rt.key_with(KeyEvent { key: rune::Key::Command('c'), mods: Mods { ctrl: true, shift: true, ..Default::default() } }, rune::PhysicalKeyCode::KeyC, Some('c'));
        tick(&mut rt);
        assert_eq!(clip.text().as_ref().map(|s| s.as_str()), Some("hello"), "manual copy");
        clip.set_text("keep");
        rt.pointer_down(x + 8. * cw, y);
        rt.pointer_up(x + 8. * cw, y);
        settle(&mut rt);
        assert_eq!(clip.text().as_ref().map(|s| s.as_str()), Some("keep"), "plain click");
        rt.pointer_down(x + 8. * cw, y);
        rt.pointer_up(x + 8. * cw, y);
        settle(&mut rt);
        assert_eq!(clip.text().as_ref().map(|s| s.as_str()), Some("world"), "double click");
    }

    #[test]
    fn settings_is_a_local_tab_and_never_targets_the_hidden_pane() {
        let mut c = Client::new();
        c.model.selected = Some("session".into());
        c.model.views.insert("session".into(), serde_json::from_value(json!({
            "revision": 1,
            "windows": [{"window_id": "one", "focused_block_id": "shell", "layers": [{"kind": "tiled", "blocks": [{"block_id": "shell"}]}]}]
        })).unwrap());
        assert!(c.shown().contains("shell"));
        c.toggle_settings();
        assert_eq!(c.tab_ids(), ["one", SETTINGS_ID]);
        assert!(c.shown().is_empty());
        assert_eq!(c.focused(), None);
        let snapshot = c.snapshot(|_| None);
        assert_eq!(snapshot["tabs"][0]["picked"], false);
        assert_eq!(snapshot["tabs"][1]["picked"], true);
        assert_eq!(snapshot["tabs"][1]["icon"], "gear-six");

        let mut tx = Tx::default();
        c.go_tab(1, &mut tx);
        assert_eq!(c.focused().as_deref(), Some("shell"));
        c.step_tab(true, &mut tx);
        assert!(c.settings_active());
        c.step_tab(false, &mut tx);
        assert!(!c.settings_active());
        c.show_tab(USAGE_ID.into());
        assert_eq!(c.tab_ids(), ["one", SETTINGS_ID, USAGE_ID]);
        assert_eq!(c.focused(), None);
        assert!(c.shown().is_empty());
        assert_eq!(c.snapshot(|_| None)["tabs"][2]["picked"], true);
        c.close_tab(SETTINGS_ID.into());
        assert_eq!(c.current_tab(), Some(USAGE_ID));
        c.close_pane(None);
        assert_eq!(c.tab_ids(), ["one"]);
        assert!(c.dialog.is_none());
        assert_eq!(c.focused().as_deref(), Some("shell"));
    }
}
