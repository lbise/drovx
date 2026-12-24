//! A turn's work as the chat shows it: the agent's steps (thinking, tool calls, and what it wrote
//! between them) folded into one work line, "Read 6 files, edited 2 files, ran 3 commands", and
//! the answer after them.
//!
//! The steps are the turn's response parts up to its last thinking or tool call; the Markdown
//! after it is the answer (while the agent works, text it writes becomes a step when a tool call
//! follows it). Each step has a one-line label: a tool call's is the agent host's (what it is
//! doing while it runs, what it did once done), thinking's and text's their first line. The work
//! line counts tool calls by kind, from the tool's name (Pi's and Claude Code's names alike).
//! Opening a step ([`detail`]) gives its input and output, an edit's diff and the pictures a
//! tool read.

use std::collections::BTreeSet;

use ahp_types::StringOrMarkdown;
use ahp_types::state::{ResponsePart, ToolCallState, ToolInput, ToolResultContent};
use serde_json::{Value, json};

/// What a tool call does, for the work line's counts.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Read,
    Edit,
    Command,
    Search,
    Other,
}

fn kind(tool: &str) -> Kind {
    match tool.to_ascii_lowercase().as_str() {
        "read" | "view" | "read_file" => Kind::Read,
        "edit" | "write" | "multiedit" | "notebookedit" | "apply_patch" => Kind::Edit,
        "bash" | "shell" | "powershell" | "terminal" => Kind::Command,
        "grep" | "find" | "ls" | "glob" | "search" => Kind::Search,
        _ => Kind::Other,
    }
}

pub fn child_step(tool: &str, label: Option<&Value>, state: &str) -> Value {
    let label = label.and_then(Value::as_str).unwrap_or(tool);
    let target = label.strip_prefix(tool).and_then(|s| s.strip_prefix(' '));
    json!({ "kind": "tool", "group": kind_name(kind(tool)), "tool": tool, "label": label, "state": state,
        "target": target, "input": target.unwrap_or(label) })
}

pub fn child_messages(child: &Value) -> Value {
    let Some(rows) = child["messages"].as_array() else { return json!([]) };
    let mut results = std::collections::HashMap::new();
    let live = child["task"]["status"] == "running";
    let mut messages = vec![];
    for row in rows.iter().rev() {
        match row["role"].as_str() {
            Some("result") => {
                results.insert(&row["id"], if row["failed"] == true { "failed" } else { "done" });
            }
            Some("tool") => {
                let state = results.remove(&row["id"]).unwrap_or(if live { "running" } else { "cancelled" });
                let mut step = child_step(row["tool"].as_str().unwrap_or("tool"), Some(&row["label"]), state);
                step["id"] = row["id"].clone();
                messages.push(step);
            }
            _ => messages.push(row.clone()),
        }
    }
    messages.reverse();
    Value::Array(messages)
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Read => "read",
        Kind::Edit => "edit",
        Kind::Command => "command",
        Kind::Search => "search",
        Kind::Other => "other",
    }
}

/// The fields of a tool call the chat reads, whatever its state.
struct Tool<'a> {
    id: &'a str,
    name: &'a str,
    /// Its label: what it does (running) or did (done).
    message: Option<&'a StringOrMarkdown>,
    input: Option<&'a ToolInput>,
    partial: Option<&'a str>,
    content: Option<&'a Vec<ToolResultContent>>,
    meta: Option<&'a serde_json::Map<String, Value>>,
    error: Option<Value>,
    structured: Option<&'a serde_json::Map<String, Value>>,
    /// `preparing` (the agent is still writing its input), `running`, `waiting`, `done`, `failed`
    /// or `cancelled`.
    state: &'static str,
}

fn tool(tc: &ToolCallState) -> Option<Tool<'_>> {
    use ToolCallState as S;
    let base = |id, name, message, input, meta, state| Tool { id, name, message, input, partial: None, content: None, meta, error: None, structured: None, state };
    Some(match tc {
        S::Streaming(s) => Tool { partial: s.partial_input.as_deref(), ..base(&s.tool_call_id, &s.tool_name, s.invocation_message.as_ref(), None, s.meta.as_ref(), "preparing") },
        S::PendingConfirmation(s) => base(&s.tool_call_id, &s.tool_name, Some(&s.invocation_message), s.tool_input.as_ref(), s.meta.as_ref(), "waiting"),
        S::Running(s) => Tool { content: s.content.as_ref(), ..base(&s.tool_call_id, &s.tool_name, Some(&s.invocation_message), s.tool_input.as_ref(), s.meta.as_ref(), "running") },
        S::AuthRequired(s) => base(&s.tool_call_id, &s.tool_name, Some(&s.invocation_message), s.tool_input.as_ref(), s.meta.as_ref(), "waiting"),
        S::PendingResultConfirmation(s) => Tool { content: s.content.as_ref(), ..base(&s.tool_call_id, &s.tool_name, Some(&s.invocation_message), s.tool_input.as_ref(), s.meta.as_ref(), "waiting") },
        S::Completed(s) => Tool {
            content: s.content.as_ref(),
            error: s.error.as_ref().and_then(|e| serde_json::to_value(e).ok()),
            structured: s.structured_content.as_ref(),
            ..base(&s.tool_call_id, &s.tool_name, Some(&s.past_tense_message), s.tool_input.as_ref(), s.meta.as_ref(), if s.success { "done" } else { "failed" })
        },
        S::Cancelled(s) => base(&s.tool_call_id, &s.tool_name, Some(&s.invocation_message), s.tool_input.as_ref(), s.meta.as_ref(), "cancelled"),
        S::Unknown(_) => return None,
    })
}

fn text_of(s: &StringOrMarkdown) -> &str {
    match s {
        StringOrMarkdown::Plain(p) => p,
        StringOrMarkdown::Markdown { markdown } => markdown,
    }
}

/// The first non-empty line of `s`, at most `max` characters.
fn first_line(s: &str, max: usize) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let line = line.trim_start_matches(['#', '>', '*', '-', ' ']);
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    out
}

/// How many of `parts` are the turn's steps: all up to its last thinking or tool call.
fn split(parts: &[ResponsePart]) -> usize {
    parts.iter().rposition(|p| matches!(p, ResponsePart::Reasoning(_) | ResponsePart::ToolCall(_))).map_or(0, |i| i + 1)
}

pub fn answer(parts: &[ResponsePart]) -> &[ResponsePart] {
    &parts[split(parts)..]
}

/// The input as JSON, when it is inline.
fn input_json(t: &Tool) -> Option<Value> {
    match t.input {
        Some(ToolInput::Inline(s)) => serde_json::from_str(s).ok(),
        _ => None,
    }
}

/// `path` relative to `cwd` when inside it.
fn relative(path: &str, cwd: Option<&str>) -> String {
    let inside = cwd.map(|c| c.trim_end_matches('/')).filter(|c| !c.is_empty()).and_then(|c| path.strip_prefix(c)?.strip_prefix('/'));
    inside.filter(|r| !r.is_empty()).unwrap_or(path).to_owned()
}

/// A tool call's input file, from either agent's argument name.
fn path_of(input: &Value) -> Option<&str> {
    input["path"].as_str().or(input["file_path"].as_str()).filter(|p| !p.is_empty())
}

/// What a tool call works on, for the timeline: `target` (a file relative to the agent's folder,
/// a command line, a search pattern; null when the tool says nothing the chat knows how to read),
/// `detail` (a read's lines, the folder searched), `added` and `removed` (an edit's lines),
/// `exitCode` and `durationMs`.
fn facts(t: &Tool, cwd: Option<&str>) -> Value {
    let k = kind(t.name);
    // Other tools have no target to extract; ask_user can repeat megabytes of image data here.
    let input = if k == Kind::Other { Value::Null } else { input_json(t).unwrap_or(Value::Null) };
    let (target, detail) = match k {
        Kind::Read => {
            let lines = match (input["offset"].as_i64(), input["limit"].as_i64()) {
                (Some(o), Some(l)) if l > 0 => Some(format!("lines {o}–{}", o + l - 1)),
                (Some(o), None) => Some(format!("from line {o}")),
                (None, Some(l)) if l > 0 => Some(format!("lines 1–{l}")),
                _ => None,
            };
            (path_of(&input).map(|p| relative(p, cwd)), lines)
        }
        Kind::Edit => (path_of(&input).map(|p| relative(p, cwd)), None),
        Kind::Command => (input["command"].as_str().map(|c| first_line(c, 200) + if c.trim().lines().count() > 1 { " …" } else { "" }), None),
        Kind::Search => (
            input["pattern"].as_str().or(input["query"].as_str()).map(|p| first_line(p, 120)),
            path_of(&input).map(|p| format!("in {}", relative(p, cwd))),
        ),
        Kind::Other => (None, None),
    };
    let (mut added, mut removed) = (None, None);
    for c in t.content.map(Vec::as_slice).unwrap_or_default() {
        if let ToolResultContent::FileEdit(e) = c
            && let Some(d) = &e.diff
        {
            added = Some(added.unwrap_or(0) + d.added.unwrap_or(0));
            removed = Some(removed.unwrap_or(0) + d.removed.unwrap_or(0));
        }
    }
    let meta = |k: &str| t.meta.and_then(|m| m.get(k)).cloned().unwrap_or(Value::Null);
    json!({
        "target": target, "detail": detail, "added": added, "removed": removed,
        "exitCode": t.structured.and_then(|x| x.get("exit_code")).cloned().unwrap_or(Value::Null),
        "durationMs": meta("drovx/durationMs"),
    })
}

/// One step, as the work line lists it.
fn step(p: &ResponsePart, last_running: bool, cwd: Option<&str>) -> Option<Value> {
    match p {
        ResponsePart::ToolCall(tc) => {
            let t = tool(&tc.tool_call)?;
            let label = t.message.map(text_of).filter(|m| !m.is_empty()).unwrap_or(t.name);
            let mut s = json!({ "id": t.id, "kind": "tool", "tool": t.name, "group": kind_name(kind(t.name)), "label": label, "state": t.state });
            // A live tail with no text shouldn't pull the full tool input into JS.
            s["hasOutput"] = t.content.is_some_and(|c| c.iter().any(|x| matches!(x, ToolResultContent::Text(_)))).into();
            if let (Some(s), Value::Object(f)) = (s.as_object_mut(), facts(&t, cwd)) {
                s.extend(f);
            }
            Some(s)
        }
        ResponsePart::Reasoning(r) => {
            let running = last_running && r.duration.is_none();
            let label = first_line(&r.content, 120);
            let label = if label.is_empty() { "Thinking".to_owned() } else { label };
            Some(json!({ "id": r.id, "kind": "thinking", "tool": null, "group": "thinking", "label": label, "state": if running { "running" } else { "done" }, "durationMs": r.duration }))
        }
        ResponsePart::Markdown(m) if !m.content.trim().is_empty() => {
            Some(json!({ "id": m.id, "kind": "text", "tool": null, "group": "text", "label": first_line(&m.content, 120), "state": "done" }))
        }
        _ => None,
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The work line's text: the tool calls counted by kind (files by their path), or "Thought".
fn summary(parts: &[ResponsePart]) -> String {
    let (mut read, mut edited) = (BTreeSet::new(), BTreeSet::new());
    let (mut commands, mut searches, mut others, mut thoughts) = (0, 0, 0, 0);
    for p in parts {
        match p {
            ResponsePart::Reasoning(_) => thoughts += 1,
            ResponsePart::ToolCall(tc) => {
                let Some(t) = tool(&tc.tool_call) else { continue };
                let k = kind(t.name);
                // A file counts once however often it was read or edited.
                let path = || {
                    let input = input_json(&t);
                    let path = input.as_ref().and_then(|i| i["path"].as_str().or(i["file_path"].as_str()).map(str::to_owned));
                    path.unwrap_or_else(|| t.id.to_owned())
                };
                match k {
                    Kind::Read => {
                        read.insert(path());
                    }
                    Kind::Edit => {
                        edited.insert(path());
                    }
                    Kind::Command => commands += 1,
                    Kind::Search => searches += 1,
                    Kind::Other => others += 1,
                }
            }
            _ => {}
        }
    }
    let mut said = Vec::new();
    if !read.is_empty() {
        said.push(format!("read {}", plural(read.len(), "file", "files")));
    }
    if !edited.is_empty() {
        said.push(format!("edited {}", plural(edited.len(), "file", "files")));
    }
    if commands > 0 {
        said.push(format!("ran {}", plural(commands, "command", "commands")));
    }
    if searches > 0 {
        said.push(format!("searched {}", plural(searches, "time", "times")));
    }
    if others > 0 {
        said.push(format!("used {}", plural(others, "other tool", "other tools")));
    }
    if said.is_empty() && thoughts > 0 {
        said.push("thought".into());
    }
    let mut text = said.join(", ");
    if let Some(first) = text.get(..1) {
        text = first.to_uppercase() + &text[1..];
    }
    text
}

/// The files a turn's finished edits changed, in the order first edited: `{ path, added,
/// removed, written }`, each file once with its lines summed. A whole-file write can also
/// have counted edits to the same path.
fn files(steps: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for s in steps.iter().filter(|s| s["group"] == "edit" && s["state"] == "done") {
        let Some(path) = s["target"].as_str() else { continue };
        let at = match out.iter().position(|f| f["path"] == path) {
            Some(at) => at,
            None => {
                out.push(json!({ "path": path, "added": null, "removed": null, "written": false }));
                out.len() - 1
            }
        };
        if s["tool"].as_str().is_some_and(|tool| tool.eq_ignore_ascii_case("write")) {
            out[at]["written"] = json!(true);
        }
        for k in ["added", "removed"] {
            if let Some(n) = s[k].as_i64() {
                out[at][k] = json!(out[at][k].as_i64().unwrap_or(0) + n);
            }
        }
    }
    out
}

/// A turn as the chat reads it: its steps and work line (`null` without steps), and its answer.
/// `running`: the agent is still working on it; `duration` and `started_at` (ms since the epoch)
/// time the work line; `cwd`, the agent's folder, shortens the paths of the files it worked on.
pub fn turn(parts: &[ResponsePart], running: bool, duration: Option<i64>, started_at: Option<i64>, cwd: Option<&str>, mut markdown: impl FnMut(&str, &str) -> String) -> (Value, Vec<Value>) {
    let reply = answer(parts);
    let n = parts.len() - reply.len();
    let answer: Vec<Value> = reply
        .iter()
        .filter_map(|p| match p {
            ResponsePart::Markdown(m) => Some(json!({ "kind": "markdown", "id": m.id, "text": markdown(&m.id, &m.content) })),
            ResponsePart::Error(e) => Some(json!({ "kind": "error", "text": e.error.message })),
            _ => None,
        })
        .collect();
    if n == 0 {
        return (Value::Null, answer);
    }
    let steps: Vec<Value> = parts[..n].iter().enumerate().filter_map(|(i, p)| step(p, running && i + 1 == parts.len(), cwd)).collect();
    // The step running now: one that runs, else one the agent is still preparing.
    let now = |state: &str| steps.iter().rev().find(|s| running && s["state"] == state).map(|s| s["label"].clone());
    let current = now("running").or_else(|| now("preparing")).unwrap_or(Value::Null);
    let failed = steps.iter().filter(|s| s["state"] == "failed").count();
    let cancelled = steps.iter().filter(|s| s["state"] == "cancelled").count();
    let work = json!({
        "summary": summary(&parts[..n]), "current": current, "failed": failed, "cancelled": cancelled,
        "duration": duration, "startedAt": started_at, "files": files(&steps), "steps": steps,
    });
    (work, answer)
}

/// Step `id` opened: its input and output, the diff of an edit, the pictures a tool read, the
/// text of thinking. `null` when the turn has no such step.
pub fn detail(parts: &[ResponsePart], id: &str, running: bool, cwd: Option<&str>) -> Value {
    let n = split(parts);
    for (i, p) in parts[..n].iter().enumerate() {
        let Some(mut s) = step(p, running && i + 1 == parts.len(), cwd) else { continue };
        if s["id"] != id {
            continue;
        }
        match p {
            ResponsePart::ToolCall(tc) => {
                let Some(t) = tool(&tc.tool_call) else { continue };
                let input = match (t.input, input_json(&t)) {
                    // A command shows as the command line.
                    (_, Some(v)) if kind(t.name) == Kind::Command && v["command"].is_string() => v["command"].as_str().map(str::to_owned),
                    (_, Some(v)) => serde_json::to_string_pretty(&v).ok(),
                    (Some(ToolInput::Inline(raw)), None) => Some(raw.clone()),
                    (Some(ToolInput::ContentRef(r)), None) => Some(r.uri.to_string()),
                    (None, None) => t.partial.map(str::to_owned),
                };
                let content = t.content.map(Vec::as_slice).unwrap_or_default();
                let texts: Vec<&str> = content.iter().filter_map(|c| if let ToolResultContent::Text(x) = c { Some(x.text.as_str()) } else { None }).collect();
                let images: Vec<String> = content
                    .iter()
                    .filter_map(|c| match c {
                        ToolResultContent::EmbeddedResource(r) if r.content_type.starts_with("image/") => Some(format!("data:{};base64,{}", r.content_type, r.data)),
                        _ => None,
                    })
                    .collect();
                let error = t.error.as_ref().filter(|_| texts.is_empty()).map(|e| e["message"].as_str().map(str::to_owned).unwrap_or_else(|| e.to_string()));
                let meta = |k: &str| t.meta.and_then(|m| m.get(k)).cloned().unwrap_or(Value::Null);
                s["input"] = json!(input);
                s["output"] = if texts.is_empty() { Value::Null } else { texts.join("\n").into() };
                s["images"] = json!(images);
                s["diff"] = meta("drovx/diff");
                s["error"] = json!(error);
            }
            ResponsePart::Reasoning(r) => s["text"] = r.content.clone().into(),
            ResponsePart::Markdown(m) => s["text"] = m.content.clone().into(),
            _ => {}
        }
        return s;
    }
    Value::Null
}
