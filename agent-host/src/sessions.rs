//! The folder's conversations, read from Pi's session folder: Pi's RPC lists none, so the host
//! reads the files as Pi's own `/resume` picker does (`session-format.md`; Pi's
//! `buildSessionInfo`). Each `.jsonl` file whose header names the agent's folder is one
//! conversation: its title (its name, else its first message), its last activity (its newest
//! user or assistant message, else when it started) and its message count (Pi's: every message
//! entry). They are AHP session summaries (`listSessions`), newest first, with the conversation's
//! ID, its message count and whether the agent is on it in `_meta`.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// One conversation file, read.
struct Info {
    path: PathBuf,
    id: String,
    created: String,
    title: String,
    /// The last activity, in ms since the epoch.
    modified: i64,
    messages: i64,
}

/// Whether two folders are the same one.
fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// A message's text: a string, or its text blocks.
fn text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}

fn millis(at: &Value) -> Option<i64> {
    at.as_str()?.parse::<jiff::Timestamp>().ok().map(|t| t.as_millisecond())
}

/// Reads the conversation file `path`, if it is one of folder `cwd`.
fn read(path: &Path, cwd: &Path) -> Option<Info> {
    let mut lines = BufReader::new(std::fs::File::open(path).ok()?).lines().map_while(Result::ok);
    let header: Value = serde_json::from_str(&lines.next()?).ok()?;
    if header["type"] != "session" || !header["cwd"].as_str().is_some_and(|c| same_folder(Path::new(c), cwd)) {
        return None;
    }
    let (mut name, mut first, mut messages, mut last) = (None, None, 0, None::<i64>);
    for line in lines {
        let Ok(entry) = serde_json::from_str::<Value>(&line) else { continue };
        match entry["type"].as_str() {
            Some("session_info") => name = entry["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned),
            Some("message") => {
                messages += 1;
                let m = &entry["message"];
                let role = m["role"].as_str().unwrap_or("");
                if !matches!(role, "user" | "assistant") || m.get("content").is_none() {
                    continue;
                }
                if let Some(at) = m["timestamp"].as_i64().or_else(|| millis(&entry["timestamp"])) {
                    last = Some(last.map_or(at, |l| l.max(at)));
                }
                let said = text(&m["content"]);
                if first.is_none() && role == "user" && !said.is_empty() {
                    first = Some(said);
                }
            }
            _ => {}
        }
    }
    let modified = last.filter(|l| *l > 0).or_else(|| millis(&header["timestamp"])).or_else(|| {
        let at = std::fs::metadata(path).ok()?.modified().ok()?;
        Some(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64)
    })?;
    let title = name.or(first).map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_else(|| "(no messages)".into());
    let title = if title.chars().count() > 200 { format!("{}…", title.chars().take(200).collect::<String>()) } else { title };
    Some(Info {
        path: path.to_owned(),
        id: header["id"].as_str()?.to_owned(),
        created: header["timestamp"].as_str().unwrap_or("").to_owned(),
        title,
        modified,
        messages,
    })
}

/// The conversations of folder `cwd` in session folder `dir`, newest first, as AHP session
/// summaries; `current`: the one the agent is on.
pub fn list(dir: &Path, cwd: &Path, current: Option<&str>) -> Vec<Value> {
    let mut found: Vec<Info> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| read(&p, cwd))
        .collect();
    found.sort_by_key(|i| std::cmp::Reverse(i.modified));
    found
        .into_iter()
        .map(|i| {
            let modified = jiff::Timestamp::from_millisecond(i.modified).map(|t| t.to_string()).unwrap_or_default();
            json!({
                "provider": "pi", "title": i.title, "status": 1, "resource": format!("file://{}", i.path.display()),
                "createdAt": i.created, "modifiedAt": modified,
                "_meta": { "drovx/conversation": i.id, "drovx/messages": i.messages, "drovx/current": current == Some(i.id.as_str()) },
            })
        })
        .collect()
}

/// The file of conversation `id` in session folder `dir` (Pi names it `<time>_<id>.jsonl`).
pub fn find(dir: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("_{id}.jsonl");
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| !id.is_empty() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&suffix)))
}
