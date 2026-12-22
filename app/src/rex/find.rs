//! Terminal search. As in rex-rune's src/app/find.rs, Enter walks back through
//! scrollback, newest match first. Rex owns the matches and scrolls the viewport.
use super::term::Term;
use crate::{State, keymap};
use keymap::Action;
use rex_rune::connection::Command;
use rune::{Cursor, El, Key, TextEdit, TextStyle, Tx, icon, row, text};

impl Term {
    pub fn find(&mut self, action: Action, block: &str, tx: &mut Tx) {
        if action != Action::Find {
            match &self.search {
                Some(edit) if !edit.text.is_empty() => {
                    self.send(Command::SearchStep(action == Action::FindNext));
                    return;
                }
                None if !self.last_search.is_empty() => {
                    self.search = Some(TextEdit::new(&self.last_search));
                    self.send(Command::Search(self.last_search.clone()));
                    return;
                }
                _ => {}
            }
        }
        self.clear_local_echo();
        self.search.get_or_insert_with(TextEdit::default);
        tx.focus(format!("find-input:{block}"), false);
    }

    pub fn close_find(&mut self) -> bool {
        let Some(edit) = self.search.take() else { return false };
        if !edit.text.is_empty() {
            self.last_search = edit.text.clone();
        }
        self.send(Command::Search(String::new()));
        true
    }
}

pub fn bar(s: &State, block: &str, term: &Term, edit: &TextEdit, pad: f32) -> El {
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
            s.rex.terms.get_mut(&input).and_then(|t| t.search.as_mut()).unwrap_or(&mut s.rex.closed_search)
        })
        .on_input_change(move |s: &mut State, _| {
            if let Some(t) = s.rex.terms.get_mut(&change) && let Some(edit) = &t.search {
                t.send(Command::Search(edit.text.clone()));
            }
        })
        .on_input_key(|s: &mut State, ev, tx| {
            let input = keymap::Input { event: ev, code: tx.physical_key(), base: tx.key_base() };
            match s.keymap.action(&input) {
                Some(a @ (Action::Find | Action::FindNext | Action::FindPrevious)) => s.rex.key(ev, Some(a), tx),
                _ if ev.key == Key::Escape => s.rex.key(ev, None, tx),
                _ if ev.key == Key::Enter => {
                    let step = if ev.mods.shift { Action::FindPrevious } else { Action::FindNext };
                    s.rex.key(ev, Some(step), tx)
                }
                _ => false,
            }
        });
    let mut query = row().px(6.).items_center().gap(6.).min_h(26.);
    if width >= 280. {
        query = query.child(icon(crate::icons::get("magnifying-glass", "").unwrap(), 14.).color(t.c("muted")));
    }
    // Wrap the count and controls below the field rather than squeezing out the query.
    let room = (width - 8.).max(0.);
    query = query.child(field.shrink().min_w(0.)).min_w(room.min(110.)).w(0.).grow(1.);
    let mut bar = row().role("search").label("Find in terminal")
        .w(width).padding(4.).gap(4.).items_center().justify_center().flex_wrap().fill(t.c("popover"))
        .child(query);
    if let Some(r) = results {
        let (label, color) = if r.total == 0 {
            ("No matches".into(), t.c("danger"))
        } else {
            (format!("{} of {}", r.index.map_or(0, |i| i + 1), r.total), t.c("muted"))
        };
        bar = bar.child(text(label.clone()).key("status").role("status").label(label)
            .font(TextStyle::new((s.settings.font_size * 0.8).round(), 500.).features("'tnum' 1"))
            .max_w(room).wrap_anywhere().color(color));
    }
    let button = |key: &'static str, glyph, label: &'static str, shortcut: &str, step: Option<bool>| {
        let block = block.to_owned();
        let disabled = step.is_some() && results.is_none_or(|r| r.total == 0);
        row().key(key).role("button").label(label).help(format!("{label} · {shortcut}"))
            .size(24_f32.min(room / 3.), 24.).center().radius(4.)
            .disabled(disabled).opacity(if disabled { 0.45 } else { 1. })
            .cursor(Cursor::Pointer).hover(t.c("hover")).press(t.c("selected"))
            .focusable(true).press_on_return().focus_ring(1., -1., t.c("accent"))
            .preserve_focus_on_press(true)
            .on_press_tx(move |s: &mut State, tx| {
                if let Some(t) = s.rex.terms.get_mut(&block) {
                    if let Some(older) = step {
                        t.send(Command::SearchStep(older));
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
    let (x, y) = position(term, width, s.rex.metrics.cell);
    bar.key("terminal-find")
        .absolute(pad + x, pad + y)
        .on_layout(move |s: &mut State, rect| {
            if let Some(t) = s.rex.terms.get_mut(&layout) {
                t.find_height = rect[3];
            }
        })
        .preserve_focus_on_press(true)
        .on_press(|_: &mut State| {})
        .instant_changes()
        .clip_soft(6.)
        .radius(6.)
        .border(1., t.c(if edit.focused { "accent" } else { "border" }))
}

// Try each corner without moving or resizing the terminal, including for a wrapped match.
fn position(term: &Term, width: f32, cell: (f32, f32)) -> (f32, f32) {
    let right = term.rect[2] - width;
    let bottom = (term.rect[3] - term.find_height).max(0.);
    let Some(results) = term.frame.as_ref().and_then(|f| f.search.as_ref()) else { return (right, 0.) };
    let start = term.display_row(cell);
    for (x, y) in [(right, 0.), (right, bottom), (0., 0.), (0., bottom)] {
        let first = (y / cell.1).floor() as usize;
        let end = ((y + term.find_height) / cell.1).ceil() as usize;
        let covers = (first..end).any(|row| results.on_row(start + row).iter().any(|&(a, b, selected)| {
            selected && a as f32 * cell.0 < x + width && (b + 1) as f32 * cell.0 > x
        }));
        if !covers { return (x, y); }
    }
    (right, 0.)
}
