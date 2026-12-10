//! drovx's Rex client: one connection to the local Rex server, its workspaces (Rex sessions),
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

use rex_rune::connection::{Command, DEFAULT_TAB_LABEL, HostCommand, HostConnection, HostModel, HumanClose};
use rex_rune::layout::{self, Divider, Placement};
use rex_rune::settings::typography::Typography;
use rex_rune::terminal::selection::Phase as SelectionPhase;
use rex_rune::terminal_theme::TerminalTheme;
use rune::{Cursor, Cx, El, Key, KeyEvent, Mods, Phase, PointerButton, TextStyle, Tx, Waker, col, el, row, text};
use serde_json::{Value, json};

use super::keys;
use super::term::{self, CursorLook, GridLook, Metrics, MouseGesture, Term, TermColors};
use super::theme::{Palette, STILL};
use crate::State;
use crate::theme::Theme;

/// The client's state for the built-in shards (`Client::snapshot`), which `@drovx/app`'s `rex()`
/// reads; the UI thread updates it when it changes.
pub static SNAPSHOT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The workspace list's width, in points, when its shard.json has none.
const SIDEBAR_W: f32 = 220.;
/// Space between a pane's edge and its grid.
const PAD: f32 = 8.;

/// A divider being dragged: the split it divides, and its ratio when the drag began and now.
pub struct DividerDrag {
    session: String,
    divider: Divider,
    start: f64,
    pub ratio: f64,
}

/// Something that ends programs, waiting for Enter (or Escape to keep them).
pub struct Confirm {
    pub question: String,
    command: HostCommand,
}

pub struct Client {
    host: Option<HostConnection>,
    /// The host worker's model as of the last poll.
    pub model: HostModel,
    pub terms: HashMap<String, Term>,
    /// Blocks this client took size ownership of, as rex-rune does for the panes it shows.
    claimed: HashSet<String>,
    /// Set by the wake threads: the model or a terminal has news.
    news: Arc<AtomicBool>,
    waker: Option<Waker>,
    pub metrics: Metrics,
    theme: Option<TerminalTheme>,
    pub colors: TermColors,
    /// The pane area in window points.
    pub area: [f32; 4],
    pub drag: Option<DividerDrag>,
    pub confirm: Option<Confirm>,
    navigation: u64,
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
            host: None,
            model: HostModel::default(),
            terms: HashMap::new(),
            claimed: HashSet::new(),
            news: Arc::new(AtomicBool::new(true)),
            waker: None,
            metrics: term::metrics_for(14., &Typography::default()),
            theme: None,
            colors: TermColors::default(),
            area: [0.; 4],
            drag: None,
            confirm: None,
            navigation: 0,
        }
    }

    /// Connects to the local Rex server (Rex's own default endpoint); the worker reconnects on
    /// its own when the server goes and comes back.
    pub fn connect(&mut self, waker: Waker) {
        let endpoint = rex_rune::transport::local_endpoint();
        let host = HostConnection::spawn(endpoint, None, None, None, true, self.theme.as_ref().map(TerminalTheme::args));
        let (wake, news, w) = (host.wake.clone(), self.news.clone(), waker.clone());
        std::thread::spawn(move || {
            while wake.recv().is_ok() {
                news.store(true, Ordering::SeqCst);
                w();
            }
        });
        self.host = Some(host);
        self.waker = Some(waker);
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
    pub fn poll(&mut self) -> bool {
        if !self.news.swap(false, Ordering::SeqCst) {
            return false;
        }
        let Some(host) = &self.host else { return false };
        let Ok(model) = host.model.lock().map(|m| m.clone()) else { return false };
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
            t.resize_if_owner(cell);
        }
        self.model = model;
        self.claim_visible();
        true
    }

    /// Takes size ownership of the panes on screen, once each, as rex-rune does: only the owner
    /// sizes a block, so the grid fits this window.
    fn claim_visible(&mut self) {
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

    fn focused(&self) -> Option<String> {
        self.model.focused().map(str::to_owned)
    }

    /// A request about the workspace on screen.
    fn request(&self, method: &str, mut payload: Value) {
        let Some(session) = self.model.selected.clone() else { return };
        payload["session_id"] = json!(session);
        self.send(HostCommand::Request { method: method.into(), payload });
    }

    /// A new terminal's layout: the server's default shell, in drovx's theme.
    fn new_terminal(&self) -> Value {
        layout::shell_layout(None, self.theme.as_ref().map(TerminalTheme::args).as_ref())
    }

    /// A request that makes a terminal, started in the focused pane's folder when there is one.
    fn open_terminal(&self, method: &str, mut payload: Value) {
        let Some(session) = self.model.selected.clone() else { return };
        payload["session_id"] = json!(session);
        self.send(match self.focused() {
            Some(block) => HostCommand::NewTerminal { method: method.into(), payload, cwd_from: block },
            None => HostCommand::Request { method: method.into(), payload },
        });
    }

    pub fn new_workspace(&self) {
        self.send(HostCommand::CreateSession { label: None, shell: None });
    }

    pub fn show(&mut self, session: String, window: Option<String>) {
        self.navigation += 1;
        self.send(HostCommand::Navigate { id: self.navigation, deadline: Instant::now() + Duration::from_secs(5), session, window });
    }

    pub fn new_tab(&self) {
        self.open_terminal("session.new_window", json!({"window_label": DEFAULT_TAB_LABEL, "layout": self.new_terminal(), "focus": true}));
    }

    /// Splits the focused pane: `right` beside it, else below it.
    pub fn split(&self, right: bool) {
        let Some(block) = self.focused() else { return };
        let direction = if right { "horizontal" } else { "vertical" };
        self.open_terminal("session.new_split", json!({"anchor_id": block, "direction": direction, "side": "after", "layout": self.new_terminal(), "focus": true}));
    }

    fn step_tab(&mut self, forward: bool) {
        let Some(view) = self.model.view() else { return };
        let ids: Vec<String> = view.windows.iter().filter_map(|w| w.window_id.clone()).collect();
        let current = self.model.window().and_then(|w| w.window_id.clone());
        let Some(i) = ids.iter().position(|id| Some(id) == current.as_ref()) else { return };
        let next = if forward { (i + 1) % ids.len() } else { (i + ids.len() - 1) % ids.len() };
        if let Some(session) = self.model.selected.clone() {
            self.show(session, Some(ids[next].clone()));
        }
    }

    pub fn ask_close_pane(&mut self) {
        let (Some(session), Some(block)) = (self.model.selected.clone(), self.focused()) else { return };
        self.confirm = Some(Confirm {
            question: "Close this pane? Its program ends.".into(),
            command: HostCommand::Close { kind: HumanClose::Pane, payload: json!({"session_id": session, "block_id": block}), epoch: None },
        });
    }

    pub fn ask_close_workspace(&mut self, session: String) {
        let label = self.model.sessions.iter().find(|s| s.session_id == session).map(|s| s.label.clone()).unwrap_or_default();
        self.confirm = Some(Confirm {
            question: format!("Close the workspace {label}? Every program in it ends."),
            command: HostCommand::Close { kind: HumanClose::Session, payload: json!({"session_id": session}), epoch: Some(self.model.connection_epoch) },
        });
    }

    /// What the built-in `workspaces` and `tabs` shards draw (`@drovx/app`'s `rex()`), as JSON:
    /// `{ connected, status, workspaces: [{ id, label, picked }], tabs: [{ id, label, picked }] }`
    /// (`label` is null for a tab Rex names by default).
    pub fn snapshot(&self) -> String {
        let m = &self.model;
        let workspaces: Vec<Value> = m
            .sessions
            .iter()
            .map(|w| json!({ "id": w.session_id, "label": w.label, "picked": m.selected.as_deref() == Some(w.session_id.as_str()) }))
            .collect();
        let current = m.window().and_then(|w| w.window_id.clone());
        let tabs: Vec<Value> = m
            .view()
            .map(|v| v.windows.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|w| {
                let id = w.window_id.clone()?;
                let label = w.label.clone().filter(|l| !l.is_empty() && l != DEFAULT_TAB_LABEL);
                Some(json!({ "id": id, "label": label, "picked": current.as_ref() == Some(&id) }))
            })
            .collect();
        // Before the worker connects, `connected` is false and the status says why.
        let status = if self.host.is_some() && !m.connected { m.status.clone() } else { String::new() };
        json!({ "connected": m.connected, "status": status, "workspaces": workspaces, "tabs": tabs }).to_string()
    }

    /// Does what a built-in shard asked.
    pub fn act(&mut self, action: Action) {
        match action {
            Action::ShowWorkspace(id) => self.show(id, None),
            Action::ShowTab(id) => {
                if let Some(session) = self.model.selected.clone() {
                    self.show(session, Some(id));
                }
            }
            Action::NewWorkspace => self.new_workspace(),
            Action::NewTab => self.new_tab(),
            Action::CloseWorkspace(id) => self.ask_close_workspace(id),
        }
    }

    /// Rex's default shortcuts (rex-rune's `docs/shortcuts.md`); every other key goes to the
    /// focused pane. A pending confirmation takes Enter and Escape.
    pub fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if let Some(confirm) = self.confirm.take() {
            match ev.key {
                Key::Enter => self.send(confirm.command),
                Key::Escape => {}
                _ => self.confirm = Some(confirm),
            }
            return true;
        }
        let Some(shortcut) = shortcut(ev) else { return self.type_key(ev, tx) };
        match shortcut {
            Shortcut::NewWorkspace => self.new_workspace(),
            Shortcut::NewTab => self.new_tab(),
            Shortcut::Split { right } => self.split(right),
            Shortcut::ClosePane => self.ask_close_pane(),
            Shortcut::Zoom => {
                if let Some(block) = self.focused() {
                    self.request("session.zoom_block", json!({"block_id": block}));
                }
            }
            Shortcut::Focus(direction) => self.request("session.focus_direction", json!({"direction": direction})),
            Shortcut::Tab { forward } => self.step_tab(forward),
            Shortcut::Copy => {
                if let Some(text) = self.focused().and_then(|b| self.terms.get(&b)).and_then(Term::copy_text) {
                    tx.copy(text);
                }
            }
            Shortcut::Paste => tx.request_paste(),
            Shortcut::Page { up } => {
                let cell = self.metrics.cell;
                if let Some(t) = self.focused().and_then(|b| self.terms.get_mut(&b)) {
                    let page = t.visible_rows(cell).saturating_sub(1).max(1) as isize;
                    t.send(Command::Scroll(if up { -page } else { page }));
                }
            }
        }
        true
    }

    fn type_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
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
    ShowTab(String),
    NewWorkspace,
    NewTab,
    /// Asks first: every program in it ends.
    CloseWorkspace(String),
}

/// What a key chord asks of the client (rex-rune's default shortcuts).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shortcut {
    NewWorkspace,
    NewTab,
    Split { right: bool },
    ClosePane,
    Zoom,
    Focus(&'static str),
    Tab { forward: bool },
    Copy,
    Paste,
    Page { up: bool },
}

/// The character a chord is on, however it arrives: a real keyboard's Ctrl+letter comes as
/// `Key::Command('n')` (lowercase, `cmd` and `ctrl` set on Linux), a script's as `Key::Text`.
pub fn chord_char(ev: &KeyEvent) -> Option<char> {
    match &ev.key {
        Key::Command(c) => Some(c.to_ascii_lowercase()),
        Key::Text(t) if t.chars().count() == 1 => t.chars().next().map(|c| c.to_ascii_lowercase()),
        _ => None,
    }
}

/// The shortcut `ev` is, if any; every other key goes to the focused pane.
pub fn shortcut(ev: &KeyEvent) -> Option<Shortcut> {
    let m = ev.mods;
    let (ctrl_shift, ctrl_alt) = (m.ctrl && m.shift && !m.alt, m.ctrl && m.alt && !m.shift);
    let c = chord_char(ev);
    Some(match (&ev.key, c) {
        (_, Some('n')) if ctrl_shift => Shortcut::NewWorkspace,
        (_, Some('t')) if ctrl_shift => Shortcut::NewTab,
        (_, Some('d')) if ctrl_shift => Shortcut::Split { right: true },
        (_, Some('d')) if ctrl_alt => Shortcut::Split { right: false },
        (_, Some('w')) if ctrl_shift => Shortcut::ClosePane,
        (_, Some('c')) if ctrl_shift => Shortcut::Copy,
        (_, Some('v')) if ctrl_shift => Shortcut::Paste,
        (Key::Enter, _) if ctrl_shift => Shortcut::Zoom,
        (Key::Left, _) if ctrl_alt => Shortcut::Focus("left"),
        (Key::Right, _) if ctrl_alt => Shortcut::Focus("right"),
        (Key::Up, _) if ctrl_alt => Shortcut::Focus("up"),
        (Key::Down, _) if ctrl_alt => Shortcut::Focus("down"),
        (Key::Tab, _) if m.ctrl && !m.alt => Shortcut::Tab { forward: !m.shift },
        (Key::PageUp | Key::PageDown, _) if m.ctrl && !m.shift && !m.alt => Shortcut::Tab { forward: ev.key == Key::PageDown },
        (Key::PageUp | Key::PageDown, _) if m.shift && !m.ctrl && !m.alt => Shortcut::Page { up: ev.key == Key::PageUp },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chord as a real Linux keyboard sends it through Rune: Ctrl sets `ctrl` and `cmd`, and a
    /// letter arrives as `Key::Command` (lowercase).
    fn linux(key: Key, shift: bool, alt: bool) -> KeyEvent {
        KeyEvent { key, mods: Mods { ctrl: true, cmd: true, shift, alt, ..Mods::default() } }
    }

    #[test]
    fn real_keyboard_chords_are_shortcuts() {
        assert_eq!(shortcut(&linux(Key::Command('n'), true, false)), Some(Shortcut::NewWorkspace));
        assert_eq!(shortcut(&linux(Key::Command('t'), true, false)), Some(Shortcut::NewTab));
        assert_eq!(shortcut(&linux(Key::Command('d'), true, false)), Some(Shortcut::Split { right: true }));
        assert_eq!(shortcut(&linux(Key::Command('d'), false, true)), Some(Shortcut::Split { right: false }));
        assert_eq!(shortcut(&linux(Key::Command('w'), true, false)), Some(Shortcut::ClosePane));
        assert_eq!(shortcut(&linux(Key::Command('c'), true, false)), Some(Shortcut::Copy));
        assert_eq!(shortcut(&linux(Key::Command('v'), true, false)), Some(Shortcut::Paste));
        assert_eq!(shortcut(&linux(Key::Left, false, true)), Some(Shortcut::Focus("left")));
        assert_eq!(shortcut(&linux(Key::Enter, true, false)), Some(Shortcut::Zoom));
    }

    #[test]
    fn scripted_chords_and_plain_keys() {
        let script = KeyEvent { key: Key::Text("n".into()), mods: Mods { ctrl: true, shift: true, ..Mods::default() } };
        assert_eq!(shortcut(&script), Some(Shortcut::NewWorkspace));
        // Ctrl+C alone (no Shift) is the program's interrupt, not Copy.
        assert_eq!(shortcut(&linux(Key::Command('c'), false, false)), None);
        assert_eq!(shortcut(&KeyEvent { key: Key::Text("n".into()), mods: Mods::default() }), None);
    }
}

fn small(s: &State) -> TextStyle {
    TextStyle::new((s.settings.font_size * 0.8).round(), 500.)
}

fn body(s: &State, weight: f32) -> TextStyle {
    TextStyle::new(s.settings.font_size, weight)
}

/// The window's Rex part: the workspace list (the built-in `workspaces` shard) beside the tab bar
/// (the `tabs` shard) over the tab on screen. The panes stay here, in Rust.
pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = s.theme();
    let c = &s.rex;
    let mut main = col().grow(1.).min_w(0.).h_full().min_h(0.).child(tabs(s, cx)).child(panes(s));
    if let Some(confirm) = &c.confirm {
        main = main.child(
            row()
                .w_full()
                .h(36.)
                .px(16.)
                .gap(12.)
                .items_center()
                .fill(t.c("danger-bg"))
                .border_sides([1., 0., 0., 0.], t.c("border"))
                .child(text(confirm.question.clone()).font(body(s, 500.)).color(t.c("text")))
                .child(el().grow(1.))
                .child(text("Enter closes · Esc keeps").font(small(s)).color(t.c("muted"))),
        );
    }
    row().w_full().h_full().min_h(0.).child(sidebar(s, cx)).child(main)
}

/// The workspace list: the `workspaces` shard, at its `shard.json` width.
fn sidebar(s: &State, cx: &mut Cx<State>) -> El {
    let t = s.theme();
    let sh = s.builtin("workspaces");
    let width = sh.and_then(|sh| sh.manifest.width).unwrap_or(SIDEBAR_W);
    let bar = col().key("workspaces").w(width).h_full().min_h(0.).fill(t.c("chrome")).border_sides([0., 1., 0., 0.], t.c("border"));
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

/// The tab bar: the `tabs` shard, as high as it draws itself (nothing with one tab).
fn tabs(s: &State, cx: &mut Cx<State>) -> El {
    match s.builtin("tabs") {
        Some(sh) if sh.failure().is_none() => col().key("tabs").w_full().child(sh.script.view(cx)),
        other => {
            let current = s.rex.model.window().and_then(|w| w.window_id.clone());
            let windows = s.rex.model.view().map(|v| v.windows.as_slice()).unwrap_or_default();
            let list = windows.iter().enumerate().filter_map(|(i, w)| {
                let id = w.window_id.clone()?;
                let label = w.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| format!("Tab {}", i + 1));
                Some((label, current.as_ref() == Some(&id), Action::ShowTab(id)))
            });
            fallback(s, "Tabs", other, list.collect()).row()
        }
    }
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
fn panes(s: &State) -> El {
    let t = s.theme();
    let c = &s.rex;
    let area = el().key("rex-area").grow(1.).w_full().min_h(0.).fill(t.c("canvas")).clip_soft(0.).on_layout(|s: &mut State, r| s.rex.area = r);
    let Some(window) = c.model.window() else {
        let (line, hint) = match (c.model.connected, c.model.sessions.is_empty()) {
            (false, _) => ("Connecting to Rex…", c.model.status.as_str()),
            (true, true) => ("No workspaces", "Ctrl+Shift+N makes one, with a terminal in it."),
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
        area = area.child(pane(s, p, aw, ah, several && focused.as_deref() == Some(p.block.as_str())));
    }
    for d in &dividers {
        area = area.child(divider(s, d, aw, ah));
    }
    area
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
    let grid = el()
        .w_full()
        .h_full()
        .instant_changes()
        .motion(STILL)
        .cursor(if term.tracking() { Cursor::Default } else { Cursor::Text })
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
        .child(term::grid(&format!("g{block}"), term, &c.metrics, look));
    let mut card = card.fill(super::theme::rgb(term.body(&c.colors))).child(grid);
    if outlined {
        card = card.outline(1., -1., t.c("accent").alpha(0.7));
    }
    if let Some(notice) = &term.notice {
        card = card.child(el().pin(None, None, Some(PAD), Some(PAD)).px(8.).py(4.).radius(4.).fill(t.c("warning-bg")).child(text(notice.clone()).font(small(s)).color(t.c("warning"))));
    }
    card
}

/// A press, drag and release on a grid: focuses the pane, goes to a program that tracks the
/// mouse (Shift keeps it local), else selects (double click words, triple lines). From
/// rex-rune's `panes.rs`, without copy mode, links and middle-click paste.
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
        if t.tracking() && !mods.shift && t.status().live {
            t.clear_selection();
            t.mouse = Some(MouseGesture { button });
            t.send_mouse("press", Some(button), at, mods);
            return;
        }
        t.mouse = None;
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
