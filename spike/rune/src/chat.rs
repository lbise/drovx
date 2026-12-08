//! The Pi transcript of one Rex block, read through `prototypes/pi-stream/reader.mjs` (the same
//! stream the app will use over SSH), drawn with rune-kit's Markdown: code, `diff` and `mermaid`
//! fences come with it.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use rune::{El, ScrollSpec, TextEdit, Waker, col, el, row, text};
use rune_kit::{Kit, Markdown};
use serde_json::{Value, json};

const READER_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../prototypes/pi-stream/reader.mjs");
const READER: &str = include_str!("../../../prototypes/pi-stream/reader.mjs");

#[derive(Default)]
pub struct Model {
    /// The extension's state.json, as last streamed.
    pub state: Value,
    pub alive: bool,
    /// Session entries, oldest first (all branches: a tree move is not handled here).
    pub entries: Vec<Value>,
    pub error: Option<String>,
    /// Moves on every change, so the view can tell.
    pub version: u64,
}

pub struct Chat {
    pub model: Arc<Mutex<Model>>,
    stdin: Option<ChildStdin>,
    _child: Option<Child>,
    pub draft: TextEdit,
    /// The model version the view last drew.
    pub seen: u64,
}

impl Chat {
    /// Starts the reader for `block`: on this machine, or on `ssh` (an `ssh` destination such as
    /// `user@host`) with the reader sent inline, so nothing is installed there.
    pub fn open(block: &str, ssh: Option<&str>, waker: Waker) -> Chat {
        let model = Arc::new(Mutex::new(Model::default()));
        let mut command = match ssh {
            None => {
                let mut c = Command::new("node");
                c.arg(READER_PATH).arg(block);
                c
            }
            Some(host) => {
                use base64::Engine;
                let b64 = base64::engine::general_purpose::STANDARD.encode(READER);
                // A block id is `block:<uuid>`: nothing in it needs quoting beyond the single quotes.
                let remote = format!("node --input-type=module -e \"$(echo {b64} | base64 -d)\" -- '{block}'");
                let mut c = Command::new("ssh");
                c.arg("-T").arg(host).arg(remote);
                c
            }
        };
        let spawned = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) => {
                model.lock().unwrap().error = Some(format!("cannot start the reader: {e}"));
                return Chat { model, stdin: None, _child: None, draft: TextEdit::new(""), seen: 0 };
            }
        };
        let stdout = child.stdout.take().expect("piped");
        let shared = model.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(event) = serde_json::from_str::<Value>(&line) else { continue };
                let mut m = shared.lock().unwrap();
                match event["t"].as_str() {
                    Some("state") => {
                        m.state = event["state"].clone();
                        m.alive = event["alive"].as_bool().unwrap_or(false);
                    }
                    Some("session") => m.entries.clear(),
                    Some("entries") => m.entries.extend(event["entries"].as_array().into_iter().flatten().cloned()),
                    Some("error") => m.error = event["error"].as_str().map(str::to_owned),
                    _ => continue,
                }
                m.version += 1;
                drop(m);
                waker();
            }
        });
        Chat { model, stdin: child.stdin.take(), _child: Some(child), draft: TextEdit::new(""), seen: 0 }
    }

    pub fn command(&mut self, command: Value) {
        if let Some(stdin) = &mut self.stdin {
            let _ = writeln!(stdin, "{command}");
        }
    }

    pub fn send(&mut self) {
        let prompt = self.draft.text.trim().to_owned();
        if prompt.is_empty() {
            return;
        }
        self.command(json!({ "type": "prompt", "text": prompt }));
        self.draft = TextEdit::new("");
    }

    pub fn view(&self, kit: &Kit) -> El {
        let m = self.model.lock().unwrap();
        let s = &m.state;
        let model = s["model"]["id"].as_str().unwrap_or("no model");
        let status = if m.alive { s["status"].as_str().unwrap_or("?") } else { "not running" };
        let header = row()
            .w_full()
            .gap(8.)
            .px(12.)
            .py(8.)
            .child(text(format!("Pi · {status}")).font(kit.ty.caption()))
            .child(el().grow(1.))
            .child(text(model.to_owned()).font(kit.ty.caption()));
        let mut body = col().w_full().gap(10.).px(16.).py(12.);
        for entry in &m.entries {
            if let Some(el) = entry_view(entry, kit) {
                body = body.child(el);
            }
        }
        if let Some(stream) = s["stream"]["text"].as_str().filter(|t| !t.is_empty()) {
            body = body.child(Markdown::new(stream).streaming(true).build(kit));
        }
        if let Some(error) = m.error.as_deref().or(s["error"].as_str()) {
            body = body.child(text(format!("error: {error}")).color(kit.c.danger.fg));
        }
        col()
            .w_full()
            .h_full()
            .min_h(0.)
            .child(header)
            .child(col().w_full().grow(1.).min_h(0.).scroll(ScrollSpec::stick_bottom()).child(body))
    }
}

/// One session entry: user and assistant text, one line per tool call; other entries are skipped.
fn entry_view(entry: &Value, kit: &Kit) -> Option<El> {
    if entry["type"] != "message" {
        return None;
    }
    let message = &entry["message"];
    let parts = message["content"].as_array();
    let text_of = |kind: &str| -> String {
        match &message["content"] {
            Value::String(s) if kind == "text" => s.clone(),
            _ => parts
                .into_iter()
                .flatten()
                .filter(|p| p["type"] == kind)
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
        }
    };
    match message["role"].as_str()? {
        "user" => Some(
            el().w_full()
                .px(12.)
                .py(8.)
                .radius(8.)
                .fill(kit.c.layer_02)
                .child(Markdown::new(text_of("text")).build(kit)),
        ),
        "assistant" => {
            let mut c = col().w_full().gap(6.);
            let prose = text_of("text");
            if !prose.trim().is_empty() {
                c = c.child(Markdown::new(prose).selectable(true).build(kit));
            }
            for call in parts.into_iter().flatten().filter(|p| p["type"] == "toolCall") {
                let args = call["arguments"].to_string();
                let args: String = args.chars().take(100).collect();
                c = c.child(text(format!("▸ {} {args}", call["name"].as_str().unwrap_or("tool"))).font(kit.ty.caption()).color(kit.c.text_muted));
            }
            Some(c)
        }
        _ => None,
    }
}
