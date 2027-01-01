//! Seam 1: the real agent host over its AHP socket, with a scripted fake agent (`fake_pi.py`)
//! in place of `pi --mode rpc` and an AHP test client. Only what goes in and comes out over AHP
//! is checked.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;

use ahp_types::actions::{ActionEnvelope, StateAction};
use ahp_types::state::{ChatState, ResponsePart, RootState, ToolCallState, ToolResultContent, TurnState};
use serde_json::{Value, json};

static N: AtomicUsize = AtomicUsize::new(0);

struct Host {
    child: Child,
    dir: PathBuf,
    socket: PathBuf,
    /// What the host wrote to its terminal (its stderr), so far.
    terminal: Arc<Mutex<Vec<u8>>>,
    /// Remove `dir` on drop (a second host in the same folder leaves it to the first).
    owns_dir: bool,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.owns_dir {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

impl Host {
    /// Ends the host as a Rex server restart does: killed, its folder and socket left behind.
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// The host's terminal output so far, as text.
    fn terminal(&self) -> String {
        String::from_utf8_lossy(&self.terminal.lock().unwrap()).into_owned()
    }

    /// The program status reports (OSC 7501) the host wrote to its terminal so far, in order,
    /// each as its pairs (`msg` decoded).
    fn statuses(&self) -> Vec<BTreeMap<String, String>> {
        osc(&self.terminal(), "7501")
            .into_iter()
            .map(|body| {
                body.split(':')
                    .filter_map(|p| p.split_once('='))
                    .map(|(k, v)| (k.to_owned(), if k == "msg" { String::from_utf8(BASE64.decode(v).unwrap()).unwrap() } else { v.to_owned() }))
                    .collect()
            })
            .collect()
    }

    /// The states of [`Host::statuses`].
    fn states(&self) -> Vec<String> {
        self.statuses().iter().map(|s| s["state"].clone()).collect()
    }

    /// The socket can deliver the login offer before the terminal reader catches up.
    fn wait_auth(&self) -> BTreeMap<String, String> {
        self.wait_states("auth", |s| s.last().is_some_and(|s| s == "blocked"));
        let status = self.statuses().pop().unwrap();
        assert_eq!((&*status["state"], &*status["kind"]), ("blocked", "auth"));
        status
    }

    /// Waits until the host's status reports satisfy `done`.
    fn wait_states(&self, what: &str, done: impl Fn(&[String]) -> bool) -> Vec<String> {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let states = self.states();
            if done(&states) {
                return states;
            }
            assert!(Instant::now() < end, "no {what} in {states:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The bodies of the OSC `code` sequences in `out` (ESC ] code ; body ST).
fn osc(out: &str, code: &str) -> Vec<String> {
    let start = format!("\x1b]{code};");
    out.split(start.as_str()).skip(1).filter_map(|rest| rest.split_once("\x1b\\").map(|(body, _)| body.to_owned())).collect()
}

/// Starts the host with the fake agent playing `script` (or `agent` instead of the fake).
fn host(script: Value, agent: Option<&[&str]>, extra: &[&str]) -> Host {
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    host_in(&dir, script, agent, extra, &[])
}

/// [`host`] in folder `dir`, with `env` added to the host's environment.
fn host_in(dir: &Path, script: Value, agent: Option<&[&str]>, extra: &[&str], env: &[(&str, &str)]) -> Host {
    let owns_dir = !dir.exists();
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    let script_path = dir.join("script.json");
    std::fs::write(&script_path, script.to_string()).unwrap();
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_pi.py");
    let agent: Vec<String> = match agent {
        Some(a) => a.iter().map(|s| s.to_string()).collect(),
        None => vec!["python3".into(), fake.display().to_string(), script_path.display().to_string()],
    };
    let mut args: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
    args.push("--".into());
    args.extend(agent);
    launch(dir, owns_dir, &args, env)
}

/// Starts the host in folder `dir` (its socket in `dir/agents`) with `args` after its own
/// `--socket` and `--cwd`, and `env` added to its environment.
fn launch(dir: PathBuf, owns_dir: bool, args: &[String], env: &[(&str, &str)]) -> Host {
    let (mut command, socket) = host_command(&dir);
    let mut child = command.args(args).envs(env.iter().copied()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().expect("start the host");
    let err = child.stderr.take().unwrap();
    Host { child, dir, socket, terminal: capture(err), owns_dir }
}

fn host_command(dir: &Path) -> (Command, PathBuf) {
    let socket = dir.join("agents").join("test-block.sock");
    let mut command = Command::new(env!("CARGO_BIN_EXE_drovx-agent-host"));
    command
        .arg("--socket")
        .arg(&socket)
        .arg("--cwd")
        .arg(dir)
        .env_remove("OSC7577_TOKEN");
    (command, socket)
}

fn capture(mut err: impl Read + Send + 'static) -> Arc<Mutex<Vec<u8>>> {
    let terminal = Arc::new(Mutex::new(Vec::new()));
    let sink = terminal.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = err.read(&mut buf) {
            if n == 0 {
                break;
            }
            sink.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    terminal
}

/// An AHP client over the host's socket: JSON-RPC lines, chat actions reduced as drovx does.
struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    next: u64,
    seq: i64,
    client_id: String,
    chat_uri: String,
    chat: Option<ChatState>,
    /// The root channel's state (the agents and their models).
    root: Option<RootState>,
    /// Every action envelope received, in order.
    seen: Vec<ActionEnvelope>,
    /// The run of the host `initialize` named.
    instance: String,
    /// What `initialize` replied.
    init: Value,
    /// Speaks as drovx did before the agent's questions (no `_meta["drovx/asks"]`).
    old: bool,
}

impl Client {
    fn connect(socket: &Path, client_id: &str) -> Client {
        let deadline = Instant::now() + Duration::from_secs(10);
        let stream = loop {
            match UnixStream::connect(socket) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("the host's socket never came up: {e}"),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        Client { stream, reader, next: 1, seq: 0, client_id: client_id.into(), chat_uri: String::new(), chat: None, root: None, seen: Vec::new(), instance: String::new(), init: Value::Null, old: false }
    }

    fn send(&mut self, v: Value) {
        self.stream.write_all(format!("{v}\n").as_bytes()).unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        let n = self.reader.read_line(&mut line).expect("a message from the host (timed out?)");
        assert!(n > 0, "the host closed the connection");
        serde_json::from_str(&line).unwrap()
    }

    /// Applies one server message; returns it when it is a response.
    fn take(&mut self, msg: Value) -> Option<Value> {
        if msg["method"] == "action" {
            let env: ActionEnvelope = serde_json::from_value(msg["params"].clone()).unwrap();
            self.seq = env.server_seq as i64;
            if env.channel == self.chat_uri && env.rejection_reason.is_none()
                && let Some(chat) = &mut self.chat
            {
                let _ = ahp::reducers::apply_action_to_chat(chat, &env.action);
                // drovx's own actions, as drovx applies them.
                if let StateAction::Unknown(raw) = &env.action {
                    match raw["type"].as_str().unwrap_or("") {
                        "drovx/agent" => {
                            chat.meta
                                .get_or_insert_with(Default::default)
                                .insert("drovx/agent".into(), json!({ "state": raw["state"], "message": raw["message"], "login": raw["login"] }));
                        }
                        "drovx/conversation" => {
                            chat.meta.get_or_insert_with(Default::default).insert("drovx/conversation".into(), json!({ "id": raw["id"], "cwd": raw["cwd"] }));
                        }
                        "drovx/contextUsage" => {
                            chat.meta.get_or_insert_with(Default::default).insert("drovx/contextUsage".into(), raw["usage"].clone());
                        }
                        "drovx/compactions" => {
                            chat.meta.get_or_insert_with(Default::default).insert("drovx/compactions".into(), raw["compactions"].clone());
                        }
                        "drovx/conversationChanged" => {
                            (chat.turns, chat.active_turn, chat.queued_messages) = (vec![], None, None);
                            if let Some(m) = chat.meta.as_mut() {
                                m.remove("drovx/compactions");
                                m.remove("drovx/contextUsage");
                            }
                        }
                        _ => {}
                    }
                }
            }
            if env.channel == ahp_types::ROOT_RESOURCE_URI && env.rejection_reason.is_none()
                && let Some(root) = &mut self.root
            {
                let _ = ahp::reducers::apply_action_to_root(root, &env.action);
            }
            self.seen.push(env);
            None
        } else {
            Some(msg)
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let msg = self.read();
            if let Some(reply) = self.take(msg)
                && reply["id"] == id
            {
                assert!(reply.get("error").is_none(), "{method} failed: {reply}");
                return reply["result"].clone();
            }
        }
    }

    fn snapshot(&mut self, snap: &Value) {
        self.seq = self.seq.max(snap["fromSeq"].as_i64().unwrap_or(0));
        if snap["resource"] == self.chat_uri.as_str() {
            self.chat = Some(serde_json::from_value(snap["state"].clone()).unwrap());
        } else if snap["resource"] == ahp_types::ROOT_RESOURCE_URI {
            self.root = Some(serde_json::from_value(snap["state"].clone()).unwrap());
        }
    }

    /// initialize, then subscribe to the chat the host names.
    fn open(&mut self) {
        let init = self.request("initialize", json!({ "channel": "ahp-root://", "protocolVersions": ["1.1.0"], "clientId": self.client_id, "initialSubscriptions": ["ahp-root://"], "_meta": { "drovx/asks": !self.old } }));
        self.seq = init["serverSeq"].as_i64().unwrap();
        self.chat_uri = init["_meta"]["drovx/chat"].as_str().expect("the chat's URI").to_owned();
        self.instance = init["_meta"]["drovx/instance"].as_str().unwrap_or("").to_owned();
        for snap in init["snapshots"].as_array().cloned().unwrap_or_default() {
            self.snapshot(&snap);
        }
        self.init = init;
        let sub = self.request("subscribe", json!({ "channel": self.chat_uri }));
        self.snapshot(&sub["snapshot"]);
    }

    fn dispatch(&mut self, seq: i64, action: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": "dispatchAction", "params": { "channel": self.chat_uri, "clientSeq": seq, "action": action } }));
    }

    fn prompt(&mut self, turn: &str, text: &str) {
        let started = "2026-12-12T10:00:00Z";
        self.dispatch(1, json!({ "type": "chat/turnStarted", "turnId": turn, "startedAt": started, "message": { "text": text, "origin": { "kind": "user" } } }));
    }

    /// Reads actions until one matches.
    fn until(&mut self, what: &str, done: impl Fn(&ActionEnvelope) -> bool) -> ActionEnvelope {
        loop {
            let msg = self.read();
            self.take(msg);
            if let Some(env) = self.seen.last()
                && done(env)
            {
                return env.clone();
            }
            assert!(self.seen.len() < 10_000, "no {what}");
        }
    }

    /// Reads actions until the client's state satisfies `done`.
    fn wait(&mut self, what: &str, done: impl Fn(&Client) -> bool) {
        let mut read = 0;
        while !done(self) {
            let msg = self.read();
            self.take(msg);
            read += 1;
            assert!(read < 10_000, "no {what}");
        }
    }

    /// Comes back after a drop as drovx does: `reconnect` from the last action seen, with the
    /// host run it knew; applies the replay or the fresh snapshot. Returns the reply's type.
    fn reconnect(&mut self, socket: &Path) -> String {
        let mut back = Client::connect(socket, &self.client_id);
        back.chat_uri = self.chat_uri.clone();
        back.chat = self.chat.take();
        back.root = self.root.take();
        back.instance = self.instance.clone();
        back.seq = self.seq;
        let params = json!({ "channel": "ahp-root://", "clientId": self.client_id, "lastSeenServerSeq": self.seq, "subscriptions": ["ahp-root://", self.chat_uri], "_meta": { "drovx/instance": self.instance, "drovx/asks": !self.old } });
        let r = back.request("reconnect", params);
        match r["type"].as_str() {
            Some("replay") => {
                for a in r["actions"].as_array().unwrap() {
                    back.take(json!({ "method": "action", "params": a }));
                }
            }
            Some("snapshot") => {
                back.seq = 0;
                for s in r["snapshots"].as_array().unwrap() {
                    back.snapshot(s);
                }
            }
            other => panic!("reconnect replied {other:?}: {r}"),
        }
        if let Some(i) = r["_meta"]["drovx/instance"].as_str() {
            back.instance = i.to_owned();
        }
        *self = back;
        r["type"].as_str().unwrap().to_owned()
    }

    fn chat(&self) -> &ChatState {
        self.chat.as_ref().expect("subscribed to the chat")
    }
}

fn kind(env: &ActionEnvelope) -> String {
    serde_json::to_value(&env.action).unwrap()["type"].as_str().unwrap_or("").to_owned()
}

fn answer(chat: &ChatState, turn: usize) -> String {
    chat.turns[turn].response_parts.iter().filter_map(|p| if let ResponsePart::Markdown(m) = p { Some(m.content.as_str()) } else { None }).collect()
}

#[test]
fn subagents_outlive_the_parent_turn_and_reconcile_on_reconnect() {
    let a = json!({"id":"call-a","title":"Inspect","status":"running","model":"p/small","thinking":"low","taskId":"a","currentTool":"read","agent":"private"});
    let b = json!({"id":"call-b","title":"Inspect","status":"running","taskId":"b"});
    let mut done = a.clone();
    done["status"] = "completed".into();
    let mut failed = b.clone();
    failed["status"] = "failed".into();
    let h = host(json!({"tasks":[[a,b],[done,b],[b],[failed],[]]}), None, &[]);
    let mut c = Client::connect(&h.socket, "parent");
    c.open();
    c.prompt("t1", "delegate");
    c.until("idle", |e| kind(e) == "chat/turnComplete");
    let mut updates = Vec::new();
    for _ in 0..4 {
        let env = c.until("child", |e| kind(e) == "drovx/subagent");
        updates.push(serde_json::to_value(env.action).unwrap()["task"].clone());
    }
    assert_eq!(updates.iter().map(|t| (t["id"].as_str().unwrap(), t["status"].as_str().unwrap())).collect::<Vec<_>>(),
        [("call-a","running"),("call-b","running"),("call-a","completed"),("call-b","failed")]);
    assert_eq!(updates[0]["thinking"], "low");
    assert_eq!(updates[0]["model"], "p/small");
    assert_eq!(updates[0]["currentTool"], "read");
    assert!(!updates[0].to_string().contains("private"));
    assert!(updates[1]["thinking"].is_null());
    let mut back = Client::connect(&h.socket, "back");
    back.open();
    let tasks = &back.chat().meta.as_ref().unwrap()["drovx/subagents"];
    assert_eq!(tasks["call-a"]["task"]["status"], "completed");
    assert_eq!(tasks["call-b"]["task"]["status"], "failed");
    converse(&mut back, 2, json!({ "type": "drovx/newConversation" }));
    let mut fresh = Client::connect(&h.socket, "fresh");
    fresh.open();
    assert!(!fresh.chat().meta.as_ref().unwrap().contains_key("drovx/subagents"));
}

#[test]
fn child_history_is_read_only_and_belongs_to_this_parent_task_and_run() {
    let task = json!({"id":"first","taskId":"child","sessionPath":"{cwd}/child.jsonl","title":"Read","status":"running"});
    let mut other = task.clone();
    other["id"] = "other".into();
    other["sessionPath"] = "{cwd}/other.jsonl".into();
    let mut wrong = task.clone();
    wrong["id"] = "wrong".into();
    wrong["taskId"] = "someone-else".into();
    let mut resumed = task.clone();
    resumed["id"] = "second".into();
    resumed["status"] = "aborted".into();
    let h = host(json!({"sessionDir":"{cwd}","sessionId":"parent","tasks":[[task,other,wrong],[],[resumed],[resumed],[]]}), None, &[]);
    let parent = h.dir.join("2026-12-12T10-00-00-000Z_parent.jsonl");
    for (file, owner) in [("child", parent), ("other", h.dir.join("other-parent.jsonl"))] {
        let rows = [
            json!({"type":"session","id":"child","parentSession":owner}),
            json!({"type":"custom","customType":"pi-delegate"}),
            json!({"type":"message","message":{"role":"user","content":"Look here"}}),
            json!({"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"Checking"},
                {"type":"toolCall","id":"c","name":"read","arguments":{"path":"src/a.rs","private":"hidden"}}]}}),
            json!({"type":"message","message":{"role":"toolResult","toolCallId":"c","content":"hidden"}}),
            json!({"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"All clear"}]}}),
        ];
        std::fs::write(h.dir.join(format!("{file}.jsonl")), rows.map(|r| format!("{r}\n")).concat()).unwrap();
    }
    let mut c = Client::connect(&h.socket, "test");
    c.open();
    c.prompt("t1", "inspect");
    c.until("resumed task", |e| matches!(&e.action, StateAction::Unknown(a) if a["task"]["id"] == "second"));
    let mut back = Client::connect(&h.socket, "back");
    back.open();
    let tasks = &back.chat().meta.as_ref().unwrap()["drovx/subagents"];
    assert_eq!(tasks["first"]["task"]["status"], "interrupted");
    assert_eq!(tasks["second"]["task"]["status"], "aborted");
    let rows = &tasks["first"]["messages"];
    assert_eq!(tasks["second"]["messages"], *rows, "a repeated final snapshot does not append the file twice");
    assert_eq!(rows[0]["text"], "Look here");
    assert_eq!(rows[1]["text"], "Checking");
    assert_eq!(rows[2]["label"], "read src/a.rs");
    assert_eq!(rows[4]["text"], "All clear");
    assert!(!tasks.to_string().contains("hidden"));
    assert!(!tasks.to_string().contains(".jsonl"));
    for id in ["other","wrong"] {
        assert!(!tasks[id].to_string().contains("Look here"));
    }
}

#[test]
fn a_background_completion_starts_the_parents_reply_live_and_on_resume() {
    let completion = json!({"role":"custom","customType":"delegate-completion","content":"<task>private envelope</task>",
        "details":{"taskId":"child","status":"completed","title":"Summarize repo layout","output":"Two crates: app and agent-host."}});
    let check = |chat: &ChatState| {
        assert_eq!(chat.turns.len(), 2, "the reply to the completion is its own turn");
        assert_eq!(answer(chat, 0), "I started the subagent.");
        assert_eq!(answer(chat, 1), "Here is the overview.");
        let message = json!(chat.turns[1].message);
        assert_eq!(message["origin"]["kind"], "systemNotification");
        assert_eq!(message["text"], "Subagent completed: Summarize repo layout");
        assert!(!message.to_string().contains("private envelope"));
        assert_eq!(message["_meta"]["drovx/report"], "Two crates: app and agent-host.");
    };
    let h = host(json!({"reply":["I started the subagent."],"completion":completion}), None, &[]);
    let mut c = Client::connect(&h.socket, "live");
    c.open();
    c.prompt("t1", "inspect");
    c.until("first answer", |e| kind(e) == "chat/turnComplete");
    c.until("reply to completion", |e| kind(e) == "chat/turnComplete");
    check(c.chat());
    let mut back = Client::connect(&h.socket, "back");
    back.open();
    check(back.chat());

    let h = host(json!({"history":[
        {"role":"user","content":"inspect"},
        {"role":"assistant","content":[{"type":"text","text":"I started the subagent."}]},
        completion,
        {"role":"assistant","content":[{"type":"text","text":"Here is the overview."}]}
    ]}), None, &["--session", SESSION]);
    let mut c = Client::connect(&h.socket, "resume");
    c.open();
    c.wait("history", |c| c.chat().turns.len() == 2);
    check(c.chat());
}

#[test]
fn resuming_a_parent_restores_outcomes_not_background_liveness() {
    let result = |call: &str, task: &str| json!({"role":"toolResult", "toolName":"delegate","toolCallId":call,
        "details":{"background":true,"title":"Inspect","taskId":task,"status":"running","thinking":"low","model":"p/small"}});
    let h = host(json!({"history":[
        {"role":"user","content":"inspect"},
        {"role":"assistant","content":[{"type":"toolCall","id":"a","name":"delegate"},{"type":"toolCall","id":"b","name":"delegate"}]},
        result("a","child"), result("b","lost"),
        {"role":"custom","customType":"delegate-completion","timestamp":123456789,"details":{"taskId":"child","status":"completed"}}
    ]}), None, &["--session", SESSION]);
    let mut c = Client::connect(&h.socket, "resume");
    c.open();
    c.wait("history", |c| !c.chat().turns.is_empty());
    let mut back = Client::connect(&h.socket, "again");
    back.open();
    let tasks = &back.chat().meta.as_ref().unwrap()["drovx/subagents"];
    assert_eq!(tasks["a"]["task"]["status"], "completed");
    assert_eq!(tasks["a"]["task"]["endedAt"], 123456789);
    assert_eq!(tasks["b"]["task"]["status"], "interrupted");
    assert!(tasks["b"]["task"]["endedAt"].is_null());
}

/// cargo test -p drovx-agent-host --test host real_pi_subagents -- --ignored
#[test]
#[ignore = "needs Pi and its delegate extension"]
fn real_pi_subagents() {
    let dir = std::env::temp_dir().join(format!("drovx-pi-smoke-{}", std::process::id()));
    let delegate = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".pi/agent/extensions/delegate/index.ts");
    let agent = ["pi", "--mode", "rpc", "--no-extensions", "-e", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/subagent-smoke.js"),
        "-e", delegate.to_str().unwrap(), "-e", concat!(env!("CARGO_MANIFEST_DIR"), "/src/bridge.js"), "--model", "faux/m"];
    let h = host_in(&dir, json!({}), Some(&agent), &[], &[("PI_OFFLINE", "1"), ("PI_CODING_AGENT_DIR", dir.to_str().unwrap())]);
    let mut c = Client::connect(&h.socket, "smoke");
    c.open();
    c.prompt("t1", "run smoke test");
    let mut done = std::collections::HashSet::new();
    let mut reading = std::collections::HashSet::new();
    while done.len() < 3 {
        let env = c.until("progress", |e| kind(e) == "drovx/subagent");
        let StateAction::Unknown(a) = env.action else { unreachable!() };
        let t = &a["task"];
        if t["currentTool"] == "read" {
            reading.insert(t["id"].clone());
        }
        if t["status"] == "completed" {
            done.insert(t["id"].clone());
        }
    }
    assert_eq!(reading, done);
    c.until("the parent's reply to the slow child", |e| kind(e) == "chat/turnComplete");
    assert_eq!(c.chat().turns.last().unwrap().message.origin.kind, ahp_types::state::MessageKind::SystemNotification);
    assert_eq!(answer(c.chat(), c.chat().turns.len() - 1), "Acknowledged");
    let mut back = Client::connect(&h.socket, "back");
    back.open();
    let tasks = back.chat().meta.as_ref().unwrap()["drovx/subagents"].as_object().unwrap();
    assert_eq!(tasks.len(), 3);
    for child in tasks.values() {
        assert_eq!(child["task"]["model"], "faux/m");
        let rows = child["messages"].as_array().unwrap();
        assert_eq!(rows[1]["text"], "Looking now");
        assert_eq!(rows[2]["label"], "read script.json");
        assert_eq!(rows.last().unwrap()["text"], "Read it");
    }
}

const REPLY: &[&str] = &["Hello ", "**world**", "!\n\n", "```rust\nfn main() {}\n```\n"];

#[test]
fn a_prompt_streams_the_answer_in_deltas_and_ends_the_turn() {
    let h = host(json!({ "reply": REPLY }), None, &[]);
    let mut c = Client::connect(&h.socket, "test-a");
    c.open();
    assert_eq!(c.chat().meta.as_ref().unwrap()["drovx/agent"]["state"], "running");
    c.prompt("t1", "say hello");
    let echo = c.until("echo", |e| kind(e) == "chat/turnStarted");
    assert_eq!(echo.origin.as_ref().unwrap().client_id, "test-a", "the host echoes the client's own turn");
    assert!(c.chat().active_turn.is_some(), "the turn runs");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let deltas: Vec<String> = c.seen.iter().filter_map(|e| if let StateAction::ChatDelta(d) = &e.action { Some(d.content.clone()) } else { None }).collect();
    assert_eq!(deltas, REPLY, "each chunk arrives as its own delta");
    let chat = c.chat();
    assert!(chat.active_turn.is_none());
    assert_eq!(chat.turns.len(), 1);
    assert_eq!(chat.turns[0].message.text, "say hello");
    assert_eq!(chat.turns[0].state, TurnState::Complete);
    assert_eq!(answer(chat, 0), REPLY.concat());
}

#[test]
fn inline_images_come_from_the_agents_directory_or_an_absolute_path() {
    let h = host(json!({}), None, &[]);
    let mut c = Client::connect(&h.socket, "reader");
    c.open();
    assert_eq!(c.init["_meta"]["drovx/readImage"], true);
    let png = include_bytes!("../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png");
    let read = |file: &str| {
        Client::connect(&h.socket, "preview").request("drovx/readImage", json!({ "path": file, "instance": c.instance }))
    };
    let path = h.dir.join("outside.png");
    std::fs::write(&path, png).unwrap();
    for file in [path.to_str().unwrap(), "outside.png"] {
        assert_eq!(read(file), BASE64.encode(png));
    }
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(5 * 1024 * 1024 + 1).unwrap();
    for file in ["outside.png", "script.json", "missing", ".", "/dev/zero"] {
        assert!(read(file).is_null());
    }
    for (file, reason) in [("outside.png", "large"), ("script.json", "format"), ("missing", "missing")] {
        let response = Client::connect(&h.socket, "viewer").request("drovx/readImage",
            json!({ "path": file, "instance": c.instance, "explain": true }));
        assert_eq!(response["reason"], reason);
    }
    let limit = 20 * 1024 * 1024u64;
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    let display = |max: u64| Client::connect(&h.socket, "viewer").request("drovx/readImage",
        json!({"path":path, "instance":c.instance, "explain":true, "maxBytes":max}));
    file.set_len(limit).unwrap();
    let data = display(limit);
    assert_eq!(data.as_str().expect("20 MiB is allowed").len() as u64, limit.div_ceil(3) * 4);
    file.set_len(limit + 1).unwrap();
    assert_eq!(display(limit + 1), json!({"reason":"large","maxBytes":limit}));

    let mut slow = Client::connect(&h.socket, "slow");
    file.set_len(5 * 1024 * 1024).unwrap();
    slow.send(json!({"jsonrpc":"2.0","id":1,"method":"drovx/readImage","params":{"path":path,"instance":c.instance}}));
    // Leave the bulk reply unread: the subscribed connection must stay responsive.
    assert_eq!(c.request("ping", json!({})), json!({}));
    let mut stale = Client::connect(&h.socket, "old");
    assert!(stale.request("drovx/readImage", json!({"path":path,"instance":"previous"})).is_null());
}

#[test]
fn viewer_lists_only_sibling_names_and_never_claims_a_partial_count() {
    use std::os::unix::fs::PermissionsExt;
    let h = host(json!({}), None, &[]);
    let mut c = Client::connect(&h.socket, "reader");
    c.open();
    assert_eq!(c.init["_meta"]["drovx/listImages"], true);
    let list = |path: &Path| Client::connect(&h.socket, "viewer").request("drovx/listImages",
        json!({"path":path, "instance":c.instance}));
    let dir = h.dir.join("renders");
    std::fs::create_dir_all(dir.join("nested.png")).unwrap();
    let png = include_bytes!("../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png");
    let file = dir.join("front.png");
    std::fs::write(&file, png).unwrap();
    assert_eq!(list(&file), json!(["front.png"]));
    for name in ["side.webp", "back.JPEG", "walk.gif", "left hand.jpg", "notes.txt", "nested.png/child.png", "x.svg"] {
        std::fs::write(dir.join(name), []).unwrap();
    }
    let names = json!(["back.JPEG", "front.png", "left hand.jpg", "side.webp", "walk.gif"]);
    assert_eq!(list(Path::new("renders/front.png")), names);
    assert_eq!(list(&file), names);
    assert!(Client::connect(&h.socket, "old").request("drovx/listImages", json!({"path":file, "instance":"old"})).is_null());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o100)).unwrap();
    if std::fs::read_dir(&dir).is_err() {
        assert!(list(&file).is_null());
        assert_eq!(Client::connect(&h.socket, "viewer").request("drovx/readImage", json!({"path":file, "instance":c.instance})), BASE64.encode(png));
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    for i in 0..600 {
        std::fs::write(dir.join(format!("{i:0230}.png")), []).unwrap();
    }
    assert!(list(&file).is_null());
}

#[test]
fn images_reach_pi_and_the_transcript_on_both_normal_and_queued_turns() {
    let h = host(json!({ "reply": ["one", "two"], "delay": 0.15 }), None, &[]);
    let mut c = Client::connect(&h.socket, "pictures");
    c.open();
    let message = json!({ "text": "compare", "origin": { "kind": "user" }, "attachments": [
        { "type": "embeddedResource", "label": "Image", "contentType": "image/png", "data": "YWJj" }
    ] });
    c.dispatch(1, json!({ "type": "chat/turnStarted", "turnId": "first", "startedAt": "2026-01-01T00:00:00Z", "message": message }));
    c.until("streaming", |e| kind(e) == "chat/delta");
    c.dispatch(2, json!({ "type": "chat/pendingMessageSet", "kind": "queued", "id": "later", "message": message }));
    c.until("follow-up", |e| started_from(e, "later"));
    c.until("done", |e| kind(e) == "chat/turnComplete");
    assert_eq!(c.chat().turns.len(), 2);
    for t in &c.chat().turns {
        assert_eq!(json!(t.message)["attachments"], message["attachments"]);
    }
    let prompts: Vec<_> = agent_commands(&h).into_iter().filter(|a| a["type"] == "prompt").collect();
    assert_eq!(prompts.len(), 2);
    for p in prompts {
        assert_eq!(p["images"], json!([{ "type": "image", "mimeType": "image/png", "data": "YWJj" }]));
    }
}

#[test]
fn a_second_prompt_while_the_agent_works_is_refused_with_a_reason() {
    let h = host(json!({ "reply": REPLY, "delay": 0.2 }), None, &[]);
    let mut c = Client::connect(&h.socket, "test-b");
    c.open();
    c.prompt("t1", "first");
    c.until("echo", |e| kind(e) == "chat/turnStarted");
    c.prompt("t2", "second");
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("working"));
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(c.chat().turns.len(), 1, "the refused turn left no trace");
}

#[test]
fn a_provider_error_ends_the_turn_in_error() {
    let h = host(json!({ "reply": ["Partial"], "error": "529 overloaded" }), None, &[]);
    let mut c = Client::connect(&h.socket, "test-c");
    c.open();
    c.prompt("t1", "go");
    c.until("error", |e| kind(e) == "chat/error");
    let turn = &c.chat().turns[0];
    assert_eq!(turn.state, TurnState::Error);
    let Some(ResponsePart::Error(e)) = turn.response_parts.last() else { panic!("an error part") };
    assert_eq!(e.error.message, "529 overloaded");
}

#[test]
fn a_cancel_aborts_the_agent_and_ends_the_turn_cancelled() {
    let h = host(json!({ "reply": ["a", "b", "c", "d", "e", "f"], "delay": 0.3 }), None, &[]);
    let mut c = Client::connect(&h.socket, "test-d");
    c.open();
    c.prompt("t1", "go");
    c.until("first delta", |e| kind(e) == "chat/delta");
    c.dispatch(2, json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 0 }));
    c.until("cancel", |e| kind(e) == "chat/turnCancelled");
    assert_eq!(c.chat().turns[0].state, TurnState::Cancelled);
    // The agent settles as aborted; the turn stays cancelled and a new prompt is taken.
    std::thread::sleep(Duration::from_millis(500));
    c.prompt("t2", "again");
    c.until("second turn", |e| kind(e) == "chat/turnStarted" && e.rejection_reason.is_none() && matches!(&e.action, StateAction::ChatTurnStarted(a) if a.turn_id == "t2"));
}

/// The commands the fake agent read, in order.
fn agent_commands(h: &Host) -> Vec<Value> {
    std::fs::read_to_string(h.dir.join("commands.jsonl")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// The fake agent's `prompt` commands, as (message, streamingBehavior).
fn agent_prompts(h: &Host) -> Vec<(String, Option<String>)> {
    agent_commands(h)
        .iter()
        .filter(|c| c["type"] == "prompt")
        .map(|c| (c["message"].as_str().unwrap_or("").to_owned(), c["streamingBehavior"].as_str().map(str::to_owned)))
        .collect()
}

/// A message sent while the agent works: `kind` is `steering` or `queued`.
fn pending(c: &mut Client, seq: i64, id: &str, kind: &str, text: &str) {
    c.dispatch(seq, json!({ "type": "chat/pendingMessageSet", "kind": kind, "id": id, "message": { "text": text, "origin": { "kind": "user" } } }));
}

/// The chat's pending messages, as (id, kind).
fn pending_list(chat: &ChatState) -> Vec<(String, String)> {
    chat.queued_messages.iter().flatten().map(|m| (m.id.clone(), serde_json::to_value(m.kind).unwrap().as_str().unwrap_or("").to_owned())).collect()
}

/// A turn starts from pending message `pending`.
fn started_from(env: &ActionEnvelope, pending: &str) -> bool {
    matches!(&env.action, StateAction::ChatTurnStarted(a) if a.queued_message_id.as_deref() == Some(pending))
}

#[test]
fn a_steering_message_is_pending_until_the_agent_takes_it_after_its_current_step() {
    let script = json!({ "messages": [{ "text": ["a ", "b ", "c ", "d"] }, { "text": ["Done."] }], "delay": 0.2 });
    let (h, mut c) = run(script, "steer");
    c.until("first delta", |e| kind(e) == "chat/delta");
    pending(&mut c, 2, "s1", "steering", "use tabs instead");
    let set = c.until("pending", |e| kind(e) == "chat/pendingMessageSet");
    assert!(set.rejection_reason.is_none(), "{set:?}");
    assert_eq!(pending_list(c.chat()), [("s1".to_owned(), "steering".to_owned())]);
    assert_eq!(c.chat().active_turn.as_ref().unwrap().id, "t1", "the agent goes on with its step");
    // Taken after the current message: the turn so far ends, and the steering message starts the
    // next one (as a resumed conversation reads it: a user message starts a turn).
    let next = c.until("the steered turn", |e| started_from(e, "s1"));
    let StateAction::ChatTurnStarted(next) = next.action else { unreachable!() };
    let chat = c.chat();
    assert_eq!((chat.turns[0].id.as_str(), chat.turns[0].state), ("t1", TurnState::Complete));
    assert_eq!(answer(chat, 0), "a b c d");
    assert_eq!(chat.active_turn.as_ref().unwrap().message.text, "use tabs instead");
    assert!(pending_list(chat).is_empty(), "no longer pending once taken");
    c.until("the steered turn's end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == next.turn_id));
    assert_eq!(answer(c.chat(), 1), "Done.");
    assert_eq!(agent_prompts(&h), [("go".to_owned(), None), ("use tabs instead".to_owned(), Some("steer".to_owned()))]);
    assert_eq!(h.wait_states("done", |s| s.last().is_some_and(|l| l == "done")), ["idle", "working", "done"], "working throughout, no done between");
}

#[test]
fn a_follow_up_waits_for_the_agent_to_finish_then_starts_its_own_turn() {
    let (h, mut c) = run(json!({ "reply": ["a ", "b ", "c"], "delay": 0.2 }), "follow");
    c.until("first delta", |e| kind(e) == "chat/delta");
    pending(&mut c, 2, "q1", "queued", "then write the docs");
    c.until("pending", |e| kind(e) == "chat/pendingMessageSet");
    assert_eq!(pending_list(c.chat()), [("q1".to_owned(), "queued".to_owned())]);
    let next = c.until("the follow-up's turn", |e| started_from(e, "q1"));
    let StateAction::ChatTurnStarted(next) = next.action else { unreachable!() };
    assert_eq!(answer(c.chat(), 0), "a b c", "the first turn finished first");
    assert_eq!(next.message.text, "then write the docs");
    assert!(pending_list(c.chat()).is_empty());
    c.until("the follow-up's end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == next.turn_id));
    assert_eq!(answer(c.chat(), 1), "a b c");
    assert_eq!(agent_prompts(&h)[1], ("then write the docs".to_owned(), Some("followUp".to_owned())));
}

#[test]
fn a_follow_up_the_agent_kept_queued_when_its_run_ended_starts_its_own_turn() {
    let (h, mut c) = run(json!({ "reply": ["a ", "b ", "c"], "delay": 0.2, "keepQueue": true }), "kept");
    c.until("first delta", |e| kind(e) == "chat/delta");
    pending(&mut c, 2, "q1", "queued", "then write the docs");
    let next = c.until("the follow-up's turn", |e| started_from(e, "q1"));
    let StateAction::ChatTurnStarted(next) = next.action else { unreachable!() };
    c.until("the follow-up's end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == next.turn_id));
    assert!(pending_list(c.chat()).is_empty());
    let commands: Vec<String> = agent_commands(&h).iter().map(|c| format!("{} {}", c["type"].as_str().unwrap_or(""), c["streamingBehavior"].as_str().unwrap_or(""))).collect();
    let at = |t: &str| commands.iter().rposition(|c| c.trim_end() == t).unwrap_or_else(|| panic!("no {t} in {commands:?}"));
    assert!(at("clear_queue") < at("prompt"), "out of the agent's queue, then sent as a prompt: {commands:?}");
}

#[test]
fn a_message_set_pending_while_the_agent_is_idle_starts_a_turn_at_once() {
    let h = host(json!({ "reply": REPLY }), None, &[]);
    let mut c = Client::connect(&h.socket, "idle-pending");
    c.open();
    pending(&mut c, 1, "q1", "queued", "hello");
    c.until("its turn", |e| started_from(e, "q1"));
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(c.chat().turns[0].message.text, "hello");
    assert!(pending_list(c.chat()).is_empty());
    assert_eq!(agent_prompts(&h), [("hello".to_owned(), None)], "a plain prompt");
}

#[test]
fn a_cancel_drops_the_pending_messages_and_clears_the_agents_queue_first() {
    let (h, mut c) = run(json!({ "reply": ["a", "b", "c", "d", "e", "f"], "delay": 0.3 }), "cancel-pending");
    c.until("first delta", |e| kind(e) == "chat/delta");
    pending(&mut c, 2, "s1", "steering", "stop that");
    pending(&mut c, 3, "q1", "queued", "and then this");
    c.until("both pending", |e| matches!(&e.action, StateAction::ChatPendingMessageSet(a) if a.id == "q1"));
    c.dispatch(4, json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 0 }));
    c.until("cancel", |e| kind(e) == "chat/turnCancelled");
    assert!(pending_list(c.chat()).is_empty(), "nothing left pending");
    std::thread::sleep(Duration::from_millis(800));
    let commands: Vec<String> = agent_commands(&h).iter().map(|c| c["type"].as_str().unwrap_or("").to_owned()).collect();
    let at = |t: &str| commands.iter().position(|c| c == t).unwrap_or_else(|| panic!("no {t} in {commands:?}"));
    assert!(at("clear_queue") < at("abort"), "the queue is cleared before the abort, else Pi would go on with it: {commands:?}");
    assert_eq!(c.chat().turns.len(), 1, "no turn started from a dropped message");
    assert!(c.chat().active_turn.is_none());
}

#[test]
fn file_completions_search_the_hosts_folder_over_ahp_not_the_clients() {
    let h = host(json!({}), None, &[]);
    let mut c = Client::connect(&h.socket, "file-search");
    c.open();
    let dir = h.dir.join("src");
    std::fs::create_dir_all(dir.join("cache")).unwrap();
    std::fs::write(h.dir.join(".gitignore"), "cache/\n*.tmp\n").unwrap();
    std::fs::write(dir.join(".gitignore"), "hidden*\n!hidden-ok\n").unwrap();
    for file in ["Agent Notes.md", "cache/log", "scratch.tmp", "hidden-file", "hidden-ok"] {
        std::fs::write(dir.join(file), "not part of a suggestion").unwrap();
    }
    std::fs::write(h.dir.join("!date"), "").unwrap();
    std::os::unix::fs::symlink(env!("CARGO_MANIFEST_DIR"), dir.join("outside")).unwrap();
    let mut files = |token: &str| {
        c.request("completions", json!({ "channel": c.chat_uri, "kind": "userMessage",
            "text": token, "offset": token.encode_utf16().count() }))["items"].as_array().unwrap().clone()
    };
    assert!(!files("@").is_empty());
    let all = files("@src/");
    let labels: Vec<_> = all.iter().filter_map(|i| i["attachment"]["label"].as_str()).collect();
    assert!(labels.contains(&"src/hidden-ok") && labels.contains(&"src/Agent Notes.md"), "{labels:?}");
    assert!(!labels.iter().any(|p| matches!(*p, "src/cache/log" | "src/scratch.tmp" | "src/hidden-file")));
    assert!(files("@Cargo.toml").is_empty());
    let found = files("@sAGntN");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["insertText"], "\"src/Agent Notes.md\" ");
    assert_eq!(found[0]["rangeEnd"], 7);
    assert!(!found[0].to_string().contains("not part of a suggestion"));
    assert_eq!(files("@hidden-ok")[0]["insertText"], "src/hidden-ok ");
    assert_eq!(files("@./hidden-ok")[0]["insertText"], "./src/hidden-ok ");
    assert_eq!(files("@\"hidden")[0]["insertText"], "\"src/hidden-ok\" ");
    assert_eq!(files("@!")[0]["insertText"], "./!date ");
}

#[test]
fn file_search_stops_at_the_repository_and_does_not_follow_ignore_links_or_pipes() {
    let outer = host(json!({}), None, &[]);
    let repo = outer.dir.join("inner");
    let sub = repo.join("sub");
    std::fs::create_dir(outer.dir.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(outer.dir.join(".gitignore"), "alpha.txt\ngamma.txt\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "beta.txt\n").unwrap();
    let h = host_in(&sub, json!({}), None, &[], &[]);
    for name in ["alpha.txt", "beta.txt", "gamma.txt"] {
        std::fs::write(sub.join(name), "").unwrap();
    }
    let mut c = Client::connect(&h.socket, "ignore");
    c.open();
    assert_eq!(completions(&mut c, "@alpha"), ["alpha.txt"]);
    assert!(completions(&mut c, "@beta").is_empty());

    let nested = host_in(&repo.join("build/keep"), json!({}), None, &[], &[]);
    std::fs::write(nested.dir.join("gamma.txt"), "").unwrap();
    let mut inside = Client::connect(&nested.socket, "excluded");
    inside.open();
    std::fs::write(repo.join(".gitignore"), "build/\n!build/keep/\n").unwrap();
    assert!(completions(&mut inside, "@gamma").is_empty(), "an exception cannot unignore a child of an excluded directory");
    std::fs::write(repo.join(".gitignore"), "build/*\n!build/keep/\n").unwrap();
    assert_eq!(completions(&mut inside, "@gamma"), ["gamma.txt"]);

    let rules = sub.join(".gitignore");
    std::os::unix::fs::symlink(outer.dir.join(".gitignore"), &rules).unwrap();
    assert_eq!(completions(&mut c, "@gamma"), ["gamma.txt"]);
    std::fs::remove_file(&rules).unwrap();
    assert!(Command::new("mkfifo").arg(&rules).status().unwrap().success());
    assert_eq!(completions(&mut c, "@gamma"), ["gamma.txt"]);
    assert_eq!(completions(&mut c, "@alpha"), ["alpha.txt"]);
}

#[test]
fn slash_completes_the_agents_commands_skills_and_prompts_with_descriptions() {
    let h = host(json!({}), None, &[]);
    let mut c = Client::connect(&h.socket, "complete");
    c.open();
    assert_eq!(c.init["completionTriggerCharacters"], json!(["/", "@"]));
    let chat = c.chat_uri.clone();
    let mut complete = |text: &str| {
        let offset = text.encode_utf16().count();
        c.request("completions", json!({ "channel": chat, "kind": "userMessage", "text": text, "offset": offset }))["items"].as_array().unwrap().clone()
    };
    let all = complete("/");
    let names: Vec<&str> = all.iter().map(|i| i["insertText"].as_str().unwrap()).collect();
    assert_eq!(names, ["/new ", "/resume ", "/fork ", "/compact ", "/tree ", "/model ", "/reload ", "/skill:tdd ", "/fix-tests ", "/skill:research "], "drovx's own first");
    let skills = complete("/skill:");
    assert_eq!(skills.len(), 2);
    let tdd = &skills[0];
    assert_eq!((tdd["rangeStart"].as_i64(), tdd["rangeEnd"].as_i64()), (Some(0), Some(7)), "the typed name is replaced");
    assert_eq!(tdd["attachment"]["type"], "simple");
    assert_eq!(tdd["attachment"]["label"], "/skill:tdd");
    assert_eq!(tdd["attachment"]["_meta"]["drovx/description"], "Test-driven development");
    assert_eq!(tdd["attachment"]["_meta"]["drovx/source"], "skill");
    assert!(complete("fix the /").is_empty(), "a command starts the message");
    assert!(complete("/fix-tests now").is_empty(), "past the command's name");
}

#[test]
fn a_client_that_reconnects_mid_stream_catches_up_to_one_that_never_left() {
    let h = host(json!({ "reply": ["one ", "two ", "three ", "four ", "five"], "delay": 0.15 }), None, &[]);
    let mut stayed = Client::connect(&h.socket, "stayed");
    stayed.open();
    let mut left = Client::connect(&h.socket, "left");
    left.open();
    left.prompt("t1", "count");
    left.until("first delta", |e| kind(e) == "chat/delta");
    left.stream.shutdown(std::net::Shutdown::Both).unwrap();
    // Away while the agent streams on.
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(left.reconnect(&h.socket), "replay");
    left.until("turn end", |e| kind(e) == "chat/turnComplete");
    stayed.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(left.chat().turns, stayed.chat().turns);
    assert_eq!(answer(left.chat(), 0), "one two three four five");
}

#[test]
fn a_missing_agent_is_reported_and_prompts_are_refused() {
    let h = host(json!({}), Some(&["/nonexistent/drovx-test-agent"]), &[]);
    let mut c = Client::connect(&h.socket, "test-e");
    c.open();
    let agent = &c.chat().meta.as_ref().unwrap()["drovx/agent"];
    assert_eq!(agent["state"], "failed");
    assert!(agent["message"].as_str().unwrap().contains("not installed"), "{agent}");
    c.prompt("t1", "hello?");
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("not running"));
    pending(&mut c, 2, "q1", "queued", "and this?");
    let refused = c.until("refusal", |e| e.rejection_reason.is_some() && kind(e) == "chat/pendingMessageSet");
    assert!(refused.rejection_reason.unwrap().contains("not running"));
    let chat = c.chat_uri.clone();
    let id = c.next;
    c.send(json!({ "jsonrpc": "2.0", "id": id, "method": "completions", "params": { "channel": chat, "kind": "userMessage", "text": "/", "offset": 1 } }));
    let reply = loop {
        let msg = c.read();
        if let Some(r) = c.take(msg) {
            break r;
        }
    };
    assert!(reply["error"]["message"].as_str().unwrap().contains("not running"), "{reply}");
}

/// The tool call `id` of turn `turn`.
fn tool_call<'a>(chat: &'a ChatState, turn: usize, id: &str) -> &'a ToolCallState {
    chat.turns[turn]
        .response_parts
        .iter()
        .find_map(|p| match p {
            ResponsePart::ToolCall(t) if tool_id(&t.tool_call) == id => Some(&t.tool_call),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no tool call {id}"))
}

fn tool_id(tc: &ToolCallState) -> String {
    serde_json::to_value(tc).unwrap()["toolCallId"].as_str().unwrap_or("").to_owned()
}

fn plain(s: &ahp_types::common::StringOrMarkdown) -> String {
    match s {
        ahp_types::common::StringOrMarkdown::Plain(p) => p.clone(),
        ahp_types::common::StringOrMarkdown::Markdown { markdown } => markdown.clone(),
    }
}

fn texts(content: &Option<Vec<ToolResultContent>>) -> String {
    content.iter().flatten().filter_map(|c| if let ToolResultContent::Text(t) = c { Some(t.text.as_str()) } else { None }).collect()
}

/// One assistant message thinking, then running `tools`, then the answer.
fn work(tools: Value) -> Value {
    json!({ "messages": [
        { "thinking": ["Let me ", "look."], "text": ["Checking."], "tools": tools },
        { "text": ["All ", "done."] },
    ] })
}

fn run(script: Value, client: &str) -> (Host, Client) {
    let h = host(script, None, &[]);
    let mut c = Client::connect(&h.socket, client);
    c.open();
    c.prompt("t1", "go");
    (h, c)
}

#[test]
fn thinking_streams_as_a_reasoning_part_before_the_answer() {
    let (_h, mut c) = run(work(json!([])), "think");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let parts = &c.chat().turns[0].response_parts;
    let ResponsePart::Reasoning(r) = &parts[0] else { panic!("reasoning first: {parts:?}") };
    assert_eq!(r.content, "Let me look.");
    assert!(r.started_at.is_some() && r.duration.is_some(), "the thinking is timed");
    assert!(c.seen.iter().filter(|e| kind(e) == "chat/reasoning").count() >= 2, "thinking streams in deltas");
    assert_eq!(answer(c.chat(), 0), "Checking.All done.");
}

#[test]
fn a_tool_call_goes_through_the_lifecycle_to_its_text_result() {
    let bash = json!([{ "id": "call-1", "name": "bash", "args": { "command": "make test" }, "durationMs": 1200,
        "updates": [{ "content": [{ "type": "text", "text": "compiling" }] }],
        "result": { "content": [{ "type": "text", "text": "1 failed\n\nCommand exited with code 2" }], "structuredContent": { "exit_code": 2, "output": "1 failed" } },
        "isError": true }]);
    let (_h, mut c) = run(work(bash), "tool");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let kinds: Vec<String> = c.seen.iter().map(kind).filter(|k| k.starts_with("chat/toolCall")).collect();
    assert_eq!(kinds.first().map(String::as_str), Some("chat/toolCallStart"));
    for k in ["chat/toolCallDelta", "chat/toolCallReady", "chat/toolCallContentChanged"] {
        assert!(kinds.iter().any(|x| x == k), "{k} in {kinds:?}");
    }
    assert_eq!(kinds.last().map(String::as_str), Some("chat/toolCallComplete"));
    let ToolCallState::Completed(t) = tool_call(c.chat(), 0, "call-1") else { panic!("completed") };
    assert_eq!(t.tool_name, "bash");
    assert_eq!(plain(&t.invocation_message), "bash make test");
    assert_eq!(plain(&t.past_tense_message), "bash make test → exit 2");
    assert!(!t.success, "a non-zero exit fails the step");
    assert_eq!(texts(&t.content), "1 failed\n\nCommand exited with code 2");
    assert_eq!(t.structured_content.as_ref().unwrap()["exit_code"], 2);
    assert_eq!(t.meta.as_ref().unwrap()["drovx/durationMs"], 1200);
    let Some(ahp_types::state::ToolInput::Inline(input)) = &t.tool_input else { panic!("inline input") };
    assert_eq!(serde_json::from_str::<Value>(input).unwrap(), json!({ "command": "make test" }));
}

#[test]
fn a_chatty_command_sends_its_live_output_as_a_short_tail_a_few_times_a_second() {
    // Pi sends a running command's whole output so far every 100 ms.
    let updates: Vec<Value> = (1..=30).map(|n| json!({ "content": [{ "type": "text", "text": format!("{}line {n}\n", "x".repeat(2000)).repeat(n) }] })).collect();
    let bash = json!([{ "id": "loud", "name": "bash", "args": { "command": "make" }, "updates": updates,
        "result": { "content": [{ "type": "text", "text": "all of it" }] } }]);
    let mut script = work(bash);
    script["delay"] = json!(0.02);
    let (_h, mut c) = run(script, "loud");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let previews: Vec<String> = c.seen.iter().filter_map(|e| match &e.action {
        StateAction::ChatToolCallContentChanged(a) => Some(texts(&Some(a.content.clone()))),
        _ => None,
    }).collect();
    assert!(!previews.is_empty() && previews.len() <= 3, "{} previews in 0.6 s", previews.len());
    for p in &previews {
        assert!(p.len() <= 4096, "a preview of {} bytes", p.len());
        assert!(p.ends_with('\n') && p.contains("line "), "the latest lines: {:?}", &p[p.len().saturating_sub(40)..]);
    }
    let ToolCallState::Completed(t) = tool_call(c.chat(), 0, "loud") else { panic!("completed") };
    assert_eq!(texts(&t.content), "all of it", "the result is whole");
}

#[test]
fn read_labels_name_the_file_and_lines_relative_to_the_folder() {
    // `{cwd}`: the fake agent's folder, the host's (`--cwd`).
    let reads = json!([
        { "id": "r1", "name": "read", "args": { "path": "{cwd}/src/a.c", "offset": 40, "limit": 51 } },
        { "id": "r2", "name": "read", "args": { "path": "/etc/hosts" } },
        { "id": "r3", "name": "read", "args": { "path": "notes.md", "offset": 10 } },
    ]);
    let (_h, mut c) = run(work(reads), "labels");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let label = |id: &str| match tool_call(c.chat(), 0, id) {
        ToolCallState::Completed(t) => plain(&t.past_tense_message),
        other => panic!("{other:?}"),
    };
    assert_eq!(label("r1"), "read src/a.c lines 40–90");
    assert_eq!(label("r2"), "read /etc/hosts", "a path outside the folder stays whole");
    assert_eq!(label("r3"), "read notes.md from line 10");
}

#[test]
fn an_edit_carries_its_diff() {
    let patch = "--- src/b.c\n+++ src/b.c\n@@ -1,2 +1,2 @@\n-int x = 1;\n+int x = 2;\n int y;\n";
    let edit = json!([{ "id": "e1", "name": "edit", "args": { "path": "src/b.c", "edits": [{ "oldText": "int x = 1;", "newText": "int x = 2;" }] },
        "result": { "content": [{ "type": "text", "text": "Successfully replaced 1 block(s) in src/b.c." }], "details": { "diff": "-1 int x = 1;\n+1 int x = 2;", "patch": patch } } }]);
    let (_h, mut c) = run(work(edit), "edit");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let ToolCallState::Completed(t) = tool_call(c.chat(), 0, "e1") else { panic!("completed") };
    assert!(t.success);
    assert_eq!(plain(&t.past_tense_message), "edit src/b.c +1 −1");
    assert_eq!(t.meta.as_ref().unwrap()["drovx/diff"], patch);
    let edits: Vec<_> = t.content.iter().flatten().filter_map(|c| if let ToolResultContent::FileEdit(f) = c { Some(f) } else { None }).collect();
    assert_eq!(edits.len(), 1, "a file edit in the result");
    let diff = edits[0].diff.as_ref().unwrap();
    assert_eq!((diff.added, diff.removed), (Some(1), Some(1)));
    assert!(edits[0].after.as_ref().unwrap().uri.ends_with("src/b.c"));
}

#[test]
fn an_image_read_carries_the_image() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let read = json!([{ "id": "i1", "name": "read", "args": { "path": "shot.png" },
        "result": { "content": [{ "type": "text", "text": "Read image file [image/png]" }, { "type": "image", "data": PNG, "mimeType": "image/png" }] } }]);
    let (_h, mut c) = run(work(read), "image");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let ToolCallState::Completed(t) = tool_call(c.chat(), 0, "i1") else { panic!("completed") };
    let images: Vec<_> = t.content.iter().flatten().filter_map(|c| if let ToolResultContent::EmbeddedResource(r) = c { Some(r) } else { None }).collect();
    assert_eq!(images.len(), 1);
    assert_eq!((images[0].data.as_str(), images[0].content_type.as_str()), (PNG, "image/png"));
    assert_eq!(texts(&t.content), "Read image file [image/png]");
}

#[test]
fn a_tool_that_throws_ends_failed_with_its_error() {
    let read = json!([{ "id": "f1", "name": "read", "args": { "path": "gone.c" }, "isError": true,
        "result": { "content": [{ "type": "text", "text": "ENOENT: no such file or directory, open 'gone.c'" }], "details": {} } }]);
    let (_h, mut c) = run(work(read), "fail");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let ToolCallState::Completed(t) = tool_call(c.chat(), 0, "f1") else { panic!("completed") };
    assert!(!t.success);
    assert_eq!(plain(&t.past_tense_message), "read gone.c → failed");
    assert!(serde_json::to_string(&t.error).unwrap().contains("ENOENT"), "{:?}", t.error);
    assert_eq!(c.chat().turns[0].state, TurnState::Complete, "a failed step does not fail the turn");
}

#[test]
fn an_abort_mid_step_cancels_the_running_step_with_the_turn() {
    let bash = json!([{ "id": "slow", "name": "bash", "args": { "command": "sleep 60" }, "hang": true }]);
    let (_h, mut c) = run(work(bash), "abort");
    c.until("the step runs", |e| kind(e) == "chat/toolCallReady");
    assert!(matches!(tool_call_active(c.chat(), "slow"), ToolCallState::Running(_)), "the step runs");
    c.dispatch(2, json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 0 }));
    c.until("cancel", |e| kind(e) == "chat/turnCancelled");
    assert_eq!(c.chat().turns[0].state, TurnState::Cancelled);
    assert!(matches!(tool_call(c.chat(), 0, "slow"), ToolCallState::Cancelled(_)), "the step is marked cancelled");
    // The agent settles; the host takes the next prompt.
    std::thread::sleep(Duration::from_millis(300));
    c.prompt("t2", "again");
    c.until("second turn", |e| e.rejection_reason.is_none() && matches!(&e.action, StateAction::ChatTurnStarted(a) if a.turn_id == "t2"));
}

fn tool_call_active<'a>(chat: &'a ChatState, id: &str) -> &'a ToolCallState {
    chat.active_turn
        .as_ref()
        .expect("a running turn")
        .response_parts
        .iter()
        .find_map(|p| match p {
            ResponsePart::ToolCall(t) if tool_id(&t.tool_call) == id => Some(&t.tool_call),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no tool call {id}"))
}

#[test]
fn the_socket_folder_is_the_users_only() {
    use std::os::unix::fs::PermissionsExt;
    let h = host(json!({}), None, &[]);
    let _c = Client::connect(&h.socket, "test-f");
    let mode = std::fs::metadata(h.socket.parent().unwrap()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn the_host_reports_its_agent_status_to_rex_on_its_terminal() {
    let h = host(json!({ "reply": REPLY }), None, &[]);
    let mut c = Client::connect(&h.socket, "status");
    c.open();
    h.wait_states("idle once the agent runs", |s| s == ["idle"]);
    c.prompt("t1", "say hello");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let states = h.wait_states("done", |s| s.last().map(String::as_str) == Some("done"));
    assert_eq!(states, ["idle", "working", "done"], "one report per change");
    let working = &h.statuses()[1];
    assert_eq!(working["app"], "pi", "Rex names the program");
    assert_eq!(working["msg"], h.dir.file_name().unwrap().to_str().unwrap(), "the conversation's title, never the prompt");
    // Other Rex clients read a short status log in the pane, between the reports.
    let mut text = h.terminal();
    while let Some(at) = text.find("\x1b]") {
        let end = text[at..].find("\x1b\\").map_or(text.len(), |e| at + e + 2);
        text.replace_range(at..end, "");
    }
    let log: Vec<String> = text.lines().map(|l| l.get(9..).unwrap_or("").to_owned()).collect();
    for line in ["this is an agent pane: drovx shows it as a chat", "status connected", "working: say hello"] {
        assert!(log.iter().any(|l| l == line), "{line:?} in {log:?}");
    }
    assert!(log.iter().any(|l| l.starts_with("done in ")), "{log:?}");
}

#[test]
fn a_failed_turn_reports_error_with_why_and_a_stopped_one_idle() {
    let h = host(json!({ "reply": ["Partial"], "error": "529 overloaded" }), None, &[]);
    let mut c = Client::connect(&h.socket, "status-error");
    c.open();
    c.prompt("t1", "go");
    c.until("error", |e| kind(e) == "chat/error");
    h.wait_states("error", |s| s.last().map(String::as_str) == Some("error"));
    assert_eq!(h.statuses().last().unwrap()["msg"], "529 overloaded");

    let h = host(json!({ "reply": ["a", "b", "c", "d"], "delay": 0.3 }), None, &[]);
    let mut c = Client::connect(&h.socket, "status-cancel");
    c.open();
    c.prompt("t1", "go");
    c.until("first delta", |e| kind(e) == "chat/delta");
    c.dispatch(2, json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 0 }));
    c.until("cancel", |e| kind(e) == "chat/turnCancelled");
    assert_eq!(h.wait_states("idle", |s| s.len() == 3), ["idle", "working", "idle"]);
}

#[test]
fn an_agent_that_cannot_start_or_exits_reports_error() {
    let h = host(json!({}), Some(&["/nonexistent/drovx-test-agent"]), &[]);
    let _c = Client::connect(&h.socket, "status-missing");
    h.wait_states("error", |s| s == ["error"]);
    assert!(h.statuses()[0]["msg"].contains("not installed"), "{:?}", h.statuses());

    let h = host(json!({}), Some(&["sh", "-c", "sleep 0.3; echo \"No session found matching 'x'\" >&2; exit 1"]), &[]);
    let mut c = Client::connect(&h.socket, "status-exit");
    assert_eq!(h.wait_states("error", |s| s.len() == 2), ["idle", "error"]);
    assert!(h.terminal().contains("the agent exited"), "the status log says so: {}", h.terminal());
    let why = "the agent exited (exit status: 1): Pi could not find the requested conversation.";
    assert_eq!(h.statuses()[1]["msg"], why, "with the agent's last word");
    c.open();
    assert_eq!(c.chat().meta.as_ref().unwrap()["drovx/agent"]["message"], why, "the chat says it too");
}

#[test]
fn a_client_too_far_behind_mid_stream_gets_a_snapshot_and_catches_up() {
    let h = host(json!({ "reply": ["one ", "two ", "three ", "four ", "five ", "six"], "delay": 0.15 }), None, &["--replay", "2"]);
    let mut stayed = Client::connect(&h.socket, "stayed-s");
    stayed.open();
    let mut left = Client::connect(&h.socket, "left-s");
    left.open();
    left.prompt("t1", "count");
    left.until("first delta", |e| kind(e) == "chat/delta");
    left.stream.shutdown(std::net::Shutdown::Both).unwrap();
    // Away while the agent streams on, longer than the host keeps actions for.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(left.reconnect(&h.socket), "snapshot");
    assert!(left.chat().active_turn.is_some(), "the snapshot carries the reply still streaming");
    left.until("turn end", |e| kind(e) == "chat/turnComplete");
    stayed.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(left.chat().turns, stayed.chat().turns);
    assert_eq!(answer(left.chat(), 0), "one two three four five six");
}

#[test]
fn a_client_of_an_earlier_host_run_gets_a_snapshot_of_the_new_one() {
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-restart", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut first = host_in(&dir, json!({ "reply": REPLY }), None, &[], &[]);
    let mut c = Client::connect(&first.socket, "drovx");
    c.open();
    c.prompt("t1", "first run");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    first.kill();
    // The pane's program comes back (Rex resumed it): a new run on the same socket, further
    // along than the first by the time drovx reconnects.
    let second = host_in(&dir, json!({ "reply": ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"] }), None, &[], &[]);
    let mut other = Client::connect(&second.socket, "other");
    other.open();
    other.prompt("t9", "second run");
    other.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert!(other.seq > c.seq, "the new run's sequence passed the old one");
    assert_eq!(c.reconnect(&second.socket), "snapshot", "the old run's sequence means nothing to the new one");
    assert_eq!(c.chat().turns, other.chat().turns);
    drop(second);
    drop(first);
    let _ = std::fs::remove_dir_all(&dir);
}

const SESSION: &str = "01a2608d-14a5-77d3-93ca-3c269d78602a";

/// The fake agent's command line and whether it saw Rex's resume token (`agent.json`).
fn agent_seen(h: &Host) -> Value {
    let path = h.dir.join("agent.json");
    let end = Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        assert!(Instant::now() < end, "the fake agent never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The resume reports (OSC 7577) the host wrote, each as its pairs (`argv` and `cwd` decoded,
/// `argv` joined by spaces); each report's MAC is checked against `token`.
fn resumes(h: &Host, token: &str) -> Vec<BTreeMap<String, String>> {
    use sha2::Digest;
    osc(&h.terminal(), "7577")
        .into_iter()
        .map(|body| {
            let (signed, mac) = body.rsplit_once(":mac=").expect("a MAC");
            let want: String = sha2::Sha256::digest(format!("{signed}:{token}").as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(mac, want, "the report is signed with Rex's token");
            let text = |v: &str| String::from_utf8(BASE64.decode(v).unwrap()).unwrap();
            signed
                .split(':')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (k.to_owned(), match k {
                    "argv" => v.split(',').map(text).collect::<Vec<_>>().join(" "),
                    "cwd" => text(v),
                    _ => v.to_owned(),
                }))
                .collect()
        })
        .collect()
}

#[test]
fn once_the_conversation_is_saved_the_host_tells_rex_how_to_bring_it_back() {
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-resume", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let h = host_in(&dir, json!({ "reply": REPLY, "sessionId": SESSION }), None, &[], &[("OSC7577_TOKEN", "s3cret")]);
    let mut c = Client::connect(&h.socket, "resume");
    c.open();
    assert_eq!(agent_seen(&h)["token"], Value::Null, "the agent never sees Rex's token");
    std::thread::sleep(Duration::from_millis(200));
    assert!(resumes(&h, "s3cret").is_empty(), "nothing to bring back before the first message");
    c.prompt("t1", "hello");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let end = Instant::now() + Duration::from_secs(5);
    while resumes(&h, "s3cret").is_empty() {
        assert!(Instant::now() < end, "no resume report in {:?}", h.terminal());
        std::thread::sleep(Duration::from_millis(20));
    }
    let r = &resumes(&h, "s3cret")[0];
    let exe = env!("CARGO_BIN_EXE_drovx-agent-host");
    assert!(r["argv"].starts_with(&format!("{exe} --session {SESSION} -- python3 ")), "{}", r["argv"]);
    assert_eq!(r["cwd"], dir.display().to_string());
    assert_eq!(r["pid"], h.child.id().to_string(), "the host reports for itself");
    drop(c);
    drop(h);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Pi's usage of one message: `input` new tokens, `cached` read from the cache, `output`, `cost`.
fn pi_usage(input: i64, cached: i64, output: i64, cost: f64) -> Value {
    json!({ "input": input, "output": output, "cacheRead": cached, "cacheWrite": 10, "totalTokens": input + cached + output, "cost": { "total": cost } })
}

#[test]
fn a_turn_reports_what_its_messages_used_and_cost_summed_as_they_end() {
    let script = json!({ "messages": [
        { "text": ["Checking."], "tools": [{ "id": "c1", "name": "bash", "args": { "command": "make" } }], "usage": pi_usage(1000, 5000, 100, 0.01) },
        { "text": ["Done."], "usage": pi_usage(200, 6000, 50, 0.005) },
    ] });
    let (_h, mut c) = run(script, "usage");
    // After the first message: what it used so far.
    c.until("first usage", |e| kind(e) == "chat/usage");
    let so_far = c.chat().active_turn.as_ref().and_then(|t| t.usage.clone()).expect("usage while it runs");
    assert_eq!(so_far.input_tokens, Some(1000));
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let u = c.chat().turns[0].usage.clone().expect("the turn's usage");
    assert_eq!((u.input_tokens, u.cache_read_tokens, u.output_tokens), (Some(1200), Some(11000), Some(150)));
    assert_eq!(u.model.as_deref(), Some("anthropic/claude-sonnet-4"));
    let meta = u.meta.unwrap();
    assert!((meta["drovx/cost"].as_f64().unwrap() - 0.015).abs() < 1e-9, "{meta:?}");
    assert_eq!(meta["drovx/cacheWriteTokens"], 20);
    assert_eq!(meta["drovx/provider"], "anthropic");
    assert!(meta["drovx/thinking"].is_string(), "the level the turn ran at: {meta:?}");
}

#[test]
fn a_resumed_conversation_keeps_what_each_turn_used() {
    let answer = |text: &str, usage: Value, at: i64| json!({ "role": "assistant", "stopReason": "stop", "timestamp": at, "provider": "anthropic", "model": "claude-sonnet-4",
        "usage": usage, "content": [{ "type": "text", "text": text }] });
    let history = json!([
        { "role": "user", "content": [{ "type": "text", "text": "one" }, { "type": "image", "mimeType": "image/png", "data": "YWJj" }], "timestamp": 1_000 }, answer("A.", pi_usage(100, 0, 10, 0.002), 2_000),
        { "role": "user", "content": "two", "timestamp": 3_000 }, answer("B.", pi_usage(300, 100, 30, 0.004), 4_000),
    ]);
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-resumed-usage", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let h = host_in(&dir, json!({ "history": history }), None, &["--session", SESSION], &[]);
    let mut c = Client::connect(&h.socket, "resumed-usage");
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        c.open();
        if c.chat().turns.len() == 2 {
            break;
        }
        assert!(Instant::now() < end, "the earlier turns never loaded");
        c = Client::connect(&h.socket, "resumed-usage");
    }
    let first = json!(c.chat().turns[0].message);
    assert_eq!(first["text"], "one");
    assert_eq!(first["attachments"][0]["data"], "YWJj");
    assert_eq!(first["attachments"][0]["contentType"], "image/png");
    let used: Vec<_> = c.chat().turns.iter().map(|t| t.usage.clone().map(|u| (u.input_tokens, u.cache_read_tokens, u.output_tokens))).collect();
    assert_eq!(used, [Some((Some(100), Some(0), Some(10))), Some((Some(300), Some(100), Some(30)))], "each turn its own");
    let meta = c.chat().turns[1].usage.clone().unwrap().meta.unwrap();
    assert_eq!(meta["drovx/cost"], 0.004);
    assert!(meta.get("drovx/thinking").is_none(), "the level is not saved with the messages");
    drop(c);
    drop(h);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_host_brought_back_on_a_conversation_resumes_it_with_its_turns() {
    let history = json!([
        { "role": "user", "content": "fix the build", "timestamp": 1_000 },
        { "role": "assistant", "stopReason": "toolUse", "timestamp": 2_000, "content": [
            { "type": "thinking", "thinking": "Look first." },
            { "type": "toolCall", "id": "c1", "name": "bash", "arguments": { "command": "make" } } ] },
        { "role": "toolResult", "toolCallId": "c1", "toolName": "bash", "isError": false, "timestamp": 3_000,
          "content": [{ "type": "text", "text": "ok" }] },
        { "role": "assistant", "stopReason": "stop", "timestamp": 4_000, "content": [{ "type": "text", "text": "Fixed." }] },
        { "role": "user", "content": [{ "type": "text", "text": "and now?" }], "timestamp": 5_000 },
        { "role": "assistant", "stopReason": "error", "errorMessage": "New provider error: fake-private", "timestamp": 6_000, "content": [] },
    ]);
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-resumed", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let h = host_in(&dir, json!({ "history": history, "reply": ["Again."] }), None, &["--session", SESSION], &[("OSC7577_TOKEN", "t")]);
    let argv = agent_seen(&h)["argv"].clone();
    assert_eq!(argv.as_array().unwrap()[1..], [json!("--session"), json!(SESSION)], "the agent resumes the conversation");
    let mut c = Client::connect(&h.socket, "resumed");
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        c.open();
        if c.chat().turns.len() == 2 {
            break;
        }
        assert!(Instant::now() < end, "the earlier turns never loaded: {:?}", c.chat().turns);
        c = Client::connect(&h.socket, "resumed");
    }
    let chat = c.chat().clone();
    assert_eq!(chat.turns[0].message.text, "fix the build");
    assert_eq!(chat.turns[0].state, TurnState::Complete);
    assert_eq!(chat.turns[0].duration, Some(3_000));
    assert_eq!(answer(&chat, 0), "Fixed.");
    let ToolCallState::Completed(t) = tool_call(&chat, 0, "c1") else { panic!("completed") };
    assert_eq!(plain(&t.past_tense_message), "bash make");
    assert_eq!(texts(&t.content), "ok");
    assert!(matches!(&chat.turns[0].response_parts[0], ResponsePart::Reasoning(r) if r.content == "Look first."));
    assert_eq!(chat.turns[1].message.text, "and now?");
    assert_eq!(chat.turns[1].state, TurnState::Error);
    assert!(!format!("{chat:?}").contains("fake-private"));
    assert_eq!(h.states().last().map(String::as_str), Some("idle"), "a resumed conversation's last turn is no news");
    let r = &resumes(&h, "t")[0];
    assert!(r["argv"].contains(&format!("--session {SESSION}")), "Rex can bring it back again: {}", r["argv"]);
    // And it goes on.
    c.prompt("t3", "again");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(answer(c.chat(), 2), "Again.");
    drop(c);
    drop(h);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn another_panes_dead_socket_stays_to_say_its_agent_ended() {
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-stale", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let dead = dir.join("agents").join("other-block.sock");
    drop(std::os::unix::net::UnixListener::bind(&dead).unwrap());
    let h = host_in(&dir, json!({}), None, &[], &[]);
    let _c = Client::connect(&h.socket, "stale");
    assert!(dead.exists(), "drovx removes it once the pane is gone");
    drop(h);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_conversation_the_agent_cannot_find_is_not_offered_to_rex_again() {
    let agent = ["sh", "-c", "echo \"No session found matching '$2'\" >&2; exit 1", "sh"];
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-gone", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let h = host_in(&dir, json!({}), Some(&agent), &["--session", SESSION], &[("OSC7577_TOKEN", "t")]);
    let mut c = Client::connect(&h.socket, "gone");
    h.wait_states("error", |s| s.last().map(String::as_str) == Some("error"));
    c.open();
    let why = c.chat().meta.as_ref().unwrap()["drovx/agent"]["message"].as_str().unwrap().to_owned();
    assert!(why.ends_with("Pi could not find the requested conversation."), "the pane says why: {why}");
    assert!(osc(&h.terminal(), "7577").is_empty(), "nothing for Rex to bring back");
    c.dispatch(1, json!({ "type": "drovx/restartAgent" }));
    let switch = c.until("switch to a fresh conversation", |e| kind(e) == "drovx/conversationChanged");
    c.until("the agent starting again", |e| matches!(&e.action, StateAction::Unknown(a) if a["type"] == "drovx/agent" && a["state"] == "starting"));
    c.wait("the agent ending again", |c| agent_report(c)["state"] == "exited");
    assert!(h.terminal().contains("starting the agent again on a new conversation"), "not on the one it cannot find: {}", h.terminal());
    assert_eq!(c.chat().meta.as_ref().unwrap()["drovx/conversation"]["id"], Value::Null, "nor does drovx keep it");
    let mut late = Client::connect(&h.socket, "after-failed-resume");
    late.open();
    assert_eq!(late.chat().meta.as_ref().unwrap()["drovx/history"]["generation"], switch.server_seq, "the missing session's generation must not survive");
}

// ---- Model and thinking level ------------------------------------------------------------------

/// Two models: one that thinks (off to high), one that does not.
fn two_models() -> Value {
    json!({
        "models": [
            { "provider": "anthropic", "id": "claude-sonnet-4", "name": "Claude Sonnet 4", "reasoning": true, "input": ["text", "image"],
              "contextWindow": 200000, "maxTokens": 64000, "levels": ["off", "minimal", "low", "medium", "high"] },
            { "provider": "openai", "id": "gpt-4o-mini", "name": "GPT-4o mini", "reasoning": false, "input": ["text"],
              "contextWindow": 128000, "maxTokens": 16384, "levels": ["off"] },
            { "provider": "google", "api": "google-generative-ai", "id": "gemini-3-pro", "name": "Gemini 3 Pro", "reasoning": true, "input": ["text"], "levels": ["off", "low", "high"] },
        ],
        "model": "anthropic/claude-sonnet-4", "thinkingLevel": "high", "noKey": ["google"],
    })
}

/// The chat's model and thinking level (its config values).
fn selection(chat: &ChatState) -> (String, String) {
    let values = chat.config.as_ref().map(|c| c.values.clone()).unwrap_or_default();
    let s = |k: &str| values.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    (s("model"), s("thinkingLevel"))
}

/// The agent's models as the root lists them: (id, name, vendor).
fn models(c: &Client) -> Vec<(String, String, String)> {
    let root = c.root.as_ref().expect("subscribed to the root");
    root.agents[0].models.iter().map(|m| (m.id.clone(), m.name.clone(), m.vendor.clone().unwrap_or_default())).collect()
}

/// The thinking levels the root lists for model `id` (its config schema's `thinkingLevel`).
fn levels(c: &Client, id: &str) -> Vec<String> {
    let root = c.root.as_ref().expect("subscribed to the root");
    let model = root.agents[0].models.iter().find(|m| m.id == id).unwrap_or_else(|| panic!("no model {id}"));
    let Some(schema) = &model.config_schema else { return vec![] };
    schema.properties["thinkingLevel"].r#enum.iter().flatten().map(|v| serde_json::to_value(v).unwrap().as_str().unwrap_or("").to_owned()).collect()
}

/// Opens a client and waits until the host has the agent's models and its selection.
fn configured(script: Value, client: &str) -> (Host, Client) {
    let h = host(script, None, &[]);
    let mut c = Client::connect(&h.socket, client);
    c.open();
    while c.root.as_ref().is_none_or(|r| r.agents[0].models.is_empty()) || selection(c.chat()).0.is_empty() || levels(&c, &selection(c.chat()).0).is_empty() {
        let msg = c.read();
        c.take(msg);
    }
    (h, c)
}

fn config(c: &mut Client, seq: i64, values: Value) {
    c.dispatch(seq, json!({ "type": "chat/configChanged", "config": values }));
}

#[test]
#[ignore = "needs Pi with the built-in OpenAI models; sends no prompts"]
fn real_pi_uses_the_pin_once_then_keeps_the_active_model_for_new_conversations() {
    let dir = std::env::temp_dir().join(format!("drovx-pi-pin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The same display ID, but different providers. Check the actual model by its context size.
    let provider = |id: &str, window: i64| json!({
        "baseUrl": "https://example.invalid", "api": "openai-completions", "apiKey": "unused",
        "models": [{ "id": id, "name": id, "contextWindow": window }]
    });
    std::fs::write(dir.join("models.json"), json!({ "providers": {
        "team": provider("server/my-model", 54321), "team/server": provider("my-model", 65432)
    }}).to_string()).unwrap();
    let h = launch(dir.clone(), true, &[], &[
        ("PI_OFFLINE", "1"), ("PI_CODING_AGENT_DIR", dir.to_str().unwrap()),
        ("OPENAI_API_KEY", "unused"), ("DROVX_DEFAULT_MODEL", r#"["team/server","my-model"]"#),
    ]);
    let mut c = Client::connect(&h.socket, "pin");
    c.open();
    c.wait("initial model", |c| !selection(c.chat()).0.is_empty() && !models(c).is_empty());
    assert_eq!(selection(c.chat()).0, "team%2Fserver/my-model");
    assert!(models(&c).iter().any(|(id, _, vendor)| id == "team/server/my-model" && vendor == "team"));
    c.wait("pinned model's context", |c| c.chat().meta.as_ref().unwrap().contains_key("drovx/contextUsage"));
    assert_eq!(c.chat().meta.as_ref().unwrap()["drovx/contextUsage"]["contextWindow"], 65432);
    config(&mut c, 1, json!({ "model": "openai/gpt-4o" }));
    c.wait("manual switch", |c| selection(c.chat()).0 == "openai/gpt-4o");
    let echo = converse(&mut c, 2, json!({ "type": "drovx/newConversation" }));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    c.until("new conversation", |e| kind(e) == "drovx/conversationChanged");
    // listSessions waits for a fresh get_state from Pi.
    conversations(&mut c);
    assert_eq!(selection(c.chat()).0, "openai/gpt-4o");
}

#[test]
fn the_agents_models_its_model_and_thinking_level_are_in_the_state() {
    let (_h, c) = configured(two_models(), "models");
    assert_eq!(models(&c), [
        ("anthropic/claude-sonnet-4".to_owned(), "Claude Sonnet 4".to_owned(), "anthropic".to_owned()),
        ("openai/gpt-4o-mini".to_owned(), "GPT-4o mini".to_owned(), "openai".to_owned()),
        ("google/gemini-3-pro".to_owned(), "Gemini 3 Pro".to_owned(), "google".to_owned()),
    ]);
    assert_eq!(selection(c.chat()), ("anthropic/claude-sonnet-4".to_owned(), "high".to_owned()));
    assert_eq!(levels(&c, "anthropic/claude-sonnet-4"), ["off", "minimal", "low", "medium", "high"], "the current model's levels");
    let sonnet = &c.root.as_ref().unwrap().agents[0].models[0];
    assert_eq!((sonnet.max_context_window, sonnet.supports_vision), (Some(200000), Some(true)));
}

#[test]
fn context_is_current_usage_not_total_tokens_and_follows_the_model() {
    let mut script = two_models();
    script["contextTokens"] = json!(32000);
    let (_h, mut c) = configured(script, "context");
    let usage = |c: &Client| c.chat().meta.as_ref().and_then(|m| m.get("drovx/contextUsage")).cloned().unwrap_or_default();
    c.wait("context estimate", |c| !usage(c).is_null());
    assert_eq!(usage(&c), json!({ "tokens": 32000, "contextWindow": 200000 }));
    config(&mut c, 2, json!({ "model": "openai/gpt-4o-mini" }));
    c.wait("new context limit", |c| usage(c)["contextWindow"] == 128000);
}

#[test]
fn setting_the_model_applies_it_and_clamps_a_level_the_new_model_does_not_support() {
    let (h, mut c) = configured(two_models(), "set-model");
    config(&mut c, 2, json!({ "model": "openai/gpt-4o-mini" }));
    let echo = c.until("the model set", |e| kind(e) == "chat/configChanged" && e.origin.is_some());
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    while levels(&c, "openai/gpt-4o-mini").is_empty() {
        let msg = c.read();
        c.take(msg);
    }
    assert_eq!(selection(c.chat()), ("openai/gpt-4o-mini".to_owned(), "off".to_owned()), "its only level");
    assert_eq!(levels(&c, "openai/gpt-4o-mini"), ["off"]);
    assert!(levels(&c, "anthropic/claude-sonnet-4").is_empty(), "levels are known for the current model");
    let set: Vec<Value> = agent_commands(&h).into_iter().filter(|c| c["type"] == "set_model").collect();
    assert_eq!((set[0]["provider"].as_str(), set[0]["modelId"].as_str()), (Some("openai"), Some("gpt-4o-mini")));
    // A level it does not support is refused, and never reaches the agent.
    config(&mut c, 3, json!({ "thinkingLevel": "high" }));
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.as_ref().unwrap().contains("GPT-4o mini does not support thinking level \"high\""), "{refused:?}");
    assert_eq!(selection(c.chat()).1, "off");
    assert!(!agent_commands(&h).iter().any(|c| c["type"] == "set_thinking_level"));
}

#[test]
fn setting_the_thinking_level_applies_it() {
    let (h, mut c) = configured(two_models(), "set-level");
    config(&mut c, 2, json!({ "thinkingLevel": "low" }));
    let echo = c.until("the level set", |e| kind(e) == "chat/configChanged" && e.origin.is_some());
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    assert_eq!(selection(c.chat()).1, "low");
    let end = Instant::now() + Duration::from_secs(5);
    while !agent_commands(&h).iter().any(|c| c["type"] == "set_thinking_level" && c["level"] == "low") {
        assert!(Instant::now() < end, "the agent never got the level");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_model_that_cannot_be_set_is_refused_with_why() {
    let (_h, mut c) = configured(two_models(), "refuse-model");
    let refusal = |c: &mut Client, seq: i64, values: Value| {
        config(c, seq, values);
        c.until("refusal", |e| e.rejection_reason.is_some() && e.origin.as_ref().is_some_and(|o| o.client_seq == seq)).rejection_reason.unwrap()
    };
    assert!(refusal(&mut c, 2, json!({ "model": "acme/nope" })).contains("acme/nope is not one of the agent's models"));
    assert!(refusal(&mut c, 3, json!({ "model": "google/gemini-3-pro" })).contains("Log in to Pi"));
    assert_eq!(agent_report(&c)["login"]["provider"], "google");
    assert!(refusal(&mut c, 4, json!({ "temperature": 1 })).contains("model and thinkingLevel"));
    assert_eq!(selection(c.chat()), ("anthropic/claude-sonnet-4".to_owned(), "high".to_owned()), "unchanged");
}

#[test]
fn slash_model_is_a_built_in_command_of_the_host() {
    let h = host(json!({}), None, &[]);
    let mut c = Client::connect(&h.socket, "builtin");
    c.open();
    let chat = c.chat_uri.clone();
    let mut complete = |text: &str| {
        let offset = text.encode_utf16().count();
        c.request("completions", json!({ "channel": chat, "kind": "userMessage", "text": text, "offset": offset }))["items"].as_array().unwrap().clone()
    };
    let all = complete("/");
    let model = all.iter().find(|i| i["insertText"] == "/model ").expect("/model");
    assert_eq!(model["attachment"]["_meta"]["drovx/source"], "drovx");
    assert!(model["attachment"]["_meta"]["drovx/description"].as_str().unwrap().contains("model"));
    assert_eq!(complete("/mo").len(), 1);
    assert!(complete("/skill").iter().all(|i| i["insertText"] != "/model "));
}

// ---- Conversations: list, new, resume, fork, compact ---------------------------------------------

/// Writes a Pi session file `<stamp>_<id>.jsonl` into `folder`: its header (folder `cwd`), then
/// `entries` (each a session entry; `message` entries get IDs `<id>-<n>`).
fn session_file(folder: &Path, id: &str, cwd: &Path, stamp: &str, entries: &[Value]) -> PathBuf {
    std::fs::create_dir_all(folder).unwrap();
    let mut lines = vec![json!({ "type": "session", "version": 3, "id": id, "timestamp": stamp, "cwd": cwd })];
    let mut parent = Value::Null;
    for (n, e) in entries.iter().enumerate() {
        let mut e = e.clone();
        e["id"] = json!(format!("{id}-{n}"));
        e["parentId"] = parent.clone();
        e["timestamp"] = json!(stamp);
        parent = e["id"].clone();
        lines.push(e);
    }
    let path = folder.join(format!("{}_{id}.jsonl", stamp.replace([':', '.'], "-")));
    std::fs::write(&path, lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();
    path
}

fn said(role: &str, text: &str, at: i64) -> Value {
    let content = if role == "user" { json!(text) } else { json!([{ "type": "text", "text": text }]) };
    json!({ "type": "message", "message": { "role": role, "content": content, "timestamp": at, "stopReason": "stop" } })
}

const OLDER: &str = "01a26000-0000-7000-8000-00000000000a";
const NEWER: &str = "01a26000-0000-7000-8000-00000000000b";

/// The host with its conversations in `<dir>/sessions`: an older one (two exchanges), a newer
/// named one, and one of another folder.
fn with_conversations(script: Value, client: &str) -> (Host, Client) {
    let mut script = script;
    script["sessionDir"] = json!("{cwd}/sessions");
    let h = host(script, None, &[]);
    let folder = h.dir.join("sessions");
    session_file(&folder, OLDER, &h.dir, "2026-12-01T09:00:00.000Z", &[
        json!({ "type": "model_change", "provider": "anthropic", "modelId": "claude-sonnet-4" }),
        said("user", "fix the build", 1_796_115_600_000),
        said("assistant", "Fixed.", 1_796_115_660_000),
        said("user", "and the tests?", 1_796_115_720_000),
        said("assistant", "Green.", 1_796_115_780_000),
    ]);
    session_file(&folder, NEWER, &h.dir, "2026-12-05T09:00:00.000Z", &[
        said("user", "rename the crate", 1_796_461_200_000),
        said("assistant", "Done.", 1_796_461_260_000),
        json!({ "type": "session_info", "name": "Crate rename" }),
    ]);
    session_file(&folder, "01a26000-0000-7000-8000-00000000000c", Path::new("/elsewhere"), "2026-12-09T09:00:00.000Z", &[said("user", "not here", 1_796_806_800_000)]);
    std::fs::write(folder.join("notes.txt"), "not a conversation").unwrap();
    let mut c = Client::connect(&h.socket, client);
    c.open();
    (h, c)
}

/// What `listSessions` answers: (conversation ID, title, last activity, message count, current).
fn conversations(c: &mut Client) -> Vec<(String, String, String, i64, bool)> {
    let r = c.request("listSessions", json!({ "channel": "ahp-root://" }));
    r["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let m = &s["_meta"];
            (m["drovx/conversation"].as_str().unwrap().to_owned(), s["title"].as_str().unwrap().to_owned(), s["modifiedAt"].as_str().unwrap().to_owned(),
             m["drovx/messages"].as_i64().unwrap(), m["drovx/current"] == true)
        })
        .collect()
}

#[test]
fn list_sessions_lists_the_folders_conversations_newest_first() {
    let (_h, mut c) = with_conversations(json!({}), "list");
    let list = conversations(&mut c);
    assert_eq!(list, [
        (NEWER.to_owned(), "Crate rename".to_owned(), "2026-12-05T09:01:00Z".to_owned(), 2, false),
        (OLDER.to_owned(), "fix the build".to_owned(), "2026-12-01T09:03:00Z".to_owned(), 4, false),
    ], "named ones by their name, others by their first message; another folder's left out");
}

/// A drovx conversation action from the client.
fn converse(c: &mut Client, seq: i64, action: Value) -> ActionEnvelope {
    c.dispatch(seq, action);
    c.until("the answer", |e| e.origin.as_ref().is_some_and(|o| o.client_seq == seq))
}

#[test]
fn a_new_conversation_starts_empty() {
    let (h, mut c) = run(json!({ "reply": REPLY }), "new");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let echo = converse(&mut c, 2, json!({ "type": "drovx/newConversation" }));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    c.until("the switch", |e| kind(e) == "drovx/conversationChanged");
    assert!(c.chat().turns.is_empty(), "the chat shows the new conversation");
    assert!(agent_commands(&h).iter().any(|c| c["type"] == "new_session"));
    c.prompt("t2", "hello again");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(c.chat().turns.len(), 1);
}

#[test]
fn resuming_a_conversation_switches_to_it_and_shows_its_turns() {
    let (h, mut c) = with_conversations(json!({ "reply": ["Again."] }), "resume");
    let echo = converse(&mut c, 2, json!({ "type": "drovx/resumeConversation", "conversation": OLDER }));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    while c.chat().turns.len() < 2 {
        let msg = c.read();
        c.take(msg);
    }
    let chat = c.chat();
    assert_eq!((chat.turns[0].message.text.as_str(), chat.turns[1].message.text.as_str()), ("fix the build", "and the tests?"));
    assert_eq!(answer(chat, 1), "Green.");
    let switched = agent_commands(&h).into_iter().find(|c| c["type"] == "switch_session").expect("switch_session");
    assert!(switched["sessionPath"].as_str().unwrap().ends_with(&format!("_{OLDER}.jsonl")), "{switched}");
    // It is the current conversation now.
    assert!(conversations(&mut c).iter().any(|(id, .., current)| id == OLDER && *current));
    let refused = converse(&mut c, 3, json!({ "type": "drovx/resumeConversation", "conversation": "nope" }));
    assert!(refused.rejection_reason.unwrap().contains("No conversation nope in this folder"));
}

#[test]
fn forking_from_a_message_starts_a_new_conversation_before_it() {
    let (h, mut c) = run(json!({ "reply": ["Sure."] }), "fork");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    c.dispatch(2, json!({ "type": "chat/turnStarted", "turnId": "t2", "startedAt": "2026-12-12T10:00:00Z", "message": { "text": "second", "origin": { "kind": "user" } } }));
    c.until("second turn end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == "t2"));
    let echo = converse(&mut c, 3, json!({ "type": "drovx/forkConversation", "turnId": "t2" }));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    let changed = c.until("the switch", |e| kind(e) == "drovx/conversationChanged");
    let generation = changed.server_seq;
    let changed = serde_json::to_value(&changed.action).unwrap();
    assert_eq!((changed["reason"].as_str(), changed["text"].as_str()), (Some("fork"), Some("second")), "the message forked from comes back");
    while c.chat().turns.is_empty() {
        let msg = c.read();
        c.take(msg);
    }
    // The saved turns come in one batch: a round trip after the first brings the rest.
    c.request("ping", json!({}));
    let texts: Vec<&str> = c.chat().turns.iter().map(|t| t.message.text.as_str()).collect();
    assert_eq!(texts, ["go"], "the conversation up to the message forked from");
    // An older client can still subscribe and decode the snapshot without any new capability.
    let mut late = Client::connect(&h.socket, "late");
    late.old = true;
    late.open();
    assert_eq!(late.chat().turns, c.chat().turns);
    assert_eq!(late.chat().meta.as_ref().unwrap()["drovx/history"], json!({"generation":generation,"unbound":true}));
    let forked = agent_commands(&h).into_iter().find(|c| c["type"] == "fork").expect("fork");
    assert!(forked["entryId"].as_str().is_some_and(|e| e.starts_with('e')), "{forked}");
    let refused = converse(&mut c, 4, json!({ "type": "drovx/forkConversation", "turnId": "nope" }));
    assert!(refused.rejection_reason.unwrap().contains("No message nope"));
}

/// The chat's compactions (its `_meta["drovx/compactions"]`).
fn compactions(chat: &ChatState) -> Vec<Value> {
    chat.meta.as_ref().and_then(|m| m.get("drovx/compactions")).and_then(Value::as_array).cloned().unwrap_or_default()
}

#[test]
fn compaction_shows_while_it_runs_then_what_it_saved() {
    let (h, mut c) = run(json!({ "reply": REPLY, "compactDelay": 0.3 }), "compact");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    c.dispatch(2, json!({ "type": "drovx/compactConversation", "instructions": "Keep the API notes" }));
    c.until("running", |e| kind(e) == "drovx/compactions");
    let running = compactions(c.chat());
    assert_eq!((running[0]["state"].as_str(), running[0]["turns"].as_i64()), (Some("running"), Some(1)), "after the first turn: {running:?}");
    // No new turn while it runs.
    c.prompt("t2", "meanwhile");
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("compacting"));
    let echo = c.until("done", |e| e.origin.as_ref().is_some_and(|o| o.client_seq == 2));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    let done = &compactions(c.chat())[0];
    assert_eq!(done["state"], "done");
    assert_eq!((done["tokensBefore"].as_i64(), done["tokensAfter"].as_i64()), (Some(150000), Some(32000)));
    assert_eq!(done["summary"], "Summary. Instructions: Keep the API notes");
    let sent = agent_commands(&h).into_iter().find(|c| c["type"] == "compact").expect("compact");
    assert_eq!(sent["customInstructions"], "Keep the API notes");
}

#[test]
fn a_failed_compaction_says_why() {
    let (_h, mut c) = run(json!({ "reply": REPLY, "compactError": "No API key for anthropic" }), "compact-fail");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let refused = converse(&mut c, 2, json!({ "type": "drovx/compactConversation" }));
    assert!(refused.rejection_reason.as_deref().unwrap().contains("Log in to Pi"));
    assert!(agent_report(&c)["login"].is_object());
    assert!(agent_report(&c)["login"]["provider"].is_null(), "a compaction can be routed independently");
    let failed = &compactions(c.chat())[0];
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["error"], refused.rejection_reason.unwrap());
}

/// A row of the tree: (text, depth, on the branch the conversation is on, the last there).
type Row = (String, u64, bool, bool);

/// What `drovx/conversationTree` answers, and the entry IDs by text.
fn tree(c: &mut Client) -> (Vec<Row>, BTreeMap<String, String>) {
    let r = c.request("drovx/conversationTree", json!({}));
    let items = r["items"].as_array().unwrap();
    let rows = items.iter().map(|i| (i["text"].as_str().unwrap().to_owned(), i["depth"].as_u64().unwrap(), i["onPath"] == true, i["here"] == true)).collect();
    let ids = items.iter().map(|i| (i["text"].as_str().unwrap().to_owned(), i["entryId"].as_str().unwrap().to_owned())).collect();
    (rows, ids)
}

/// The next conversation change.
fn changed(c: &mut Client) -> Value {
    let changed = c.until("the change", |e| kind(e) == "drovx/conversationChanged");
    serde_json::to_value(&changed.action).unwrap()
}

fn messages(c: &Client) -> Vec<String> {
    c.chat().turns.iter().map(|t| t.message.text.clone()).collect()
}

#[test]
fn the_tree_lists_leos_messages_on_every_branch_and_goes_back_to_one() {
    let (h, mut c) = run(json!({ "reply": ["Sure."] }), "tree");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    c.prompt("t2", "second");
    c.until("second turn end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == "t2"));
    let row = |t: &str, d, on, here| (t.to_owned(), d, on, here);
    let (rows, ids) = tree(&mut c);
    assert_eq!(rows, [row("go", 0, true, false), row("second", 0, true, true)]);

    // Back to just before "second": its text comes back, the chat shows the turns before it.
    let echo = converse(&mut c, 3, json!({ "type": "drovx/treeConversation", "entryId": ids["second"] }));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    let change = changed(&mut c);
    assert_eq!((change["reason"].as_str(), change["text"].as_str()), (Some("tree"), Some("second")));
    c.wait("the turns before it", |c| messages(c) == ["go"]);
    let jump = agent_prompts(&h).into_iter().find(|(m, _)| m.starts_with("/drovx-tree ")).expect("the bridge's command").0;
    assert_eq!(serde_json::from_str::<Value>(&jump["/drovx-tree ".len()..]).unwrap(), json!({ "entryId": ids["second"], "summarize": false }));

    // A new branch: both show, the one the conversation is on last.
    c.prompt("t4", "other");
    c.until("turn end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == "t4"));
    let (rows, ids) = tree(&mut c);
    assert_eq!(rows, [row("go", 0, true, false), row("second", 1, false, false), row("other", 1, true, true)]);

    // Back to "second"'s branch, with a summary of the one left.
    let echo = converse(&mut c, 5, json!({ "type": "drovx/treeConversation", "entryId": ids["second"], "summarize": true, "instructions": " keep the plan " }));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    changed(&mut c);
    c.wait("the turns before it", |c| messages(c) == ["go"] && !compactions(c.chat()).is_empty());
    let summaries = compactions(c.chat());
    assert_eq!((summaries[0]["kind"].as_str(), summaries[0]["summary"].as_str()), (Some("branch"), Some("Branch summary. Instructions: keep the plan")), "{summaries:?}");
    assert_eq!(summaries[0]["turns"], 1, "after the turns before it");
}

#[test]
fn going_back_in_the_tree_is_refused_with_why() {
    let (h, mut c) = run(json!({ "reply": ["Sure."], "noBridge": true }), "tree-refused");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let (_, ids) = tree(&mut c);
    let refused = converse(&mut c, 2, json!({ "type": "drovx/treeConversation", "entryId": ids["go"] }));
    assert!(refused.rejection_reason.unwrap().contains("extension for Pi did not load"));
    assert!(!agent_prompts(&h).iter().any(|(m, _)| m.starts_with("/drovx-tree")), "never sent to a Pi that would hand it to the model");

    let (_h, mut c) = run(json!({ "reply": ["Sure."], "treeError": "No model available for summarization" }), "tree-error");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let (_, ids) = tree(&mut c);
    let refused = converse(&mut c, 2, json!({ "type": "drovx/treeConversation", "entryId": ids["go"], "summarize": true }));
    assert_eq!(refused.rejection_reason.as_deref(), Some("No model available for summarization"));
    assert_eq!(messages(&c), ["go"], "the chat stays as it was");
    c.prompt("t3", "still here");
    c.until("turn end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == "t3"));

    // No turn starts while the agent goes back.
    let (_h, mut c) = run(json!({ "reply": ["Sure."], "treeDelay": 0.3 }), "tree-busy");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let (_, ids) = tree(&mut c);
    c.dispatch(2, json!({ "type": "drovx/treeConversation", "entryId": ids["go"] }));
    c.prompt("t3", "meanwhile");
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("changing conversations"));
    let echo = c.until("done", |e| e.origin.as_ref().is_some_and(|o| o.client_seq == 2));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
}

/// The `/` completions' labels for `text`.
fn completions(c: &mut Client, text: &str) -> Vec<String> {
    let chat = c.chat_uri.clone();
    let r = c.request("completions", json!({ "channel": chat, "kind": "userMessage", "text": text, "offset": text.len() }));
    r["items"].as_array().unwrap().iter().map(|i| i["attachment"]["label"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn reload_refreshes_the_agents_commands_in_the_same_conversation() {
    let skill = |name: &str| json!({ "name": format!("skill:{name}"), "description": name, "source": "skill" });
    let script = json!({ "reply": ["Sure."], "commands": [skill("tdd"), skill("old")], "reloadCommands": [skill("tdd"), skill("fresh")] });
    let (h, mut c) = run(script, "reload");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(completions(&mut c, "/skill:"), ["/skill:tdd", "/skill:old"]);
    let before = agent_commands(&h).len();

    let echo = converse(&mut c, 2, json!({ "type": "drovx/reloadAgent" }));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    assert_eq!(agent_prompts(&h).iter().filter(|(m, _)| m == "/drovx-reload").count(), 1, "the bridge's command");
    // New commands show at once, removed ones go; the conversation stays as it was.
    assert_eq!(completions(&mut c, "/skill:"), ["/skill:tdd", "/skill:fresh"]);
    assert!(!completions(&mut c, "/").iter().any(|l| l == "/drovx-reload"), "the bridge's command is the host's own");
    assert_eq!(messages(&c), ["go"], "no turn for the reload");
    assert!(!c.seen.iter().any(|e| kind(e) == "drovx/conversationChanged"), "same conversation");
    let after: Vec<String> = agent_commands(&h)[before..].iter().map(|c| c["type"].as_str().unwrap_or("").to_owned()).collect();
    assert!(after.iter().any(|t| t == "get_available_models") && after.iter().any(|t| t == "get_state"), "models, model and level asked again: {after:?}");

    // The bridge works on: /tree, then a turn.
    let (_, ids) = tree(&mut c);
    let echo = converse(&mut c, 3, json!({ "type": "drovx/treeConversation", "entryId": ids["go"] }));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
    changed(&mut c);
    c.prompt("t4", "again");
    c.until("turn end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == "t4"));
}

#[test]
fn a_reload_that_fails_or_cannot_run_is_refused_with_why() {
    let (_h, mut c) = run(json!({ "reply": ["Sure."], "reloadError": "Wait for compaction to finish before reloading." }), "reload-error");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let refused = converse(&mut c, 2, json!({ "type": "drovx/reloadAgent" }));
    assert_eq!(refused.rejection_reason.as_deref(), Some("The agent could not reload: Wait for compaction to finish before reloading."));
    c.prompt("t3", "still here");
    c.until("turn end", |e| matches!(&e.action, StateAction::ChatTurnComplete(a) if a.turn_id == "t3"));

    let (_h, mut c) = run(json!({ "reply": ["Sure."], "reloadSilent": true }), "reload-silent");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let refused = converse(&mut c, 2, json!({ "type": "drovx/reloadAgent" }));
    assert!(refused.rejection_reason.unwrap().contains("did not say it reloaded"));

    let (h, mut c) = run(json!({ "reply": ["Sure."], "noBridge": true }), "reload-no-bridge");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let refused = converse(&mut c, 2, json!({ "type": "drovx/reloadAgent" }));
    assert!(refused.rejection_reason.unwrap().contains("extension for Pi did not load"));
    assert!(!agent_prompts(&h).iter().any(|(m, _)| m == "/drovx-reload"), "never sent to a Pi that would hand it to the model");

    // Not while the agent works, and no turn starts while it reloads.
    let (h, mut c) = run(json!({ "reply": ["a", "b", "c", "d"], "delay": 0.3, "reloadDelay": 0.3 }), "reload-busy");
    c.until("first delta", |e| kind(e) == "chat/delta");
    let refused = converse(&mut c, 2, json!({ "type": "drovx/reloadAgent" }));
    assert!(refused.rejection_reason.unwrap().contains("The agent is working"));
    assert!(!agent_prompts(&h).iter().any(|(m, _)| m == "/drovx-reload"));
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    c.dispatch(3, json!({ "type": "drovx/reloadAgent" }));
    c.prompt("t4", "meanwhile");
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("reloading"));
    let echo = c.until("done", |e| e.origin.as_ref().is_some_and(|o| o.client_seq == 3));
    assert!(echo.rejection_reason.is_none(), "{echo:?}");
}

#[test]
fn conversation_actions_are_refused_while_the_agent_works() {
    let (h, mut c) = with_conversations(json!({ "reply": ["a", "b", "c", "d", "e", "f"], "delay": 0.3 }), "busy");
    c.prompt("t1", "go");
    c.until("first delta", |e| kind(e) == "chat/delta");
    for (seq, action) in [
        (2, json!({ "type": "drovx/newConversation" })),
        (3, json!({ "type": "drovx/resumeConversation", "conversation": OLDER })),
        (4, json!({ "type": "drovx/forkConversation", "turnId": "t1" })),
        (5, json!({ "type": "drovx/compactConversation" })),
        (6, json!({ "type": "drovx/treeConversation", "entryId": "e1" })),
    ] {
        let refused = converse(&mut c, seq, action.clone());
        assert!(refused.rejection_reason.as_deref().unwrap_or("").contains("The agent is working"), "{action}: {refused:?}");
    }
    let commands: Vec<Value> = agent_commands(&h);
    assert!(!commands.iter().any(|c| ["new_session", "switch_session", "fork", "compact"].contains(&c["type"].as_str().unwrap_or(""))), "{commands:?}");
}

#[test]
fn a_switch_an_extension_cancels_is_refused() {
    let (_h, mut c) = with_conversations(json!({ "cancelSwitch": true }), "cancelled");
    let refused = converse(&mut c, 2, json!({ "type": "drovx/newConversation" }));
    assert!(refused.rejection_reason.unwrap().contains("cancelled"));
}

#[test]
fn slash_lists_drovxs_conversation_commands() {
    let h = host(json!({}), None, &[]);
    let mut c = Client::connect(&h.socket, "builtins");
    c.open();
    let chat = c.chat_uri.clone();
    let items = c.request("completions", json!({ "channel": chat, "kind": "userMessage", "text": "/", "offset": 1 }))["items"].as_array().unwrap().clone();
    let drovx: Vec<&str> = items.iter().filter(|i| i["attachment"]["_meta"]["drovx/source"] == "drovx").map(|i| i["attachment"]["label"].as_str().unwrap()).collect();
    assert_eq!(drovx, ["/new", "/resume", "/fork", "/compact", "/tree", "/model", "/reload"]);
    assert!(items.iter().all(|i| !i["attachment"]["_meta"]["drovx/description"].as_str().unwrap_or("").is_empty()), "each says what it does");
    assert!(!items.iter().any(|i| i["attachment"]["label"] == "/drovx-tree"), "drovx's bridge command is the host's own");
    // A drovx too old to run /tree itself sends it as a message: it never reaches the agent.
    c.prompt("t1", "/tree");
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("update drovx"));
    assert!(agent_prompts(&h).is_empty());
}

#[test]
fn a_conversation_started_with_a_skill_is_listed_by_its_prompt_and_skill() {
    let h = host(json!({ "sessionDir": "{cwd}/sessions" }), None, &[]);
    let skill = "<skill name=\"implement\" location=\"/home/leo/.agents/skills/implement/SKILL.md\">\nImplement the work.\n\nCommit your work.\n</skill>\n\n";
    let prompt = "https://github.com/lbise/drovx/issues/8 and\nalso   the settings panel";
    session_file(&h.dir.join("sessions"), OLDER, &h.dir, "2026-12-01T09:00:00.000Z", &[
        json!({ "type": "message", "message": { "role": "user", "content": [{ "type": "text", "text": format!("{skill}{prompt}") }], "timestamp": 1_796_115_600_000i64 } }),
    ]);
    session_file(&h.dir.join("sessions"), NEWER, &h.dir, "2026-12-05T09:00:00.000Z", &[
        json!({ "type": "message", "message": { "role": "user", "content": skill, "timestamp": 1_796_461_200_000i64 } }),
    ]);
    let mut c = Client::connect(&h.socket, "skill");
    c.open();
    let items = c.request("listSessions", json!({ "channel": "ahp-root://" }))["items"].as_array().unwrap().clone();
    let shown: Vec<(&str, &str, &str)> = items.iter().map(|s| (s["title"].as_str().unwrap(), s["_meta"]["drovx/skill"].as_str().unwrap_or(""), s["_meta"]["drovx/prompt"].as_str().unwrap_or(""))).collect();
    assert_eq!(shown, [
        ("/skill:implement", "implement", ""),
        ("https://github.com/lbise/drovx/issues/8 and also the settings panel", "implement", prompt),
    ], "the skill's text left out; the prompt whole, for the list to show more of it");
}

// ---- Pi's dialogs and ask_user as AHP input requests -------------------------------------------

/// One message running one tool that asks `dialogs` (the fake's), then the answer.
fn asking(tool: Value) -> Value {
    json!({ "messages": [{ "text": ["Let me ask."], "tools": [tool] }, { "text": ["Thanks."] }] })
}

/// Waits for the next input request; returns it (as its wire JSON).
fn requested(c: &mut Client) -> Value {
    let env = c.until("an input request", |e| kind(e) == "chat/inputRequested");
    serde_json::to_value(&env.action).unwrap()["request"].clone()
}

/// Answers request `id` (`response`: accept, decline, cancel) with `answers` (question ID ->
/// answer value), as the chat does.
fn complete(c: &mut Client, seq: i64, id: &str, response: &str, answers: Value) {
    let mut action = json!({ "type": "chat/inputCompleted", "requestId": id, "response": response });
    if let Some(a) = answers.as_object() {
        action["answers"] = a.iter().map(|(q, v)| (q.clone(), json!({ "state": "submitted", "value": v }))).collect::<serde_json::Map<_, _>>().into();
    }
    c.dispatch(seq, action);
}

/// The text of the tool call's result in the last turn: what the fake agent got.
fn tool_text(c: &Client, id: &str) -> Value {
    let chat = c.chat();
    let ToolCallState::Completed(t) = tool_call(chat, chat.turns.len() - 1, id) else { panic!("{id} completed") };
    serde_json::from_str(&texts(&t.content)).unwrap()
}

/// The input requests of turn `turn`, as wire JSON (with their `response`).
fn input_parts(chat: &ChatState, turn: usize) -> Vec<Value> {
    chat.turns[turn].response_parts.iter().filter_map(|p| if let ResponsePart::InputRequest(r) = p { Some(serde_json::to_value(r).unwrap()) } else { None }).collect()
}

#[test]
fn a_select_dialog_is_a_single_choice_question_answered_with_the_option_picked() {
    let h = host(asking(json!({ "id": "d1", "name": "guard", "dialogs": [{ "method": "select", "title": "Allow rm -rf build?", "options": ["Allow", "Block"] }] })), None, &[]);
    let mut c = Client::connect(&h.socket, "select");
    c.open();
    c.prompt("t1", "clean up");
    let r = requested(&mut c);
    assert_eq!(r["questions"].as_array().unwrap().len(), 1);
    let q = &r["questions"][0];
    assert_eq!(q["kind"], "single-select");
    assert_eq!(q["title"], "Allow rm -rf build?");
    let labels: Vec<&str> = q["options"].as_array().unwrap().iter().map(|o| o["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["Allow", "Block"]);
    assert_ne!(q["allowFreeformInput"], true, "a select takes one of its options only");
    let status = h.wait_states("needs you", |s| s.last().is_some_and(|s| s == "blocked"));
    assert_eq!(status.last().unwrap(), "blocked");
    assert_eq!(h.statuses().last().unwrap()["kind"], "question");
    assert_eq!(h.statuses().last().unwrap()["msg"], "Allow rm -rf build?");
    let block = &q["options"][1]["id"];
    complete(&mut c, 2, r["id"].as_str().unwrap(), "accept", json!({ q["id"].as_str().unwrap(): { "kind": "selected", "value": block } }));
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(tool_text(&c, "d1"), json!(["Block"]), "the agent got the option's text");
    let parts = input_parts(c.chat(), 0);
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0]["response"], "accept", "the answer stays in the conversation");
    assert_eq!(parts[0]["request"]["answers"][q["id"].as_str().unwrap()]["value"]["value"], *block);
    assert_eq!(h.states().last().map(String::as_str), Some("done"));
}

#[test]
fn confirm_input_and_editor_dialogs_are_yes_no_and_text_questions() {
    let dialogs = json!([
        { "method": "confirm", "title": "Clear the session?", "message": "All messages will be lost." },
        { "method": "input", "title": "Branch name", "placeholder": "feature/…" },
        { "method": "editor", "title": "Edit the commit message", "prefill": "fix: things\n" },
    ]);
    let h = host(asking(json!({ "id": "d1", "name": "guard", "dialogs": dialogs })), None, &[]);
    let mut c = Client::connect(&h.socket, "kinds");
    c.open();
    c.prompt("t1", "go");
    let r = requested(&mut c);
    let q = &r["questions"][0];
    assert_eq!((q["kind"].as_str(), q["title"].as_str(), q["message"].as_str()), (Some("boolean"), Some("Clear the session?"), Some("All messages will be lost.")));
    complete(&mut c, 2, r["id"].as_str().unwrap(), "accept", json!({ q["id"].as_str().unwrap(): { "kind": "boolean", "value": true } }));
    let r = requested(&mut c);
    let q = &r["questions"][0];
    assert_eq!((q["kind"].as_str(), q["title"].as_str()), (Some("text"), Some("Branch name")));
    complete(&mut c, 3, r["id"].as_str().unwrap(), "accept", json!({ q["id"].as_str().unwrap(): { "kind": "text", "value": "fix/parser" } }));
    let r = requested(&mut c);
    let q = &r["questions"][0];
    assert_eq!((q["kind"].as_str(), q["defaultValue"].as_str()), (Some("text"), Some("fix: things\n")), "the editor's text to start from");
    complete(&mut c, 4, r["id"].as_str().unwrap(), "accept", json!({ q["id"].as_str().unwrap(): { "kind": "text", "value": "fix: the parser\n" } }));
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(tool_text(&c, "d1"), json!([true, "fix/parser", "fix: the parser\n"]));
    assert_eq!(input_parts(c.chat(), 0).len(), 3);
}

#[test]
fn a_dismissed_dialog_is_cancelled_for_the_agent() {
    let h = host(asking(json!({ "id": "d1", "name": "guard", "dialogs": [{ "method": "select", "title": "Pick", "options": ["A", "B"] }, { "method": "confirm", "title": "Sure?" }] })), None, &[]);
    let mut c = Client::connect(&h.socket, "dismiss");
    c.open();
    c.prompt("t1", "go");
    let r = requested(&mut c);
    complete(&mut c, 2, r["id"].as_str().unwrap(), "decline", Value::Null);
    let r = requested(&mut c);
    complete(&mut c, 3, r["id"].as_str().unwrap(), "decline", Value::Null);
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(tool_text(&c, "d1"), json!([null, false]), "a dismissed select is nothing, a dismissed confirm no");
    let responses: Vec<Value> = input_parts(c.chat(), 0).iter().map(|p| p["response"].clone()).collect();
    assert_eq!(responses, [json!("decline"), json!("decline")]);
}

#[test]
fn an_answer_to_no_open_question_or_without_a_valid_choice_is_refused() {
    let h = host(asking(json!({ "id": "d1", "name": "guard", "dialogs": [{ "method": "select", "title": "Pick", "options": ["A", "B"] }] })), None, &[]);
    let mut c = Client::connect(&h.socket, "refused");
    c.open();
    c.prompt("t1", "go");
    let r = requested(&mut c);
    let (id, q) = (r["id"].as_str().unwrap().to_owned(), r["questions"][0]["id"].as_str().unwrap().to_owned());
    complete(&mut c, 2, "nope", "accept", json!({}));
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("no open question"), "says why");
    complete(&mut c, 3, &id, "accept", json!({ &q: { "kind": "selected", "value": "7" } }));
    let refused = c.until("refusal", |e| e.rejection_reason.is_some() && e.origin.as_ref().is_some_and(|o| o.client_seq == 3));
    assert!(refused.rejection_reason.unwrap().contains("option"), "says why");
    complete(&mut c, 4, &id, "accept", json!({ &q: { "kind": "selected", "value": r["questions"][0]["options"][0]["id"] } }));
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(tool_text(&c, "d1"), json!(["A"]), "the question stayed open for a good answer");
}

#[test]
fn a_dialog_the_agent_stopped_waiting_for_is_withdrawn() {
    let h = host(asking(json!({ "id": "d1", "name": "guard", "dialogs": [{ "method": "confirm", "title": "Go on?", "timeout": 300 }] })), None, &[]);
    let mut c = Client::connect(&h.socket, "timeout");
    c.open();
    c.prompt("t1", "go");
    let r = requested(&mut c);
    let done = c.until("withdrawn", |e| kind(e) == "chat/inputCompleted");
    assert!(done.origin.is_none(), "the host closed it");
    assert_eq!(serde_json::to_value(&done.action).unwrap()["response"], "cancel");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    complete(&mut c, 2, r["id"].as_str().unwrap(), "accept", json!({}));
    assert!(c.until("refusal", |e| e.rejection_reason.is_some()).rejection_reason.unwrap().contains("no open question"));
}

#[test]
fn a_cancel_while_a_question_is_open_withdraws_it_and_ends_the_turn() {
    let h = host(asking(json!({ "id": "d1", "name": "guard", "dialogs": [{ "method": "editor", "title": "Edit" }] })), None, &[]);
    let mut c = Client::connect(&h.socket, "cancel");
    c.open();
    c.prompt("t1", "go");
    requested(&mut c);
    c.dispatch(2, json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 0 }));
    c.until("cancel", |e| kind(e) == "chat/turnCancelled");
    let parts = input_parts(c.chat(), 0);
    assert_eq!(parts[0]["response"], "cancel", "the question went with the turn");
    let end = Instant::now() + Duration::from_secs(5);
    while !agent_commands(&h).iter().any(|c| c["type"] == "extension_ui_response" && c["cancelled"] == true) {
        assert!(Instant::now() < end, "the agent was never told: an editor dialog waits until answered");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// ask_user's arguments: a single choice with context, descriptions and a recommendation, and a
/// multiple choice.
fn two_questions() -> Value {
    json!({ "questions": [
        { "question": "Which database?", "context": "We need **transactions**.\n\n- Postgres runs here already",
          "options": [{ "label": "Postgres", "description": "The one we run", "recommended": true }, { "label": "SQLite", "description": "A file" }] },
        { "question": "Which checks?", "multi": true, "options": [{ "label": "Lint" }, { "label": "Tests" }, { "label": "Types" }] },
    ] })
}

#[test]
fn an_ask_user_call_is_one_input_request_with_every_question() {
    let h = host(asking(json!({ "id": "a1", "name": "ask_user", "args": two_questions() })), None, &[]);
    let mut c = Client::connect(&h.socket, "ask");
    c.open();
    c.prompt("t1", "set it up");
    let r = requested(&mut c);
    let qs = r["questions"].as_array().unwrap();
    assert_eq!(qs.len(), 2, "every question at once: {r}");
    assert_eq!((qs[0]["kind"].as_str(), qs[0]["title"].as_str()), (Some("single-select"), Some("Which database?")));
    assert_eq!(qs[0]["message"], "We need **transactions**.\n\n- Postgres runs here already", "the context, as Markdown");
    assert_eq!(qs[0]["options"][0]["label"], "Postgres");
    assert_eq!(qs[0]["options"][0]["description"], "The one we run");
    assert_eq!(qs[0]["options"][0]["recommended"], true);
    assert_eq!(qs[0]["allowFreeformInput"], true, "words of Leo's own");
    assert_eq!(qs[1]["kind"], "multi-select");
    assert_eq!(qs[1]["allowFreeformInput"], true);
    let (sqlite, lint, types) = (&qs[0]["options"][1]["id"], &qs[1]["options"][0]["id"], &qs[1]["options"][2]["id"]);
    let answers = json!({
        qs[0]["id"].as_str().unwrap(): { "kind": "selected", "value": sqlite, "freeformValues": ["for the tests only"] },
        qs[1]["id"].as_str().unwrap(): { "kind": "selected-many", "value": [types, lint] },
    });
    complete(&mut c, 2, r["id"].as_str().unwrap(), "accept", answers);
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(tool_text(&c, "a1"), json!([{ "selected": ["SQLite"], "text": "for the tests only" }, { "selected": ["Lint", "Types"], "text": "" }]));
    let asked = c.seen.iter().filter(|e| kind(e) == "chat/inputRequested").count();
    assert_eq!(asked, 1, "the extension's own dialogs are answered for Leo, not shown");
    let parts = input_parts(c.chat(), 0);
    assert_eq!(parts[0]["response"], "accept");
}

#[test]
fn an_ask_user_answer_in_words_alone_and_a_dismissed_ask() {
    let one = json!({ "questions": [{ "question": "Name?", "options": [{ "label": "drovx" }, { "label": "rex" }] }] });
    let h = host(json!({ "messages": [
        { "tools": [{ "id": "a1", "name": "ask_user", "args": one }] },
        { "tools": [{ "id": "a2", "name": "ask_user", "args": two_questions() }] },
        { "text": ["Done."] },
    ] }), None, &[]);
    let mut c = Client::connect(&h.socket, "words");
    c.open();
    c.prompt("t1", "go");
    let r = requested(&mut c);
    let q = r["questions"][0]["id"].as_str().unwrap();
    complete(&mut c, 2, r["id"].as_str().unwrap(), "accept", json!({ q: { "kind": "selected", "value": "", "freeformValues": ["shard"] } }));
    let r = requested(&mut c);
    complete(&mut c, 3, r["id"].as_str().unwrap(), "decline", Value::Null);
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let chat = c.chat();
    let result = |id: &str| {
        let ToolCallState::Completed(t) = tool_call(chat, 0, id) else { panic!("{id} completed") };
        serde_json::from_str::<Value>(&texts(&t.content)).unwrap()
    };
    assert_eq!(result("a1"), json!([{ "selected": [], "text": "shard" }]), "words alone answer");
    assert_eq!(result("a2"), Value::Null, "dismissed");
    let responses: Vec<Value> = input_parts(chat, 0).iter().map(|p| p["response"].clone()).collect();
    assert_eq!(responses, [json!("accept"), json!("decline")]);
}

#[test]
fn a_single_choice_left_unanswered_is_refused() {
    let h = host(asking(json!({ "id": "a1", "name": "ask_user", "args": two_questions() })), None, &[]);
    let mut c = Client::connect(&h.socket, "unanswered");
    c.open();
    c.prompt("t1", "go");
    let r = requested(&mut c);
    let multi = r["questions"][1]["id"].as_str().unwrap();
    complete(&mut c, 2, r["id"].as_str().unwrap(), "accept", json!({ multi: { "kind": "selected-many", "value": [] } }));
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("Which database?"), "names the question");
}

#[test]
fn a_resumed_conversation_shows_its_answered_and_dismissed_asks() {
    let args = two_questions();
    let history = json!([
        { "role": "user", "content": "set it up", "timestamp": 1_000 },
        { "role": "assistant", "stopReason": "toolUse", "timestamp": 2_000, "content": [
            { "type": "toolCall", "id": "a1", "name": "ask_user", "arguments": args },
            { "type": "toolCall", "id": "a2", "name": "ask_user", "arguments": args } ] },
        { "role": "toolResult", "toolCallId": "a1", "toolName": "ask_user", "isError": false, "timestamp": 3_000,
          "content": [{ "type": "text", "text": "The user chose…" }],
          "details": { "answers": [{ "selected": ["Postgres"], "text": "" }, { "selected": ["Lint", "Tests"], "text": "and fast" }] } },
        { "role": "toolResult", "toolCallId": "a2", "toolName": "ask_user", "isError": false, "timestamp": 3_500,
          "content": [{ "type": "text", "text": "The user dismissed the question without answering." }], "details": { "answers": null } },
        { "role": "assistant", "stopReason": "stop", "timestamp": 4_000, "content": [{ "type": "text", "text": "Done." }] },
    ]);
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-asked", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let h = host_in(&dir, json!({ "history": history }), None, &["--session", SESSION], &[]);
    let mut c = Client::connect(&h.socket, "asked");
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        c.open();
        if c.chat().turns.len() == 1 {
            break;
        }
        assert!(Instant::now() < end, "the earlier turns never loaded");
        c = Client::connect(&h.socket, "asked");
    }
    let parts = input_parts(c.chat(), 0);
    assert_eq!(parts.len(), 2, "{parts:?}");
    assert_eq!(parts[0]["response"], "accept");
    let answers = &parts[0]["request"]["answers"];
    let q0 = parts[0]["request"]["questions"][0]["id"].as_str().unwrap();
    let q1 = parts[0]["request"]["questions"][1]["id"].as_str().unwrap();
    assert_eq!(answers[q0]["value"]["value"], parts[0]["request"]["questions"][0]["options"][0]["id"]);
    assert_eq!(answers[q1]["value"]["value"].as_array().unwrap().len(), 2);
    assert_eq!(answers[q1]["value"]["freeformValues"], json!(["and fast"]));
    assert_eq!(parts[1]["response"], "decline");
    drop(c);
    drop(h);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dialog_is_cancelled_while_only_a_drovx_that_cannot_answer_it_is_connected() {
    let h = host(asking(json!({ "id": "d1", "name": "guard", "dialogs": [{ "method": "select", "title": "Pick", "options": ["A", "B"] }] })), None, &[]);
    let mut c = Client::connect(&h.socket, "old");
    c.old = true;
    c.open();
    c.prompt("t1", "go");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(tool_text(&c, "d1"), json!([null]), "cancelled, as before drovx answered questions");
    assert!(input_parts(c.chat(), 0).is_empty(), "no question it could not answer");
}

// ---- The host's version, and the agent missing, too old or gone ---------------------------------

#[test]
fn initialize_names_the_host_its_version_and_drovxs_protocol() {
    let h = host(json!({}), None, &[]);
    let mut c = Client::connect(&h.socket, "handshake");
    c.open();
    assert_eq!(c.init["serverInfo"]["name"], "drovx-agent-host");
    assert_eq!(c.init["serverInfo"]["version"], env!("CARGO_PKG_VERSION"), "the host's own version");
    assert_eq!(c.init["_meta"]["drovx/protocol"], 1, "what drovx checks it can speak with this host");
    let mut old = Client::connect(&h.socket, "handshake-old");
    let id = old.next;
    old.send(json!({ "jsonrpc": "2.0", "id": id, "method": "initialize", "params": { "protocolVersions": ["0.9.0"], "clientId": "old" } }));
    let reply = old.read();
    assert_eq!(reply["error"]["code"], -32005, "an AHP version the host does not speak is refused: {reply}");
}

/// The default command with a fixture PATH. If Pi is already there, the shell must not run.
fn host_with_pi(dir: &Path, script: Value, version: Option<&str>) -> Host {
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(dir.join("script.json"), script.to_string()).unwrap();
    if let Some(version) = version {
        install_pi(dir, version);
    }
    let shell = login_shell(dir, r#": > "$HOME/probed""#);
    // The host starts outside --cwd. Both the version check and RPC launch resolve bin there.
    launch(dir.to_path_buf(), true, &[], &[("HOME", dir.to_str().unwrap()), ("PATH", "bin"), ("SHELL", shell.to_str().unwrap())])
}

/// An interactive greeting before the marked PATH, as in a real shell.
fn login_shell(dir: &Path, hook: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let shell = dir.join("shell");
    let body = format!("#!/bin/sh\n{hook}\necho hello\nPATH=\"$HOME/bin:$PATH\"\neval \"$4\"\n");
    std::fs::write(&shell, body).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    shell
}

/// Puts the fake agent as Pi `version` in `dir/bin`, playing `dir/script.json`.
fn install_pi(dir: &Path, version: &str) {
    use std::os::unix::fs::PermissionsExt;
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_pi.py");
    let pi = dir.join("bin/pi");
    let body = format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo {version}; exit 0; fi\nexec /usr/bin/python3 {} {} \"$@\"\n", fake.display(), dir.join("script.json").display());
    std::fs::write(&pi, body).unwrap();
    std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The host's report on its agent, as the chat's `_meta` has it.
fn agent_report(c: &Client) -> Value {
    c.chat().meta.as_ref().unwrap()["drovx/agent"].clone()
}

/// Opens a client once the host's report on its agent satisfies `done`.
fn open_when(h: &Host, client: &str, done: impl Fn(&Value) -> bool) -> Client {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let mut c = Client::connect(&h.socket, client);
        c.open();
        if done(&agent_report(&c)) {
            return c;
        }
        assert!(Instant::now() < end, "the agent is still {}", agent_report(&c));
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn sign_in(dir: &Path, login: &Value, remote: bool, prompted_provider: &str) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_drovx-agent-host"));
    command.args(["--login", "block:test-block", login["id"].as_str().unwrap()]);
    if remote {
        command.arg("--no-browser");
    }
    let mut child = command
        .env("XDG_STATE_HOME", dir)
        .env("HOME", dir)
        .env("PATH", "bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{prompted_provider}").unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn pi_login_before_rpc_preserves_the_stopped_state_and_resume_target() {
    for resume in [false, true] {
        let dir = temp(if resume { "resume-auth" } else { "startup-auth" });
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        install_pi(&dir, "1.11.0");
        let script = json!({"exitWithoutLogin":true, "history":[{"role":"user","content":"earlier"},{"role":"assistant","content":[],"stopReason":"stop"}]});
        std::fs::write(dir.join("script.json"), script.to_string()).unwrap();
        let args = if resume { vec!["--session".into(), OLDER.into()] } else { vec![] };
        let h = launch(dir.clone(), true, &args, &[("HOME", dir.to_str().unwrap()), ("PATH", "bin")]);
        let mut c = open_when(&h, "startup", |a| a["state"] == "exited" || a["login"].is_object());
        let mut legacy = agent_report(&c);
        let login = legacy["login"].take();
        assert_eq!(legacy["state"], "exited", "Start again must still be available on an older client");
        assert!(legacy["message"].as_str().unwrap().contains("Log in"), "{legacy}");
        h.wait_auth();
        std::fs::create_dir(dir.join("drovx")).unwrap();
        std::os::unix::fs::symlink(dir.join("agents"), dir.join("drovx/agents")).unwrap();
        assert!(sign_in(&dir, &login, false, "anthropic").status.success());
        c.wait("restarted", |c| agent_report(c)["state"] == "running");
        if resume {
            c.wait("earlier history", |c| messages(c) == ["earlier"]);
            assert!(agent_seen(&h)["argv"].as_array().unwrap().ends_with(&[json!("--session"), json!(OLDER)]));
        }
        c.prompt("next", "continue");
        c.until("answer", |e| kind(e) == "chat/turnComplete");
    }
}

#[test]
fn pi_login_offer_survives_an_exit_without_hiding_it_from_older_clients() {
    let h = host(json!({"loggedOut":true, "crashOn":1}), None, &[]);
    let mut c = open_when(&h, "stop-during-login", |a| a["login"].is_object());
    let offer = agent_report(&c)["login"].clone();
    c.prompt("first", "try again");
    c.wait("agent exit", |c| agent_report(c)["state"] == "exited");
    assert_eq!(agent_report(&c)["login"], offer);
    h.wait_auth();
}

#[test]
fn pi_login_after_a_tree_summary_failure_redacts_live_and_replayed_errors() {
    for (error, login) in [
        (r#"Branch summarization failed: Unknown: 401: {"message":"fake-private"}"#, true),
        (r#"Branch summarization failed: {"error":{"message":"fake-private","code":401,"status":"Unauthorized"}}"#, true),
        ("Branch summarization failed: OpenAI API error (401): fake-private", true),
        ("Branch summarization failed: OAuth refresh failed for anthropic: invalid_grant: fake-private", true),
        ("Branch summarization failed: unexpected response: fake-private", false),
    ] {
        let (h, mut c) = run(json!({"models":[{"provider":"router","id":"auto","levels":["off"]}],"treeError":error}), "tree-login");
        c.until("turn end", |e| kind(e) == "chat/turnComplete");
        let (_, ids) = tree(&mut c);
        let mut back = Client::connect(&h.socket, "replay-login");
        back.open();
        let refused = converse(&mut c, 2, json!({ "type":"drovx/treeConversation", "entryId":ids["go"], "summarize":true }));
        assert_eq!(refused.rejection_reason.unwrap().contains("Log in"), login);
        assert_eq!(back.reconnect(&h.socket), "replay");
        assert!(back.seen.iter().any(|e| e.rejection_reason.is_some()));
        for client in [&c, &back] {
            assert_eq!(agent_report(client)["login"].is_object(), login);
            assert!(agent_report(client)["login"]["provider"].is_null(), "no physical model metadata on a summary");
            assert!(!format!("{:?}", client.seen).contains("fake-private"));
        }
        assert!(!h.terminal().contains("fake-private"));
    }
}

#[test]
fn pi_login_needed_during_post_answer_compaction_survives_settlement() {
    let script = json!({
        "models":[{"provider":"router","id":"auto","levels":["off"]}],
        "autoCompactError":"Auto-compaction failed: OAuth refresh failed for anthropic: invalid_grant: fake-private"
    });
    let (h, mut c) = run(script, "compact-login");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let mut snapshot = Client::connect(&h.socket, "compact-snapshot");
    snapshot.open();
    assert_eq!(agent_report(&snapshot)["message"], "Log in to Pi to continue.");
    assert!(agent_report(&snapshot)["login"]["provider"].is_null());
    assert!(!format!("{:?}", snapshot.chat()).contains("fake-private"));
    assert!(!h.terminal().contains("fake-private"));
    assert_eq!(h.wait_auth()["msg"], "Log in to Pi to continue.");
}

#[test]
fn pi_login_redacts_provider_and_refresh_401s_before_logging_and_replay() {
    for (provider, error) in [
        ("amazon-bedrock", r#"Unknown: 401: {"message":"fake-private"}"#),
        ("google-ai-ultra", "OAuth refresh failed for google-ai-ultra: Google token refresh failed: 401"),
        ("google", r#"{"error":{"message":"fake-private","code":401,"status":"Unauthorized"}}"#),
        ("radius", "OAuth refresh failed for radius: Radius OAuth token request failed: 401"),
        ("openai", "OAuth refresh failed for openai: OpenAI OAuth token request failed (401): Unauthorized: fake-private"),
        ("openai", "OpenAI API error (401): fake-private"),
        ("openai", "401: fake-private"),
        ("openai", "401 Unauthorized: fake-private"),
    ] {
        let h = host(json!({"messageProvider":provider, "error":error}), None, &[]);
        let mut c = Client::connect(&h.socket, "direct");
        c.open();
        let mut back = Client::connect(&h.socket, "replay");
        back.open();
        c.prompt("turn", "go");
        c.until("error", |e| kind(e) == "chat/error");
        assert_eq!(back.reconnect(&h.socket), "replay");
        for client in [&c, &back] {
            assert_eq!(agent_report(client)["login"]["provider"], provider);
            assert!(!format!("{:?}", client.chat()).contains("fake-private"));
            assert!(!format!("{:?}", client.seen).contains("fake-private"));
        }
        assert!(!h.terminal().contains("fake-private"));
    }
}

#[test]
fn pi_login_recovers_in_place_after_missing_or_expired_auth() {
    let revoked = r#"OAuth refresh failed for openai-codex: OpenAI Codex token refresh failed (401): {"error":{"code":"refresh_token_invalidated","detail":"fake-private"}}"#;
    let before_dispatch = json!({
        "models":[{"provider":"router","id":"auto","levels":["off"]}], "messageProvider":"router", "messageApi":"pi-virtual", "reply":REPLY,
        "error":"Virtual model router/auto routed to anthropic/claude-sonnet-4-5, which has no credentials."
    });
    let gateway = json!({
        "models":[{"provider":"radius:work","id":"chat","levels":["off"]}], "messageProvider":"radius:work", "reply":REPLY,
        "error":"OAuth refresh failed for radius:work: Radius OAuth token request failed: invalid_grant"
    });
    for (name, script, remote) in [
        ("missing", json!({"promptError":"No API key found for anthropic.\nUse /login. fake-private", "reply": REPLY}), false),
        ("expired", json!({"error":"OAuth refresh failed for anthropic: invalid_grant: fake-private", "reply": REPLY}), true),
        ("routed", json!({"messageProvider":"openai-codex", "reply": REPLY, "error": revoked}), true),
        ("spaced", json!({"messageProvider":"radius: work", "error":"OAuth refresh failed for radius: work: Radius OAuth token request failed: 401", "reply":REPLY}), true),
        ("period", json!({"promptError":"No API key found for radius..\n\nUse /login.", "reply":REPLY}), false),
        ("before-dispatch", before_dispatch, true),
        ("gateway", gateway, true),
        ("ambiguous", json!({"error":"Virtual model router/auto routed to --api-key/model, which has no credentials.", "reply":REPLY}), false),
        ("unconfigured", json!({"loggedOut":true, "reply": REPLY}), true),
    ] {
        let dir = temp(name);
        let h = host_with_pi(&dir, script, Some("1.11.0"));
        let mut c = open_when(&h, name, |a| a["state"] != "starting");
        std::fs::create_dir(dir.join("drovx")).unwrap();
        std::os::unix::fs::symlink(dir.join("agents"), dir.join("drovx/agents")).unwrap();
        if name != "unconfigured" {
            c.prompt("first", "keep my message");
            c.until("turn ended", |e| kind(e) == "chat/error");
        }
        if name == "unconfigured" {
            c.wait("login", |c| agent_report(c)["login"].is_object());
        }
        assert!(agent_report(&c)["login"].is_object(), "{name}");
        assert_eq!(agent_report(&c)["state"], "running");
        let login = agent_report(&c)["login"].clone();
        if name == "routed" {
            assert_eq!(login["provider"], "openai-codex");
        } else {
            assert!(login["provider"].is_null(), "{name}: ask rather than guessing from an error or selection");
        }
        assert!(h.wait_auth()["msg"].contains("Log in"));
        assert!(!h.terminal().contains("fake-private"));
        let snapshot = open_when(&h, "snapshot", |a| a["login"].is_object());
        assert_eq!(agent_report(&snapshot)["login"], login);
        if name == "ambiguous" {
            for invalid in ["--api-key", " --no-browser", "bad\toption"] {
                assert!(!sign_in(&dir, &login, remote, invalid).status.success());
                assert!(!dir.join("login.json").exists());
            }
        }
        let prompted_provider = match name {
            "gateway" => "radius:work",
            "spaced" => "radius: work",
            "period" => "radius.",
            _ => "anthropic",
        };
        let sign_in = || sign_in(&dir, &login, remote, prompted_provider);
        std::fs::write(dir.join("cancel-login"), "").unwrap();
        assert!(!sign_in().status.success());
        std::fs::remove_file(dir.join("cancel-login")).unwrap();
        let result = sign_in();
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("fake-terminal-only"));
        let argv: Value = serde_json::from_slice(&std::fs::read(dir.join("login.json")).unwrap()).unwrap();
        let provider = if name == "routed" { "openai-codex" } else { prompted_provider };
        assert_eq!(argv, if remote { json!(["auth", "login", provider, "--no-browser"]) } else { json!(["auth", "login", provider]) });
        c.wait("ready", |c| agent_report(c)["login"].is_null());
        assert!(!sign_in().status.success(), "stale login");
        h.wait_states("ready after login", |s| s.last().is_some_and(|s| s == "idle"));
        c.prompt("second", "continue");
        c.until("answer", |e| kind(e) == "chat/turnComplete");
        let turns = &c.chat().turns;
        if name != "unconfigured" {
            assert_eq!(turns.len(), 2);
            assert_eq!(turns[0].message.text, "keep my message");
        }
        assert_eq!(answer(c.chat(), turns.len() - 1), REPLY.concat());
        assert!(!format!("{:?}", c.seen).contains("fake-private"));
        assert!(!h.terminal().contains("fake-terminal-only"));
        assert!(!c.seen.iter().any(|e| kind(e) == "drovx/conversationChanged"));
    }
}

#[test]
fn pi_login_is_not_offered_for_a_transient_refresh_failure() {
    for error in [
        "OAuth refresh failed for anthropic: timeout: fake-private",
        "OAuth refresh failed for radius: Radius OAuth token request failed: 4010",
        "Unrecognized gateway: 4010: fake-private",
        "Unexpected provider failure: fake-private",
        r#"{"error":{"code":4010,"message":"timeout after 401 ms"}}"#,
    ] {
        let h = host(json!({"error":error}), None, &[]);
        let mut c = Client::connect(&h.socket, "offline");
        c.open();
        let mut back = Client::connect(&h.socket, "offline-replay");
        back.open();
        c.prompt("turn", "go");
        c.until("turn ended", |e| kind(e) == "chat/error");
        assert_eq!(back.reconnect(&h.socket), "replay");
        for client in [&c, &back] {
            assert_eq!(agent_report(client)["state"], "running");
            assert!(agent_report(client)["login"].is_null());
            assert!(!format!("{:?}{:?}", client.chat(), client.seen).contains("fake-private"));
        }
        h.wait_states("failure", |s| s.last().is_some_and(|s| s == "error"));
        assert!(!h.terminal().contains("fake-private"));
    }
}

#[test]
fn pi_not_installed_says_how_to_install_it() {
    let h = host_with_pi(&temp("no-pi"), json!({}), None);
    let c = open_when(&h, "no-pi", |a| a["state"] != "starting");
    let a = agent_report(&c);
    assert_eq!(a["state"], "failed");
    let why = a["message"].as_str().unwrap();
    assert!(why.contains("Pi is not installed"), "{why}");
    assert!(why.contains("pi.dev/install.sh"), "what to do: {why}");
}

/// Like a Rex pane: the host can open /dev/tty even when a child has null stdin.
fn pi_in_pty(dir: PathBuf, hook: &str) -> (Host, std::fs::File) {
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::CommandExt;
    use std::ptr::null_mut;

    std::fs::create_dir_all(dir.join("bin")).unwrap();
    install_pi(&dir, "1.9.1");
    std::fs::write(dir.join("script.json"), json!({ "reply": REPLY }).to_string()).unwrap();
    let shell = login_shell(&dir, hook);
    let (mut command, socket) = host_command(&dir);
    command.env("HOME", &dir).env("PATH", "service").env("SHELL", &shell);
    let (mut master, mut slave) = (-1, -1);
    // openpty gives us both descriptors; keep only the slave's stdio duplicates across exec.
    let master = unsafe {
        assert_eq!(libc::openpty(&mut master, &mut slave, null_mut(), null_mut(), null_mut()), 0);
        let master = File::from_raw_fd(master);
        let slave = File::from_raw_fd(slave);
        for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
            assert_eq!(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC), 0);
        }
        command.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave);
        command.pre_exec(|| {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
        master
    };
    let child = command.spawn().unwrap();
    (Host { child, dir, socket, terminal: Default::default(), owns_dir: true }, master)
}

#[test]
fn pi_only_on_the_login_shells_path_runs_without_prompting_in_the_pane() {
    let (mut h, master) = pi_in_pty(temp("pi-tty"), r#"
        if (exec 3<>/dev/tty) 2>/dev/null; then
            echo 'Fixture passphrase:' >/dev/tty
            read -r answer </dev/tty
        fi
    "#);
    h.terminal = capture(master);
    let mut c = open_when(&h, "pi-tty", |a| a["state"] != "starting");
    assert!(!h.terminal().contains("Fixture passphrase:"), "{}: {}", h.terminal(), agent_report(&c));
    assert_eq!(agent_report(&c)["state"], "running", "{}", agent_report(&c));
    c.prompt("t1", "hello");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(answer(c.chat(), 0), REPLY.concat());
}

#[test]
fn a_non_executable_pi_does_not_hide_the_login_shells_pi() {
    let dir = temp("pi-shadow");
    std::fs::create_dir_all(dir.join("service")).unwrap();
    std::fs::write(dir.join("service/pi"), "not a program").unwrap();
    let (h, _pty) = pi_in_pty(dir, "");
    let c = open_when(&h, "pi-shadow", |a| a["state"] != "starting");
    assert_eq!(agent_report(&c)["state"], "running", "{}", agent_report(&c));
}

#[test]
fn pi_shell_failure_is_not_a_missing_installation() {
    let (h, _pty) = pi_in_pty(temp("pi-failure"), "exit 17");
    let c = open_when(&h, "pi-failure", |a| a["state"] != "starting");
    let a = agent_report(&c);
    assert_eq!(a["state"], "failed");
    let why = a["message"].as_str().unwrap();
    assert!(why.contains("login shell") && why.contains("17") && !why.contains("not installed"), "{why}");
}

// A hook like timeout(1) may make a separate process group. The lock lives as long as the job.
const BLOCKING_HOOK: &str = r#"
    if [ ! -f "$HOME/recovered" ]; then
        /usr/bin/python3 -c 'import fcntl, os, sys, time
os.setpgrp()
f = open(sys.argv[1], "w")
fcntl.flock(f, fcntl.LOCK_EX)
f.write("ready")
f.flush()
time.sleep(20)' "$HOME/helper"
    fi
"#;

fn assert_helper_stopped(h: &Host) {
    let helper = std::fs::File::open(h.dir.join("helper")).unwrap();
    let end = Instant::now() + Duration::from_secs(1);
    while helper.try_lock().is_err() {
        assert!(Instant::now() < end, "the shell's helper is still running");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn closing_the_pty_during_pi_discovery_stops_the_helper() {
    let (mut h, master) = pi_in_pty(temp("pi-hangup"), BLOCKING_HOOK);
    let end = Instant::now() + Duration::from_secs(3);
    while std::fs::read_to_string(h.dir.join("helper")).as_deref().ok() != Some("ready") {
        assert!(Instant::now() < end, "the helper never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(master);
    let end = Instant::now() + Duration::from_secs(2);
    while h.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "the host ignored the hangup");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_helper_stopped(&h);
}

#[test]
fn pi_shell_timeout_cleans_up_helpers_and_start_again_retries_discovery() {
    let (h, _pty) = pi_in_pty(temp("pi-timeout"), BLOCKING_HOOK);
    let mut c = open_when(&h, "pi-timeout", |a| a["state"] != "starting");
    let a = agent_report(&c);
    assert_eq!(a["state"], "failed");
    let why = a["message"].as_str().unwrap();
    assert!(why.contains("login shell") && why.contains("timed out") && !why.contains("not installed"), "{why}");
    assert_helper_stopped(&h);
    std::fs::write(h.dir.join("recovered"), "").unwrap();
    c.dispatch(1, json!({ "type": "drovx/restartAgent" }));
    c.wait("the agent running", |c| agent_report(c)["state"] == "running");
    c.prompt("t1", "hello");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(answer(c.chat(), 0), REPLY.concat());
}

#[test]
fn once_pi_is_installed_start_again_runs_it() {
    let dir = temp("pi-later");
    let h = host_with_pi(&dir, json!({ "reply": REPLY }), None);
    let mut c = open_when(&h, "pi-later", |a| a["state"] == "failed");
    install_pi(&dir, "1.9.1");
    c.dispatch(1, json!({ "type": "drovx/restartAgent" }));
    c.wait("the agent running", |c| agent_report(c)["state"] == "running");
    c.prompt("t1", "hello");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(answer(c.chat(), 0), REPLY.concat());
}

#[test]
fn a_pi_older_than_the_host_supports_says_to_update_it_and_a_recent_one_runs() {
    let h = host_with_pi(&temp("old-pi"), json!({}), Some("1.0.4"));
    let mut c = open_when(&h, "old-pi", |a| a["state"] != "starting");
    let a = agent_report(&c);
    assert_eq!(a["state"], "failed");
    let why = a["message"].as_str().unwrap();
    assert!(why.contains("Pi 1.0.4 is older than 1.1.0"), "{why}");
    assert!(why.contains("pi update"), "what to do: {why}");
    assert!(!h.dir.join("agent.json").exists(), "the old Pi is not started");
    c.prompt("t1", "hello?");
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("older than"));

    let h = host_with_pi(&temp("new-pi"), json!({ "reply": REPLY }), Some("1.9.1"));
    let mut c = open_when(&h, "new-pi", |a| a["state"] != "starting");
    assert_eq!(agent_report(&c)["state"], "running");
    assert!(!h.dir.join("probed").exists(), "Pi was already on PATH");
    let argv = agent_seen(&h)["argv"].clone();
    assert_eq!(argv.as_array().unwrap()[1..3], [json!("--mode"), json!("rpc")], "Pi in RPC mode");
    assert_eq!(argv[3], "-e", "with drovx's bridge extension: {argv}");
    let bridge = std::fs::read_to_string(argv[4].as_str().unwrap()).unwrap();
    assert!(bridge.contains("registerCommand(\"drovx-tree\""), "{bridge}");
    c.prompt("t1", "hello");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(answer(c.chat(), 0), REPLY.concat());
}

#[test]
fn an_agent_that_crashes_says_why_and_starts_again_on_the_same_conversation() {
    let history = json!([
        { "role": "user", "content": "first", "timestamp": 1_000 },
        { "role": "assistant", "stopReason": "stop", "timestamp": 2_000, "content": [{ "type": "text", "text": "Hello world!" }] },
    ]);
    let h = host_in(&temp("crash"), json!({ "reply": REPLY, "sessionId": SESSION, "crashOn": 2, "history": history }), None, &[], &[("DROVX_DEFAULT_MODEL", r#"["vendor","model"]"#)]);
    assert_eq!(agent_seen(&h)["pin"], r#"["vendor","model"]"#);
    let mut c = Client::connect(&h.socket, "crash");
    c.open();
    assert_eq!(c.chat().meta.as_ref().unwrap()["drovx/conversation"]["cwd"], h.dir.display().to_string(), "the pane's folder");
    c.dispatch(1, json!({ "type": "drovx/restartAgent" }));
    let refused = c.until("refusal", |e| e.rejection_reason.is_some());
    assert!(refused.rejection_reason.unwrap().contains("running"), "nothing to start again while it runs");
    c.prompt("t1", "first");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    c.until("the saved conversation", |e| matches!(&e.action, StateAction::Unknown(a) if a["type"] == "drovx/conversation" && a["id"] == SESSION));

    c.prompt("t2", "second");
    c.wait("the agent's exit", |c| agent_report(c)["state"] == "exited");
    let why = agent_report(&c)["message"].as_str().unwrap().to_owned();
    assert!(why.contains("FATAL ERROR: JavaScript heap out of memory"), "its last word: {why}");
    assert_eq!(c.chat().turns.last().unwrap().state, TurnState::Error, "the turn it was on ends in error");

    c.dispatch(2, json!({ "type": "drovx/restartAgent" }));
    c.wait("the agent running again", |c| agent_report(c)["state"] == "running");
    c.wait("its saved turns", |c| c.chat().turns.len() == 1 && c.chat().active_turn.is_none());
    assert_eq!(answer(c.chat(), 0), "Hello world!", "the conversation as Pi saved it");
    let mut late = Client::connect(&h.socket, "after-restart");
    late.open();
    assert_eq!(late.chat().meta.as_ref().unwrap()["drovx/history"], json!({"generation":0,"unbound":false}), "first save and saved restart keep the generation");
    assert!(agent_seen(&h)["pin"].is_null(), "a restart must not reapply the new-pane pin");
    let argv = agent_seen(&h)["argv"].clone();
    assert_eq!(argv.as_array().unwrap()[1..], [json!("--session"), json!(SESSION)], "on the same conversation");
    c.prompt("t3", "third");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(answer(c.chat(), 1), REPLY.concat());
}
