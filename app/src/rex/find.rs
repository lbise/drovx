//! Terminal search. As in rex-rune's src/app/find.rs, Enter walks back through
//! scrollback, newest match first. Rex owns the matches and scrolls the viewport.
use super::term::Term;
use crate::{State, keymap};
use keymap::Action;
use rex_rune::connection::Command;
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
    /// Steps taken before Rex publishes the first frame for a new query.
    pending: Option<isize>,
    id: std::sync::Arc<()>,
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
                && find.edit.focused && std::sync::Arc::ptr_eq(&id, &find.id)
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
        find.pending = Some(0);
        let needle = find.edit.text.clone();
        self.send(Command::Search(needle));
    }

    fn step(&mut self, older: bool) {
        if let Some(steps) = self.search.as_mut().and_then(|f| f.pending.as_mut()) {
            *steps += if older { 1 } else { -1 };
        } else {
            self.send(Command::SearchStep(older));
        }
    }

    // Rex drains commands before running its search tick. A step in the same
    // batch as Search would run before the first match exists.
    pub(super) fn search_frame(&mut self) {
        let Some(find) = &mut self.search else { return };
        let Some(results) = self.frame.as_ref().and_then(|f| f.search.as_ref()) else { return };
        if let Some(steps) = find.pending.take() && results.total > 0 {
            for _ in 0..steps.unsigned_abs() % results.total {
                self.send(Command::SearchStep(steps > 0));
            }
        }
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
    let Some(results) = term.frame.as_ref().and_then(|f| f.search.as_ref()) else { return at(find.corner) };
    let start = term.display_row(cell);
    let offset = term.display_col(cell) as f32 * cell.0;
    for corner in [find.corner, TopRight, BottomRight, TopLeft, BottomLeft] {
        let (_, x, y) = at(corner);
        let first = (y / cell.1).floor() as usize;
        let end = ((y + height) / cell.1).ceil() as usize;
        let covers = (first..end).any(|row| results.on_row(start + row).iter().any(|&(a, b, selected)| {
            selected && a as f32 * cell.0 < offset + x + width && (b + 1) as f32 * cell.0 > offset + x
        }));
        if !covers { return (corner, x, y); }
    }
    at(find.corner)
}
