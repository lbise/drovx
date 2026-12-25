//! Exercise the shard API, native hover targets and the actual headless pixels together.
use serde_json::Value;
use std::{fs, process::Command};

fn check(source: &str, mode: &str, hover_y: i32, expected: i32) -> (String, Value, image::RgbImage) {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let shard = dir.join("config/shards/chart");
    fs::create_dir_all(&shard).unwrap();
    if mode == "light" {
        fs::write(dir.join("config/settings.json"), r#"{"font_size":20}"#).unwrap();
    }
    fs::write(shard.join("init.js"), format!(r#"const ui = require("@rune/ui"); module.exports = {{ render: () => {source} }};"#)).unwrap();
    fs::write(dir.join("move.json"), format!(r#"[{{"t":0.2,"type":"move","x":180,"y":{hover_y}}}]"#)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_drovx"))
        .env("HOME", dir).env("DROVX_HOME", dir).env_remove("DROVX_SHARDS")
        .args(["check", "chart", "--size", "320x320", "--mode", mode, "--wait", "1"])
        .arg("--script").arg(dir.join("move.json"))
        .arg("--tree").arg(dir.join("tree.json"))
        .arg("--out").arg(dir.join("out.png")).output().unwrap();
    assert_eq!(out.status.code(), Some(expected), "{out:?}");
    let tree = serde_json::from_slice(&fs::read(dir.join("tree.json")).unwrap()).unwrap();
    let png = image::open(dir.join("out.png")).unwrap().into_rgb8();
    (String::from_utf8(out.stdout).unwrap(), tree, png)
}

#[test]
fn charts_draw_in_the_current_palette_and_report_the_hovered_sample() {
    let source = r#"ui.col({ w: "full" }, [
        ui.chart({ kind: "line", h: 100, data: [1, { label: "Tue", value: 4 }, 2] }),
        ui.chart({ kind: "bar", h: 100, color: "violet", data: [4, -2, 1] }),
        ui.chart({ kind: "sparkline", h: 30, w: "75%", data: [7, 7, 7] }),
        ui.chart({ kind: "line", h: 50, data: [] }),
        ui.box({ w: 10, h: 10, fill: "blue" }),
        ui.box({ w: 10, h: 10, fill: "violet" }),
    ])"#;
    let mut swatches = vec![];
    for (mode, y, tip) in [("dark", 50, "Tue: 4"), ("light", 150, "2: -2"), ("dark", 215, "3: 7")] {
        let (_, tree, png) = check(source, mode, y, 0);
        assert_eq!(tree["tooltip"]["text"], tip, "{tree}");
        let elements = tree["elements"].as_array().unwrap();
        assert!(elements.iter().any(|e| e["text"] == "No data"));
        let tue = elements.iter().find(|e| e["text"] == "Tue").unwrap();
        assert_eq!(tue["textStyle"]["size"], if mode == "light" { 16. } else { 11. });
        // Compare each plot with a plain box in the same theme, not a golden screenshot.
        let scale = png.height() / 320;
        let blue = *png.get_pixel(5 * scale, 285 * scale);
        let violet = *png.get_pixel(5 * scale, 295 * scale);
        assert_ne!(blue, violet);
        swatches.push(blue);
        for (top, bottom, ink) in [(0, 100, blue), (100, 200, violet), (200, 230, blue)] {
            assert!(png.rows().skip(top * scale as usize).take((bottom - top) * scale as usize)
                .flatten().filter(|p| **p == ink).count() > 30, "missing marks at {top} in {mode}");
        }
    }
    assert_ne!(swatches[0], swatches[1]);
}

#[test]
fn compact_labeled_charts_keep_their_vertical_range_at_large_text_sizes() {
    for (kind, py) in [("line", 0), ("bar", 0), ("line", 10), ("bar", 10)] {
        let source = format!(r#"ui.col({{ w: "full" }}, [
            ui.box({{ w: 10, h: 10, fill: "blue" }}),
            ui.chart({{ kind: "{kind}", h: 40, py: {py}, data: [{{ label: "A", value: 1 }}, {{ label: "B", value: 4 }}] }}),
        ])"#);
        let (_, tree, png) = check(&source, "light", 30, 0);
        assert_eq!(tree["tooltip"]["text"], "B: 4");
        let scale = png.height() / 320;
        let ink = png.get_pixel(5 * scale, 5 * scale);
        // Below the swatch, compare the top of the ink in each half of the plot.
        let top = |left| (10 * scale..50 * scale).find(|&y| {
            (left * scale..(left + 160) * scale).any(|x| png.get_pixel(x, y) == ink)
        }).expect("missing chart mark");
        assert!(top(160) + 4 * scale < top(0), "{kind} with py: {py}");
    }
}

#[test]
fn chart_label_budget_counts_repeated_utf8_bytes_and_the_chart_label() {
    // 64 × 1023 bytes leaves 64 bytes for the chart label.
    let source = r#"ui.chart({ kind: "line", label: "x".repeat(64),
        data: Array(64).fill({ label: "é".repeat(511) + "x", value: 1 }) })"#;
    check(source, "dark", 200, 0);
    let (log, ..) = check(&source.replace("repeat(64)", "repeat(65)"), "dark", 200, 1);
    assert!(log.contains("65536") && log.contains("label"), "{log}");
}

#[test]
fn chart_rejects_bad_samples_and_hard_coded_colors() {
    let (log, ..) = check(r#"ui.chart({ kind: "line", data: [1, null] })"#, "dark", 0, 1);
    assert!(log.contains("data[1]"), "{log}");
    let (log, ..) = check(r##"ui.chart({ kind: "bar", data: [1], color: "#123456" })"##, "light", 0, 1);
    assert!(log.contains("theme colour name") && log.contains("hard-coded colour #123456"), "{log}");
}
