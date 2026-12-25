//! Terminal search. As in rex-rune's src/app/find.rs, Enter walks back through
//! scrollback, newest match first. Rex owns the matches and scrolls the viewport.
use super::term::Term;
use crate::{State, keymap};
use keymap::Action;
use rex_client::{connection::Command, terminal::search::{Query, Results}};
use std::sync::Arc;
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
    id: Arc<()>,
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
        let needle = self.search.as_ref().map(|f| f.edit.text.clone()).unwrap_or_default();
        if !needle.is_empty() {
            self.clear_selection();
        }
        self.query_id = self.query_id.wrapping_add(1);
        self.send(Command::Search(Query::new(self.query_id, needle)));
    }

    pub(super) fn find_results(&self) -> Option<&Results> {
        self.frame.as_ref()?.search.as_ref().filter(|r| r.query_id == self.query_id)
    }

    fn step_find(&mut self, older: bool) {
        self.send(Command::SearchStep(older));
    }

    pub fn find(&mut self, action: Action, block: &str, tx: &mut Tx) {
        if action != Action::Find {
            match &self.search {
                Some(find) if !find.edit.text.is_empty() => {
                    self.step_find(action == Action::FindNext);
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
        self.search_changed();
        true
    }
}

pub fn bar(s: &State, block: &str, term: &Term, find: &Find, pad: f32) -> El {
    let edit = &find.edit;
    let t = s.theme();
    let width = term.rect[2].min(340.);
    let results = term.find_results();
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
        let total = if r.complete { r.total.to_string() } else { format!("{}+", r.total) };
        let (label, color) = if r.total > 0 {
            (format!("{current} of {total}"), t.c("muted"))
        } else if r.complete {
            ("No matches".into(), t.c("danger"))
        } else {
            ("Searching…".into(), t.c("muted"))
        };
        let count = if compact { format!("{current}/{total}") } else { label.clone() };
        bar = bar.child(text(count).key("status").role("status").label(label)
            .font(TextStyle::new((s.settings.font_size * 0.8).round(), 500.).features("'tnum' 1"))
            .max_w(room).wrap_anywhere().color(color));
    }
    let button = |key: &'static str, glyph, label: &'static str, shortcut: &str, step: Option<bool>| {
        let block = block.to_owned();
        let disabled = step.is_some() && (edit.text.is_empty() || results.is_some_and(|r| r.complete && r.total == 0));
        row().key(key).role("button").label(label).help(format!("{label} · {shortcut}"))
            .size(side.min(room / 3.), side).center().radius(4.)
            .disabled(disabled).opacity(if disabled { 0.45 } else { 1. })
            .cursor(Cursor::Pointer).hover(t.c("hover")).press(t.c("selected"))
            .focusable(true).press_on_return().focus_ring(1., -1., t.c("accent"))
            .preserve_focus_on_press(true)
            .on_press_tx(move |s: &mut State, tx| {
                if let Some(t) = s.rex.terms.get_mut(&block) {
                    if let Some(older) = step {
                        t.step_find(older);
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
        .on_focus_within_change(|s: &mut State, within, _| s.rex.input_focus_changed("terminal-find", within))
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
    let Some(results) = term.find_results() else { return at(find.corner) };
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
    use rex_client::connection::{Connection, HostCommand, TerminalSender};
    use rex_client::terminal::{Renderer, search::Controller, selection::Phase};

    fn pane() -> (Term, flume::Receiver<HostCommand>) {
        let (send, recv) = flume::unbounded();
        let term = Term::new(Connection {
            model: Default::default(),
            commands: TerminalSender::new(send, "session".into(), "shell".into()),
            wake: flume::unbounded().1,
        });
        term.connection.model.lock().unwrap().connected = true;
        (term, recv)
    }

    fn submit(term: &mut Term, recv: &flume::Receiver<HostCommand>, needle: &str) -> Query {
        term.search = Some(Find { edit: TextEdit::new(needle), ..Default::default() });
        term.search_changed();
        let HostCommand::Terminal { command: Command::Search(query), .. } = recv.try_recv().unwrap() else { panic!() };
        assert_eq!(query.needle, needle);
        query
    }

    fn step(term: &mut Term, recv: &flume::Receiver<HostCommand>, search: &mut Controller, older: bool) {
        term.step_find(older);
        let HostCommand::Terminal { command: Command::SearchStep(dir), .. } = recv.try_recv().unwrap() else { panic!() };
        assert_eq!(dir, older);
        assert!(recv.is_empty(), "one step without copy mode");
        search.step(dir);
    }

    fn publish(term: &mut Term, vt: &ghostty_vt::Terminal, search: &Controller) {
        let mut frame = Renderer::new().unwrap().frame(vt).unwrap();
        frame.search = search.results(vt).unwrap();
        term.connection.model.lock().unwrap().frame = Some(Arc::new(frame));
        term.refresh();
    }

    #[test]
    fn typing_during_restore_needs_no_selection_ack_or_step_replay() {
        let (mut term, recv) = pane();
        {
            let mut model = term.connection.model.lock().unwrap();
            model.connected = false;
            model.restore_generation += 1;
        }
        term.refresh();
        let mut search = Controller::default();
        search.set_query(None, submit(&mut term, &recv, "alpha")).unwrap();
        step(&mut term, &recv, &mut search, true);
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions::default()).unwrap();
        vt.vt_write(b"alpha alpha");
        while search.update(&vt).unwrap().pending {}
        term.connection.model.lock().unwrap().connected = true;
        publish(&mut term, &vt, &search);
        assert_eq!(term.find_results().unwrap().index, Some(1));
        assert!(recv.is_empty());
    }

    #[test]
    fn old_frames_cannot_supply_counts_or_highlights_even_for_a_repeated_query() {
        let (mut term, recv) = pane();
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions::default()).unwrap();
        vt.vt_write(b"alpha");
        let mut search = Controller::default();
        search.set_query(Some(&vt), submit(&mut term, &recv, "a")).unwrap();
        while search.update(&vt).unwrap().pending {}
        publish(&mut term, &vt, &search);
        assert_eq!(term.find_results().unwrap().total, 2);
        submit(&mut term, &recv, "al");
        submit(&mut term, &recv, "a");
        term.refresh();
        assert!(term.find_results().is_none());
        term.close_find();
        assert!(term.find_results().is_none());
    }

    #[test]
    fn a_new_query_clears_a_selection_over_the_matches() {
        use rex_client::terminal::selection::Controller as Selection;
        let (mut term, recv) = pane();
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 48, rows: 10, ..Default::default()
        }).unwrap();
        vt.vt_write(b"alpha alpha");
        let mut renderer = Renderer::new().unwrap();
        term.frame = Some(Arc::new(renderer.frame(&vt).unwrap()));
        term.rect = [0., 0., 480., 200.];
        term.selection_event(Phase::Down(3), 5., 5., (10., 20.));
        term.end_selection();
        term.search = Some(Find { edit: TextEdit::new("alpha"), ..Default::default() });
        term.search_changed();
        let mut selection = Selection::new().unwrap();
        let mut search = Controller::default();
        for cmd in recv.try_iter() {
            let HostCommand::Terminal { command, .. } = cmd else { continue };
            match command {
                Command::Selection(input) => {
                    if matches!(input.phase, Phase::Clear) {
                        assert!(renderer.frame(&vt).unwrap().selection_rows[0].is_some());
                    }
                    selection.apply(&vt, input).unwrap();
                }
                Command::Search(query) => search.set_query(Some(&vt), query).unwrap(),
                _ => unreachable!(),
            }
        }
        while search.update(&vt).unwrap().pending {}
        assert!(renderer.frame(&vt).unwrap().selection_rows[0].is_none());
        assert_eq!(search.results(&vt).unwrap().unwrap().total, 2);
    }

    #[test]
    fn enter_on_no_matches_does_not_pin_live_output() {
        let (mut term, recv) = pane();
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 48, rows: 10, max_scrollback: 1 << 20,
        }).unwrap();
        vt.vt_write(b"waiting");
        let mut search = Controller::default();
        search.set_query(Some(&vt), submit(&mut term, &recv, "error")).unwrap();
        while search.update(&vt).unwrap().pending {}
        publish(&mut term, &vt, &search);
        let miss = term.find_results().unwrap();
        assert!(miss.complete && miss.total == 0);
        step(&mut term, &recv, &mut search, true);
        search.update(&vt).unwrap();
        vt.vt_write(b"\r\nerror earlier");
        vt.vt_write(&b"\r\nlog".repeat(14));
        vt.vt_write(b"\r\nerror latest\r\n");
        while search.update(&vt).unwrap().pending {}
        publish(&mut term, &vt, &search);
        let results = term.find_results().unwrap();
        assert_eq!((results.index, results.total), (Some(0), 2));
        assert!(results.selected.is_some());
        assert!(recv.is_empty(), "Find must not replay Enter on new output");
    }

    #[test]
    fn a_replaced_hit_is_visible_without_a_copy_cursor() {
        let (mut term, recv) = pane();
        let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 48, rows: 10, max_scrollback: 1 << 20,
        }).unwrap();
        vt.vt_write(b"alpha now");
        let mut search = Controller::default();
        search.set_query(Some(&vt), submit(&mut term, &recv, "alpha")).unwrap();
        while search.update(&vt).unwrap().pending {}
        step(&mut term, &recv, &mut search, true);
        search.update(&vt).unwrap();
        vt.vt_write(b"\r\x1b[2Kdone\r\n");
        vt.vt_write(&b"log line\r\n".repeat(40));
        vt.vt_write(b"alpha later");
        while search.update(&vt).unwrap().pending {}
        publish(&mut term, &vt, &search);
        term.refresh();
        let results = term.find_results().unwrap();
        assert_eq!(results.index, Some(0));
        assert!(results.selected.is_some());
        assert!(recv.is_empty());
    }

    #[test]
    fn revealing_a_hit_does_not_replace_an_early_step() {
        for scroll_away in [true, false] {
            let (mut term, recv) = pane();
            let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
                cols: 120, rows: 24, max_scrollback: 64 << 20,
            }).unwrap();
            vt.vt_write(&b"log entry\r\n".repeat(20_000));
            vt.vt_write(b"alpha older\r\nalpha newest");
            vt.vt_write(&b"\r\nlog".repeat(22));
            let mut search = Controller::default();
            search.set_query(Some(&vt), submit(&mut term, &recv, "alpha")).unwrap();
            while search.results(&vt).unwrap().is_none_or(|r| r.total == 0) {
                assert!(search.update(&vt).unwrap().pending);
            }
            if scroll_away {
                vt.scroll_viewport(ghostty_vt::terminal::ScrollViewport::Delta(-50));
            }
            publish(&mut term, &vt, &search);
            assert_eq!(term.find_results().unwrap().selected.is_none(), scroll_away);
            step(&mut term, &recv, &mut search, true);
            if !scroll_away { vt.vt_write(b"\r\nlog\r\nlog"); }
            assert!(search.update(&vt).unwrap().pending);
            publish(&mut term, &vt, &search);
            assert!(!term.find_results().unwrap().complete);
            while search.update(&vt).unwrap().pending {}
            publish(&mut term, &vt, &search);
            assert_eq!(term.find_results().unwrap().index, Some(1));
            assert!(term.find_results().unwrap().selected.is_some());
            assert!(recv.is_empty());
        }
    }

    #[test]
    fn early_navigation_survives_partial_counts_and_output_in_both_directions() {
        for (query, older) in [("alpha", true), ("alpha", false), ("e", false)] {
            let (mut term, recv) = pane();
            let mut vt = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
                cols: 120, rows: 24, max_scrollback: 32 << 20,
            }).unwrap();
            vt.vt_write(b"alpha oldest\r\nalpha older\r\n");
            vt.vt_write(&b"error: failed to open file: No such file\r\n".repeat(5000));
            vt.vt_write(b"alpha newest");
            let mut search = Controller::default();
            search.set_query(Some(&vt), submit(&mut term, &recv, query)).unwrap();
            assert!(search.update(&vt).unwrap().pending);
            publish(&mut term, &vt, &search);
            assert!(!term.find_results().unwrap().complete);
            step(&mut term, &recv, &mut search, older);
            for _ in 0..17 {
                vt.vt_write(b"\r\nlog");
                search.update(&vt).unwrap();
            }
            while search.update(&vt).unwrap().pending {}
            publish(&mut term, &vt, &search);
            let results = term.find_results().unwrap();
            if query == "alpha" { assert_eq!(results.total, 3); } else { assert!(results.total > 1000); }
            assert_eq!(results.index, Some(if older { 1 } else { results.total - 1 }));
            assert!(results.selected.is_some());
            assert!(recv.is_empty());
            // An unchanged frame between mouse down and the first move must not cancel a drag.
            term.selection_event(Phase::Down(1), 5., 5., (10., 20.));
            term.refresh();
            assert!(term.selecting);
            term.end_selection();
        }
    }
}
