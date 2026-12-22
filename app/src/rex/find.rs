//! Terminal search. As in rex-rune's src/app/find.rs, Enter walks back through
//! scrollback, newest match first. Rex owns the matches and scrolls the viewport.
use super::term::Term;
use crate::{State, keymap};
use keymap::Action;
use rex_rune::{connection::Command, terminal::Frame};
use std::sync::{Arc, Weak};
use rune::{Cursor, El, Key, TextEdit, TextStyle, Tx, icon, row, text};

#[derive(Clone, Copy, Default)]
enum Corner {
    #[default]
    TopRight,
    BottomRight,
    TopLeft,
    BottomLeft,
}

#[derive(Default)]
pub struct Find {
    corner: Corner,
    pub edit: TextEdit,
    height: f32,
    scan: Option<Scan>,
    id: Arc<()>,
}

// Rex drains commands before its search tick. Hold early steps until the
// worker has published results, never replaying them as new log lines arrive.
#[derive(Default)]
struct Scan {
    seen: Weak<Frame>,
    steps: isize,
    due: Option<f64>,
    last_output: Option<u64>,
    streaming_since: f64,
}

impl Find {
    // request_paste picks its destination at frame end, possibly after Esc.
    // A read belongs to this field only, even if the same pane reopens Find.
    pub fn paste(&self, block: String, tx: &mut Tx) {
        let id = self.id.clone();
        tx.read_clipboard(move |s: &mut State, content, _| {
            if !content.text().is_empty() && s.rex.focused().as_ref() == Some(&block)
                && let Some(term) = s.rex.terms.get_mut(&block)
                && let Some(find) = &mut term.search
                && find.edit.focused && Arc::ptr_eq(&id, &find.id)
            {
                find.edit.set_single_line(true);
                find.edit.paste(content.text());
                term.search_changed();
            }
        });
    }
}

impl Term {
    fn search_changed(&mut self) {
        let Some(find) = &mut self.search else { return };
        let needle = find.edit.text.clone();
        let seen = self.connection.model.lock().unwrap().frame.as_ref().map(Arc::downgrade).unwrap_or_default();
        find.scan = (!needle.is_empty()).then_some(Scan { seen, ..Default::default() });
        if !self.try_send(Command::Search(needle)) {
            self.search.as_mut().unwrap().scan = None;
        }
    }

    fn step(&mut self, older: bool) {
        if let Some(scan) = self.search.as_mut().and_then(|f| f.scan.as_mut()) {
            scan.steps += if older { 1 } else { -1 };
        } else {
            self.send(Command::SearchStep(older));
        }
    }

    pub(super) fn poll_find(&mut self, now: f64) -> Option<f64> {
        let find = self.search.as_mut()?;
        let scan = find.scan.as_mut()?;
        // Read the published frame, not the possibly stale one the UI last drew.
        let frame = self.connection.model.lock().unwrap().frame.clone()?;
        if frame.search.is_some() && !scan.seen.ptr_eq(&Arc::downgrade(&frame)) {
            scan.seen = Arc::downgrade(&frame);
            // shortcut: until Rex exposes scan completion, wait three quiet 16 ms
            // ticks. Only cap the wait for live output, which may never go quiet.
            let last = scan.last_output.replace(frame.output_position);
            if last.is_none_or(|previous| previous == frame.output_position) {
                scan.streaming_since = now;
            }
            scan.due = Some(if now - scan.streaming_since >= 0.25 { now } else { now + 0.048 });
        }
        let due = scan.due?;
        if now < due { return Some(due); }
        let steps = scan.steps;
        find.scan = None;
        for _ in 0..steps.unsigned_abs() {
            self.send(Command::SearchStep(steps > 0));
        }
        None
    }

    pub fn find(&mut self, action: Action, block: &str, tx: &mut Tx) {
        if action != Action::Find {
            match &self.search {
                Some(find) if !find.edit.text.is_empty() => {
                    self.step(action == Action::FindNext);
                    return;
                }
                None if !self.last_search.is_empty() => {
                    self.search = Some(Find { edit: TextEdit::new(&self.last_search), ..Default::default() });
                    self.search_changed();
                    return;
                }
                _ => {}
            }
        }
        self.clear_local_echo();
        self.search.get_or_insert_default();
        tx.focus(format!("find-input:{block}"), false);
    }

    pub fn close_find(&mut self) -> bool {
        let Some(Find { edit, .. }) = self.search.take() else { return false };
        if !edit.text.is_empty() {
            self.last_search = edit.text.clone();
        }
        self.send(Command::Search(String::new()));
        true
    }
}

pub fn bar(s: &State, block: &str, term: &Term, find: &Find, pad: f32) -> El {
    let edit = &find.edit;
    let t = s.theme();
    let width = term.rect[2].min(340.);
    let results = term.frame.as_ref().and_then(|f| f.search.as_ref()).filter(|_| !edit.text.is_empty());
    let (input, change) = (block.to_owned(), block.to_owned());
    let field = rune::text_input(edit, TextStyle::new(s.settings.font_size, 400.))
        .key(format!("find-input:{block}")).label("Find in terminal").single_line()
        .placeholder("Find in terminal", t.c("muted"))
        .color(t.c("text")).caret(t.c("accent"), t.c("accent").alpha(0.32))
        .w_full()
        .on_edit(move |s: &mut State| {
            // Rune writes focus back through the lens even after Escape or a pane removal.
            s.rex.terms.get_mut(&input).and_then(|t| t.search.as_mut()).map(|f| &mut f.edit).unwrap_or(&mut s.rex.closed_search)
        })
        .on_input_change(move |s: &mut State, _| {
            if let Some(t) = s.rex.terms.get_mut(&change) {
                t.search_changed();
            }
        })
        .on_input_key(|s: &mut State, ev, tx| {
            let input = keymap::Input { event: ev, code: tx.physical_key(), base: tx.key_base() };
            match s.keymap.action(&input) {
                Some(a @ (Action::Find | Action::FindNext | Action::FindPrevious)) => s.rex.key(ev, Some(a), tx),
                _ if ev.edit_command() == Some('v') => s.rex.key(ev, Some(Action::Paste), tx),
                _ if ev.key == Key::Escape => s.rex.key(ev, None, tx),
                _ if ev.key == Key::Enter => {
                    let step = if ev.mods.shift { Action::FindPrevious } else { Action::FindNext };
                    s.rex.key(ev, Some(step), tx)
                }
                _ => false,
            }
        });
    let compact = term.rect[3] < 90. && width < 240.;
    let inset = if compact { 1. } else { 4. };
    let side = if compact { 20. } else { 24. };
    let mut query = row().px(6.).items_center().gap(6.).min_h(side);
    if width >= 280. {
        query = query.child(icon(crate::icons::get("magnifying-glass", "").unwrap(), 14.).color(t.c("muted")));
    }
    // Wrap the count and controls below the field rather than squeezing out the query.
    let room = (width - 2. * inset).max(0.);
    query = query.child(field.shrink().min_w(0.)).min_w(if compact { room } else { room.min(110.) }).w(0.).grow(1.);
    let mut bar = row().role("search").label("Find in terminal")
        .w(width).padding(inset).gap(inset).items_center().justify_center().flex_wrap().fill(t.c("popover"))
        .child(query);
    if let Some(r) = results {
        let current = r.index.map_or(0, |i| i + 1);
        let (label, color) = if r.total == 0 {
            ("No matches".into(), t.c("danger"))
        } else {
            (format!("{current} of {}", r.total), t.c("muted"))
        };
        let count = if compact { format!("{current}/{}", r.total) } else { label.clone() };
        bar = bar.child(text(count).key("status").role("status").label(label)
            .font(TextStyle::new((s.settings.font_size * 0.8).round(), 500.).features("'tnum' 1"))
            .max_w(room).wrap_anywhere().color(color));
    }
    let button = |key: &'static str, glyph, label: &'static str, shortcut: &str, step: Option<bool>| {
        let block = block.to_owned();
        let disabled = step.is_some() && results.is_none_or(|r| r.total == 0);
        row().key(key).role("button").label(label).help(format!("{label} · {shortcut}"))
            .size(side.min(room / 3.), side).center().radius(4.)
            .disabled(disabled).opacity(if disabled { 0.45 } else { 1. })
            .cursor(Cursor::Pointer).hover(t.c("hover")).press(t.c("selected"))
            .focusable(true).press_on_return().focus_ring(1., -1., t.c("accent"))
            .preserve_focus_on_press(true)
            .on_press_tx(move |s: &mut State, tx| {
                if let Some(t) = s.rex.terms.get_mut(&block) {
                    if let Some(older) = step {
                        t.step(older);
                    } else {
                        t.close_find();
                        tx.blur();
                    }
                }
            })
            .child(icon(crate::icons::get(glyph, "").unwrap(), 14.).color(t.c("muted")))
    };
    let bar = bar.child(row()
        .child(button("next", "caret-up", "Find next", "Enter", Some(true)))
        .child(button("prev", "caret-down", "Find previous", "Shift+Enter", Some(false)))
        .child(button("close", "x", "Close search", "Esc", None)));
    let layout = block.to_owned();
    let (corner, x, y) = position(term, width, find, s.rex.metrics.cell);
    let max_height = term.rect[3] + 2. * pad;
    bar.key("terminal-find")
        .absolute(pad + x, (pad + y).min((max_height - find.height).max(0.)))
        .max_h(max_height).scroll(Default::default())
        .on_layout(move |s: &mut State, rect| {
            if let Some(f) = s.rex.terms.get_mut(&layout).and_then(|t| t.search.as_mut()) {
                f.height = rect[3];
                f.corner = corner;
            }
        })
        .preserve_focus_on_press(true)
        .on_press(|_: &mut State| {})
        .instant_changes()
        .clip_soft(6.)
        .radius(6.)
        .border(1., t.c(if edit.focused { "accent" } else { "border" }))
}

// Leave the buttons under the pointer unless this corner covers the selected match.
fn position(term: &Term, width: f32, find: &Find, cell: (f32, f32)) -> (Corner, f32, f32) {
    use Corner::*;
    let height = find.height;
    let right = term.rect[2] - width;
    let bottom = (term.rect[3] - height).max(0.);
    let at = |corner| match corner {
        TopRight => (corner, right, 0.),
        BottomRight => (corner, right, bottom),
        TopLeft => (corner, 0., 0.),
        BottomLeft => (corner, 0., bottom),
    };
    let Some(frame) = &term.frame else { return at(find.corner) };
    let Some(results) = &frame.search else { return at(find.corner) };
    let start = term.display_row(cell);
    let offset = term.display_col(cell) as f32 * cell.0;
    for corner in [find.corner, TopRight, BottomRight, TopLeft, BottomLeft] {
        let (_, x, y) = at(corner);
        let first = (y / cell.1).floor() as usize;
        let end = ((y + height) / cell.1).ceil() as usize;
        let covers = (first..end).any(|row| results.on_row(start + row).iter().any(|&(a, b, selected)| {
            selected && a as f32 * cell.0 < offset + x + width
                && Term::match_end(&frame.cells[start + row], b) as f32 * cell.0 > offset + x
        }));
        if !covers { return (corner, x, y); }
    }
    at(find.corner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rex_rune::connection::{Connection, HostCommand, TerminalSender};
    use rex_rune::terminal::{Renderer, search::Controller};

    fn pane() -> (Term, flume::Receiver<HostCommand>) {
        let (send, recv) = flume::unbounded();
        let term = Term::new(Connection {
            model: Default::default(),
            commands: TerminalSender::new(send, "session".into(), "shell".into()),
            wake: flume::unbounded().1,
        });
        (term, recv)
    }

    #[test]
    fn a_step_still_reveals_a_single_match_after_scrolling_away() {
        use ghostty_vt::terminal::ScrollViewport;
        let (mut term, recv) = pane();
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 48, rows: 10, max_scrollback: 1 << 20,
        }).unwrap();
        vt.vt_write(b"alpha\r\n");
        vt.vt_write(&b"log line\r\n".repeat(50));
        let mut search = Controller::default();
        search.set_needle(Some(&vt), "alpha".into()).unwrap();
        while search.update(&vt).unwrap() {}
        let mut frame = Renderer::new().unwrap().frame(&vt).unwrap();
        frame.search = search.results(&vt).unwrap();
        term.search = Some(Find { scan: Some(Scan::default()), ..Default::default() });
        term.connection.model.lock().unwrap().frame = Some(Arc::new(frame));
        term.poll_find(0.);
        term.poll_find(0.05);
        vt.scroll_viewport(ScrollViewport::Bottom);
        assert!(search.results(&vt).unwrap().unwrap().selected.is_none());
        term.step(true);
        let HostCommand::Terminal { command: Command::SearchStep(older), .. } = recv.try_recv().unwrap() else { panic!() };
        search.step(&vt, older).unwrap();
        assert!(search.results(&vt).unwrap().unwrap().selected.is_some());

        // With new output on every tick, navigation still runs once.
        term.search = Some(Find { scan: Some(Scan::default()), ..Default::default() });
        term.step(true);
        let mut renderer = Renderer::new().unwrap();
        for tick in 0..24 {
            let mut frame = renderer.frame(&vt).unwrap();
            frame.search = search.results(&vt).unwrap();
            frame.output_position = tick;
            term.connection.model.lock().unwrap().frame = Some(Arc::new(frame));
            term.poll_find(tick as f64 * 0.016);
        }
        assert_eq!(recv.len(), 1);
    }

    #[test]
    fn steps_survive_partial_counts_until_the_older_matches_arrive() {
        let (mut term, recv) = pane();
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 120, rows: 24, max_scrollback: 32 << 20,
        }).unwrap();
        vt.vt_write(b"alpha oldest\r\nalpha older\r\n");
        vt.vt_write(&b"error: failed to open file: No such file\r\n".repeat(5000));
        vt.vt_write(b"alpha newest");
        let mut renderer = Renderer::new().unwrap();
        for (query, older) in [("alpha", true), ("alpha", false), ("e", false)] {
            // A frame from the previous query was published but not yet read by the UI.
            let mut search = Controller::default();
            search.set_needle(Some(&vt), "alph".into()).unwrap();
            while search.update(&vt).unwrap() {}
            let mut frame = renderer.frame(&vt).unwrap();
            frame.search = search.results(&vt).unwrap();
            term.connection.model.lock().unwrap().frame = Some(Arc::new(frame));
            term.search = Some(Find { edit: TextEdit::new(query), ..Default::default() });
            term.search_changed();
            term.step(older);
            term.refresh();
            assert!(term.poll_find(0.).is_none());
            assert_eq!(recv.len(), 1, "the old frame cannot release a step");
            let mut counts = Vec::new();
            let mut sent = 0;
            for tick in 0..100 {
                for cmd in recv.try_iter() {
                    if let HostCommand::Terminal { command, .. } = cmd {
                        match command {
                            Command::Search(needle) => search.set_needle(Some(&vt), needle).unwrap(),
                            Command::SearchStep(dir) => {
                                sent += 1;
                                search.step(&vt, dir).unwrap();
                            }
                            _ => unreachable!(),
                        }
                    }
                }
                // One log line during a long scan is not a continuous stream.
                if tick == 4 { vt.vt_write(b"\r\nlog"); }
                let pending = search.update(&vt).unwrap();
                let mut frame = renderer.frame(&vt).unwrap();
                frame.output_position = if tick >= 4 { 5 } else { 0 };
                frame.search = search.results(&vt).unwrap();
                counts.push(frame.search.as_ref().unwrap().total);
                term.connection.model.lock().unwrap().frame = Some(Arc::new(frame));
                let now = f64::from(tick) * 0.016;
                term.poll_find(now);
                if pending {
                    assert!(recv.is_empty(), "a partial count must not release the step");
                } else {
                    term.poll_find(now + 0.05);
                    if recv.is_empty() { break; }
                }
            }
            assert_eq!(sent, 1, "one key must send just one worker command");
            let results = search.results(&vt).unwrap().unwrap();
            if query == "alpha" {
                assert!(counts.contains(&1) && results.total == 3, "{counts:?}");
            } else {
                assert!(results.total > 1000);
            }
            assert_eq!(results.index, Some(if older { 1 } else { results.total - 1 }));
            if query == "e" {
                vt.vt_write(b"\r\nextra line");
                while search.update(&vt).unwrap() {}
                let mut frame = renderer.frame(&vt).unwrap();
                frame.search = search.results(&vt).unwrap();
                let updated = frame.search.as_ref().unwrap();
                assert!(updated.total > results.total);
                assert_eq!(updated.index, Some(updated.total - 1));
                term.connection.model.lock().unwrap().frame = Some(Arc::new(frame));
                term.poll_find(2.);
                assert!(recv.is_empty(), "new output must not move the selection again");
            }
        }
    }
}
