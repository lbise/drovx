//! File completions run on the pane's machine. One walker per requesting connection;
//! typing ahead supersedes a walk rather than starting a second one.

use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender, TryRecvError};

use serde_json::{Value, json};

pub fn worker(cwd: PathBuf, out: Sender<String>) -> Sender<(Value, String)> {
    let (tx, rx) = mpsc::channel::<(Value, String)>();
    std::thread::spawn(move || {
        let mut pending = None;
        while let Some((id, token)) = pending.take().or_else(|| rx.recv().ok()) {
            let items = search(&cwd, &token, || match rx.try_recv() {
                Ok(newer) => { pending = Some(newer); true }
                Err(e) => e == TryRecvError::Disconnected,
            });
            if out.send(crate::result(&id, json!({ "items": items }))).is_err() {
                break;
            }
        }
    });
    tx
}

fn search(cwd: &Path, token: &str, mut cancelled: impl FnMut() -> bool) -> Vec<Value> {
    let quoted = token.starts_with("@\"");
    let query = &token[if quoted { 2 } else { 1 }..];
    let relative = query.starts_with("./");
    let query = query.strip_prefix("./").unwrap_or(query).to_lowercase();
    let walk = ignore::WalkBuilder::new(cwd)
        .hidden(false).require_git(false).ignore(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    // Bound both memory and the SSH reply, not which files can match.
    let mut best = BinaryHeap::new();
    for entry in walk.flatten() {
        if cancelled() {
            return Vec::new();
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) { continue; }
        let Some(path) = entry.path().strip_prefix(cwd).ok().and_then(Path::to_str) else { continue };
        if path.contains(['\n', '\r']) { continue; }
        if let Some(rank) = rank(&path.to_lowercase(), &query) {
            best.push((rank, entry.depth(), path.len(), path.to_owned()));
            if best.len() > 7 { best.pop(); }
        }
    }
    let end = token.encode_utf16().count();
    best.into_sorted_vec().into_iter().map(|(_, _, _, path)| {
        // Pi's editor removes the @ trigger. Don't turn a leading ! into a shell command.
        let prefix = if relative || path.starts_with('!') { "./" } else { "" };
        // Pi's autocompleteSeparatorRegex: whitespace and CJK punctuation.
        let separator = |c: char| c.is_whitespace() || "·—‘’“”…、。〃〈〉《》「」『』【】〔〕〖〗〘〙〚〛〜〝〞〟〰〽゠・﹅﹆！（），．：；？［］｛｝｡｢｣､･𖿢".contains(c);
        let quote = if quoted || path.contains(separator) { "\"" } else { "" };
        json!({ "insertText": format!("{quote}{prefix}{path}{quote} "), "rangeStart": 0, "rangeEnd": end,
            "attachment": { "type": "simple", "label": path, "_meta": { "drovx/source": "file" } } })
    }).collect()
}

fn rank(path: &str, query: &str) -> Option<u8> {
    let name = path.rsplit('/').next()?;
    if name == query { return Some(0); }
    if name.starts_with(query) { return Some(1); }
    if name.contains(query) { return Some(2); }
    if path.contains(query) { return Some(3); }
    let mut letters = path.chars();
    query.chars().all(|q| letters.any(|c| c == q)).then_some(4)
}
