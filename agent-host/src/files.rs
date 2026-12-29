//! File completions run on the pane's machine. One walker per requesting connection;
//! typing ahead supersedes a walk rather than starting a second one.

use std::collections::BinaryHeap;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender, TryRecvError};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde_json::{Value, json};

pub fn worker(cwd: PathBuf, out: Sender<String>) -> Sender<(Value, String)> {
    let (tx, rx) = mpsc::channel::<(Value, String)>();
    std::thread::spawn(move || {
        let cwd = cwd.canonicalize().unwrap_or(cwd);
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

// WalkBuilder opens ignore files itself, including links and pipes. Only parse
// bounded, regular .gitignore files; never wait on a checkout-supplied stream.
fn rules(dir: &Path) -> Option<Gitignore> {
    const MAX: u64 = 1024 * 1024;
    let file = File::options().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(dir.join(".gitignore")).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX { return None; }
    let mut bytes = Vec::new();
    file.take(MAX + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX { return None; }
    let mut builder = GitignoreBuilder::new(dir);
    for line in String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').lines() {
        let _ = builder.add_line(None, line);
    }
    builder.build().ok()
}

fn ignored(active: &[Gitignore], path: &Path, dir: bool) -> bool {
    active.iter().rev().map(|r| r.matched(path, dir)).find(|m| !m.is_none()).is_some_and(|m| m.is_ignore())
}

fn search(cwd: &Path, token: &str, mut cancelled: impl FnMut() -> bool) -> Vec<Value> {
    let quoted = token.starts_with("@\"");
    let query = &token[if quoted { 2 } else { 1 }..];
    let relative = query.starts_with("./");
    let query = query.strip_prefix("./").unwrap_or(query).to_lowercase();
    // Load parent rules only within this repository. A standalone pane is its own root.
    let root = cwd.ancestors().find(|p| p.join(".git").exists()).unwrap_or(cwd);
    let parents: Vec<_> = cwd.ancestors().skip(1).take_while(|p| p.starts_with(root)).collect();
    let mut active = Vec::new();
    // Descend just as the walk does: a negation cannot reopen an excluded parent.
    for parent in parents.into_iter().rev() {
        if ignored(&active, parent, true) { return Vec::new(); }
        active.extend(rules(parent));
    }
    let mut walk = walkdir::WalkDir::new(cwd).into_iter();
    // Bound both memory and the SSH reply, not which files can match.
    let mut best = BinaryHeap::new();
    while let Some(entry) = walk.next() {
        if cancelled() { return Vec::new(); }
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let dir = entry.file_type().is_dir();
        // Depth-first traversal: drop rules on leaving a directory, nearest match wins.
        while active.last().is_some_and(|r| !path.starts_with(r.path())) {
            active.pop();
        }
        if entry.file_name() == ".git" || ignored(&active, path, dir) {
            if dir { walk.skip_current_dir(); }
            continue;
        }
        if dir {
            active.extend(rules(path));
            continue;
        }
        if !entry.file_type().is_file() { continue; }
        let Some(path) = path.strip_prefix(cwd).ok().and_then(Path::to_str) else { continue };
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
