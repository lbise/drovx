//! The zoom control changes the window's logical viewport, not the base text size.
use std::{fs, process::Command};

use serde_json::Value;

#[test]
fn zoom_applies_immediately_and_is_saved_as_a_percentage() {
    let dir = std::env::temp_dir().join(format!("drovx-check-zoom-{}", std::process::id()));
    fs::create_dir_all(dir.join("config")).unwrap();
    let settings = dir.join("config/settings.json");
    fs::write(&settings, r#"{"font_size": 15}"#).unwrap();
    let script = dir.join("zoom.json");
    fs::write(&script, r#"[{"t":0.5,"type":"click","key":"zoom-plus"}]"#).unwrap();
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
    assert_eq!(saved["zoom"], 105);
    assert_eq!(saved["font_size"].as_f64(), Some(15.0));
    assert!((drawn["viewport"][0].as_f64().unwrap() - 600.0).abs() < 0.1);
    assert!(drawn["elements"].as_array().unwrap().iter().any(|e| e["text"] == "105%"));
}
