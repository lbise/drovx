// Copied from rex-rune 0.16.5 (src/app/term.rs, commit 59d37c34), MIT License, Copyright (c) 2026 shuv.
//! One terminal pane: its stream, local view state (selection, preedit, retained-frame offset)
//! and the cell grid, drawn on a fixed column grid.
use super::{
    keys,
    sprites::Sprite,
    theme::{
        MIDNIGHT, Palette, SEARCH_CURRENT, SEARCH_MATCH, SEARCH_OUTLINE, SEARCH_RADIUS, STILL, mix,
        rgb,
    },
};
use ghostty_vt::style::Underline;
use rex_client::{
    connection::{Command, Connection},
    links::Link,
    settings::{
        terminal::{LocalEcho, SelectionColor, TerminalConfig},
        typography::{SpacingUnit, Typography},
    },
    terminal::{
        Cell, CopyModeOp, CopyYank, CursorShape, Frame, SelectionUnit,
        graphics::{Image as TermImage, ImagePixels},
        local_echo,
    },
    terminal_theme::{TerminalTheme, is_light},
};
use rune::{
    El, LineCap, Mods, Path, Shape, Span, TextStyle, canvas, el, memo, rich, text,
};
use serde_json::json;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
};

pub mod preview;

/// The radius of the selection's outer corners, when they are rounded.
const SELECTION_RADIUS: f32 = 3.;

pub struct Term {
    pub connection: Connection,
    pub frame: Option<Arc<Frame>>,
    pub last_size: Option<(u16, u16)>,
    /// The grid's rect in window points (inside the padding).
    pub rect: [f32; 4],
    /// While this client owns a live pane, its frames stay hidden until one arrives at this
    /// grid's size.
    initial_size: InitialSize,
    pub selection: Option<(usize, usize)>,
    selection_anchor: Option<(usize, usize)>,
    selection_unit: SelectionUnit,
    pub selecting: bool,
    pub(super) selection_revision: u64,
    last_selection_input: Option<rex_client::terminal::selection::Input>,
    copy_wanted: Option<u64>,
    cursor_style: CursorShape,
    /// Local middle click origin; movement cancels primary paste.
    pub primary_press: Option<(f32, f32)>,
    restore_generation: u64,
    pub preedit: String,
    pub notice: Option<String>,
    pub scroll: f32,
    /// A button press forwarded to the program, until its release: the gesture keeps going to
    /// the program even if the program stops tracking or Shift goes down mid-drag.
    pub mouse: Option<MouseGesture>,
    /// The last cell a motion report named, so moves within a cell send nothing.
    pub mouse_cell: Option<(u16, u16)>,
    images: HashMap<usize, (Arc<ImagePixels>, rune::Image)>,
    pub hovered: bool,
    /// The link a Ctrl+press went down on; releasing over the same link opens it.
    pub pressed_link: Option<Link>,
    /// The search field over the grid, while this terminal is being searched.
    pub search: Option<super::find::Find>,
    /// Find next/previous can reopen this terminal's last search.
    pub last_search: String,
    /// Monotonically increasing copy-mode epoch allocated on this pane.
    copy_epoch: u64,
    /// Active copy-mode epoch on this pane, if any (for defense-in-depth guards).
    copy_mode_active: Option<u64>,
    /// Highest copy-mode epoch ended automatically by the pane worker.
    copy_ended_epoch: u64,
    /// Pending yank taken from `Model::copy_yank`, ready for one-shot clipboard delivery.
    pending_copy_yank: Option<CopyYank>,
    /// Last delivered `(epoch, revision)` so each yank is copied at most once.
    last_copy_yank: Option<(u64, u64)>,
    /// Defense-in-depth: a script prompt or session inspector can block direct PTY input.
    pub panel_blocks_input: bool,
    /// Opt-in Mosh-style speculative local echo state (render-only overlay).
    local_echo: local_echo::Predictor,
    local_echo_mode: LocalEcho,
    echo_stream_epoch: u64,
    #[cfg(test)]
    pub(super) echo_test_latency: Option<u32>,
    #[cfg(test)]
    pub(super) echo_test_clock: Option<Instant>,
}

#[derive(Clone, Copy)]
pub struct MouseGesture {
    pub button: &'static str,
}

/// The first frame of a pane is at whatever size the server last had for it; the resize this
/// client sends only lands a moment later. During each uninterrupted live ownership epoch, an
/// owner hides frames until one matches its first grid size. A non-owner never resizes, so its
/// frames may never match and are drawn as they come.
/// A frame at the asked size may never come (the server clamps or drops a resize), so the
/// wait is bounded: after this long the frame is drawn as it is, which is at worst the brief
/// flash of a stale size the gate exists to avoid.
const INITIAL_SIZE_PATIENCE: Duration = Duration::from_millis(500);

#[derive(Default)]
struct InitialSize {
    expected: Option<(u16, u16)>,
    ready: bool,
    live_owner: bool,
    /// When the wait began, for the bound above.
    since: Option<Instant>,
}

impl InitialSize {
    fn transition(&mut self, status: &Status) {
        let live_owner = status.live && status.owner;
        if live_owner != self.live_owner {
            self.expected = None;
            self.ready = false;
            self.since = None;
            self.live_owner = live_owner;
        }
    }

    fn layout(&mut self, size: (u16, u16), frame: Option<(u16, u16)>) {
        if !self.live_owner || self.ready {
            return;
        }
        self.expected = Some(size);
        self.since.get_or_insert_with(Instant::now);
        self.observe(frame);
    }

    fn observe(&mut self, frame: Option<(u16, u16)>) {
        if self.expected.is_some() && self.expected == frame {
            self.expected = None;
            self.since = None;
            self.ready = true;
        }
    }

    fn renders(&self, status: &Status) -> bool {
        self.renders_at(status, Instant::now())
    }

    fn renders_at(&self, status: &Status, now: Instant) -> bool {
        !status.live
            || !status.owner
            || (self.live_owner && self.ready)
            || self.deadline().is_some_and(|deadline| now >= deadline)
    }

    /// When the wait gives up, while one is on.
    fn deadline(&self) -> Option<Instant> {
        self.since
            .filter(|_| self.live_owner && !self.ready)
            .map(|since| since + INITIAL_SIZE_PATIENCE)
    }

    /// Ends a wait past its bound for good; true when that just happened.
    fn give_up(&mut self, now: Instant) -> bool {
        let due = self.deadline().is_some_and(|deadline| now >= deadline);
        if due {
            self.expected = None;
            self.since = None;
            self.ready = true;
        }
        due
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Metrics {
    pub cell: (f32, f32),
    pub style: TextStyle,
    /// Device pixels per point the grid is drawn at, so box drawing lands on whole pixels:
    /// 1 from `metrics`, the window's own in the pane view.
    pub px: f32,
    /// Whether the bold and the italic attributes programs set are drawn (Settings →
    /// Terminal → Advanced font settings → Render bold and italic).
    pub bold: bool,
    pub italic: bool,
    /// How far right of its cell's edge a glyph starts: half the character spacing, so the
    /// space added to a cell is shared between its two sides.
    pub inset: f32,
    /// How far the text's own line box is in from the top and the bottom of its row: half
    /// of what the line height setting adds, in whole points. Underlines and overlines stay
    /// with the text by it.
    pub leading: f32,
}

const FEATURES: &str = "'liga' 0, 'calt' 0, 'clig' 0, 'kern' 0";

/// The cell and text style at `size` points with the typography settings at their
/// defaults, converting points to logical pixels as `Workspace::metrics` does.
#[cfg(test)]
pub fn metrics(size: f32) -> Metrics {
    metrics_for(
        size * super::platform::fonts::PT_TO_PX,
        &Typography::default(),
    )
}

/// The cell and text style at `size` under `font`. The cell is the primary face's advance
/// plus the character spacing, by the row height the size gives scaled by the line height
/// setting; sprites and decorations are drawn from the cell, so they follow both.
pub fn metrics_for(size: f32, font: &Typography) -> Metrics {
    let natural = (size * 1.4).ceil();
    let height = (natural * font.line_scale()).ceil().max(1.);
    let mut base = TextStyle::new(size, if font.style.bold() { 700. } else { 400. })
        .lh(height)
        .features(FEATURES);
    if font.style.italic() {
        base = base.italic();
    }
    // The mono slot keeps the primary face first and supplies missing glyphs from fallbacks.
    let style = base.mono();
    let advance = rune::text::advance("M", style).max(1.);
    // Absolute spacing is counted in points like the font size, so it converts with it;
    // percent spacing is a share of the advance, already in pixels. Never so tight that
    // a cell vanishes.
    let spacing = match font.spacing_unit {
        SpacingUnit::Px => font.spacing_points(advance) * super::platform::fonts::PT_TO_PX,
        SpacingUnit::Percent => font.spacing_points(advance),
    }
    .max(1. - advance);
    Metrics {
        cell: (advance + spacing, height),
        style: if spacing == 0. {
            style
        } else {
            style.tracking(spacing)
        },
        px: 1.,
        bold: font.bold_italic.bold(),
        italic: font.bold_italic.italic(),
        inset: spacing / 2.,
        leading: ((height - natural) / 2.).floor(),
    }
}

pub struct Status {
    pub live: bool,
    pub owner: bool,
    pub status: String,
}

impl Term {
    pub fn new(connection: Connection) -> Self {
        let (frame, restore_generation, copy_ended_epoch) = {
            let model = connection.model.lock().expect("terminal model");
            (
                model.frame.clone(),
                model.restore_generation,
                model.copy_ended_epoch,
            )
        };
        Self {
            connection,
            frame,
            last_size: None,
            rect: [0.; 4],
            initial_size: InitialSize::default(),
            selection: None,
            selection_anchor: None,
            selection_unit: SelectionUnit::Cell,
            selecting: false,
            selection_revision: 0,
            last_selection_input: None,
            copy_wanted: None,
            cursor_style: CursorShape::Block,
            primary_press: None,
            restore_generation,
            preedit: String::new(),
            notice: None,
            scroll: 0.,
            mouse: None,
            mouse_cell: None,
            images: HashMap::new(),
            hovered: false,
            pressed_link: None,
            search: None,
            last_search: String::new(),
            copy_epoch: 0,
            copy_mode_active: None,
            copy_ended_epoch,
            pending_copy_yank: None,
            last_copy_yank: None,
            panel_blocks_input: false,
            local_echo: local_echo::Predictor::default(),
            local_echo_mode: LocalEcho::Off,
            echo_stream_epoch: 0,
            #[cfg(test)]
            echo_test_latency: None,
            #[cfg(test)]
            echo_test_clock: None,
        }
    }

    pub fn set_local_echo(&mut self, mode: LocalEcho) {
        if self.local_echo_mode != mode {
            self.local_echo_mode = mode;
            let model = self.connection.model.lock().expect("terminal model");
            if self.echo_stream_epoch != model.stream_epoch {
                self.local_echo.reset();
                self.echo_stream_epoch = model.stream_epoch;
            }
            self.local_echo.interrupt(
                model
                    .frame
                    .as_deref()
                    .filter(|f| f.stream_epoch == model.stream_epoch),
            );
        }
    }

    pub fn clear_local_echo(&mut self) -> bool {
        let visible = self.local_echo.potentially_visible();
        if self.local_echo_mode != LocalEcho::Off {
            let model = self.connection.model.lock().expect("terminal model");
            self.local_echo.interrupt(model.frame.as_deref());
        }
        visible
    }

    fn echo_now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = self.echo_test_clock {
            return now;
        }
        Instant::now()
    }

    fn measured_latency(&self, model: &rex_client::connection::Model) -> Option<u32> {
        #[cfg(test)]
        if let Some(ms) = self.echo_test_latency {
            return Some(ms.min(5000));
        }
        model.rtt.ms()
    }

    // Do not render or enqueue against a frame whose replacement is waiting on the UI wake.
    fn echo_latency(&self) -> Option<Option<u32>> {
        let m = self.connection.model.lock().expect("terminal model");
        (m.control_connected
            && m.connected
            && self.echo_stream_epoch == m.stream_epoch
            && self
                .frame
                .as_ref()
                .zip(m.frame.as_ref())
                .is_some_and(|(a, b)| a.stream_epoch == m.stream_epoch && Arc::ptr_eq(a, b)))
        .then(|| self.measured_latency(&m))
    }

    pub fn poll_local_echo(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let Some(rtt) = self.echo_latency() else {
            let changed = self.local_echo.has_pending();
            self.clear_local_echo();
            return (changed, None);
        };
        self.local_echo.poll(self.local_echo_mode, rtt, now)
    }

    pub fn refresh(&mut self, cell: (f32, f32)) {
        let (frame, generation, notice, copy_yank, copy_ended_epoch, stream_epoch, live) = {
            let mut model = self.connection.model.lock().expect("terminal model");
            (
                model.frame.clone(),
                model.restore_generation,
                model.notice.take(),
                model.copy_yank.take(),
                model.copy_ended_epoch,
                model.stream_epoch,
                model.connected && model.control_connected,
            )
        };
        if notice.is_some() {
            self.notice = notice;
        }
        self.copy_ended_epoch = self.copy_ended_epoch.max(copy_ended_epoch);
        if generation != self.restore_generation {
            // Rex keeps the query across a fresh snapshot, but starts the
            // replacement terminal's selection revision at zero.
            self.selection_revision = 0;
            self.selection = None;
            self.selection_anchor = None;
            self.selecting = false;
            self.last_selection_input = None;
            self.copy_wanted = None;
            self.copy_mode_active = None;
            self.pending_copy_yank = None;
            self.restore_generation = generation;
        }
        if self
            .copy_mode_active
            .is_some_and(|epoch| self.copy_ended_epoch >= epoch)
        {
            self.copy_mode_active = None;
        }
        if let Some(yank) = copy_yank
            && Some((yank.epoch, yank.revision)) != self.last_copy_yank
        {
            self.pending_copy_yank = Some(yank);
        }
        if let Some(frame) = &frame {
            if frame.selection_error != self.frame.as_ref().and_then(|f| f.selection_error.clone())
            {
                self.notice = frame.selection_error.clone();
            }
            if frame.copy.is_some_and(|view| self.copy_mode_is_active(view.epoch)) {
                // Copy mode owns Ghostty's selection; never fall back to pointer (0, 0)
                // selection or let visual cursor motions trigger copy_on_selection.
                self.selection = None;
                self.selection_anchor = None;
                self.selecting = false;
                self.copy_wanted = None;
            } else if frame.selection_revision == self.selection_revision {
                if frame.selection_text.is_some() && self.selection.is_none() {
                    self.selection = Some((0, 0));
                } else if !self.selecting && frame.selection_text.is_none() {
                    self.selection = None;
                }
            }
        }
        if self.local_echo_mode != LocalEcho::Off {
            if self.echo_stream_epoch != stream_epoch {
                self.local_echo.reset();
                self.echo_stream_epoch = stream_epoch;
            } else if !live || frame.is_none() {
                self.local_echo.interrupt(None);
            } else if let (Some(prev), Some(next)) = (&self.frame, &frame)
                && prev.stream_epoch == next.stream_epoch
                && !Arc::ptr_eq(prev, next)
            {
                let rtt =
                    self.measured_latency(&self.connection.model.lock().expect("terminal model"));
                self.local_echo
                    .reconcile(prev, next, self.local_echo_mode, rtt, self.echo_now());
            }
        }
        self.initial_size
            .observe(frame.as_ref().map(|frame| (frame.cols, frame.rows)));
        self.frame = frame;
        self.clear_for_find();
        self.flush_find(cell);
    }

    pub fn cache_images(&mut self, cache: Option<&rune::ImageCache>) {
        let (Some(cache), Some(frame)) = (cache, &self.frame) else {
            self.images.clear();
            return;
        };
        // Keeping the pixel Arc beside the texture prevents pointer reuse from making
        // a fresh snapshot look like the previous image with the same protocol id.
        for image in &frame.images {
            let pixels = &image.pixels;
            self.images
                .entry(Arc::as_ptr(pixels) as usize)
                .or_insert_with(|| {
                    (
                        Arc::clone(pixels),
                        cache.rgba(pixels.width, pixels.height, Arc::clone(&pixels.rgba)),
                    )
                });
        }
        self.images.retain(|key, _| {
            frame
                .images
                .iter()
                .any(|image| Arc::as_ptr(&image.pixels) as usize == *key)
        });
    }

    fn display_frame(&self) -> Option<&Arc<Frame>> {
        if self.initial_size.renders(&self.status()) {
            self.frame.as_ref()
        } else {
            None
        }
    }

    /// When this pane stops waiting for a frame at its size and draws anyway, while it waits.
    pub fn draws_anyway_at(&self) -> Option<Instant> {
        self.initial_size.deadline()
    }

    /// Stops waiting for a frame at this pane's size once the bound has passed; true the one
    /// time that changes what it draws.
    pub fn draw_anyway(&mut self, now: Instant) -> bool {
        self.initial_size.give_up(now)
    }

    pub fn status(&self) -> Status {
        let m = self.connection.model.lock().expect("terminal model");
        Status {
            live: m.connected && m.control_connected,
            owner: m.owner,
            status: m.status.clone(),
        }
    }

    pub fn send(&mut self, command: Command) {
        self.try_send(command);
    }

    /// The same send and notice, with acceptance feedback for local path history.
    /// Defense-in-depth: blocks PTY input while a prompt or session inspector is open, and exits
    /// copy mode before any PTY input command reaches the worker.
    pub fn try_send(&mut self, command: Command) -> bool {
        let is_any_pty_input = matches!(
            &command,
            Command::Key(_)
                | Command::KeyWithPrefix { .. }
                | Command::Paste(_)
                | Command::SendKey(_)
                | Command::Mouse(_)
                | Command::Wheel(_)
                | Command::Reset
                | Command::Clear
        );
        if self.panel_blocks_input && is_any_pty_input {
            return false;
        }
        let is_pty_input = match &command {
            Command::Key(payload) => {
                payload.get("action").and_then(|v| v.as_str()) != Some("release")
            }
            Command::KeyWithPrefix { .. }
            | Command::Paste(_)
            | Command::SendKey(_)
            | Command::Mouse(_)
            | Command::Wheel(_)
            | Command::Reset
            | Command::Clear => true,
            _ => false,
        };
        // Editing or closing Find, scrolling, or starting a selection releases
        // the worker's match cursor before it can pull the viewport back.
        let leave_find = matches!(command, Command::Search(_) | Command::Scroll(_) | Command::Selection(_));
        if is_pty_input || leave_find {
            if let Some(find) = &mut self.search { find.steps = 0; }
            self.end_copy_mode();
        }
        if self.local_echo_mode == LocalEcho::Off {
            return self.forward(command);
        }
        let echo_action = match &command {
            Command::Key(payload) => local_echo::classify_key(payload),
            Command::KeyWithPrefix { .. }
            | Command::SendKey(_)
            | Command::Paste(_)
            | Command::Reset
            | Command::Clear
            | Command::CopyMode(_)
            | Command::Scroll(_)
            | Command::Resize(..)
            | Command::Search(_)
            | Command::SearchStep(_)
            | Command::Reconnect
            | Command::PromptStep(_) => local_echo::InputAction::Reset,
            Command::Mouse(payload) if payload["action"].as_str() == Some("press") => {
                local_echo::InputAction::Reset
            }
            _ => local_echo::InputAction::Ignore,
        };
        if echo_action == local_echo::InputAction::Reset {
            let (command, seq, baseline, rtt, epoch) = {
                let model = self.connection.model.lock().expect("terminal model");
                let (command, seq) = model.input_acks.track_reset(command);
                (
                    command,
                    seq,
                    model
                        .frame
                        .clone()
                        .filter(|f| f.stream_epoch == model.stream_epoch),
                    self.measured_latency(&model),
                    model.stream_epoch,
                )
            };
            let now = self.echo_now();
            if !self.forward(command) {
                return false;
            }
            if epoch != self.echo_stream_epoch {
                self.local_echo.reset();
                self.echo_stream_epoch = epoch;
            }
            if let Some(seq) = seq {
                self.local_echo
                    .sent_reset(seq, baseline.as_deref(), now, rtt);
            } else {
                self.local_echo.interrupt(baseline.as_deref());
            }
            return true;
        }
        if !self.forward(command) {
            return false;
        }
        if echo_action != local_echo::InputAction::Ignore {
            if self.preedit.is_empty()
                && self.search.is_none()
                && self.copy_mode_active.is_none()
                && let Some(rtt) = self.echo_latency()
            {
                self.local_echo.on_input(
                    echo_action,
                    self.frame.as_deref(),
                    self.local_echo_mode,
                    rtt,
                    self.echo_now(),
                );
            } else {
                self.clear_local_echo();
            }
        }
        true
    }

    fn forward(&mut self, command: Command) -> bool {
        if let Err(error) = self.connection.commands.try_send(command) {
            self.notice = Some(format!("Input not sent: {error}"));
            return false;
        }
        true
    }

    pub fn restore_generation(&self) -> u64 {
        self.restore_generation
    }

    pub fn copy_ended_epoch(&self) -> u64 {
        self.copy_ended_epoch
    }

    // The clear also stamps the first frame that can contain this query.
    // Unlike Search, Rex drops selection events until it has a terminal.
    pub(super) fn clear_for_find(&mut self) {
        let Some(find) = self.search.as_mut().filter(|f| f.clear_pending) else { return };
        {
            let model = self.connection.model.lock().unwrap();
            if !model.connected || model.restore_generation != self.restore_generation { return; }
        }
        find.clear_pending = false;
        // This belongs to the query, not a pointer action cancelling its steps.
        let input = self.selection_all_input(false);
        self.forward(Command::Selection(input));
    }

    pub(super) fn step_find(&mut self, older: bool, cell: (f32, f32)) {
        if let Some(find) = &mut self.search {
            find.steps += if older { 1 } else { -1 };
            self.flush_find(cell);
        }
    }

    fn flush_find(&mut self, cell: (f32, f32)) {
        let Some(find) = self.search.as_mut().filter(|f| !f.clear_pending) else { return };
        let Some(frame) = &self.frame else { return };
        // A copy cursor pins the viewport. Keep following live output until
        // the first hit, including when a scan starts with a partial zero.
        let current = frame.selection_revision == self.selection_revision;
        let cursor = frame.copy.filter(|v| Some(v.epoch) == self.copy_mode_active && current);
        let Some(results) = frame.search.as_ref().filter(|r| r.total > 0) else {
            if cursor.is_some() { self.end_copy_mode(); }
            return;
        };
        if find.steps == 0 {
            // Output can replace the selected hit in one frame. Follow the
            // replacement without advancing the index or undoing a manual scroll.
            if let Some(view) = cursor && results.index.is_some() && results.selected.is_none() {
                self.send_copy_mode(self.restore_generation, view.epoch, cell, CopyModeOp::ToMatch);
            }
            return;
        }
        if self.copy_mode_active.is_none() && !current { return; }
        let steps = std::mem::take(&mut find.steps);
        // Only copy mode queues SearchStep until Rex has scanned all scrollback.
        // Keep the same epoch across repeated steps so none cancel earlier ones.
        if self.copy_mode_active.is_none() {
            let offscreen = results.selected.is_none();
            let (generation, epoch) = self.begin_copy_mode(cell);
            // ToMatch replaces the worker's pending steps. Reveal the current
            // hit before queuing any, not when the next partial frame arrives.
            if offscreen {
                self.send_copy_mode(generation, epoch, cell, CopyModeOp::ToMatch);
            }
        }
        for _ in 0..steps.unsigned_abs() {
            self.send(Command::SearchStep(steps > 0));
        }
    }

    fn end_copy_mode(&mut self) {
        if let Some(epoch) = self.copy_mode_active.take() {
            self.selection_revision = self.selection_revision.wrapping_add(1);
            self.forward(Command::CopyMode(super::copy_mode::input(
                self.restore_generation, epoch, self.selection_revision, None, CopyModeOp::End,
            )));
        }
    }

    pub fn copy_mode_is_active(&self, epoch: u64) -> bool {
        self.copy_mode_active == Some(epoch)
    }

    pub fn clear_copy_mode_active(&mut self) {
        self.copy_mode_active = None;
    }

    pub fn copy_visible_rows(&self, cell: (f32, f32)) -> Option<u16> {
        if self.rect[3] <= 0. {
            return None;
        }
        Some(self.visible_rows(cell).min(usize::from(u16::MAX)) as u16)
    }

    /// Allocate a monotonically increasing non-zero copy-mode epoch strictly greater than
    /// `model.copy_ended_epoch`, clear local pointer selection, and send `CopyModeOp::Begin`.
    pub fn begin_copy_mode(&mut self, cell: (f32, f32)) -> (u64, u64) {
        {
            let model = self.connection.model.lock().expect("terminal model");
            self.restore_generation = model.restore_generation;
            self.copy_ended_epoch = self.copy_ended_epoch.max(model.copy_ended_epoch);
        }
        let epoch = self
            .copy_epoch
            .max(self.copy_ended_epoch)
            .saturating_add(1)
            .max(1);
        self.copy_epoch = epoch;
        self.copy_mode_active = Some(epoch);
        self.selection = None;
        self.selection_anchor = None;
        self.selecting = false;
        self.copy_wanted = None;
        self.last_selection_input = None;
        self.primary_press = None;
        self.send_copy_mode(self.restore_generation, epoch, cell, CopyModeOp::Begin);
        (self.restore_generation, epoch)
    }

    /// Send one stamped copy-mode operation to the pane worker.
    pub fn send_copy_mode(
        &mut self,
        generation: u64,
        epoch: u64,
        cell: (f32, f32),
        op: CopyModeOp,
    ) {
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.copy_wanted = None;
        let visible_rows = self.copy_visible_rows(cell);
        self.send(Command::CopyMode(super::copy_mode::input(
            generation,
            epoch,
            self.selection_revision,
            visible_rows,
            op,
        )));
    }

    /// Take the latest pending copy-mode yank once, deduplicated by `(epoch, revision)`.
    pub fn take_copy_yank(&mut self) -> Option<CopyYank> {
        let yank = self.pending_copy_yank.take()?;
        if yank.epoch != self.copy_epoch || Some((yank.epoch, yank.revision)) == self.last_copy_yank
        {
            return None;
        }
        self.last_copy_yank = Some((yank.epoch, yank.revision));
        Some(yank)
    }

    pub fn visible_rows(&self, cell: (f32, f32)) -> usize {
        (self.rect[3] / cell.1).floor().max(1.) as usize
    }

    pub fn visible_cols(&self, cell: (f32, f32)) -> usize {
        if self.rect[2] <= 0. {
            return self
                .frame
                .as_ref()
                .map_or(1, |f| usize::from(f.cols).max(1));
        }
        (self.rect[2] / cell.0).floor().max(1.) as usize
    }

    /// Rex reports the leading cell of the last character, even for wide glyphs.
    pub(super) fn match_end(cells: &[Cell], last: usize) -> usize {
        last + 1 + usize::from(cells.get(last + 1).is_some_and(|c| c.spacer_tail))
    }

    /// Another Rex client can own a wider terminal. Crop just enough to
    /// reveal the selected match (its first piece if it wraps).
    pub fn display_col(&self, cell: (f32, f32)) -> usize {
        let Some(frame) = &self.frame else { return 0 };
        let Some(found) = frame.search.as_ref().and_then(|r| r.selected) else { return 0 };
        let end = if found.start.1 == found.end.1 {
            Self::match_end(&frame.cells[usize::from(found.end.1)], usize::from(found.end.0))
        } else {
            usize::from(frame.cols)
        };
        end.saturating_sub(self.visible_cols(cell)).min(usize::from(found.start.0))
    }

    pub fn display_row(&self, cell: (f32, f32)) -> usize {
        let Some(frame) = &self.frame else { return 0 };
        let visible = self.visible_rows(cell);
        let start = frame.display_row_start(visible);
        // The worker's copy crop uses the pane height at the first step.
        // A split can shrink locally without resizing the shared terminal.
        if frame.copy.is_some() && let Some(found) = frame.search.as_ref().and_then(|r| r.selected) {
            let row = usize::from(found.start.1);
            return start.clamp((row + 1).saturating_sub(visible), row);
        }
        start
    }

    pub fn hidden_rows(&self, cell: (f32, f32)) -> usize {
        if self.rect[3] <= 0. {
            return 0;
        }
        self.frame.as_ref().map_or(0, |f| {
            (f.rows as usize).saturating_sub(self.visible_rows(cell))
        })
    }

    /// A non-owner never resizes; an owner sends its grid size whenever it changes.
    pub fn resize_if_owner(&mut self, cell: (f32, f32)) {
        let status = self.status();
        self.initial_size.transition(&status);
        if self.rect[2] <= 0. || self.rect[3] <= 0. {
            return;
        }
        let cols = (self.rect[2] / cell.0).floor().clamp(1., 65535.) as u16;
        let rows = (self.rect[3] / cell.1).floor().clamp(1., 65535.) as u16;
        self.initial_size.layout(
            (cols, rows),
            self.frame.as_ref().map(|frame| (frame.cols, frame.rows)),
        );
        if !status.owner || !status.live {
            self.last_size = None;
        } else if self.last_size != Some((cols, rows)) {
            self.last_size = Some((cols, rows));
            self.send(Command::Resize(
                cols,
                rows,
                cell.0.ceil() as u16,
                cell.1.ceil() as u16,
            ));
        }
    }

    /// The cell index under a point in the grid's own coordinates.
    pub fn index(&self, x: f32, y: f32, cell: (f32, f32)) -> usize {
        let cols = self.frame.as_ref().map_or(1, |f| f.cols) as usize;
        let rows = self.frame.as_ref().map_or(1, |f| f.rows) as usize;
        let col = (x / cell.0).max(0.) as usize + self.display_col(cell);
        let row = ((y / cell.1).max(0.) as usize).min(self.visible_rows(cell).saturating_sub(1));
        (row + self.display_row(cell)).min(rows - 1) * cols + col.min(cols - 1)
    }

    /// The program has asked for mouse reports.
    pub fn tracking(&self) -> bool {
        self.frame.as_ref().is_some_and(|f| f.mouse_tracking)
    }

    /// Unlike a selection, a captured release outside the grid must not hit an edge cell.
    pub fn link_at(&self, x: f32, y: f32, cell: (f32, f32)) -> Option<Link> {
        let frame = self.display_frame()?;
        let width = self.rect[2].min((usize::from(frame.cols) - self.display_col(cell)) as f32 * cell.0);
        let height = self.rect[3].min(self.visible_rows(cell).min(frame.rows as usize) as f32 * cell.1);
        if !(0.0..width).contains(&x) || !(0.0..height).contains(&y) {
            return None;
        }
        let cols = usize::from(frame.cols);
        let at = |i: usize| &frame.cells[i / cols][i % cols];
        let mut hit = self.index(x, y, cell);
        if at(hit).spacer_tail {
            hit = hit.checked_sub(1)?;
        }
        // Only Rex knows the target and cell range behind an OSC 8 label.
        if at(hit).link.is_some() {
            return frame.link_at(hit).filter(|l| crate::links::web_url(&l.uri));
        }

        // Scan the same whole token as chat, not a substring of a path or another
        // scheme. Rex exposes outgoing wraps, not a continuation flag for row zero.
        let joins_next = |i: usize| i % cols != cols - 1 || frame.wrapped.get(i / cols) == Some(&true);
        if at(hit).text.is_empty() {
            return None;
        }
        let boundary = |i| {
            let c = at(i);
            if c.spacer_tail {
                return false;
            }
            if !c.text.is_empty() {
                return c.text.starts_with(crate::links::boundary);
            }
            // Ghostty pads the last column when a wide glyph has to wrap.
            !(i % cols == cols - 1 && joins_next(i)
                && frame.cells.get(i / cols + 1).is_none_or(|row| row.get(1).is_some_and(|c| c.spacer_tail)))
        };
        let mut start = hit;
        while start > 0 && joins_next(start - 1) && !boundary(start - 1) {
            start -= 1;
        }
        let mut token = String::new();
        let mut offsets = Vec::new();
        let mut i = start;
        while !boundary(i) {
            if at(i).spacer_tail {
                offsets.push(*offsets.last()?);
            } else {
                offsets.push(token.len());
                token.push_str(&at(i).text);
            }
            if !joins_next(i) {
                break;
            }
            i += 1;
            if i == frame.cells.len() * cols {
                return None; // The unseen continuation could change the host.
            }
        }
        let byte = *offsets.get(hit - start)?;
        let range = crate::links::plain_links(&token).into_iter().find(|r| r.contains(&byte))?;
        let first = start + offsets.partition_point(|&n| n < range.start);
        let last = start + offsets.partition_point(|&n| n < range.end) - 1;
        if (first..=last).any(|i| at(i).link.is_some()) {
            return None;
        }
        let uri = url::Url::parse(&token[range]).ok()?.into();
        Some(Link { start: first, end: last, uri })
    }

    /// The server's cell (column, row) under a point in the grid's own coordinates, clamped
    /// to the grid, so a drag past the edge reports the edge cell.
    pub fn cell_at(&self, x: f32, y: f32, cell: (f32, f32)) -> (u16, u16) {
        let cols = self.frame.as_ref().map_or(1, |f| f.cols).max(1);
        let rows = self.frame.as_ref().map_or(1, |f| f.rows).max(1);
        let col = (x / cell.0).floor().max(0.) as usize + self.display_col(cell);
        let row = (y / cell.1).floor().max(0.) as usize + self.display_row(cell);
        (
            col.min(cols as usize - 1) as u16,
            row.min(rows as usize - 1) as u16,
        )
    }

    /// One mouse report. Shift never goes along: it is the local-selection override, and a
    /// Shift press leaves the server's button reporting stuck for the block.
    pub fn send_mouse(&mut self, action: &str, button: Option<&str>, at: (u16, u16), mods: Mods) {
        let mut payload = json!({
            "action": action,
            "x": at.0,
            "y": at.1,
            "mods": keys::mods(Mods { shift: false, ..mods }),
        });
        if let Some(button) = button {
            payload["button"] = json!(button);
        }
        self.mouse_cell = Some(at);
        self.send(Command::Mouse(payload));
    }

    /// Route whole wheel lines to the program or local history. Shift always stays local.
    pub fn scroll_wheel(&mut self, at: (u16, u16), lines: i32, shift: bool) {
        if lines == 0 {
            return;
        }
        if !shift && self.status().live {
            if self.tracking() {
                self.send_wheel(at, lines);
                return;
            }
            if self
                .frame
                .as_ref()
                .is_some_and(|f| f.alt_screen && f.alternate_scroll)
            {
                let key = if lines < 0 { "up" } else { "down" };
                if let Some(payloads) = keys::synthesize(key) {
                    // Use ordinary key input so server bindings and terminal key modes apply.
                    // Match the mouse-report limit for a single large wheel event.
                    for _ in 0..lines.unsigned_abs().min(8) {
                        for payload in &payloads {
                            self.send(Command::Key(payload.clone()));
                        }
                    }
                }
                return;
            }
        }
        self.send(Command::Scroll(lines as isize));
    }

    /// A wheel turn of whole lines at a cell: negative scrolls up, positive down.
    pub fn send_wheel(&mut self, at: (u16, u16), lines: i32) {
        let step = lines.signum();
        for _ in 0..lines.unsigned_abs().min(8) {
            self.send(Command::Wheel(
                json!({"x": at.0, "y": at.1, "delta_x": 0, "delta_y": step}),
            ));
        }
    }

    pub fn begin_selection(&mut self, index: usize, clicks: u32) {
        self.selection_unit = match clicks {
            0 | 1 => SelectionUnit::Cell,
            2 => SelectionUnit::Word,
            _ => SelectionUnit::Line,
        };
        self.selection_anchor = self
            .frame
            .as_ref()
            .and_then(|f| f.selection_range(index, self.selection_unit));
        // A focus click alone must not copy the character under the pointer.
        self.selection = (self.selection_unit != SelectionUnit::Cell)
            .then_some(self.selection_anchor)
            .flatten();
    }

    pub fn extend_selection(&mut self, index: usize) {
        let Some(anchor) = self.selection_anchor else {
            return;
        };
        let Some(target) = self
            .frame
            .as_ref()
            .and_then(|f| f.selection_range(index, self.selection_unit))
        else {
            return;
        };
        self.selection = if self.selection_unit == SelectionUnit::Cell && anchor == target {
            None
        } else {
            Some((anchor.0.min(target.0), anchor.1.max(target.1)))
        };
    }

    pub fn selection_event(
        &mut self,
        phase: rex_client::terminal::selection::Phase,
        x: f32,
        y: f32,
        cell: (f32, f32),
    ) {
        use rex_client::terminal::selection::{Geometry, Input, Phase};
        let index = self.index(x, y, cell);
        let cols = usize::from(self.frame.as_ref().map_or(1, |f| f.cols));
        let cell_width = cell.0.ceil().max(1.) as u32;
        // Ghostty uses an integer cell width to choose which half of the cell was
        // hit. Keep the pointer in that same coordinate system, including its
        // fractional progress across the cell.
        let x = (f64::from(x) / f64::from(cell.0) + self.display_col(cell) as f64) * f64::from(cell_width);
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.copy_wanted = None;
        let input = Input {
            generation: self.restore_generation,
            revision: self.selection_revision,
            phase,
            at: ((index % cols) as u16, (index / cols) as u16),
            position: (x, f64::from(y)),
            geometry: Geometry {
                columns: cols as u32,
                cell_width,
                padding_left: 0,
                screen_height: self.rect[3].ceil().max(1.) as u32,
            },
        };
        self.selecting = matches!(phase, Phase::Down(_) | Phase::Move);
        self.last_selection_input = Some(input);
        self.send(Command::Selection(input));
    }

    pub fn end_selection(&mut self) {
        self.copy_wanted = None;
        self.primary_press = None;
        if self.selecting
            && let Some(mut input) = self.last_selection_input
        {
            self.selection_revision = self.selection_revision.wrapping_add(1);
            input.revision = self.selection_revision;
            input.phase = rex_client::terminal::selection::Phase::Up;
            self.send(Command::Selection(input));
        }
        self.selecting = false;
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.selection_anchor = None;
        self.selecting = false;
        self.copy_wanted = None;
        if let Some(mut input) = self.last_selection_input.take() {
            self.selection_revision = self.selection_revision.wrapping_add(1);
            input.revision = self.selection_revision;
            input.phase = rex_client::terminal::selection::Phase::Clear;
            self.send(Command::Selection(input));
        }
    }

    /// Select everything the terminal holds, scrollback included. The pane's worker makes
    /// the selection on its terminal, so the marked rows and the text to copy arrive with
    /// its next frame; until then nothing is selected.
    pub fn select_all(&mut self) {
        let input = self.selection_all_input(true);
        self.send(Command::Selection(input));
    }

    fn selection_all_input(&mut self, all: bool) -> rex_client::terminal::selection::Input {
        use rex_client::terminal::selection::{Geometry, Input, Phase};
        self.selection = None;
        self.selection_anchor = None;
        self.selecting = false;
        self.copy_wanted = None;
        self.selection_revision = self.selection_revision.wrapping_add(1);
        let input = Input {
            generation: self.restore_generation,
            revision: self.selection_revision,
            phase: if all { Phase::All } else { Phase::Clear },
            at: (0, 0),
            position: (0., 0.),
            geometry: Geometry {
                columns: u32::from(self.frame.as_ref().map_or(1, |f| f.cols)),
                cell_width: 1,
                padding_left: 0,
                screen_height: self.rect[3].ceil().max(1.) as u32,
            },
        };
        // Kept so that the next click, or anything else that clears, reaches the worker.
        self.last_selection_input = all.then_some(input);
        input
    }

    /// Whether `copy_text` has text to give, without building it.
    pub fn has_selection(&self) -> bool {
        match (self.selection, &self.frame) {
            (Some(_), Some(frame)) => {
                frame.selection_revision != self.selection_revision
                    || frame.selection_text.as_ref().is_some_and(|t| !t.is_empty())
            }
            _ => false,
        }
    }

    pub fn copy_text(&self) -> Option<String> {
        let (a, b) = self.selection?;
        let frame = self.frame.as_ref()?;
        if frame.selection_revision == self.selection_revision {
            return frame.selection_text.as_ref().map(ToString::to_string);
        }
        Some(frame.selected_text(a, b))
    }

    /// The pointer has just finished a selection (its release was the last selection event):
    /// ask for its text once, when the frame that carries it arrives. Anything that changes
    /// or clears the selection before then withdraws the request.
    pub fn want_selected_text(&mut self) {
        self.copy_wanted = Some(self.selection_revision);
    }

    /// The text asked for with [`Term::want_selected_text`], the one time its frame is here.
    /// A click that selected nothing gives none.
    pub fn take_selected_text(&mut self) -> Option<String> {
        let frame = self.frame.as_ref()?;
        if self.copy_wanted != Some(frame.selection_revision) {
            return None;
        }
        self.copy_wanted = None;
        frame
            .selection_text
            .as_ref()
            .filter(|text| !text.is_empty())
            .map(ToString::to_string)
    }

    /// Have this pane draw `shape` until its program asks for a cursor of its own. The
    /// pane's worker is told only when the shape changes, so a pane left at the block it
    /// starts with is sent nothing.
    pub fn set_cursor_style(&mut self, shape: CursorShape) {
        if self.cursor_style != shape {
            self.cursor_style = shape;
            self.send(Command::CursorStyle(shape));
        }
    }
}

/// How the cursor draws: owning the keyboard (the shape the program asked for, a filled block
/// by default), visible but not (hollow), or not at all.
#[derive(Clone, Copy, Hash, PartialEq)]
pub enum CursorLook {
    Block,
    Hollow,
}

fn hash_cell(cell: &Cell, h: &mut DefaultHasher) {
    cell.text.hash(h);
    (cell.fg, cell.bg, cell.underline_color, cell.spacer_tail).hash(h);
    let s = &cell.style;
    (
        s.bold,
        s.italic,
        s.faint,
        s.strikethrough,
        s.underline,
        s.overline,
    )
        .hash(h);
}

#[derive(Clone, Copy, PartialEq)]
struct RunStyle {
    fg: u32,
    bold: bool,
    italic: bool,
    faint: bool,
    underline: Underline,
    /// None draws the underline in `fg`.
    underline_color: Option<u32>,
    overline: bool,
    strike: bool,
}
impl RunStyle {
    /// `default_bg` is the server's default background, which draws as `body` wherever it
    /// shows (inverse video's foreground included).
    fn of(cell: &Cell, default_bg: u32, body: u32) -> Self {
        let s = &cell.style;
        let tint = |c: u32| if c == default_bg { body } else { c };
        Self {
            // Faint text is pre-mixed toward its cell in sRGB.
            fg: if s.faint {
                mix(tint(cell.fg), tint(cell.bg), 0.65)
            } else {
                tint(cell.fg)
            },
            bold: s.bold,
            italic: s.italic,
            faint: s.faint,
            underline: s.underline,
            underline_color: cell.underline_color.map(tint),
            overline: s.overline,
            strike: s.strikethrough,
        }
    }
}

fn glyph_run(content: String, style: RunStyle, x: f32, y: f32, m: &Metrics) -> El {
    let font = face(m, style.bold, style.italic);
    let color = rgb(style.fg);
    let len = content.len();
    let mut e = text(content);
    if style.strike {
        e = e.strike(0, len, Some(color));
    }
    e.nowrap().font(font).color(color).absolute(x + m.inset, y)
}

/// (ASCII character, bold, italic, grid style, cell width, fonts) → advances one cell.
type FitCache = std::collections::HashMap<(char, bool, bool, u64, u32, u64), bool>;

thread_local! {
    /// Even ASCII needs a width check: the grid can be set in a proportional font.
    static FITS: std::cell::RefCell<FitCache> = Default::default();
}

/// The grid's style for text a program marked bold or italic, where those are drawn.
fn face(m: &Metrics, bold: bool, italic: bool) -> TextStyle {
    let mut font = m.style;
    if bold && m.bold {
        font.weight = 700.;
    }
    if italic && m.italic {
        font = font.italic();
    }
    font
}

fn fits_cell(ch: char, bold: bool, italic: bool, m: &Metrics) -> bool {
    let (bold, italic) = (bold && m.bold, italic && m.italic);
    let fits = || {
        let mut utf8 = [0; 4];
        let advance = rune::text::advance(ch.encode_utf8(&mut utf8), face(m, bold, italic));
        (advance - m.cell.0).abs() < 0.01
    };
    // Fallback arrival clears Rune's row memos but doesn't advance font_epoch().
    if !ch.is_ascii() {
        return fits();
    }
    let mut style = DefaultHasher::new();
    m.style.hash(&mut style);
    let key = (
        ch,
        bold,
        italic,
        style.finish(),
        m.cell.0.to_bits(),
        rune::text::font_epoch(),
    );
    FITS.with_borrow_mut(|cache| *cache.entry(key).or_insert_with(fits))
}

/// One text element for a run of single-cell characters starting at column `col`, with a span
/// per style change, so colours and weights never add elements.
struct Segment {
    col: usize,
    text: String,
    spans: Vec<Span>,
    strikes: Vec<(usize, usize, u32)>,
    style: Option<RunStyle>,
    start: usize,
}

impl Segment {
    fn new(col: usize) -> Self {
        Self {
            col,
            text: String::new(),
            spans: Vec::new(),
            strikes: Vec::new(),
            style: None,
            start: 0,
        }
    }
    fn close_span(&mut self) {
        if let Some(style) = self.style.take() {
            let end = self.text.len();
            if end > self.start {
                let color = rgb(style.fg);
                let mut span = Span::new(self.start, end);
                span.color = Some(color);
                if style.bold {
                    span.weight = Some(700.);
                }
                span.italic = style.italic;
                self.spans.push(span);
                if style.strike {
                    self.strikes.push((self.start, end, style.fg));
                }
            }
        }
    }
    fn push(&mut self, text: &str, style: RunStyle) {
        if self.style != Some(style) {
            self.close_span();
            self.style = Some(style);
            self.start = self.text.len();
        }
        self.text.push_str(text);
    }
    fn finish(mut self, m: &Metrics) -> Option<El> {
        self.close_span();
        // Trailing blanks need no glyph: underlines and overlines are drawn on their own.
        while self.text.ends_with(' ')
            && !self.strikes.iter().any(|&(_, e, _)| e == self.text.len())
        {
            self.text.pop();
            if let Some(last) = self.spans.last_mut() {
                last.end = last.end.min(self.text.len() as u32);
                if last.end <= last.start {
                    self.spans.pop();
                }
            }
        }
        if self.text.trim().is_empty() && self.strikes.is_empty() {
            return None;
        }
        let mut e = rich(self.text, self.spans)
            // The server owns line breaks. Fractional-DPI rounding must not wrap a run again.
            .nowrap()
            .font(m.style)
            .absolute(self.col as f32 * m.cell.0 + m.inset, 0.);
        for (a, b, fg) in self.strikes {
            e = e.strike(a, b, Some(rgb(fg)));
        }
        Some(e)
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq)]
enum RowPass {
    All,
    Background,
    Text,
}

/// What the client marks on a row itself, as inclusive columns: the selection, and search
/// matches with whether each is the selected match.
#[derive(Default, Hash)]
struct Marks<'a> {
    selection: Option<(usize, usize)>,
    /// Which corners of the row's selection are outer corners of the whole selection, so
    /// they can be rounded: top-left, top-right, bottom-right, bottom-left.
    corners: [bool; 4],
    search: &'a [(usize, usize, bool)],
}

/// The outer corners of one row's selection `on`, given the rows above and below it: a
/// corner the neighbouring row's selection runs past stays square, so a selection of
/// several rows reads as one shape.
fn selection_corners(
    on: (usize, usize),
    above: Option<(usize, usize)>,
    below: Option<(usize, usize)>,
) -> [bool; 4] {
    let open =
        |row: Option<(usize, usize)>, col: usize| !row.is_some_and(|(a, b)| (a..=b).contains(&col));
    [
        open(above, on.0),
        open(above, on.1),
        open(below, on.1),
        open(below, on.0),
    ]
}

/// How the selection is drawn, from Settings → Terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SelectionLook {
    pub foreground: SelectionColor,
    pub background: SelectionColor,
    pub rounded: bool,
}
impl Default for SelectionLook {
    fn default() -> Self {
        Self::of(&Default::default())
    }
}
impl SelectionLook {
    pub fn of(config: &TerminalConfig) -> Self {
        Self {
            foreground: config.selection_foreground,
            background: config.selection_background,
            rounded: config.selection_rounded,
        }
    }
}

/// A selected cell's fill and text colour. `text` is the cell's text as it draws unselected
/// and `ground` its background (the default background already as the pane's own).
fn selected_colors(colors: &TermColors, text: u32, ground: u32) -> (u32, u32) {
    let look = colors.selection;
    let fill = match look.background {
        SelectionColor::Theme => colors.selection_bg,
        SelectionColor::CellForeground => text,
        SelectionColor::CellBackground => ground,
    };
    let ink = match look.foreground {
        SelectionColor::Theme => colors.selection_fg.unwrap_or(text),
        SelectionColor::CellForeground => text,
        SelectionColor::CellBackground => ground,
    };
    // A cell colour on either side can leave text in the colour of its fill (Cell
    // foreground as the background, under text that keeps its own): the text takes the
    // cell's other colour, which is what makes that choice the classic inverse selection.
    let cells =
        look.background != SelectionColor::Theme || look.foreground != SelectionColor::Theme;
    if cells && ink == fill && text != ground {
        (fill, if fill == ground { text } else { ground })
    } else {
        (fill, ink)
    }
}

/// The server's default background for a row and the colour this client draws it as.
#[derive(Clone, Copy)]
struct RowBg {
    frame: u32,
    body: u32,
}

#[cfg(test)]
fn row_el(cells: &[Cell], y: f32, frame_bg: u32, sel: Option<(usize, usize)>, m: &Metrics) -> El {
    let marks = Marks {
        selection: sel,
        corners: [true; 4],
        ..Marks::default()
    };
    let colors = TermColors::default();
    let bg = RowBg {
        frame: frame_bg,
        body: colors.body(frame_bg, false),
    };
    row_pass(cells, y, bg, &marks, m, RowPass::All, &colors)
}

fn row_pass(
    cells: &[Cell],
    y: f32,
    bg: RowBg,
    marks: &Marks<'_>,
    m: &Metrics,
    pass: RowPass,
    colors: &TermColors,
) -> El {
    let RowBg {
        frame: frame_bg,
        body,
    } = bg;
    let (cw, ch) = m.cell;
    let sel = marks.selection;
    // Memoized rows are flattened on their own, so each says again that it never animates:
    // otherwise a glyph run that leaves a changed row fades out over its replacement.
    let mut row = el()
        .w_full()
        .h(ch)
        .absolute(0., y)
        .instant_changes()
        .motion(STILL);
    // Images below text belong between the background and glyph passes.
    if pass != RowPass::Text {
        let mut start = 0;
        while start < cells.len() {
            let bg = cells[start].bg;
            let mut end = start + 1;
            while end < cells.len() && cells[end].bg == bg {
                end += 1;
            }
            if bg != frame_bg {
                row = row.child(
                    el().absolute(start as f32 * cw, 0.)
                        .size((end - start) as f32 * cw, ch)
                        .fill(rgb(bg)),
                );
            }
            start = end;
        }
        for &(a, b, selected) in marks.search {
            let mark = el()
                .absolute(a as f32 * cw, 0.)
                .size((Term::match_end(cells, b) - a) as f32 * cw, ch)
                .radius(SEARCH_RADIUS);
            let tone = rgb(colors.search_match);
            // An unselected match keeps the terminal's own text, so its tint stays light
            // enough for dim text and an outline carries the mark.
            row = row.child(if selected {
                mark.fill(tone.alpha(SEARCH_CURRENT))
            } else {
                mark.fill(tone.alpha(SEARCH_MATCH))
                    .border(1., tone.alpha(SEARCH_OUTLINE))
            });
        }
        if let Some((a, b)) = sel {
            // One shape per run of cells that fill alike: the whole span with the theme's
            // colour, shorter runs when the fill is each cell's own.
            let b = b.min(cells.len().saturating_sub(1));
            let fill_at = |col: usize| {
                let style = RunStyle::of(&cells[col], frame_bg, body);
                selected_colors(colors, style.fg, ground_of(&cells[col], frame_bg, body)).0
            };
            let radius = if colors.selection.rounded {
                SELECTION_RADIUS.min(ch / 2.)
            } else {
                0.
            };
            let round = |on: bool| if on { radius } else { 0. };
            let mut start = a;
            while start <= b && start < cells.len() {
                let fill = fill_at(start);
                let mut end = start + 1;
                while end <= b && fill_at(end) == fill {
                    end += 1;
                }
                let (first, last) = (start == a, end > b);
                let [tl, tr, br, bl] = marks.corners;
                row = row.child(
                    el().absolute(start as f32 * cw, 0.)
                        .size((end - start) as f32 * cw, ch)
                        .corners([
                            round(first && tl),
                            round(last && tr),
                            round(last && br),
                            round(first && bl),
                        ])
                        .fill(rgb(fill)),
                );
                start = end;
            }
        }
    }
    if pass == RowPass::Background {
        return row;
    }
    // Selected text takes the theme's selection foreground, decorations included. The selected
    // search match, where the selection is not over it, takes the text colour of its mark: the
    // mark is too light for the terminal's own.
    let style_at = |col: usize| {
        let mut style = RunStyle::of(&cells[col], frame_bg, body);
        style.bold &= m.bold;
        style.italic &= m.italic;
        if sel.is_some_and(|(a, b)| (a..=b).contains(&col)) {
            let ground = ground_of(&cells[col], frame_bg, body);
            style.fg = selected_colors(colors, style.fg, ground).1;
        } else if marks
            .search
            .iter()
            .any(|&(a, b, selected)| selected && (a..=b).contains(&col))
        {
            style.fg = colors.search_text;
        }
        style
    };
    let mut segment: Option<Segment> = None;
    for (col, cell) in cells.iter().enumerate() {
        if cell.spacer_tail || cell.text.starts_with('\u{10eeee}') {
            continue;
        }
        let style = style_at(col);
        let text = if cell.text.is_empty() {
            " "
        } else {
            cell.text.as_str()
        };
        let mut chars = text.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        let wide = cells.get(col + 1).is_some_and(|c| c.spacer_tail);
        if let Some(sprite) = single.and_then(Sprite::of) {
            if let Some(done) = segment.take().and_then(|s| s.finish(m)) {
                row = row.child(done);
            }
            let width = if wide { 2. * cw } else { cw };
            row = sprite.draw(row, col as f32 * cw, (width, ch), m.px, rgb(style.fg));
            continue;
        }
        let fits = !wide && single.is_some_and(|c| fits_cell(c, style.bold, style.italic, m));
        if fits {
            if text == " " && segment.is_none() && !style.strike {
                continue;
            }
            segment
                .get_or_insert_with(|| Segment::new(col))
                .push(text, style);
        } else {
            if let Some(done) = segment.take().and_then(|s| s.finish(m)) {
                row = row.child(done);
            }
            row = row.child(glyph_run(text.to_owned(), style, col as f32 * cw, 0., m));
        }
    }
    if let Some(done) = segment.and_then(|s| s.finish(m)) {
        row = row.child(done);
    }
    // Underlines and overlines in the style and colour the program asked for, rather than
    // the font's single underline, one shape per run of cells that draw them alike.
    let mut start = 0;
    while start < cells.len() {
        let style = style_at(start);
        let mut end = start + 1;
        while end < cells.len() && same_decoration(&style_at(end), &style) {
            end += 1;
        }
        if !cells[start].text.starts_with('\u{10eeee}') {
            let width = (end - start) as f32 * cw;
            // In the text's own line box, so a taller or shorter row keeps them at the text.
            let line = ch - 2. * m.leading;
            let shape = decoration_shape(&style, width, line, m.px);
            if !shape.is_empty() {
                row = row.child(
                    canvas(shape)
                        .absolute(start as f32 * cw, m.leading)
                        .size(width, line),
                );
            }
        }
        start = end;
    }
    row
}

/// A cell's background as it draws: the server's default background as the pane's own.
fn ground_of(cell: &Cell, default_bg: u32, body: u32) -> u32 {
    if cell.bg == default_bg { body } else { cell.bg }
}

fn same_decoration(a: &RunStyle, b: &RunStyle) -> bool {
    (a.underline, a.underline_color, a.overline, a.fg)
        == (b.underline, b.underline_color, b.overline, b.fg)
}

/// A straight line's thickness in points: one point in whole device pixels, as sprites' are.
fn line_thickness(px: f32) -> f32 {
    px.round().max(1.) / px
}

/// The centre of a line that starts on a whole device pixel `top` points down the cell.
fn line_centre(top: f32, px: f32) -> f32 {
    (top * px).round() / px + line_thickness(px) / 2.
}

/// A run's underline (single, double, curly, dotted or dashed) and overline, `width` wide in a
/// cell `height` tall, drawn at `px` device pixels per point.
fn decoration_shape(style: &RunStyle, width: f32, height: f32, px: f32) -> Shape {
    let mut shape = Shape::new();
    let color = rgb(style.underline_color.unwrap_or(style.fg));
    let thick = line_thickness(px);
    let centre = |top: f32| line_centre(top, px);
    let y = centre(height - 2.);
    match style.underline {
        Underline::Single => {
            shape = shape.line([0., y], [width, y], thick, LineCap::Butt, color);
        }
        Underline::Double => {
            let upper = y - (2. * px).round() / px;
            shape = shape
                .line([0., upper], [width, upper], thick, LineCap::Butt, color)
                .line([0., y], [width, y], thick, LineCap::Butt, color);
        }
        Underline::Curly => {
            // Half waves 4 points long, alternately below and above the line.
            let mut path = Path::new().move_to([0., y]);
            let (mut x, mut below) = (0., true);
            while x < width {
                let end = (x + 4.).min(width);
                let bend = if below { 1.5 } else { -1.5 };
                path = path.quad_to([(x + end) / 2., y + bend], [end, y]);
                (x, below) = (end, !below);
            }
            shape = shape.stroke_path(&path, thick, LineCap::Round, color);
        }
        Underline::Dotted => {
            let mut x = 0.;
            while x < width {
                shape = shape.line([x, y], [x + 0.1, y], 1.5, LineCap::Round, color);
                x += 3.;
            }
        }
        Underline::Dashed => {
            let mut x = 0.;
            while x < width {
                shape = shape.line(
                    [x, y],
                    [(x + 4.).min(width), y],
                    thick,
                    LineCap::Butt,
                    color,
                );
                x += 7.;
            }
        }
        _ => {}
    }
    if style.overline {
        let y = centre(0.5);
        shape = shape.line([0., y], [width, y], thick, LineCap::Butt, rgb(style.fg));
    }
    shape
}

fn image_el(
    image: &TermImage,
    texture: &rune::Image,
    frame: &Frame,
    m: &Metrics,
    start: usize,
) -> El {
    let p = &image.placement;
    let scale = [
        m.cell.0 / frame.cell_pixels[0].max(1) as f32,
        m.cell.1 / frame.cell_pixels[1].max(1) as f32,
    ];
    let width = p.size[0] as f32 * scale[0];
    let height = p.size[1] as f32 * scale[1];
    let sx = width / p.source[2] as f32;
    let sy = height / p.source[3] as f32;
    el().absolute(
        p.cell[0] as f32 * m.cell.0 + p.offset[0] as f32 * scale[0],
        (p.cell[1] as f32 - start as f32) * m.cell.1 + p.offset[1] as f32 * scale[1],
    )
    .size(width, height)
    .clip_rounded(0.)
    .instant_changes()
    .motion(STILL)
    .child(
        el().absolute(-(p.source[0] as f32) * sx, -(p.source[1] as f32) * sy)
            .size(
                image.pixels.width as f32 * sx,
                image.pixels.height as f32 * sy,
            )
            .pixels(texture.pixels()),
    )
}

pub struct GridLook {
    pub cursor: Option<CursorLook>,
    /// The shape the pane with the keyboard draws whatever its program asked for (Force
    /// style); none draws the frame's own.
    pub cursor_force: Option<CursorShape>,
    /// The terminal owns the input method when this is set, even without a visible cursor.
    pub ime: Option<rune::OptionAsAlt>,
    pub colors: TermColors,
}

/// The colours the client draws in the terminal area itself. The terminal's own colours reach
/// the frame through the server; these are the default background's stand-in and the
/// selection, cursor-text and search colours, which the protocol has no field for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TermColors {
    /// The declared theme's background, else the card.
    pub background: u32,
    pub selection_bg: u32,
    pub selection_fg: Option<u32>,
    /// Where the selection's two colours come from, and its corners.
    pub selection: SelectionLook,
    pub cursor_text: Option<u32>,
    /// Search matches' highlight: the chrome's accent.
    pub search_match: u32,
    /// The selected match's text, over its highlight.
    pub search_text: u32,
    /// Keep a background colour a program set for its pane (OSC 11) instead of substituting
    /// `background`.
    pub keep_program_background: bool,
}
impl Default for TermColors {
    fn default() -> Self {
        Self::of(None, &MIDNIGHT)
    }
}
impl TermColors {
    /// For the theme this client declares, if any, in chrome `palette`.
    pub fn of(theme: Option<&TerminalTheme>, palette: &Palette) -> Self {
        let defaults = TerminalTheme::default();
        let theme = theme.unwrap_or(&defaults);
        Self {
            background: theme.background.unwrap_or(palette.card),
            selection_bg: theme
                .selection_background
                .unwrap_or(palette.terminal_selection),
            selection_fg: theme.selection_foreground,
            selection: SelectionLook::default(),
            cursor_text: theme.cursor_text,
            search_match: palette.accent,
            search_text: palette.on_accent,
            keep_program_background: false,
        }
    }

    /// With the selection drawn as `look` says.
    pub fn with_selection(mut self, look: SelectionLook) -> Self {
        self.selection = look;
        self
    }

    /// Whether a program-set default background (OSC 11) keeps its own colour.
    pub fn with_program_background(mut self, keep: bool) -> Self {
        self.keep_program_background = keep;
        self
    }

    /// What the server's default background `frame_bg` draws as: `frame_bg` when a program
    /// chose it (`from_program`) and `keep_program_background` is on; otherwise `background`
    /// when both are equally dark or light (Rex's built-in black, or another owner's theme),
    /// so a single pane reads as one surface with the chrome; otherwise the server's own, so
    /// the default text drawn for it stays readable. Only that exact colour is replaced, so
    /// explicit backgrounds and inverse video's block keep theirs.
    pub fn body(&self, frame_bg: u32, from_program: bool) -> u32 {
        if self.keep_program_background && from_program {
            frame_bg
        } else if is_light(frame_bg) == is_light(self.background) {
            self.background
        } else {
            frame_bg
        }
    }
}

impl Term {
    /// The fill behind this pane's grid.
    pub fn body(&self, colors: &TermColors) -> u32 {
        self.frame
            .as_ref()
            .map_or(colors.background, |f| colors.body(f.bg, f.bg_from_program))
    }
}

/// The visible rows of `term`'s frame, each memoized by its content.
pub fn grid(key: &str, term: &Term, m: &Metrics, look: GridLook, hovered: Option<&Link>) -> El {
    let (cw, ch) = m.cell;
    let ime_anchor = |x, y, mode| {
        el().key(format!("{key}/ime"))
            .absolute(x, y)
            .size(cw, ch)
            .ime_cursor()
            .ime_purpose(rune::ImePurpose::Terminal)
            .ime_option_as_alt_mode(mode)
    };
    let Some(frame) = term.display_frame() else {
        return el()
            .w_full()
            .h_full()
            .instant_changes()
            .motion(STILL)
            .children(look.ime.map(|mode| ime_anchor(0., 0., mode)));
    };
    let visible = term.visible_rows(m.cell);
    let start = term.display_row(m.cell);
    let colors = &look.colors;
    let body = colors.body(frame.bg, frame.bg_from_program);
    // The terminal owns the selection, so only its own rows are drawn. Guessing the range
    // from the pointer between two of its frames meant a second engine with its own rule:
    // Ghostty leaves out a cell the pointer has not crossed 60% of, and the guess did not,
    // so each pointer event painted the guess and each answer painted over it, a cell under
    // the pointer flickering back and forth for the whole drag.
    let selected_on = |y: usize| frame.selection_rows.get(y).copied().flatten();
    let rows = |mut grid: El, pass: RowPass| {
        for (y, cells) in frame.cells.iter().enumerate().skip(start).take(visible) {
            let selected = selected_on(y);
            let marks = Marks {
                selection: selected,
                corners: selected.map_or([false; 4], |on| {
                    selection_corners(
                        on,
                        y.checked_sub(1).and_then(selected_on),
                        selected_on(y + 1),
                    )
                }),
                search: frame
                    .search
                    .as_ref()
                    .map(|search| search.on_row(y))
                    .unwrap_or_default(),
            };
            let mut h = DefaultHasher::new();
            for cell in cells {
                hash_cell(cell, &mut h);
            }
            (
                &marks,
                frame.bg,
                body,
                cw.to_bits(),
                ch.to_bits(),
                m.px.to_bits(),
                m.style,
                (m.bold, m.italic, m.inset.to_bits(), m.leading.to_bits()),
                pass,
                colors,
            )
                .hash(&mut h);
            let top = (y - start) as f32 * ch;
            let id = format!("{key}/r{}:{pass:?}", y - start);
            let bg = RowBg {
                frame: frame.bg,
                body,
            };
            grid = grid.child(memo(id, h.finish(), || {
                row_pass(cells, top, bg, &marks, m, pass, colors)
            }));
        }
        grid
    };
    let images = |mut grid: El, layer: i32| {
        for (index, image) in frame
            .images
            .iter()
            .enumerate()
            .filter(|(_, image)| image.placement.layer == layer)
        {
            if let Some((_, texture)) = term.images.get(&(Arc::as_ptr(&image.pixels) as usize)) {
                grid = grid.child(
                    image_el(image, texture, frame, m, start).key(format!("{key}/image:{index}")),
                );
            }
        }
        grid
    };
    let mut grid = el()
        .w_full()
        .h_full()
        .clip_rounded(0.)
        .instant_changes()
        .motion(STILL);
    if frame.images.is_empty() {
        grid = rows(grid, RowPass::All);
    } else {
        grid = images(grid, 0);
        grid = rows(grid, RowPass::Background);
        grid = images(grid, 1);
        grid = rows(grid, RowPass::Text);
        grid = images(grid, 2);
    }
    if let Some(link) = hovered {
        for mark in link_marks(key, frame, link, start..start + visible, m, body) {
            grid = grid.child(mark);
        }
    }
    let echo_overlay = (term.local_echo_mode != LocalEcho::Off
        && term.local_echo.has_pending()
        && !term.panel_blocks_input
        && term.search.is_none()
        && look.cursor == Some(CursorLook::Block)
        && frame.copy.is_none()
        && term.preedit.is_empty()
        && term.selection.is_none())
    .then(|| {
        term.local_echo.overlay(
            frame,
            term.local_echo_mode,
            term.echo_latency()?,
            term.echo_now(),
        )
    })
    .flatten();
    let echo_cells = echo_overlay.as_ref().map(|ov| {
        ov.cells
            .iter()
            .enumerate()
            .map(|(i, prediction)| {
                let mut cell =
                    frame.cells[usize::from(ov.row)][usize::from(ov.start_col) + i].clone();
                cell.text.clear();
                if let Some(ch) = prediction.ch {
                    cell.text.push(ch);
                }
                if prediction.underline {
                    cell.style.underline = Underline::Single;
                    cell.underline_color = Some(mix(frame.fg, body, 0.45));
                }
                cell
            })
            .collect::<Vec<_>>()
    });
    if let Some((ov, cells)) = echo_overlay.as_ref().zip(echo_cells.as_ref())
        && (start..start + visible).contains(&usize::from(ov.row))
    {
        let layer = row_pass(
            cells,
            0.,
            RowBg {
                frame: frame.bg,
                body,
            },
            &Marks::default(),
            m,
            RowPass::All,
            colors,
        )
        .key(format!("{key}/local-echo"))
        .inert()
        .fill(rgb(body))
        .absolute(
            f32::from(ov.start_col) * cw,
            (usize::from(ov.row) - start) as f32 * ch,
        )
        .size(cells.len() as f32 * cw, ch);
        grid = grid.child(layer);
    }
    if let Some(view) = frame.copy.filter(|_| term.search.is_none()) {
        let (x, y) = view.cursor;
        if let Some(cursor_look) = look.cursor
            && (y as usize) >= start
            && (y as usize) < start + visible
        {
            let (px, py) = (x as f32 * cw, (y as usize - start) as f32 * ch);
            let width = if view.wide { 2. * cw } else { cw };
            let color = rgb(colors.search_match);
            let shape = match cursor_look {
                CursorLook::Block => CursorShape::Block,
                CursorLook::Hollow => CursorShape::Hollow,
            };
            let cursor =
                cursor_el(shape, (px, py), (width, ch), color).key(format!("{key}/copy-cursor"));
            grid = grid.child(cursor);
            if shape == CursorShape::Block
                && let Some(cell) = frame
                    .cells
                    .get(y as usize)
                    .and_then(|r| r.get(x as usize))
                    .filter(|c| !c.text.is_empty() && !c.text.starts_with('\u{10eeee}'))
            {
                let mut chars = cell.text.chars();
                let single = chars.next().filter(|_| chars.next().is_none());
                if let Some(sprite) = single.and_then(Sprite::of) {
                    let layer = el()
                        .key(format!("{key}/copy-cursor-sprite"))
                        .absolute(px, py)
                        .size(width, ch);
                    grid = grid.child(sprite.draw(
                        layer,
                        0.,
                        (width, ch),
                        m.px,
                        rgb(colors.search_text),
                    ));
                } else {
                    let mut style = RunStyle {
                        fg: colors.search_text,
                        ..RunStyle::of(cell, frame.bg, body)
                    };
                    style.bold &= m.bold;
                    style.italic &= m.italic;
                    grid = grid.child(glyph_run(cell.text.clone(), style, px, py, m));
                }
            }
        }
    } else if let Some((x, y)) = echo_overlay.as_ref().map(|ov| ov.cursor).or(frame.cursor)
        && let Some(cursor_look) = look.cursor
        && (y as usize) >= start
        && (y as usize) < start + visible
    {
        let (px, py) = (x as f32 * cw, (y as usize - start) as f32 * ch);
        let cell = echo_overlay
            .as_ref()
            .zip(echo_cells.as_ref())
            .and_then(|(ov, cells)| {
                (ov.row == y)
                    .then(|| x.checked_sub(ov.start_col))
                    .flatten()
                    .and_then(|col| cells.get(usize::from(col)))
            })
            .or_else(|| frame.cells.get(y as usize).and_then(|r| r.get(x as usize)));
        let color = rgb(frame.cursor_color);
        // A pane without the keyboard always shows a hollow block, whatever the program asked.
        let shape = match cursor_look {
            CursorLook::Block => look.cursor_force.unwrap_or(frame.cursor_shape),
            CursorLook::Hollow => CursorShape::Hollow,
        };
        let cursor = cursor_el(shape, (px, py), m.cell, color).key(format!("{key}/cursor"));
        grid = grid.child(cursor);
        if shape == CursorShape::Block
            && let Some(cell) =
                cell.filter(|c| !c.text.is_empty() && !c.text.starts_with('\u{10eeee}'))
        {
            let style = RunStyle {
                fg: colors
                    .cursor_text
                    .filter(|_| body == colors.background)
                    .unwrap_or(body),
                ..RunStyle::of(cell, frame.bg, body)
            };
            grid = grid.child(glyph_run(cell.text.clone(), style, px, py, m));
        }
    }
    if let Some(option_as_alt) = look.ime {
        let (col, pane_row) = ime_cell(frame, start, visible, term.visible_cols(m.cell));
        let (px, py) = (col as f32 * cw, pane_row as f32 * ch);
        grid = grid.child(ime_anchor(px, py, option_as_alt));
        if !term.preedit.is_empty() {
            let len = term.preedit.len();
            grid = grid.child(
                rich(
                    term.preedit.clone(),
                    vec![Span {
                        underline: Some(rgb(frame.fg)),
                        ..Span::new(0, len)
                    }],
                )
                .key(format!("{key}/preedit"))
                .nowrap()
                .font(m.style)
                .color(rgb(frame.fg))
                .fill(rgb(body))
                .absolute(px, py),
            );
        }
    }
    let shift = term.display_col(m.cell) as f32 * cw;
    if shift > 0. {
        el().w_full().h_full().clip_rounded(0.)
            .child(grid.absolute(-shift, 0.).w(term.rect[2] + shift))
    } else {
        grid
    }
}

/// The cell `(col, pane_row)` inside the visible grid where the IME anchor and inline preedit
/// sit: the terminal's cursor cell clamped to the visible viewport, or the bottom-left visible
/// cell when scrolled away from the cursor.
fn ime_cell(
    frame: &Frame,
    start: usize,
    visible_rows: usize,
    visible_cols: usize,
) -> (usize, usize) {
    let shown_rows = (frame.rows as usize)
        .saturating_sub(start)
        .min(visible_rows.max(1))
        .max(1);
    let max_row = start + shown_rows - 1;
    let max_col = visible_cols.max(1).min((frame.cols as usize).max(1)) - 1;
    match frame.cursor_at {
        Some((x, y)) => (
            (x as usize).min(max_col),
            (y as usize).clamp(start, max_row) - start,
        ),
        None => (0, shown_rows - 1),
    }
}

/// The cursor, `shape` on the cell at `at`.
fn cursor_el(shape: CursorShape, at: (f32, f32), cell: (f32, f32), color: rune::Color) -> El {
    let ((x, y), (cw, ch)) = (at, cell);
    match shape {
        CursorShape::Block => el().absolute(x, y).size(cw, ch).fill(color),
        CursorShape::Bar => el().absolute(x, y).size(2., ch).fill(color),
        CursorShape::Underline => el().absolute(x, y + ch - 2.).size(cw, 2.).fill(color),
        CursorShape::Hollow => el().absolute(x, y).size(cw, ch).border(1., color),
    }
}

/// The link Ctrl+click would open, underlined in its own colour, row by row, over the
/// `rows` on screen.
fn link_marks(
    key: &str,
    frame: &Frame,
    link: &Link,
    rows: std::ops::Range<usize>,
    m: &Metrics,
    body: u32,
) -> Vec<El> {
    let (cw, ch) = m.cell;
    let cols = frame.cols as usize;
    let color = frame
        .cells
        .get(link.start / cols)
        .and_then(|row| row.get(link.start % cols))
        .map_or(frame.fg, |c| RunStyle::of(c, frame.bg, body).fg);
    (link.start / cols..=link.end / cols)
        .filter(|y| rows.contains(y))
        .map(|y| {
            let c0 = if y == link.start / cols {
                link.start % cols
            } else {
                0
            };
            let c1 = if y == link.end / cols {
                link.end % cols
            } else {
                cols - 1
            };
            let width = (c1 + 1 - c0) as f32 * cw;
            el().key(format!("{key}/link{y}"))
                .absolute(c0 as f32 * cw, (y - rows.start) as f32 * ch)
                .size(width, ch)
                .child(
                    el().absolute(0., ch - 2. - m.leading)
                        .size(width, 1.)
                        .fill(rgb(color)),
                )
        })
        .collect()
}
