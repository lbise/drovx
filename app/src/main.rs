//! drovx: a window of shards, panels an agent writes in JavaScript and the window hot-reloads.
//!
//! The shards folder is `$DROVX_SHARDS`, else `~/.config/drovx/shards`: each folder in it with an
//! `init.js` is a panel. Logs go to `~/.local/state/drovx/logs/<shard>.log`.
//!
//! ```sh
//! drovx                                  # the window
//! drovx check <shard> [--mock KEY=ANSWER]... [--out x.png] [--wait 3] [--size 520x800]
//!                                        # render one shard headless, print its log; exit 1 on errors.
//!                                        # --wait is the shard's own (simulated) time; commands it
//!                                        # runs are awaited for real, up to 30 s. --mock fakes them.
//! ```
//! Other arguments go to Rune's tooling (`--snap`, `--tree`, `--size`, `--at`, ...).

mod frame;
mod host;
mod shard;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rune::{AppSpec, Cx, El, Transition, Tx, Waker, col, row, text};
use rune_kit::Kit;
use shard::{Manifest, Shard};

struct State {
    kit: Kit,
    root: PathBuf,
    log_dir: PathBuf,
    /// `drovx check`: only this shard, and no watching for new ones.
    only: Option<String>,
    shards: Vec<Shard>,
    /// The scanner's latest view of the folder: shard names and a stamp of their `shard.json`s.
    found: Arc<Mutex<(Vec<String>, u64)>>,
    seen: u64,
    waker: Option<Waker>,
}

/// Running in WSL (its kernel), however this process was started.
pub fn wsl() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|r| r.to_lowercase().contains("microsoft"))
}

/// In `drovx check` (one shard, headless).
pub fn checking() -> bool {
    ONLY.lock().unwrap().is_some()
}

/// drovx draws its own frame (borderless window): under WSLg, and never in a headless check.
fn own_frame() -> bool {
    wsl() && !checking()
}

/// Modules shared by shards' helper scripts (on their `PYTHONPATH`): `$DROVX_LIB`, else
/// `~/.config/drovx/lib`.
pub fn lib_dir() -> PathBuf {
    std::env::var_os("DROVX_LIB").map(PathBuf::from).unwrap_or_else(|| home().join(".config/drovx/lib"))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn shards_root() -> PathBuf {
    std::env::var_os("DROVX_SHARDS").map(PathBuf::from).unwrap_or_else(|| home().join(".config/drovx/shards"))
}

fn log_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("drovx/logs")
}

/// What `drovx check` asked for, read by `init` (which takes no arguments).
static ONLY: Mutex<Option<String>> = Mutex::new(None);
/// `drovx check`: until when (real time) to wait for the shard's commands. Rune's headless clock is
/// simulated, so without this the snapshot would be taken before any command returned.
static CHECK_DEADLINE: Mutex<Option<std::time::Instant>> = Mutex::new(None);

fn init() -> State {
    let root = shards_root();
    let _ = std::fs::create_dir_all(&root);
    let only = ONLY.lock().unwrap().clone();
    let mut s = State {
        kit: Kit::neutral(true),
        log_dir: log_dir(),
        found: Arc::new(Mutex::new((Vec::new(), 0))),
        seen: 0,
        waker: None,
        root,
        only,
        shards: Vec::new(),
    };
    let names = match &s.only {
        Some(name) => vec![name.clone()],
        None => shard::scan(&s.root),
    };
    sync(&mut s, names);
    s
}

/// Opens new shards, drops removed ones, re-reads every `shard.json`, keeps the panel order.
fn sync(s: &mut State, names: Vec<String>) {
    s.shards.retain(|sh| names.contains(&sh.name));
    for name in names {
        match s.shards.iter_mut().find(|sh| sh.name == name) {
            Some(sh) => sh.manifest = Manifest::read(&sh.dir),
            None => {
                let dir = s.root.join(&name);
                s.shards.push(Shard::open(&name, &dir, &s.log_dir));
            }
        }
    }
    s.shards.sort_by(|a, b| (a.manifest.order, &a.name).cmp(&(b.manifest.order, &b.name)));
}

/// A stamp that changes when a shard appears, goes, or edits its `shard.json`.
fn stamp(root: &std::path::Path, names: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for name in names {
        name.hash(&mut h);
        let modified = std::fs::metadata(root.join(name).join("shard.json")).and_then(|m| m.modified()).ok();
        modified.hash(&mut h);
    }
    h.finish()
}

fn setup(s: &mut State, waker: Waker) {
    for sh in &s.shards {
        sh.script.set_waker(waker.clone());
    }
    s.waker = Some(waker.clone());
    if s.only.is_some() {
        return;
    }
    // Watch the folder for shards coming and going: a scan a second, waking the UI only on change.
    let (root, found) = (s.root.clone(), s.found.clone());
    std::thread::spawn(move || {
        let mut last = 0;
        loop {
            let names = shard::scan(&root);
            let now = stamp(&root, &names);
            if now != last {
                last = now;
                *found.lock().unwrap() = (names, now);
                waker();
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let (names, stamp) = s.found.lock().unwrap().clone();
    if stamp != s.seen && s.only.is_none() {
        s.seen = stamp;
        let before: Vec<String> = s.shards.iter().map(|sh| sh.name.clone()).collect();
        sync(s, names);
        if let Some(waker) = s.waker.clone() {
            for sh in s.shards.iter().filter(|sh| !before.contains(&sh.name)) {
                sh.script.set_waker(waker.clone());
            }
        }
        changed = true;
    }
    if let Some(deadline) = *CHECK_DEADLINE.lock().unwrap() {
        while host::PENDING.load(std::sync::atomic::Ordering::SeqCst) > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    for sh in &mut s.shards {
        changed |= sh.script.poll(now, tx);
        sh.note_error();
        if s.only.is_some() {
            let m = sh.script.metrics();
            *CHECK_METRICS.lock().unwrap() = (m.vm_calls, m.vm_time, m.renders);
        }
    }
    changed
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let body = panels(s, cx);
    if own_frame() { frame::wrap(body, &s.kit, cx) } else { body }
}

fn panels(s: &State, cx: &mut Cx<State>) -> El {
    if s.shards.is_empty() {
        return col()
            .w_full()
            .h_full()
            .center()
            .gap(8.)
            .fill(s.kit.c.page)
            .child(text("No shards yet").font(s.kit.ty.caption()))
            .child(text(format!("Ask your agent to make one in {}", s.root.display())).color(s.kit.c.text_muted));
    }
    let mut panels = row().w_full().h_full().gap(1.).fill(s.kit.c.border_muted);
    for sh in &s.shards {
        let mut panel = col().key(sh.name.as_str()).h_full().min_w(0.).min_h(0.).clip_rounded(0.).fill(s.kit.c.page);
        panel = match sh.manifest.width {
            Some(w) => panel.w(w),
            None => panel.grow(1.),
        };
        // A new panel fades in; panels make room for it smoothly.
        panels = panels.child(
            panel
                .transition(Transition::opacity().combined(Transition::scale(0.98)))
                .animate_layout()
                .child(sh.script.view(cx)),
        );
    }
    panels
}

struct Check {
    name: String,
    out: PathBuf,
    wait: String,
    size: String,
    mocks: Vec<(String, String)>,
}

const CHECK_USAGE: &str = "usage: drovx check <shard> [--mock KEY=ANSWER]... [--out x.png] [--wait seconds] [--size WxH]
  --mock KEY=ANSWER  a command with an argument equal to KEY is not run and answers instead:
                     exit:<code>:<stderr>  stdout:<text>  @<file> (its stdout)  hang (never answers: loading)
                     e.g. --mock fetch.py=exit:1:boom   --mock 'fetch.py=stdout:{\"items\": []}'";

fn parse_check(args: &[String]) -> Result<Check, String> {
    let name = args.first().filter(|n| !n.starts_with('-')).ok_or(CHECK_USAGE)?;
    let width = Manifest::read(&shards_root().join(name)).width.unwrap_or(520.);
    let mut check = Check { name: name.clone(), out: PathBuf::new(), wait: "3".into(), size: format!("{}x800", width as u32), mocks: Vec::new() };
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or(format!("{flag} needs a value\n{CHECK_USAGE}"))?.clone();
        match flag.as_str() {
            "--out" => check.out = PathBuf::from(value),
            "--wait" => check.wait = value,
            "--size" => check.size = value,
            "--mock" => {
                let (key, answer) = value.split_once('=').ok_or(format!("--mock takes KEY=ANSWER, got {value:?}"))?;
                check.mocks.push((key.to_owned(), answer.to_owned()));
            }
            _ => return Err(format!("unknown flag {flag}\n{CHECK_USAGE}")),
        }
    }
    if !shards_root().join(name).join("init.js").is_file() {
        return Err(format!("no shard {name}: {} has no init.js", shards_root().join(name).display()));
    }
    Ok(check)
}

/// `drovx check`, the outer process: picks a fresh PNG name (so no viewer shows a stale one), runs
/// the render in a child, and passes on only what concerns the shard (not Rune's frame stats).
fn check_outer(mut c: Check) -> ! {
    if c.out.as_os_str().is_empty() {
        let tmp = std::env::temp_dir();
        let prefix = format!("drovx-check-{}-", c.name);
        for old in std::fs::read_dir(&tmp).into_iter().flatten().flatten() {
            if old.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_file(old.path());
            }
        }
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        c.out = tmp.join(format!("{prefix}{ms}.png"));
    }
    let mut args = vec!["check".to_owned(), c.name.clone(), "--out".into(), c.out.display().to_string(), "--wait".into(), c.wait.clone(), "--size".into(), c.size.clone()];
    for (key, answer) in &c.mocks {
        args.push("--mock".into());
        args.push(format!("{key}={answer}"));
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("drovx"));
    let child = std::process::Command::new(exe)
        .args(args)
        .env("DROVX_CHECK_CHILD", "1")
        .env("RUNE_PERF_WARN", "0")
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot run the check: {e}");
            std::process::exit(2);
        }
    };
    use std::io::BufRead;
    for line in std::io::BufReader::new(child.stderr.take().expect("piped")).lines().map_while(Result::ok) {
        if !line.starts_with("rune: ") {
            eprintln!("{line}");
        }
    }
    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(2);
    std::process::exit(code);
}

/// The shard's JavaScript time during a check: (calls, total, renders), for the report.
static CHECK_METRICS: Mutex<(u64, std::time::Duration, u64)> = Mutex::new((0, std::time::Duration::ZERO, 0));

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let check = match args.first().map(String::as_str) {
        Some("check") => match parse_check(&args[1..]) {
            Ok(c) if std::env::var_os("DROVX_CHECK_CHILD").is_none() => check_outer(c),
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        },
        _ => None,
    };
    let rune_args = match &check {
        Some(c) => {
            *ONLY.lock().unwrap() = Some(c.name.clone());
            *host::MOCKS.lock().unwrap() = c.mocks.clone();
            *CHECK_DEADLINE.lock().unwrap() = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
            vec!["--snap".into(), c.out.display().to_string(), "--size".into(), c.size.clone(), "--at".into(), c.wait.clone()]
        }
        None => args,
    };
    let spec = AppSpec { setup: Some(setup), poll: Some(poll), ..AppSpec::new("drovx", (1280., 800.), init, view) };
    // Under WSLg, Rune's window loses its Wayland connection right after it maps ("Broken pipe")
    // unless it is borderless, so there drovx draws its own frame (frame.rs). (Through X11 the
    // normal frame works, but WSLg hides the mouse pointer over the window.)
    rune::App::new(spec)
        .args(rune_args)
        .window_options(rune::WindowOptions { borderless: own_frame(), ..Default::default() })
        .run();
    if let Some(c) = check {
        let log = shard::CHECK_LOG.lock().unwrap();
        let errors = log.iter().filter(|l| l.contains(" Error: ") || l.contains(" Warn: ")).count();
        let (calls, time, renders) = *CHECK_METRICS.lock().unwrap();
        let mean = if calls > 0 { time.as_secs_f64() * 1000. / calls as f64 } else { 0. };
        println!("render: {}", c.out.display());
        println!("javascript: {calls} calls ({renders} renders), {:.1} ms in all, {mean:.2} ms a call (budget 250 ms a call)", time.as_secs_f64() * 1000.);
        println!("log ({} lines, {errors} errors or warnings):", log.len());
        for line in log.iter() {
            println!("  {line}");
        }
        std::process::exit(if errors > 0 { 1 } else { 0 });
    }
}
