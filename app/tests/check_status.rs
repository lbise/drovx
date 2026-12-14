//! Agent status markers: `drovx check workspaces` and `drovx check tabs` on a `rex()` snapshot of
//! their own (`--rex`), carrying a status per workspace and per tab.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

/// Runs `drovx check <shard>` on `snapshot`: the paths of the elements it drew.
fn paths(shard: &str, size: &str, snapshot: Value) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!(
        "drovx-check-status-{}-{shard}-{}",
        std::process::id(),
        snapshot.to_string().len()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (rex, png, tree) = (
        dir.join("rex.json"),
        dir.join("out.png"),
        dir.join("tree.json"),
    );
    std::fs::write(&rex, snapshot.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_drovx"))
        .args(["check", shard, "--rex"])
        .arg(&rex)
        .arg("--out")
        .arg(&png)
        .arg("--tree")
        .arg(&tree)
        .args(["--size", size, "--mode", "dark"])
        // A home of its own: the user's settings and shards play no part.
        .env("HOME", &dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("DROVX_SHARDS", dir.join("shards"))
        .output()
        .expect("run drovx check");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tree: Value = serde_json::from_str(&std::fs::read_to_string(&tree).unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(Path::new(&dir));
    tree["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["path"].as_str().map(str::to_owned))
        .collect()
}

/// The status mark drawn in the row or tab keyed `id`, if any.
fn mark(paths: &[String], id: &str) -> Option<String> {
    paths.iter().find_map(|p| {
        let (_, inside) = p.split_once(&format!("/{id}/"))?;
        inside
            .split('/')
            .find_map(|seg| seg.strip_prefix("status:"))
            .map(str::to_owned)
    })
}

fn item(id: &str, picked: bool, status: &str) -> Value {
    json!({ "id": id, "label": format!("label {id}"), "picked": picked, "status": status })
}

#[test]
fn the_workspace_list_marks_each_workspace_with_its_status() {
    let workspaces = [
        item("s1", true, "needs"),
        item("s2", false, "error"),
        item("s3", false, "working"),
        item("s4", false, "done"),
        item("s5", false, "idle"),
    ];
    let drawn = paths(
        "workspaces",
        "220x400",
        json!({ "connected": true, "status": "", "workspaces": workspaces, "tabs": [] }),
    );
    assert_eq!(mark(&drawn, "s1").as_deref(), Some("needs"));
    assert_eq!(mark(&drawn, "s2").as_deref(), Some("error"));
    assert_eq!(mark(&drawn, "s3").as_deref(), Some("working"));
    assert_eq!(mark(&drawn, "s4").as_deref(), Some("done"));
    assert_eq!(mark(&drawn, "s5"), None, "Idle shows no mark");
    assert!(
        drawn.iter().any(|p| p.ends_with("/s5")),
        "the idle workspace is listed"
    );
}

#[test]
fn the_tab_bar_marks_each_tab_with_its_status() {
    let tabs = [
        item("w1", true, "done"),
        item("w2", false, "needs"),
        item("w3", false, "working"),
        item("w4", false, "error"),
        item("w5", false, "idle"),
    ];
    let drawn = paths(
        "tabs",
        "1200x34",
        json!({ "connected": true, "status": "", "workspaces": [item("s1", true, "needs")], "tabs": tabs }),
    );
    assert_eq!(mark(&drawn, "w1").as_deref(), Some("done"));
    assert_eq!(mark(&drawn, "w2").as_deref(), Some("needs"));
    assert_eq!(mark(&drawn, "w3").as_deref(), Some("working"));
    assert_eq!(mark(&drawn, "w4").as_deref(), Some("error"));
    assert_eq!(mark(&drawn, "w5"), None, "Idle shows no mark");
}

#[test]
fn the_tab_bar_shows_a_single_tab_with_its_mark() {
    let drawn = paths(
        "tabs",
        "600x34",
        json!({ "connected": true, "status": "", "workspaces": [item("s1", true, "needs")], "tabs": [item("w1", true, "needs")] }),
    );
    assert_eq!(mark(&drawn, "w1").as_deref(), Some("needs"));
}
