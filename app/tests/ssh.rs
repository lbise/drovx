//! Opt-in end-to-end smoke test. Build drovx-agent-host first, and supply an isolated
//! remote Rex server. This installs the carried host and leaves one workspace for inspection.
use serde_json::{Value, json};
use std::{env, fs, process::Command};

#[test]
#[ignore = "needs DROVX_TEST_SSH and DROVX_TEST_REX_SOCKET on a disposable Rex server"]
fn new_agent_on_an_ssh_workspace_opens_a_live_chat() {
    let target = env::var("DROVX_TEST_SSH").unwrap();
    let socket = env::var("DROVX_TEST_REX_SOCKET").unwrap();
    assert!(socket.starts_with('/'));
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    fs::create_dir(dir.join("config")).unwrap();
    let settings = json!({
        "hosts": [{"target": target, "socket": socket, "startup": true}],
        "keys": {"pane.new_agent": "ctrl+g"}
    });
    fs::write(dir.join("config/settings.json"), settings.to_string()).unwrap();
    let events = json!([
        {"t": 4, "type": "click", "key": format!("new-{target}")},
        {"t": 6, "type": "key", "name": "g", "ctrl": true}
    ]);
    fs::write(dir.join("events.json"), events.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_drovx"))
        .env("DROVX_HOME", dir)
        .env("XDG_DATA_HOME", dir)
        .env("REX_SERVER", format!("unix://{}/unused.sock", dir.display()))
        .args(["dev", "--realtime", "--at", "20", "--size", "1160x740", "--script"])
        .arg(dir.join("events.json"))
        .arg("--snap")
        .arg(dir.join("app.png"))
        .arg("--tree")
        .arg(dir.join("tree.json"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let tree: Value = serde_json::from_slice(&fs::read(dir.join("tree.json")).unwrap()).unwrap();
    let elements = tree["elements"].as_array().unwrap();
    let composer = format!("composer:ssh:{target}:");
    assert!(elements.iter().any(|e| e["key"].as_str().is_some_and(|k| k.starts_with(&composer))));
    assert!(elements.iter().any(|e| e["text"] == "Idle"), "the remote agent did not become ready");
}
