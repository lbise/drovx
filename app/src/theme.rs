//! Themes and settings. Shards name colours (`surface`, `accent`, `danger-bg`...), never hex: the
//! names resolve against the picked theme, dark or light, so every shard follows the settings.
//!
//! - Themes: the ones built in (`app/themes/`, from Leo's Herdr app plus graphite-jade-light), and
//!   any `~/.config/drovx/themes/<name>.json` (same format; one with a built-in name replaces it).
//!   Colours a theme leaves out are derived from its background, foreground and ANSI colours.
//! - Settings: `~/.config/drovx/settings.json` (see [`Settings`]).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use rune::Color;
use rune_psychoscript::Palette;

const BUILT_IN: &[(&str, &str)] = &[
    ("graphite-jade", include_str!("../themes/graphite-jade.json")),
    ("graphite-jade-light", include_str!("../themes/graphite-jade-light.json")),
    ("catppuccin-macchiato", include_str!("../themes/catppuccin-macchiato.json")),
    ("everforest", include_str!("../themes/everforest.json")),
    ("gruvbox-material", include_str!("../themes/gruvbox-material.json")),
    ("kanagawa-dragon", include_str!("../themes/kanagawa-dragon.json")),
    ("leo", include_str!("../themes/leo.json")),
    ("tokyo-night", include_str!("../themes/tokyo-night.json")),
    ("tokyonight-moon", include_str!("../themes/tokyonight-moon.json")),
];

pub const DEFAULT_DARK: &str = "graphite-jade";
pub const DEFAULT_LIGHT: &str = "graphite-jade-light";

/// The colour names a shard can use, for the skill and the settings preview.
pub const TOKENS: &[&str] = &[
    "canvas", "chrome", "card", "surface", "popover", "raised", "hover", "selected", "border", "input", "text", "muted",
    "dim", "accent", "accent-text", "accent-bg", "success", "success-bg", "warning", "warning-bg", "danger", "danger-bg",
    "info", "info-bg", "red", "green", "yellow", "blue", "violet", "cyan",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    colors: BTreeMap<String, Color>,
    /// The terminals' cursor and 16 ANSI colours, as the theme gives them (`#rrggbb`).
    pub cursor: Option<String>,
    pub ansi: Vec<String>,
}

impl Theme {
    fn parse(name: &str, text: &str) -> Option<Theme> {
        let json: serde_json::Value = serde_json::from_str(text).ok()?;
        let hex = |v: &serde_json::Value| v.as_str().and_then(parse_hex);
        let background = hex(&json["background"])?;
        let foreground = hex(&json["foreground"])?;
        let ansi: Vec<Color> = json["ansi"].as_array().map(|a| a.iter().filter_map(hex).collect()).unwrap_or_default();
        let ansi = |i: usize, fallback: Color| ansi.get(i).copied().unwrap_or(fallback);
        let given = |key: &str| hex(&json["colors"][key]);
        let dark = luminance(background) < 0.5;
        let toward = |t: f32| mix(background, foreground, t);
        let canvas = given("canvas").unwrap_or(background);
        let mut c = BTreeMap::new();
        // Colours are read and mixed in sRGB, as designers pick them; `colors` holds them linear,
        // as Rune draws them.
        let mut put = |k: &str, v: Color| {
            c.insert(k.to_owned(), linear(v));
        };
        put("canvas", canvas);
        put("chrome", given("chrome").unwrap_or(canvas));
        put("card", background);
        let surface = given("surface").unwrap_or(toward(0.07));
        put("surface", surface);
        put("popover", given("popover").unwrap_or(surface));
        let raised = given("raised").unwrap_or(toward(0.11));
        put("raised", raised);
        put("hover", given("hover").unwrap_or(surface));
        put("selected", given("selected").or_else(|| hex(&json["selection"])).unwrap_or(raised));
        put("border", given("border").unwrap_or(toward(0.10)));
        put("input", given("input").unwrap_or(toward(0.18)));
        put("text", foreground);
        put("muted", given("muted").unwrap_or(mix(foreground, background, 0.35)));
        put("dim", given("dim").unwrap_or(mix(foreground, background, 0.58)));
        let blue = ansi(4, parse_hex("#7aa2f7").expect("hex"));
        let accent = given("accent").unwrap_or(blue);
        put("accent", accent);
        put("accent-text", given("accent_foreground").unwrap_or(canvas));
        put("red", ansi(1, parse_hex("#f7768e").expect("hex")));
        put("green", ansi(2, parse_hex("#9ece6a").expect("hex")));
        put("yellow", ansi(3, parse_hex("#e0af68").expect("hex")));
        put("blue", blue);
        put("violet", ansi(5, parse_hex("#bb9af7").expect("hex")));
        put("cyan", ansi(6, parse_hex("#7dcfff").expect("hex")));
        let success = given("done").unwrap_or(ansi(2, foreground));
        let warning = given("working").unwrap_or(ansi(3, foreground));
        let danger = given("blocked").unwrap_or(ansi(1, foreground));
        let tint = if dark { 0.16 } else { 0.12 };
        for (k, v) in [("success", success), ("warning", warning), ("danger", danger), ("info", blue), ("accent", accent)] {
            c.insert(k.to_owned(), linear(v));
            c.insert(format!("{k}-bg"), linear(Color { a: tint, ..v }));
        }
        let ansi_hex = json["ansi"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().filter(|s| parse_hex(s).is_some()).map(str::to_owned)).collect()).unwrap_or_default();
        let cursor = json["cursor"].as_str().filter(|s| parse_hex(s).is_some()).map(str::to_owned);
        Some(Theme { name: name.to_owned(), dark, colors: c, cursor, ansi: ansi_hex })
    }

    pub fn color(&self, token: &str) -> Option<Color> {
        // Rune's own palette names, so shards written before drovx's names keep working.
        let token = match token {
            "bg" => "canvas",
            "card-border" | "separator" => "border",
            "text-secondary" => "muted",
            "press" => "selected",
            "control-off" => "raised",
            "control-track" => "input",
            "indicator" => "accent",
            other => other,
        };
        self.colors.get(token).copied()
    }

    /// A colour as `#rrggbb` (sRGB), for a shard previewing this theme.
    pub fn hex(&self, token: &str) -> String {
        let e = |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 };
        let c = self.c(token);
        let b = |v: f32| (e(v).clamp(0., 1.) * 255.).round() as u8;
        format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
    }

    /// For colours a token cannot express (the frame drawn in Rust): never fails.
    pub fn c(&self, token: &str) -> Color {
        self.color(token).unwrap_or(Color { r: 1., g: 0., b: 1., a: 1. })
    }
}

/// An sRGB colour as Rune's linear one.
fn linear(c: Color) -> Color {
    let d = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    Color { r: d(c.r), g: d(c.g), b: d(c.b), a: c.a }
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa`, as sRGB values (see [`linear`]).
pub fn parse_hex(s: &str) -> Option<Color> {
    let h = s.strip_prefix('#')?;
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok().map(|v| v as f32 / 255.);
    let (r, g, b, a) = match h.len() {
        3 => {
            let n = |i: usize| u8::from_str_radix(&h[i..i + 1].repeat(2), 16).ok().map(|v| v as f32 / 255.);
            (n(0)?, n(1)?, n(2)?, 1.)
        }
        6 => (byte(0)?, byte(2)?, byte(4)?, 1.),
        8 => (byte(0)?, byte(2)?, byte(4)?, byte(6)?),
        _ => return None,
    };
    Some(Color { r, g, b, a })
}

fn luminance(c: Color) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: 1. }
}

/// `~/.config/drovx/settings.json`. Every field is optional.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `"dark"`, `"light"` or `"system"`.
    pub mode: String,
    pub theme_dark: String,
    pub theme_light: String,
    /// Interface and code families: used when installed, else the bundled Inter and the
    /// system monospace.
    pub ui_font: String,
    pub mono_font: String,
    /// The base text size in points; shards' sizes scale from it (`@drovx/theme`).
    pub font_size: f32,
    /// Whole-window zoom as a percentage of the display's normal scale.
    pub zoom: u16,
    /// Closing a pane asks first (its program ends).
    pub confirm_close: bool,
    pub notifications: crate::notify::Preferences,
    pub shards: crate::rex::client::Arrangement,
    pub hosts: Vec<crate::ssh::Host>,
    // Preserve a malformed hand edit when another setting is saved.
    pub invalid_hosts: Option<(&'static str, serde_json::Value)>,
    /// The `keys` section as written (`Null` when absent): rebound shortcuts (`keymap.rs`).
    /// Kept as it is, unreadable entries too, so saving the settings never loses one.
    pub keys: serde_json::Value,
    /// Starred provider/model IDs. With no stars the composer cycles all available models.
    pub model_cycle: Vec<String>,
    /// Pi provider and model ID. Both can contain slashes.
    pub default_model: Option<(String, String)>,
    /// What `/tree` does with the branch it leaves ([`TREE_SUMMARY`]): ask each time, or the
    /// answer remembered.
    pub tree_summary: String,
}

/// `tree_summary`'s values: ask each time; no summary; a summary; a summary, asking what it keeps.
pub const TREE_SUMMARY: &[&str] = &["ask", "none", "summarize", "instructions"];

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            mode: "dark".into(),
            theme_dark: DEFAULT_DARK.into(),
            theme_light: DEFAULT_LIGHT.into(),
            ui_font: "Mona Sans".into(),
            mono_font: "JetBrains Mono".into(),
            font_size: 14.,
            zoom: 100,
            confirm_close: true,
            notifications: Default::default(),
            shards: Default::default(),
            hosts: vec![],
            invalid_hosts: None,
            keys: serde_json::Value::Null,
            model_cycle: vec![],
            default_model: None,
            tree_summary: "ask".into(),
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        crate::config_dir().join("settings.json")
    }

    /// The settings file's settings (defaults when it is missing). A file that does not parse (a
    /// typo, or an editor half-way through saving it) gives the last settings read, so the window
    /// never flips to the defaults while one edits it by hand.
    pub fn read() -> Settings {
        static LAST: std::sync::Mutex<Option<Settings>> = std::sync::Mutex::new(None);
        let d = Settings::default();
        let Ok(text) = std::fs::read_to_string(Settings::path()) else { return d };
        let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) else {
            return LAST.lock().unwrap().clone().unwrap_or(d);
        };
        let s = |k: &str, d: &str| j[k].as_str().filter(|v| !v.is_empty()).unwrap_or(d).to_owned();
        let (hosts, invalid_hosts) = match j.get("hosts").map(crate::ssh::hosts) {
            Some(Ok(hosts)) => (hosts, None),
            Some(Err(why)) => (vec![], Some((why, j["hosts"].clone()))),
            None => (vec![], None),
        };
        let read = Settings {
            mode: s("mode", &d.mode),
            theme_dark: s("theme_dark", &d.theme_dark),
            theme_light: s("theme_light", &d.theme_light),
            ui_font: s("ui_font", &d.ui_font),
            mono_font: s("mono_font", &d.mono_font),
            font_size: j["font_size"].as_f64().map(|v| (v as f32).clamp(9., 24.)).unwrap_or(d.font_size),
            zoom: j["zoom"].as_i64().map(|n| n.clamp(75, 200) as u16).unwrap_or(d.zoom),
            confirm_close: j["confirm_close"].as_bool().unwrap_or(d.confirm_close),
            notifications: serde_json::from_value(j["notifications"].clone()).unwrap_or_default(),
            hosts,
            invalid_hosts,
            shards: serde_json::from_value(j["shards"].clone()).unwrap_or_default(),
            keys: j["keys"].clone(),
            model_cycle: serde_json::from_value(j["model_cycle"].clone()).unwrap_or_default(),
            default_model: serde_json::from_value(j["default_model"].clone()).ok(),
            tree_summary: j["tree_summary"].as_str().filter(|t| TREE_SUMMARY.contains(t)).unwrap_or(&d.tree_summary).to_owned(),
        };
        *LAST.lock().unwrap() = Some(read.clone());
        read
    }

    pub fn write(&self) -> std::io::Result<()> {
        let mut json = serde_json::json!({
            "mode": self.mode,
            "theme_dark": self.theme_dark,
            "theme_light": self.theme_light,
            "ui_font": self.ui_font,
            "mono_font": self.mono_font,
            "font_size": self.font_size,
            "zoom": self.zoom,
            "confirm_close": self.confirm_close,
            "notifications": self.notifications,
        });
        if self.shards != Default::default() {
            json["shards"] = serde_json::json!(self.shards);
        }
        if let Some((_, raw)) = &self.invalid_hosts {
            json["hosts"] = raw.clone();
        } else if !self.hosts.is_empty() {
            json["hosts"] = serde_json::json!(self.hosts);
        }
        if !self.model_cycle.is_empty() {
            json["model_cycle"] = serde_json::json!(self.model_cycle);
        }
        if let Some(model) = &self.default_model {
            json["default_model"] = serde_json::json!(model);
        }
        if self.tree_summary != "ask" {
            json["tree_summary"] = self.tree_summary.clone().into();
        }
        let empty = self.keys.is_null() || self.keys.as_object().is_some_and(|m| m.is_empty());
        if !empty {
            json["keys"] = self.keys.clone();
        }
        std::fs::create_dir_all(crate::config_dir())?;
        std::fs::write(Settings::path(), serde_json::to_string_pretty(&json).unwrap_or_default() + "\n")
    }

    /// Discovery runs without a user action. Never replace unrelated or half-written settings.
    pub fn save_shards(&self) -> std::io::Result<()> {
        let mut json = match std::fs::read_to_string(Self::path()) {
            Ok(text) => serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => return Err(e),
        };
        if let Some(saved) = json.get("shards") {
            serde_json::from_value::<crate::rex::client::Arrangement>(saved.clone())?;
        }
        json.insert("shards".into(), serde_json::json!(self.shards));
        std::fs::create_dir_all(crate::config_dir())?;
        std::fs::write(Self::path(), serde_json::to_string_pretty(&json)? + "\n")
    }

    pub fn scheme(&self) -> rune::ColorScheme {
        match self.mode.as_str() {
            "light" => rune::ColorScheme::Light,
            "system" => rune::ColorScheme::System,
            _ => rune::ColorScheme::Dark,
        }
    }

    /// The interface font at the shard metadata size (kit.size.xs).
    pub fn metadata_font(&self) -> rune::TextStyle {
        rune::TextStyle::new((self.font_size * 0.80).round(), 400.)
    }

    /// Text sizes for shards, from the base size: `xs` metadata ... `xl` panel titles.
    pub fn sizes(&self) -> [(&'static str, f32); 5] {
        let b = self.font_size;
        [("xs", self.metadata_font().size), ("sm", (b * 0.90).round()), ("md", b), ("lg", (b * 1.15).round()), ("xl", (b * 1.30).round())]
    }
}

pub fn themes_dir() -> PathBuf {
    crate::config_dir().join("themes")
}

/// Every theme, built-in and the user's, by name.
pub fn all() -> BTreeMap<String, Theme> {
    let mut themes = BTreeMap::new();
    for (name, text) in BUILT_IN {
        if let Some(t) = Theme::parse(name, text) {
            themes.insert(name.to_string(), t);
        }
    }
    for entry in std::fs::read_dir(themes_dir()).into_iter().flatten().flatten() {
        let path = entry.path();
        let (Some(name), Some("json")) = (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|s| s.to_str())) else { continue };
        if let Some(t) = std::fs::read_to_string(&path).ok().and_then(|text| Theme::parse(name, &text)) {
            themes.insert(name.to_owned(), t);
        }
    }
    themes
}

/// The pair of themes the settings pick, falling back to the defaults for unknown names.
#[derive(Clone, PartialEq)]
pub struct Looks {
    pub dark: Rc<Theme>,
    pub light: Rc<Theme>,
}

impl Looks {
    pub fn pick(settings: &Settings, themes: &BTreeMap<String, Theme>) -> Looks {
        let get = |name: &str, fallback: &str| Rc::new(themes.get(name).or_else(|| themes.get(fallback)).cloned().expect("built-in theme"));
        Looks { dark: get(&settings.theme_dark, DEFAULT_DARK), light: get(&settings.theme_light, DEFAULT_LIGHT) }
    }

    pub fn for_dark(&self, dark: bool) -> &Theme {
        if dark { &self.dark } else { &self.light }
    }

    /// The palette for shards: the theme of the mode the app is in (decided by the app, not
    /// Rune's appearance flag, so a forced light mode is light everywhere).
    pub fn palette(&self, dark: bool) -> Palette {
        let theme = Rc::new(self.for_dark(dark).clone());
        Rc::new(move |name, _| theme.color(name))
    }
}
