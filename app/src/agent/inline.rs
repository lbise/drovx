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
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

mod markdown;

const MAX_ENCODED: usize = images::MAX_BYTES.div_ceil(3) * 4;

#[derive(Default)]
struct Answer {
    length: usize,
    display: String,
    ids: Vec<String>,
}

#[derive(Default)]
pub(super) struct Inline {
    pub supported: bool,
    answers: HashMap<(String, String), Answer>,
    questions: HashMap<(String, bool), Value>,
    sources: HashMap<String, Arc<str>>,
    // Only visible references start loads. Evicted pictures can load again on scroll.
    previews: HashMap<String, Option<rune::Image>>,
    loaded: VecDeque<String>,
    bytes: usize,
}

impl Inline {
    pub fn reset(&mut self) {
        *self = Self { supported: self.supported, ..Self::default() };
    }

    // Part content grows only by appended deltas. A replacement history resets this map.
    pub fn answer(&mut self, turn: &str, part: &str, text: &str) -> String {
        if !text.contains("![") {
            return text.to_owned();
        }
        let Answer { length, display, ids } = self.answers.entry((turn.into(), part.into())).or_default();
        if *length != text.len() {
            *length = text.len();
            let mut next = Vec::new();
            *display = markdown::prepare(text, |src| {
                let id = ids.get(next.len()).filter(|id| self.sources[*id].as_ref() == src).cloned()
                    .unwrap_or_else(|| register(&mut self.sources, src));
                next.push(id.clone());
                id
            });
            for (_, id) in ids.iter().enumerate().filter(|(i, id)| next.get(*i) != Some(*id)) {
                self.sources.remove(id);
            }
            *ids = next;
        }
        display.clone()
    }

    pub fn ask(&mut self, part: &InputRequestResponsePart) -> Value {
        self.questions.entry((part.request.id.clone(), part.response.is_some())).or_insert_with(|| {
            let mut ask = crate::ask::describe(part);
            let mut prepare = |field: &mut Value| {
                if let Value::String(text) = field {
                    *text = markdown::prepare(text, |src| register(&mut self.sources, src));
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

    fn finish(&mut self, id: String, picture: Option<rune::Image>) {
        if !self.sources.contains_key(&id) {
            self.previews.remove(&id);
            return;
        }
        self.bytes += picture.as_ref().map_or(0, rune::Image::decoded_bytes);
        self.previews.insert(id.clone(), picture);
        self.loaded.push_back(id);
        while self.bytes > 192 << 20 || self.loaded.len() > 512 {
            let oldest = self.loaded.pop_front().unwrap();
            if let Some(Some(old)) = self.previews.remove(&oldest) {
                self.bytes -= old.decoded_bytes();
            }
        }
    }
}

fn register(sources: &mut HashMap<String, Arc<str>>, src: &str) -> String {
    let id = format!("preview:{}", images::revision());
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

fn decode(data: &str) -> Option<rune::Image> {
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};
    let bytes = STANDARD.decode(data).ok()?;
    if bytes.len() > images::MAX_BYTES || !matches!(image::guess_format(&bytes), Ok(Png | Jpeg | WebP | Gif)) {
        return None;
    }
    let limits = rune::ImageLimits::new().with_max_source_side(32_768).with_max_pixels(16_000_000).with_max_alloc(96 << 20);
    let picture = rune::ImageCache::new(Arc::new(|| {})).load_scaled_with_limits(bytes, 2048., 1., limits);
    picture.wait().ok()?;
    Some(picture)
}

/// One short-lived connection through the same Unix socket (or SSH forward).
/// The action stream never queues behind a multi-megabyte preview.
fn read_remote(socket: &Path, instance: &str, path: &str) -> Option<String> {
    let mut stream = UnixStream::connect(socket).ok()?;
    let timeout = Some(Duration::from_secs(15));
    stream.set_read_timeout(timeout).ok()?;
    stream.set_write_timeout(timeout).ok()?;
    let msg = json!({"jsonrpc":"2.0","id":1,"method":"drovx/readImage","params":{"instance":instance,"path":path}});
    writeln!(stream, "{msg}").ok()?;
    let mut line = String::new();
    BufReader::new(stream.take((MAX_ENCODED + 256) as u64)).read_line(&mut line).ok()?;
    let mut reply: Value = serde_json::from_str(&line).ok()?;
    match reply["result"].take() {
        Value::String(data) if data.len() <= MAX_ENCODED => Some(data),
        _ => None,
    }
}

impl Conversation {
    pub fn preview(&self, id: &str) -> Option<rune::Image> {
        self.view.lock().unwrap().inline.previews.get(id).cloned().flatten()
    }

    pub fn load_preview(self: &Arc<Self>, id: &str) {
        let mut v = self.view.lock().unwrap();
        let Some(src) = v.inline.sources.get(id).cloned() else { return };
        if v.inline.previews.contains_key(id) {
            return;
        }
        let remote = self.socket.clone().filter(|_| v.inline.supported).map(|socket| (socket, v.instance.clone()));
        let id = id.to_owned();
        v.inline.previews.insert(id.clone(), None);
        let chat = Arc::downgrade(self);
        crate::host::PENDING.fetch_add(1, Ordering::SeqCst);
        rune_psychoscript::spawn_blocking(move || {
            let picture = if let Some(data) = embedded(&src) {
                decode(data)
            } else if let Some((socket, instance)) = remote && let Some(path) = path(&src) {
                read_remote(&socket, &instance, &path).as_deref().and_then(decode)
            } else {
                None
            };
            if let Some(chat) = chat.upgrade() {
                chat.view.lock().unwrap().inline.finish(id, picture);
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
            let id = register(&mut cache.sources, "missing.png");
            cache.finish(id, None);
        }
        let id = register(&mut cache.sources, "new.png");
        let png = include_bytes!("../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png");
        cache.finish(id.clone(), decode(&STANDARD.encode(png)));
        assert_eq!(cache.previews.len(), 512);
        assert_eq!(cache.previews[&id].as_ref().unwrap().size(), Some([32, 32]));
    }

    #[test]
    fn tall_screenshots_are_scaled_but_the_pixel_limit_still_applies() {
        for (w, h, accept) in [(1, 8193, true), (4001, 4000, false)] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::GrayImage::new(w, h).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            assert_eq!(decode(&STANDARD.encode(bytes.into_inner())).is_some(), accept);
        }
    }

    #[test]
    fn embedded_pictures_accept_only_supported_bounded_images() {
        use image::ImageFormat::*;
        for (format, mime) in [(Png, "png"), (Jpeg, "jpeg"), (Gif, "gif"), (WebP, "webp")] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbImage::new(17, 9).write_to(&mut bytes, format).unwrap();
            let src = format!("data:image/{mime};base64,{}", STANDARD.encode(bytes.into_inner()));
            assert_eq!(decode(embedded(&src).unwrap()).unwrap().size(), Some([17, 9]));
        }
        assert!(embedded(&format!("data:image/png;base64,{}", "A".repeat(MAX_ENCODED + 1))).is_none());
        assert!(decode(&STANDARD.encode(b"\x89PNG\r\n\x1a\n")).is_none());
        assert!(decode(&STANDARD.encode(b"<svg/>")).is_none());
    }
}
