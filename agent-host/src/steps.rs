//! A turn's steps as AHP carries them: one-line labels for Pi's tool calls ("read src/a.c lines
//! 40–90", "bash make test → exit 2", "edit src/b.c +3 −1") and their results as AHP tool result
//! content (text, images as embedded resources, an edit as a file edit).
//!
//! The label is the tool call's `invocationMessage` while it runs and its `pastTenseMessage` once
//! done. Paths inside the agent's folder are shown relative to it.

use std::path::Path;

use serde_json::{Value, json};

/// `s` on one line of at most `max` characters, with "…" when cut.
fn one_line(s: &str, max: usize) -> String {
    let first = s.trim().lines().next().unwrap_or("").trim();
    let more = s.trim().lines().count() > 1;
    let mut out: String = first.chars().take(max).collect();
    if first.chars().count() > max || more {
        out.push('…');
    }
    out
}

/// `path` relative to `cwd` when inside it.
fn rel(path: &str, cwd: &Path) -> String {
    Path::new(path)
        .strip_prefix(cwd)
        .ok()
        .filter(|r| !r.as_os_str().is_empty())
        .map(|r| r.display().to_string())
        .unwrap_or_else(|| path.to_owned())
}

fn arg<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args[name].as_str().filter(|s| !s.is_empty())
}

/// What the tool call is doing: its name and what it works on.
pub fn invocation(name: &str, args: &Value, cwd: &Path) -> String {
    let path = || arg(args, "path").map(|p| rel(p, cwd));
    let detail = match name {
        "read" => path().map(|p| {
            let (offset, limit) = (args["offset"].as_i64(), args["limit"].as_i64());
            match (offset, limit) {
                (Some(o), Some(l)) if l > 0 => format!("{p} lines {o}–{}", o + l - 1),
                (Some(o), None) => format!("{p} from line {o}"),
                (None, Some(l)) if l > 0 => format!("{p} lines 1–{l}"),
                _ => p,
            }
        }),
        "edit" | "write" => path(),
        "delegate" => arg(args, "title").map(|title| one_line(title, 80)),
        "bash" => arg(args, "command").map(|c| one_line(c, 120)),
        "grep" | "find" => arg(args, "pattern").map(|pattern| match path() {
            Some(p) => format!("{} in {p}", one_line(pattern, 80)),
            None => one_line(pattern, 80),
        }),
        "ls" => Some(path().unwrap_or_else(|| ".".into())),
        // Its first question.
        "ask_user" => args["questions"][0]["question"].as_str().map(|q| one_line(q, 80)),
        // Another tool: its first text argument.
        _ => args.as_object().and_then(|o| o.values().find_map(|v| v.as_str().filter(|s| !s.trim().is_empty()))).map(|s| one_line(s, 80)),
    };
    match detail {
        Some(d) => format!("{name} {d}"),
        None => name.to_owned(),
    }
}

#[test]
fn patch_headers_are_not_edits_but_header_like_lines_inside_hunks_are() {
    let patch = "--- a\n+++ a\n@@ -1 +1 @@\n----\n+++i;\n@@ -7,0 +8 @@\n+more\n";
    assert_eq!(diff_stats(patch), (2, 1));
}

/// In Pi's single-file patch, only the lines before the first hunk are file headers.
pub fn diff_stats(patch: &str) -> (i64, i64) {
    let (mut added, mut removed) = (0, 0);
    for line in patch.lines().skip_while(|line| !line.starts_with("@@")) {
        match line.as_bytes().first() {
            Some(b'+') => added += 1,
            Some(b'-') => removed += 1,
            _ => {}
        }
    }
    (added, removed)
}

/// What the tool call did: the invocation, and its outcome when that says more (an exit code, a
/// failure, the lines an edit changed).
pub fn past(name: &str, args: &Value, result: &Value, failed: bool, cwd: &Path) -> String {
    let base = invocation(name, args, cwd);
    let exit = result["structuredContent"]["exit_code"].as_i64();
    match (name, exit, result["details"]["patch"].as_str()) {
        ("bash", Some(code), _) if code != 0 => format!("{base} → exit {code}"),
        (_, _, _) if failed => format!("{base} → failed"),
        ("edit", _, Some(patch)) => {
            let (added, removed) = diff_stats(patch);
            format!("{base} +{added} −{removed}")
        }
        _ => base,
    }
}

/// Pi's result content blocks as AHP tool result content: text, and images as embedded resources.
pub fn content(blocks: &Value) -> Vec<Value> {
    blocks
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| match b["type"].as_str() {
            Some("text") => Some(json!({ "type": "text", "text": b["text"].as_str().unwrap_or("") })),
            Some("image") => Some(json!({ "type": "embeddedResource", "data": b["data"], "contentType": b["mimeType"] })),
            _ => None,
        })
        .collect()
}

/// The most a running tool's live output shows: its last lines, up to this many bytes.
const PREVIEW_BYTES: usize = 4096;

/// A running tool's partial content, for a live preview: its text cut to the last lines that fit
/// in [`PREVIEW_BYTES`] (the finished result carries the whole output).
pub fn preview(blocks: &Value) -> Vec<Value> {
    let mut content = content(blocks);
    for c in &mut content {
        let Some(text) = c["text"].as_str().filter(|t| t.len() > PREVIEW_BYTES) else { continue };
        let mut from = text.len() - PREVIEW_BYTES;
        while !text.is_char_boundary(from) {
            from += 1;
        }
        // From the start of a line, when there is one in the tail.
        let tail = &text[from..];
        let tail = tail.find('\n').filter(|at| at + 1 < tail.len()).map_or(tail, |at| &tail[at + 1..]);
        c["text"] = tail.into();
    }
    content
}

/// A tool call's result as AHP's `chat/toolCallComplete` carries it, with drovx's additions in
/// `_meta`: `drovx/diff` (an edit's unified patch) and `drovx/durationMs`.
pub fn complete(turn: &str, id: &str, name: &str, args: &Value, end: &Value, cwd: &Path) -> Value {
    let result = &end["result"];
    let failed = end["isError"] == true;
    let mut content = content(&result["content"]);
    let mut meta = serde_json::Map::new();
    if let Some(ms) = end["durationMs"].as_i64() {
        meta.insert("drovx/durationMs".into(), ms.into());
    }
    if let Some(patch) = result["details"]["patch"].as_str().filter(|_| !failed) {
        meta.insert("drovx/diff".into(), patch.into());
        let path = arg(args, "path").unwrap_or("");
        let file = if Path::new(path).is_absolute() { path.to_owned() } else { cwd.join(path).display().to_string() };
        let uri = format!("file://{file}");
        let (added, removed) = diff_stats(patch);
        content.push(json!({ "type": "fileEdit", "after": { "uri": uri, "content": { "uri": uri } }, "diff": { "added": added, "removed": removed } }));
    }
    let mut r = json!({ "success": !failed, "pastTenseMessage": past(name, args, result, failed, cwd), "content": content });
    if let Some(s) = result.get("structuredContent").filter(|s| s.is_object()) {
        r["structuredContent"] = s.clone();
    }
    if failed {
        let text: Vec<&str> = result["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect();
        r["error"] = json!({ "message": text.join("\n") });
    }
    let mut action = json!({ "type": "chat/toolCallComplete", "turnId": turn, "toolCallId": id, "result": r });
    if !meta.is_empty() {
        action["_meta"] = Value::Object(meta);
    }
    action
}
