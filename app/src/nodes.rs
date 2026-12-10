//! `@rune/ui` nodes drovx adds for every shard: `ui.markdown` and `ui.input`.
//!
//! - `ui.markdown(source, { streaming, selectable })`: Markdown as rune-kit draws it (headings,
//!   lists, tables, code with highlighting, ```diff fences, ```mermaid diagrams), in the theme's
//!   colours, the settings' fonts and text size. `streaming: true` while the source is still
//!   arriving (an unfinished table row or fence draws as what it is about to become).
//! - `ui.input({ key, value, placeholder, label, onChange, onSubmit, disabled })`: a multi-line text
//!   field, controlled: it shows `value`, and each edit calls `onChange(e)` with `e.value` (set
//!   your state to it); Enter calls `onSubmit(e)`, Shift+Enter breaks the line. `key` is
//!   required and must be unique in the window (it is also what `focus` finds); `label` names the
//!   field for screen readers (default: the placeholder).
//!
//! A field's text, caret and selection live in the app's state (`State::inputs`, what Rune edits);
//! the node draws from a copy kept beside it ([`EDITS`]), refreshed after each edit. A `value` the
//! shard changes (cleared after a send) replaces the field's text at its next edit or focus.

use std::cell::RefCell;
use std::collections::HashMap;

use rune::{TextEdit, TextStyle};
use rune_kit::{Kit, MarkdownStyle};
use rune_psychoscript::{Data, HostNode};

use crate::State;

thread_local! {
    /// Each field's edit as the app's state last had it.
    static EDITS: RefCell<HashMap<String, TextEdit>> = RefCell::new(HashMap::new());
    /// Text a shard set (`value`) for the app's state to take at its next access.
    static RESETS: RefCell<HashMap<String, TextEdit>> = RefCell::new(HashMap::new());
}

/// The field `key`'s edit in the app's state, taking a `value` the shard set since.
pub fn edit<'a>(s: &'a mut State, key: &str) -> &'a mut TextEdit {
    let e = s.inputs.entry(key.to_owned()).or_default();
    if let Some(reset) = RESETS.with(|r| r.borrow_mut().remove(key)) {
        let focused = e.focused;
        *e = reset;
        e.focused = focused;
    }
    e
}

fn mirror(s: &mut State, key: &str) {
    let e = edit(s, key).clone();
    EDITS.with(|m| m.borrow_mut().insert(key.to_owned(), e));
}

/// `ui.input`, in the settings' interface font at the text size.
pub fn input(size: f32) -> HostNode {
    HostNode::new("input", move |a| {
        let key = a.string("key").filter(|k| !k.is_empty()).ok_or("ui.input needs a `key`, unique in the window")?.to_owned();
        let mut edit = EDITS.with(|m| m.borrow().get(&key).cloned()).unwrap_or_default();
        if let Some(value) = a.string("value")
            && edit.text != value
        {
            let mut fresh = TextEdit::new(value);
            fresh.focused = edit.focused;
            edit = fresh;
            EDITS.with(|m| m.borrow_mut().insert(key.clone(), edit.clone()));
            RESETS.with(|r| r.borrow_mut().insert(key.clone(), edit.clone()));
        }
        let color = |name: &str| a.palette(name).unwrap_or(rune::Color::WHITE);
        let style = TextStyle { line_height: (size * 1.45).round(), ..TextStyle::new(size, 400.) };
        let (k1, k2, k3) = (key.clone(), key.clone(), key.clone());
        let change = a.press_later("onChange");
        let submit = a.press_later("onSubmit");
        let placeholder = a.string("placeholder").unwrap_or("").to_owned();
        let label = a.string("label").map(str::to_owned).unwrap_or_else(|| placeholder.clone());
        let mut field = rune::text_input(&edit, style)
            .key(key.clone())
            .label(label)
            .w_full()
            .color(color("text"))
            .placeholder(placeholder, color("dim"))
            .caret(color("accent"), color("selected"))
            .on_edit(move |s: &mut State| self::edit(s, &k1))
            .on_input_selection(move |s: &mut State, _| mirror(s, &k2))
            .on_focus_change({
                let k = key.clone();
                move |s: &mut State, focused, _| {
                    if focused {
                        s.input_focus = Some(k.clone());
                    } else if s.input_focus.as_deref() == Some(k.as_str()) {
                        s.input_focus = None;
                    }
                    mirror(s, &k)
                }
            })
            .on_input_change(move |s: &mut State, tx| {
                mirror(s, &k3);
                if let Some(p) = &change {
                    let value = s.inputs.get(&k3).map(|e| e.text.clone()).unwrap_or_default();
                    p.run(s, tx, vec![("value", Data::String(value))]);
                }
            });
        let k4 = key.clone();
        field = field.on_submit(move |s: &mut State, tx| {
            if let Some(p) = &submit {
                let value = s.inputs.get(&k4).map(|e| e.text.clone()).unwrap_or_default();
                p.run(s, tx, vec![("value", Data::String(value))]);
            }
        });
        if a.flag("disabled") {
            field = field.disabled(true);
        }
        Ok(field)
    })
    .props(|p| matches!(p, "key" | "value" | "placeholder" | "label" | "onChange" | "onSubmit" | "disabled"))
}

/// `ui.markdown`, at the text size (`size`), in the settings' fonts.
pub fn markdown(size: f32) -> HostNode {
    HostNode::new("markdown", move |a| {
        let source = a.content().map(str::to_owned).or_else(|| a.string("source").map(str::to_owned)).unwrap_or_default();
        // drovx's mode, not the system's (`a.dark()`): the theme's canvas is dark or light.
        let dark = a.palette("canvas").map_or(a.dark(), |c| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b < 0.2);
        let style = style(dark, size, &|name| a.palette(name));
        let md = rune_kit::Markdown::new(source).streaming(a.flag("streaming")).selectable(!a.data("selectable").is_some_and(|d| matches!(d, Data::Bool(false))));
        Ok(md.render(&style).w_full())
    })
    .props(|p| matches!(p, "source" | "streaming" | "selectable" | "key"))
}

/// rune-kit's Markdown look in the theme's colours (by name) and the text size.
fn style(dark: bool, size: f32, c: &dyn Fn(&str) -> Option<rune::Color>) -> MarkdownStyle {
    let kit = Kit::neutral(dark);
    let get = |name: &str, fallback: rune::Color| c(name).unwrap_or(fallback);
    let (text, muted, accent, border, surface) =
        (get("text", kit.c.text_base), get("muted", kit.c.text_muted), get("accent", kit.c.text_accent), get("border", kit.c.border_base), get("surface", kit.c.layer_01));
    let line = (size * 1.6).round();
    let body = TextStyle { line_height: line, ..TextStyle { size, ..kit.ty.body } };
    let heading = |scale: f32| TextStyle { size: (size * scale).round(), weight: 600., line_height: (size * scale * 1.4).round(), ..body };
    let code = (size * 0.93).round();
    MarkdownStyle::from_kit(&kit)
        .text(text)
        .muted(muted)
        .link(accent)
        .link_underline(accent.alpha(0.4))
        .inline_code_bg(surface)
        .code_block(surface, border)
        .table(border, surface)
        .table_header_text(text)
        .quote_rule(border)
        .rule(border)
        .body_font(body)
        .heading_font(1, heading(1.3))
        .heading_font(2, heading(1.15))
        .heading_font(3, heading(1.0))
        .heading_font(4, heading(1.0))
        .code_block_font(TextStyle { size: code, line_height: (code * 1.5).round(), ..kit.ty.mono })
}
