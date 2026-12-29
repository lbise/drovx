//! Project image destinations to short history-local references before crossing
//! the JS boundary. The AHP state retains the original Markdown for copying.
use super::{Conversation, images};
use ahp_types::state::InputRequestResponsePart;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak, atomic::Ordering};
use std::time::Duration;

mod markdown;
mod viewer;

const MAX_BYTES: usize = 20 << 20;
const MAX_ENCODED: usize = MAX_BYTES.div_ceil(3) * 4;

#[derive(Default)]
struct Answer {
    length: usize,
    display: String,
    ids: Vec<String>,
}

#[derive(Default)]
pub(super) struct Inline {
    pub supported: bool,
    pub can_list: bool,
    answers: HashMap<(String, String), Answer>,
    questions: HashMap<(String, bool), Value>,
    sources: HashMap<String, Arc<str>>,
    // Only visible references start loads. Evicted pictures can load again on scroll.
    previews: HashMap<String, Option<Picture>>,
    loaded: VecDeque<String>,
    bytes: usize,
    viewer: Option<viewer::Viewer>,
    modal: Option<viewer::Viewer>,
}

impl Inline {
    pub fn reset(&mut self) {
        *self = Self { supported: self.supported, can_list: self.can_list, ..Self::default() };
    }

    // Part content grows only by appended deltas. A replacement history resets this map.
    pub fn answer(&mut self, turn: &str, part: &str, text: &str) -> Value {
        if !text.contains("![") && !text.contains('.') {
            return json!({"kind":"markdown", "id":part, "text":text});
        }
        let Answer { length, display, ids } = self.answers.entry((turn.into(), part.into())).or_default();
        if *length != text.len() {
            *length = text.len();
            let mut next = Vec::new();
            let mut reference = |src: &str, plain: bool| {
                let id = ids.get(next.len()).filter(|id| id.starts_with("path:") == plain && self.sources[*id].as_ref() == src).cloned()
                    .unwrap_or_else(|| register(&mut self.sources, src, plain));
                next.push(id.clone());
                id
            };
            *display = markdown::prepare(text, |src| reference(src, false));
            for path in markdown::mentions(display) {
                reference(&path, true);
            }
            for (_, id) in ids.iter().enumerate().filter(|(i, id)| next.get(*i) != Some(*id)) {
                self.sources.remove(id);
            }
            *ids = next;
        }
        let pictures: Vec<_> = ids.iter().filter_map(|id| {
            let src = &self.sources[id];
            if src.is_empty() { return None; }
            Some(json!({"id":id, "name":name(src)}))
        }).collect();
        json!({"kind":"markdown", "id":part, "text":display, "pictures":pictures})
    }

    pub fn ask(&mut self, part: &InputRequestResponsePart) -> Value {
        self.questions.entry((part.request.id.clone(), part.response.is_some())).or_insert_with(|| {
            let mut ask = crate::ask::describe(part);
            let mut prepare = |field: &mut Value| {
                if let Value::String(text) = field {
                    *text = markdown::prepare(text, |src| register(&mut self.sources, src, false));
                }
            };
            for q in ask["questions"].as_array_mut().unwrap() {
                if part.response.is_some() {
                    // Only the titles and answers appear in the transcript.
                    q["message"] = Value::Null;
                    q["options"] = Value::Null;
                } else {
                    prepare(&mut q["message"]);
                    for o in q["options"].as_array_mut().unwrap() {
                        prepare(&mut o["description"]);
                    }
                }
            }
            ask
        }).clone()
    }

    fn finish(&mut self, id: String, picture: Picture) {
        if !self.sources.contains_key(&id) {
            self.previews.remove(&id);
            return;
        }
        self.bytes += picture.as_ref().map_or(0, rune::Image::decoded_bytes);
        self.previews.insert(id.clone(), Some(picture));
        self.loaded.push_back(id);
        while self.bytes > 192 << 20 || self.loaded.len() > 512 {
            let oldest = self.loaded.pop_front().unwrap();
            if let Some(Some(Ok(old))) = self.previews.remove(&oldest) {
                self.bytes -= old.decoded_bytes();
            }
        }
    }
}

fn name(src: &str) -> &str {
    if src.starts_with("data:") { "Embedded image" }
    else if src.len() > 4096 { "Image" }
    else { src }
}

fn register(sources: &mut HashMap<String, Arc<str>>, src: &str, plain: bool) -> String {
    let kind = if plain { "path" } else { "preview" };
    let id = format!("{kind}:{}", images::revision());
    sources.insert(id.clone(), Arc::from(src));
    id
}

fn path(src: &str) -> Option<String> {
    if src.is_empty() || src.len() > 4096 || src.starts_with("//") {
        return None;
    }
    if src.starts_with("file:///") {
        return url::Url::parse(src).ok()?.to_file_path().ok()?.into_os_string().into_string().ok();
    }
    // Reject all other schemes, including malformed URLs. Never try them as filenames.
    (!src.split('/').next()?.contains(':')).then(|| src.to_owned())
}

fn embedded(src: &str) -> Option<&str> {
    let (header, data) = src.split_once(',')?;
    let mime = header.strip_prefix("data:image/")?.strip_suffix(";base64")?;
    (matches!(mime, "png" | "jpeg" | "webp" | "gif") && data.len() <= MAX_ENCODED).then_some(data)
}

const LARGE: &str = "Image exceeds 20 MiB. Export a smaller file.";
const LEGACY_LARGE: &str = "This agent host can only send images up to 5 MiB. Update the host or export a smaller file.";
const FORMAT: &str = "Unsupported or damaged image. Use PNG, JPEG, WebP or GIF.";
const OFFLINE: &str = "Cannot reach the agent host. Check the connection and try again.";
type Picture = Result<rune::Image, &'static str>;

fn decode(data: &str, original: bool) -> Picture {
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};
    let bytes = STANDARD.decode(data).map_err(|_| FORMAT)?;
    if bytes.len() > MAX_BYTES { return Err(LARGE); }
    if !matches!(image::guess_format(&bytes), Ok(Png | Jpeg | WebP | Gif)) {
        return Err(FORMAT);
    }
    let limits = rune::ImageLimits::new().with_max_source_side(32_768).with_max_pixels(16_000_000).with_max_alloc(96 << 20);
    let cache = rune::ImageCache::new(Arc::new(|| {}));
    let picture = if original {
        cache.load_with_limits(bytes, limits.with_first_frame_only(true))
    } else {
        cache.load_scaled_with_limits(bytes, 2048., 1., limits)
    };
    picture.wait().map_err(|_| "Cannot decode image. Check for damage or export within 8192 px per side and 16 megapixels.")?;
    Ok(picture)
}

// Only the owning viewer holds a strong reference. Replacing or closing it
// interrupts both the directory request and the image read, even over SSH.
#[derive(Default)]
struct Transfers(Mutex<Vec<Weak<UnixStream>>>);

impl Drop for Transfers {
    fn drop(&mut self) {
        for stream in self.0.get_mut().unwrap().iter().filter_map(Weak::upgrade) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// One short-lived connection through the same Unix socket (or SSH forward).
/// The action stream never queues behind a multi-megabyte preview.
fn image_request(socket: &Path, instance: &str, path: &str, method: &str, transfers: Option<&Weak<Transfers>>) -> Result<Value, &'static str> {
    let stream = Arc::new(UnixStream::connect(socket).map_err(|_| OFFLINE)?);
    if let Some(active) = transfers {
        active.upgrade().ok_or(OFFLINE)?.0.lock().unwrap().push(Arc::downgrade(&stream));
    }
    let mut stream = &*stream;
    let timeout = Some(Duration::from_secs(15));
    stream.set_read_timeout(timeout).map_err(|_| OFFLINE)?;
    stream.set_write_timeout(timeout).map_err(|_| OFFLINE)?;
    let mut msg = json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"instance":instance,"path":path,"explain":true}});
    if method == "drovx/readImage" { msg["params"]["maxBytes"] = json!(MAX_BYTES); }
    writeln!(stream, "{msg}").map_err(|_| OFFLINE)?;
    let mut line = String::new();
    let limit = if method == "drovx/listImages" { 1 << 20 } else { MAX_ENCODED + 256 };
    BufReader::new(stream.take(limit as u64)).read_line(&mut line).map_err(|_| OFFLINE)?;
    let mut reply: Value = serde_json::from_str(&line).map_err(|_| OFFLINE)?;
    Ok(reply["result"].take())
}

fn image_data(result: Value) -> Result<String, &'static str> {
    match result {
        Value::String(data) if data.len() <= MAX_ENCODED => Ok(data),
        Value::String(_) => Err(LARGE),
        failure => Err(match failure["reason"].as_str() {
            Some("missing") => "File not found on the agent host. Check the path and try again.",
            Some("unreadable") => "Cannot read this file. Check permissions on the agent host.",
            Some("large") if failure["maxBytes"] == MAX_BYTES => LARGE,
            Some("large") => LEGACY_LARGE,
            Some("format") => FORMAT,
            Some("stale") => OFFLINE,
            // The previous host returns null without a reason.
            _ => "Check the agent path, permissions and file size. Older hosts only support images up to 5 MiB.",
        }),
    }
}

enum Load<'a> {
    Preview(&'a str),
    Open { id: &'a str, reading_y: Option<f32>, modal: bool },
    Step(isize),
}

impl Conversation {
    pub fn preview(&self, id: &str) -> Option<rune::Image> {
        self.view.lock().unwrap().inline.previews.get(id)?.as_ref()?.as_ref().ok().cloned()
    }

    pub fn preview_size_error(&self, id: &str) -> Option<&'static str> {
        match self.view.lock().unwrap().inline.previews.get(id)? {
            Some(Err(reason @ (LARGE | LEGACY_LARGE))) => Some(reason),
            _ => None,
        }
    }

    pub fn load_preview(self: &Arc<Self>, id: &str) {
        if id.starts_with("preview:") { self.load_image(Load::Preview(id)); }
    }

    pub fn inspect(self: &Arc<Self>, id: &str, reading_y: Option<f32>) {
        self.load_image(Load::Open { id, reading_y, modal: false });
    }

    pub fn inspect_modal(self: &Arc<Self>, id: &str, reading_y: Option<f32>) {
        self.load_image(Load::Open { id, reading_y, modal: true });
    }

    fn load_image(self: &Arc<Self>, load: Load<'_>) {
        let mut v = self.view.lock().unwrap();
        let (id, src, viewer) = match load {
            Load::Preview(id) => {
                let Some(src) = v.inline.sources.get(id).cloned() else { return };
                if v.inline.previews.contains_key(id) { return; }
                v.inline.previews.insert(id.to_owned(), None);
                (id.to_owned(), src, None)
            }
            Load::Open { id, reading_y, modal } => {
                let Some(src) = v.inline.sources.get(id).cloned().or_else(|| v.inline.selected(id, modal)) else { return };
                let viewer = v.inline.select(id, src.clone(), reading_y, modal);
                (id.to_owned(), src, Some(viewer))
            }
            Load::Step(delta) => {
                let inline = &mut v.inline;
                let Some(viewer) = inline.modal.as_mut().or(inline.viewer.as_mut()).and_then(|v| v.step(delta)) else { return };
                (viewer.id.clone(), viewer.source.clone(), Some(viewer))
            }
        };
        let request = viewer.map(|v| (v.request, Arc::downgrade(&v.transfers)));
        let remote = self.socket.clone().filter(|_| v.inline.supported).map(|socket| (socket, v.instance.clone()));
        let connected = v.connected;
        let list = v.inline.can_list && matches!(load, Load::Open { .. });
        drop(v);
        if list && let Some((request, transfers)) = &request
            && let Some((socket, instance)) = &remote && let Some(path) = path(&src)
        {
            self.list_images(socket.clone(), instance.clone(), path, *request, transfers.clone());
        }
        let chat = Arc::downgrade(self);
        crate::host::PENDING.fetch_add(1, Ordering::SeqCst);
        rune_psychoscript::spawn_blocking(move || {
            let picture = (|| {
                let original = request.is_some();
                let transfers = request.as_ref().map(|(_, t)| t);
                let cancelled = || transfers.is_some_and(|t| t.strong_count() == 0);
                if cancelled() { return Err(OFFLINE); }
                if let Some(data) = embedded(&src) { return decode(data, original); }
                if src.starts_with("data:") {
                    return Err(if src.len() > MAX_ENCODED { LARGE } else { FORMAT });
                }
                let path = path(&src).ok_or("Only agent files and embedded images can open. Web images are not fetched.")?;
                let (socket, instance) = remote.ok_or(if connected {
                    "This host cannot read images. Start a new agent pane with an updated host."
                } else { OFFLINE })?;
                let result = image_request(&socket, &instance, &path, "drovx/readImage", transfers)?;
                if cancelled() { return Err(OFFLINE); }
                decode(&image_data(result)?, original)
            })();
            if let Some(chat) = chat.upgrade() {
                let mut v = chat.view.lock().unwrap();
                if let Some((request, _)) = request {
                    v.inline.complete(request, picture);
                } else {
                    v.inline.finish(id, picture);
                }
                drop(v);
                chat.changed(&crate::wake);
            }
            crate::host::PENDING.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_visible_picture_can_displace_an_old_one() {
        let mut cache = Inline::default();
        for _ in 0..512 {
            let id = register(&mut cache.sources, "missing.png", false);
            cache.finish(id, Err(OFFLINE));
        }
        let id = register(&mut cache.sources, "new.png", false);
        let png = include_bytes!("../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png");
        cache.finish(id.clone(), decode(&STANDARD.encode(png), false));
        assert_eq!(cache.previews.len(), 512);
        assert_eq!(cache.previews[&id].as_ref().unwrap().as_ref().unwrap().size(), Some([32, 32]));
    }

    #[test]
    fn tall_screenshots_are_scaled_but_the_pixel_limit_still_applies() {
        for (w, h, accept) in [(1, 8193, true), (4001, 4000, false)] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::GrayImage::new(w, h).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            assert_eq!(decode(&STANDARD.encode(bytes.into_inner()), false).is_ok(), accept);
        }
    }

    #[test]
    fn display_limit_counts_decoded_bytes_including_the_last_base64_group() {
        let mut png = include_bytes!("../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png").to_vec();
        png.resize(20 << 20, 0);
        let src = |png: &[u8]| format!("data:image/png;base64,{}", STANDARD.encode(png));
        assert!(decode(embedded(&src(&png)).unwrap(), true).is_ok());
        // One more byte still fits in the same number of base64 characters.
        png.push(0);
        assert_eq!(decode(embedded(&src(&png)).unwrap(), false).err(), Some(LARGE));
        assert!(LARGE.contains("20 MiB"));
        assert_eq!(image_data(json!({"reason":"large","maxBytes":20 << 20})).unwrap_err(), LARGE);
        assert!(image_data(json!({"reason":"large"})).unwrap_err().contains("5 MiB"));
    }

    #[test]
    fn embedded_pictures_accept_only_supported_bounded_images() {
        use image::ImageFormat::*;
        for (format, mime) in [(Png, "png"), (Jpeg, "jpeg"), (Gif, "gif"), (WebP, "webp")] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbImage::new(17, 9).write_to(&mut bytes, format).unwrap();
            bytes.get_mut().resize((5 << 20) + 1, 0);
            let src = format!("data:image/{mime};base64,{}", STANDARD.encode(bytes.into_inner()));
            for original in [true, false] {
                assert_eq!(decode(embedded(&src).unwrap(), original).unwrap().size(), Some([17, 9]));
            }
        }
        assert!(embedded(&format!("data:image/png;base64,{}", "A".repeat(MAX_ENCODED + 1))).is_none());
        assert!(decode(&STANDARD.encode(b"\x89PNG\r\n\x1a\n"), true).is_err());
        assert!(decode(&STANDARD.encode(b"<svg/>"), true).is_err());
    }
}
