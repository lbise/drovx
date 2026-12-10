//! The Pi adapter: runs `pi --mode rpc` as the host's child and maps its RPC records onto the
//! conversation (Pi's own docs: `rpc.md`, `rpc-commands.md`, `json.md`).
//!
//! - A turn drovx starts (`chat/turnStarted`) becomes a `prompt`; a turn Pi starts on its own (an
//!   extension's prompt) becomes a `chat/turnStarted` from the user message Pi reports.
//! - Each text block of each assistant message is one Markdown response part: `text_start` adds
//!   it, `text_delta` streams into it (`chat/delta`).
//! - `agent_settled` ends the turn: complete, cancelled (aborted) or error (the provider's error).
//! - Extension dialogs are refused (cancelled) for now; answering them comes with the chat's cards.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::time::Instant;

use ahp_types::actions::StateAction;
use serde_json::{Value, json};

use crate::{Shared, log};

/// What the adapter knows of the agent between records.
#[derive(Default)]
pub struct Agent {
    /// Lines for the agent's stdin.
    stdin: Option<Sender<String>>,
    pub running: bool,
    /// Why the agent is not running, when it is not.
    pub down: Option<String>,
    run: Option<Run>,
}

/// The turn the agent is working on.
struct Run {
    turn: String,
    started: Instant,
    /// Assistant messages so far (each message's text blocks are new parts).
    message: u32,
    /// The current message's text blocks: content index → (part id, text so far).
    parts: HashMap<u64, (String, String)>,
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
        self.run = Some(Run { turn: turn.to_owned(), started: Instant::now(), message: 0, parts: HashMap::new(), error: None, cancelled: false });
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
                self.run = Some(Run { turn, started: Instant::now(), message: 0, parts: HashMap::new(), error: None, cancelled: false });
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
                match e["type"].as_str().unwrap_or("") {
                    "text_start" => {
                        part(hub, run, index);
                    }
                    "text_delta" => {
                        let delta = e["delta"].as_str().unwrap_or("");
                        let id = part(hub, run, index);
                        if !delta.is_empty() {
                            if let Some((_, text)) = run.parts.get_mut(&index) {
                                text.push_str(delta);
                            }
                            hub.emit(&chat, act(json!({ "type": "chat/delta", "turnId": run.turn, "partId": id, "content": delta })), None);
                        }
                    }
                    "text_end" => {
                        // The authoritative text: send what the deltas missed, if any.
                        let full = e["content"].as_str().unwrap_or("");
                        let id = part(hub, run, index);
                        let so_far = run.parts.get(&index).map(|(_, t)| t.clone()).unwrap_or_default();
                        if let Some(rest) = full.strip_prefix(so_far.as_str()).filter(|r| !r.is_empty()) {
                            if let Some((_, text)) = run.parts.get_mut(&index) {
                                text.push_str(rest);
                            }
                            hub.emit(&chat, act(json!({ "type": "chat/delta", "turnId": run.turn, "partId": id, "content": rest })), None);
                        }
                    }
                    _ => {}
                }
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

/// The Markdown part for text block `index` of the current message, made (and published) the
/// first time.
fn part(hub: &mut crate::hub::Hub, run: &mut Run, index: u64) -> String {
    if let Some((id, _)) = run.parts.get(&index) {
        return id.clone();
    }
    let id = format!("{}-m{}-{index}", run.turn, run.message);
    let chat = hub.chat_uri.clone();
    hub.emit(&chat, act(json!({ "type": "chat/responsePart", "turnId": run.turn, "part": { "kind": "markdown", "id": id, "content": "" } })), None);
    run.parts.insert(index, (id.clone(), String::new()));
    id
}

fn error_action(turn: &str, duration: i64, why: &str) -> StateAction {
    act(json!({ "type": "chat/error", "turnId": turn, "duration": duration, "part": { "kind": "error", "error": { "errorType": "agent", "message": why } } }))
}
