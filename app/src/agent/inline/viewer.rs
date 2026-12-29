//! The side viewer and a temporary workspace modal share the original-image controls.
//! Zoom is in physical pixels per source pixel;
//! only the final placement converts to Rune's layout points.
use super::{Conversation, Inline, Load, Picture, Transfers, images};
use crate::State;
use rune::{Cursor, El, ImageFilter, Phase, TextStyle, col, el, row, text};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak, atomic::Ordering};

#[derive(Clone)]
struct Siblings {
    directory: Arc<Path>,
    names: Arc<[String]>,
    index: usize,
}

impl Siblings {
    fn new(path: &str, result: serde_json::Value) -> Option<Self> {
        let path = Path::new(path);
        let names: Vec<String> = serde_json::from_value(result).ok()?;
        if names.len() > 4096 || names.iter().any(|name| {
            let file = Path::new(name);
            file.file_name() != Some(name.as_ref()) || name.contains('\0')
                || !file.extension().is_some_and(|ext| images::EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
        }) { return None; }
        let selected = path.file_name()?.to_str()?;
        let index = names.binary_search_by(|name| name.as_str().cmp(selected)).ok()?;
        let directory = Arc::from(path.parent()?);
        Some(Self { directory, names: names.into(), index })
    }
}

#[derive(Clone, Default)]
pub(super) struct Viewer {
    pub(super) request: u64,
    pub(super) id: String,
    pub(super) source: Arc<str>,
    pub(super) transfers: Arc<Transfers>,
    siblings: Option<Siblings>,
    picture: Option<Picture>,
    full: bool,
    zoom: Option<f32>,
    pan: [f32; 2],
    reading_y: Option<f32>,
}

impl Inline {
    pub(in crate::agent) fn reconnect(&mut self, replay: bool) {
        let (viewer, modal) = (self.viewer.take(), self.modal.take());
        self.reset();
        if replay { (self.viewer, self.modal) = (viewer, modal); }
    }

    // Streaming Markdown can retire a display handle. Keep the selected
    // source for Retry, scoped to this viewer, never for automatic previews.
    pub(super) fn selected(&self, id: &str, modal: bool) -> Option<Arc<str>> {
        let slot = if modal { &self.modal } else { &self.viewer };
        slot.as_ref().filter(|v| v.id == id).map(|v| v.source.clone())
    }

    pub(super) fn select(&mut self, id: &str, source: Arc<str>, reading_y: Option<f32>, modal: bool) -> &Viewer {
        let reading_y = self.viewer.as_ref().map_or(reading_y, |v| v.reading_y);
        let slot = if modal { &mut self.modal } else { &mut self.viewer };
        slot.insert(Viewer {
            request: images::revision(), id: id.into(), source,
            full: slot.as_ref().is_some_and(|v| v.full),
            reading_y,
            ..Viewer::default()
        })
    }

    fn for_request(&mut self, request: u64) -> Option<&mut Viewer> {
        self.modal.iter_mut().chain(&mut self.viewer).find(|v| v.request == request)
    }

    pub(super) fn complete(&mut self, request: u64, picture: Picture) {
        if let Some(v) = self.for_request(request) {
            v.picture = Some(picture);
        }
    }

    #[cfg(test)]
    pub(in crate::agent) fn viewed_size(&self) -> Option<[u32; 2]> {
        self.viewer.as_ref()?.picture.as_ref()?.as_ref().ok()?.size()
    }

    pub(in crate::agent) fn disconnect(&mut self) {
        *self = Self { viewer: self.viewer.take(), modal: self.modal.take(), ..Self::default() };
        for v in self.modal.iter_mut().chain(&mut self.viewer) {
            v.request = images::revision();
            v.transfers = Arc::default();
            v.picture = Some(Err(super::OFFLINE));
        }
    }
}

impl Conversation {
    // Do not hold up a readable preview waiting for directory permissions or a slow listing.
    pub(super) fn list_images(self: &Arc<Self>, socket: PathBuf, instance: String, path: String, request: u64, transfers: Weak<Transfers>) {
        let chat = Arc::downgrade(self);
        crate::host::PENDING.fetch_add(1, Ordering::SeqCst);
        rune_psychoscript::spawn_blocking(move || {
            if transfers.strong_count() > 0
                && let Ok(result) = super::image_request(&socket, &instance, &path, "drovx/listImages", Some(&transfers))
                && let Some(siblings) = Siblings::new(&path, result)
                && let Some(chat) = chat.upgrade()
            {
                chat.adjust(request, |v| v.siblings = Some(siblings));
                chat.changed(&crate::wake);
            }
            crate::host::PENDING.fetch_sub(1, Ordering::SeqCst);
        });
    }

    fn adjust(&self, request: u64, change: impl FnOnce(&mut Viewer)) {
        if let Some(v) = self.view.lock().unwrap().inline.for_request(request) {
            change(v);
        }
    }

    fn focus_viewer(&self, s: &State, tx: &mut rune::Tx, modal: bool) {
        if modal { return tx.focus("image-modal", false); }
        if let Some(pane) = s.agents.get(&self.id) {
            crate::rex::client::focus_agent(s, &pane.block, tx);
        }
        tx.focus(format!("viewer:{}", self.id), false);
    }

    pub fn fullscreen(&self) -> bool {
        self.view.lock().unwrap().inline.viewer.as_ref().is_some_and(|v| v.full)
    }

    // Keep the same chat subtree mounted, even under the fullscreen overlay.
    pub fn beside(self: &Arc<Self>, chat: El, s: &State, w: f32, h: f32, scale: f32) -> El {
        let viewer = self.view.lock().unwrap().inline.viewer.clone();
        let wide = w >= 48. * s.settings.font_size;
        let (vw, vh) = if wide { ((w * 0.46).round(), h) } else { (w, (h * 0.42).round()) };
        let mut split = if wide { row() } else { col() }.w_full().h_full();
        let body = col().key("conversation").min_w(0.).min_h(0.).clip_soft(0.).child(chat);
        let Some(v) = viewer else { return split.child(body.w_full().h_full()) };
        split = split.child(if wide { body.size(w - vw, h) } else { body.size(w, h - vh) });
        if v.full { split } else { split.child(v.panel(self, s, vw, vh, scale, false)) }
    }

    pub fn image_modal(self: &Arc<Self>, s: &State, (w, h): (f32, f32), scale: f32) -> Option<El> {
        let v = self.view.lock().unwrap().inline.modal.clone()?;
        let chat = self.clone();
        let inset = 16_f32.min(w * 0.025).min(h * 0.025);
        let panel = v.panel(self, s, w - 2. * inset, h - 2. * inset, scale, true)
            .radius(6.).clip_rounded(6.).outline(1., -1., s.theme().c("border"))
            // Dismiss before Rune clears focus, so composer autofocus can't race the return to the opener.
            .label("Image viewer").modal_trap().on_escape(move |_: &mut State, _| chat.view.lock().unwrap().inline.modal = None);
        Some(el().absolute(0., 0.).size(w, h).center().fill(s.theme().c("canvas").alpha(0.8)).child(panel))
    }

    pub fn overlay(self: &Arc<Self>, s: &State, (w, h): (f32, f32), scale: f32) -> Option<El> {
        let v = self.view.lock().unwrap().inline.viewer.clone().filter(|v| v.full)?;
        let chat = self.clone();
        let request = v.request;
        Some(v.panel(self, s, w, h, scale, false).absolute(0., 0.)
            .modal(false, move |_: &mut State| chat.adjust(request, |v| v.full = false)))
    }
}

impl Viewer {
    pub(super) fn step(&mut self, delta: isize) -> Option<&Self> {
        let siblings = self.siblings.as_mut()?;
        let index = siblings.index.checked_add_signed(delta)?;
        let name = siblings.names.get(index)?;
        let path = siblings.directory.join(name);
        // A colon in a bare filename must never turn a sibling into a URI.
        let path = if siblings.directory.as_os_str().is_empty() && name.contains(':') { Path::new(".").join(path) } else { path };
        self.source = Arc::from(path.to_str()?);
        siblings.index = index;
        self.request = images::revision();
        self.transfers = Arc::default();
        self.picture = None;
        self.pan = [0.; 2];
        self.zoom = None;
        Some(self)
    }

    fn panel(&self, chat: &Arc<Conversation>, s: &State, w: f32, h: f32, scale: f32, modal: bool) -> El {
        let root = if modal { "image-modal".to_owned() } else { format!("viewer:{}", chat.id) };
        let theme = s.theme();
        let size = s.settings.font_size;
        let font = TextStyle::new(size - 1., 500.);
        let side = size + 14.;
        let bar = side + 10.;
        let request = self.request;
        let button = |key: &str, label: &'static str, icon: Option<&str>| {
            let content = match icon {
                Some(name) => rune::icon(crate::icons::get(name, "regular").unwrap(), size + 2.),
                None => text(label).font(font),
            };
            el().key(format!("{root}:{key}")).role("button").label(label).help(label)
                .focusable(modal).press_on_return().focus_ring(1., -1., theme.c("accent"))
                .min_w(side).h(side).px(6.).center().radius(4.).cursor(Cursor::Pointer)
                .hover(theme.c("hover")).press(theme.c("selected")).preserve_focus_on_press(true)
                .child(content.color(theme.c("text")))
        };
        let toolbar = || row().w_full().h(bar).items_center().px(6.).gap(4.).fill(theme.c("card"));
        let toggle = chat.clone();
        let close = chat.clone();
        let expand = if self.full { ("Back to chat (Esc)", "arrows-in") } else { ("Fullscreen", "arrows-out") };
        let path = super::name(&self.source);
        let name = self.siblings.as_ref().map_or(path, |files| &files.names[files.index]);
        let mut title = toolbar()
            .child(text(name.to_owned()).font(font).color(theme.c("text")).grow(1.).min_w(0.).truncate_middle().help(path.to_owned()));
        let mut extra = None;
        if let Some(files) = &self.siblings {
            let count = files.names.len();
            let position = text(format!("{} / {count}", files.index + 1)).font(font).color(theme.c("muted"));
            let step = |key, label, icon, delta, enabled: bool| {
                let b = button(key, label, Some(icon));
                if !enabled { return b.disabled(true).opacity(0.4).cursor(Cursor::Default); }
                let chat = chat.clone();
                b.on_press_tx(move |s: &mut State, tx| {
                    chat.focus_viewer(s, tx, modal);
                    chat.load_image(Load::Step(delta));
                })
            };
            let nav = if count == 1 { position } else {
                row().items_center().gap(4.)
                    .child(step("previous", "Previous image (Left)", "caret-left", -1, files.index > 0))
                    .child(position)
                    .child(step("next", "Next image (Right)", "caret-right", 1, files.index + 1 < count))
            };
            if w < size * (if modal { 32. } else { 23. }) && (modal || count > 1) { extra = Some(toolbar().center().child(nav)); }
            else { title = title.child(nav); }
        }
        let action = if modal {
            button("beside", "Open beside chat", None).fill(theme.c("surface")).on_press_tx(move |s: &mut State, tx| {
                // Move the selection, including pending reads, rather than re-opening a mutable path.
                let inline = &mut toggle.view.lock().unwrap().inline;
                inline.viewer = inline.modal.take();
                if let Some(pane) = s.agents.get(&toggle.id) {
                    crate::rex::client::focus_agent(s, &pane.block, tx);
                }
                tx.focus(crate::agent::composer_key(&toggle.id), false);
            })
        } else {
            button("fullscreen", expand.0, Some(expand.1)).on_press_tx(move |s: &mut State, tx| {
                toggle.focus_viewer(s, tx, false);
                toggle.adjust(request, |v| v.full = !v.full);
            })
        };
        let title = title.child(action)
            .child(button("close", "Close image", Some("x")).on_press_tx_any(move |tx| {
                if modal {
                    close.view.lock().unwrap().inline.modal = None;
                    return;
                }
                // Reflow can pin the transcript to the bottom on widening.
                if let Some(v) = close.view.lock().unwrap().inline.viewer.take() {
                    let key = format!("transcript:{}", close.id);
                    if let Some(y) = v.reading_y { tx.scroll_to_instant(key, 0., y); }
                    else { tx.scroll_to_bottom_instant(key); }
                }
            }));
        let focus = chat.clone();
        let keys = chat.clone();
        let bars = if extra.is_some() { 3. } else { 2. };
        let panel = col().key(root.clone()).size(w, h).clip_soft(0.).fill(theme.c("canvas"))
            .focusable(true).focus_ring(1., -1., theme.c("accent"))
            .on_press_tx(move |s: &mut State, tx| focus.focus_viewer(s, tx, modal))
            .on_key(move |s: &mut State, ev, _| {
                if ev.mods != rune::Mods::default() || !modal && !crate::focused_chat(s).is_some_and(|c| Arc::ptr_eq(&c, &keys)) { return false; }
                let delta = match ev.key { rune::Key::Left => -1, rune::Key::Right => 1, _ => return false };
                keys.load_image(Load::Step(delta));
                true
            }).child(title).children(extra);
        let Some(Ok(image)) = &self.picture else {
            let mut status = col().grow(1.).min_h(0.).w_full().padding(12.).center().gap(8.);
            let reason = self.picture.as_ref().and_then(|p| p.as_ref().err());
            status = status.child(text(reason.copied().unwrap_or("Loading image…")).font(font)
                .color(theme.c("muted")).w_full().wrap());
            if reason.is_some() {
                let (chat, id) = (chat.clone(), self.id.clone());
                let listed = self.siblings.is_some();
                let reading_y = self.reading_y;
                status = status.child(button("retry", "Retry", None).fill(theme.c("surface")).on_press_tx_any(move |_| {
                    if listed { chat.load_image(Load::Step(0)); } else { chat.load_image(Load::Open { id: &id, reading_y, modal }); }
                }));
            }
            return panel.child(status);
        };
        let [iw, ih] = image.size().unwrap();
        let (iw, ih) = (iw as f32, ih as f32);
        let vh = (h - bars * bar).max(1.);
        let fit = (w / iw).min(vh / ih) * scale;
        let zoom = self.zoom.unwrap_or(fit);
        let (pw, ph) = (iw * zoom / scale, ih * zoom / scale);
        let limit = [((pw - w) / 2.).max(0.), ((ph - vh) / 2.).max(0.)];
        let clamp = move |p: [f32; 2]| [p[0].clamp(-limit[0], limit[0]), p[1].clamp(-limit[1], limit[1])];
        let pan = clamp(self.pan);
        let (x, y) = ((w - pw) / 2. + pan[0], (vh - ph) / 2. + pan[1]);
        let drag = chat.clone();
        let stage = el().key(format!("{root}:stage")).size(w, vh).clip_soft(0.)
            .cursor(Cursor::Grab).on_drag(move |s: &mut State, d, tx| {
                if d.phase == Phase::Down {
                    drag.focus_viewer(s, tx, modal);
                    d.set_data_xy(pan);
                }
                let [x, y] = d.data_xy();
                drag.adjust(request, |v| v.pan = clamp([x + d.dx, y + d.dy]));
            });
        thread_local! {
            static CHECKS: rune::Pixels = rune::Pixels::from_rgba(2, 2,
                [[0, 0, 0, 45], [255, 255, 255, 36], [255, 255, 255, 36], [0, 0, 0, 45]].concat());
        }
        let pixels = el().key(format!("{root}:pixels")).absolute(x, y).size(pw, ph).pixel_snap(true)
            .pixels_tile(&CHECKS.with(Clone::clone), [16., 16.]).image_filter(ImageFilter::Nearest)
            .child(el().w_full().h_full().pixels(image.pixels()).image_filter(if zoom >= 1. { ImageFilter::Nearest } else { ImageFilter::Linear }));
        let control = |key, label, icon, next: Option<f32>, reset| {
            let chat = chat.clone();
            let mut b = button(key, label, icon);
            if self.zoom == next && reset { b = b.fill(theme.c("selected")); }
            b.on_press_tx_any(move |_| chat.adjust(request, |v| {
                v.zoom = next;
                v.pan = if reset { [0.; 2] } else { pan.map(|x| x * next.unwrap() / zoom) };
            }))
        };
        let step = |factor: f32| Some((zoom * factor).clamp(fit.min(0.01), fit.max(32.)));
        let dimensions = format!("{iw} × {ih}");
        let tools = toolbar()
            .child(text(dimensions.clone()).help(dimensions).font(font).color(theme.c("muted")).min_w(0.).grow(1.).truncate())
            .child(control("fit", "Fit", None, None, true))
            .child(control("actual", "1:1", None, Some(1.), true))
            .child(control("out", "Zoom out", Some("minus"), step(0.8), false))
            .child(control("in", "Zoom in", Some("plus"), step(1.25), false));
        panel.child(stage.child(pixels)).child(tools)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn viewer_siblings_cannot_redirect_the_selected_directory() {
        for invalid in ["../other.png", "nested/file.png", "/abs.png", "file:///a.jpg", "junk.txt", "bad\0.png"] {
            assert!(Siblings::new("renders/a.png", json!(["a.png", invalid])).is_none());
        }
        assert!(Siblings::new("missing.png", json!(["a.png"])).is_none());
        let mut viewer = Viewer {
            siblings: Siblings::new("a.png", json!(["a.png", "data:side.png"])),
            ..Viewer::default()
        };
        let next = viewer.step(1).unwrap();
        assert_eq!(super::super::path(&next.source).as_deref(), Some("./data:side.png"));
    }
}
