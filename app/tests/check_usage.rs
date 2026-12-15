//! The usage tab and the workspace footer must agree, even while a refresh is failing.
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn both_views_distinguish_zero_stale_and_unavailable() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let usage = dir.join("usage.json");
    let snapshot = json!({"providers":[
        {"id":"anthropic","name":"Anthropic","windows":[{"label":"5 hours","percent":0}]},
        {"id":"openai-codex","name":"Codex","windows":[{"label":"Weekly","percent":86}],"error":"Rate limited","at":1700000000000_i64},
        {"id":"github-copilot","name":"Copilot","windows":[],"error":"Sign in again"}
    ]});
    fs::write(&usage, snapshot.to_string()).unwrap();
    for shard in ["workspaces", "usage"] {
        let tree = dir.join("tree.json");
        let out = Command::new(env!("CARGO_BIN_EXE_drovx"))
            .env("DROVX_HOME", dir)
            .env("DROVX_SHARDS", dir.join("shards"))
            .args(["check", shard, "--usage"]).arg(&usage)
            .arg("--out").arg(dir.join("out.png"))
            .arg("--tree").arg(&tree).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let drawn: Value = serde_json::from_slice(&fs::read(tree).unwrap()).unwrap();
        let labels: Vec<_> = drawn["elements"].as_array().unwrap().iter().filter_map(|e| e["text"].as_str()).collect();
        assert_eq!(labels.iter().filter(|s| **s == "0%").count(), 1);
        assert!(labels.contains(&"Sign in again"));
        if shard == "usage" {
            assert!(labels.contains(&"86%") && labels.iter().any(|s| s.contains("Last known")));
        } else {
            assert!(labels.contains(&"~86%"));
        }
    }
}
