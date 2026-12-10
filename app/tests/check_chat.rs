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
    std::fs::create_dir_all(&dir).unwrap();
    let (png, tree) = (dir.join("chat.png"), dir.join("tree.json"));
    let out = Command::new(env!("CARGO_BIN_EXE_drovx"))
        .args(["check", "chat", "--recording"])
        .arg(recording)
        .arg("--out")
        .arg(&png)
        .arg("--tree")
        .arg(&tree)
        .args(["--size", "560x900", "--mode", "dark"])
        .args(extra)
        // A home of its own: the user's settings and shards play no part.
        .env("HOME", &dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("DROVX_SHARDS", dir.join("shards"))
        .output()
        .expect("run drovx check");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(png.is_file(), "no PNG: {stdout}{}", String::from_utf8_lossy(&out.stderr));
    let tree = std::fs::read_to_string(&tree).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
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
    assert!(tree.contains("Sending"), "the prompt shows as sending until the host echoes it");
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
    let (code, stdout, tree) = check_on(&fixture("work.jsonl"), name, &["--size", "640x2000", "--script", script.to_str().unwrap()]);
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
fn each_turn_shows_one_work_line_between_the_message_and_the_answer() {
    let (_, tree) = work("work-line", &[]);
    in_order(&tree, &[
        "Fix the failing parser test",
        "Read 3 files, edited 1 file, ran 2 commands, searched 1 time",
        "2 failed",
        "48 s",
        "Fixed: ",
        "Now run the benchmarks",
        "Ran 1 command",
        "stopped",
        "9 s",
    ]);
    for hidden in ["bash make test \u{2192} exit 2", "grep parse_line in src", "I should run the tests"] {
        assert!(!tree.contains(hidden), "the steps stay folded until opened: {hidden}");
    }
}

#[test]
fn opening_the_work_line_lists_every_step_in_order_with_its_label() {
    let (_, tree) = work("steps", &["work:t1"]);
    in_order(&tree, &[
        "The user says the build fails.",
        "Let me run the tests.",
        "read src/parse.c lines 40\u{2013}90",
        "bash make test \u{2192} exit 2",
        "failed",
        "grep parse_line in src",
        "parse_line does not check for NULL.",
        "edit src/parse.c +1 \u{2212}1",
        "read docs/screenshot.png",
        "read docs/old-notes.md \u{2192} failed",
        "failed",
        "bash make test",
        "Fixed: ",
    ]);
    assert!(!tree.contains("segfault"), "steps stay closed until opened");
}

#[test]
fn opening_a_step_shows_its_input_output_diff_and_picture() {
    let (_, tree) = work("open-steps", &["work:t1", "step:t1/t1-m1-0", "step:t1/c2", "step:t1/c4", "step:t1/c5"]);
    in_order(&tree, &[
        // Thinking opens to its text.
        "I should run the tests first,",
        // A command: its command line, its output, its exit and time.
        "make test", "segfault in parse_line(NULL)", "exit 2 \u{b7} 4 s",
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
    in_order(&tree, &["Now run the benchmarks", "bash make bench", "stopped", "Stopped"]);
}

#[test]
fn while_the_agent_works_the_work_line_shows_the_step_running_now() {
    // The recording cut while `make test` runs (its first output in).
    let lines: Vec<&str> = include_str!("fixtures/work.jsonl").lines().collect();
    let running = lines.iter().position(|l| l.contains("chat/toolCallContentChanged")).expect("a running step");
    let cut = std::env::temp_dir().join(format!("drovx-work-running-{}.jsonl", std::process::id()));
    std::fs::write(&cut, lines[..=running].join("\n")).unwrap();
    let (code, stdout, tree) = check_on(&cut, "running", &["--size", "640x900"]);
    let _ = std::fs::remove_file(&cut);
    assert_eq!(code, 0, "{stdout}");
    in_order(&tree, &["Fix the failing parser test", "Read 1 file, ran 1 command, searched 1 time", "bash make test"]);
    assert!(!tree.contains("Fixed: "), "no answer yet");
}
