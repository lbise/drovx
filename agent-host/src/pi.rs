//! The Pi adapter: runs `pi --mode rpc` as the host's child and maps its RPC records onto the
//! conversation (Pi's own docs: `rpc.md`, `rpc-commands.md`, `json.md`).
//!
//! - A turn drovx starts (`chat/turnStarted`) becomes a `prompt`; a turn Pi starts on its own (an
//!   extension's prompt) becomes a `chat/turnStarted` from the user message Pi reports.
//! - Each text block of each assistant message is one Markdown response part: `text_start` adds
//!   it, `text_delta` streams into it (`chat/delta`). Each thinking block is a reasoning part
//!   (`chat/reasoning`), timed.
//! - Each tool call is an AHP tool call (`steps.rs` labels it): `toolcall_start` starts it, its
//!   arguments stream in (`chat/toolCallDelta`), `tool_execution_start` runs it
//!   (`chat/toolCallReady`, no confirmation), `tool_execution_update` shows its partial output
//!   (`chat/toolCallContentChanged`) and `tool_execution_end` completes it, failed when Pi says
//!   it is an error. A step still running when the turn is cancelled ends cancelled.
//! - `agent_settled` ends the turn: complete, cancelled (aborted) or error (the provider's error).
//! - Extension dialogs are refused (cancelled) for now; answering them comes with the chat's cards.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::time::Instant;

use ahp_types::actions::StateAction;
use serde_json::{Value, json};

use crate::{Shared, log, steps};

/// What the adapter knows of the agent between records.
#[derive(Default)]
pub struct Agent {
    /// Lines for the agent's stdin.
    stdin: Option<Sender<String>>,
    pub running: bool,
    /// Why the agent is not running, when it is not.
    pub down: Option<String>,
    run: Option<Run>,
    /// The agent's folder (labels show paths inside it relative to it).
    cwd: PathBuf,
}

/// A content block of the current assistant message, as the conversation shows it.
enum Block {
    /// A Markdown part: its ID and its text so far.
    Text(String, String),
    /// A reasoning part: its ID, its text so far and when it started.
    Thinking(String, String, Instant),
    /// A tool call, by its ID.
    Tool(String),
}

/// A tool call of the run: its tool, its arguments (once known), and when its live output was
/// last sent.
struct Call {
    name: String,
    args: Value,
    previewed: Option<Instant>,
}

/// How often a running tool's live output goes out: Pi sends a command's whole output so far
/// every 100 ms, which every client and the replay buffer would otherwise take in full.
const PREVIEW_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// The turn the agent is working on.
struct Run {
    turn: String,
    started: Instant,
    /// Assistant messages so far (each message's text blocks are new parts).
    message: u32,
    /// The current message's blocks, by content index.
    parts: HashMap<u64, Block>,
    /// The run's tool calls, by ID.
    calls: HashMap<String, Call>,
    error: Option<String>,
    /// drovx cancelled it: the cancel was already published; ignore the rest of the run.
    cancelled: bool,
}

/// Builds an AHP action from its wire form.
pub fn act(v: Value) -> StateAction {
    serde_json::from_value(v).unwrap_or_else(|e| StateAction::Unknown(json!({ "type": "drovx/invalid", "error": e.to_string() })))
}

fn user_message(text: &str) -> Value {
    json!({ "text": text, "origin": { "kind": "user" } })
}

/// The text of a Pi message's `content`: a string, or text blocks.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// Starts the agent (`argv` in `cwd`), with a reader for its records and a watcher for its exit.
pub fn start(shared: &Shared, argv: &[String], cwd: &Path) {
    shared.lock().unwrap().agent.cwd = cwd.to_path_buf();
    let child = Command::new(&argv[0]).args(&argv[1..]).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            let why = if e.kind() == std::io::ErrorKind::NotFound {
                format!("`{}` is not installed on this machine (not found on PATH)", argv[0])
            } else {
                format!("cannot start `{}`: {e}", argv.join(" "))
            };
            log(&format!("error: {why}"));
            let mut h = shared.lock().unwrap();
            h.agent.down = Some(why.clone());
            h.hub.agent("failed", &why);
            return;
        }
    };
    let (tx, rx) = channel::<String>();
    let mut stdin = child.stdin.take().expect("piped");
    std::thread::spawn(move || {
        for line in rx {
            if stdin.write_all(line.as_bytes()).and_then(|_| stdin.write_all(b"\n")).and_then(|_| stdin.flush()).is_err() {
                break;
            }
        }
    });
    {
        let mut h = shared.lock().unwrap();
        h.agent.stdin = Some(tx);
        h.agent.running = true;
        h.agent.down = None;
        h.hub.agent("running", "");
    }
    let stdout = child.stdout.take().expect("piped");
    let reader = shared.clone();
    std::thread::spawn(move || {
        // Records split on LF only (Pi's framing: U+2028 inside a string is not a break).
        let mut r = BufReader::new(stdout);
        let mut buf = Vec::new();
        while r.read_until(b'\n', &mut buf).map(|n| n > 0).unwrap_or(false) {
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim_end_matches(['\n', '\r']);
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                let mut h = reader.lock().unwrap();
                let crate::Host { hub, agent } = &mut *h;
                agent.record(hub, &v);
            }
            buf.clear();
        }
    });
    let stderr = child.stderr.take().expect("piped");
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            log(&format!("{}: {line}", "agent"));
        }
    });
    let watcher = shared.clone();
    std::thread::spawn(move || {
        let status = child.wait();
        let why = match status {
            Ok(s) if s.success() => "the agent exited".to_owned(),
            Ok(s) => format!("the agent exited ({s})"),
            Err(e) => format!("the agent is gone: {e}"),
        };
        log(&why);
        let mut h = watcher.lock().unwrap();
        let crate::Host { hub, agent } = &mut *h;
        agent.running = false;
        agent.stdin = None;
        agent.down = Some(why.clone());
        agent.fail(hub, &why);
        hub.agent("exited", &why);
    });
}

impl Agent {
    fn send(&self, record: Value) {
        if let Some(tx) = &self.stdin {
            let _ = tx.send(record.to_string());
        }
    }

    /// Why a new turn cannot start now, if it cannot.
    pub fn refuse_turn(&self) -> Option<String> {
        if !self.running {
            return Some(format!("The agent is not running: {}", self.down.as_deref().unwrap_or("it has not started")));
        }
        if self.run.is_some() {
            return Some("The agent is working; wait for it to finish".into());
        }
        None
    }

    /// A turn drovx started (already published): send it to the agent.
    pub fn prompt(&mut self, turn: &str, text: &str) {
        self.run = Some(Run { turn: turn.to_owned(), started: Instant::now(), message: 0, parts: HashMap::new(), calls: HashMap::new(), error: None, cancelled: false });
        log(&format!("working: {}", text.lines().next().unwrap_or("")));
        self.send(json!({ "id": turn, "type": "prompt", "message": text }));
    }

    /// drovx cancelled `turn`: abort the agent. Returns the turn's duration when it was the
    /// running one (the cancel is then published by the caller).
    pub fn cancel(&mut self, turn: &str) -> Option<i64> {
        let run = self.run.as_mut().filter(|r| r.turn == turn && !r.cancelled)?;
        run.cancelled = true;
        let duration = run.started.elapsed().as_millis() as i64;
        self.send(json!({ "type": "abort" }));
        Some(duration)
    }

    /// The agent died: end its turn with `why`.
    fn fail(&mut self, hub: &mut crate::hub::Hub, why: &str) {
        if let Some(run) = self.run.take().filter(|r| !r.cancelled) {
            let chat = hub.chat_uri.clone();
            hub.emit(&chat, error_action(&run.turn, run.started.elapsed().as_millis() as i64, why), None);
        }
    }

    /// One record from the agent.
    pub fn record(&mut self, hub: &mut crate::hub::Hub, v: &Value) {
        let chat = hub.chat_uri.clone();
        match v["type"].as_str().unwrap_or("") {
            "response" if v["success"] == false => {
                let why = v["error"].as_str().unwrap_or("the agent refused the command").to_owned();
                let ours = self.run.as_ref().is_some_and(|r| v["id"].as_str() == Some(r.turn.as_str()));
                log(&format!("error: {} failed: {why}", v["command"].as_str().unwrap_or("command")));
                if ours {
                    self.fail(hub, &why);
                }
            }
            "message_start" if v["message"]["role"] == "user" && self.run.is_none() => {
                // A turn the agent started itself (an extension's prompt, a queued message).
                let turn = format!("turn-{}", hub.seq() + 1);
                let text = text_of(&v["message"]["content"]);
                hub.emit(&chat, act(json!({ "type": "chat/turnStarted", "turnId": turn, "startedAt": crate::hub::now(), "message": user_message(&text) })), None);
                self.run = Some(Run { turn, started: Instant::now(), message: 0, parts: HashMap::new(), calls: HashMap::new(), error: None, cancelled: false });
            }
            "message_start" if v["message"]["role"] == "assistant" => {
                if let Some(run) = &mut self.run {
                    run.message += 1;
                    run.parts.clear();
                }
            }
            "message_update" => {
                let Some(run) = self.run.as_mut().filter(|r| !r.cancelled) else { return };
                let e = &v["assistantMessageEvent"];
                let index = e["contentIndex"].as_u64().unwrap_or(0);
                let event = e["type"].as_str().unwrap_or("");
                match event {
                    "text_start" | "thinking_start" => {
                        block(hub, run, index, event.starts_with("thinking"));
                    }
                    "text_delta" | "thinking_delta" => {
                        stream(hub, run, index, event.starts_with("thinking"), e["delta"].as_str().unwrap_or(""), false);
                    }
                    "text_end" | "thinking_end" => {
                        // The authoritative text: send what the deltas missed, if any.
                        let full = e["content"].as_str().unwrap_or("");
                        let thinking = event.starts_with("thinking");
                        block(hub, run, index, thinking);
                        let so_far = match run.parts.get(&index) {
                            Some(Block::Text(_, t) | Block::Thinking(_, t, _)) => t.clone(),
                            _ => String::new(),
                        };
                        let rest = full.strip_prefix(so_far.as_str()).unwrap_or("");
                        stream(hub, run, index, thinking, rest, true);
                    }
                    "toolcall_start" => {
                        let id = e["id"].as_str().unwrap_or("").to_owned();
                        let name = e["toolName"].as_str().unwrap_or("tool").to_owned();
                        start_call(hub, run, &id, &name);
                        run.parts.insert(index, Block::Tool(id));
                    }
                    "toolcall_delta" => {
                        if let Some(Block::Tool(id)) = run.parts.get(&index) {
                            let delta = e["delta"].as_str().unwrap_or("");
                            hub.emit(&chat, act(json!({ "type": "chat/toolCallDelta", "turnId": run.turn, "toolCallId": id, "content": delta })), None);
                        }
                    }
                    "toolcall_end" => {
                        let call = &e["toolCall"];
                        let id = call["id"].as_str().unwrap_or("").to_owned();
                        if let Some(c) = run.calls.get_mut(&id) {
                            c.args = call["arguments"].clone();
                            let label = steps::invocation(&c.name, &c.args, &self.cwd);
                            hub.emit(&chat, act(json!({ "type": "chat/toolCallDelta", "turnId": run.turn, "toolCallId": id, "invocationMessage": label })), None);
                        }
                    }
                    _ => {}
                }
            }
            "tool_execution_start" => {
                let Some(run) = self.run.as_mut().filter(|r| !r.cancelled) else { return };
                let (id, name, args) = (v["toolCallId"].as_str().unwrap_or(""), v["toolName"].as_str().unwrap_or("tool"), &v["args"]);
                if !run.calls.contains_key(id) {
                    start_call(hub, run, id, name);
                }
                if let Some(c) = run.calls.get_mut(id) {
                    c.args = args.clone();
                }
                let label = steps::invocation(name, args, &self.cwd);
                let input = serde_json::to_string(args).unwrap_or_default();
                let ready = json!({ "type": "chat/toolCallReady", "turnId": run.turn, "toolCallId": id, "invocationMessage": label, "toolInput": input, "confirmed": "not-needed" });
                hub.emit(&chat, act(ready), None);
            }
            "tool_execution_update" => {
                let Some(run) = self.run.as_mut().filter(|r| !r.cancelled) else { return };
                let Some(call) = v["toolCallId"].as_str().and_then(|id| run.calls.get_mut(id)) else { return };
                if call.previewed.is_some_and(|at| at.elapsed() < PREVIEW_EVERY) {
                    return;
                }
                call.previewed = Some(Instant::now());
                let content = steps::preview(&v["partialResult"]["content"]);
                let action = json!({ "type": "chat/toolCallContentChanged", "turnId": run.turn, "toolCallId": v["toolCallId"], "content": content });
                hub.emit(&chat, act(action), None);
            }
            "tool_execution_end" => {
                let Some(run) = self.run.as_ref().filter(|r| !r.cancelled) else { return };
                let id = v["toolCallId"].as_str().unwrap_or("");
                let name = v["toolName"].as_str().unwrap_or("tool");
                let args = run.calls.get(id).map(|c| c.args.clone()).unwrap_or(Value::Null);
                let action = steps::complete(&run.turn, id, name, &args, v, &self.cwd);
                log(&format!("  {}", action["result"]["pastTenseMessage"].as_str().unwrap_or(name)));
                hub.emit(&chat, act(action), None);
            }
            "message_end" if v["message"]["role"] == "assistant" => {
                if let Some(run) = &mut self.run {
                    let m = &v["message"];
                    if m["stopReason"] == "error" {
                        run.error = Some(m["errorMessage"].as_str().unwrap_or("the model failed").to_owned());
                    }
                }
            }
            "agent_settled" => {
                let Some(run) = self.run.take() else { return };
                if run.cancelled {
                    return;
                }
                let duration = run.started.elapsed().as_millis() as i64;
                if v["aborted"] == true {
                    log("aborted");
                    hub.emit(&chat, act(json!({ "type": "chat/turnCancelled", "turnId": run.turn, "duration": duration })), None);
                } else if let Some(why) = run.error {
                    log(&format!("error: {why}"));
                    hub.emit(&chat, error_action(&run.turn, duration, &why), None);
                } else {
                    log(&format!("done in {:.1} s", duration as f64 / 1000.));
                    hub.emit(&chat, act(json!({ "type": "chat/turnComplete", "turnId": run.turn, "duration": duration })), None);
                }
            }
            "extension_ui_request" => {
                if matches!(v["method"].as_str(), Some("select" | "confirm" | "input" | "editor")) {
                    log(&format!("dialog refused (not supported yet): {}", v["title"].as_str().unwrap_or("")));
                    self.send(json!({ "type": "extension_ui_response", "id": v["id"], "cancelled": true }));
                }
            }
            _ => {}
        }
    }
}

/// The part for text or thinking block `index` of the current message (Markdown or reasoning),
/// made (and published) the first time.
fn block(hub: &mut crate::hub::Hub, run: &mut Run, index: u64, thinking: bool) -> String {
    if let Some(Block::Text(id, _) | Block::Thinking(id, _, _)) = run.parts.get(&index) {
        return id.clone();
    }
    let id = format!("{}-m{}-{index}", run.turn, run.message);
    let chat = hub.chat_uri.clone();
    let part = if thinking {
        json!({ "kind": "reasoning", "id": id, "content": "", "startedAt": crate::hub::now() })
    } else {
        json!({ "kind": "markdown", "id": id, "content": "" })
    };
    hub.emit(&chat, act(json!({ "type": "chat/responsePart", "turnId": run.turn, "part": part })), None);
    run.parts.insert(index, if thinking { Block::Thinking(id.clone(), String::new(), Instant::now()) } else { Block::Text(id.clone(), String::new()) });
    id
}

/// Appends `delta` to text or thinking block `index`; `end`: the block is complete (a thinking
/// block then records how long it took).
fn stream(hub: &mut crate::hub::Hub, run: &mut Run, index: u64, thinking: bool, delta: &str, end: bool) {
    let id = block(hub, run, index, thinking);
    let chat = hub.chat_uri.clone();
    let (text, started) = match run.parts.get_mut(&index) {
        Some(Block::Text(_, t)) => (t, None),
        Some(Block::Thinking(_, t, at)) => (t, Some(*at)),
        _ => return,
    };
    text.push_str(delta);
    if thinking {
        let duration = started.filter(|_| end).map(|at| at.elapsed().as_millis() as i64);
        if delta.is_empty() && duration.is_none() {
            return;
        }
        let mut action = json!({ "type": "chat/reasoning", "turnId": run.turn, "partId": id, "content": delta });
        if let Some(ms) = duration {
            action["duration"] = ms.into();
        }
        hub.emit(&chat, act(action), None);
    } else if !delta.is_empty() {
        hub.emit(&chat, act(json!({ "type": "chat/delta", "turnId": run.turn, "partId": id, "content": delta })), None);
    }
}

/// A tool call starts: it streams its arguments until the agent runs it.
fn start_call(hub: &mut crate::hub::Hub, run: &mut Run, id: &str, name: &str) {
    let chat = hub.chat_uri.clone();
    hub.emit(&chat, act(json!({ "type": "chat/toolCallStart", "turnId": run.turn, "toolCallId": id, "toolName": name, "displayName": name })), None);
    run.calls.insert(id.to_owned(), Call { name: name.to_owned(), args: Value::Null, previewed: None });
}

fn error_action(turn: &str, duration: i64, why: &str) -> StateAction {
    act(json!({ "type": "chat/error", "turnId": turn, "duration": duration, "part": { "kind": "error", "error": { "errorType": "agent", "message": why } } }))
}
