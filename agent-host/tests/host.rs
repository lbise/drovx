//! Seam 1: the real agent host over its AHP socket, with a scripted fake agent (`fake_pi.py`)
//! in place of `pi --mode rpc` and an AHP test client. Only what goes in and comes out over AHP
//! is checked.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ahp_types::actions::{ActionEnvelope, StateAction};
use ahp_types::state::{ChatState, ResponsePart, ToolCallState, ToolResultContent, TurnState};
use serde_json::{Value, json};

static N: AtomicUsize = AtomicUsize::new(0);

struct Host {
    child: Child,
    dir: PathBuf,
    socket: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Starts the host with the fake agent playing `script` (or `agent` instead of the fake).
fn host(script: Value, agent: Option<&[&str]>, extra: &[&str]) -> Host {
    let dir = std::env::temp_dir().join(format!("drovx-host-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&dir).unwrap();
    let script_path = dir.join("script.json");
    std::fs::write(&script_path, script.to_string()).unwrap();
    let socket = dir.join("agents").join("test-block.sock");
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_pi.py");
    let agent: Vec<String> = match agent {
        Some(a) => a.iter().map(|s| s.to_string()).collect(),
        None => vec!["python3".into(), fake.display().to_string(), script_path.display().to_string()],
    };
    let child = Command::new(env!("CARGO_BIN_EXE_drovx-agent-host"))
        .arg("--socket")
        .arg(&socket)
        .arg("--cwd")
        .arg(&dir)
        .args(extra)
        .arg("--")
        .args(&agent)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the host");
    Host { child, dir, socket }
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
    /// Every action envelope received, in order.
    seen: Vec<ActionEnvelope>,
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
        Client { stream, reader, next: 1, seq: 0, client_id: client_id.into(), chat_uri: String::new(), chat: None, seen: Vec::new() }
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
        }
    }

    /// initialize, then subscribe to the chat the host names.
    fn open(&mut self) {
        let init = self.request("initialize", json!({ "channel": "ahp-root://", "protocolVersions": ["1.1.0"], "clientId": self.client_id, "initialSubscriptions": ["ahp-root://"] }));
        self.seq = init["serverSeq"].as_i64().unwrap();
        self.chat_uri = init["_meta"]["drovx/chat"].as_str().expect("the chat's URI").to_owned();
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

#[test]
fn a_client_that_reconnects_mid_stream_catches_up_to_one_that_never_left() {
    let h = host(json!({ "reply": ["one ", "two ", "three ", "four ", "five"], "delay": 0.15 }), None, &[]);
    let mut stayed = Client::connect(&h.socket, "stayed");
    stayed.open();
    let mut left = Client::connect(&h.socket, "left");
    left.open();
    left.prompt("t1", "count");
    left.until("first delta", |e| kind(e) == "chat/delta");
    let last_seen = left.seq;
    let chat_uri = left.chat_uri.clone();
    let mut chat = left.chat.take();
    drop(left);
    // Away while the agent streams on.
    std::thread::sleep(Duration::from_millis(400));
    let mut back = Client::connect(&h.socket, "left");
    back.chat_uri = chat_uri.clone();
    back.chat = chat.take();
    let r = back.request("reconnect", json!({ "channel": "ahp-root://", "clientId": "left", "lastSeenServerSeq": last_seen, "subscriptions": ["ahp-root://", chat_uri] }));
    assert_eq!(r["type"], "replay");
    for a in r["actions"].as_array().unwrap() {
        back.take(json!({ "method": "action", "params": a }));
    }
    back.until("turn end", |e| kind(e) == "chat/turnComplete");
    stayed.until("turn end", |e| kind(e) == "chat/turnComplete");
    assert_eq!(back.chat().turns, stayed.chat().turns);
    assert_eq!(answer(back.chat(), 0), "one two three four five");
}

#[test]
fn a_client_too_far_behind_gets_a_fresh_snapshot() {
    let h = host(json!({ "reply": ["a", "b", "c", "d", "e", "f", "g", "h"] }), None, &["--replay", "3"]);
    let mut c = Client::connect(&h.socket, "behind");
    c.open();
    c.prompt("t1", "go");
    c.until("turn end", |e| kind(e) == "chat/turnComplete");
    let chat_uri = c.chat_uri.clone();
    drop(c);
    let mut back = Client::connect(&h.socket, "behind");
    back.chat_uri = chat_uri.clone();
    let r = back.request("reconnect", json!({ "channel": "ahp-root://", "clientId": "behind", "lastSeenServerSeq": 1, "subscriptions": [chat_uri] }));
    assert_eq!(r["type"], "snapshot");
    back.snapshot(&r["snapshots"][0]);
    assert_eq!(answer(back.chat(), 0), "abcdefgh");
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
