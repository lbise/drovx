//! Exercise the Settings tab in isolation, including the settings it saves.
use std::{fs, process::Command};

use serde_json::Value;

fn check(name: &str, clicks: &[&str]) -> (Value, Value) {
    let dir = std::env::temp_dir().join(format!("drovx-check-{name}-{}", std::process::id()));
    fs::create_dir_all(dir.join("config")).unwrap();
    let settings = dir.join("config/settings.json");
    fs::write(&settings, r#"{"font_size": 15}"#).unwrap();
    let script = dir.join("clicks.json");
    let events: Vec<_> = clicks.iter().enumerate().map(|(i, key)| {
        serde_json::json!({"t": 0.3 + i as f64 * 0.4, "type": "click", "key": key})
    }).collect();
    fs::write(&script, serde_json::to_vec(&events).unwrap()).unwrap();
    let tree = dir.join("tree.json");
    let out = Command::new(env!("CARGO_BIN_EXE_drovx"))
        .env("DROVX_HOME", &dir)
        .env("DROVX_SHARDS", dir.join("shards"))
        .args(["check", "settings", "--size", "630x420", "--script"])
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
fn zoom_applies_immediately_and_is_saved_as_a_percentage() {
    let (saved, drawn) = check("zoom", &["zoom-plus"]);
    assert_eq!(saved["zoom"], 105);
    assert_eq!(saved["font_size"].as_f64(), Some(15.0));
    assert!((drawn["viewport"][0].as_f64().unwrap() - 600.0).abs() < 0.1);
    assert!(drawn["elements"].as_array().unwrap().iter().any(|e| e["text"] == "105%"));
}
