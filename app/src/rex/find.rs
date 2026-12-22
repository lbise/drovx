//! Terminal search. As in rex-rune's src/app/find.rs, Enter walks back through
//! scrollback, newest match first. Rex owns the matches and scrolls the viewport.
use super::term::Term;
use crate::{State, keymap};
use keymap::Action;
use rex_rune::connection::Command;
use rune::{El, TextEdit, TextStyle, Tx};
use rune_kit::{ControlSize, FindBar, Kit};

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
    let mut kit = Kit::neutral(t.dark);
    kit.elevation.floating.clear();
    kit.c.surface_raised = t.c("popover");
    kit.c.text_base = t.c("text");
    kit.c.text_muted = t.c("muted");
    kit.c.text_faint = t.c("muted");
    kit.c.icon_muted = t.c("muted");
    kit.c.border_focus = t.c("accent");
    kit.c.danger.fg = t.c("danger");
    kit.ty.ui_compact = TextStyle::new(s.settings.font_size, 400.);
    kit.ty.small = TextStyle::new((s.settings.font_size * 0.8).round(), 500.);
    // Next is older (up) in a terminal, unlike a document.
    std::mem::swap(&mut kit.glyph.chevron_up, &mut kit.glyph.chevron_down);

    let width = term.rect[2].min(340.);
    let results = term.frame.as_ref().and_then(|f| f.search.as_ref());
    let (input, change, step, close) = (block.to_owned(), block.to_owned(), block.to_owned(), block.to_owned());
    let mut bar = FindBar::new(edit)
        .width(Some(width))
        .control_size(ControlSize::Small)
        .show_search_icon(width >= 260.)
        .input_key(format!("find-input:{block}"))
        .placeholder("Find in terminal")
        .next_shortcut("enter")
        .previous_shortcut("shift+enter")
        .close_shortcut("escape")
        .on_edit(move |s: &mut State| {
            // Rune writes focus back through the lens even after Escape or a pane removal.
            s.rex.terms.get_mut(&input).and_then(|t| t.search.as_mut()).unwrap_or(&mut s.rex.closed_search)
        })
        .on_change(move |s: &mut State, _| {
            if let Some(t) = s.rex.terms.get_mut(&change) && let Some(edit) = &t.search {
                t.send(Command::Search(edit.text.clone()));
            }
        })
        .on_key(|s: &mut State, ev, tx| {
            let input = keymap::Input { event: ev, code: tx.physical_key(), base: tx.key_base() };
            match s.keymap.action(&input) {
                Some(a @ (Action::Find | Action::FindNext | Action::FindPrevious)) => s.rex.key(ev, Some(a), tx),
                _ => false,
            }
        })
        .on_step(move |s: &mut State, older, _| {
            if let Some(t) = s.rex.terms.get_mut(&step) {
                t.send(Command::SearchStep(older));
            }
        })
        .on_close(move |s: &mut State, tx| {
            if let Some(t) = s.rex.terms.get_mut(&close) {
                t.close_find();
            }
            tx.blur();
        });
    bar = match results {
        Some(r) if !edit.text.is_empty() => bar.matches(r.index, r.total),
        _ => bar.matches(None, 0).status_text(""),
    };

    // Float over the grid without resizing the PTY. Move below if the current
    // match (including a wrapped one) would be covered at the top right.
    let cell = s.rex.metrics.cell;
    let start = term.display_row(cell);
    let height = 8. + (kit.ty.ui_compact.line_px() + 8.).max(24.);
    let below = results.is_some_and(|r| {
        (start..start + (height / cell.1).ceil() as usize).any(|y| {
            r.on_row(y).iter().any(|&(_, last, selected)| selected && (last + 1) as f32 * cell.0 > term.rect[2] - width)
        })
    });
    bar.build(&kit)
        .key("terminal-find")
        .pin(None, (!below).then_some(pad), Some(pad), below.then_some(pad))
        .instant_changes()
        .clip_soft(6.)
        .radius(6.)
        .border(1., t.c(if edit.focused { "accent" } else { "border" }))
}
