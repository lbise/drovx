//! Agent panes: a pane whose Rex block runs drovx's agent host (`agent-host/`), shown as the
//! chat instead of a terminal (ADR 0004).
//!
//! drovx finds an agent pane by its socket: the host serves the conversation over AHP on
//! `<state>/drovx/agents/<block>.sock`, named by the block's ID (the same rule as the host's). For
//! each, a [`Conversation`] keeps an AHP client connected: it initializes, subscribes to the chat
//! the host names, applies the actions it receives with the shared `ahp` reducers, and reconnects
//! (`reconnect`, from the last action it saw) when the connection drops. The chat shard reads it
//! through `@drovx/chat` (host.rs) and sends prompts and cancels as AHP actions.
//!
//! `drovx check chat --recording FILE` feeds a recorded conversation instead ([`Conversation::recorded`]):
//! the lines the host sent (snapshots and actions), one JSON message per line; what the chat
//! sends goes to the check's log instead of a host.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ahp_types::actions::{ActionEnvelope, StateAction};
use ahp_types::state::{ChatState, ResponsePart};
use serde_json::{Value, json};

/// The `_meta` key and action type of the host's report on its agent (agent-host's `hub.rs`).
const AGENT_META: &str = "drovx/agent";

/// `<state>/drovx/agents`: where agent hosts put their sockets (the host's own rule).
pub fn agents_dir() -> PathBuf {
    crate::state_dir().join("agents")
}

/// The socket of the agent host in `block`, if it is an agent pane.
pub fn socket_for(block: &str) -> PathBuf {
    agents_dir().join(format!("{}.sock", block.trim_start_matches("block:")))
}

/// The key of an agent pane's composer (`ui.input` in the chat shard), to focus it.
pub fn composer_key(block: &str) -> String {
    format!("composer:{block}")
}

/// The agent host program: beside drovx's own executable (a build of this workspace), else
/// `drovx-agent-host` on the PATH.
pub fn host_program() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("drovx-agent-host")))
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "drovx-agent-host".into())
}

/// What the chat shows of one conversation.
#[derive(Default)]
pub struct View {
    pub chat_uri: String,
    pub chat: Option<ChatState>,
    /// The last server sequence seen (for `reconnect`).
    pub seq: i64,
    pub connected: bool,
    /// Why there is no connection, or what it is doing.
    pub status: String,
    /// Why the host refused what the chat last sent.
    pub notice: Option<String>,
    /// A prompt sent and not yet echoed: (turn ID, text).
    pub pending: Option<(String, String)>,
}

/// What a message from the host asks of the client next.
#[derive(Debug, PartialEq)]
pub enum Next {
    Nothing,
    /// `initialize` named the chat: subscribe to it.
    Subscribe(String),
}

impl View {
    /// One message from the host: a response (initialize, subscribe, reconnect) or an action.
    /// `me` is this client's ID (its own refused actions show their reason).
    pub fn take(&mut self, msg: &Value, me: &str) -> Next {
        if msg["method"] == "action" {
            if let Ok(env) = serde_json::from_value::<ActionEnvelope>(msg["params"].clone()) {
                self.apply(&env, me);
            }
            return Next::Nothing;
        }
        if let Some(e) = msg.get("error") {
            self.status = e["message"].as_str().unwrap_or("the agent host refused").to_owned();
            return Next::Nothing;
        }
        let r = msg.get("result").unwrap_or(msg);
        if let Some(chat) = r["_meta"]["drovx/chat"].as_str() {
            self.seq = r["serverSeq"].as_i64().unwrap_or(0);
            if self.chat_uri != chat {
                self.chat = None;
            }
            self.chat_uri = chat.to_owned();
            return Next::Subscribe(chat.to_owned());
        }
        if r.get("snapshot").is_some() {
            self.snapshot(&r["snapshot"]);
        }
        for s in r["snapshots"].as_array().into_iter().flatten() {
            self.snapshot(s);
        }
        if r["type"] == "replay" {
            for a in r["actions"].as_array().into_iter().flatten() {
                if let Ok(env) = serde_json::from_value::<ActionEnvelope>(a.clone()) {
                    self.apply(&env, me);
                }
            }
        }
        Next::Nothing
    }

    fn snapshot(&mut self, s: &Value) {
        // A chat's snapshot (the root's has no turns).
        if s["state"]["turns"].is_array()
            && let Ok(chat) = serde_json::from_value::<ChatState>(s["state"].clone())
        {
            self.chat_uri = s["resource"].as_str().unwrap_or(&self.chat_uri).to_owned();
            self.chat = Some(chat);
            self.seq = self.seq.max(s["fromSeq"].as_i64().unwrap_or(0));
        }
    }

    fn apply(&mut self, env: &ActionEnvelope, me: &str) {
        self.seq = self.seq.max(env.server_seq as i64);
        let mine = env.origin.as_ref().is_some_and(|o| o.client_id == me);
        let pending_turn = |a: &StateAction| match a {
            StateAction::ChatTurnStarted(t) => Some(t.turn_id.clone()),
            _ => None,
        };
        if self.pending.as_ref().is_some_and(|(id, _)| pending_turn(&env.action).as_ref() == Some(id)) {
            self.pending = None;
        }
        if let Some(why) = &env.rejection_reason {
            if mine {
                self.notice = Some(why.clone());
            }
            return;
        }
        if env.channel != self.chat_uri {
            return;
        }
        let Some(chat) = &mut self.chat else { return };
        if mine && pending_turn(&env.action).is_some() {
            self.notice = None;
        }
        let _ = ahp::reducers::apply_action_to_chat(chat, &env.action);
        if let StateAction::Unknown(raw) = &env.action
            && raw["type"] == AGENT_META
        {
            chat.meta.get_or_insert_with(Default::default).insert(AGENT_META.into(), json!({ "state": raw["state"], "message": raw["message"] }));
        }
    }

    /// The chat as the shard reads it (`@drovx/chat`'s `state()`).
    pub fn describe(&self, id: &str) -> Value {
        let parts = |parts: &[ResponsePart]| -> Vec<Value> {
            parts
                .iter()
                .filter_map(|p| match p {
                    ResponsePart::Markdown(m) => Some(json!({ "kind": "markdown", "id": m.id, "text": m.content })),
                    ResponsePart::Error(e) => Some(json!({ "kind": "error", "text": e.error.message })),
                    _ => None,
                })
                .collect()
        };
        let mut turns: Vec<Value> = Vec::new();
        let mut working = false;
        let (mut title, mut agent) = (String::new(), json!({ "state": "starting", "message": "" }));
        if let Some(chat) = &self.chat {
            title = chat.title.clone();
            if let Some(a) = chat.meta.as_ref().and_then(|m| m.get(AGENT_META)) {
                agent = a.clone();
            }
            for t in &chat.turns {
                let state = serde_json::to_value(t.state).unwrap_or(Value::Null);
                turns.push(json!({ "id": t.id, "user": t.message.text, "parts": parts(&t.response_parts), "state": state }));
            }
            if let Some(t) = &chat.active_turn {
                working = true;
                turns.push(json!({ "id": t.id, "user": t.message.text, "parts": parts(&t.response_parts), "state": "running" }));
            }
        }
        if let Some((turn, text)) = &self.pending {
            turns.push(json!({ "id": turn, "user": text, "parts": [], "state": "sending" }));
        }
        json!({
            "id": id, "title": title, "connected": self.connected, "status": self.status,
            "loaded": self.chat.is_some(), "agent": agent, "notice": self.notice,
            "working": working || self.pending.is_some(), "turns": turns,
        })
    }
}

/// One agent pane's conversation: its view, and the way to the host.
pub struct Conversation {
    pub id: String,
    client_id: String,
    pub view: Mutex<View>,
    /// Lines to the host, while connected; `None` for a recording (sends are logged instead).
    out: Mutex<Option<Sender<String>>>,
    recorded: bool,
    client_seq: AtomicI64,
    closed: AtomicBool,
    /// Set when the view changed, for the UI thread (which redraws the chat).
    pub news: AtomicBool,
}

static CONVERSATIONS: Mutex<BTreeMap<String, Arc<Conversation>>> = Mutex::new(BTreeMap::new());

/// The conversation with ID `id` (an agent pane's block, or `check`).
pub fn get(id: &str) -> Option<Arc<Conversation>> {
    CONVERSATIONS.lock().unwrap().get(id).cloned()
}

fn now() -> String {
    jiff::Timestamp::now().to_string()
}

impl Conversation {
    fn new(id: &str, recorded: bool) -> Conversation {
        Conversation {
            id: id.to_owned(),
            client_id: format!("drovx-{}-{}", std::process::id(), id.trim_start_matches("block:")),
            view: Mutex::new(View { status: "Connecting to the agent host…".into(), ..View::default() }),
            out: Mutex::new(None),
            recorded,
            client_seq: AtomicI64::new(0),
            closed: AtomicBool::new(false),
            news: AtomicBool::new(true),
        }
    }

    /// Connects to the agent host in `block` and keeps connected until [`Conversation::close`];
    /// `wake` tells the UI thread of news.
    pub fn open(block: &str, wake: impl Fn() + Send + 'static) -> Arc<Conversation> {
        Conversation::connect(block, socket_for(block), wake)
    }

    fn connect(id: &str, socket: PathBuf, wake: impl Fn() + Send + 'static) -> Arc<Conversation> {
        let conv = Arc::new(Conversation::new(id, false));
        CONVERSATIONS.lock().unwrap().insert(id.to_owned(), conv.clone());
        let c = conv.clone();
        std::thread::spawn(move || c.run(&socket, &wake));
        conv
    }

    /// A conversation played from a recording (`drovx check chat --recording`): the host's lines
    /// in order. Its sends go to the check's log.
    pub fn recorded(id: &str, lines: &str) -> Result<Arc<Conversation>, String> {
        let conv = Conversation::new(id, true);
        {
            let mut v = conv.view.lock().unwrap();
            for (i, line) in lines.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
                let msg: Value = serde_json::from_str(line).map_err(|e| format!("recording line {}: {e}", i + 1))?;
                if let Next::Subscribe(_) = v.take(&msg, &conv.client_id) {}
            }
            v.connected = v.chat.is_some();
            v.status = if v.connected { String::new() } else { "The recording has no chat snapshot".into() };
        }
        let conv = Arc::new(conv);
        CONVERSATIONS.lock().unwrap().insert(id.to_owned(), conv.clone());
        Ok(conv)
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        *self.out.lock().unwrap() = None;
        CONVERSATIONS.lock().unwrap().remove(&self.id);
    }

    pub fn describe(&self) -> Value {
        self.view.lock().unwrap().describe(&self.id)
    }

    /// Sends a prompt: a new turn. Err says why it cannot be sent now.
    pub fn send(&self, text: &str) -> Result<(), String> {
        let text = text.trim_end();
        if text.trim().is_empty() {
            return Err("Nothing to send".into());
        }
        let mut v = self.view.lock().unwrap();
        if v.pending.is_some() || v.chat.as_ref().is_some_and(|c| c.active_turn.is_some()) {
            return Err("The agent is working; wait for it to finish".into());
        }
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let turn = format!("{}-{}-{n}", self.client_id, jiff::Timestamp::now().as_millisecond());
        let action = json!({ "type": "chat/turnStarted", "turnId": turn, "startedAt": now(), "message": { "text": text, "origin": { "kind": "user" } } });
        self.dispatch(&v.chat_uri, n, action)?;
        v.pending = Some((turn, text.to_owned()));
        v.notice = None;
        drop(v);
        self.news.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Stops the turn the agent is working on.
    pub fn cancel(&self) -> Result<(), String> {
        let v = self.view.lock().unwrap();
        let Some(turn) = v.chat.as_ref().and_then(|c| c.active_turn.as_ref()).map(|t| t.id.clone()) else {
            return Err("The agent is not working".into());
        };
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.dispatch(&v.chat_uri, n, json!({ "type": "chat/turnCancelled", "turnId": turn, "duration": 0 }))
    }

    fn dispatch(&self, channel: &str, n: i64, action: Value) -> Result<(), String> {
        let msg = json!({ "jsonrpc": "2.0", "method": "dispatchAction", "params": { "channel": channel, "clientSeq": n, "action": action } });
        if self.recorded {
            crate::shard::CHECK_LOG.lock().unwrap().push(format!("chat sends: {msg}"));
            return Ok(());
        }
        match self.out.lock().unwrap().as_ref() {
            Some(out) if out.send(msg.to_string()).is_ok() => Ok(()),
            _ => Err("Not connected to the agent host".into()),
        }
    }

    fn changed(&self, wake: &dyn Fn()) {
        self.news.store(true, Ordering::SeqCst);
        wake();
    }

    /// Connects, and connects again whenever the connection drops, until closed.
    fn run(&self, socket: &Path, wake: &dyn Fn()) {
        let mut tries = 0u32;
        while !self.closed.load(Ordering::SeqCst) {
            match UnixStream::connect(socket) {
                Ok(stream) => {
                    tries = 0;
                    self.session(stream, wake);
                    let mut v = self.view.lock().unwrap();
                    v.connected = false;
                    v.status = "Lost the agent host; reconnecting…".into();
                    // A prompt in flight may be lost with the connection: the replay shows it
                    // if the host took it.
                    v.pending = None;
                    drop(v);
                    self.changed(wake);
                }
                Err(e) => {
                    tries += 1;
                    if tries == 10 {
                        self.view.lock().unwrap().status = format!("Cannot reach the agent host: {e}");
                        self.changed(wake);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(if tries < 10 { 100 } else { 1000 }));
        }
    }

    /// One connection: initialize (or reconnect from the last action seen), subscribe to the
    /// chat, then apply actions until it drops.
    fn session(&self, stream: UnixStream, wake: &dyn Fn()) {
        let Ok(mut writer) = stream.try_clone() else { return };
        let (tx, rx) = channel::<String>();
        std::thread::spawn(move || {
            for line in rx {
                if writer.write_all(line.as_bytes()).and_then(|_| writer.write_all(b"\n")).is_err() {
                    break;
                }
            }
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
        let request = |id: u64, method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        {
            let v = self.view.lock().unwrap();
            let first = if v.chat.is_some() {
                request(1, "reconnect", json!({ "channel": "ahp-root://", "clientId": self.client_id, "lastSeenServerSeq": v.seq, "subscriptions": [v.chat_uri] }))
            } else {
                request(1, "initialize", json!({ "channel": "ahp-root://", "protocolVersions": [ahp_types::PROTOCOL_VERSION], "clientId": self.client_id, "initialSubscriptions": ["ahp-root://"] }))
            };
            let _ = tx.send(first);
        }
        *self.out.lock().unwrap() = Some(tx.clone());
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        while reader.read_until(b'\n', &mut buf).map(|n| n > 0).unwrap_or(false) {
            if self.closed.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(msg) = serde_json::from_slice::<Value>(&buf) {
                let mut v = self.view.lock().unwrap();
                if let Next::Subscribe(chat) = v.take(&msg, &self.client_id) {
                    let _ = tx.send(request(2, "subscribe", json!({ "channel": chat })));
                }
                if v.chat.is_some() && !v.connected {
                    v.connected = true;
                    v.status.clear();
                }
                drop(v);
                self.changed(wake);
            }
            buf.clear();
        }
        *self.out.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Value {
        json!({ "jsonrpc": "2.0", "id": 2, "result": { "snapshot": { "resource": "ahp-chat:/x", "fromSeq": 3, "state": {
            "resource": "ahp-chat:/x", "title": "drovx", "status": 1, "modifiedAt": "2026-01-01T00:00:00Z", "turns": [],
            "_meta": { "drovx/agent": { "state": "running", "message": "" } } } } } })
    }

    fn action(seq: u64, action: Value, origin: Option<&str>) -> Value {
        let mut env = json!({ "channel": "ahp-chat:/x", "serverSeq": seq, "action": action });
        if let Some(o) = origin {
            env["origin"] = json!({ "clientId": o, "clientSeq": 1 });
        }
        json!({ "jsonrpc": "2.0", "method": "action", "params": env })
    }

    fn started(turn: &str, text: &str) -> Value {
        json!({ "type": "chat/turnStarted", "turnId": turn, "startedAt": "2026-01-01T00:00:00Z", "message": { "text": text, "origin": { "kind": "user" } } })
    }

    #[test]
    fn initialize_names_the_chat_to_subscribe_to() {
        let mut v = View::default();
        let init = json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "1.1.0", "serverSeq": 7, "_meta": { "drovx/chat": "ahp-chat:/x" }, "snapshots": [] } });
        assert_eq!(v.take(&init, "me"), Next::Subscribe("ahp-chat:/x".into()));
        assert_eq!(v.seq, 7);
    }

    #[test]
    fn a_streamed_answer_reads_as_one_markdown_part() {
        let mut v = View::default();
        v.take(&snapshot(), "me");
        v.pending = Some(("t1".into(), "hi".into()));
        v.take(&action(4, started("t1", "hi"), Some("me")), "me");
        assert!(v.pending.is_none(), "the echo replaces the pending prompt");
        v.take(&action(5, json!({ "type": "chat/responsePart", "turnId": "t1", "part": { "kind": "markdown", "id": "p", "content": "" } }), None), "me");
        for (i, d) in ["Hello ", "**world**"].iter().enumerate() {
            v.take(&action(6 + i as u64, json!({ "type": "chat/delta", "turnId": "t1", "partId": "p", "content": d }), None), "me");
        }
        let d = v.describe("x");
        assert_eq!(d["working"], true);
        assert_eq!(d["turns"][0]["state"], "running");
        assert_eq!(d["turns"][0]["parts"][0]["text"], "Hello **world**");
        v.take(&action(8, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }), None), "me");
        let d = v.describe("x");
        assert_eq!(d["working"], false);
        assert_eq!(d["turns"][0]["state"], "complete");
        assert_eq!(v.seq, 8);
    }

    #[test]
    fn a_refused_prompt_shows_why_and_leaves_no_turn() {
        let mut v = View::default();
        v.take(&snapshot(), "me");
        v.pending = Some(("t1".into(), "hi".into()));
        let mut refused = action(4, started("t1", "hi"), Some("me"));
        refused["params"]["rejectionReason"] = json!("The agent is not running");
        v.take(&refused, "me");
        let d = v.describe("x");
        assert_eq!(d["notice"], "The agent is not running");
        assert_eq!(d["turns"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn the_agent_report_reaches_the_view() {
        let mut v = View::default();
        v.take(&snapshot(), "me");
        v.take(&action(4, json!({ "type": "drovx/agent", "state": "exited", "message": "the agent exited" }), None), "me");
        assert_eq!(v.describe("x")["agent"]["state"], "exited");
    }

    /// A minimal host on a socket: answers initialize, subscribe and reconnect as the agent host
    /// does, echoes dispatched actions, and hands each request to the test.
    fn fake_host(socket: &Path) -> std::sync::mpsc::Receiver<(Value, std::os::unix::net::UnixStream)> {
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let mut w = stream.try_clone().unwrap();
                    for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok) {
                        let msg: Value = serde_json::from_str(&line).unwrap();
                        let reply = |result: Value| json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result });
                        let out = match msg["method"].as_str().unwrap() {
                            "initialize" => Some(reply(json!({ "protocolVersion": "1.1.0", "serverSeq": 3, "_meta": { "drovx/chat": "ahp-chat:/x" }, "snapshots": [] }))),
                            "subscribe" => Some(snapshot()),
                            "reconnect" => Some(reply(json!({ "type": "replay", "actions": [action(5, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }), None)["params"]], "missing": [] }))),
                            _ => None,
                        };
                        if let Some(out) = out {
                            writeln!(w, "{out}").unwrap();
                        }
                        tx.send((msg, w.try_clone().unwrap())).unwrap();
                    }
                });
            }
        });
        rx
    }

    fn wait(what: &str, done: impl Fn() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(std::time::Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_client_subscribes_sends_prompts_and_catches_up_after_a_drop() {
        let dir = std::env::temp_dir().join(format!("drovx-agent-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("x.sock");
        let _ = std::fs::remove_file(&socket);
        let requests = fake_host(&socket);
        let conv = Conversation::connect("test-live", socket.clone(), || {});
        let next = |what: &str| loop {
            let (msg, w) = requests.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("no {what}"));
            if msg["method"] == what {
                return (msg, w);
            }
        };
        next("initialize");
        next("subscribe");
        wait("the snapshot", || conv.view.lock().unwrap().connected);
        conv.send("hello").unwrap();
        let (sent, mut w) = next("dispatchAction");
        assert_eq!(sent["params"]["action"]["message"]["text"], "hello");
        let echo = action(4, json!({ "type": "chat/turnStarted", "turnId": "t1", "startedAt": "2026-01-01T00:00:00Z", "message": { "text": "hello", "origin": { "kind": "user" } } }), None);
        writeln!(w, "{echo}").unwrap();
        wait("the turn", || conv.view.lock().unwrap().chat.as_ref().is_some_and(|c| c.active_turn.is_some()));
        // The connection drops; the client reconnects from the last action it saw.
        w.shutdown(std::net::Shutdown::Both).unwrap();
        let (again, _) = next("reconnect");
        assert_eq!(again["params"]["lastSeenServerSeq"], 4);
        wait("the replay", || conv.view.lock().unwrap().chat.as_ref().is_some_and(|c| c.turns.len() == 1));
        conv.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recording_plays_to_its_last_state_and_logs_what_the_chat_sends() {
        let lines = [snapshot(), action(4, started("t1", "hi"), Some("other")), action(5, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }), None)]
            .map(|l| l.to_string())
            .join("\n");
        let conv = Conversation::recorded("test-recording", &lines).unwrap();
        assert_eq!(conv.describe()["turns"][0]["user"], "hi");
        conv.send("next question").unwrap();
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        let sent = log.iter().find(|l| l.contains("next question")).expect("logged");
        assert!(sent.contains("chat/turnStarted") && sent.contains("ahp-chat:/x"), "{sent}");
        drop(log);
        assert!(conv.send("again").is_err(), "one prompt at a time");
        conv.close();
    }
}
