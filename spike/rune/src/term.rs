//! One Rex terminal block, drawn from rex-rune's frames: background runs and coloured text runs on
//! a fixed monospace grid. Much simpler than rex-rune's own pane (`src/app/term.rs`): no selection,
//! box-drawing sprites, images, mouse, scrollback or wide-glyph fitting.

use std::sync::Arc;

use rex_rune::connection::{Command, Connection, HostConnection};
use rex_rune::terminal::{Cell, Frame};
use rune::{Color, El, KeyEvent, TextStyle, Waker, el, text};

use crate::keys;

/// Font size of the grid, in points.
const FONT_SIZE: f32 = 14.;

pub struct Pane {
    host: HostConnection,
    /// The block to show; the first terminal of the selected session when not given.
    wanted: Option<String>,
    pub block: Option<String>,
    pub frame: Option<Arc<Frame>>,
    pub status: String,
    owner: bool,
    asked_control: bool,
    /// The grid's rect in window points, from layout.
    pub rect: [f32; 4],
    sent_size: Option<(u16, u16)>,
}

pub fn style() -> TextStyle {
    TextStyle::new(FONT_SIZE, 400.).lh((FONT_SIZE * 1.4).ceil()).features("'liga' 0, 'calt' 0").mono()
}

/// The cell size: the mono face's advance by the line height.
pub fn cell() -> (f32, f32) {
    let style = style();
    (rune::text::advance("M", style).max(1.), (FONT_SIZE * 1.4).ceil())
}

fn rgb(value: u32) -> Color {
    let channel = |shift: u32| rune::color::srgb_decode(((value >> shift) & 0xff) as f32 / 255.);
    Color { r: channel(16), g: channel(8), b: channel(0), a: 1. }
}

impl Pane {
    pub fn connect(endpoint: String, session: Option<String>, block: Option<String>) -> Pane {
        let host = HostConnection::spawn(endpoint, session, None, block.clone(), true, None);
        Pane {
            host,
            wanted: block,
            block: None,
            frame: None,
            status: "Connecting…".into(),
            owner: false,
            asked_control: false,
            rect: [0.; 4],
            sent_size: None,
        }
    }

    /// Wakes the UI whenever the host worker has news (its terminals' frames included).
    pub fn wake_on_changes(&self, waker: Waker) {
        let wake = self.host.wake.clone();
        std::thread::spawn(move || {
            while wake.recv().is_ok() {
                waker();
            }
        });
    }

    fn connection(&self) -> Option<(String, Connection)> {
        let model = self.host.model.lock().ok()?;
        match &self.wanted {
            Some(id) => model.terminals.get(id).map(|c| (id.clone(), c.clone())),
            None => {
                let mut ids: Vec<_> = model.terminals.keys().cloned().collect();
                ids.sort();
                let id = ids.into_iter().next()?;
                let c = model.terminals.get(&id)?.clone();
                Some((id, c))
            }
        }
    }

    /// Takes the newest frame; true when anything shown changed.
    pub fn poll(&mut self) -> bool {
        let Some((id, connection)) = self.connection() else {
            let status = self.host.model.lock().map(|m| m.status.clone()).unwrap_or_default();
            let changed = status != self.status;
            self.status = status;
            return changed;
        };
        let (frame, status, owner, connected) = {
            let Ok(m) = connection.model.lock() else { return false };
            (m.frame.clone(), m.status.clone(), m.owner, m.connected)
        };
        let changed = self.block.as_deref() != Some(&id)
            || status != self.status
            || match (&frame, &self.frame) {
                (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                (a, b) => a.is_some() != b.is_some(),
            };
        self.block = Some(id);
        self.frame = frame;
        self.status = status;
        self.owner = owner;
        // Only the block's owner sets its size: take control once, as a client that just opened it.
        if connected && !owner && !self.asked_control {
            self.asked_control = true;
            let _ = connection.commands.try_send(Command::TakeControl);
        }
        self.resize(&connection);
        changed
    }

    fn resize(&mut self, connection: &Connection) {
        let (cw, ch) = cell();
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

    /// Sends a key to the program; false when there is no live terminal or Rex has no name for it.
    pub fn key(&self, ev: &KeyEvent) -> bool {
        let Some((_, connection)) = self.connection() else { return false };
        let Some(payload) = keys::payload(ev, None, None, keys::Action::Press) else { return false };
        connection.commands.try_send(Command::Key(payload)).is_ok()
    }

    pub fn paste(&self, text: String) {
        if let Some((_, connection)) = self.connection() {
            let _ = connection.commands.try_send(Command::Paste(text));
        }
    }

    pub fn view(&self) -> El {
        let Some(frame) = &self.frame else {
            return el().w_full().h_full().fill(rgb(0x1e1e2e)).padding(12.).child(text(self.status.clone()).color(rgb(0xcdd6f4)));
        };
        let (cw, ch) = cell();
        let mut grid = el().w_full().h_full().fill(rgb(frame.bg)).clip_soft(0.);
        for (y, cells) in frame.cells.iter().enumerate() {
            grid = grid.child(row(cells, y as f32 * ch, frame.bg, (cw, ch)));
        }
        if let Some((x, y)) = frame.cursor {
            grid = grid.child(
                el().absolute(x as f32 * cw, y as f32 * ch).size(cw, ch).fill(rgb(frame.cursor_color).alpha(0.7)),
            );
        }
        grid
    }
}

/// One row: a fill per run of cells with the same non-default background, then a text element per
/// run of cells with the same colour and weight, placed at its first column.
fn row(cells: &[Cell], y: f32, default_bg: u32, (cw, ch): (f32, f32)) -> El {
    let mut row = el().w_full().h(ch).absolute(0., y);
    let mut start = 0;
    while start < cells.len() {
        let bg = cells[start].bg;
        let mut end = start + 1;
        while end < cells.len() && cells[end].bg == bg {
            end += 1;
        }
        if bg != default_bg {
            row = row.child(el().absolute(start as f32 * cw, 0.).size((end - start) as f32 * cw, ch).fill(rgb(bg)));
        }
        start = end;
    }
    let mut run: Option<(usize, u32, bool, String)> = None;
    let flush = |row: El, run: Option<(usize, u32, bool, String)>| match run {
        Some((col, fg, bold, content)) if !content.trim().is_empty() => {
            let mut font = style();
            if bold {
                font.weight = 700.;
            }
            row.child(text(content).nowrap().font(font).color(rgb(fg)).absolute(col as f32 * cw, 0.))
        }
        _ => row,
    };
    for (col, cell) in cells.iter().enumerate() {
        if cell.spacer_tail {
            continue;
        }
        let glyph = if cell.text.is_empty() || cell.style.invisible { " " } else { cell.text.as_str() };
        let key = (cell.fg, cell.style.bold);
        match &mut run {
            Some((_, fg, bold, content)) if (*fg, *bold) == key => content.push_str(glyph),
            _ => {
                row = flush(row, run.take());
                run = Some((col, key.0, key.1, glyph.to_owned()));
            }
        }
    }
    flush(row, run)
}
