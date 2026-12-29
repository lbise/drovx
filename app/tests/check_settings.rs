//! Exercise the Settings tab in isolation, including the settings it saves.
use std::{fs, process::Command};

use serde_json::Value;

fn check(name: &str, clicks: &[&str]) -> (Value, Value) {
    check_in(name, clicks, |_, _| {})
}

/// `check`, with `prepare(dir, command)` before it runs: a home of the test's own, say.
fn check_in(name: &str, clicks: &[&str], prepare: impl FnOnce(&std::path::Path, &mut Command)) -> (Value, Value) {
    let dir = std::env::temp_dir().join(format!("drovx-check-{name}-{}", std::process::id()));
    fs::create_dir_all(dir.join("config")).unwrap();
    let settings = dir.join("config/settings.json");
    fs::write(&settings, r#"{"font_size": 15}"#).unwrap();
    let script = dir.join("clicks.json");
    let events: Vec<_> = clicks.iter().enumerate().map(|(i, key)| {
        let t = 0.3 + i as f64 * 0.6;
        if *key == "select-all" {
            return serde_json::json!({"t": t, "type": "key", "name": "a", "ctrl": true, "cmd": true});
        }
        match key.strip_prefix("type:") {
            Some(text) => serde_json::json!({"t": t, "type": "type", "text": text}),
            None => serde_json::json!({"t": t, "type": "click", "key": key}),
        }
    }).collect();
    fs::write(&script, serde_json::to_vec(&events).unwrap()).unwrap();
    let tree = dir.join("tree.json");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_drovx"));
    prepare(&dir, &mut cmd);
    let out = cmd
        .env("DROVX_HOME", &dir)
        .env("DROVX_SHARDS", dir.join("shards"))
        .args(["check", "settings", "--size", "630x540", "--wait", "8", "--script"])
        .arg(&script)
        .arg("--out")
        .arg(dir.join("out.png"))
        .arg("--tree")
        .arg(&tree)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let saved: Value = serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
    let drawn: Value = serde_json::from_slice(&fs::read(tree).unwrap()).unwrap();
    fs::remove_dir_all(dir).unwrap();
    (saved, drawn)
}

#[test]
fn the_menu_switches_sections_and_only_shows_the_current_settings() {
    let (saved, drawn) = check("menu", &["section-chat", "tree-none", "section-panes", "now", "section-keys"]);
    assert_eq!(saved["tree_summary"], "none");
    assert_eq!(saved["confirm_close"], false);
    let has = |key: &str| drawn["elements"].as_array().unwrap().iter().any(|e| e["key"] == key);
    assert!(has("section-appearance") && has("app.settings"));
    assert!(!has("zoom-plus") && !has("tree-none") && !has("now"));
}

#[test]
fn notification_settings_are_independent_and_survive_restart() {
    let (saved, _) = check("notifications", &["section-chat", "notify-needs", "notify-done"]);
    assert_eq!(saved["notifications"], serde_json::json!({"needs": false, "error": true, "done": false}));
    let (saved, _) = check_in("notifications-reopen", &["section-chat", "notify-error", "notify-needs"], |dir, _| {
        fs::write(dir.join("config/settings.json"), saved.to_string()).unwrap();
    });
    assert_eq!(saved["notifications"], serde_json::json!({"needs": true, "error": false, "done": false}));
}

#[test]
fn malformed_notification_switch_preserves_other_opt_outs_on_save() {
    let (saved, _) = check_in("notifications-mixed", &["zoom-plus"], |dir, _| {
        fs::write(dir.join("config/settings.json"), r#"{"notifications":{"needs":false,"error":false,"done":"off"}}"#).unwrap();
    });
    assert_eq!(saved["zoom"], 105);
    assert_eq!(saved["notifications"], serde_json::json!({"needs": false, "error": false, "done": true}));
}

#[test]
fn hosts_are_saved_edited_and_removed_without_connecting_in_check() {
    let add = ["section-hosts", "add-host", "host-target", "type:dev@box", "host-port", "type:2200", "save-host"];
    let (saved, _) = check("host", &add);
    assert_eq!(saved["hosts"][0]["target"], "dev@box");
    assert_eq!(saved["hosts"][0]["port"], "2200");
    assert_eq!(saved["hosts"][0]["startup"], true);
    let (saved, _) = check("edit", &[&add[..], &["edit-dev@box", "seg-No", "save-host"]].concat());
    assert_eq!(saved["hosts"][0]["startup"], false);
    let (saved, _) = check("remove", &[&add[..], &["remove-dev@box", "confirm-remove"]].concat());
    assert!(saved["hosts"].is_null() || saved["hosts"] == serde_json::json!([]));
}

#[test]
fn host_nicknames_survive_restart_and_can_be_changed_or_cleared() {
    let has = |tree: &Value, text: &str| tree["elements"].as_array().unwrap().iter().any(|e| e["text"] == text);
    let (saved, drawn) = check("nickname", &[
        "section-hosts", "add-host", "host-target", "type:dev@box", "host-nickname", "type:  Build lab  ", "save-host",
    ]);
    assert_eq!(saved["hosts"][0]["nickname"], "Build lab");
    assert!(has(&drawn, "Build lab") && has(&drawn, "dev@box"));

    let reopen = |name, settings: &Value, clicks: &[&str]| check_in(name, clicks, |dir, _| {
        fs::write(dir.join("config/settings.json"), settings.to_string()).unwrap();
    });
    let edit = |name, settings, text| reopen(name, settings, &[
        "section-hosts", "edit-dev@box", "host-nickname", "select-all", text, "save-host",
    ]);
    let (edited, _) = edit("rename", &saved, "type:Staging");
    assert_eq!(edited["hosts"][0]["nickname"], "Staging");
    let (_, drawn) = reopen("reopen", &edited, &["section-hosts"]);
    assert!(has(&drawn, "Staging") && has(&drawn, "dev@box"));
    let (cleared, drawn) = edit("clear", &edited, "type:   ");
    assert_eq!(cleared["hosts"][0]["nickname"], "");
    assert!(has(&drawn, "dev@box") && !has(&drawn, "Staging"));

    let old = serde_json::json!({"hosts":[{"target":"dev@box","port":"2222","socket":"/run/rex ","startup":false}]});
    let (_, drawn) = reopen("legacy", &old, &["section-hosts"]);
    assert!(has(&drawn, "dev@box:2222"));
    let (saved, drawn) = edit("label-legacy", &old, "type:Lab");
    let mut expected = old;
    expected["hosts"][0]["nickname"] = "Lab".into();
    assert_eq!(saved["hosts"], expected["hosts"]);
    assert!(has(&drawn, "Lab") && has(&drawn, "dev@box:2222"));
}

#[test]
fn ssh_options_are_not_destinations() {
    let (saved, drawn) = check("bad-host", &["section-hosts", "add-host", "host-target", "type:-V", "save-host"]);
    assert!(saved["hosts"].is_null());
    assert!(drawn["elements"].as_array().unwrap().iter().any(|e| e["text"].as_str().is_some_and(|s| s.contains("SSH alias"))));
}

#[test]
fn zoom_applies_immediately_and_is_saved_as_a_percentage() {
    let (saved, drawn) = check("zoom", &["zoom-plus"]);
    assert_eq!(saved["zoom"], 105);
    assert_eq!(saved["font_size"].as_f64(), Some(15.0));
    assert!((drawn["viewport"][0].as_f64().unwrap() - 600.0).abs() < 0.1);
    assert!(drawn["elements"].as_array().unwrap().iter().any(|e| e["text"] == "105%"));
}

#[test]
fn skills_are_looked_at_and_set_up_after_a_preview_in_a_home_of_the_tests_own() {
    let (_, drawn) = check_in("skills", &["section-skills", "skills-preview-", "skills-apply-"], |dir, cmd| {
        // Only the shell's tools on the PATH: never this machine's rex or terminal-browser.
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for tool in ["sh", "cat", "cmp", "head", "readlink", "mkdir", "ln", "rm", "mv", "mktemp", "rmdir", "stat"] {
            let found = ["/usr/bin", "/bin"].iter().map(|d| std::path::Path::new(d).join(tool)).find(|p| p.exists()).unwrap();
            std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
        }
        fs::create_dir_all(dir.join("home")).unwrap();
        cmd.env("HOME", dir.join("home")).env("XDG_DATA_HOME", dir.join("data")).env("PATH", &bin);
    });
    let texts: Vec<&str> = drawn["elements"].as_array().unwrap().iter().filter_map(|e| e["text"].as_str()).collect();
    assert!(!texts.contains(&"Missing") && texts.contains(&"Current"), "drovx-ui written: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("terminal-browser.sh/install")), "{texts:?}");
    assert!(texts.contains(&"Rex is not installed"), "{texts:?}");
}
