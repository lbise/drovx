//! The host's terminal: what other Rex clients see of an agent pane. Three things go there, all
//! on stderr (the block's terminal) under one lock so they never interleave:
//!
//! - a short status log, one timed line per event ([`log`]);
//! - program status (OSC 7501, Rex's spec: superlogical.com/rex/docs/build/program-status): the
//!   agent's status as the conversation shows it, one report per change ([`status`], from
//!   [`Status::of`]);
//! - program resume (OSC 7577, superlogical.com/rex/docs/build/program-resume): the command that
//!   brings the agent pane back on its conversation after a Rex server restart ([`resume`]).
//!   Only when Rex gave the host a token (`OSC7577_TOKEN`), which the host keeps from its agent.

use std::io::Write;
use std::sync::Mutex;

use ahp_types::state::{ChatState, ResponsePart, TurnState};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha2::{Digest, Sha256};

/// The last status reported, so each change goes out once.
static LAST: Mutex<Option<Status>> = Mutex::new(None);

fn write(bytes: &str) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(bytes.as_bytes());
    let _ = err.flush();
}

/// One line of the status log.
pub fn log(line: &str) {
    let now = jiff::Zoned::now();
    write(&format!("{} {line}\n", now.strftime("%H:%M:%S")));
}

/// The agent's status as Rex carries it: `idle`, `working`, `blocked` (with why: `question`,
/// `permission`, `auth`; a question open in the chat is `question`, with its title), `done` or
/// `error`, and a line of text.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: &'static str,
    pub kind: Option<&'static str>,
    pub msg: String,
}

impl Status {
    /// The status of the conversation the host serves. `agent` is the host's report on its agent
    /// (`starting`, `running`, `exited`, `failed`) and its message; turns past `loaded` finished in
    /// this run of the host (a resumed conversation's last turn is no news: idle, not done).
    pub fn of(chat: &ChatState, agent: (&str, &str), loaded: usize) -> Option<Status> {
        let s = |state, msg: &str| Some(Status { state, kind: None, msg: msg.to_owned() });
        match agent.0 {
            "starting" => return None,
            "exited" | "failed" => return s("error", agent.1),
            _ => {}
        }
        // History rebuilds even answered and dismissed requests as open, then completed.
        // None of that intermediate state is live program activity.
        if chat.turns.len() < loaded {
            return None;
        }
        // A question open in the running turn: the agent needs Leo.
        let open = chat.active_turn.iter().flat_map(|t| &t.response_parts).find_map(|p| match p {
            ResponsePart::InputRequest(r) if r.response.is_none() => Some(&r.request),
            _ => None,
        });
        if let Some(request) = open {
            let title = request.questions.iter().flatten().find_map(|q| serde_json::to_value(q).ok()?["title"].as_str().map(str::to_owned));
            return Some(Status { state: "blocked", kind: Some("question"), msg: title.or_else(|| request.message.clone()).unwrap_or_else(|| chat.title.clone()) });
        }
        // Messages waiting for the agent keep it working (between a turn and the one they start).
        if chat.active_turn.is_some() || chat.queued_messages.as_ref().is_some_and(|q| !q.is_empty()) {
            return s("working", &chat.title);
        }
        match chat.turns.last() {
            Some(t) if chat.turns.len() > loaded => match t.state {
                TurnState::Complete => s("done", &chat.title),
                TurnState::Error => {
                    let why = t.response_parts.iter().rev().find_map(|p| if let ResponsePart::Error(e) = p { Some(e.error.message.as_str()) } else { None });
                    s("error", why.unwrap_or("The agent failed"))
                }
                _ => s("idle", ""),
            },
            _ => s("idle", ""),
        }
    }
}

/// Reports `status` (OSC 7501) when it changed since the last report.
pub fn status(status: Option<Status>) {
    let Some(status) = status else { return };
    let mut last = LAST.lock().unwrap();
    if last.as_ref() == Some(&status) {
        return;
    }
    write(&format_status(&status));
    *last = Some(status);
}

/// An OSC 7501 report: `state`, the program (`pi`), the kind of a blocked status and the message
/// (base64, one line, without control characters).
pub fn format_status(s: &Status) -> String {
    let mut pairs = vec![format!("state={}", s.state), "app=pi".to_owned()];
    if s.state == "blocked"
        && let Some(kind) = s.kind
    {
        pairs.push(format!("kind={kind}"));
    }
    let msg: String = s.msg.lines().next().unwrap_or("").chars().filter(|c| !c.is_control()).take(500).collect();
    if !msg.trim().is_empty() {
        pairs.push(format!("msg={}", BASE64.encode(msg.trim())));
    }
    format!("\x1b]7501;{}\x1b\\", pairs.join(":"))
}

/// Rex's resume token, taken from the environment so the agent (and what it runs) never sees it.
static TOKEN: Mutex<Option<String>> = Mutex::new(None);

/// Takes the resume token Rex gave the host, if any (call before starting the agent).
pub fn take_token() {
    let token = std::env::var("OSC7577_TOKEN").ok().filter(|t| !t.is_empty());
    // SAFETY: called from `main` before any other thread starts.
    unsafe { std::env::remove_var("OSC7577_TOKEN") };
    *TOKEN.lock().unwrap() = token;
}

/// Tells Rex how to bring the host back after a restart: `argv` (a bare or absolute program)
/// run in `cwd`; `None` removes the command (nothing to resume). Without a token, nothing.
pub fn resume(argv: Option<&[String]>, cwd: &std::path::Path) {
    let Some(token) = TOKEN.lock().unwrap().clone() else { return };
    let time = jiff::Timestamp::now().as_second();
    let mut pairs = vec![format!("pid={}", std::process::id()), format!("time={time}")];
    match argv {
        Some(argv) => {
            pairs.push(format!("argv={}", argv.iter().map(|a| BASE64.encode(a)).collect::<Vec<_>>().join(",")));
            pairs.push(format!("cwd={}", BASE64.encode(cwd.display().to_string())));
        }
        None => pairs.push("clear=1".into()),
    }
    write(&format_resume(&pairs.join(":"), &token));
}

/// An OSC 7577 report of `body`, authenticated with the token: the SHA-256 of `body:token`.
pub fn format_resume(body: &str, token: &str) -> String {
    let mac = Sha256::digest(format!("{body}:{token}").as_bytes());
    let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
    format!("\x1b]7577;{body}:mac={hex}\x1b\\")
}
