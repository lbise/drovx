//! The agent: Pi (the `agent` setting) in its own terminal UI, in the Rex session labelled `drovx`
//! (docs/adr/0001). Rex keeps it running when drovx closes, and any other Rex client opens the same
//! session. drovx finds or creates the session with the `rex` CLI off the UI thread, then draws its
//! terminal block from rex-rune's frames: coloured text runs on a fixed monospace grid in the
//! settings' code font and the theme's colours, with scrollback, mouse wheel and selection. Simpler
//! than rex-rune's own pane: no images, box-drawing sprites, links or search.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use rex_rune::connection::{Command, Connection, HostCommand, HostConnection};
use rex_rune::terminal::selection::{Geometry, Input, Phase as Selecting};
use rex_rune::terminal::{Cell, CursorShape, Frame};
use rex_rune::terminal_theme::TerminalTheme;
use rune::{Color, El, KeyEvent, TextStyle, Tx, Waker, el, text};

use crate::keys;
use crate::theme::Theme;

/// The Rex session drovx's agent runs in.
pub const SESSION: &str = "drovx";

pub struct Agent {
    /// Finding or creating the session: its ID, or why there is none.
    starting: Option<Receiver<Result<String, String>>>,
    host: Option<HostConnection>,
    session: Option<String>,
    waker: Option<Waker>,
    pub frame: Option<Arc<Frame>>,
    /// What to show while there is no frame.
    status: String,
    /// The session is gone (the agent quit) or could not start: Enter starts it again.
    pub ended: bool,
    owner: bool,
    asked_control: bool,
    /// The grid's rect in window points, from layout.
    pub rect: [f32; 4],
    sent_size: Option<(u16, u16)>,
    font_size: f32,
    /// The theme declared to Rex, so a change is declared once.
    declared: Option<TerminalTheme>,
    selecting: Option<Input>,
    selection_revision: u64,
    /// Wheel travel not yet a whole line (a trackpad sends a few points at a time).
    wheel_rest: f32,
}

/// `#rrggbb` as Rex's `0xrrggbb`.
fn rgb_u32(hex: &str) -> Option<u32> {
    u32::from_str_radix(hex.strip_prefix('#')?.get(..6)?, 16).ok()
}

/// `0xrrggbb` as Rune's linear colour.
fn color(value: u32) -> Color {
    let channel = |shift: u32| rune::color::srgb_decode(((value >> shift) & 0xff) as f32 / 255.);
    Color { r: channel(16), g: channel(8), b: channel(0), a: 1. }
}

/// The terminal's colours from drovx's theme: its ground is the panels' (`canvas`), its text and
/// ANSI colours the theme's own.
fn terminal_theme(t: &Theme) -> TerminalTheme {
    TerminalTheme {
        background: rgb_u32(&t.hex("canvas")),
        foreground: rgb_u32(&t.hex("text")),
        cursor: t.cursor.as_deref().and_then(rgb_u32).or_else(|| rgb_u32(&t.hex("text"))),
        palette: t.ansi.iter().take(16).enumerate().filter_map(|(i, h)| Some((i as u8, rgb_u32(h)?))).collect(),
        scheme: Some(if t.dark { "dark" } else { "light" }),
        ..Default::default()
    }
}

/// `rex`: on the PATH, else where its installer puts it (a desktop launcher's PATH may lack it).
fn rex() -> std::path::PathBuf {
    let local = crate::home().join(".local/bin/rex");
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("rex").is_file()));
    if on_path || !local.is_file() { "rex".into() } else { local }
}

/// The `drovx` session's ID, created with the agent in it when there is none. Runs `rex`, which
/// starts the local server when it is not running.
fn find_or_create(command: &[String]) -> Result<String, String> {
    let run = |args: &[&str]| -> Result<serde_json::Value, String> {
        let out = std::process::Command::new(rex()).args(args).output().map_err(|e| format!("Cannot run rex ({e}). Is Rex installed?"))?;
        if !out.status.success() {
            return Err(format!("rex {} failed: {}", args[0], String::from_utf8_lossy(&out.stderr).trim()));
        }
        serde_json::from_slice(&out.stdout).map_err(|e| format!("rex {}: unexpected answer ({e})", args[0]))
    };
    let list = run(&["ls", "--json"])?;
    let existing = list["sessions"].as_array().into_iter().flatten().find(|s| s["label"] == SESSION);
    if let Some(id) = existing.and_then(|s| s["session_id"].as_str()) {
        return Ok(id.to_owned());
    }
    let home = crate::home().display().to_string();
    let mut args = vec!["new", SESSION, "--json", "--cwd", &home, "--"];
    args.extend(command.iter().map(String::as_str));
    let created = run(&args)?;
    created["session_id"].as_str().map(str::to_owned).ok_or_else(|| "rex new: no session ID in its answer".into())
}

impl Agent {
    pub fn new(font_size: f32) -> Agent {
        Agent {
            starting: None,
            host: None,
            session: None,
            waker: None,
            frame: None,
            status: String::new(),
            ended: false,
            owner: false,
            asked_control: false,
            rect: [0.; 4],
            sent_size: None,
            font_size,
            declared: None,
            selecting: None,
            selection_revision: 0,
            wheel_rest: 0.,
        }
    }

    /// Finds or creates the session in the background, then connects (on a later `poll`).
    pub fn start(&mut self, command: Vec<String>, waker: Waker) {
        self.status = format!("Starting {}…", command.first().map(String::as_str).unwrap_or("the agent"));
        let (send, receive) = channel();
        let wake = waker.clone();
        std::thread::spawn(move || {
            let _ = send.send(find_or_create(&command));
            wake();
        });
        self.host = None;
        self.session = None;
        self.frame = None;
        self.ended = false;
        self.owner = false;
        self.asked_control = false;
        self.sent_size = None;
        self.starting = Some(receive);
        self.waker = Some(waker);
    }

    pub fn style(&self) -> TextStyle {
        let lh = (self.font_size * 1.4).ceil();
        TextStyle::new(self.font_size, 400.).lh(lh).features("'liga' 0, 'calt' 0").mono()
    }

    /// The cell size: the code face's advance by the line height.
    fn cell(&self) -> (f32, f32) {
        (rune::text::advance("M", self.style()).max(1.), (self.font_size * 1.4).ceil())
    }

    /// Follows the settings' text size and the theme; the block resizes to the new grid.
    pub fn restyle(&mut self, font_size: f32, theme: &Theme) {
        self.font_size = font_size;
        let wanted = terminal_theme(theme);
        if self.declared.as_ref() != Some(&wanted) {
            if let Some(host) = &self.host {
                let _ = host.commands.try_send(HostCommand::Theme(Some(wanted.args())));
            }
            self.declared = Some(wanted);
        }
    }

    fn connection(&self) -> Option<Connection> {
        let model = self.host.as_ref()?.model.lock().ok()?;
        let mut ids: Vec<&String> = model.terminals.keys().collect();
        ids.sort();
        model.terminals.get(*ids.first()?).cloned()
    }

    /// Takes news from the session and the block; true when anything shown changed.
    pub fn poll(&mut self) -> bool {
        if let Some(result) = self.starting.as_ref().and_then(|r| r.try_recv().ok()) {
            self.starting = None;
            match result {
                Ok(id) => self.connect(id),
                Err(e) => {
                    self.status = e;
                    self.ended = true;
                }
            }
            return true;
        }
        let Some(host) = &self.host else { return false };
        let Some(connection) = self.connection() else {
            let (status, gone) = {
                let Ok(m) = host.model.lock() else { return false };
                let gone = m.connected && !m.sessions.is_empty() && !m.sessions.iter().any(|s| Some(&s.session_id) == self.session.as_ref());
                let gone = gone || (m.connected && m.sessions.is_empty());
                (m.status.clone(), gone)
            };
            let changed = status != self.status || gone != self.ended || self.frame.is_some();
            self.status = if gone { "The agent has quit. Press Enter to start it again.".into() } else { status };
            self.ended = gone;
            self.frame = None;
            return changed;
        };
        let (frame, owner, connected) = {
            let Ok(m) = connection.model.lock() else { return false };
            (m.frame.clone(), m.owner, m.connected)
        };
        let changed = self.ended
            || match (&frame, &self.frame) {
                (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                (a, b) => a.is_some() != b.is_some(),
            };
        self.ended = false;
        self.frame = frame;
        self.owner = owner;
        // Only the block's owner sets its size: take control once, as the client that opened it.
        if connected && !owner && !self.asked_control {
            self.asked_control = true;
            let _ = connection.commands.try_send(Command::TakeControl);
        }
        self.resize(&connection);
        changed
    }

    fn connect(&mut self, session: String) {
        let endpoint = rex_rune::transport::local_endpoint();
        let theme = self.declared.as_ref().map(TerminalTheme::args);
        let host = HostConnection::spawn(endpoint, Some(session.clone()), None, None, true, theme);
        if let Some(waker) = self.waker.clone() {
            let wake = host.wake.clone();
            std::thread::spawn(move || {
                while wake.recv().is_ok() {
                    waker();
                }
            });
        }
        self.status = "Connecting to Rex…".into();
        self.session = Some(session);
        self.host = Some(host);
    }

    fn resize(&mut self, connection: &Connection) {
        let (cw, ch) = self.cell();
        if !self.owner || self.rect[2] <= 0. || self.rect[3] <= 0. {
            return;
        }
        let cols = (self.rect[2] / cw).floor().clamp(1., 1000.) as u16;
        let rows = (self.rect[3] / ch).floor().clamp(1., 1000.) as u16;
        if self.sent_size != Some((cols, rows)) {
            self.sent_size = Some((cols, rows));
            let _ = connection.commands.try_send(Command::Resize(cols, rows, cw.ceil() as u16, ch.ceil() as u16));
        }
    }

    fn send(&self, command: Command) -> bool {
        self.connection().is_some_and(|c| c.commands.try_send(command).is_ok())
    }

    /// A key for the agent. Ctrl+Shift+C copies the selection, Ctrl+Shift+V pastes; Enter starts
    /// the agent again once it has quit. False when nothing took the key.
    pub fn key(&mut self, ev: &KeyEvent, tx: &mut Tx, command: &[String]) -> bool {
        let letter = |c: &str| matches!(&ev.key, rune::Key::Text(t) if t.eq_ignore_ascii_case(c));
        if ev.mods.ctrl && ev.mods.shift && letter("c") {
            if let Some(text) = self.frame.as_ref().and_then(|f| f.selection_text.clone()) {
                tx.copy(text.to_string());
            }
            return true;
        }
        if ev.mods.ctrl && ev.mods.shift && letter("v") {
            tx.request_paste();
            return true;
        }
        if self.ended {
            if ev.key == rune::Key::Enter
                && let Some(waker) = self.waker.clone()
            {
                self.start(command.to_vec(), waker);
                return true;
            }
            return false;
        }
        // The physical key and its unshifted character name a key Rex has no text name for (`!`).
        let Some(payload) = keys::payload(ev, tx.physical_key(), tx.key_base(), keys::Action::Press) else { return false };
        self.clear_selection();
        self.send(Command::Key(payload))
    }

    pub fn paste(&self, text: &str) {
        self.send(Command::Paste(text.to_owned()));
    }

    /// A wheel turn over the grid: to the program when it asks for the mouse, as arrow keys in a
    /// full-screen program that wants them, else through the scrollback.
    pub fn wheel(&mut self, dy: f32, x: f32, y: f32) {
        let (cw, ch) = self.cell();
        self.wheel_rest -= dy;
        let lines = (self.wheel_rest / ch).trunc() as i32;
        if lines == 0 {
            return;
        }
        self.wheel_rest -= lines as f32 * ch;
        let Some(frame) = &self.frame else { return };
        if frame.mouse_tracking {
            let at = json_at(x, y, (cw, ch));
            for _ in 0..lines.unsigned_abs().min(8) {
                self.send(Command::Wheel(serde_json::json!({"x": at.0, "y": at.1, "delta_x": 0, "delta_y": lines.signum()})));
            }
        } else if frame.alt_screen && frame.alternate_scroll {
            let Some(keys) = keys::synthesize(if lines < 0 { "up" } else { "down" }) else { return };
            for _ in 0..lines.unsigned_abs().min(8) {
                for k in &keys {
                    self.send(Command::Key(k.clone()));
                }
            }
        } else {
            self.send(Command::Scroll(lines as isize));
        }
    }

    /// A drag over the grid selects; the library keeps the selection on the text as it scrolls.
    pub fn select(&mut self, phase: rune::Phase, x: f32, y: f32) {
        let Some(frame) = &self.frame else { return };
        let (cw, ch) = self.cell();
        let Some(generation) = self.connection().and_then(|c| c.model.lock().ok().map(|m| m.restore_generation)) else { return };
        let cell_width = cw.ceil().max(1.) as u32;
        self.selection_revision += 1;
        let at = json_at(x, y, (cw, ch));
        let input = Input {
            generation,
            revision: self.selection_revision,
            phase: match phase {
                rune::Phase::Down => Selecting::Down(1),
                rune::Phase::Move => Selecting::Move,
                rune::Phase::Up => Selecting::Up,
            },
            at: (at.0.min(frame.cols.saturating_sub(1)), at.1.min(frame.rows.saturating_sub(1))),
            position: (f64::from(x) * f64::from(cell_width) / f64::from(cw), f64::from(y)),
            geometry: Geometry { columns: u32::from(frame.cols), cell_width, padding_left: 0, screen_height: self.rect[3].ceil().max(1.) as u32 },
        };
        self.selecting = Some(input);
        self.send(Command::Selection(input));
    }

    fn clear_selection(&mut self) {
        if let Some(mut input) = self.selecting.take() {
            self.selection_revision += 1;
            input.revision = self.selection_revision;
            input.phase = Selecting::Clear;
            self.send(Command::Selection(input));
        }
    }

    pub fn view(&self, t: &Theme) -> El {
        let Some(frame) = &self.frame else {
            let mut status = text(self.status.clone()).color(t.c("muted")).max_w(560.);
            if self.ended {
                status = status.color(t.c("text"));
            }
            return el().w_full().h_full().fill(t.c("canvas")).center().padding(24.).child(status);
        };
        let (cw, ch) = self.cell();
        let mut grid = el().w_full().h_full().fill(color(frame.bg)).clip_soft(0.);
        let selected = t.c("accent-bg");
        for (y, cells) in frame.cells.iter().enumerate() {
            let selection = frame.selection_rows.get(y).copied().flatten();
            grid = grid.child(row(self, cells, y as f32 * ch, frame.bg, (cw, ch), selection.map(|s| (s, selected))));
        }
        if let Some((x, y)) = frame.cursor {
            let (x, y) = (x as f32 * cw, y as f32 * ch);
            let c = color(frame.cursor_color);
            let cursor = match frame.cursor_shape {
                CursorShape::Bar => el().absolute(x, y).size(2., ch).fill(c),
                CursorShape::Underline => el().absolute(x, y + ch - 2.).size(cw, 2.).fill(c),
                CursorShape::Hollow => el().absolute(x, y).size(cw, ch).border(1., c),
                CursorShape::Block => el().absolute(x, y).size(cw, ch).fill(c.alpha(0.6)),
            };
            grid = grid.child(cursor);
        }
        grid
    }
}

/// The cell under a point of the grid.
fn json_at(x: f32, y: f32, (cw, ch): (f32, f32)) -> (u16, u16) {
    ((x / cw).floor().clamp(0., 999.) as u16, (y / ch).floor().clamp(0., 999.) as u16)
}

/// Whether a glyph draws one cell wide in the code font, so it can join a run: ASCII and box
/// drawing. Others (wide, symbols the font may lack) are placed alone at their column, so a
/// fallback face's different width never shifts the rest of the row.
fn joins_runs(glyph: &str) -> bool {
    glyph.chars().all(|c| c.is_ascii() || ('\u{2500}'..='\u{259f}').contains(&c))
}

/// One row: the selection and each run of a non-default background, then a text element per run
/// of cells with the same look, placed at its first column.
fn row(a: &Agent, cells: &[Cell], y: f32, default_bg: u32, (cw, ch): (f32, f32), selection: Option<((usize, usize), Color)>) -> El {
    let mut row = el().w_full().h(ch).absolute(0., y);
    let mut start = 0;
    while start < cells.len() {
        let bg = cells[start].bg;
        let mut end = start + 1;
        while end < cells.len() && cells[end].bg == bg {
            end += 1;
        }
        if bg != default_bg {
            row = row.child(el().absolute(start as f32 * cw, 0.).size((end - start) as f32 * cw, ch).fill(color(bg)));
        }
        start = end;
    }
    if let Some(((from, to), fill)) = selection {
        row = row.child(el().absolute(from as f32 * cw, 0.).size((to + 1 - from) as f32 * cw, ch).fill(fill));
    }
    type Look = (u32, bool, bool, bool, bool);
    let draw = |row: El, col: usize, look: Look, content: String| {
        if content.trim().is_empty() && !look.4 {
            return row;
        }
        let (fg, bold, italic, faint, underline) = look;
        let mut font = a.style();
        if bold {
            font.weight = 700.;
        }
        if italic {
            font = font.italic();
        }
        let mut c = color(fg);
        if faint {
            c = c.alpha(0.6);
        }
        let width = content.chars().count() as f32 * cw;
        let mut row = row.child(text(content).nowrap().font(font).color(c).absolute(col as f32 * cw, 0.));
        if underline {
            row = row.child(el().absolute(col as f32 * cw, ch - 2.).size(width, 1.).fill(c));
        }
        row
    };
    let mut run: Option<(usize, Look, String)> = None;
    for (col, cell) in cells.iter().enumerate() {
        if cell.spacer_tail {
            continue;
        }
        let glyph = if cell.text.is_empty() { " " } else { cell.text.as_str() };
        let s = &cell.style;
        let look = (cell.fg, s.bold, s.italic, s.faint, s.underline as i64 != 0);
        if !joins_runs(glyph) {
            if let Some((c, l, content)) = run.take() {
                row = draw(row, c, l, content);
            }
            row = draw(row, col, look, glyph.to_owned());
            continue;
        }
        match &mut run {
            Some((_, l, content)) if *l == look => content.push_str(glyph),
            _ => {
                if let Some((c, l, content)) = run.take() {
                    row = draw(row, c, l, content);
                }
                run = Some((col, look, glyph.to_owned()));
            }
        }
    }
    if let Some((c, l, content)) = run {
        row = draw(row, c, l, content);
    }
    row
}
