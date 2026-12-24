//! Markdown pictures belong to one chat history. Only the agent host opens paths;
//! embedded pictures also work in recordings and with an older host.
use super::{Conversation, images};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, atomic::Ordering, mpsc};
use std::time::Duration;

const MAX_ENCODED: usize = images::MAX_BYTES.div_ceil(3) * 4;

#[derive(Default)]
pub(super) struct Inline {
    pub supported: bool,
    generation: u64,
    sources: HashMap<String, String>,
    // None while loading or after failure: don't ask again on every streamed token.
    pictures: HashMap<u64, Option<rune::Image>>,
    replies: HashMap<String, mpsc::Sender<String>>,
    loading: usize,
    bytes: usize,
}

impl Inline {
    // Several embedded screenshots can exceed the shard's entire heap. Keep
    // the original Markdown in Rust for the renderer and the copy button.
    pub fn project(&mut self, state: &mut Value) {
        self.sources.clear();
        let mut shorten = |field: &mut Value| {
            if let Value::String(source) = field && source.contains("data:") && source.contains("![") {
                let id = key(source).to_string();
                self.sources.insert(id.clone(), std::mem::take(source));
                *field = json!({"source": id});
            }
        };
        for turn in state["turns"].as_array_mut().unwrap() {
            for part in turn["parts"].as_array_mut().unwrap() {
                if part["kind"] == "markdown" {
                    shorten(&mut part["text"]);
                }
            }
            for ask in turn["asks"].as_array_mut().into_iter().flatten() {
                for q in ask["questions"].as_array_mut().into_iter().flatten() {
                    // The transcript only shows the title and answer.
                    q["message"] = Value::Null;
                    q["options"] = Value::Null;
                }
            }
        }
        if let Some(questions) = state["ask"].get_mut("questions").and_then(Value::as_array_mut) {
            for q in questions {
                shorten(&mut q["message"]);
                for o in q["options"].as_array_mut().into_iter().flatten() {
                    shorten(&mut o["description"]);
                }
            }
        }
    }

    pub fn reset(&mut self) {
        *self = Self { supported: self.supported, generation: images::revision(), ..Self::default() };
    }

    pub fn reply(&mut self, msg: &Value) -> bool {
        let Some(id) = msg["id"].as_str().filter(|id| id.starts_with("image:")) else { return false };
        if let Some(tx) = self.replies.remove(id)
            && let Some(data) = msg["result"].as_str().filter(|s| s.len() <= MAX_ENCODED)
        {
            let _ = tx.send(data.to_owned());
        }
        true
    }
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
    let limits = rune::ImageLimits::new().with_max_pixels(16_000_000).with_max_alloc(96 << 20);
    let picture = rune::ImageCache::new(Arc::new(|| {})).load_scaled_with_limits(bytes, 2048., 1., limits);
    picture.wait().ok()?;
    Some(picture)
}

fn key(src: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    src.hash(&mut hash);
    hash.finish()
}

impl Conversation {
    pub fn markdown(&self, id: &str) -> Option<String> {
        self.view.lock().unwrap().inline.sources.get(id).cloned()
    }

    pub fn inline_image(self: &Arc<Self>, src: &str) -> Option<rune::Image> {
        let key = key(src);
        let mut v = self.view.lock().unwrap();
        let history = v.inline.generation;
        let cache = &mut v.inline;
        if let Some(found) = cache.pictures.get(&key) {
            return found.clone();
        }
        // A completed load wakes the view to pick up the next visible sources.
        if cache.loading >= 4 || cache.pictures.len() >= 512 || cache.bytes >= 192 << 20 {
            return None;
        }
        let id = format!("image:{}", images::revision());
        let (tx, rx) = mpsc::channel();
        if let Some(data) = embedded(src) {
            tx.send(data.to_owned()).ok()?;
        } else if cache.supported {
            let path = path(src)?;
            let msg = json!({"jsonrpc":"2.0", "id":id, "method":"drovx/readImage", "params":{"path":path}});
            self.out.lock().unwrap().as_ref()?.send(msg.to_string()).ok()?;
            cache.replies.insert(id.clone(), tx);
        } else {
            return None;
        }
        cache.pictures.insert(key, None);
        cache.loading += 1;
        let chat = Arc::downgrade(self);
        crate::host::PENDING.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || {
            let picture = rx.recv_timeout(Duration::from_secs(15)).ok().and_then(|s| decode(&s));
            if let Some(chat) = chat.upgrade() {
                let mut v = chat.view.lock().unwrap();
                if v.inline.generation == history {
                    let cache = &mut v.inline;
                    cache.replies.remove(&id);
                    cache.loading -= 1;
                    if let Some(image) = picture {
                        cache.bytes += image.decoded_bytes();
                        cache.pictures.insert(key, Some(image));
                    }
                    drop(v);
                    chat.changed(&crate::wake);
                }
            }
            crate::host::PENDING.fetch_sub(1, Ordering::SeqCst);
        });
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
