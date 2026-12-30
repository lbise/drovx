//! Chat input images. Keep the payload out of the shard's heap and its per-frame JSON. An
//! image node resolves a small, conversation-local handle only on a decoded-cache miss.
use super::{Conversation, View};
use ahp_types::state::{MessageAttachment as Attachment, MessageEmbeddedResourceAttachment as Embedded};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];
const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_IMAGES: usize = 4;

// Turn IDs can repeat on resume, and draft positions can be reused after a removal.
pub(super) fn revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn image(bytes: &[u8], label: String) -> Result<Attachment, String> {
    if bytes.len() > MAX_BYTES {
        return Err(format!("{label} is over 5 MiB. Choose a smaller image."));
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mime = match reader.format() {
        Some(image::ImageFormat::Png) => "image/png",
        Some(image::ImageFormat::Jpeg) => "image/jpeg",
        Some(image::ImageFormat::WebP) => "image/webp",
        Some(image::ImageFormat::Gif) => "image/gif",
        _ => return Err(format!("{label}: choose a PNG, JPEG, WebP or GIF image.")),
    };
    let (w, h) = reader.into_dimensions().map_err(|e| format!("Cannot open {label}: {e}"))?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 16_000_000 {
        return Err(format!("{label}: choose an image up to 16 megapixels."));
    }
    Ok(Attachment::EmbeddedResource(Embedded {
        label,
        range: None,
        display_kind: Some("image".into()),
        meta: None,
        data: STANDARD.encode(bytes),
        content_type: mime.into(),
        selection: None,
        extra: Default::default(),
    }))
}

#[test]
fn outgoing_images_still_stop_at_five_mib() {
    let mut png = include_bytes!("../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png").to_vec();
    png.resize(5 << 20, 0);
    assert!(image(&png, "shot".into()).is_ok());
    png.push(0);
    assert!(image(&png, "shot".into()).unwrap_err().contains("5 MiB"));
}

fn read_files(paths: Vec<PathBuf>) -> Result<Vec<Attachment>, String> {
    paths
        .iter()
        .map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if !path.is_file() {
                return Err(format!("{name} is not a file."));
            }
            let mut bytes = Vec::new();
            std::fs::File::open(path).and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)).map_err(|e| format!("Cannot read {name}: {e}"))?;
            image(&bytes, name)
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Images {
    pub(super) supported: bool,
    pub(super) history: u64,
    pub(super) draft: Vec<Attachment>,
    pub(super) sending: Vec<Attachment>,
    loading: bool,
    draft_id: u64,
}

impl Images {
    pub(super) fn refs(&self, owner: &str, pictures: &[Attachment]) -> Vec<Value> {
        let rev = if owner.is_empty() { self.draft_id } else { self.history };
        pictures
            .iter()
            .enumerate()
            .filter_map(|(i, a)| match a {
                Attachment::EmbeddedResource(r) if r.content_type.starts_with("image/") => {
                    Some(json!({ "src": format!("chat-image:{rev}:{i}:{owner}"), "label": r.label }))
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn restore(&mut self, images: impl IntoIterator<Item = Attachment>) {
        self.draft.extend(images);
        self.draft_id = revision();
    }
}

impl View {
    pub(super) fn message(&self, text: &str) -> Result<Value, String> {
        if self.images.loading {
            return Err("Wait for the image to load before sending.".into());
        }
        let mut m = json!({ "text": text, "origin": { "kind": "user" } });
        if !self.images.draft.is_empty() {
            // Stopping can bring several queued messages back into one draft.
            if self.images.draft.len() > MAX_IMAGES {
                return Err("Remove images until there are at most four in this message.".into());
            }
            if !self.images.supported {
                return Err("This agent host cannot send images. Open a new agent pane or remove the images.".into());
            }
            if self.current_model().is_some_and(|m| m.supports_vision == Some(false)) {
                return Err("Choose a model that accepts images or remove the images.".into());
            }
            m["attachments"] = json!(self.images.draft);
        } else if text.trim().is_empty() {
            return Err("Nothing to send".into());
        }
        Ok(m)
    }

    fn attachments(&self, owner: &str) -> Option<&[Attachment]> {
        if self.pending.as_ref().is_some_and(|(id, _)| id == owner) {
            return Some(&self.images.sending);
        }
        let chat = self.chat.as_ref()?;
        let message = chat
            .active_turn
            .as_ref()
            .filter(|t| t.id == owner)
            .map(|t| &t.message)
            .or_else(|| chat.turns.iter().find(|t| t.id == owner).map(|t| &t.message))
            .or_else(|| chat.queued_messages.iter().flatten().find(|m| m.id == owner).map(|m| &m.message))?;
        message.attachments.as_deref()
    }

    fn picture(&self, src: &str) -> Option<&Embedded> {
        let (rev, rest) = src.strip_prefix("chat-image:")?.split_once(':')?;
        let (index, owner) = rest.split_once(':')?;
        let items = if owner.is_empty() {
            if rev.parse::<u64>().ok()? != self.images.draft_id {
                return None;
            }
            &self.images.draft
        } else {
            if rev.parse::<u64>().ok()? != self.images.history {
                return None;
            }
            self.attachments(owner)?
        };
        match items.get(index.parse::<usize>().ok()?)? {
            Attachment::EmbeddedResource(r) if r.content_type.starts_with("image/") => Some(r),
            _ => None,
        }
    }
}

impl Conversation {
    pub fn image_bytes(&self, src: &str) -> Result<Vec<u8>, String> {
        let v = self.view.lock().unwrap();
        let r = v.picture(src).ok_or("Image no longer available")?;
        STANDARD.decode(&r.data).map_err(|e| e.to_string())
    }

    pub fn reuse_images(&self, turn: &str) -> Result<(), String> {
        let mut v = self.view.lock().unwrap();
        let items = v.attachments(turn).ok_or("Images no longer available")?;
        if items.len() + v.images.draft.len() > MAX_IMAGES {
            return Err("Attach up to four images per message.".into());
        }
        // A resumed message can contain images that did not come from this app.
        let mut images = Vec::new();
        for a in items {
            if let Attachment::EmbeddedResource(r) = a
                && r.content_type.starts_with("image/")
            {
                images.push(image(&STANDARD.decode(&r.data).map_err(|e| e.to_string())?, r.label.clone())?);
            }
        }
        v.images.restore(images);
        Ok(())
    }

    pub fn remove_image(&self, src: &str) {
        let mut v = self.view.lock().unwrap();
        if let Some(i) = v.images.refs("", &v.images.draft).iter().position(|p| p["src"] == src) {
            v.images.draft.remove(i);
            v.images.draft_id = revision();
            v.notice = None;
        }
    }

    pub fn paste_image(&self, bytes: &[u8]) {
        self.attached(image(bytes, "Pasted image".into()).map(|a| vec![a]));
    }

    pub fn attached(&self, result: Result<Vec<Attachment>, String>) {
        let mut v = self.view.lock().unwrap();
        v.notice = match result {
            Ok(images) if images.len() + v.images.draft.len() > MAX_IMAGES => Some("Attach up to four images per message.".into()),
            Ok(images) => {
                v.images.restore(images);
                None
            }
            Err(why) => Some(why),
        };
        self.news.store(true, Ordering::SeqCst);
    }

    pub fn attach_files(self: &std::sync::Arc<Self>, paths: Vec<PathBuf>) {
        if paths.len() > MAX_IMAGES {
            return self.attached(Err("Attach up to four images per message.".into()));
        }
        let mut v = self.view.lock().unwrap();
        if v.images.loading {
            return;
        }
        v.images.loading = true;
        v.notice = Some("Loading images…".into());
        drop(v);
        self.news.store(true, Ordering::SeqCst);
        let conv = self.clone();
        let load = move || {
            let result = read_files(paths);
            conv.attached(result);
            conv.view.lock().unwrap().images.loading = false;
            if let Some(wake) = crate::WAKER.lock().unwrap().as_ref() {
                wake();
            }
        };
        if self.recorded {
            load();
        } else {
            std::thread::spawn(load);
        }
    }
}
