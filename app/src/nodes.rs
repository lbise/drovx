//! `@rune/ui` nodes drovx adds for every shard: `ui.markdown`, `ui.input`, `ui.image` and [`ui.chart`](chart).
//!
//! - `ui.markdown(source, { streaming, selectable, onCopyCode, copiedCode })`: Markdown as rune-kit draws it (headings,
//!   lists, tables, code with highlighting, ```diff fences, ```mermaid diagrams), in the theme's
//!   colours, the settings' fonts and text size. `streaming: true` while the source is still
//!   arriving (an unfinished table row or fence draws as what it is about to become).
//!   `onCopyCode({block, text})` adds copy buttons; pass the returned block ID as `copiedCode`
//!   to acknowledge that version of the block.
//! - `ui.input({ key, value, placeholder, label, onChange, onSubmit, keys, onKey, disabled })`: a
//!   multi-line text field, controlled: it shows `value`, and each edit calls `onChange(e)` with
//!   `e.value` (set your state to it); Enter calls `onSubmit(e)`, Shift+Enter breaks the line.
//!   `onHeight(e)` reports the laid-out field size in points (`e.height`, `e.width`).
//!   `keys` lists the keys the shard handles itself while the field has focus, spelled as
//!   `settings.json`'s `keys` spells chords (`"enter"`, `"alt+enter"`, `"escape"`, `"up"`,
//!   `"tab"`, `"ctrl+k"`): each calls `onKey(e)` with `e.chord` (as listed) and `e.value`,
//!   instead of what the field would do. `newlineOnEnter: true` makes plain Enter break the line
//!   (Ctrl+Enter submits). `key` is required and must be unique in the window (it is
//!   also what `focus` finds); `label` names the field for screen readers (default: the
//!   placeholder).
//! - `ui.image({ src, label, maxW, maxH, radius, key })`: a picture (PNG, JPEG, GIF, WebP, BMP,
//!   SVG). `src` is a `data:` URL (`data:image/png;base64,...`) or a file's absolute path. It
//!   takes the width it is given up to its own size in points (or `maxW`), at its own aspect
//!   ratio, no taller than `maxH` (default 480). `label` describes it for screen readers. A
//!   picture that cannot be read draws a short note saying why instead.
//!
//! A field's text, caret and selection live in the app's state (`State::inputs`, what Rune edits);
//! the node draws from a copy kept beside it ([`EDITS`]), refreshed after each edit. A `value` the
//! shard changes (cleared after a send) replaces the field's text at its next edit or focus.

pub mod chart;

use std::cell::RefCell;
use std::collections::HashMap;

use rex_client::keymap::Chord;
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

/// Rune drops unmounted scroll viewports. Keep just the last drawn geometry per chat,
/// not the elements, markdown or a hidden renderer. Mount runs before the next draw.
pub fn transcript() -> HostNode {
    use rune::Live;
    use std::rc::Rc;

    struct Layout {
        viewport: Live<[f32; 4]>,
        ids: Vec<Data>,
        rows: RefCell<std::collections::BTreeMap<usize, Live<[f32; 4]>>>,
        restore: RefCell<Option<Restore>>,
    }

    struct Restore {
        index: usize,
        row: String,
        at: f32,
        incomplete: bool,
    }

    struct Place {
        history: f64,
        revision: f64,
        latest: f64,
        jumping: bool,
        offset: f32,
        layout: Rc<Layout>,
    }

    let current = RefCell::new(None::<Rc<Layout>>);
    let saved = Rc::new(RefCell::new(None::<Place>));
    let attempt = Rc::new(std::cell::Cell::new(0_u64));
    HostNode::new("transcript", move |a| {
        // Rune builds just the mounted rows, after the viewport has been built.
        if let Some(index) = a.number("row") {
            let row = a.children.pop().ok_or("missing transcript row")?;
            let rect = Live::new([0.; 4]);
            let current = current.borrow();
            let layout = current.as_ref().ok_or("missing transcript")?.clone();
            layout.rows.borrow_mut().insert(index as usize, rect.clone());
            return Ok(row.drawn_rect_into(&rect).on_mount(move |_: &mut State, tx| {
                tx.live_only();
                let Some(place) = layout.restore.borrow_mut().take_if(|p| p.index == index as usize) else { return };
                let Restore { row, at, incomplete, .. } = place;
                tx.read_layout(row.clone(), move |_: &mut State, now, tx| {
                    // Widening can shorten the turn past the old inset. A partial replay
                    // instead clamps at the end so the next part can retry.
                    if let Some([_, _, _, height]) = now {
                        tx.scroll_key_to(row, if incomplete || -at < height { at } else { 0. });
                    }
                });
            }));
        }
        let history = a.number("history").ok_or("missing history")?;
        let revision = a.number("revision").ok_or("missing revision")?;
        let (replay, working) = (a.string("replay").map(str::to_owned), a.flag("working"));
        let rebuilding = replay.is_some();
        let latest = a.number("latest").unwrap_or_default();
        let Some(Data::List(ids)) = a.data("ids") else { return Err("missing row keys".into()) };
        let mut children = a.children.drain(..);
        let viewport = children.next().ok_or("missing viewport")?;
        let key = viewport.key_ref().ok_or("missing transcript key")?.to_owned();
        let column = children.next().ok_or("missing column")?;
        let layout = Rc::new(Layout { viewport: Live::new([0.; 4]), rows: RefCell::default(), restore: RefCell::default(), ids });
        current.replace(Some(layout.clone()));
        let last = saved.clone();
        let (saved, attempt) = (saved.clone(), attempt.clone());
        let column_key = column.key_ref().ok_or("missing column key")?.to_owned();
        let mounted = layout.clone();
        let column = rune::col().w_full().items_center().key(format!("history:{}", attempt.get())).child(column)
            .on_mount(move |_: &mut State, tx| {
                tx.live_only();
                let last = last.borrow();
                let Some(p) = last.as_ref().filter(|p| p.history == history && p.latest == latest && !p.jumping) else { return };
                let top = p.layout.viewport.get()[1];
                let rows = p.layout.rows.borrow();
                let anchor = rows.iter().find(|(_, rect)| {
                    let [_, y, _, h] = rect.get();
                    h > 0. && y + h > top
                });
                let Some((&i, rect)) = anchor else { return tx.scroll_to_instant(&key, 0., p.offset) };
                let Some(id) = p.layout.ids.get(i).and_then(Data::as_str) else { return };
                let Some(index) = mounted.ids.iter().position(|v| v.as_str() == Some(id)) else {
                    return tx.scroll_to_instant(&key, 0., p.offset);
                };
                let (row, at) = (format!("{column_key}/{id}"), rect.get()[1] - top);
                let incomplete = p.revision != revision && working && replay.as_deref() == Some(id);
                // Mount the target before applying its inset. Rune runs the row's
                // mount handler after this one, still before the first paint.
                if !mounted.rows.borrow().contains_key(&index) {
                    tx.scroll_key_to(row.clone(), 0.);
                }
                mounted.restore.replace(Some(Restore { index, row, at, incomplete }));
            });
        let viewport = viewport.child(column).drawn_rect_into(&layout.viewport)
            .chain_scroll_offset(move |pos| {
                if pos.viewport[1] <= 0. { return; }
                let mut saved = saved.borrow_mut();
                // On a restart the host streams saved turns as separate actions. If the
                // position doesn't fit yet, retry on the next render of the growing history.
                if rebuilding && let Some(p) = saved.as_ref()
                    && p.history == history && p.revision != revision && p.latest == latest && !p.jumping
                    && (working || layout.ids.len() < p.layout.ids.len())
                    && pos.max[1] - pos.offset[1] <= 0.5 && pos.source != rune::ScrollSource::Direct
                {
                    attempt.set(attempt.get() + 1);
                    return;
                }
                // Navigating away during a Latest glide should finish it, not save a halfway point.
                let jumping = latest != 0. && saved.as_ref().is_some_and(|p| p.history == history && (p.jumping || p.latest != latest))
                    && pos.source != rune::ScrollSource::Direct;
                *saved = (pos.max[1] - pos.offset[1] > 0.5).then(|| Place {
                    history, revision, latest, jumping, offset: pos.offset[1], layout: layout.clone(),
                });
            });
        // The image viewer addresses the viewport by pane. Scope it to this conversation
        // without changing that public key, even if old and new histories arrive in one frame.
        Ok(rune::col().key(format!("conversation:{history}")).w_full().h_full().child(viewport))
    }).props(|p| matches!(p, "history" | "revision" | "replay" | "working" | "latest" | "ids" | "row"))
}

/// Mark the list and filter without adding a layout element or intercepting the target's click.
pub fn picker_region(chat: String) -> HostNode {
    struct ChatPane(String);
    struct InsidePicker;

    HostNode::new("pickerRegion", move |a| {
        let [child] = std::mem::take(&mut a.children).try_into().map_err(|_| "ui.pickerRegion needs one child")?;
        if a.flag("pane") {
            // Listen before mouse-down: a press and its release can arrive in the same frame.
            // Rune reports the final pointer position inside the pane, or ends the held hover outside it.
            return Ok(child.data(ChatPane(chat.clone()))
                .on_pointer_move_local(|s: &mut State, p, _| s.picker_released = !p.pressing)
                .on_hover_change(|s: &mut State, inside, _| {
                    if !inside {
                        s.picker_released = true;
                    }
                }));
        }
        let Some(outside) = a.press_later("onOutside") else {
            return Ok(child.data(InsidePicker));
        };
        let chat = chat.clone();
        Ok(child.on_any_press(move |_: &mut State, button, p, tx| {
            let (chat, outside) = (chat.clone(), outside.clone());
            tx.element_at(p.window_x, p.window_y, move |s: &mut State, hit, tx| {
                let Some(hit) = hit.filter(|el| el.data::<ChatPane>().is_some_and(|pane| pane.0 == chat)) else {
                    // A different pane or tab can hide the chat before release.
                    return outside.run(s, tx, vec![]);
                };
                if hit.data::<InsidePicker>().is_some() {
                    return;
                }
                if button == rune::PointerButton::Primary {
                    // Hold the whole composer: a filter edit can resize both the list and the field.
                    outside.run(s, tx, vec![("heldHeight", Data::Number(p.h.into()))]);
                    s.picker_dismissal = Some(outside);
                    s.picker_released = false;
                } else {
                    outside.run(s, tx, vec![]);
                }
            });
        }))
    })
    .props(|p| matches!(p, "onOutside" | "pane"))
}

/// A chat button or the pane background received the click.
pub fn finish_picker_click(s: &mut State, tx: &mut rune::Tx) {
    if tx.press_point().is_some() {
        dismiss_picker(s, tx);
    }
}

pub fn dismiss_picker(s: &mut State, tx: &mut rune::Tx) {
    if let Some(dismiss) = s.picker_dismissal.take() {
        dismiss.run(s, tx, vec![]);
    }
}

// JavaScript strings and AHP count UTF-16 units; Rune's selections count bytes.
fn caret(edit: &TextEdit) -> Data {
    let (start, end) = edit.range();
    if start == end { Data::Number(edit.text[..end].encode_utf16().count() as f64) } else { Data::Nil }
}

/// `ui.input`, in the settings' interface font at the text size.
pub fn input(size: f32, owner: String, chat: Option<String>) -> HostNode {
    HostNode::new("input", move |a| {
        let key = a.string("key").filter(|k| !k.is_empty()).ok_or("ui.input needs a `key`, unique in the window")?.to_owned();
        let mut edit = EDITS.with(|m| m.borrow().get(&key).cloned()).unwrap_or_default();
        if let Some(value) = a.string("value")
            && edit.text != value
        {
            if let Some(caret) = a.number("caret") {
                // Picking a path is one undoable edit, unlike clearing a sent draft.
                let mut units = 0;
                let at = value.char_indices().find(|(_, c)| {
                    units += c.len_utf16();
                    units > caret as usize
                }).map_or(value.len(), |(i, _)| i);
                edit.undo_group(|e| {
                    e.replace_text_recorded(value);
                    e.set_caret(at);
                });
            } else {
                let mut fresh = TextEdit::new(value);
                fresh.focused = edit.focused;
                edit = fresh;
            }
            EDITS.with(|m| m.borrow_mut().insert(key.clone(), edit.clone()));
            RESETS.with(|r| r.borrow_mut().insert(key.clone(), edit.clone()));
        }
        let color = |name: &str| a.palette(name).unwrap_or(rune::Color::WHITE);
        let style = TextStyle { line_height: (size * 1.45).round(), ..TextStyle::new(size, 400.) };
        let (k1, k2, k3) = (key.clone(), key.clone(), key.clone());
        // A caret move edits Rune's state but runs no JS to invalidate the memoized view.
        let owner = owner.clone();
        let redraw = move |s: &mut State, key: &str| {
            mirror(s, key);
            let (looks, dark) = (s.looks.clone(), s.dark);
            if let Some(sh) = s.all_shards().find(|sh| sh.script.name() == owner) {
                sh.refresh(&looks, dark);
            }
        };
        let selection = redraw.clone();
        let moved = a.press_later("onSelection");
        let change = a.press_later("onChange");
        let submit = a.press_later("onSubmit");
        let placeholder = a.string("placeholder").unwrap_or("").to_owned();
        let label = a.string("label").map(str::to_owned).unwrap_or_else(|| placeholder.clone());
        let mut field = rune::text_input(&edit, style)
            .key(key.clone())
            .label(label)
            .w_full()
            .color(color("text"))
            .wrap_anywhere()
            .placeholder(placeholder, color("muted"))
            .caret(color("accent"), color("accent").alpha(0.32))
            .on_edit(move |s: &mut State| self::edit(s, &k1))
            .on_input_selection(move |s: &mut State, tx| {
                selection(s, &k2);
                if let Some(p) = &moved {
                    let at = caret(self::edit(s, &k2));
                    p.run(s, tx, vec![("caret", at)]);
                }
            })
            .on_focus_change({
                let k = key.clone();
                move |s: &mut State, focused, _| {
                    if focused {
                        s.rex.input_focus = Some(k.clone());
                    } else if s.rex.input_focus.as_deref() == Some(k.as_str()) {
                        s.rex.input_focus = None;
                    }
                    s.rex.invalidate();
                    redraw(s, &k)
                }
            })
            .on_input_change(move |s: &mut State, tx| {
                mirror(s, &k3);
                if let Some(p) = &change {
                    let e = self::edit(s, &k3);
                    let args = vec![("value", Data::String(e.text.clone())), ("caret", caret(e))];
                    p.run(s, tx, args);
                }
            });
        let k4 = key.clone();
        field = field.on_submit(move |s: &mut State, tx| {
            if let Some(p) = &submit {
                let value = s.inputs.get(&k4).map(|e| e.text.clone()).unwrap_or_default();
                p.run(s, tx, vec![("value", Data::String(value))]);
            }
        });
        // The keys the shard takes, as chords (spelled as given, for `e.chord`).
        let keys: Vec<(String, Chord)> = match a.data("keys") {
            Some(Data::List(list)) => list
                .into_iter()
                .filter_map(|d| if let Data::String(s) = d { Some(s) } else { None })
                .filter_map(|s| Chord::parse(&s).or_else(|_| Chord::parse(&s.to_lowercase())).ok().map(|c| (s, c)))
                .collect(),
            _ => Vec::new(),
        };
        if let Some(press) = a.press_later("onKey").filter(|_| !keys.is_empty()) {
            let k5 = key.clone();
            field = field.on_input_key(move |s: &mut State, ev: &rune::KeyEvent, tx: &mut rune::Tx| {
                let input = crate::keymap::Input { event: ev, code: tx.physical_key(), base: tx.key_base() };
                let Some((name, _)) = keys.iter().find(|(_, c)| crate::keymap::matches(c, &input)) else { return false };
                let value = self::edit(s, &k5).text.clone();
                press.run(s, tx, vec![("chord", Data::String(name.clone())), ("value", Data::String(value))]);
                true
            });
        }
        // Only the built-in chat, and only when composing a message (not filtering a picker).
        if a.flag("acceptImages") && let Some(id) = chat.clone() {
            let dest = id.clone();
            field = field.on_input_paste(move |_: &mut State, content, _| {
                let Some(c) = crate::agent::get(&dest) else { return false };
                if let Some(image) = content.image() {
                    c.paste_image(image.png());
                } else if !content.files().is_empty() {
                    c.attach_files(content.files().to_vec());
                } else {
                    return false; // Rune pastes text at the actual selection.
                }
                true
            }).on_drop_files(move |_: &mut State, paths, _| {
                if let Some(c) = crate::agent::get(&id) {
                    c.attach_files(paths.to_vec());
                }
            }).accepts_extensions(crate::agent::images::EXTENSIONS);
        }
        if a.flag("newlineOnEnter") {
            field = field.return_inserts_newline(true);
        }
        if a.flag("disabled") {
            field = field.disabled(true);
        }
        if chat.is_some() {
            // Measure the viewport for the resize grip, but let the input fill it or grow beyond it.
            field = rune::col().key("editor-viewport").w_full()
                .scroll(rune::ScrollSpec { stick_bottom: false })
                .child(field.grow(1.));
        }
        if let Some(report) = a.press_later("onHeight") {
            field = field.on_layout_tx(move |s: &mut State, [_, _, w, h], tx| {
                report.run(s, tx, vec![("height", Data::Number(h.into())), ("width", Data::Number(w.into()))]);
            });
        }
        Ok(field)
    })
    .props(|p| matches!(p, "key" | "value" | "placeholder" | "label" | "onChange" | "caret" | "onSelection" | "onSubmit" | "onHeight" | "acceptImages" | "keys" | "onKey" | "newlineOnEnter" | "disabled"))
}

/// Decoded pictures, by their `src`, so a redraw does not decode them again.
struct Pictures {
    cache: rune::ImageCache,
    decoded: HashMap<u64, Result<(rune::Image, [u32; 2]), String>>,
}

thread_local! {
    static PICTURES: RefCell<Option<Pictures>> = const { RefCell::new(None) };
}

/// The picture `src` names (a `data:` URL or an absolute path), decoded: its handle and size.
pub fn picture(src: &str, chat: Option<&str>) -> Result<(rune::Image, [u32; 2]), String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    chat.hash(&mut h);
    src.hash(&mut h);
    let key = h.finish();
    PICTURES.with(|p| {
        let mut p = p.borrow_mut();
        let p = p.get_or_insert_with(|| Pictures { cache: rune::ImageCache::new(std::sync::Arc::new(|| {})), decoded: HashMap::new() });
        if let Some(found) = p.decoded.get(&key) {
            return found.clone();
        }
        let data = if src.starts_with("chat-image:") {
            chat.and_then(crate::agent::get).ok_or("No conversation")?.image_bytes(src)
        } else {
            bytes(src)
        };
        let decoded = data.and_then(|b| {
            let image = p.cache.load(b);
            // Decoding happens once per picture; waiting gives its size for the layout now.
            let size = image.wait().map_err(|e| format!("cannot decode the picture: {}", e.0))?;
            Ok((image, size))
        });
        // Pictures stay decoded while shown; a long session's old ones are let go.
        if p.decoded.len() >= 64 {
            p.decoded.clear();
        }
        p.decoded.insert(key, decoded.clone());
        decoded
    })
}

/// The bytes of a `data:` URL (base64) or of an absolute path's file.
fn bytes(src: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    if let Some(rest) = src.strip_prefix("data:") {
        let (head, data) = rest.split_once(',').ok_or("a data: URL needs a comma before its data")?;
        if !head.ends_with(";base64") {
            return Err("only base64 data: URLs are supported".into());
        }
        return base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|e| format!("bad base64: {e}"));
    }
    if !src.starts_with('/') {
        return Err("src takes a data: URL or an absolute path".into());
    }
    std::fs::read(src).map_err(|e| format!("cannot read {src}: {e}"))
}

/// `ui.image`: a picture at its own aspect ratio, as wide as it may be.
pub fn image(size: f32, chat: Option<String>) -> HostNode {
    HostNode::new("image", move |a| {
        let src = a.string("src").filter(|s| !s.is_empty()).ok_or("ui.image needs a `src`: a data: URL or an absolute path")?;
        let label = a.string("label").unwrap_or("Picture").to_owned();
        let (image, [w, h]) = match picture(src, chat.as_deref()) {
            Ok(p) => p,
            Err(why) => {
                let color = a.palette("dim").unwrap_or(rune::Color::WHITE);
                return Ok(rune::text(format!("Cannot show the picture: {why}")).font(TextStyle::new(size, 400.)).color(color));
            }
        };
        let ratio = w as f32 / h.max(1) as f32;
        // As wide as it may be: its own width, `maxW`, and the width at which it is `maxH` tall.
        let max_h = a.number("maxH").map(|m| m as f32).unwrap_or(480.).max(1.);
        let max_w = a.number("maxW").map(|m| m as f32).unwrap_or(f32::MAX).min(w as f32).min(max_h * ratio).max(1.);
        let radius = a.number("radius").map(|r| r as f32).unwrap_or(0.);
        Ok(rune::el()
            .role("image")
            .label(label)
            .w_full()
            .max_w(max_w)
            .aspect_ratio(ratio)
            .clip_rounded(radius)
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fit))
    })
    .props(|p| matches!(p, "src" | "label" | "maxW" | "maxH" | "radius" | "key"))
}

/// Selectable, literal chat text. PsychoScript's ui.text doesn't expose Rune's wrap_anywhere.
pub fn message(default_size: f32) -> HostNode {
    HostNode::new("message", move |a| {
        let size = a.number("size").map_or(default_size, |n| n as f32);
        let style = TextStyle { line_height: (size * 1.5).round(), ..TextStyle::new(size, 400.) };
        let color = a.color("color").or_else(|| a.palette("text")).unwrap_or(rune::Color::WHITE);
        let source = a.content().unwrap_or("");
        let mut message = rune::text(source.to_owned())
            .font(if a.flag("mono") { style.mono() } else { style })
            .color(color)
            .w_full()
            .wrap_anywhere()
            .selectable(true)
            .preserve_focus_on_press(true);
        // Literal messages (including tool output) must not interpret Markdown or change copy ranges.
        for range in crate::links::plain_links(source) {
            let target = &source[range.clone()];
            message = message.link(rune::Link::new(range, target));
        }
        Ok(message.link_menu(false).on_link(crate::links::activate).on_link_hover(crate::links::hover))
    })
    .props(|p| matches!(p, "key" | "size" | "mono" | "color"))
}

/// `ui.markdown`, at the text size (`size`), in the settings' fonts.
pub fn markdown(size: f32, pane: Option<String>) -> HostNode {
    let chat = pane.is_some();
    HostNode::new("markdown", move |a| {
        let conversation = pane.as_deref().filter(|_| a.flag("agentImages")).and_then(crate::agent::get);
        let source = a.content().or_else(|| a.string("source")).map(str::to_owned).unwrap_or_default();
        // drovx's mode, not the system's (`a.dark()`): the theme's canvas is dark or light.
        let dark = a.palette("canvas").map_or(a.dark(), |c| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b < 0.2);
        let mut style = style(dark, size, &|name| a.palette(name));
        let selectable = !matches!(a.data("selectable"), Some(Data::Bool(false)));
        // Chat has a separate Markdown button. A drag must not expand to whole source blocks.
        let mut md = rune_kit::Markdown::new(source).wrap_anywhere(true).streaming(a.flag("streaming"))
            .selectable(selectable).copy_source(!chat);
        if chat {
            // Match whole schemes as in literal messages, not the https suffix of git+https.
            let accent = a.palette("accent").unwrap_or(rune::Color::WHITE);
            md = md.autolink(false).text_links("web", |run| {
                crate::links::plain_links(run).into_iter().map(|r| rune_kit::TextLink::new(r.clone(), &run[r])).collect()
            }).code_link(accent, |code| {
                (!code.contains(char::is_whitespace) && crate::links::web_url(code)).then(|| code.to_owned())
            }).link_targets(crate::links::web_url).link_menu(false)
                .on_link_tx(crate::links::activate).on_link_hover(crate::links::hover);
        }
        if let Some(conversation) = conversation {
            // Rune's missing-image modes hide empty alt text. A ready marker lets the
            // frame draw a readable fallback in its place, without changing the source.
            thread_local! {
                static MISSING: rune::Image = rune::ImageCache::new(std::sync::Arc::new(|| {})).rgba(1, 1, [0u8; 4]);
            }
            let muted = a.palette("muted").unwrap_or(rune::Color::WHITE);
            style = style.image_margin(8., 8.);
            if !selectable {
                style = style.text(muted).body_font(TextStyle::new(size - 2., 400.)).paragraph_margin(4., 4.);
            }
            let inspect = a.press_later("onInspect");
            let accent = a.palette("accent").unwrap_or(rune::Color::WHITE);
            let cache = conversation.clone();
            md = md.images(move |id| {
                cache.preview(id).or_else(|| Some(MISSING.with(Clone::clone)))
            }).image_frame(move |picture, frame| {
                if MISSING.with(|m| m.id() == frame.image.id()) {
                    let label = match (conversation.preview_size_error(frame.src), frame.alt.is_empty()) {
                        (Some(reason), false) => format!("{}: {reason}", frame.alt),
                        (Some(reason), true) => reason.to_owned(),
                        (None, false) => format!("Image unavailable: {}", frame.alt),
                        (None, true) => "Image unavailable".to_owned(),
                    };
                    let chat = conversation.clone();
                    let id = frame.src.to_owned();
                    return rune::el().w_full().child(rune::text(label).key(id.clone()).font(TextStyle::new(size, 400.)).color(muted).w_full().wrap_anywhere()
                        .on_visible_any(move |visible, _| { if visible { chat.load_preview(&id); } }));
                }
                let [w, h] = frame.image.size().unwrap();
                let picture = picture.aspect_ratio(w as f32 / h as f32);
                if let Some(open) = &inspect {
                    let button = picture.key(format!("inline-image:{}", frame.src))
                        .cursor(rune::Cursor::Pointer).help("Open image").focus_ring(2., -2., accent)
                        .focusable(true).tab_always(true).press_on_return().keyboard_focus_only().preserve_focus_on_press(true);
                    // Markdown assigns its own key to the block. Keep the focus target inside it.
                    rune::col().w_full().child(open.attach(button, vec![("id", Data::String(frame.src.into()))]))
                } else {
                    picture.cursor(rune::Cursor::Default)
                }
            });
        }
        if let Some(copy) = a.press_later("onCopyCode") {
            let color = |name| a.palette(name).unwrap_or(rune::Color::WHITE);
            let (fill, border, hover, pressed) = (color("surface"), color("border"), color("raised"), color("selected"));
            let (muted, accent) = (color("muted"), color("accent"));
            let copied = a.string("copiedCode").map(str::to_owned);
            style = style.code_block(fill, fill);
            let frame = move |card: rune::El, kind: &str, index: usize, source: &str| {
                let block = format!("{kind}:{index}");
                // Deltas append: keep the button stable, but not a check for an earlier prefix.
                let version = format!("{block}:{}", source.len());
                let done = copied.as_ref() == Some(&version);
                let help = if done { "Copied" } else { "Copy code" };
                let icon = crate::icons::get(if done { "check" } else { "copy" }, "regular").unwrap();
                let side = size + 10.;
                let button = rune::el().key(format!("copy:{block}")).role("button").label(help).help(help)
                    .size(side, side).center().radius(4.).hover(hover).press(pressed).cursor(rune::Cursor::Pointer)
                    .pin(None, Some(4.), Some(4.), None)
                    .child(rune::icon(icon, size - 1.).color(if done { accent } else { muted }));
                let button = copy.attach(button, vec![("block", Data::String(version)), ("text", Data::String(source.to_owned()))]);
                // Keep the renderer's highlighted card intact and the button clear of wrapped lines.
                rune::col().w_full().pr(side + 4.).min_h(side + 8.).fill(fill).border(0.5, border).border_layout().radius(6.)
                    .child(card).child(button)
            };
            let diff = frame.clone();
            let diagram = frame.clone();
            md = md.code_frame(move |card, c| frame(card, "code", c.index, c.source))
                .diff_frame(move |card, d| diff(card, "diff", d.index, d.source))
                .diagram_frame(move |card, d| diagram(card, "diagram", d.index, d.source));
        }
        // As for ui.message, refocusing the composer between down and drag loses the anchor.
        Ok(md.render(&style).w_full().preserve_focus_on_press(chat && selectable))
    })
    .props(|p| matches!(p, "source" | "streaming" | "agentImages" | "onInspect" | "selectable" | "onCopyCode" | "copiedCode" | "key"))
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
