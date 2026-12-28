//! Agent status markers: `drovx check workspaces` and `drovx check tabs` on a `rex()` snapshot of
//! their own (`--rex`), carrying a status per workspace and per tab.

use std::process::Command;

use serde_json::{Value, json};

fn render(shard: &str, size: &str, snapshot: &Value, events: Value) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let script = dir.join("script.json");
    std::fs::write(&script, events.to_string()).unwrap();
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
        .arg("--script")
        .arg(script)
        .args(["--size", size, "--mode", "dark"])
        // A home of its own: the user's settings and shards play no part.
        .env("HOME", dir)
        .env("DROVX_HOME", dir)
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
    serde_json::from_str(&std::fs::read_to_string(&tree).unwrap()).unwrap()
}

fn element<'a>(tree: &'a Value, key: &str) -> &'a Value {
    tree["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == key)
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn paths(shard: &str, size: &str, snapshot: Value) -> Vec<String> {
    render(shard, size, &snapshot, json!([]))["elements"]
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
fn status_changes_keep_all_five_tabs_and_their_close_targets_still() {
    let mut tabs = vec![];
    for (i, label) in ["nvim", "Agent", "zsh", "Agent", "Agent"]
        .iter()
        .enumerate()
    {
        tabs.push(json!({ "id": format!("t{i}"), "label":label, "picked":i==1, "status":"idle" }));
    }
    let mut rex = json!({"tabs":tabs, "workspaces":[item("dev", true, "idle")]});
    let rects = |s: &Value| {
        let tree = render("tabs", "900x34", s, json!([]));
        tree["elements"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["key"] == "close" || e["key"] == "new")
            .map(|e| e["rect"].clone())
            .collect::<Vec<_>>()
    };
    let before = rects(&rex);
    assert_eq!(before.len(), 6);
    rex["tabs"][1]["status"] = "needs".into();
    rex["tabs"][3]["status"] = "working".into();
    assert_eq!(before, rects(&rex));
}

#[test]
fn split_agents_and_a_terminal_agent_have_separate_readable_rows() {
    let long = "Investigate stalled transfers across the service boundary";
    let workspace = json!({"id":"dev", "label":"Dev", "picked":true, "status":"needs", "agents":[
        {"id":"a", "tab":"one", "label":"Log review", "status":"working"},
        {"id":"b", "tab":"one", "label":long, "status":"needs"},
        {"id":"pi", "tab":"two", "label":"Pi · 2.1", "status":"idle"}
    ]});
    let local = json!({"target":"", "connected":true, "workspaces":[workspace]});
    let remote = json!({"target":"lab", "connected":true, "workspaces":[{"id":"dev", "label":"Dev", "agents":[
        {"id":"a", "tab":"one", "label":"Packaging", "status":"error"}
    ]}]});
    let tree = render(
        "workspaces",
        "220x600",
        &json!({"hosts":[local,remote]}),
        json!([]),
    );
    for (id, word) in [
        ("agent::a", "Working"),
        ("agent::b", "Needs you"),
        ("agent::pi", "Idle"),
        ("agent:lab:a", "Error"),
    ] {
        assert!(
            element(&tree, id)["label"]
                .as_str()
                .unwrap()
                .ends_with(word)
        );
    }
    assert!(
        element(&tree, "agent::b")["help"]
            .as_str()
            .unwrap()
            .contains(long)
    );
    let status = &element(&tree, "state:needs")["rect"];
    assert!(status[0].as_f64().unwrap() + status[2].as_f64().unwrap() <= 220.);
    let single = render("workspaces", "220x400", &local, json!([]));
    assert!(!single.to_string().contains("host-"));
    assert_eq!(element(&single, "agent::pi")["role"], "button");
}

#[test]
fn an_ssh_failure_never_moves_the_next_machine_and_opens_from_the_keyboard() {
    let error = format!("ssh: relay timed out\n{}\nRetrying…", "long/".repeat(200));
    let snapshot = |error: Option<&str>| {
        json!({"hosts":[
            {"target":"relay", "connected":false, "status":error.unwrap_or("Connecting over SSH…"), "error":error, "workspaces":[]},
            {"target":"lab", "connected":true, "workspaces":[]}
        ]})
    };
    let draw = |error, events| render("workspaces", "360x380", &snapshot(error), events);
    let failed = draw(Some(&error), json!([]));
    let connecting = draw(None, json!([]));
    assert_eq!(
        element(&failed, "host-lab")["rect"],
        element(&connecting, "host-lab")["rect"]
    );
    assert!(!connecting.to_string().contains("warning:relay"));
    let button = element(&failed, "warning:relay");
    assert_eq!(button["focusable"], true);
    assert_eq!(button["role"], "button");
    assert_eq!(button["help"], button["label"]);
    let mut events =
        json!([{"t":0.3,"type":"key","name":"Tab"},{"t":0.6,"type":"key","name":"Enter"}]);
    let opened = draw(Some(&error), events.clone());
    assert_eq!(element(&opened, "host-error")["role"], "dialog");
    assert!(
        opened["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["text"] == error)
    );
    let close = &element(&opened, "Close")["rect"];
    assert!(close[1].as_f64().unwrap() + close[3].as_f64().unwrap() <= 380.);
    events
        .as_array_mut()
        .unwrap()
        .push(json!({"t":1.0,"type":"key","name":"Escape"}));
    let closed = draw(Some(&error), events);
    assert_eq!(element(&closed, "warning:relay")["focused"], true);
    assert!(!closed.to_string().contains("host-error"));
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
