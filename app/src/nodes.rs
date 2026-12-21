//! `@rune/ui` nodes drovx adds for every shard: `ui.markdown`, `ui.input` and `ui.image`.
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

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rex_rune::keymap::Chord;
use rune::{Live, TextEdit, TextStyle};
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

/// One chat shard's positions. Restyling rebuilds the VM, not the pane.
#[derive(Clone, Default)]
pub struct Scrolls(Rc<RefCell<ReadingPositions>>);

#[derive(Default)]
struct ReadingPositions {
    text_revision: u64,
    history: Option<f64>,
    streaming: Option<StreamEnd>,
    thought: Option<StreamEnd>,
    answers: Vec<StreamEnd>,
    preview: Option<String>,
    commands: Option<String>,
    request: Option<String>,
    positions: HashMap<String, (Rc<Page>, rune::ScrollPos)>,
    latest: Option<String>,
    held_draft: Option<String>,
    temporary_field: Option<String>,
    attachments: Option<String>,
}

#[derive(Clone)]
struct StreamEnd {
    row: String,
    key: String,
    // None for the work log; Some(0) between text_start and the first delta.
    bytes: Option<usize>,
    rect: Live<[f32; 4]>,
}

struct Page {
    text_revision: u64,
    wrapped: Option<String>,
    preview: Option<String>,
    answers: Vec<StreamEnd>,
    scope: String,
    streaming: Option<StreamEnd>,
    viewport: Live<[f32; 4]>,
    rows: Vec<(String, Live<[f32; 4]>)>,
}

impl Page {
    fn reading_answer(&self) -> Option<(&StreamEnd, &str, f32)> {
        self.answers.iter().find_map(|part| {
            let id = part.key.strip_prefix(&part.row)?.strip_prefix("/answer/")?;
            let [_, y, _, h] = part.rect.get();
            let [_, top, _, viewport] = self.viewport.get();
            let into = top - y;
            // A header can leave the start of the first visible part below the top.
            // Preserve that gap in points; scale only positions inside the text.
            (h > 0. && into > -viewport && into < h).then(|| (part, id, if into < 0. { into } else { into / h }))
        })
    }

    fn keep_while_fitting(&self) -> bool {
        matches!(self.scope.as_str(), "editor-viewport" | "attachments" | "commands" | "questions") || self.scope.starts_with("tool:")
            || self.scope.starts_with("field:") || self.scope.starts_with("picker-")
    }
}

// A tool block's copy key is "turn/step:in", "turn/step:out", etc.
fn step_id(tool: &str) -> &str {
    tool.rsplit_once(':').map_or(tool, |(step, _)| step)
}

impl Scrolls {
    pub fn text_changed(&self) {
        self.0.borrow_mut().text_revision += 1;
    }

    pub fn reading_answer(&self, history: Option<f64>) -> Option<String> {
        let saved = self.0.borrow();
        if saved.history != history { return None; }
        saved.positions.values().find(|(page, _)| page.scope.starts_with("transcript:"))
            .and_then(|(page, _)| page.reading_answer().map(|(part, _, _)| part.key.clone()))
    }

    pub fn layout_revision(&self) -> (u64, bool) {
        let saved = self.0.borrow();
        (saved.text_revision, saved.held_draft.is_some())
    }

    /// A viewport, optionally followed by a column and its keyed rows. Keep only
    /// geometry from the last drawn frame, not the off-screen element tree.
    pub fn node(&self) -> HostNode {
        let saved = self.clone();
        HostNode::new("rememberScroll", move |a| {
            if a.flag("pane") {
                let [pane] = std::mem::take(&mut a.children).try_into().map_err(|_| "expected a chat pane")?;
                let mut saved = saved.0.borrow_mut();
                // The empty conversation has no transcript node, but its first
                // draft already belongs to this history.
                let history = a.number("history");
                if saved.history != history {
                    saved.history = history;
                    saved.latest = None;
                    saved.positions.clear();
                }
                if saved.attachments.as_deref() != a.string("attachments") {
                    saved.attachments = a.string("attachments").map(str::to_owned);
                    saved.positions.retain(|_, (p, _)| p.scope != "attachments");
                }
                if saved.commands.as_deref() != a.string("commands") {
                    saved.commands = a.string("commands").map(str::to_owned);
                    saved.positions.retain(|_, (p, _)| p.scope != "commands");
                }
                if saved.request.as_deref() != a.string("request") {
                    saved.request = a.string("request").map(str::to_owned);
                    saved.positions.retain(|_, (p, _)| p.scope != "questions" && !p.scope.starts_with("field:ask:"));
                }
                // Steps on other pages and a picker under a question are still open.
                let steps = a.data("openSteps");
                let picker = a.string("picker");
                saved.positions.retain(|_, (p, _)| {
                    if let Some(tool) = p.scope.strip_prefix("tool:") {
                        return matches!(&steps, Some(Data::Map(open)) if open.get(step_id(tool)) == Some(&Data::Bool(true)));
                    }
                    if let Some(kind) = p.scope.strip_prefix("picker-").or_else(|| p.scope.strip_prefix("field:picker:")) {
                        return picker == Some(kind);
                    }
                    !p.scope.starts_with("pending:") || a.flag("pending")
                });
                return Ok(pane);
            }
            if let Some(row) = a.string("workRow").map(str::to_owned) {
                let [trace] = std::mem::take(&mut a.children).try_into().map_err(|_| "expected a work log")?;
                let rect = Live::new([0.; 4]);
                // Prefer live text, then an expanded thought whose lines can rewrap.
                let mut saved = saved.0.borrow_mut();
                if saved.streaming.is_none() {
                    saved.streaming = saved.thought.take().filter(|s| s.row == row);
                }
                saved.streaming.get_or_insert_with(|| StreamEnd {
                    key: format!("{row}/trace"), row, bytes: None, rect: rect.clone(),
                });
                return Ok(trace.drawn_rect_into(&rect));
            }
            let mut children = std::mem::take(&mut a.children).into_iter();
            let mut viewport = children.next().ok_or("rememberScroll needs a viewport")?;
            let mut rows = Vec::new();
            if let Some(column) = children.next() {
                viewport = viewport.child(column.key("rows").children(children.map(|row| {
                    let Some(key) = row.key_ref() else { return row };
                    let rect = Live::new([0.; 4]);
                    rows.push((key.to_owned(), rect.clone()));
                    row.drawn_rect_into(&rect)
                })));
            }
            Ok(saved.watch(viewport, rows, a.flag("follow"), a.string("tool"), a.string("toolPath").map(str::to_owned)))
        }).props(|p| matches!(p, "follow" | "history" | "workRow" | "pane" | "tool" | "toolPath" | "attachments" | "openSteps" | "picker" | "request" | "commands" | "pending"))
    }

    fn watch(&self, viewport: rune::El, rows: Vec<(String, Live<[f32; 4]>)>, follow: bool, tool: Option<&str>, wrapped: Option<String>) -> rune::El {
        let scope = if let Some(id) = tool {
            format!("tool:{id}")
        } else if viewport.key_ref() == Some("editor-viewport") {
            self.0.borrow().temporary_field.clone().unwrap_or_else(|| "editor-viewport".to_owned())
        } else {
            viewport.key_ref().unwrap_or_default().to_owned()
        };
        let mut saved = self.0.borrow_mut();
        let (streaming, answers) = if rows.is_empty() || !follow { (None, Vec::new()) } else {
            saved.thought = None;
            (saved.streaming.take(), std::mem::take(&mut saved.answers))
        };
        let preview = if tool.is_some() { saved.preview.take() } else { None };
        let page = Rc::new(Page { text_revision: saved.text_revision, wrapped, preview, answers, scope, streaming, viewport: Live::new([0.; 4]), rows });
        drop(saved);
        let write = self.0.clone();
        let mut viewport = viewport;
        if page.scope.starts_with("child-log:") || (page.keep_while_fitting() && page.scope != "editor-viewport") {
            // Overlays and temporary fields can return without remounting the pane.
            let (saved, scope) = (self.clone(), page.scope.clone());
            viewport = viewport.on_mount(move |_: &mut State, tx| saved.restore_scope(Some(&scope), tx));
        }
        if !page.rows.is_empty() {
            let (saved, scope) = (self.0.clone(), page.scope.clone());
            // Rune may pin again while settling a resize that made everything fit.
            viewport = viewport.chain_on_layout_tx(move |_: &mut State, _, tx| {
                tx.live_only();
                if saved.borrow().positions.values().any(|(p, _)| p.scope == scope) {
                    tx.release_stick_bottom(scope.clone());
                }
            });
        }
        // A nested scroller's key (e.g. "scroll" on tool output) repeats across turns.
        viewport.scroll_anchor().drawn_rect_into(&page.viewport)
            .bind_path(move |key, bind| {
                let (write, page, key) = (write.clone(), page.clone(), key.to_owned());
                // Show all moves the same open tool between the preview and log.
                if page.scope.starts_with("tool:") {
                    let mut saved = write.borrow_mut();
                    if !saved.positions.contains_key(&key)
                        && let Some(old) = saved.positions.iter().find_map(|(k, (p, _))| (p.scope == page.scope).then(|| k.clone()))
                        && let Some(position) = saved.positions.remove(&old)
                    {
                        saved.positions.insert(key.clone(), position);
                    }
                }
                bind.on_scroll_offset(move |at| {
                    let y = at.offset[1];
                    let remember = if follow { at.max[1] - y > 0.5 } else { y > 0. };
                    let mut saved = write.borrow_mut();
                    if saved.latest.as_ref() == Some(&page.scope) {
                        if remember { return; }
                        saved.latest = None;
                    }
                    if remember {
                        saved.positions.insert(key.clone(), (page.clone(), at));
                    } else if at.max[1] > 0. || (page.rows.is_empty() && !page.keep_while_fitting()) {
                        saved.positions.remove(&key);
                    }
                });
            })
    }

    /// An outgoing frame can still report the old offset after Ctrl+End.
    pub fn follow(&self, key: &str) {
        if self.0.borrow().positions.values().any(|(page, _)| page.scope == key) {
            self.forget(key);
            self.0.borrow_mut().latest = Some(key.to_owned());
        }
    }

    fn forget(&self, key: &str) {
        self.0.borrow_mut().positions.retain(|_, (page, _)| page.scope != key);
    }

    /// Restore when the pane returns or resizes. A picker closing and reopening inside
    /// a live pane is a new picker, with its selection back on the first row.
    pub fn restore(&self, tx: &mut rune::Tx) {
        self.restore_scope(None, tx);
    }

    fn restore_scope(&self, scope: Option<&str>, tx: &mut rune::Tx) {
        tx.live_only();
        let mut saved = self.0.borrow_mut();
        if scope.is_none() && let Some(key) = &saved.latest {
            tx.scroll_to_bottom_instant(key.clone());
        }
        let revision = saved.text_revision;
        let temporary = saved.held_draft.is_some();
        let ReadingPositions { positions, temporary_field, .. } = &mut *saved;
        positions.retain(|path, (page, at)| {
            if scope.is_some_and(|s| page.scope != s)
                || (temporary && matches!(page.scope.as_str(), "editor-viewport" | "attachments" | "commands"))
                || (page.scope.starts_with("field:") && Some(&page.scope) != temporary_field.as_ref())
            {
                return true;
            }
            page.clone().restore_anchor(path.clone(), *at, revision, self.clone(), tx);
            page.keep_while_fitting()
        });
    }
}

impl Page {
    fn restore_anchor(self: Rc<Self>, path: String, at: rune::ScrollPos, revision: u64, saved: Scrolls, tx: &mut rune::Tx) {
        let remaining = at.max[1] - at.offset[1];
        let resized_text = revision != self.text_revision;
        if let Some(wrapped) = &self.wrapped {
            // Preserve the fraction of wrapped text on reflow, but the exact
            // offset when only the text grew.
            let (viewport, content) = if self.scope.starts_with("tool:") {
                (wrapped.clone(), format!("{wrapped}/content"))
            } else {
                // Rune layout selectors omit anonymous segments of a bound path.
                (path.split('/').filter(|s| !s.starts_with('#')).collect::<Vec<_>>().join("/"), wrapped.clone())
            };
            let bounds = Live::new([0.; 4]);
            let measured = bounds.clone();
            tx.read_layout(content, move |_: &mut State, rect, _| {
                if let Some(rect) = rect { measured.set(rect); }
            });
            let matched = Rc::new(std::cell::Cell::new(None));
            if self.preview.is_some() {
                let mark = matched.clone();
                tx.read_layout(format!("preview:{wrapped}"), move |_: &mut State, rect, _| mark.set(rect.map(|r| (r, false))));
                let mark = matched.clone();
                tx.read_layout(format!("overlap:{wrapped}"), move |_: &mut State, rect, _| {
                    if let Some(rect) = rect { mark.set(Some((rect, true))); }
                });
            }
            tx.read_layout(viewport, move |_: &mut State, rect, tx| {
                let Some([_, _, w, h]) = rect else {
                    tx.scroll_to_instant(path, 0., at.offset[1]);
                    return;
                };
                let [_, y, _, height] = bounds.get();
                // The live preview can be a tail of the completed output. The
                // text sits six points inside each edge of its content column.
                let (start, range) = match matched.get() {
                    Some(([_, _, _, lines], true)) => {
                        // A rolling tail lost its first lines. Measure the remaining
                        // suffix, not the new lines below it, and anchor from its end.
                        let dropped = at.max[1] + at.viewport[1] - (lines + 12.);
                        tx.scroll_to_instant(path, 0., (at.offset[1] - dropped).max(0.));
                        return;
                    }
                    Some(([_, top, _, lines], false)) => (top - y - 6., lines + 12. - h),
                    None => (0., height - h),
                };
                let offset = if (resized_text || w != at.viewport[0]) && range > 0. {
                    at.offset[1] * range / at.max[1]
                } else { at.offset[1] };
                tx.scroll_to_instant(path, 0., start + offset);
            });
            return;
        }
        let top = self.viewport.get()[1];
        let Some((row, rect)) = self.rows.iter().find(|(_, rect)| {
            let [_, y, _, h] = rect.get();
            y + h > top
        }) else {
            tx.scroll_to_instant(path, 0., at.offset[1]);
            return;
        };
        let key = format!("{}/rows/{row}", self.scope);
        let [_, old_y, width, height] = rect.get();
        let into = top - old_y;

        // Near the end only part of a turn can scroll above the viewport.
        // Rune delivers these layout reads in order, before applying the scroll.
        let old_range = height.min(into + remaining);
        let mut measure = |key: String, get: fn([f32; 4]) -> f32| {
            let value = Live::new(0.);
            let out = value.clone();
            tx.read_layout(key, move |_: &mut State, rect, _| {
                if let Some(rect) = rect { out.set(get(rect)); }
            });
            value
        };
        let viewport = measure(self.scope.clone(), |r| r[3]);
        let end = self.streaming.as_ref().filter(|s| s.row == *row).map(|s| {
            let [_, y, _, h] = s.rect.get();
            let empty = s.bytes == Some(0);
            let part = measure(s.key.clone(), if empty { |r| r[1] } else { |r| r[1] + r[3] });
            let mark = measure(format!("end:{}", s.key), |r| r[1] + r[3]);
            (part, mark, old_y + height - y - if empty { 0. } else { h }, s.bytes.is_none())
        });
        // A tool can move this answer under the work log. Its new indentation
        // can change wrapping even when the pane width has not changed.
        let moved = self.reading_answer().map(|(part, id, fraction)| {
            let key = format!("prose:{}:{id}", part.row);
            let start = measure(key.clone(), |r| r[1]);
            let height = measure(key.clone(), |r| r[3]);
            let mark = measure(format!("end:{key}"), |r| r[1] + r[3]);
            (key, start, height, mark, fraction)
        });
        let bottom = Live::new(0.);
        let edge = bottom.clone();
        let view = viewport.clone();
        let page = self.clone();
        let row_key = row.clone();
        let anchor = rect.get();
        tx.read_layout(format!("{}/rows", self.scope), move |_: &mut State, column, tx| {
            let Some([_, y, _, h]) = column else {
                // A parent can remount while a previously read child is hidden.
                if page.scope.starts_with("child-log:") {
                    saved.0.borrow_mut().positions.insert(path, (page, at));
                }
                return;
            };
            if h <= view.get() {
                // A temporary fit isn't a jump to Latest. Freeze the old geometry:
                // the live rectangles are about to be overwritten by this frame.
                let mut streaming = page.streaming.clone();
                if let Some(s) = &mut streaming { s.rect = Live::new(s.rect.get()); }
                let frozen = Page {
                    scope: page.scope.clone(), text_revision: page.text_revision, wrapped: None, preview: None, streaming,
                    answers: page.answers.iter().cloned().map(|mut a| { a.rect = Live::new(a.rect.get()); a }).collect(),
                    viewport: Live::new(page.viewport.get()), rows: vec![(row_key, Live::new(anchor))],
                };
                tx.release_stick_bottom(page.scope.clone());
                saved.0.borrow_mut().positions.insert(path, (Rc::new(frozen), at));
            } else {
                edge.set(y + h);
                tx.scroll_to_instant(path, 0., at.offset[1]);
            }
        });

        tx.read_layout(key.clone(), move |_: &mut State, layout, tx| {
            if bottom.get() != 0. && let Some([_, y, w, h]) = layout {
                if let Some((prose, start, height, mark, fraction)) = moved && height.get() > 0. {
                    let through = if mark.get() != 0. { mark.get() - start.get() } else { height.get() };
                    tx.scroll_key_to(prose, if fraction < 0. { -fraction } else { -through * fraction });
                    return;
                }
                let limit = bottom.get() - y - viewport.get();
                // Measure only text that was already there. Neither more paragraphs
                // nor a later turn growing should change the wrapping correction.
                let through = end.map_or(h, |(part, mark, after, log)| {
                    let edge = if mark.get() != 0. { mark.get() } else { part.get() };
                    // A later tool can move the old answer into the log. Keep
                    // the offset rather than scaling by the new answer's height.
                    // Work logs can also grow as an open thinking step streams.
                    if edge == 0. || (log && edge - y + after > height) { height } else { edge - y + after }
                });
                let range = (old_range + through - height).min(limit);
                // The glyph box can stop a few points short of its line box.
                let reflow = ((resized_text || width != w) && (through - height).abs() > 5.) || into >= limit;
                let target = if reflow && into > 0. { into * range.max(0.) / old_range } else { into };
                // A turn that now fits needs space above it. Stay outside the
                // transcript's 48-point Latest threshold if the reader was there.
                tx.scroll_key_to(key, -target.min(limit - remaining.min(48.)));
            }
        });
    }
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

/// `ui.input`, in the settings' interface font at the text size.
pub fn input(size: f32, owner: String, chat: Option<String>, scrolls: Scrolls) -> HostNode {
    HostNode::new("input", move |a| {
        let key = a.string("key").filter(|k| !k.is_empty()).ok_or("ui.input needs a `key`, unique in the window")?.to_owned();
        let mut edit = EDITS.with(|m| m.borrow().get(&key).cloned()).unwrap_or_default();
        let field = a.string("temporary");
        let temporary = field.is_some();
        if chat.is_some() {
            let mut saved = scrolls.0.borrow_mut();
            if !temporary && saved.temporary_field.is_some() {
                saved.positions.retain(|_, (p, _)| !p.scope.starts_with("field:"));
            }
            saved.temporary_field = field.map(str::to_owned);
        }
        let held = if temporary {
            scrolls.0.borrow_mut().held_draft.get_or_insert_with(|| edit.text.clone());
            None
        } else {
            scrolls.0.borrow_mut().held_draft.take()
        };
        if let Some(value) = a.string("value")
            && edit.text != value
        {
            if !temporary && held.as_deref() != Some(value) { scrolls.forget("editor-viewport"); }
            let mut fresh = TextEdit::new(value);
            fresh.focused = edit.focused;
            edit = fresh;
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
        let draft = scrolls.clone();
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
            .on_input_selection(move |s: &mut State, _| selection(s, &k2))
            .on_focus_change({
                let k = key.clone();
                move |s: &mut State, focused, _| {
                    if focused {
                        s.input_focus = Some(k.clone());
                    } else if s.input_focus.as_deref() == Some(k.as_str()) {
                        s.input_focus = None;
                    }
                    redraw(s, &k)
                }
            })
            .on_input_change(move |s: &mut State, tx| {
                if !temporary { draft.forget("editor-viewport"); }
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
            let viewport = rune::col().key("editor-viewport").w_full()
                .scroll(rune::ScrollSpec { stick_bottom: false })
                .child(field.grow(1.));
            field = scrolls.watch(viewport, Vec::new(), false, None, Some(key));
        }
        if let Some(report) = a.press_later("onHeight") {
            field = field.on_layout_tx(move |s: &mut State, [_, _, w, h], tx| {
                report.run(s, tx, vec![("height", Data::Number(h.into())), ("width", Data::Number(w.into()))]);
            });
        }
        Ok(field)
    })
    .props(|p| matches!(p, "key" | "value" | "placeholder" | "label" | "onChange" | "onSubmit" | "onHeight" | "acceptImages" | "temporary" | "keys" | "onKey" | "newlineOnEnter" | "disabled"))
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
pub fn message(default_size: f32, scrolls: Scrolls) -> HostNode {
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
        if let Some(id) = a.string("output") {
            let mut saved = scrolls.0.borrow_mut();
            let scope = format!("tool:{id}");
            if let Some((page, _)) = saved.positions.values().find(|(page, _)| page.scope == scope)
                && let (Some(old), Some(path)) = (&page.preview, &page.wrapped)
                && old != source
            {
                // Prefer the entire preview in a completed result. When the
                // 4 KiB live tail rolls, its longest surviving suffix starts a line.
                let full = source.find(old).map(|start| ("preview", start, start + old.len()));
                let overlap = || old.match_indices('\n').find_map(|(i, _)| {
                    let rest = &old[i + 1..];
                    (!rest.is_empty() && source.starts_with(rest)).then_some(("overlap", 0, rest.len()))
                });
                if let Some((kind, start, mut end)) = full.or_else(overlap) {
                    if old.ends_with('\n') && end < source.len() { end = source.ceil_char_boundary(end + 1); }
                    message = message.text_highlight(rune::TextHighlight::new(start..end, rune::Color::WHITE.alpha(0.)).key(format!("{kind}:{path}")));
                }
            }
            // The host sends a small rolling tail, not the whole live result.
            if a.flag("streaming") { saved.preview = Some(source.to_owned()); }
        }
        // Reading a host prop consumes it; leave ordinary message keys to Rune.
        if let Some(row) = a.string("answerRow") && let Some(key) = a.string("key") {
            let mut saved = scrolls.0.borrow_mut();
            if let Some(old) = saved.positions.values().filter_map(|(page, _)| page.streaming.as_ref()).find(|s| s.key == key)
                && let Some(end) = old.bytes && end > 0 && end < source.len()
            {
                // A trailing newline already occupied a blank line. Include
                // the first glyph on that line so the old height still counts it.
                let end = if source.as_bytes()[end - 1] == b'\n' { source.ceil_char_boundary(end + 1) } else { end };
                message = message.text_highlight(rune::TextHighlight::new(0..end, rune::Color::WHITE.alpha(0.)).key(format!("end:{key}")));
            }
            message = message.key(key.to_owned());
            let rect = Live::new([0.; 4]);
            let end = StreamEnd { row: row.into(), key: key.into(), bytes: Some(source.len()), rect: rect.clone() };
            if a.flag("streaming") { saved.streaming = Some(end); } else { saved.thought = Some(end); }
            message = message.drawn_rect_into(&rect);
        }
        // Literal messages (including tool output) must not interpret Markdown or change copy ranges.
        for range in crate::links::plain_links(source) {
            let target = &source[range.clone()];
            message = message.link(rune::Link::new(range, target));
        }
        Ok(message.link_menu(false).on_link(crate::links::activate).on_link_hover(crate::links::hover))
    })
    .props(|p| matches!(p, "key" | "size" | "mono" | "color" | "answerRow" | "streaming" | "output"))
}

// Rune numbers code and diagram sources together, but numbers diffs separately.
fn trailing_diagram(source: &str) -> Option<usize> {
    use rune_kit::markdown::Block;
    let blocks = rune_kit::markdown::parse_cached(source);
    let mut stack: Vec<_> = blocks.iter().rev().collect();
    let mut sources = 0;
    while let Some(block) = stack.pop() {
        match block {
            Block::Mermaid(_) if stack.is_empty() => return Some(sources),
            Block::Code(_) | Block::Mermaid(_) => sources += 1,
            Block::List { items, .. } => stack.extend(items.iter().flatten().rev()),
            Block::Quote(inner) => stack.extend(inner.iter().rev()),
            _ => {}
        }
    }
    None
}

/// `ui.markdown`, at the text size (`size`), in the settings' fonts.
pub fn markdown(size: f32, chat: bool, scrolls: Scrolls) -> HostNode {
    HostNode::new("markdown", move |a| {
        let source = a.content().map(str::to_owned).or_else(|| a.string("source").map(str::to_owned)).unwrap_or_default();
        // drovx's mode, not the system's (`a.dark()`): the theme's canvas is dark or light.
        let dark = a.palette("canvas").map_or(a.dark(), |c| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b < 0.2);
        let mut style = style(dark, size, &|name| a.palette(name));
        let selectable = !matches!(a.data("selectable"), Some(Data::Bool(false)));
        // Chat has a separate Markdown button. A drag must not expand to whole source blocks.
        let mut mark = None;
        let mut diagram_end = None;
        let mut drawn = None;
        if let (Some(row), Some(key)) = (a.string("answerRow"), a.string("partPath")) {
            let mut saved = scrolls.0.borrow_mut();
            let bytes = source.trim_end().len();
            // Only remeasure on reflow, not on every token. Rune maps the old
            // prefix through the *current* Markdown, including links completed
            // since the last frame. The highlight rectangle ends at its last glyph.
            if let Some((page, old)) = saved.positions.values().find_map(|(page, _)| {
                if a.flag("step") && let Some((part, id, _)) = page.reading_answer()
                    && key == format!("prose:{}:{id}", part.row)
                {
                    return Some((page, part));
                }
                page.streaming.as_ref().filter(|s| s.key == key).map(|s| (page, s))
            }) && let Some(end) = old.bytes && end > 0 && end < bytes
                && (a.flag("step") || page.text_revision != saved.text_revision || rune::memo::layout_size(&page.scope).is_none_or(|size| size[0] != page.viewport.get()[2]))
            {
                // A rendered diagram has no glyphs. Its fence index stays stable
                // as more Markdown arrives, even across chunk boundaries.
                if let Some(prefix) = source.get(..end).filter(|p| p.contains("```") || p.contains("~~~"))
                    && let Some(index) = trailing_diagram(prefix)
                {
                    diagram_end = Some((index, format!("end:{key}")));
                }
                mark = Some((0..end, rune_kit::Highlight::new().key(format!("end:{key}")).bg(rune::Color::WHITE.alpha(0.))));
            }
            if a.flag("active") || a.flag("step") {
                let rect = Live::new([0.; 4]);
                let end = StreamEnd { row: row.into(), key: key.into(), bytes: Some(bytes), rect: rect.clone() };
                if a.flag("step") {
                    saved.thought = Some(end);
                } else {
                    if a.flag("streaming") { saved.streaming = Some(end.clone()); }
                    saved.answers.push(end);
                }
                drawn = Some(rect);
            }
        }
        let mut md = rune_kit::Markdown::new(source).wrap_anywhere(true).streaming(a.flag("streaming"))
            .highlights(mark).selectable(selectable).copy_source(!chat);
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
                .diagram_frame(move |mut card, d| {
                    if let Some((index, key)) = &diagram_end && *index == d.index { card.set_key(key.clone()); }
                    diagram(card, "diagram", d.index, d.source)
                });
        }
        // As for ui.message, refocusing the composer between down and drag loses the anchor.
        let mut body = md.render(&style).w_full().preserve_focus_on_press(chat && selectable);
        if let Some(rect) = drawn { body = body.drawn_rect_into(&rect); }
        Ok(body)
    })
    .props(|p| matches!(p, "source" | "streaming" | "active" | "step" | "answerRow" | "partPath" | "selectable" | "onCopyCode" | "copiedCode" | "key"))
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
