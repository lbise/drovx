//! A shard: a folder with `init.js` (and optionally `shard.json`) in the shards folder, run as one
//! sandboxed, hot-reloaded PsychoScript VM and shown as one panel.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;

use rune_psychoscript::{LogLevel, Script, ScriptOptions, Sources};

/// `shard.json`. Every field is optional.
#[derive(Default, Clone)]
pub struct Manifest {
    /// Panel width in points; without it the panel shares the free width.
    pub width: Option<f32>,
    /// Panels are ordered by `order`, then by folder name.
    pub order: i64,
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
    log: Rc<RefCell<Log>>,
}

impl Shard {
    pub fn open(name: &str, dir: &Path, log_dir: &Path) -> Shard {
        let log = Rc::new(RefCell::new(Log::new(log_dir.join(format!("{name}.log")))));
        let sink = log.clone();
        let host_dir = dir.to_path_buf();
        let options = ScriptOptions::new()
            .shadows(Rc::new(shadows))
            .setup(move |host| crate::host::install(host, &host_dir))
            .on_log(move |level, line| sink.borrow_mut().push(level, line));
        let sources = Sources::from_dir(dir).unwrap_or_else(|_| Sources::new());
        let script = Script::with_options(name, sources, options);
        if let Err(e) = script.watch(dir) {
            log.borrow_mut().push(LogLevel::Error, &format!("not watching {}: {e}", dir.display()));
        }
        Shard { name: name.to_owned(), dir: dir.to_path_buf(), manifest: Manifest::read(dir), script, logged_error: None, log }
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

/// `shadow: "sm" | "md" | "lg"`: a soft ambient shadow plus a tighter key shadow.
fn shadows(name: &str, dark: bool) -> Option<Vec<rune::Shadow>> {
    let (y, blur, alpha) = match name {
        "sm" => (1., 3., 0.18),
        "md" => (4., 12., 0.22),
        "lg" => (12., 32., 0.28),
        _ => return None,
    };
    let alpha = if dark { alpha * 2. } else { alpha };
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

/// The shard folders (those with an `init.js`) in `root`, by name.
pub fn scan(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("init.js").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    names
}
