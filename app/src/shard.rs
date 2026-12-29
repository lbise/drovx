//! A shard: a folder with `init.js` (and optionally `shard.json`) in the shards folder, run as one
//! sandboxed, hot-reloaded PsychoScript VM and shown as one panel.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;

use rune_psychoscript::{Data, HostNode, LogLevel, Script, ScriptOptions, Sources};

use crate::theme::{Looks, Settings};

/// `shard.json`. Every field is optional.
#[derive(Default, Clone)]
pub struct Manifest {
    /// Preferred sidebar (and headless check) width in points.
    pub width: Option<f32>,
    /// Panels are ordered by `order`, then by folder name.
    pub order: i64,
    pub initial_pin: bool,
    pub tab_only: bool,
    pub preview_for: Option<String>,
    /// What `run` may start: each entry is a command line's start, `"python3"` (any python3
    /// command) or `["python3", "fetch.py"]` (only that script).
    pub commands: Vec<Vec<String>>,
}

impl Manifest {
    pub fn read(dir: &Path) -> Manifest {
        let Ok(text) = std::fs::read_to_string(dir.join("shard.json")) else { return Manifest::default() };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return Manifest::default() };
        Manifest {
            width: json["width"].as_f64().map(|w| w as f32),
            order: json["order"].as_i64().unwrap_or(0),
            initial_pin: json["initialPlacement"] == "sidebar",
            preview_for: json["previewFor"].as_str().map(String::from),
            tab_only: json["placements"].as_array().is_some_and(|places| !places.iter().any(|p| p == "sidebar")),
            commands: json["commands"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| match c {
                            serde_json::Value::String(s) => Some(vec![s.clone()]),
                            serde_json::Value::Array(parts) => parts.iter().map(|p| p.as_str().map(str::to_owned)).collect(),
                            _ => None,
                        })
                        .filter(|c: &Vec<String>| !c.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// Every log line of every shard, for `drovx check` to print after a headless render.
pub static CHECK_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub struct Shard {
    pub name: String,
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub script: Script,
    /// The last error written to the log, so each new one is logged once.
    pub logged_error: Option<String>,
    /// How far the VM's memo salt was moved (see `restyle`).
    salt: u32,
    /// The chat shard's conversation (`@drovx/chat`): an agent pane's block, or `check`.
    pub chat: Option<String>,
    // The chat outlives its VM when a theme or font change restyles even hidden panes.
    transcript: Option<HostNode>,
    log: Rc<RefCell<Log>>,
    /// An error was logged since `probe` last looked (set by the log sink).
    errored: Rc<std::cell::Cell<bool>>,
    /// Why `render` throws, as `probe` last found: PsychoScript shows a render error as its own
    /// card and keeps `script.error()` empty, so a built-in shard's fallback needs this.
    render_error: Option<String>,
}

impl Shard {
    pub fn open(name: &str, dir: &Path, log_dir: &Path, looks: &Looks, settings: &Settings, dark: bool, kit: &Rc<str>) -> Shard {
        Shard::open_for(name, None, dir, log_dir, looks, settings, dark, kit)
    }

    /// The shard `name`, showing the conversation `chat` when it is the chat.
    #[allow(clippy::too_many_arguments)]
    pub fn open_for(name: &str, chat: Option<&str>, dir: &Path, log_dir: &Path, looks: &Looks, settings: &Settings, dark: bool, kit: &Rc<str>) -> Shard {
        let log = Rc::new(RefCell::new(Log::new(log_dir.join(format!("{name}.log")))));
        let errored = Rc::new(std::cell::Cell::new(false));
        let chat = chat.map(str::to_owned);
        let transcript = chat.as_ref().map(|_| crate::nodes::transcript());
        let script = start(name, chat.as_deref().zip(transcript.as_ref()), dir, &log, &errored, looks, settings, dark, kit);
        Shard { name: name.to_owned(), dir: dir.to_path_buf(), manifest: Manifest::read(dir), script, logged_error: None, salt: 0, chat, transcript, log, errored, render_error: None }
    }

    /// Why the shard shows no working view: it did not load, or its `render` throws.
    pub fn failure(&self) -> Option<String> {
        self.script.error().map(|e| e.to_string()).or_else(|| self.render_error.clone())
    }

    /// For a built-in shard, whose failure shows a fallback: after an error was logged, or while
    /// `render` is known to throw and the script may have changed (`changed`), renders once
    /// outside the view to learn whether `render` throws. Costs nothing while all is well.
    pub fn probe(&mut self, changed: bool, dark: bool) {
        if !self.errored.take() && !(changed && self.render_error.is_some()) {
            return;
        }
        let render = self.script.module().and_then(|m| self.script.with_ctx(|ctx| m.get_fn(ctx, "render")).flatten());
        self.render_error = match render {
            // Not loaded: `script.error()` says why.
            None => None,
            Some(f) => self.script.try_render_fn::<crate::State>(dark, &f, &[]).err().map(|e| e.message),
        };
        // The probe's own failure is logged too; it is not news.
        self.errored.set(false);
    }

    /// A new VM with the new theme and sizes (which a VM takes at its start), carrying the old
    /// one's `saveHotState()` into `loadHotState`, as a hot reload does.
    pub fn restyle(&mut self, looks: &Looks, settings: &Settings, dark: bool, kit: &Rc<str>, waker: Option<&rune::Waker>) {
        let hot = self.script.query("saveHotState", []).ok();
        self.script = start(&self.name, self.chat.as_deref().zip(self.transcript.as_ref()), &self.dir, &self.log, &self.errored, looks, settings, dark, kit);
        // Rune memoizes a script's view by its name, render count and a salt, and a new VM starts
        // the first two over: without this, the new VM's first renders would show the old VM's
        // cached views (in the old theme). Each `set_palette` moves the salt one step; the new VM's
        // salt goes past the old one's, so no old view matches.
        self.salt += 1;
        for _ in 0..self.salt {
            self.script.set_palette(looks.palette(dark));
        }
        if let Some(w) = waker {
            self.script.set_waker(w.clone());
        }
        if let Some(hot) = hot.filter(|h| !matches!(h, Data::Nil)) {
            let _ = self.script.query("loadHotState", [hot]);
        }
    }

    /// Redraws the shard though its own state did not change (what it reads from the app did).
    pub fn refresh(&mut self, looks: &Looks, dark: bool) {
        self.salt += 1;
        self.script.set_palette(looks.palette(dark));
    }

    pub fn log(&self, level: LogLevel, line: &str) {
        self.log.borrow_mut().push(level, line);
    }

    /// Logs a newly failed script once (a reload failure is logged by PsychoScript itself).
    pub fn note_error(&mut self) {
        let error = self.script.error().map(|e| e.to_string());
        if error != self.logged_error {
            if let Some(e) = &error {
                self.log.borrow_mut().push(LogLevel::Error, &format!("stopped: {e}"));
            }
            self.logged_error = error;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn start(name: &str, pane: Option<(&str, &HostNode)>, dir: &Path, log: &Rc<RefCell<Log>>, errored: &Rc<std::cell::Cell<bool>>, looks: &Looks, settings: &Settings, dark: bool, kit: &Rc<str>) -> Script {
    let chat = pane.map(|(id, _)| id);
    let (sink, errored) = (log.clone(), errored.clone());
    let host_dir = dir.to_path_buf();
    let theme = crate::host::ThemeInfo::new(looks, settings, dark, kit.clone());
    let base = rune::TextStyle::new(settings.font_size, 400.);
    let app = BUILTIN.iter().any(|(n, _)| *n == name);
    // Rune memoizes a script's view by its name: each agent pane's chat needs its own.
    let script_name = chat.map_or_else(|| name.to_owned(), |id| format!("{name}:{id}"));
    let mut options = ScriptOptions::new()
        .palette(looks.palette(dark))
        .text(base, [400., 500., 600., 700.])
        .shadows(Rc::new(shadows))
        .node(crate::icons::node(settings.font_size))
        .node(crate::nodes::chart::node(settings.metadata_font()))
        .node(crate::nodes::markdown(settings.font_size, chat.map(str::to_owned)))
        .node(crate::nodes::input(settings.font_size, script_name.clone(), chat.map(str::to_owned)))
        .node(crate::nodes::image(settings.font_size, chat.map(str::to_owned)));
    if app {
        options = options.node(crate::host::font_text_node(settings.font_size));
    }
    if let Some((id, transcript)) = pane {
        options = options.node(transcript.clone()).node(crate::nodes::message(settings.font_size)).node(crate::nodes::picker_region(id.to_owned()))
            .around(|state, mut tx, run| {
                run(tx.as_deref_mut());
                if let (Some(s), Some(tx)) = (state.downcast_mut::<crate::State>(), tx) {
                    crate::nodes::finish_picker_click(s, tx);
                }
            });
    }
    let chat = chat.map(str::to_owned);
    let options = options
        .setup(move |host| crate::host::install(host, &host_dir, &theme, app, chat.as_deref()))
        .on_log(move |level, line| {
            if level == LogLevel::Error {
                errored.set(true);
            }
            sink.borrow_mut().push(level, line)
        });
    let sources = Sources::from_dir(dir).unwrap_or_else(|_| Sources::new());
    let script = Script::with_options(&script_name, sources, options);
    if let Err(e) = script.watch(dir) {
        log.borrow_mut().push(LogLevel::Error, &format!("not watching {}: {e}", dir.display()));
    }
    script
}

/// `shadow: "sm" | "md" | "lg"`: a soft ambient shadow plus a tighter key shadow.
fn shadows(name: &str, dark: bool) -> Option<Vec<rune::Shadow>> {
    let (y, blur, light, dark_alpha) = match name {
        "sm" => (1., 3., 0.06, 0.30),
        "md" => (4., 12., 0.08, 0.40),
        "lg" => (12., 32., 0.12, 0.50),
        _ => return None,
    };
    let alpha = if dark { dark_alpha } else { light };
    let black = |a: f32| rune::Color { r: 0., g: 0., b: 0., a };
    Some(vec![
        rune::Shadow { x: 0., y, blur, spread: 0., color: black(alpha), inset: false },
        rune::Shadow { x: 0., y: y / 4., blur: blur / 4., spread: 0., color: black(alpha), inset: false },
    ])
}

/// The shard's recent log lines, mirrored to `<state>/drovx/logs/<shard>.log` for the agent.
struct Log {
    path: PathBuf,
    lines: VecDeque<String>,
}

impl Log {
    fn new(path: PathBuf) -> Log {
        let log = Log { path, lines: VecDeque::new() };
        log.write();
        log
    }

    fn push(&mut self, level: LogLevel, line: &str) {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let line = format!("{stamp} {level:?}: {line}");
        if !crate::checking() {
            eprintln!("{} {line}", self.path.file_stem().and_then(|s| s.to_str()).unwrap_or("?"));
        }
        CHECK_LOG.lock().unwrap().push(line.clone());
        self.lines.push_back(line);
        while self.lines.len() > 200 {
            self.lines.pop_front();
        }
        self.write();
    }

    fn write(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::File::create(&self.path) {
            for line in &self.lines {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}

/// Hard-coded colours (`"#rrggbb"` strings, `ui.hex(`) and text sizes (`size: 12`) in a shard's
/// scripts: each a warning, since such a shard does not follow the theme or the text size.
pub fn hex_warnings(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "js")).collect();
    files.sort();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_owned();
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let hexes: Vec<&str> = code
                .match_indices("\"#")
                .chain(code.match_indices("'#"))
                .filter_map(|(at, _)| {
                    let rest = &code[at + 2..];
                    let n = rest.chars().take_while(|c| c.is_ascii_hexdigit()).count();
                    let quote = &code[at..at + 1];
                    (matches!(n, 3 | 4 | 6 | 8) && rest[n..].starts_with(quote)).then(|| &code[at + 1..at + 2 + n])
                })
                .collect();
            for hex in hexes {
                out.push(format!("{name}:{}: hard-coded colour {hex}: use a colour name (accent, success, warning, danger, info, muted, ...; with -bg for a tint) so the shard follows the theme", i + 1));
            }
            for (at, _) in code.match_indices("size:") {
                let rest = code[at + 5..].trim_start();
                let n: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
                let word_start = at == 0 || !code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                if word_start && !n.is_empty() {
                    out.push(format!("{name}:{}: hard-coded size {n}: use kit.size.xs / sm / md / lg / xl so the shard follows the text size setting", i + 1));
                }
            }
            if code.contains("ui.hex(") {
                out.push(format!("{name}:{}: ui.hex(...) hard-codes a colour: use a colour name so the shard follows the theme", i + 1));
            }
        }
    }
    out
}

/// The built-in shards, which drovx's own UI is made of, and their files. A folder of the same
/// name in the shards folder replaces one.
pub const BUILTIN: &[(&str, &[(&str, &str)])] = &[
    ("usage", &[("init.js", include_str!("../shards/usage/init.js")), ("shard.json", include_str!("../shards/usage/shard.json"))]),
    ("settings", &[("init.js", include_str!("../shards/settings/init.js")), ("shard.json", include_str!("../shards/settings/shard.json"))]),
    ("workspaces", &[("init.js", include_str!("../shards/workspaces/init.js")), ("shard.json", include_str!("../shards/workspaces/shard.json"))]),
    ("tabs", &[("init.js", include_str!("../shards/tabs/init.js")), ("shard.json", include_str!("../shards/tabs/shard.json"))]),
    ("chat", &[("init.js", include_str!("../shards/chat/init.js")), ("shard.json", include_str!("../shards/chat/shard.json"))]),
];

/// The built-in shard each agent pane shows (one per pane), not opened at the start.
pub const CHAT: &str = "chat";

/// Where the shard `name` runs from: its folder in `root`; else, for a built-in one, the source in
/// drovx's repository in a debug build (so editing it hot-reloads), or its bundled files written to
/// `<state>/drovx/builtin/<name>`.
pub fn dir(root: &Path, name: &str) -> PathBuf {
    let own = root.join(name);
    let Some((_, files)) = BUILTIN.iter().find(|(n, _)| *n == name) else { return own };
    if own.join("init.js").is_file() {
        return own;
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("shards").join(name);
    if cfg!(debug_assertions) && repo.join("init.js").is_file() {
        return repo;
    }
    let dir = crate::state_dir().join("builtin").join(name);
    let _ = std::fs::create_dir_all(&dir);
    for (file, text) in *files {
        let path = dir.join(file);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(*text) {
            let _ = std::fs::write(&path, text);
        }
    }
    dir
}

/// The shard folders (those with an `init.js`) in `root`, by name, but for built-in shards' names.
pub fn scan(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("init.js").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && !BUILTIN.iter().any(|(b, _)| b == n))
        .collect();
    names.sort();
    names
}
