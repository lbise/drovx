//! Seam 2: the chat, headless. `drovx check chat` is fed a recorded AHP conversation (the
//! messages an agent host sent, captured from the real host with the fake agent), renders it to a
//! PNG and an element tree, and logs the AHP actions the chat sends.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// Runs `drovx check chat` on the recording with `extra` flags: (exit code, stdout, tree).
fn check(name: &str, extra: &[&str]) -> (i32, String, String) {
    check_on(&fixture("conversation.jsonl"), name, extra)
}

/// Runs `drovx check chat` on `recording`.
fn check_on(recording: &Path, name: &str, extra: &[&str]) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("drovx-check-chat-{}-{name}", std::process::id()));
    let out = check_in(&dir, recording, extra);
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// Runs `drovx check chat` on `recording` with `dir` as its home (and state), which it leaves.
fn check_in(dir: &Path, recording: &Path, extra: &[&str]) -> (i32, String, String) {
    std::fs::create_dir_all(dir).unwrap();
    let (png, tree) = (dir.join("chat.png"), dir.join("tree.json"));
    // Rune types every 35 ms. At 30 fps each character gets its own frame.
    let fps = if extra.contains(&"--script") { "30" } else { "20" };
    let out = Command::new(env!("CARGO_BIN_EXE_drovx"))
        .args(["check", "chat", "--recording"])
        .arg(recording)
        .arg("--out")
        .arg(&png)
        .arg("--tree")
        .arg(&tree)
        .args(["--size", "560x900", "--mode", "dark", "--fps", fps])
        .args(extra)
        // A home of its own: the user's settings and shards play no part.
        .env_remove("DROVX_HOME")
        .env("HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("DROVX_SHARDS", dir.join("shards"))
        .output()
        .expect("run drovx check");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(png.is_file(), "no PNG: {stdout}{}", String::from_utf8_lossy(&out.stderr));
    let tree = std::fs::read_to_string(&tree).unwrap_or_default();
    (out.status.code().unwrap_or(-1), stdout, tree)
}

#[test]
fn a_recorded_conversation_renders_its_prompt_and_markdown_answer() {
    let (code, stdout, tree) = check("render", &[]);
    assert_eq!(code, 0, "{stdout}");
    assert!(tree.contains("Give me a tour of this repo"), "the prompt");
    for drawn in ["workspace", "Crates", "the agent host", "println!", "new line"] {
        assert!(tree.contains(drawn), "the answer's Markdown ({drawn})");
    }
    assert!(!stdout.contains("chat sends"), "nothing sent unasked: {stdout}");
}

#[test]
fn long_messages_wrap_in_a_split_pane_without_changing_the_text() {
    let prompt = "Which file contains the parser? ".repeat(5) + &"a".repeat(100);
    let path = format!("src/{}.rs", "long_name_".repeat(10));
    let rec = recording("wrap", "conversation.jsonl", Some("snapshot"), &[
        host_action(2, json!({ "type": "chat/turnStarted", "turnId": "t1", "startedAt": "2026-01-01T00:00:00Z", "message": { "text": prompt, "origin": { "kind": "user" } } })),
        host_action(3, json!({ "type": "chat/responsePart", "turnId": "t1", "part": { "kind": "markdown", "id": "p", "content": format!("`{path}`") } })),
    ]);
    let (code, stdout, tree) = check_on(&rec, "wrap", &["--size", "320x720"]);
    let _ = std::fs::remove_file(rec);
    assert_eq!(code, 0, "{stdout}");
    let tree: Value = serde_json::from_str(&tree).unwrap();
    for text in [&prompt, &path] {
        let element = tree["elements"].as_array().unwrap().iter().find(|e| e["text"].as_str().is_some_and(|s| s.contains(text))).expect("message text intact");
        let rect = &element["rect"];
        assert!(rect[0].as_f64().unwrap() + rect[2].as_f64().unwrap() <= 320., "outside the pane: {rect}");
        assert!(rect[3].as_f64().unwrap() > 40., "expected multiple lines: {rect}");
    }
}

#[test]
fn enter_in_the_composer_sends_the_prompt_as_an_ahp_action() {
    let script = std::env::temp_dir().join(format!("drovx-chat-script-{}.json", std::process::id()));
    std::fs::write(
        &script,
        r#"[{"t":0.3,"type":"click","key":"composer:check"},{"t":0.5,"type":"type","text":"What does the host do?"},{"t":1.6,"type":"key","name":"Enter"}]"#,
    )
    .unwrap();
    let (code, stdout, tree) = check("send", &["--script", script.to_str().unwrap()]);
    let _ = std::fs::remove_file(&script);
    assert_eq!(code, 0, "{stdout}");
    let sent: Vec<&str> = stdout.lines().filter(|l| l.contains("chat sends: ")).collect();
    assert_eq!(sent.len(), 1, "{stdout}");
    let msg: serde_json::Value = serde_json::from_str(sent[0].split_once("chat sends: ").unwrap().1).unwrap();
    assert_eq!(msg["method"], "dispatchAction");
    assert_eq!(msg["params"]["channel"], "ahp-chat:/x");
    assert_eq!(msg["params"]["action"]["type"], "chat/turnStarted");
    assert_eq!(msg["params"]["action"]["message"]["text"], "What does the host do?");
    assert!(tree.contains("sending"), "the prompt shows as sending until the host echoes it");
}

#[test]
fn pasting_an_image_previews_it_then_sends_it_inline_without_the_clipboard_text() {
    use base64::Engine;
    let name = "image-paste";
    let path = std::env::temp_dir().join(format!("drovx-image-{}.png", std::process::id()));
    image::RgbImage::new(32, 20).save(&path).unwrap();
    let paste = json!({ "type": "paste", "png": path, "text": "clipboard fallback" });
    let (_, preview) = play(name, &fixture("conversation.jsonl"), &[(paste.clone(), 0.4)]);
    assert!(preview.contains("Pasted image") && preview.contains("remove:chat-image:"), "removable preview");
    let (stdout, sent) = play(name, &fixture("conversation.jsonl"), &[(paste, 0.4), (json!({ "type": "key", "name": "Enter" }), 0.4)]);
    let action = &actions(&stdout)[0];
    assert_eq!(action["message"]["text"], "");
    let image = &action["message"]["attachments"][0];
    assert_eq!(image["type"], "embeddedResource");
    assert_eq!(image["contentType"], "image/png");
    assert_eq!(image["data"], base64::engine::general_purpose::STANDARD.encode(std::fs::read(&path).unwrap()));
    assert!(sent.contains("Pasted image") && !sent.contains("remove:chat-image:"), "inline, no longer in the composer");
    let _ = std::fs::remove_file(path);
}

/// A script of clicks on elements by key, one every half second.
fn clicks(keys: &[&str]) -> PathBuf {
    let events: Vec<serde_json::Value> = keys.iter().enumerate().map(|(i, k)| serde_json::json!({ "t": 0.4 + 0.5 * i as f64, "type": "click", "key": k })).collect();
    let path = std::env::temp_dir().join(format!("drovx-chat-clicks-{}-{}.json", std::process::id(), keys.join("+").replace(['/', ':'], "_")));
    std::fs::write(&path, serde_json::Value::Array(events).to_string()).unwrap();
    path
}

/// The work recording (`work.jsonl`, from `fixtures/record_work.py`), after clicking `keys`.
fn work(name: &str, keys: &[&str]) -> (String, String) {
    let script = clicks(keys);
    // Opening successive steps depends on the animated layout between clicks.
    let (code, stdout, tree) = check_on(&fixture("work.jsonl"), name, &["--size", "640x2000", "--fps", "60", "--script", script.to_str().unwrap()]);
    let _ = std::fs::remove_file(&script);
    assert_eq!(code, 0, "{stdout}");
    (stdout, tree)
}

/// `words` appear in `tree` in this order.
fn in_order(tree: &str, words: &[&str]) {
    let mut from = 0;
    for w in words {
        let at = tree[from..].find(w).unwrap_or_else(|| panic!("{w:?} after byte {from} of the tree"));
        from += at + w.len();
    }
}

#[test]
fn each_turn_shows_its_message_then_a_reply_with_the_work_folded_and_the_files_changed() {
    let (_, tree) = work("work-line", &[]);
    in_order(&tree, &[
        "You",
        "Fix the failing parser test",
        // The trace keeps just the tail and links back to the earlier steps.
        "7 earlier", "trace:t1/c5", "Read", "trace:t1/c6", "Failed", "trace:t1/c7", "Passed",
        "48 s",
        "Fixed: ",
        "files:t1", "1 file modified", "+1  −1",
        "Now run the benchmarks",
        "stopped",
        "trace:t2/s1", "Stopped",
        "9 s",
    ]);
    assert!(!tree.contains("file:src/parse.c") && !tree.contains("files:t2"));
    for hidden in ["$ make test", "parse_line does not check", "I should run the tests"] {
        assert!(!tree.contains(hidden), "the steps stay folded until opened: {hidden}");
    }
}

#[test]
fn the_file_summary_opens_to_paths_and_their_diffs() {
    let (_, tree) = work("file-diff", &["files:t1", "diff:t1:src/parse.c"]);
    in_order(&tree, &["1 file modified", "file:src/parse.c", "Copy the path", "Copy diff", "s == NULL"]);
}

#[test]
fn file_totals_count_writes_once_and_sum_only_reported_edits() {
    let change = |seq, tool: &str, path: &str| {
        let id = format!("f{seq}");
        let uri = format!("file:///{path}");
        let content = if tool == "write" { json!([]) } else {
            json!([{ "type": "fileEdit", "after": { "uri": uri, "content": { "uri": uri } }, "diff": { "added": 4, "removed": 1 } }])
        };
        [
            host_action(seq, json!({"type":"chat/toolCallStart","turnId":"t1","toolCallId":id,"toolName":tool,"displayName":tool})),
            host_action(seq + 1, json!({"type":"chat/toolCallReady","turnId":"t1","toolCallId":id,"confirmed":"not-needed","invocationMessage":tool,"toolInput":json!({"path":path}).to_string()})),
            host_action(seq + 2, json!({"type":"chat/toolCallComplete","turnId":"t1","toolCallId":id,"result":{"success":true,"pastTenseMessage":tool,"content":content}})),
        ]
    };
    let render = |name: &str, mut steps: Vec<Value>| {
        steps.push(host_action(20, json!({"type":"chat/turnComplete","turnId":"t1","duration":100})));
        let rec = recording(name, "work.jsonl", Some("chat/turnStarted"), &steps);
        let (_, tree) = play(name, &rec, &[]);
        let _ = std::fs::remove_file(rec);
        tree
    };
    let writes = [change(3, "write", "a"), change(6, "write", "a")].concat();
    let tree = render("only-writes", writes.clone());
    assert!(tree.contains("1 file written") && !tree.contains("+0"));
    let mut mixed = writes;
    mixed.extend(change(9, "edit", "b"));
    mixed.extend(change(12, "edit", "c"));
    in_order(&render("mixed-edits", mixed), &["3 files modified · 1 written", "+8  −2"]);
}

#[test]
fn opening_the_trace_pages_through_steps_in_order_with_their_labels() {
    let (_, tree) = work("steps", &["work:t1"]);
    // Each step: what it did, to what (a file, a command line, a pattern), and its facts.
    in_order(&tree, &[
        "All 10", "Read 3", "Search 1", "Edit 1", "Run 2", "Failed 2", "1–8 of 10",
        "Thought", "The user says the build fails.",
        "Wrote", "Let me run the tests.",
        "Read", "src/parse.c", "lines 40\u{2013}90",
        "Ran", "$ make test", "exit 2", "4 s",
        "Searched", "parse_line", "in src",
        "Thought", "parse_line does not check for NULL.",
        "Edited", "src/parse.c  +1 \u{2212}1",
        "Read", "docs/screenshot.png",
    ]);
    assert!(!tree.contains("segfault"), "steps stay closed until opened");
    assert!(!tree.contains("step:t1/c7"), "only one page is built");
    let (_, last) = work("last-page", &["work:t1", "log:t1:caret-right"]);
    in_order(&last, &["9–10 of 10", "Read", "docs/old-notes.md", "failed", "Ran", "$ make test", "exit 0", "Fixed: "]);
    let (_, failures) = work("failures", &["work:t1", "filter:t1:failed"]);
    in_order(&failures, &["Failed 2", "$ make test", "exit 2", "docs/old-notes.md"]);
    assert!(!failures.contains("step:t1/c1"));
}

#[test]
fn opening_a_step_shows_its_input_output_diff_and_picture() {
    let (_, tree) = work("open-steps", &["work:t1", "step:t1/t1-m1-0", "step:t1/c2", "step:t1/c4", "step:t1/c5"]);
    in_order(&tree, &[
        // Thinking opens to its text.
        "I should run the tests first,",
        // A command: its command line, its output.
        "$ make test", "segfault in parse_line(NULL)",
        // An edit: its diff.
        "s == NULL",
        // A picture the agent read.
        "Picture the agent read",
    ]);
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let picture = tree["elements"].as_array().unwrap().iter().find(|e| e["role"] == "image").expect("the picture");
    let rect = &picture["rect"];
    assert_eq!((rect[2].as_f64(), rect[3].as_f64()), (Some(160.), Some(90.)), "drawn at its own size: {picture}");
}

#[test]
fn a_stopped_turn_marks_its_running_step_stopped() {
    let (_, tree) = work("stopped", &["work:t2"]);
    in_order(&tree, &["Now run the benchmarks", "stopped", "$ make bench", "stopped"]);
}

#[test]
fn while_the_agent_works_the_timeline_shows_each_step_live() {
    // The recording cut while `make test` runs (its first output in).
    let lines: Vec<&str> = include_str!("fixtures/work.jsonl").lines().collect();
    let running = lines.iter().position(|l| l.contains("chat/toolCallContentChanged")).expect("a running step");
    let cut = std::env::temp_dir().join(format!("drovx-work-running-{}.jsonl", std::process::id()));
    std::fs::write(&cut, lines[..=running].join("\n")).unwrap();
    let (code, stdout, tree) = check_on(&cut, "running", &["--size", "640x900"]);
    let _ = std::fs::remove_file(&cut);
    assert_eq!(code, 0, "{stdout}");
    // The timeline, live: the steps done, the command running with its output so far.
    in_order(&tree, &["Working", "Fix the failing parser test", "earlier", "Read", "Running", "$ make test", "cc -c src/parse.c"]);
    assert!(!tree.contains("Fixed: "), "no answer yet");
}

// ---- The composer ------------------------------------------------------------------------------

use serde_json::{Value, json};

#[test]
fn the_send_button_sends_the_draft_and_steers_while_working() {
    let steps = [typed("use tabs"), (json!({ "type": "click", "key": "send" }), 0.5)];
    let (stdout, _) = play("send-click", &fixture("conversation.jsonl"), &steps);
    let sent = actions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0]["type"], "chat/turnStarted");
    assert_eq!(sent[0]["message"]["text"], "use tabs");

    let rec = working("steer-click", &[]);
    let (stdout, _) = play("steer-click", &rec, &steps);
    let _ = std::fs::remove_file(rec);
    let sent = actions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0]["kind"], "steering");
    assert_eq!(sent[0]["message"]["text"], "use tabs");
}

#[test]
fn subagents_open_read_only_by_call_and_return_to_the_parent_draft() {
    let task = |id: &str, status: &str| json!({"id":id,"title":"Inspect parser","status":status,"model":"sample/small","thinking":"low","startedAt":10});
    let first = host_action(200, json!({"type":"drovx/subagent","task":task("first","running"),"append":[
        {"role":"user","text":"Check the parser"},{"role":"assistant","text":"Looking for boundary cases"},
        {"role":"tool","tool":"read","id":"c","label":"read src/parser.rs"}
    ]}));
    let second = host_action(201, json!({"type":"drovx/subagent","task":task("second","running"),"append":[{"role":"assistant","text":"Checking a sibling"}]}));
    let both = recording("two-children", "work.jsonl", None, &[first.clone(),second.clone()]);
    let (_, tree) = play("two-children", &both, &[]);
    assert!(tree.contains("2 subagents running"));
    let (_, tree) = play("child-list", &both, &[alt("s")]);
    for label in ["Inspect parser","sample/small","low"] {
        assert!(tree.contains(label), "{label}");
    }
    let (stdout, tree) = play("child-two", &both, &[alt("s"),key("ArrowDown"),key("Enter"),typed("ignored"),key("Enter")]);
    assert!(tree.contains("Checking a sibling") && !tree.contains("Looking for boundary cases"));
    assert!(sends(&stdout).is_empty(), "{stdout}");
    let ended = host_action(202, json!({"type":"drovx/subagent","task":task("second","completed"),"append":[]}));
    let one = recording("one-child", "work.jsonl", None, &[first,second,ended]);
    let (stdout, tree) = play("child-view", &one, &[typed("parent draft"),alt("s")]);
    for label in ["Back to parent","Read-only","Looking for boundary cases","src/parser.rs","step:child:first:0/c"] {
        assert!(tree.contains(label), "{label}");
    }
    assert!(sends(&stdout).is_empty(), "{stdout}");
    let (stdout, tree) = play("parent-again", &one, &[typed("parent draft"),alt("s"),typed("ignored"),key("Enter"),key("Escape"),typed(" intact"),key("Enter")]);
    assert!(tree.contains("1 subagent running") && !tree.contains("Looking for boundary cases"));
    assert_eq!(actions(&stdout).len(), 1, "{stdout}");
    assert_eq!(actions(&stdout)[0]["message"]["text"], "parent draft intact");
}

#[test]
fn subagent_has_its_own_row_and_the_parent_replies_to_a_notification_not_to_you() {
    let rec = recording("returned", "work.jsonl", Some("chat/turnStarted"), &[
        host_action(3, json!({"type":"chat/toolCallStart","turnId":"t1","toolCallId":"origin","toolName":"delegate","displayName":"delegate"})),
        host_action(4, json!({"type":"chat/toolCallReady","turnId":"t1","toolCallId":"origin","confirmed":"not-needed","invocationMessage":"delegate Inspect"})),
        host_action(5, json!({"type":"chat/toolCallComplete","turnId":"t1","toolCallId":"origin","result":{"success":true,"pastTenseMessage":"delegate Inspect"}})),
        host_action(6, json!({"type":"chat/turnComplete","turnId":"t1","duration":1200})),
        host_action(7, json!({"type":"drovx/subagent","task":{"id":"origin","title":"Inspect repo","status":"completed","model":"sample/fast","thinking":"low"},
            "append":[{"role":"tool","tool":"read","id":"c","label":"read src/parser.rs"},{"role":"result","id":"c"},{"role":"assistant","text":"Child report"}]})),
        host_action(8, json!({"type":"chat/turnStarted","turnId":"follow","startedAt":"2026-12-10T10:01:00Z",
            "message":{"text":"Subagent completed: Inspect repo","origin":{"kind":"systemNotification"},"_meta":{"drovx/report":"Two crates found."}}})),
        host_action(9, json!({"type":"chat/responsePart","turnId":"follow","part":{"kind":"markdown","id":"summary","content":"Here is the overview."}})),
        host_action(10, json!({"type":"chat/turnComplete","turnId":"follow","duration":700})),
    ]);
    let (_, tree) = play("returned", &rec, &[]);
    assert!(!tree.contains("trace:t1/origin"), "delegations never compete for space on the tool rail");
    for label in ["step:t1/origin","Inspect repo","Completed","sample/fast","Subagent completed: Inspect repo","Here is the overview."] {
        assert!(tree.contains(label), "{label}");
    }
    assert!(!tree.contains("fork:follow") && !tree.contains("reuse:follow"));
    assert!(!tree.contains("Two crates found."));
    let (out, expanded) = play("report-inline", &rec, &[(json!({"type":"click","key":"report:follow"}),0.4)]);
    assert!(expanded.contains("Two crates found.") && expanded.contains("Here is the overview."));
    assert!(sends(&out).is_empty());
    let (out, child) = play("report", &rec, &[(json!({"type":"click","key":"step:t1/origin"}),0.4)]);
    assert!(child.contains("trace:child:origin:0/c") && child.contains("Child report"));
    assert!(sends(&out).is_empty());
}

#[test]
fn finished_subagent_opens_from_the_originating_step_without_sending_or_stopping() {
    let call = host_action(201, json!({"type":"chat/toolCallStart","turnId":"t1","toolCallId":"origin","toolName":"delegate","displayName":"delegate"}));
    let task = host_action(202, json!({"type":"drovx/subagent","task":{"id":"origin","title":"Inspect","status":"failed"},
        "append":[{"role":"assistant","text":"Saved before failure"}]}));
    let rec = working("child-origin", &[call,task]);
    let click = |key: &str| (json!({"type":"click","key":key}), 0.4);
    let (stdout, tree) = play("failed-child", &rec, &[typed("keep"),click("step:t1/origin"),key("Enter")]);
    assert!(tree.contains("Saved before failure") && tree.contains("Failed"), "{stdout}");
    assert!(!tree.contains("subagent running"));
    assert!(sends(&stdout).is_empty(), "{stdout}");
    let (stdout, tree) = play("back-from-failure", &rec, &[typed("keep"),alt("s"),key("Escape")]);
    assert!(!tree.contains("Saved before failure"));
    assert!(sends(&stdout).is_empty(), "{stdout}");
}

/// A Rune input script: a click on the composer, then each of `steps` (an event, and the seconds
/// to wait after it). Returns its file and when it ends.
fn keys_script(name: &str, steps: &[(Value, f64)]) -> (PathBuf, f64) {
    let mut t = 0.6;
    let mut events = vec![json!({ "t": 0.3, "type": "click", "key": "composer:check" })];
    for (event, wait) in steps {
        let mut e = event.clone();
        e["t"] = json!(t);
        events.push(e);
        t += wait;
    }
    let path = std::env::temp_dir().join(format!("drovx-chat-keys-{}-{name}.json", std::process::id()));
    std::fs::write(&path, Value::Array(events).to_string()).unwrap();
    (path, t)
}

fn typed(text: &str) -> (Value, f64) {
    (json!({ "type": "type", "text": text }), 1.0)
}

fn key(name: &str) -> (Value, f64) {
    (json!({ "type": "key", "name": name }), 0.5)
}

fn alt(name: &str) -> (Value, f64) {
    (json!({ "type": "key", "name": name, "alt": true }), 0.5)
}

/// The messages the chat sent, in order (the check's `chat sends: ...` lines).
fn sends(stdout: &str) -> Vec<Value> {
    stdout.lines().filter_map(|l| l.split_once("chat sends: ")).map(|(_, m)| serde_json::from_str(m).unwrap()).collect()
}

/// The AHP actions among [`sends`].
fn actions(stdout: &str) -> Vec<Value> {
    sends(stdout).into_iter().filter(|m| m["method"] == "dispatchAction").map(|m| m["params"]["action"].clone()).collect()
}

/// A recording of the lines of fixture `base` up to (and with) the first containing `until`
/// (all of them without), then `extra`.
fn recording(name: &str, base: &str, until: Option<&str>, extra: &[Value]) -> PathBuf {
    let text = std::fs::read_to_string(fixture(base)).unwrap();
    let mut lines: Vec<String> = Vec::new();
    for l in text.lines() {
        lines.push(l.to_owned());
        if until.is_some_and(|u| l.contains(u)) {
            break;
        }
    }
    lines.extend(extra.iter().map(|v| v.to_string()));
    let path = std::env::temp_dir().join(format!("drovx-chat-rec-{}-{name}.jsonl", std::process::id()));
    std::fs::write(&path, lines.join("\n")).unwrap();
    path
}

/// The work recording cut while the agent runs `make test`.
fn working(name: &str, extra: &[Value]) -> PathBuf {
    recording(name, "work.jsonl", Some("chat/toolCallContentChanged"), extra)
}

/// Runs the chat on `recording` with the script's `steps`: (stdout, tree).
fn play(name: &str, recording: &Path, steps: &[(Value, f64)]) -> (String, String) {
    play_with(name, recording, steps, &[])
}

fn play_with(name: &str, recording: &Path, steps: &[(Value, f64)], extra: &[&str]) -> (String, String) {
    let (script, end) = keys_script(name, steps);
    let wait = format!("{}", end + 1.0);
    let mut args = vec!["--script", script.to_str().unwrap(), "--wait", &wait];
    args.extend_from_slice(extra);
    // Rune samples drags per frame. Keep all the intermediate pointer movements.
    if steps.iter().any(|(event, _)| event["type"] == "drag") {
        args.extend(["--fps", "60"]);
    }
    let (code, stdout, tree) = check_on(recording, name, &args);
    let _ = std::fs::remove_file(&script);
    assert_eq!(code, 0, "{stdout}");
    (stdout, tree)
}

/// An action the host sends on the chat (as a recording line).
fn host_action(seq: u64, action: Value) -> Value {
    let chat = std::fs::read_to_string(fixture("work.jsonl")).unwrap().lines().find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        v["params"]["channel"].as_str().map(str::to_owned)
    });
    json!({ "jsonrpc": "2.0", "method": "action", "params": { "channel": chat.unwrap(), "serverSeq": seq, "action": action } })
}

fn pending_set(id: &str, kind: &str, text: &str) -> Value {
    json!({ "type": "chat/pendingMessageSet", "kind": kind, "id": id, "message": { "text": text, "origin": { "kind": "user" } } })
}

#[test]
fn while_the_agent_works_enter_steers_alt_enter_queues_and_escape_stops() {
    let rec = working("steer", &[]);
    let (stdout, _) = play("steer", &rec, &[typed("use tabs"), key("Enter"), typed("then the docs"), alt("Enter"), key("Escape")]);
    let _ = std::fs::remove_file(&rec);
    let sent = actions(&stdout);
    let shown: Vec<(&str, &str, &str)> = sent
        .iter()
        .map(|a| (a["type"].as_str().unwrap(), a["kind"].as_str().unwrap_or(""), a["message"]["text"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(shown, [
        ("chat/pendingMessageSet", "steering", "use tabs"),
        ("chat/pendingMessageSet", "queued", "then the docs"),
        ("chat/turnCancelled", "", ""),
    ], "{stdout}");
}

#[test]
fn while_the_agent_is_idle_alt_enter_sends_and_shift_enter_breaks_the_line() {
    let (stdout, _) = play("idle", &fixture("conversation.jsonl"), &[
        typed("first line"), (json!({ "type": "key", "name": "Enter", "shift": true }), 0.5), typed("second"), alt("Enter"), key("Escape"),
    ]);
    let sent = actions(&stdout);
    assert_eq!(sent.len(), 1, "Esc stops nothing while the agent is idle: {stdout}");
    assert_eq!(sent[0]["type"], "chat/turnStarted");
    assert_eq!(sent[0]["message"]["text"], "first line\nsecond");
}

#[test]
fn pending_messages_show_until_the_agent_takes_them_and_escape_gives_them_back() {
    let extra = [host_action(900, pending_set("q1", "queued", "then write the docs")), host_action(901, pending_set("s1", "steering", "use tabs instead"))];
    let rec = working("pending", &extra);
    let (stdout, tree) = play("pending", &rec, &[typed("and"), key("Escape")]);
    let _ = std::fs::remove_file(&rec);
    in_order(&tree, &["use tabs instead", "after this step", "then write the docs", "when done"]);
    assert_eq!(actions(&stdout).last().unwrap()["type"], "chat/turnCancelled");
    // The stopped agent drops them; the composer has them back, above what was typed.
    let field = composer_text(&tree);
    assert_eq!(field, "use tabs instead\n\nthen write the docs\n\nand", "{tree}");

    // Taken: the steering message starts the next turn, and is pending no more.
    let mut next = json!({ "type": "chat/turnStarted", "turnId": "t9", "startedAt": "2026-12-12T10:00:00Z", "message": { "text": "use tabs instead", "origin": { "kind": "user" } } });
    next["queuedMessageId"] = json!("s1");
    let extra = [extra[0].clone(), extra[1].clone(), host_action(902, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 1000 })), host_action(903, next)];
    let rec = working("taken", &extra);
    let (_, tree) = play("taken", &rec, &[]);
    let _ = std::fs::remove_file(&rec);
    assert!(!tree.contains("after this step"), "taken: no longer pending");
    in_order(&tree, &["Fix the failing parser test", "use tabs instead", "then write the docs", "when done"]);
}

/// The composer's text in the element tree.
fn composer_text(tree: &str) -> String {
    let tree: Value = serde_json::from_str(tree).unwrap();
    let field = tree["elements"].as_array().unwrap().iter().find(|e| e["role"] == "textbox").unwrap_or_else(|| panic!("no composer in {tree}"));
    field["value"].as_str().or(field["text"].as_str()).unwrap_or("").to_owned()
}

#[test]
fn scripted_typing_renders_between_adjacent_characters() {
    let (script, _) = keys_script("typing-frames", &[typed("/impeccable")]);
    // The p arrives at 0.705 s and the e at 0.740 s. Frame 22 at 30 fps is between them.
    let wait = (22.0 / 30.0).to_string();
    let (code, stdout, tree) = check("typing-frames", &["--script", script.to_str().unwrap(), "--wait", &wait]);
    let _ = std::fs::remove_file(script);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(composer_text(&tree), "/imp");
}

#[test]
fn slash_lists_commands_skills_and_prompts_with_descriptions_and_inserts_the_one_picked() {
    let item = |name: &str, description: &str, source: &str| {
        json!({ "insertText": format!("/{name} "), "rangeStart": 0, "rangeEnd": 1, "attachment": { "type": "simple", "label": format!("/{name}"), "displayKind": "command", "_meta": { "drovx/description": description, "drovx/source": source } } })
    };
    let commands = json!({ "jsonrpc": "2.0", "id": 100, "result": { "items": [
        item("skill:tdd", "Test-driven development", "skill"), item("fix-tests", "Fix failing tests", "prompt"), item("skill:research", "Research a question", "skill"),
        item("impeccable-example", "Example", "prompt"), item("skill:impeccable", "Design", "skill"),
    ] } });
    let rec = recording("slash", "conversation.jsonl", None, &[commands]);
    let (_, tree) = play("slash-menu", &rec, &[typed("/")]);
    in_order(&tree, &["/skill:tdd", "Test-driven development", "skill", "/fix-tests", "Fix failing tests", "prompt", "/skill:research", "Research a question"]);
    let (_, tree) = play("slash-narrow", &rec, &[typed("/sk")]);
    assert!(tree.contains("/skill:research") && !tree.contains("/fix-tests"), "narrowed to what is typed");
    // An exact skill name outranks a longer command prefix. Replace the whole shorthand.
    let (stdout, tree) = play("slash-skill", &rec, &[typed("/impeccable"), key("Enter")]);
    assert_eq!(composer_text(&tree), "/skill:impeccable ");
    assert!(actions(&stdout).is_empty());
    let (_, tree) = play("slash-fuzzy", &rec, &[typed("/RSrch"), key("Tab")]);
    assert_eq!(composer_text(&tree), "/skill:research ");
    // Down picks the second, Tab inserts it; Enter then sends the message with it.
    let (stdout, _) = play("slash-pick", &rec, &[typed("/sk"), key("ArrowDown"), key("Tab"), typed("how do I cite?"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    let asked = sends(&stdout).into_iter().find(|m| m["method"] == "completions").expect("a completions request");
    assert_eq!(asked["params"]["kind"], "userMessage");
    assert_eq!(asked["params"]["text"], "/", "ask prefix-only hosts for every command");
    let sent = actions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0]["message"]["text"], "/skill:research how do I cite?");
}

#[test]
fn file_mentions_complete_only_the_token_at_the_caret_and_escape_keeps_the_text() {
    let item = |path: &str, insert: &str| json!({ "insertText": insert, "attachment": {
        "type": "simple", "label": path, "_meta": { "drovx/source": "file" }
    }});
    let files = json!({ "jsonrpc": "2.0", "id": 100, "result": { "items": [
        item("src/main.rs", "src/main.rs "), item("docs/Main Notes.md", "\"docs/Main Notes.md\" ")
    ] } });
    let rec = recording("files", "conversation.jsonl", None, &[files]);
    let (_, tree) = play("files-menu", &rec, &[typed("@")]);
    in_order(&tree, &["src/main.rs", "docs/Main Notes.md"]);
    let (stdout, tree) = play("files-insert", &rec, &[
        typed("See @mn"), key("ArrowDown"), key("Enter"), typed("and @ma"), key("Tab"),
    ]);
    assert!(actions(&stdout).is_empty(), "{stdout}");
    assert_eq!(composer_text(&tree), "See \"docs/Main Notes.md\" and src/main.rs ");
    let requests = sends(&stdout);
    assert!(requests.iter().any(|r| r["params"]["text"] == "@mn"));
    assert!(requests.iter().all(|r| r["params"]["text"].as_str().unwrap().starts_with('@')));
    let (_, tree) = play("files-middle", &rec, &[
        typed("𝄞 !"), key("ArrowLeft"), typed("@\"Main N"), key("ArrowDown"), key("Tab"), typed("here"),
    ]);
    assert_eq!(composer_text(&tree), "𝄞 \"docs/Main Notes.md\" here!");
    let undo = || (json!({ "type": "key", "name": "z", "ctrl": true, "cmd": true }), 0.5);
    let (_, tree) = play("files-undo", &rec, &[typed("See !"), key("ArrowLeft"), typed("@ma"), key("Tab"), undo(), typed("x")]);
    assert_eq!(composer_text(&tree), "See @max!", "undo restores the token and its caret");
    let redo = (json!({ "type": "key", "name": "z", "ctrl": true, "cmd": true, "shift": true }), 0.5);
    let (_, tree) = play("files-redo", &rec, &[typed("See !"), key("ArrowLeft"), typed("@ma"), key("Tab"), undo(), redo, typed("x")]);
    assert_eq!(composer_text(&tree), "See src/main.rs x!", "redo restores the caret beside the inserted path");
    let (_, tree) = play("files-history", &rec, &[typed("See @ma"), key("Tab"), undo(), undo()]);
    assert!(composer_text(&tree).len() < "See @ma".len());
    let (stdout, tree) = play("files-dismiss", &rec, &[typed("a@b.org @m"), key("Escape")]);
    assert_eq!(composer_text(&tree), "a@b.org @m");
    assert!(!tree.contains("src/main.rs"));
    assert_eq!(sends(&stdout).len(), 2, "no completion for an email: {stdout}");
    let (_, tree) = play("files-move", &rec, &[typed("@m"), key("ArrowLeft"), typed("x ")]);
    assert_eq!(composer_text(&tree), "@x m");
    assert!(!tree.contains("src/main.rs"));
    let _ = std::fs::remove_file(rec);
}

#[test]
fn select_all_updates_the_visible_selection_without_editing_the_draft() {
    // Rune's primary shortcut modifier is cmd (Ctrl on Linux).
    let select = (json!({ "type": "key", "name": "a", "ctrl": true, "cmd": true }), 0.5);
    let (_, tree) = play("select-all", &fixture("conversation.jsonl"), &[typed("select me"), select]);
    assert_eq!(composer_text(&tree), "select me");
    let tree: Value = serde_json::from_str(&tree).unwrap();
    let input = tree["elements"].as_array().unwrap().iter().find(|e| e["role"] == "textbox").unwrap();
    assert_eq!(input["selection"], json!([0, 9]));
}

#[test]
fn long_drafts_scroll_inside_the_composer_and_follow_edits() {
    let check_view = |name, steps: &[(Value, f64)], visible: bool| {
        let (_, tree) = play(name, &fixture("conversation.jsonl"), steps);
        let tree: Value = serde_json::from_str(&tree).unwrap();
        let find = |key: &str| tree["elements"].as_array().unwrap().iter().find(|e| e["key"] == key).unwrap();
        let input = find("composer:check");
        // The input is as tall as the draft. Only the editor's viewport is visible.
        let [_, top, _, height]: [f64; 4] = serde_json::from_value(find("editor-viewport")["rect"].clone()).unwrap();
        let [_, y, _, line]: [f64; 4] = serde_json::from_value(input["caret"].clone()).unwrap();
        assert!(input["textSize"][1].as_f64().unwrap() > height, "{name}: draft must overflow");
        assert_eq!(y >= top && y + line <= top + height, visible, "{name}: caret {y}+{line}, editor {top}+{height}");
        find("r:check:t1")["rect"].clone()
    };

    let mut steps = vec![(json!({ "type": "paste", "text": "line\n".repeat(39) + "last" }), 0.5)];
    let answer = check_view("draft-paste", &steps, true);
    steps.push((json!({ "type": "wheel", "key": "editor", "dy": 160 }), 0.5));
    assert_eq!(check_view("draft-wheel", &steps, false), answer, "the conversation must not scroll");
    steps.push(shift_enter());
    check_view("draft-newline", &steps, true);

    let wrapped = (json!({ "type": "paste", "text": "wrapped words ".repeat(160) }), 0.5);
    check_view("draft-wrap", &[wrapped], true);
}

fn editor_height(name: &str, size: &str, draft: &str, gestures: &[(Value, f64)]) -> f64 {
    let mut steps = vec![(json!({ "type": "paste", "text": draft }), 0.5)];
    steps.extend_from_slice(gestures);
    let (_, tree) = play_with(name, &fixture("conversation.jsonl"), &steps, &["--size", size]);
    assert_eq!(composer_text(&tree), draft);
    let tree: Value = serde_json::from_str(&tree).unwrap();
    tree["elements"].as_array().unwrap().iter().find(|e| e["key"] == "editor").unwrap()["rect"][3].as_f64().unwrap()
}

#[test]
fn dragging_the_composer_grows_it_and_clicking_the_grip_restores_auto_height() {
    let drag = (json!({ "type": "drag", "key": "resize-editor", "dy": -90, "dur": 0.2 }), 0.5);
    let reset = (json!({ "type": "click", "key": "resize-editor" }), 0.5);
    // The second drag starts at the manual height, not the height of the single line.
    let tall = editor_height("resize", "560x900", "keep me", &[drag.clone(), drag.clone()]);
    let auto = editor_height("resize-reset", "560x900", "keep me", &[drag, reset]);
    assert!((tall - auto - 180.).abs() <= 1., "{tall} vs {auto}");
}

#[test]
fn resizing_an_overflowing_draft_starts_at_the_visible_height_in_a_short_pane() {
    let draft = "line\n".repeat(40);
    let drag = (json!({ "type": "drag", "key": "resize-editor", "dy": 30, "dur": 0.2 }), 0.5);
    let auto = editor_height("short-pane", "560x280", &draft, &[]);
    let shrunk = editor_height("short-resize", "560x280", &draft, &[drag]);
    assert!((auto - shrunk - 30.).abs() <= 1., "{auto} vs {shrunk}");
}

#[test]
fn up_in_an_empty_composer_brings_back_the_last_message() {
    let (stdout, _) = play("recall", &fixture("conversation.jsonl"), &[key("ArrowUp"), typed(" again"), key("Enter")]);
    let sent = actions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0]["message"]["text"], "Give me a tour of this repo again");
}

#[test]
fn the_draft_outlives_drovx() {
    let dir = std::env::temp_dir().join(format!("drovx-check-chat-{}-draft", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (script, end) = keys_script("draft", &[typed("half a thought")]);
    let wait = format!("{}", end + 1.0);
    let (code, stdout, _) = check_in(&dir, &fixture("conversation.jsonl"), &["--script", script.to_str().unwrap(), "--wait", &wait]);
    let _ = std::fs::remove_file(&script);
    assert_eq!(code, 0, "{stdout}");
    assert!(actions(&stdout).is_empty(), "nothing sent");
    // drovx starts again: the composer has it.
    let (code, stdout, tree) = check_in(&dir, &fixture("conversation.jsonl"), &[]);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(composer_text(&tree), "half a thought");
}

#[test]
fn the_composer_keys_are_the_keymaps_and_settings_json_rebinds_them() {
    let dir = std::env::temp_dir().join(format!("drovx-check-chat-{}-rebind", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".config/drovx")).unwrap();
    std::fs::write(dir.join(".config/drovx/settings.json"), r#"{ "keys": { "chat.send": "ctrl+enter", "chat.recall": null } }"#).unwrap();
    // Up recalls nothing (unbound), Enter breaks the line, Ctrl+Enter sends.
    let (script, end) = keys_script("rebind", &[key("ArrowUp"), typed("one"), key("Enter"), typed("two"), (json!({ "type": "key", "name": "Enter", "ctrl": true }), 0.5)]);
    let wait = format!("{}", end + 1.0);
    let (code, stdout, _) = check_in(&dir, &fixture("conversation.jsonl"), &["--script", script.to_str().unwrap(), "--wait", &wait]);
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{stdout}");
    let sent = actions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0]["message"]["text"], "one\ntwo");
}

// ---- Model and thinking level ------------------------------------------------------------------

/// What the host says of the agent's models (on the root) and of the chat's model and thinking
/// level, as recording lines for chat `chat`: on Claude Sonnet 4, thinking `level`.
fn models_lines(chat: &str, level: &str) -> Vec<Value> {
    let levels = json!({ "type": "object", "properties": { "thinkingLevel": { "type": "string", "title": "Thinking level", "enum": ["off", "minimal", "low", "medium", "high"] } } });
    let model = |id: &str, name: &str, vendor: &str| json!({ "id": id, "provider": "pi", "name": name, "vendor": vendor });
    let mut sonnet = model("anthropic/claude-sonnet-4", "Claude Sonnet 4", "anthropic");
    sonnet["configSchema"] = levels;
    let agents = json!([{ "provider": "pi", "displayName": "Pi", "description": "", "models": [
        sonnet, model("openai/gpt-4o-mini", "GPT-4o mini", "openai"), model("google/gemini-3-pro", "Gemini 3 Pro", "google"),
    ] }]);
    vec![
        json!({ "jsonrpc": "2.0", "method": "action", "params": { "channel": "ahp-root://", "serverSeq": 800, "action": { "type": "root/agentsChanged", "agents": agents } } }),
        json!({ "jsonrpc": "2.0", "method": "action", "params": { "channel": chat, "serverSeq": 801, "action": { "type": "chat/configChanged", "config": { "model": "anthropic/claude-sonnet-4", "thinkingLevel": level } } } }),
    ]
}

/// The idle conversation, on Claude Sonnet 4 thinking `high`, with `extra` lines after.
fn idle_with_models(name: &str, extra: &[Value]) -> PathBuf {
    let mut lines = models_lines("ahp-chat:/x", "high");
    lines.extend(extra.iter().cloned());
    recording(name, "conversation.jsonl", None, &lines)
}

fn ctrl(name: &str) -> (Value, f64) {
    (json!({ "type": "key", "name": name, "ctrl": true }), 0.5)
}

/// The `chat/configChanged` values the chat sent.
fn configs(stdout: &str) -> Vec<Value> {
    actions(stdout).into_iter().filter(|a| a["type"] == "chat/configChanged").map(|a| a["config"].clone()).collect()
}

#[test]
fn status_stays_in_the_header_and_model_provider_and_effort_follow_the_composer() {
    let rec = idle_with_models("header", &[]);
    let (_, tree) = play("header", &rec, &[]);
    let _ = std::fs::remove_file(&rec);
    in_order(&tree, &["drovx", "Idle", "composer:check", "Claude Sonnet 4", "anthropic", "high"]);
    // While the agent works.
    let rec = working("header-working", &models_lines(&work_chat(), "medium"));
    let (_, tree) = play("header-working", &rec, &[]);
    let _ = std::fs::remove_file(&rec);
    in_order(&tree, &["Working", "composer:check", "Claude Sonnet 4", "anthropic", "medium"]);
}

/// The chat of the work recording.
fn work_chat() -> String {
    host_action(0, json!({}))["params"]["channel"].as_str().unwrap().to_owned()
}

#[test]
fn each_reply_names_its_model_provider_and_thinking_level_and_what_it_used_and_cost() {
    // The work recording with what each turn used, said before it ends (as the host says it).
    let usage = |turn: &str, input: i64, output: i64, cost: f64, thinking: &str| host_action(0, json!({ "type": "chat/usage", "turnId": turn, "usage": {
        "inputTokens": input, "outputTokens": output, "cacheReadTokens": 38200, "model": "anthropic/claude-sonnet-4",
        "_meta": { "drovx/cost": cost, "drovx/cacheWriteTokens": 0, "drovx/provider": "anthropic", "drovx/thinking": thinking },
    } })).to_string();
    let mut lines: Vec<String> = models_lines(&work_chat(), "high").iter().map(Value::to_string).collect();
    for l in include_str!("fixtures/work.jsonl").lines() {
        if l.contains("chat/turnComplete") && l.contains("\"t1\"") {
            lines.push(usage("t1", 12400, 1820, 0.0843, "high"));
        }
        if l.contains("chat/turnCancelled") && l.contains("\"t2\"") {
            lines.push(usage("t2", 2100, 240, 0.0312, "medium"));
        }
        lines.push(l.to_owned());
    }
    let rec = std::env::temp_dir().join(format!("drovx-chat-rec-{}-usage.jsonl", std::process::id()));
    std::fs::write(&rec, lines.join("\n")).unwrap();
    let (_, tree) = play("usage", &rec, &[]);
    let _ = std::fs::remove_file(&rec);
    in_order(&tree, &[
        "2 turns", "Fix the failing parser test",
        "Claude Sonnet 4", "anthropic", "high",
        "12.4k in · 1.8k out · 38.2k cached", "$0.084",
        "Now run the benchmarks",
        "Claude Sonnet 4", "anthropic", "medium", "stopped", "$0.031",
        "composer:check", "Session", "$0.115",
    ]);
    assert!(tree.contains("12,400 input tokens, 38,200 read from the cache, 1,820 output"), "exact counts on hover");
}

#[test]
fn context_shows_a_meter_a_percentage_and_exact_counts_on_hover() {
    let rec = idle_with_models("context", &[json!({ "jsonrpc": "2.0", "method": "action", "params": {
        "channel": "ahp-chat:/x", "serverSeq": 802,
        "action": { "type": "drovx/contextUsage", "usage": { "tokens": 31500, "contextWindow": 200000 } }
    } })]);
    let (_, tree) = play("context", &rec, &[]);
    let _ = std::fs::remove_file(rec);
    in_order(&tree, &["16 %", "31.5k / 200k"]);
    assert!(tree.contains("31,500 of 200,000 tokens used"));
}

#[test]
fn ctrl_p_cycles_all_models_by_default_and_wraps() {
    let rec = idle_with_models("cycle", &[]);
    let (stdout, tree) = play("cycle", &rec, &[typed("keep this"), ctrl("p")]);
    let _ = std::fs::remove_file(rec);
    assert_eq!(configs(&stdout), [json!({ "model": "openai/gpt-4o-mini" })]);
    assert_eq!(composer_text(&tree), "keep this");

    let mut lines = models_lines("ahp-chat:/x", "high");
    lines[1]["params"]["action"]["config"]["model"] = json!("google/gemini-3-pro");
    let rec = recording("cycle-wrap", "conversation.jsonl", None, &lines);
    let (stdout, _) = play("cycle-wrap", &rec, &[ctrl("p")]);
    let _ = std::fs::remove_file(rec);
    assert_eq!(configs(&stdout), [json!({ "model": "anthropic/claude-sonnet-4" })]);
}

#[test]
fn stars_in_the_full_picker_limit_the_cycle_across_restarts() {
    let dir = std::env::temp_dir().join(format!("drovx-check-chat-{}-stars", std::process::id()));
    let rec = idle_with_models("stars", &[]);
    let star = (json!({ "type": "key", "name": "Enter", "shift": true }), 0.5);
    let click = (json!({ "type": "click", "key": "star:model:google/gemini-3-pro" }), 0.5);
    let (script, end) = keys_script("stars", &[ctrl("l"), star, typed("gem"), click, key("Escape")]);
    let (code, stdout, _) = check_in(&dir, &rec, &["--script", script.to_str().unwrap(), "--wait", &end.to_string()]);
    let _ = std::fs::remove_file(script);
    assert_eq!(code, 0, "{stdout}");
    assert!(actions(&stdout).is_empty(), "starring does not switch models: {stdout}");
    let settings: Value = serde_json::from_slice(&std::fs::read(dir.join(".config/drovx/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["model_cycle"], json!(["anthropic/claude-sonnet-4", "google/gemini-3-pro"]));

    let (script, end) = keys_script("cycle-stars", &[ctrl("p")]);
    let (code, stdout, _) = check_in(&dir, &rec, &["--script", script.to_str().unwrap(), "--wait", &end.to_string()]);
    let _ = std::fs::remove_file(script);
    let _ = std::fs::remove_file(rec);
    let _ = std::fs::remove_dir_all(dir);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(configs(&stdout), [json!({ "model": "google/gemini-3-pro" })], "skip unstarred models: {stdout}");
}

#[test]
fn legacy_stars_still_cycle_to_a_provider_with_a_slash() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".config/drovx")).unwrap();
    std::fs::write(dir.path().join(".config/drovx/settings.json"), r#"{"model_cycle":["team/server/my-model"]}"#).unwrap();
    let mut lines = models_lines("ahp-chat:/x", "high");
    lines[0]["params"]["action"]["agents"][0]["models"][1] =
        json!({"id":"team%2Fserver/my-model","name":"My model","provider":"pi","vendor":"team/server"});
    let rec = recording("slash-provider", "conversation.jsonl", None, &lines);
    let (script, end) = keys_script("slash-provider", &[ctrl("p")]);
    let (code, stdout, _) = check_in(dir.path(), &rec, &["--script", script.to_str().unwrap(), "--wait", &end.to_string()]);
    let _ = std::fs::remove_file(script);
    let _ = std::fs::remove_file(rec);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(configs(&stdout), [json!({"model":"team%2Fserver/my-model"})]);
}

#[test]
fn stars_follow_the_same_pair_across_model_lists_and_host_versions() {
    let dir = tempfile::tempdir().unwrap();
    let first = json!({"id":"team/server/my-model","name":"First","provider":"pi","vendor":"team"});
    let second = json!({"id":"team%2Fserver/my-model","name":"Second","provider":"pi","vendor":"team/server"});
    let mut older = second.clone();
    older["id"] = first["id"].clone();
    let run = |models: &[&Value], steps: &[(Value, f64)]| {
        let mut lines = models_lines("ahp-chat:/x", "high");
        let list = lines[0]["params"]["action"]["agents"][0]["models"].as_array_mut().unwrap();
        list.truncate(1);
        list.extend(models.iter().copied().cloned());
        let rec = recording("pair-stars", "conversation.jsonl", None, &lines);
        let (script, end) = keys_script("pair-stars", steps);
        let (code, stdout, _) = check_in(dir.path(), &rec, &["--script", script.to_str().unwrap(), "--wait", &end.to_string()]);
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(rec);
        assert_eq!(code, 0, "{stdout}");
        configs(&stdout)
    };
    let star = |name| [ctrl("l"), typed(name), (json!({"type":"key","name":"Enter","shift":true}), 0.5)];
    assert!(run(&[&first, &second], &star("First")).is_empty());
    assert!(run(&[&second], &[ctrl("p")]).is_empty(), "the starred provider is unavailable");
    assert!(run(&[&second], &star("Second")).is_empty());
    assert_eq!(run(&[&older], &[ctrl("p")]), [json!({"model":older["id"]})]);
    // An older host would switch to the first match, even when the second one was picked.
    assert!(run(&[&first, &older], &[ctrl("l"), typed("Second"), key("Enter")]).is_empty());
    assert!(run(&[&older], &star("Second")).is_empty());
    assert_eq!(run(&[&first, &second], &[ctrl("p")]), [json!({"model":first["id"]})]);
}

#[test]
fn pinning_a_default_persists_without_switching_or_starring_and_can_be_cleared() {
    let dir = std::env::temp_dir().join(format!("drovx-check-chat-{}-pin", std::process::id()));
    std::fs::create_dir_all(dir.join(".config/drovx")).unwrap();
    // Inside the picker Alt+Enter pins, even if it cycles models outside the picker.
    std::fs::write(dir.join(".config/drovx/settings.json"), r#"{"keys":{"chat.follow_up":null,"chat.cycle_model":"alt+enter"}}"#).unwrap();
    let rec = idle_with_models("pin", &[]);
    let pick = |steps: &[(Value, f64)]| {
        let (script, end) = keys_script("pin", steps);
        let (code, stdout, tree) = check_in(&dir, &rec, &["--script", script.to_str().unwrap(), "--wait", &end.to_string()]);
        let _ = std::fs::remove_file(script);
        assert_eq!(code, 0, "{stdout}");
        assert!(actions(&stdout).is_empty(), "no model switch: {stdout}");
        let settings: Value = serde_json::from_slice(&std::fs::read(dir.join(".config/drovx/settings.json")).unwrap()).unwrap();
        assert!(settings["model_cycle"].is_null());
        (settings, tree)
    };
    let click = (json!({"type":"click","key":"pin:model:google/gemini-3-pro"}), 0.5);
    let (settings, tree) = pick(&[ctrl("l"), alt("Enter"), click]);
    assert_eq!(settings["default_model"], json!(["google", "gemini-3-pro"]));
    assert!(tree.contains("Clear default model for new panes"));
    assert!(tree.contains("Alt+Enter pins default") && !tree.contains("Alt+Enter cycles"));
    let (settings, tree) = pick(&[ctrl("l"), typed("gem"), alt("Enter")]);
    assert!(settings["default_model"].is_null() && !tree.contains("Clear default model for new panes"));
    let _ = std::fs::remove_file(rec);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ctrl_l_opens_the_model_picker_typing_filters_it_and_enter_picks() {
    let rec = idle_with_models("picker", &[]);
    let (_, tree) = play("picker-open", &rec, &[ctrl("l")]);
    in_order(&tree, &["Claude Sonnet 4", "anthropic", "GPT-4o mini", "openai", "Gemini 3 Pro", "google"]);
    let (_, tree) = play("picker-filter", &rec, &[ctrl("l"), typed("4o")]);
    assert!(tree.contains("model:openai/gpt-4o-mini") && !tree.contains("model:google/gemini-3-pro"), "narrowed to what is typed");
    let (stdout, tree) = play("picker-pick", &rec, &[typed("a draft"), ctrl("l"), typed("gem"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    assert_eq!(configs(&stdout), [json!({ "model": "google/gemini-3-pro" })], "{stdout}");
    assert!(!actions(&stdout).iter().any(|a| a["type"] == "chat/turnStarted"), "nothing sent to the agent");
    assert_eq!(composer_text(&tree), "a draft", "the draft is back once the picker closes");
}

#[test]
fn clicking_outside_the_model_picker_restores_the_draft_without_sending() {
    let rec = idle_with_models("picker-outside", &[]);
    // A final filter edit between press and release still belongs to the same picker.
    let click = (json!({ "type": "click", "key": "transcript-frame", "hold": 0.15 }), 0.06);
    let (stdout, tree) = play("picker-outside", &rec, &[typed("keep  this"), ctrl("l"), typed("gem"), click, key("Backspace")]);
    let _ = std::fs::remove_file(rec);
    assert_eq!(composer_text(&tree), "keep  this");
    assert!(!tree.contains("model:google/gemini-3-pro"));
    assert!(actions(&stdout).is_empty(), "{stdout}");
}

#[test]
fn clicking_the_filter_then_a_model_selects_it_once() {
    let rec = idle_with_models("picker-row", &[]);
    let click = |key: &str| (json!({ "type": "click", "key": key }), 0.5);
    let steps = [typed("draft"), click("model"), click("composer:check"), typed("gem"), click("model:google/gemini-3-pro")];
    let (stdout, tree) = play("picker-row", &rec, &steps);
    let _ = std::fs::remove_file(rec);
    assert_eq!(composer_text(&tree), "draft");
    assert_eq!(configs(&stdout), [json!({ "model": "google/gemini-3-pro" })], "{stdout}");
}

// A short window keeps Reuse in the part of the transcript that moves with the composer.
fn picker_reuse(name: &str, steps: &[(Value, f64)]) -> String {
    let rec = recording(name, "work.jsonl", None, &models_lines("ahp-chat:/x", "high"));
    let (script, end) = keys_script(name, steps);
    let (code, stdout, tree) = check_on(&rec, name, &["--size", "560x720", "--script", script.to_str().unwrap(), "--wait", &end.to_string()]);
    let _ = std::fs::remove_file(script);
    let _ = std::fs::remove_file(rec);
    assert_eq!(code, 0, "{stdout}");
    assert!(actions(&stdout).is_empty(), "{stdout}");
    tree
}

#[test]
fn clicking_reuse_while_filtering_still_adds_the_message_once() {
    // A one-point wobble makes Rune recheck the target under the pointer before release.
    for (name, filter) in [("picker-reuse", "ge"), ("picker-newline", "gem\n")] {
        let paste = (json!({ "paste": filter }), 0.5);
        let click = (json!({ "type": "drag", "key": "reuse:t2", "dx": 1, "dur": 0.17 }), 0.05);
        let tree = picker_reuse(name, &[typed("draft"), ctrl("l"), paste, click, key("Backspace")]);
        assert_eq!(composer_text(&tree), "draft\n\nNow run the benchmarks", "{name}");
    }
}

#[test]
fn dragging_off_reuse_lets_the_picker_grow_again() {
    // Release over the transcript, outside the window, or just off the button within one frame.
    for gesture in [
        vec![(json!({ "type": "drag", "key": "reuse:t2", "dx": -70, "dur": 0.17 }), 0.5)],
        vec![(json!({ "type": "drag", "key": "reuse:t2", "dx": 100, "dur": 0.17 }), 0.5)],
        vec![(json!({ "type": "down", "key": "reuse:t2" }), 0.01), (json!({ "type": "up", "x": 450, "y": 387 }), 0.5)],
    ] {
        let mut steps = vec![ctrl("l"), (json!({ "type": "type", "text": "ge" }), 1.01)];
        steps.extend(gesture);
        steps.extend([key("Backspace"), key("Backspace")]);
        let tree = picker_reuse("picker-drag", &steps);
        let tree: Value = serde_json::from_str(&tree).unwrap();
        let bottom = |key: &str| {
            let row = tree["elements"].as_array().unwrap().iter().find(|e| e["key"] == key).unwrap();
            let [_, top, _, height]: [f64; 4] = serde_json::from_value(row["rect"].clone()).unwrap();
            top + height
        };
        assert!(bottom("model:google/gemini-3-pro") <= bottom("picker-model"), "{steps:?}");
    }
}

#[test]
fn escape_closes_the_picker_and_arrows_move_in_it() {
    let rec = idle_with_models("picker-keys", &[]);
    let (stdout, tree) = play("picker-escape", &rec, &[ctrl("l"), key("Escape")]);
    assert!(configs(&stdout).is_empty() && !tree.contains("model:google/gemini-3-pro"), "closed, nothing picked");
    let (stdout, _) = play("picker-down", &rec, &[ctrl("l"), key("ArrowDown"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    assert_eq!(configs(&stdout), [json!({ "model": "openai/gpt-4o-mini" })], "{stdout}");
}

#[test]
fn shift_tab_cycles_the_thinking_level() {
    let rec = idle_with_models("thinking", &[]);
    let (stdout, _) = play("thinking", &rec, &[(json!({ "type": "key", "name": "Tab", "shift": true }), 0.5)]);
    let _ = std::fs::remove_file(&rec);
    assert_eq!(configs(&stdout), [json!({ "thinkingLevel": "off" })], "after the last level, the first: {stdout}");
}

/// The host's `/` completions: drovx's `/model`, then one of the agent's.
fn slash_items() -> Value {
    let item = |name: &str, description: &str, source: &str| {
        json!({ "insertText": format!("/{name} "), "rangeStart": 0, "rangeEnd": 1, "attachment": { "type": "simple", "label": format!("/{name}"), "displayKind": "command", "_meta": { "drovx/description": description, "drovx/source": source } } })
    };
    json!({ "jsonrpc": "2.0", "id": 100, "result": { "items": [item("model", "Pick the model the agent answers with", "drovx"), item("fix-tests", "Fix failing tests", "prompt")] } })
}

#[test]
fn slash_model_opens_the_picker_and_with_a_name_picks_it() {
    let rec = idle_with_models("slash-model", &[slash_items()]);
    let (stdout, tree) = play("slash-model-menu", &rec, &[typed("/mo"), key("Enter")]);
    assert!(actions(&stdout).is_empty(), "never sent to the agent: {stdout}");
    in_order(&tree, &["model:anthropic/claude-sonnet-4", "model:openai/gpt-4o-mini", "model:google/gemini-3-pro"]);
    assert_eq!(composer_text(&tree), "", "the picker's filter, empty");
    let (stdout, _) = play("slash-model-name", &rec, &[typed("/model gpt"), key("Enter")]);
    assert_eq!(actions(&stdout), [json!({ "type": "chat/configChanged", "config": { "model": "openai/gpt-4o-mini" } })], "{stdout}");
    // A name that matches more than one model opens the picker on them.
    let (stdout, tree) = play("slash-model-many", &rec, &[typed("/model g"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    assert!(actions(&stdout).is_empty(), "{stdout}");
    assert!(tree.contains("model:openai/gpt-4o-mini") && tree.contains("model:google/gemini-3-pro"), "the picker on the two");
    assert!(!tree.contains("model:anthropic/claude-sonnet-4"), "not on the others");
}

#[test]
fn slash_model_matches_user_names_not_escaped_host_ids() {
    let mut lines = models_lines("ahp-chat:/x", "high");
    lines[0]["params"]["action"]["agents"][0]["models"].as_array_mut().unwrap().extend([
        json!({"id":"team/server/m","name":"First","provider":"pi","vendor":"team"}),
        json!({"id":"team%2Fserver/m","name":"Second","provider":"pi","vendor":"team/server"}),
        json!({"id":"team%252Fserver/m","name":"Third","provider":"pi","vendor":"team%2Fserver"}),
    ]);
    let rec = recording("model-ids", "conversation.jsonl", None, &lines);
    let (stdout, tree) = play("model-ambiguous", &rec, &[typed("/model team/server/m"), key("Enter")]);
    assert!(actions(&stdout).is_empty(), "two matching providers: {stdout}");
    in_order(&tree, &["picker-model", "First", "Second"]);
    let (stdout, _) = play("model-percent", &rec, &[typed("/model team%2Fserver/m"), key("Enter")]);
    let _ = std::fs::remove_file(rec);
    assert_eq!(configs(&stdout), [json!({"model":"team%252Fserver/m"})]);
}

#[test]
fn the_model_and_thinking_keys_rebind_in_settings_json() {
    let dir = std::env::temp_dir().join(format!("drovx-check-chat-{}-rebind-model", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".config/drovx")).unwrap();
    std::fs::write(dir.join(".config/drovx/settings.json"), r#"{ "keys": { "chat.model": "alt+m", "chat.cycle_model": "alt+p", "chat.thinking": "ctrl+t" } }"#).unwrap();
    let rec = idle_with_models("rebind-model", &[]);
    let (script, end) = keys_script("rebind-model", &[ctrl("t"), ctrl("p"), alt("p"), alt("m"), typed("gem"), key("Enter")]);
    let wait = format!("{}", end + 1.0);
    let (code, stdout, _) = check_in(&dir, &rec, &["--script", script.to_str().unwrap(), "--wait", &wait]);
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&rec);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(configs(&stdout), [json!({ "thinkingLevel": "off" }), json!({ "model": "openai/gpt-4o-mini" }), json!({ "model": "google/gemini-3-pro" })], "{stdout}");
}

// ---- Conversations: the menu, new, resume, fork, compact ---------------------------------------

fn ctrl_shift(name: &str) -> (Value, f64) {
    (json!({ "type": "key", "name": name, "ctrl": true, "shift": true }), 0.5)
}

/// drovx's own conversation actions among what the chat sent.
fn drovx_actions(stdout: &str) -> Vec<Value> {
    actions(stdout).into_iter().filter(|a| a["type"].as_str().is_some_and(|t| t.starts_with("drovx/"))).collect()
}

const OLDER: &str = "01a26000-0000-7000-8000-00000000000a";

/// The host's answer to `listSessions`: two of the folder's conversations, newest first.
fn conversations_listed() -> Value {
    let item = |id: &str, title: &str, at: &str, messages: i64, current: bool| {
        json!({ "provider": "pi", "title": title, "status": 1, "resource": format!("file:///s/{id}.jsonl"), "createdAt": at, "modifiedAt": at,
                "_meta": { "drovx/conversation": id, "drovx/messages": messages, "drovx/current": current } })
    };
    json!({ "jsonrpc": "2.0", "id": 101, "result": { "items": [
        item("01a26000-0000-7000-8000-00000000000b", "Crate rename", "2026-12-05T09:01:00Z", 2, true),
        item(OLDER, "fix the build", "2026-12-01T09:03:00Z", 4, false),
    ] } })
}

/// An action of the idle conversation's host (`conversation.jsonl`, chat `ahp-chat:/x`).
fn idle_action(seq: u64, action: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": "action", "params": { "channel": "ahp-chat:/x", "serverSeq": seq, "action": action } })
}

#[test]
fn ctrl_shift_m_opens_the_conversation_menu_and_new_starts_a_new_one() {
    let rec = fixture("conversation.jsonl");
    let (stdout, tree) = play("menu-open", &rec, &[ctrl_shift("m")]);
    in_order(&tree, &["New conversation", "Resume", "Fork", "Compact", "Tree"]);
    assert!(actions(&stdout).is_empty(), "{stdout}");
    let (stdout, tree) = play("menu-new", &rec, &[typed("a draft"), ctrl_shift("m"), key("Enter")]);
    assert_eq!(actions(&stdout), [json!({ "type": "drovx/newConversation" })], "never a prompt: {stdout}");
    assert_eq!(composer_text(&tree), "a draft", "the draft is back once the menu closes");
    let (stdout, tree) = play("menu-escape", &rec, &[ctrl_shift("m"), key("Escape")]);
    assert!(actions(&stdout).is_empty() && !tree.contains("New conversation"), "closed, nothing done");
}

#[test]
fn resume_lists_the_folders_conversations_and_switches_to_the_one_picked() {
    let rec = recording("resume", "conversation.jsonl", None, &[conversations_listed()]);
    let (stdout, tree) = play("resume-list", &rec, &[ctrl_shift("m"), key("ArrowDown"), key("Enter")]);
    assert!(sends(&stdout).iter().any(|m| m["method"] == "listSessions"), "asks the host: {stdout}");
    in_order(&tree, &["Crate rename", "2 messages", "fix the build", "4 messages"]);
    assert!(tree.contains(" ago"), "the last activity");
    let (stdout, _) = play("resume-pick", &rec, &[ctrl_shift("m"), key("ArrowDown"), key("Enter"), key("ArrowDown"), key("Enter")]);
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/resumeConversation", "conversation": OLDER })], "{stdout}");
    // `/resume NAME` opens the list on what NAME matches.
    let (stdout, tree) = play("resume-slash", &rec, &[typed("/resume fix"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    assert!(actions(&stdout).is_empty(), "{stdout}");
    assert!(tree.contains("fix the build") && !tree.contains("Crate rename"), "the list on what was typed");
}

#[test]
fn fork_lists_leos_messages_and_forks_from_the_one_picked() {
    let rec = fixture("conversation.jsonl");
    let (stdout, tree) = play("fork-pick", &rec, &[ctrl_shift("m"), key("ArrowDown"), key("ArrowDown"), key("Enter"), key("Enter")]);
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/forkConversation", "turnId": "t1" })], "{stdout}");
    assert_eq!(composer_text(&tree), "Give me a tour of this repo", "the message forked from, to edit and send again");
    // From the message itself.
    let script = clicks(&["fork:t1"]);
    let (code, stdout, _) = check_on(&rec, "fork-button", &["--script", script.to_str().unwrap()]);
    let _ = std::fs::remove_file(&script);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/forkConversation", "turnId": "t1" })], "{stdout}");
}

#[test]
fn compact_takes_optional_instructions() {
    let rec = fixture("conversation.jsonl");
    let (stdout, _) = play("compact-menu", &rec, &[ctrl_shift("m"), key("ArrowUp"), key("ArrowUp"), key("Enter"), typed("Keep the API notes"), key("Enter")]);
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/compactConversation", "instructions": "Keep the API notes" })], "{stdout}");
    let (stdout, _) = play("compact-slash", &rec, &[typed("/compact focus on the tests"), key("Enter")]);
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/compactConversation", "instructions": "focus on the tests" })], "{stdout}");
    assert!(!actions(&stdout).iter().any(|a| a["type"] == "chat/turnStarted"));
}

#[test]
fn a_compaction_shows_while_it_runs_then_what_it_saved_or_why_it_failed() {
    let at = |state: Value| idle_action(900, json!({ "type": "drovx/compactions", "compactions": [state] }));
    let rec = recording("compacting", "conversation.jsonl", None, &[at(json!({ "id": "c1", "turns": 1, "state": "running", "reason": "manual" }))]);
    let (_, tree) = play("compacting", &rec, &[]);
    in_order(&tree, &["Give me a tour of this repo", "Compacting the conversation"]);
    let done = json!({ "id": "c1", "turns": 1, "state": "done", "reason": "manual", "tokensBefore": 150000, "tokensAfter": 32000, "summary": "The user toured the repo." });
    let rec = recording("compacted", "conversation.jsonl", None, &[at(done)]);
    let (_, tree) = play("compacted", &rec, &[]);
    in_order(&tree, &["Give me a tour of this repo", "Compacted", "150k \u{2192} 32k tokens"]);
    assert!(!tree.contains("The user toured the repo."), "the summary opens on demand");
    let script = clicks(&["compaction:c1"]);
    let (code, stdout, tree) = check_on(&rec, "compacted-open", &["--script", script.to_str().unwrap()]);
    let _ = std::fs::remove_file(&script);
    assert_eq!(code, 0, "{stdout}");
    assert!(tree.contains("The user toured the repo."), "the summary, opened");
    let rec = recording("compact-failed", "conversation.jsonl", None, &[at(json!({ "id": "c1", "turns": 1, "state": "failed", "error": "No API key for anthropic" }))]);
    let (_, tree) = play("compact-failed", &rec, &[]);
    in_order(&tree, &["Compaction failed", "No API key for anthropic", "copy:error:compaction:c1"]);
}

// ---- The tree -----------------------------------------------------------------------------------

/// The host's answer to `drovx/conversationTree`: the tour, then two branches after it, the
/// conversation on the second (`try tabs`).
fn tree_listed() -> Value {
    let row = |id: &str, text: &str, depth: u64, on: bool| json!({ "entryId": id, "text": text, "depth": depth, "onPath": on, "here": on && depth > 0, "label": null, "at": 1 });
    json!({ "jsonrpc": "2.0", "id": 102, "result": { "items": [
        row("u1", "Give me a tour of this repo", 0, true), row("u2", "try spaces", 1, false), row("u3", "try tabs", 1, true),
    ] } })
}

/// [`play`] with `dir` as the check's home, which keeps its settings between runs (not its state:
/// the draft starts empty).
fn play_in(dir: &Path, name: &str, recording: &Path, steps: &[(Value, f64)]) -> (String, String) {
    let _ = std::fs::remove_dir_all(dir.join("state"));
    let (script, end) = keys_script(name, steps);
    let wait = format!("{}", end + 1.0);
    let (code, stdout, tree) = check_in(dir, recording, &["--script", script.to_str().unwrap(), "--wait", &wait]);
    let _ = std::fs::remove_file(&script);
    assert_eq!(code, 0, "{stdout}");
    (stdout, tree)
}

fn shift_enter() -> (Value, f64) {
    (json!({ "type": "key", "name": "Enter", "shift": true }), 0.5)
}

#[test]
fn tree_lists_leos_messages_on_every_branch_and_asks_what_to_do_with_the_one_left() {
    let rec = recording("tree", "conversation.jsonl", None, &[tree_listed()]);
    let (stdout, tree) = play("tree-list", &rec, &[typed("/tree"), key("Enter")]);
    assert!(sends(&stdout).iter().any(|m| m["method"] == "drovx/conversationTree"), "asks the host: {stdout}");
    in_order(&tree, &["Give me a tour of this repo", "try spaces", "try tabs"]);
    assert!(actions(&stdout).is_empty(), "{stdout}");
    // Up from the last message on its branch, then Enter: what to do with the branch left.
    let (stdout, tree) = play("tree-ask", &rec, &[typed("/tree"), key("Enter"), key("ArrowUp"), key("Enter")]);
    assert!(drovx_actions(&stdout).is_empty(), "nothing yet: {stdout}");
    in_order(&tree, &["No summary", "Summarize the branch you leave", "Summarize it, saying what to keep", "Remember my choice"]);
    let (stdout, tree) = play("tree-none", &rec, &[typed("/tree"), key("Enter"), key("ArrowUp"), key("Enter"), key("Enter")]);
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/treeConversation", "entryId": "u2" })], "{stdout}");
    assert_eq!(composer_text(&tree), "try spaces", "the message gone back to, to edit and send again");
    assert!(tree.contains("Going back"), "on its way until the host says");
    // A summary keeping what Leo says.
    let (stdout, tree) = play("tree-instructions", &rec, &[
        typed("/tree"), key("Enter"), key("Enter"), key("ArrowDown"), key("ArrowDown"), key("Enter"), typed("keep the plan"), key("Enter"),
    ]);
    let _ = std::fs::remove_file(&rec);
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/treeConversation", "entryId": "u3", "summarize": true, "instructions": "keep the plan" })], "{stdout}");
    assert!(tree.contains("Summarizing the branch you leave"), "{tree}");
}

#[test]
fn tree_remembers_what_to_do_with_the_branch_left_and_shift_enter_asks_again() {
    let dir = std::env::temp_dir().join(format!("drovx-check-chat-{}-tree-remember", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rec = recording("tree-remember", "conversation.jsonl", None, &[tree_listed()]);
    // Remember my choice, then Summarize.
    let (stdout, _) = play_in(&dir, "tree-remember", &rec, &[typed("/tree"), key("Enter"), key("Enter"), key("ArrowUp"), key("Enter"), key("ArrowDown"), key("ArrowDown"), key("Enter")]);
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/treeConversation", "entryId": "u3", "summarize": true })], "{stdout}");
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(".config/drovx/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["tree_summary"], "summarize");
    // Next time, no question; the list says what Enter does.
    let (stdout, _) = play_in(&dir, "tree-remembered", &rec, &[typed("/tree"), key("Enter"), key("ArrowUp"), key("Enter")]);
    assert_eq!(drovx_actions(&stdout), [json!({ "type": "drovx/treeConversation", "entryId": "u2", "summarize": true })], "{stdout}");
    let (_, tree) = play_in(&dir, "tree-hint", &rec, &[typed("/tree"), key("Enter")]);
    assert!(tree.contains("the branch you leave: summarized"), "{tree}");
    let (stdout, tree) = play_in(&dir, "tree-ask-again", &rec, &[typed("/tree"), key("Enter"), shift_enter()]);
    let _ = std::fs::remove_file(&rec);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(drovx_actions(&stdout).is_empty(), "{stdout}");
    assert!(tree.contains("Remember my choice"), "the question, after all");
}

#[test]
fn a_branchs_summary_shows_where_it_was_made() {
    let summary = json!({ "id": "b1", "turns": 1, "state": "done", "kind": "branch", "summary": "Tried spaces; the user preferred tabs." });
    let rec = recording("branch-summary", "conversation.jsonl", None, &[idle_action(900, json!({ "type": "drovx/compactions", "compactions": [summary] }))]);
    let (_, tree) = play("branch-summary", &rec, &[]);
    in_order(&tree, &["Give me a tour of this repo", "Summary of the branch you left"]);
    assert!(!tree.contains("Tried spaces"), "the summary opens on demand");
    let script = clicks(&["compaction:b1"]);
    let (code, stdout, tree) = check_on(&rec, "branch-summary-open", &["--script", script.to_str().unwrap()]);
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&rec);
    assert_eq!(code, 0, "{stdout}");
    assert!(tree.contains("Tried spaces; the user preferred tabs."), "{tree}");
}

/// The host's `/` completions: drovx's own commands, then one of the agent's.
fn conversation_slash_items() -> Value {
    let item = |name: &str, description: &str, source: &str| {
        json!({ "insertText": format!("/{name} "), "rangeStart": 0, "rangeEnd": 1, "attachment": { "type": "simple", "label": format!("/{name}"), "displayKind": "command", "_meta": { "drovx/description": description, "drovx/source": source } } })
    };
    json!({ "jsonrpc": "2.0", "id": 100, "result": { "items": [
        item("new", "Start a new conversation", "drovx"), item("resume", "Resume one of this folder's conversations", "drovx"),
        item("fork", "Start a new conversation from one of your messages", "drovx"), item("compact", "Compact the conversation", "drovx"),
        item("fix-tests", "Fix failing tests", "prompt"),
    ] } })
}

#[test]
fn slash_new_runs_drovxs_action_and_never_reaches_the_agent() {
    let rec = recording("slash-new", "conversation.jsonl", None, &[conversation_slash_items(), conversations_listed()]);
    let (_, tree) = play("slash-new-menu", &rec, &[typed("/")]);
    in_order(&tree, &["/new", "Start a new conversation", "drovx", "/resume", "/fork", "/compact", "/fix-tests"]);
    let (stdout, _) = play("slash-new", &rec, &[typed("/ne"), key("Enter")]);
    assert_eq!(actions(&stdout), [json!({ "type": "drovx/newConversation" })], "the action, not a chat/turnStarted: {stdout}");
    let (stdout, tree) = play("slash-resume", &rec, &[typed("/res"), key("Enter")]);
    assert!(actions(&stdout).is_empty(), "{stdout}");
    in_order(&tree, &["Crate rename", "fix the build"]);
    let (stdout, tree) = play("slash-fork", &rec, &[typed("/fo"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    assert!(actions(&stdout).is_empty(), "{stdout}");
    assert!(tree.contains("forkrow:t1"), "Leo's messages to fork from");
}

fn failed_reply(name: &str, message: &str) -> PathBuf {
    recording(name, "conversation.jsonl", Some("chat/turnStarted"), &[host_action(3, json!({
        "type": "chat/error", "turnId": "t1", "duration": 5,
        "part": { "kind": "error", "error": { "errorType": "agent", "message": message } }
    }))])
}

#[test]
fn a_chat_error_can_be_selected_and_copied_without_the_composer_taking_focus_back() {
    let rec = failed_reply("select-error", "The model is temporarily unavailable. Retry later.");
    let (_, tree) = play("select-error", &rec, &[
        (json!({ "type": "drag", "key": "error-text:t1:0", "dx": -90, "dur": 0.3 }), 0.6),
        (json!({ "type": "secondary-click", "key": "error-text:t1:0" }), 0.2),
    ]);
    let _ = std::fs::remove_file(rec);
    let tree: Value = serde_json::from_str(&tree).unwrap();
    let copy = &tree["popupMenu"]["items"][0];
    assert_eq!(copy["id"], "copy");
    assert_eq!(copy["enabled"], true, "selection lost: {copy}");
}

#[test]
fn login_opens_a_terminal_beside_the_chat_without_sending_a_prompt() {
    let offer = idle_action(900, json!({ "type":"drovx/agent", "state":"exited", "message":"Log in to Pi", "login":{"id":"offer", "provider":"anthropic"} }));
    let rec = recording("login", "conversation.jsonl", None, &[offer]);
    let (stdout, tree) = play("login", &rec, &[(json!({ "type":"click", "key":"pi-login" }), 0.2)]);
    let _ = std::fs::remove_file(rec);
    in_order(&tree, &["Needs you", "anthropic: Log in to Pi", "Log in"]);
    assert!(stdout.contains("chat opens a Pi login beside check"), "{stdout}");
    assert!(actions(&stdout).is_empty(), "{stdout}");
}

#[test]
fn a_chat_error_explains_expired_anthropic_login_and_keeps_the_full_error() {
    let message = "OAuth refresh failed for anthropic: HTTP request failed. status=400; body={\"error\":\"invalid_grant\",\"error_description\":\"Refresh token expired\"}\n    at postJson (anthropic.js:75)";
    let rec = failed_reply("expired", message);
    let (_, tree) = play("expired", &rec, &[
        (json!({ "type": "click", "key": "details:t1:0" }), 0.3),
        (json!({ "type": "click", "key": "copy:error:t1:0" }), 0.1),
    ]);
    let _ = std::fs::remove_file(rec);
    assert!(tree.contains("pi auth login anthropic"));
    // `check` has no clipboard backend to acknowledge the write.
    assert!(!tree.contains("Copied"));
    assert!(tree.contains(&json!(message).to_string()));
}

#[test]
fn reload_runs_in_the_chat_and_says_how_it_went() {
    let rec = fixture("conversation.jsonl");
    let (stdout, tree) = play("reload", &rec, &[typed("/reload"), key("Enter")]);
    assert_eq!(actions(&stdout), [json!({ "type": "drovx/reloadAgent" })], "never a prompt: {stdout}");
    assert!(tree.contains("Reloading extensions, skills and prompt templates"), "on its way until the host says: {tree}");
    assert_eq!(composer_text(&tree), "");
    // While the agent works: refused here, with why.
    let rec = working("reload-working", &[]);
    let (stdout, tree) = play("reload-working", &rec, &[typed("/reload"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    assert!(actions(&stdout).is_empty(), "{stdout}");
    assert!(tree.contains("The agent is working; stop it or wait for it to finish"), "{tree}");
    // The host's answer (as the recording's client: drovx-recording-check): reloaded, or why not.
    let answer = |why: Option<&str>| {
        let mut a = idle_action(900, json!({ "type": "drovx/reloadAgent" }));
        a["params"]["origin"] = json!({ "clientId": "drovx-recording-check", "clientSeq": 1 });
        if let Some(why) = why {
            a["params"]["rejectionReason"] = json!(why);
        }
        a
    };
    let rec = recording("reloaded", "conversation.jsonl", None, &[answer(None)]);
    let (_, tree) = play("reloaded", &rec, &[]);
    let _ = std::fs::remove_file(&rec);
    assert!(tree.contains("Reloaded extensions, skills and prompt templates"), "{tree}");
    let rec = recording("reload-failed", "conversation.jsonl", None, &[answer(Some("The agent could not reload: Wait for compaction to finish before reloading."))]);
    let (_, tree) = play("reload-failed", &rec, &[]);
    let _ = std::fs::remove_file(&rec);
    in_order(&tree, &["The agent could not reload: Wait for compaction to finish before reloading.", "copy:error:notice"]);
    assert!(!tree.contains("Reloaded extensions"), "{tree}");
}

#[test]
fn refused_actions_and_errors_show_in_the_chat() {
    // While the agent works: refused here, with why.
    let rec = working("refuse-working", &[]);
    let (stdout, tree) = play("refuse-working", &rec, &[typed("/new"), key("Enter"), ctrl_shift("m"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    assert!(drovx_actions(&stdout).is_empty(), "{stdout}");
    assert!(tree.contains("The agent is working; stop it or wait for it to finish"), "{tree}");
    // The host refused one (as the recording's client: drovx-recording-check).
    let mut refused = idle_action(900, json!({ "type": "drovx/resumeConversation", "conversation": "gone" }));
    refused["params"]["origin"] = json!({ "clientId": "drovx-recording-check", "clientSeq": 1 });
    refused["params"]["rejectionReason"] = json!("No conversation gone in this folder");
    let rec = recording("refuse-host", "conversation.jsonl", None, &[refused]);
    let (_, tree) = play("refuse-host", &rec, &[]);
    let _ = std::fs::remove_file(&rec);
    in_order(&tree, &["No conversation gone in this folder", "copy:error:notice"]);
}

/// The height of the text in `tree` that contains `words`, in the picker row `row`.
fn text_height(tree: &str, row: &str, words: &str) -> f64 {
    let tree: Value = serde_json::from_str(tree).unwrap();
    let found = tree["elements"].as_array().unwrap().iter().find(|e| {
        e["role"] == "text" && e["path"].as_str().is_some_and(|p| p.contains(&format!("/{row}/"))) && e.to_string().contains(words)
    });
    found.unwrap_or_else(|| panic!("no {words:?} in {row}")) ["rect"][3].as_f64().unwrap()
}

#[test]
fn resume_shows_a_skill_calls_prompt_and_the_picked_row_shows_more_of_it() {
    let long = "https://github.com/lbise/drovx/issues/2 Also add a panel to the settings menu for the existing keymaps, in addition to the settings, so I can see every shortcut at a glance";
    let item = |id: &str, title: &str, skill: Option<&str>, prompt: &str| {
        json!({ "provider": "pi", "title": title, "status": 1, "resource": format!("file:///s/{id}.jsonl"), "createdAt": "2026-12-05T09:01:00Z", "modifiedAt": "2026-12-05T09:01:00Z",
                "_meta": { "drovx/conversation": id, "drovx/messages": 2, "drovx/current": false, "drovx/skill": skill, "drovx/prompt": prompt } })
    };
    let listed = json!({ "jsonrpc": "2.0", "id": 101, "result": { "items": [
        item("a", long, Some("implement"), long),
        item("b", "Crate rename", None, "rename the crate and update every path in the workspace"),
    ] } });
    let rec = recording("resume-skill", "conversation.jsonl", None, &[listed]);
    let open = [ctrl_shift("m"), key("ArrowDown"), key("Enter")];
    let (_, tree) = play("resume-skill", &rec, &open);
    in_order(&tree, &["skill:implement", "https://github.com/lbise/drovx/issues/2", "Crate rename"]);
    assert!(text_height(&tree, "conversation:a", "issues/2") > 30., "the picked row shows the prompt on several lines");
    let drawn = |tree: &str, words: &str| serde_json::from_str::<Value>(tree).unwrap()["elements"].as_array().unwrap().iter().any(|e| e["role"] == "text" && e.to_string().contains(words));
    assert!(!drawn(&tree, "rename the crate and update"), "a named one's prompt shows once picked");
    let (_, tree) = play("resume-skill-down", &rec, &[open[0].clone(), open[1].clone(), open[2].clone(), key("ArrowDown")]);
    let _ = std::fs::remove_file(&rec);
    assert!(text_height(&tree, "conversation:a", "issues/2") < 30., "back to one line");
    assert!(drawn(&tree, "rename the crate and update every path in the workspace"), "under its name");
}

#[test]
fn fork_shows_a_skill_calls_prompt_not_the_skills_text() {
    let turn = idle_action(900, json!({ "type": "chat/turnStarted", "turnId": "t2", "startedAt": "2026-12-12T10:00:00Z",
        "message": { "text": "<skill name=\"implement\" location=\"/s/SKILL.md\">\nImplement the work.\n</skill>\n\nhttps://github.com/lbise/drovx/issues/9", "origin": { "kind": "user" } } }));
    let rec = recording("fork-skill", "conversation.jsonl", None, &[turn, idle_action(901, json!({ "type": "chat/turnComplete", "turnId": "t2", "duration": 5 }))]);
    let (_, tree) = play("fork-skill", &rec, &[typed("/fork"), key("Enter")]);
    let _ = std::fs::remove_file(&rec);
    let tree_v: Value = serde_json::from_str(&tree).unwrap();
    let row: Vec<String> = tree_v["elements"].as_array().unwrap().iter().filter(|e| e["path"].as_str().is_some_and(|p| p.contains("/forkrow:t2/"))).map(|e| e.to_string()).collect();
    let row = row.join(" ");
    assert!(row.contains("skill:implement") && row.contains("issues/9"), "{row}");
    assert!(!row.contains("Implement the work"), "{row}");
}

// ---- The agent's questions ---------------------------------------------------------------------

/// The `chat/inputCompleted` actions the chat sent.
fn completions(stdout: &str) -> Vec<Value> {
    actions(stdout).into_iter().filter(|a| a["type"] == "chat/inputCompleted").collect()
}

/// The ask recording up to its first question (an ask of two, still open) with `extra` after
/// it: the questions of turn 3 replaced by `extra`'s, when given.
fn asked(name: &str, extra: &[Value]) -> PathBuf {
    if extra.is_empty() {
        return fixture("ask.jsonl");
    }
    recording(name, "ask.jsonl", Some("\"Ship it\""), extra)
}

/// A host's line asking `request` in turn 3.
fn ask_line(seq: u64, request: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": "action", "params": { "channel": "ahp-chat:/x", "serverSeq": seq, "action": { "type": "chat/inputRequested", "request": request } } })
}

#[test]
fn keyboard_viewer_shows_source_pixels_on_a_scaled_display() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let rec = dir.path().join("detail.jsonl");
    let stripes = image::RgbaImage::from_fn(3072, 64, |x, _| {
        if x % 2 == 0 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) }
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    stripes.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(bytes.into_inner());
    let mut rows: Vec<Value> = std::fs::read_to_string(fixture("conversation.jsonl")).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    rows[3]["params"]["action"]["content"] = format!("![detail](data:image/png;base64,{data})").into();
    rows.drain(4..rows.len() - 1);
    std::fs::write(&rec, rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    let (script, end) = keys_script("viewer", &[
        typed("draft"), ctrl_shift("m"), typed("image"), key("Enter"), key("Enter"),
        (json!({"type":"click", "key":"viewer:check:actual"}), 0.5),
    ]);
    let (code, stdout, tree) = check_in(dir.path(), &rec, &["--size", "920x680", "--script", script.to_str().unwrap(), "--wait", &end.to_string()]);
    let _ = std::fs::remove_file(script);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(composer_text(&tree), "draft");
    assert!(tree.contains("3072 × 64") && !tree.contains("base64"));
    let tree: Value = serde_json::from_str(&tree).unwrap();
    let stage = tree["elements"].as_array().unwrap().iter().find(|e| e["key"] == "viewer:check:stage").unwrap();
    let r = &stage["rect"];
    let center = |i: usize| (2. * r[i].as_f64().unwrap() + r[i+2].as_f64().unwrap()) as u32;
    let (x, y) = (center(0), center(1));
    let png = image::open(dir.path().join("chat.png")).unwrap().to_rgb8();
    let mut pair = [png.get_pixel(x, y).0, png.get_pixel(x + 1, y).0];
    pair.sort();
    assert_eq!(pair, [[0, 0, 255], [255, 0, 0]], "adjacent screen pixels, not a scaled preview");
}

#[test]
fn markdown_images_render_in_order_in_replies_context_and_options() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("images.jsonl");
    let picture = |colour, w, h| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(w, h, image::Rgba(colour)).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()))
    };
    let red = picture([255, 0, 0, 255], 32, 16);
    let blue = picture([0, 0, 255, 255], 48, 16);
    let mut rows: Vec<Value> = std::fs::read_to_string(fixture("ask.jsonl")).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let reply = rows.iter_mut().find(|r| r["params"]["action"]["partId"] == "t2-m2-0").unwrap();
    reply["params"]["action"]["content"] = format!("Before ![reply]({red}) After").into();
    let question = &mut rows.last_mut().unwrap()["params"]["action"]["request"]["questions"][0];
    question["message"] = format!("Context ![example]({blue})").into();
    question["options"][0]["description"] = format!("A ![first]({red})").into();
    question["options"][1]["description"] = format!("B ![second]({blue})").into();
    std::fs::write(&path, rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    let (code, stdout, tree) = check_in(dir.path(), &path, &["--size", "340x1500", "--wait", "0.6"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(!tree.contains("base64"));
    let tree: Value = serde_json::from_str(&tree).unwrap();
    let pixels = image::open(dir.path().join("chat.png")).unwrap().to_rgb8();
    let mut top = 0.;
    for (label, width) in [("reply", 32.), ("example", 48.), ("first", 32.), ("second", 48.)] {
        let pic = tree["elements"].as_array().unwrap().iter().find(|e| e["role"] == "image" && e["label"] == label).unwrap_or_else(|| panic!("missing {label}"));
        let rect = &pic["rect"];
        assert_eq!((rect[2].as_f64(), rect[3].as_f64()), (Some(width), Some(16.)), "{label}: {rect}");
        assert!(rect[1].as_f64().unwrap() > top);
        top = rect[1].as_f64().unwrap();
        let x = rect[0].as_f64().unwrap() + width / 2.;
        let pixel = pixels.get_pixel((x * 2.) as u32, ((top + 8.) * 2.) as u32);
        assert_eq!(pixel.0, if width == 32. { [255, 0, 0] } else { [0, 0, 255] }, "{label}");
    }
    // A larger preview pushes QA below the bottom of the question scroller.
    let tall = picture([0, 0, 255, 255], 160, 180);
    rows.last_mut().unwrap()["params"]["action"]["request"]["questions"][0]["options"][1]["description"] = format!("![second]({tall})").into();
    std::fs::write(&path, rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    let narrow = ["--size", "340x740"];
    let click = (json!({"type": "click", "key": "option:q0:0"}), 0.5);
    let scroll = (json!({"type": "wheel", "key": "option:q0:1", "dy": -250}), 0.5);
    let qa = (json!({"type": "click", "key": "option:q1:1"}), 0.5);
    let (stdout, _) = play_with("pictures-submit", &path, &[click, scroll, qa, key("1"), typed("today"), key("Enter")], &narrow);
    let sent = completions(&stdout);
    assert_eq!(sent[0]["answers"]["q0"]["value"]["value"], "0");
    assert_eq!(sent[0]["answers"]["q1"]["value"]["value"].as_array().unwrap().len(), 2);
    assert_eq!(sent[0]["answers"]["q1"]["value"]["freeformValues"], json!(["today"]));
    let (stdout, _) = play_with("pictures-dismiss", &path, &[key("Escape")], &narrow);
    assert_eq!(completions(&stdout)[0]["response"], "decline");
}

#[test]
fn an_open_question_is_a_card_over_the_composer_and_the_agent_needs_you() {
    let (code, stdout, tree) = check_on(&fixture("ask.jsonl"), "ask-render", &[]);
    assert_eq!(code, 0, "{stdout}");
    in_order(&tree, &["Needs you", "Ship it", "The agent asks 2 questions", "Where should I ship it?", "production has a freeze", "Staging", "Recommended", "Deploy now, try it there", "Production", "Who should hear about it?", "Pick any", "QA", "They test staging builds", "Dismiss", "Answer"]);
    assert!(stdout.lines().all(|l| !l.contains("chat sends")), "nothing sent unasked: {stdout}");
}

#[test]
fn an_answered_ask_reads_as_the_questions_then_the_answer_and_a_dismissed_one_says_so() {
    let (_, tree) = play("ask-history", &fixture("ask.jsonl"), &[]);
    in_order(&tree, &[
        "Set up the cache's database", "1. Which database should the cache use?", "2. Which checks should run before each commit?",
        "1. Postgres — and keep it on this machine", "2. Lint, Tests", "Postgres it is",
        "Clean the build folder", "Delete build/?", "You dismissed the questions.", "Left it alone.",
    ]);
}

#[test]
fn number_keys_pick_words_comment_and_enter_sends_the_answers() {
    // 1: Staging (on to question 2); 2: QA; up, back to question 1; words for it; Enter.
    let (stdout, tree) = play("ask-keys", &fixture("ask.jsonl"), &[key("1"), key("2"), key("ArrowUp"), typed("after lunch"), key("Enter")]);
    let sent = completions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0]["requestId"], "ask-a2");
    assert_eq!(sent[0]["response"], "accept");
    assert_eq!(sent[0]["answers"]["q0"], json!({ "state": "submitted", "value": { "kind": "selected", "value": "0", "freeformValues": ["after lunch"] } }));
    assert_eq!(sent[0]["answers"]["q1"], json!({ "state": "submitted", "value": { "kind": "selected-many", "value": ["1"] } }));
    assert!(!tree.contains("Deploy now, try it there"), "the card goes once answered");
}

#[test]
fn words_alone_answer_and_a_missing_choice_is_named() {
    // Question 1 needs an option or words: Enter says so; then words alone answer it.
    let (stdout, tree) = play("ask-words", &fixture("ask.jsonl"), &[key("Enter"), typed("Ask QA first")]);
    assert!(completions(&stdout).is_empty(), "{stdout}");
    assert!(tree.contains("Answer \\\"Where should I ship it?\\\" first"), "says which question");
    let (stdout, _) = play("ask-words2", &fixture("ask.jsonl"), &[typed("Ask QA first"), key("Enter")]);
    let sent = completions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0]["answers"]["q0"]["value"], json!({ "kind": "selected", "value": "", "freeformValues": ["Ask QA first"] }));
    assert_eq!(sent[0]["answers"]["q1"]["value"], json!({ "kind": "selected-many", "value": [] }));
}

#[test]
fn escape_dismisses_the_questions() {
    let (stdout, tree) = play("ask-dismiss", &fixture("ask.jsonl"), &[key("Escape")]);
    let sent = completions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0], json!({ "type": "chat/inputCompleted", "requestId": "ask-a2", "response": "decline" }));
    assert!(!tree.contains("Deploy now, try it there"), "the card goes");
}

#[test]
fn a_single_choice_dialog_is_answered_by_its_number_and_a_confirm_by_yes_or_no() {
    let select = json!({ "id": "dialog-ui-1", "questions": [{ "kind": "single-select", "id": "answer", "title": "Allow rm -rf build?", "message": "", "required": true,
        "options": [{ "id": "0", "label": "Allow" }, { "id": "1", "label": "Block" }] }] });
    let (stdout, tree) = play("ask-select", &asked("select", &[ask_line(90, select.clone())]), &[]);
    assert!(stdout.lines().all(|l| !l.contains("chat sends")));
    in_order(&tree, &["Allow rm -rf build?", "Allow", "Block", "A pick answers"]);
    assert!(!tree.contains("\"Answer\""), "a pick answers: no Answer button");
    let (stdout, _) = play("ask-select2", &asked("select2", &[ask_line(90, select)]), &[key("2")]);
    let sent = completions(&stdout);
    assert_eq!(sent[0]["answers"]["answer"]["value"], json!({ "kind": "selected", "value": "1" }));
    let confirm = json!({ "id": "dialog-ui-2", "questions": [{ "kind": "boolean", "id": "answer", "title": "Delete build/?", "message": "It holds 2.1 GB." }] });
    let (stdout, _) = play("ask-confirm", &asked("confirm", &[ask_line(90, confirm)]), &[key("1")]);
    assert_eq!(completions(&stdout)[0]["answers"]["answer"]["value"], json!({ "kind": "boolean", "value": true }));
}

#[test]
fn a_text_dialog_takes_the_field_and_an_editor_starts_from_its_text() {
    let editor = json!({ "id": "dialog-ui-3", "questions": [{ "kind": "text", "id": "answer", "title": "Edit the commit message", "message": "", "defaultValue": "fix: things" }] });
    let (stdout, _) = play("ask-editor", &asked("editor", &[ask_line(90, editor)]), &[typed(" and stuff"), key("Enter")]);
    let sent = completions(&stdout);
    assert_eq!(sent.len(), 1, "{stdout}");
    assert_eq!(sent[0]["answers"]["answer"]["value"], json!({ "kind": "text", "value": "fix: things and stuff" }));
}

#[test]
fn an_agent_that_crashed_says_why_and_start_again_asks_the_host_to_start_it_again() {
    let why = "the agent exited (exit status: 134): FATAL ERROR: JavaScript heap out of memory";
    let snapshot = serde_json::json!({ "id": 2, "jsonrpc": "2.0", "result": { "snapshot": { "fromSeq": 1, "resource": "ahp-chat:/x", "state": {
        "_meta": { "drovx/agent": { "state": "running", "message": "" } }, "modifiedAt": "2026-12-10T15:04:56Z", "resource": "ahp-chat:/x", "status": 1, "title": "drovx", "turns": [] } } } });
    let exited = serde_json::json!({ "jsonrpc": "2.0", "method": "action", "params": { "channel": "ahp-chat:/x", "serverSeq": 2,
        "action": { "type": "drovx/agent", "state": "exited", "message": why } } });
    let recording = std::env::temp_dir().join(format!("drovx-chat-crashed-{}.jsonl", std::process::id()));
    std::fs::write(&recording, format!("{snapshot}\n{exited}\n")).unwrap();
    let script = clicks(&["start-again"]);
    let (code, stdout, tree) = check_on(&recording, "crashed", &["--script", script.to_str().unwrap()]);
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&recording);
    assert_eq!(code, 0, "{stdout}");
    assert!(tree.contains("The agent exited (exit status: 134): FATAL ERROR: JavaScript heap out of memory"), "why, as a sentence");
    in_order(&tree, &["copy:error:agent", "Start again"]);
    let sent: Vec<&str> = stdout.lines().filter(|l| l.contains("chat sends: ")).collect();
    assert_eq!(sent.len(), 1, "{stdout}");
    assert!(sent[0].contains(r#""type":"drovx/restartAgent""#), "{}", sent[0]);
}
