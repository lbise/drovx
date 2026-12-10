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
    let dir = std::env::temp_dir().join(format!("drovx-check-chat-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (png, tree) = (dir.join("chat.png"), dir.join("tree.json"));
    let out = Command::new(env!("CARGO_BIN_EXE_drovx"))
        .args(["check", "chat", "--recording"])
        .arg(fixture("conversation.jsonl"))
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
