//! drovx: a Rex client (workspaces, tabs and terminal panes, `rex/`) beside shards, panels an
//! agent writes in JavaScript and the window hot-reloads.
//!
//! The shards folder is `$DROVX_SHARDS`, else `~/.config/drovx/shards`: each folder in it with an
//! `init.js` is a panel. Logs go to `~/.local/state/drovx/logs/<shard>.log`.
//!
//! The command line is [`USAGE`]: the window, `check` (one shard headless: its `--wait` is the
//! shard's own simulated time; commands it runs are awaited for real, up to 30 s, or faked with
//! `--mock`), `snap` (the live window offscreen, through `dev --snap`), `--skill`, and `dev`, which hands its arguments to Rune's developer tools.

mod agent;
mod ask;
mod frame;
mod host;
mod hosts;
mod icons;
mod install;
mod keymap;
mod links;
mod nodes;
mod rex;
mod settings;
mod shard;
#[cfg(test)]
mod shard_tabs;
mod skills;
mod ssh;
mod theme;
mod usage;
mod work;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rune::{AppSpec, Cx, El, KeyEvent, Tx, Waker, col};
use shard::{Manifest, Shard};
use theme::{Looks, Settings, Theme};

pub struct State {
    root: PathBuf,
    log_dir: PathBuf,
    /// `drovx check`: only this shard, and no watching for new ones.
    only: Option<String>,
    shards: Vec<Shard>,
    /// The scanner's latest view of the folders: shard names, and a stamp that moves when a shard
    /// comes or goes, a `shard.json` changes, or the settings or user themes do.
    found: Arc<Mutex<(Vec<String>, u64)>>,
    seen: u64,
    waker: Option<Waker>,
    pub settings: Settings,
    pub themes: BTreeMap<String, Theme>,
    looks: Looks,
    /// The mode the shards were started in, and the one the view last saw (they differ for a
    /// moment when `system` mode follows the OS).
    dark: bool,
    want_dark: Cell<bool>,
    /// drovx's own UI, built-in shards (`shard::BUILTIN`): the settings tab, the workspace list
    /// and the tab bar (none in `drovx check`).
    pub builtins: Vec<Shard>,
    /// The Rex client's state as the `workspaces` and `tabs` shards last read it.
    rex_seen: String,
    /// Reveal a tab on navigation, not on a status refresh while the strip is scrolled away.
    revealed_tab: Option<(String, Option<String>, String)>,
    /// `@drovx/kit`'s source, as the shards' VMs loaded it.
    kit: std::rc::Rc<str>,
    /// The Rex client: workspaces and their panes (not connected in `drovx check`).
    pub rex: rex::client::Client,
    /// Connected clients other than the one on screen, by SSH target ("" is local).
    background: BTreeMap<String, rex::client::Client>,
    /// The shortcuts, from the settings' `keys` section.
    pub keymap: keymap::Keymap,
    symbols_loaded: bool,
    /// Text fields' edits (`ui.input`), by key: what Rune edits (`nodes.rs`).
    pub inputs: std::collections::HashMap<String, rune::TextEdit>,
    /// Agent panes, by block: each one's conversation and the chat shard showing it.
    pub agents: BTreeMap<String, AgentPane>,
    /// When the dead sockets of gone panes were last removed (`agent::sweep`).
    pub agents_swept: std::time::Instant,
    /// An outside press whose chat is waiting for a click or cancellation (nodes.rs).
    picker_dismissal: Option<rune_psychoscript::Press>,
    picker_released: bool,
    links: links::Links,
    /// Brief feedback and its expiry on Rune's clock.
    toast: Option<(String, f64)>,
    /// The leader was pressed: the next key is a leader sequence's (`keymap.rs`).
    pub leader: bool,
}

/// An agent pane: its conversation with the agent host, and the chat (a built-in shard).
pub struct AgentPane {
    target: String,
    block: String,
    pub conversation: Arc<agent::Conversation>,
    pub shard: Shard,
}

impl State {
    /// The theme in use.
    pub fn theme(&self) -> &Theme {
        self.looks.for_dark(self.dark)
    }

    /// The built-in shard `name`, when open.
    pub fn builtin(&self, name: &str) -> Option<&Shard> {
        self.builtins.iter().find(|sh| sh.name == name)
    }

    /// Every open shard: the user's and drovx's own (agent panes' chats among them).
    fn all_shards(&mut self) -> impl Iterator<Item = &mut Shard> {
        self.shards.iter_mut().chain(self.builtins.iter_mut()).chain(self.agents.values_mut().map(|p| &mut p.shard))
    }
}

/// Running in WSL (its kernel), however this process was started.
pub fn wsl() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|r| r.to_lowercase().contains("microsoft"))
}

/// Mesa's Vulkan driver over Direct3D 12 (dzn, "dozen"): WSL's way to the Windows GPU. Ubuntu's
/// Mesa leaves it out; kisak-mesa's has it.
const DZN_ICDS: [&str; 2] = ["/usr/share/vulkan/icd.d/dzn_icd.json", "/usr/local/share/vulkan/icd.d/dzn_icd.json"];

/// Under WSL, draws on the GPU through dzn when it is installed: Mesa's other Vulkan driver there,
/// lavapipe, paints every frame on the CPU (about 100 ms a frame, against 3 on the GPU). Only dzn
/// is handed to the Vulkan loader: Rune takes a non-conformant driver like dzn only when no
/// conformant one is there. Not when the user chose drivers (`VK_DRIVER_FILES`,
/// `VK_ICD_FILENAMES`) or the CPU (`DROVX_GPU=cpu`, also how a failed start comes back).
/// Must run before any thread starts. True when dzn was chosen.
fn choose_wsl_gpu() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if !wsl() || set("VK_DRIVER_FILES") || set("VK_ICD_FILENAMES") || std::env::var("DROVX_GPU").is_ok_and(|v| v == "cpu") {
        return false;
    }
    let Some(icd) = DZN_ICDS.into_iter().find(|p| std::path::Path::new(p).is_file()) else { return false };
    // SAFETY: called first thing in `main`, before drovx or Rune start a thread.
    unsafe { std::env::set_var("VK_DRIVER_FILES", icd) };
    true
}

/// The window could not start on dzn: drovx starts again on the CPU, saying why.
fn restart_on_cpu(error: &str) -> ! {
    use std::os::unix::process::CommandExt;
    eprintln!("drovx: the GPU (dzn) failed: {error}\ndrovx: starting again on the CPU (lavapipe)");
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("drovx"));
    let e = std::process::Command::new(exe).args(std::env::args_os().skip(1)).env("DROVX_GPU", "cpu").env_remove("VK_DRIVER_FILES").exec();
    eprintln!("drovx: cannot start again: {e}");
    std::process::exit(1);
}

/// In `drovx check` (one shard, headless).
pub fn checking() -> bool {
    ONLY.lock().unwrap().is_some()
}

/// drovx draws its own frame (borderless window): under WSLg, and never in a headless check.
fn own_frame() -> bool {
    wsl() && !checking()
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// `$DROVX_HOME`: a home of its own for drovx's files (`config/`, `state/`), so a development
/// build (`run.sh`) does not touch the installed drovx's settings, kit and drafts.
fn drovx_home() -> Option<PathBuf> {
    std::env::var_os("DROVX_HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// `~/.config/drovx` (`$DROVX_HOME/config`): settings, themes, shards, lib.
pub fn config_dir() -> PathBuf {
    drovx_home().map(|h| h.join("config")).unwrap_or_else(|| home().join(".config/drovx"))
}

/// The kit's built-in source, copied to `~/.config/drovx/kit/kit.js` when that is missing.
const KIT: &str = include_str!("../kit/kit.js");

pub fn kit_path() -> PathBuf {
    config_dir().join("kit/kit.js")
}

/// The kit's source: the user's copy. drovx writes it from the built-in one when it is missing, or
/// when it is still the built-in kit drovx last wrote (`.builtin.js` beside it) and drovx's kit has
/// changed since; a copy the user or an agent edited is kept.
fn read_kit() -> String {
    let path = kit_path();
    let record = path.with_file_name(".builtin.js");
    let live = std::fs::read_to_string(&path).ok();
    let untouched = live.is_none() || live == std::fs::read_to_string(&record).ok();
    if untouched && live.as_deref() != Some(KIT) && !checking() {
        let _ = std::fs::create_dir_all(path.parent().expect("kit folder"));
        let _ = std::fs::write(&path, KIT);
        let _ = std::fs::write(&record, KIT);
        return KIT.to_owned();
    }
    live.unwrap_or_else(|| KIT.to_owned())
}

/// `<state>/drovx` (`$XDG_STATE_HOME`, else `~/.local/state`; `$DROVX_HOME/state`): logs,
/// built-in shards' files, drafts.
pub fn state_dir() -> PathBuf {
    drovx_home().map(|h| h.join("state")).unwrap_or_else(shared_state_dir)
}

/// `<state>/drovx` whatever `$DROVX_HOME` says: what drovx shares with the agent hosts, which do
/// not see drovx's environment (Rex starts them).
pub fn shared_state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("drovx")
}

/// `0.1.0 (v0.1.0-3-gfb22508)`: the version, and the build's `git describe` (`$DROVX_BUILD` when
/// it was built, set by `scripts/install.sh`), else `dev`.
pub fn version() -> String {
    format!("{} ({})", env!("CARGO_PKG_VERSION"), option_env!("DROVX_BUILD").unwrap_or("dev"))
}

/// The installed font families (fontconfig's), for the font pickers: interface (proportional,
/// plus the bundled Inter) and code (monospace), each sorted; and each family's files. The watcher
/// re-reads them every few seconds, so a font installed while drovx runs can be picked at once.
#[derive(PartialEq)]
pub struct Fonts {
    pub interface: Vec<String>,
    pub code: Vec<String>,
    files: BTreeMap<String, Vec<PathBuf>>,
}

static FONTS: Mutex<Option<Arc<Fonts>>> = Mutex::new(None);
/// Fonts the watcher found since: the new list, and the files of families Rune had not loaded.
static NEW_FONTS: Mutex<Option<NewFonts>> = Mutex::new(None);
type NewFonts = (Arc<Fonts>, Vec<Vec<u8>>);

pub fn fonts() -> Arc<Fonts> {
    FONTS.lock().unwrap().get_or_insert_with(|| Arc::new(list_fonts())).clone()
}

/// fontconfig's families (`fc-list`, a few milliseconds: it reads fontconfig's cache).
fn list_fonts() -> Fonts {
    let out = std::process::Command::new("fc-list").args([":", "family", "spacing", "file"]).output().map(|o| o.stdout).unwrap_or_default();
    let (mut interface, mut code, mut files) = (vec!["Inter".to_owned()], Vec::new(), BTreeMap::<String, Vec<PathBuf>>::new());
    for line in String::from_utf8_lossy(&out).lines() {
        // `path: Family[,Other name][:spacing=N]`: 90 (dual), 100 (mono) and 110 (charcell) are fixed width.
        let Some((file, rest)) = line.split_once(": ") else { continue };
        let (names, spacing) = rest.split_once(":spacing=").unwrap_or((rest, "0"));
        let Some(family) = names.split(',').next().map(str::trim).filter(|f| !f.is_empty()) else { continue };
        let list = if spacing.trim().parse::<u32>().unwrap_or(0) >= 90 { &mut code } else { &mut interface };
        list.push(family.to_owned());
        files.entry(family.to_owned()).or_default().push(PathBuf::from(file));
    }
    for list in [&mut interface, &mut code] {
        list.sort_by_key(|f| f.to_lowercase());
        list.dedup();
    }
    code.retain(|f| !interface.contains(f));
    for paths in files.values_mut() {
        paths.sort();
    }
    Fonts { interface, code, files }
}

/// Whether `family` is installed (or bundled: Inter); else a stand-in draws.
pub fn font_installed(family: &str) -> bool {
    let f = fonts();
    f.interface.iter().chain(&f.code).any(|x| x.eq_ignore_ascii_case(family))
}

/// The settings' fonts as Rune's sans and mono slots: each falls back to the bundled Inter and the
/// system monospace when missing.
fn families(settings: &Settings) -> (String, String) {
    let css = |f: &str| format!("'{}'", f.replace(['\\', '\''], ""));
    (format!("{}, 'Inter'", css(&settings.ui_font)), format!("{}, '{SYMBOLS_FAMILY}', ui-monospace", css(&settings.mono_font)))
}

/// Nerd Fonts' symbols (from rex-rune, MIT: `fonts/SymbolsNerdFont-LICENSE`), after the code font,
/// so a status line drawn for a Nerd Font shows its icons whatever the code font is.
const SYMBOLS: &[u8] = include_bytes!("../fonts/SymbolsNerdFont-Regular.ttf");
const SYMBOLS_FAMILY: &str = "Symbols Nerd Font";

/// What a built-in shard asks of the app (`@drovx/app`), done on the UI thread's next poll.
pub enum Request {
    /// Apply the settings just saved.
    Apply,
    /// Close the settings tab.
    Close,
    UsageChanged,
    /// Something of the Rex client's: show or make a workspace or tab.
    Rex(rex::client::Action),
    Connection(String, bool),
    AcceptHostKey(String, String),
    Workspace(String, rex::client::Action),
    /// Put this text on the clipboard.
    Copy(String, rune_psychoscript::Completer),
    OpenFailed(String),
    PickImages(String),
    CopyImage(String, String),
    /// Glide the scroll viewport keyed so (or holding the element keyed so) to its end.
    ScrollToBottom(String),
    /// Scroll the element keyed so into the middle of its viewport.
    ScrollCenter(String),
    /// Look at or set up the agent skills on a machine (`""`: this one, else a connected host).
    Skills(String, skills::Op, rune_psychoscript::Completer),
}

static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());
static WAKER: Mutex<Option<Waker>> = Mutex::new(None);

/// Redraws the window (from any thread).
pub fn wake() {
    if let Some(w) = WAKER.lock().unwrap().as_ref() {
        w();
    }
}

pub fn request(r: Request) {
    REQUESTS.lock().unwrap().push(r);
    if let Some(w) = WAKER.lock().unwrap().as_ref() {
        w();
    }
}

/// Modules shared by shards' helper scripts (on their `PYTHONPATH`): `$DROVX_LIB`, else
/// `~/.config/drovx/lib`.
pub fn lib_dir() -> PathBuf {
    std::env::var_os("DROVX_LIB").map(PathBuf::from).unwrap_or_else(|| config_dir().join("lib"))
}

fn shards_root() -> PathBuf {
    std::env::var_os("DROVX_SHARDS").map(PathBuf::from).unwrap_or_else(|| config_dir().join("shards"))
}

fn log_dir() -> PathBuf {
    state_dir().join("logs")
}

/// What `drovx check` asked for, read by `init` (which takes no arguments).
static ONLY: Mutex<Option<String>> = Mutex::new(None);
/// `drovx check --mode`: the mode to render in (else the settings').
static CHECK_DARK: Mutex<Option<bool>> = Mutex::new(None);
/// `drovx check`: until when (real time) to wait for the shard's commands. Rune's headless clock is
/// simulated, so without this the snapshot would be taken before any command returned.
static CHECK_DEADLINE: Mutex<Option<std::time::Instant>> = Mutex::new(None);

fn init() -> State {
    let root = shards_root();
    let _ = std::fs::create_dir_all(&root);
    let only = ONLY.lock().unwrap().clone();
    let settings = Settings::read();
    let themes = theme::all();
    let looks = Looks::pick(&settings, &themes);
    let dark = CHECK_DARK.lock().unwrap().unwrap_or(settings.mode != "light");
    let keymap = keymap::Keymap::build(&settings.keys);
    *keymap::CHAT_KEYS.lock().unwrap() = Some(keymap.chat_keys());
    let mut s = State {
        log_dir: log_dir(),
        found: Arc::new(Mutex::new((Vec::new(), 0))),
        seen: 0,
        waker: None,
        root,
        only,
        shards: Vec::new(),
        settings,
        themes,
        looks,
        dark,
        want_dark: Cell::new(dark),
        builtins: Vec::new(),
        rex_seen: String::new(),
        revealed_tab: None,
        kit: read_kit().into(),
        rex: rex::client::Client::new(),
        background: BTreeMap::new(),
        keymap,
        symbols_loaded: false,
        inputs: Default::default(),
        agents: BTreeMap::new(),
        agents_swept: std::time::Instant::now(),
        picker_dismissal: None,
        picker_released: false,
        links: Default::default(),
        toast: None,
        leader: false,
    };
    s.rex.restyle(s.settings.font_size, s.looks.for_dark(s.dark));
    s.rex.confirm_close = s.settings.confirm_close;
    if s.only.is_none() {
        if std::env::var_os("DROVX_OPEN_SETTINGS").is_some() {
            s.rex.toggle_settings();
        }
        for (name, _) in shard::BUILTIN.iter().filter(|(n, _)| *n != shard::CHAT) {
            let dir = shard::dir(&s.root, name);
            let sh = Shard::open(name, &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit);
            s.builtins.push(sh);
        }
        log_key_problems(&s);
    }
    if let Some(name) = &s.only {
        // Headless checks ignore placement, including closed shards.
        let dir = shard::dir(&s.root, name);
        let chat = (name == shard::CHAT).then_some("check");
        s.shards.push(Shard::open_for(name, chat, &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit));
    } else {
        s.discover_shards(shard::scan(&s.root));
    }
    s
}

/// Applies changed settings or themes: the window's mode, and the shards' look (each shard
/// restarts with its state kept).
pub fn apply(s: &mut State, settings: Settings, themes: BTreeMap<String, Theme>, tx: &mut Tx) {
    let mode_changed = settings.mode != s.settings.mode;
    if mode_changed && settings.mode != "system" {
        s.want_dark.set(settings.mode == "dark");
    }
    if mode_changed {
        tx.set_color_scheme(settings.scheme());
    }
    if (&settings.ui_font, &settings.mono_font) != (&s.settings.ui_font, &s.settings.mono_font) {
        let (sans, mono) = families(&settings);
        tx.set_font_families(sans, mono);
    }
    let looks = Looks::pick(&settings, &themes);
    let restyle = looks != s.looks || settings.font_size != s.settings.font_size;
    let rekey = settings.keys != s.settings.keys;
    let models_changed = settings.default_model != s.settings.default_model || settings.model_cycle != s.settings.model_cycle;
    if settings.hosts != s.settings.hosts && s.only.is_none() {
        s.configure_hosts(&settings.hosts);
    }
    for c in s.background.values_mut().chain([&mut s.rex]) {
        c.confirm_close = settings.confirm_close;
    }
    s.settings = settings;
    if rekey {
        s.keymap = keymap::Keymap::build(&s.settings.keys);
        *keymap::CHAT_KEYS.lock().unwrap() = Some(s.keymap.chat_keys());
        log_key_problems(s);
        // The workspace list's and tab bar's tooltips name keys.
        refresh(s, &["workspaces", "tabs"]);
    }
    if rekey || models_changed {
        let (looks, dark) = (s.looks.clone(), s.dark);
        for sh in s.agents.values_mut().map(|p| &mut p.shard).chain(s.shards.iter_mut().filter(|sh| sh.chat.is_some())) {
            sh.refresh(&looks, dark);
        }
    }
    s.themes = themes;
    s.looks = looks;
    if restyle {
        restyle_all(s);
    }
    // A theme added or removed, or a mode or font change, which restyles no panel.
    refresh_settings(s);
}

/// Says what in the settings' `keys` section cannot be used: on stderr and in the settings
/// tab's log (the tab shows it too).
fn log_key_problems(s: &State) {
    for p in &s.keymap.problems {
        eprintln!("drovx: {}: keys: {}", Settings::path().display(), p.message);
        if let Some(sh) = s.builtin("settings") {
            sh.log(rune_psychoscript::LogLevel::Warn, &format!("settings.json keys: {}", p.message));
        }
    }
}

/// A changed kit restyles every panel, unless it does not compile: then the panels keep the
/// previous one, and each panel's log says why.
fn reload_kit(s: &mut State) {
    let text = read_kit();
    if *text == *s.kit {
        return;
    }
    if let Err(e) = rune_psychoscript::precompile_module("kit.js", &text) {
        for sh in s.all_shards() {
            sh.log(rune_psychoscript::LogLevel::Error, &format!("kit.js not loaded (panels keep the previous one): {e}"));
        }
        return;
    }
    s.kit = text.into();
    restyle_all(s);
}

/// Redraws the settings tab, which reads the settings, themes and fonts as it draws.
fn refresh_settings(s: &mut State) {
    refresh(s, &["settings"]);
}

/// Redraws built-in shards whose state is the app's (read through `@drovx/app` as they draw).
fn refresh(s: &mut State, names: &[&str]) {
    let (looks, dark) = (s.looks.clone(), s.dark);
    // In `drovx check`, the built-in shard checked is among the shards.
    let checked = s.shards.iter_mut().filter(|_| s.only.is_some());
    for sh in s.builtins.iter_mut().chain(checked).filter(|sh| names.contains(&sh.name.as_str())) {
        sh.refresh(&looks, dark);
    }
}

fn restyle_all(s: &mut State) {
    for c in s.background.values_mut().chain([&mut s.rex]) {
        c.restyle(s.settings.font_size, s.looks.for_dark(s.dark));
    }
    let (looks, settings, dark, kit, waker) = (s.looks.clone(), s.settings.clone(), s.dark, s.kit.clone(), s.waker.clone());
    for sh in s.all_shards() {
        sh.restyle(&looks, &settings, dark, &kit, waker.as_ref());
    }
}

/// Saves the settings the menu changed and applies them at once.
pub fn change_settings(s: &mut State, tx: &mut Tx, edit: impl FnOnce(&mut Settings)) {
    let mut next = s.settings.clone();
    edit(&mut next);
    if let Err(e) = next.write() {
        eprintln!("cannot save {}: {e}", Settings::path().display());
    }
    let themes = s.themes.clone();
    apply(s, next, themes, tx);
}

/// A stamp that changes when a shard appears, goes, or edits its `shard.json`, or the settings or
/// a user theme change.
fn stamp(root: &std::path::Path, names: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let modified = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    for name in names {
        name.hash(&mut h);
        modified(root.join(name).join("shard.json")).hash(&mut h);
    }
    modified(Settings::path()).hash(&mut h);
    modified(kit_path()).hash(&mut h);
    for entry in std::fs::read_dir(theme::themes_dir()).into_iter().flatten().flatten() {
        entry.file_name().hash(&mut h);
        modified(entry.path()).hash(&mut h);
    }
    h.finish()
}

fn setup(s: &mut State, waker: Waker) {
    for sh in s.all_shards() {
        sh.script.set_waker(waker.clone());
    }
    s.waker = Some(waker.clone());
    *WAKER.lock().unwrap() = Some(waker.clone());
    if s.only.is_some() {
        return;
    }
    usage::start();
    s.rex.connect(waker.clone());
    for host in s.settings.hosts.clone().into_iter().filter(|h| h.startup) {
        s.connect_host(host);
    }
    // The agent host on this machine, and the offer of Rex's trust rule for it.
    let wake = waker.clone();
    install::setup(move || {
        agent::touch_all();
        wake();
    });
    // Watch the folders and files (shards, settings, themes, kit) four times a second, and the
    // installed fonts every 2 s, waking the UI only on a change. Statting a few files costs
    // microseconds; a new font's files are read here, off the UI thread.
    let (root, found) = (s.root.clone(), s.found.clone());
    std::thread::spawn(move || {
        let mut last = 0;
        let mut loaded: std::collections::HashSet<String> = fonts().files.keys().cloned().collect();
        let mut tick = 0u64;
        loop {
            tick += 1;
            let names = shard::scan(&root);
            let now = stamp(&root, &names);
            if now != last {
                last = now;
                *found.lock().unwrap() = (names, now);
                waker();
            }
            if tick.is_multiple_of(8) {
                let next = list_fonts();
                if next != *fonts() && NEW_FONTS.lock().unwrap().is_none() {
                    let mut bytes = Vec::new();
                    for (family, files) in &next.files {
                        if loaded.insert(family.clone()) {
                            bytes.extend(files.iter().filter_map(|f| std::fs::read(f).ok()));
                        }
                    }
                    *NEW_FONTS.lock().unwrap() = Some((Arc::new(next), bytes));
                    waker();
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
}

fn copy_text(text: String, done: Option<rune_psychoscript::Completer>, tx: &mut Tx) {
    tx.copy_then(text, move |s: &mut State, result, tx| {
        let (message, seconds) = match result {
            Ok(()) => {
                if let Some(done) = done { done.complete(true); }
                ("Copied to clipboard".to_owned(), 1.5)
            }
            Err(e) => {
                s.toast = None;
                if let Some(done) = done {
                    // The chat button already displays the error inline.
                    done.reject(e.to_string());
                    return;
                }
                if matches!(e, rune::CopyError::Superseded) { return; }
                (format!("Could not copy: {e}. Try copying again."), 5.)
            }
        };
        toast(s, message, seconds, tx);
    });
}

fn toast(s: &mut State, message: String, seconds: f64, tx: &mut Tx) {
    let until = tx.clock() + seconds;
    tx.announce(&message, rune::LiveRegion::Polite);
    s.toast = Some((message, until));
    tx.wake_at(until);
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if !s.symbols_loaded {
        s.symbols_loaded = true;
        tx.add_font(SYMBOLS.to_vec());
    }
    let mut changed = false;
    // A release without a button or background click was a cancelled gesture.
    if std::mem::take(&mut s.picker_released) && let Some(dismiss) = s.picker_dismissal.take() {
        dismiss.run(s, tx, vec![("cancelled", rune_psychoscript::Data::Bool(true))]);
        changed = true;
    }
    if s.toast.as_ref().is_some_and(|(_, until)| now >= *until) {
        s.toast = None;
        changed = true;
    }
    let requests = std::mem::take(&mut *REQUESTS.lock().unwrap());
    for r in requests {
        match r {
            Request::Apply => apply(s, Settings::read(), theme::all(), tx),
            Request::Close => s.rex.close_settings(),
            Request::UsageChanged => refresh(s, &["workspaces", "usage"]),
            Request::Rex(action) => {
                if matches!(action, rex::client::Action::ShowTab(_)) {
                    tx.blur();
                }
                s.rex.act(action);
            }
            Request::Connection(target, connect) => s.connection(&target, connect),
            Request::AcceptHostKey(target, id) => {
                let client = if s.rex.target() == target {
                    Some(&mut s.rex)
                } else {
                    s.background.get_mut(&target)
                };
                if let Some(remote) = client.and_then(|c| c.remote.as_mut()) {
                    remote.accept(&id);
                }
            }
            Request::Workspace(target, action) => {
                if s.activate(&target) {
                    if matches!(action, rex::client::Action::ShowAgent { .. }) {
                        tx.blur();
                    }
                    s.rex.act(action);
                }
            }
            Request::Copy(text, done) => copy_text(text, Some(done), tx),
            Request::OpenFailed(message) => toast(s, message, 5., tx),
            Request::Skills(target, op, done) => s.skills(&target, op, done),
            Request::PickImages(id) => {
                let options = rune::FileDialogOptions { title: "Attach images".into(), ..Default::default() }
                    .filter("Images", agent::images::EXTENSIONS);
                tx.open_files(options, move |_: &mut State, result, _| {
                    let Some(c) = agent::get(&id) else { return };
                    match result {
                        Ok(Some(paths)) => c.attach_files(paths),
                        Ok(None) => {}
                        Err(e) => c.attached(Err(format!("Cannot open the image picker: {e}"))),
                    }
                });
            }
            Request::CopyImage(id, src) => {
                if let Ok((image, _)) = nodes::picture(&src, Some(&id)) {
                    tx.copy_image(&image);
                }
            }
            Request::ScrollToBottom(key) => tx.scroll_to_bottom(key),
            Request::ScrollCenter(key) => tx.scroll_center(key),
        }
        changed = true;
    }
    if s.only.is_none() {
        changed |= s.flush_shards();
    }
    if s.only.is_none() && !s.rex.settings_active() && keymap::recording().is_some() {
        keymap::record(None);
        refresh_settings(s);
    }
    let mut rex_changed = s.only.is_none() && s.rex.poll(tx);
    for c in s.background.values_mut() {
        rex_changed |= c.poll(tx);
    }
    rex_changed |= sync_agents(s, tx);
    changed |= rex_changed;
    // The workspace list and tab bar redraw when what they show changed, not for terminal output.
    if rex_changed {
        let now = s.snapshot();
        if now != s.rex_seen {
            *rex::client::SNAPSHOT.lock().unwrap() = now.clone();
            s.rex_seen = now;
            refresh(s, &["workspaces", "tabs", "settings"]);
            let tab = s.rex.current_tab().map(|id| (s.rex.target().to_owned(), s.rex.model.selected.clone(), id.to_owned()));
            if tab != s.revealed_tab {
                if let Some((_, _, id)) = &tab {
                    tx.scroll_into_view_in("tabs", id);
                }
                s.revealed_tab = tab;
            }
        }
    }
    let new_fonts = NEW_FONTS.lock().unwrap().take();
    if let Some((list, files)) = new_fonts {
        for bytes in files {
            tx.add_font(bytes);
        }
        *FONTS.lock().unwrap() = Some(list);
        refresh_settings(s);
        changed = true;
    }
    let (names, stamp) = s.found.lock().unwrap().clone();
    if stamp != s.seen && s.only.is_none() {
        let first = s.seen == 0;
        s.seen = stamp;
        if !first {
            apply(s, Settings::read(), theme::all(), tx);
            reload_kit(s);
        }
        s.discover_shards(names);
        changed = true;
    }
    // After both Rex updates and settings reload, the warning or its open diagnostic
    // may have lost its host. Keep queued input with that control through this commit.
    let warning = match &s.rex.dialog {
        Some(rex::client::Dialog::HostError { target, .. }) => Some(target.as_str()),
        None if tx.focus_within("workspaces") => tx.focused().and_then(|key| key.strip_prefix("warning:")),
        _ => None,
    };
    if s.only.is_none() && let Some(target) = warning {
        let client = if target == s.rex.target() { Some(&s.rex) } else { s.background.get(target) };
        if s.background.is_empty() || client.and_then(rex::client::Client::connection_error).is_none() {
            tx.blur();
            s.rex.return_from_warning();
            changed = true;
        }
    }
    // `system` mode: the view saw the OS switch appearance.
    if s.want_dark.get() != s.dark {
        s.dark = s.want_dark.get();
        restyle_all(s);
        changed = true;
    }
    if let Some(deadline) = *CHECK_DEADLINE.lock().unwrap() {
        while host::PENDING.load(std::sync::atomic::Ordering::SeqCst) > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    for sh in &mut s.builtins {
        let news = sh.script.poll(now, tx);
        sh.probe(news, s.dark);
        changed |= news;
        sh.note_error();
    }
    for p in s.agents.values_mut() {
        changed |= p.shard.script.poll(now, tx);
        p.shard.note_error();
    }
    for sh in &mut s.shards {
        // A recorded chat in drovx check has no Rex pane to deliver clipboard/dialog changes.
        if sh.chat.as_deref().and_then(agent::get).is_some_and(|c| c.news.swap(false, std::sync::atomic::Ordering::SeqCst)) {
            sh.refresh(&s.looks, s.dark);
            changed = true;
        }
        changed |= sh.script.poll(now, tx);
        sh.note_error();
        if s.only.is_some() {
            let m = sh.script.metrics();
            *CHECK_METRICS.lock().unwrap() = (m.vm_calls, m.vm_time, m.renders);
        }
    }
    changed
}

/// Agent panes come and go with their blocks, in every workspace: a block with an agent host's
/// socket is one (its conversation opens, so it is whole when shown, also after drovx restarts),
/// and one whose block is gone closes once every workspace's layout is known (so a Rex restart,
/// whose blocks come back, closes nothing). Every few seconds, the dead sockets of panes that are
/// gone are removed. The chat on screen redraws when its conversation has news; the focused
/// agent pane's composer takes the keys.
fn sync_agents(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut new = Vec::new();
    for client in s.background.values_mut().chain([&mut s.rex]) {
        let (blocks, complete) = client.blocks();
        let target = client.target().to_owned();
        if complete {
            s.agents.retain(|id, p| {
                if p.target != target || blocks.contains(&p.block) {
                    return true;
                }
                p.conversation.close();
                agent::forget(id);
                changed = true;
                false
            });
        }
        if client.remote.is_none() && complete && s.agents_swept.elapsed() > std::time::Duration::from_secs(10) {
            s.agents_swept = std::time::Instant::now();
            agent::sweep(&agent::agents_dir(), &blocks);
        }
        for block in blocks {
            let id = client.agent_id(&block);
            if s.agents.contains_key(&id) {
                continue;
            }
            let socket = match &client.remote {
                Some(remote) => remote.socket(&block),
                None => Some(agent::socket_for(&block)).filter(|path| path.exists()),
            };
            if let Some(socket) = socket {
                new.push((target.clone(), block, id, socket));
            }
        }
    }
    for (target, block, id, socket) in new {
        let Some(waker) = s.waker.clone() else { break };
        let conversation = agent::Conversation::connect(&id, socket, move || waker());
        let dir = shard::dir(&s.root, shard::CHAT);
        let sh = Shard::open_for(shard::CHAT, Some(&id), &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit);
        sh.script.set_waker(s.waker.clone().expect("checked above"));
        s.agents.insert(id, AgentPane { target, block, conversation, shard: sh });
        changed = true;
    }
    // Off screen, a chat keeps its news for when it is shown.
    let (looks, dark, shown) = (s.looks.clone(), s.dark, s.rex.shown());
    for (id, p) in &mut s.agents {
        changed |= p.conversation.title_changed.swap(false, std::sync::atomic::Ordering::SeqCst);
        if shown.contains(id) && p.conversation.news.swap(false, std::sync::atomic::Ordering::SeqCst) {
            p.shard.refresh(&looks, dark);
            changed = true;
        }
    }
    // Give the focused chat (including a recording in drovx check) the keys, but never
    // take them back from another field or a transcript selection.
    let chat = if s.only.is_some() {
        s.shards.first().and_then(|sh| sh.chat.clone())
    } else {
        s.rex.composer_target().filter(|b| s.agents.contains_key(b))
    };
    if let Some(block) = chat && !tx.focus_within(&format!("viewer:{block}"))
        && !agent::get(&block).is_some_and(|chat| chat.fullscreen())
        && !navigation_focused(tx)
        && s.rex.input_focus.is_none() && s.rex.dialog.is_none() && tx.text_selection().is_none() {
        tx.focus_when_shown(agent::composer_key(&block), false);
    }
    changed
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    cx.zoom(f32::from(s.settings.zoom) / 100.);
    if s.settings.mode == "system" && s.only.is_none() {
        s.want_dark.set(cx.system_dark());
    }
    let t = s.theme();
    cx.foreground(t.c("text"));
    // Rune draws all help, including chart values, with one look per window.
    cx.press_on_return();
    cx.help_look(rune::HelpLook::system(s.dark).on_focus(true)
        .fill(t.c("popover")).ink(t.c("text")).ring(1., t.c("border"))
        .font(s.settings.metadata_font()));
    if s.only.is_some() {
        let panel = col().w_full().h_full().fill(t.c("canvas"));
        let body = s.shards[0].script.view(cx);
        // A recorded chat has no Rex pane to receive background clicks.
        return if let Some(chat) = focused_chat(s) {
            let (w, h) = cx.window_size();
            let split = chat.beside(body, s, w, h, cx.env().scale);
            let panel = panel.child(split).children(chat.overlay(s, (w, h), cx.env().scale));
            links::window(panel.preserve_focus_on_press(true).on_background_press_tx(nodes::finish_picker_click), s)
        } else if let Some(dialog) = &s.rex.dialog {
            panel.child(body).child(rex::client::dialog(s, dialog))
        } else {
            panel.child(body)
        };
    }
    let body = rex::client::view(s, cx);
    // A paste no text field takes goes to the pane only while it owns the keys.
    // The window's focus says whether the tab on screen is seen (agent status: Done until seen).
    let mut window = frame::wrap(body, s, own_frame(), cx);
    if let Some(dialog) = &s.rex.dialog {
        window = window.child(rex::client::dialog(s, dialog));
    } else if let Some(chat) = focused_chat(s)
        && let Some(viewer) = chat.overlay(s, cx.window_size(), cx.env().scale)
    {
        window = window.child(viewer);
    }
    links::window(window, s)
        .on_paste(|s: &mut State, text: &str, tx: &mut Tx| {
            if s.rex.dialog.is_none() && !navigation_focused(tx) {
                s.rex.paste(text);
            }
        })
        .on_window_focus(|s: &mut State, focused, _: &mut Tx| {
            if !focused && s.picker_dismissal.is_some() {
                s.picker_released = true;
            }
            s.rex.window_focus(focused)
        })
}

fn navigation_focused(tx: &Tx) -> bool {
    tx.focus_within("workspaces") || tx.focus_within("tabs")
}

fn focused_chat(s: &State) -> Option<std::sync::Arc<agent::Conversation>> {
    if s.only.is_some() {
        return agent::get(s.shards.first()?.chat.as_deref()?);
    }
    let block = s.rex.focused()?;
    Some(s.agents.get(&s.rex.agent_id(&block))?.conversation.clone())
}

/// Keys the window takes before anything that has focus (a text field, the chat's composer): a
/// key the settings tab is recording, and the leader and the key after it.
fn on_key_capture(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let input = keymap::Input { event: ev, code: tx.physical_key(), base: tx.key_base() };
    // Don't run window shortcuts behind Rune's modal.
    if s.rex.dialog.is_some() || focused_chat(s).is_some_and(|chat| chat.fullscreen()) {
        return false;
    }
    if let Some(rec) = keymap::recording() {
        record_key(s, rec, &input, tx);
        return true;
    }
    // Chat text keeps the composer focused during a drag. Give that selection
    // precedence over the field's Ctrl+C and the underlying terminal's Copy shortcut.
    if !s.leader && let Some(selection) = tx.text_selection()
        && (ev.is_command('c') && tx.text_focused() && !ev.mods.shift && !ev.mods.alt
            || s.keymap.action(&input) == Some(keymap::Action::Copy))
    {
        copy_text(selection.text().to_owned(), None, tx);
        return true;
    }
    if s.only.is_some() {
        return false;
    }
    let modifier = matches!(ev.key, rune::Key::Modifier { .. });
    if s.leader {
        if modifier {
            return false;
        }
        s.leader = false;
        if s.keymap.is_leader(&input) {
            // The leader twice sends it through only if the pane owns the keys.
            if !navigation_focused(tx) {
                s.rex.key(ev, None, tx);
            }
        } else if let Some(action) = s.keymap.after_leader(&input) {
            s.rex.key(ev, Some(action), tx);
        }
        // Escape, and a key with no action, only end the sequence.
        return true;
    }
    if s.keymap.is_leader(&input) {
        s.leader = true;
        return true;
    }
    // Tab and workspace shortcuts work from the chat composer too.
    use keymap::Action::{FocusWorkspaces, GoTab, NextTab, PreviousTab, RenameWorkspace, Settings, Shard, Usage};
    if let Some(action @ (FocusWorkspaces | GoTab(_) | NextTab | PreviousTab | RenameWorkspace | Settings | Shard(_) | Usage)) = s.keymap.action(&input) {
        return s.rex.key(ev, Some(action), tx);
    }
    false
}

/// Keys nothing in the window took: the keymap's direct actions; Escape closes a local tab; the
/// rest goes to the focused pane.
fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(dialog) = &s.rex.dialog {
        if matches!(dialog, rex::client::Dialog::HostError { .. }) {
            match ev.key {
                rune::Key::PageDown => tx.scroll_page("diagnostic", 1),
                rune::Key::PageUp => tx.scroll_page("diagnostic", -1),
                _ => {}
            }
        }
        return true;
    }
    let input = keymap::Input { event: ev, code: tx.physical_key(), base: tx.key_base() };
    match s.keymap.action(&input) {
        Some(action) => s.rex.key(ev, Some(action), tx),
        // Rune handles button activation and traversal first. Don't split the remaining
        // keystrokes between the focused button and the terminal behind it.
        None if navigation_focused(tx) => {
            if ev.key == rune::Key::Escape {
                tx.blur();
            }
            true
        }
        None if ev.key == rune::Key::Escape && s.rex.local_active() => {
            s.rex.close_pane(None);
            true
        }
        None => s.rex.key(ev, None, tx),
    }
}

/// A press while the settings tab records a key for an action: Escape stops; the leader starts
/// a leader sequence (the next key completes it); a key becomes the action's only key (saved and
/// applied); a key programs need is refused, saying why.
fn record_key(s: &mut State, rec: keymap::Recording, input: &keymap::Input, tx: &mut Tx) {
    if input.event.key == rune::Key::Escape {
        keymap::record(None);
    } else {
        let set = |f: &dyn Fn(&mut keymap::Recording)| {
            if let Some(r) = keymap::RECORDING.lock().unwrap().as_mut() {
                f(r)
            }
        };
        match keymap::recorded(&s.keymap, input, &rec) {
            None => return,
            Some(Err(why)) => set(&|r| r.note = Some(why.clone())),
            Some(Ok(keymap::Recorded::Leader)) => set(&|r| {
                r.after_leader = true;
                r.note = None;
            }),
            Some(Ok(keymap::Recorded::Binding(b))) => {
                keymap::record(None);
                change_settings(s, tx, |next| keymap::set_override(&mut next.keys, rec.action, Some(vec![b.spelling()])));
            }
        }
    }
    refresh_settings(s);
}

struct Check {
    name: String,
    out: PathBuf,
    wait: String,
    fps: Option<u8>,
    size: String,
    mocks: Vec<(String, String)>,
    mode: Option<String>,
    /// `chat`: the recorded conversation to show.
    recording: Option<PathBuf>,
    /// Rune's input script to replay, and where to write the element tree.
    script: Option<PathBuf>,
    tree: Option<PathBuf>,
    /// The built-in workspace list and tab bar: the `rex()` snapshot to show.
    rex: Option<PathBuf>,
    /// Local subscriptions for the Usage tab and workspace footer. No network in checks.
    usage: Option<PathBuf>,
}

const CHECK_USAGE: &str = "usage: drovx check <shard> [--mock KEY=ANSWER]... [--mode dark|light] [--out x.png] [--wait seconds] [--fps N] [--size WxH] [--script in.json] [--tree out.json]
       drovx check chat --recording conversation.jsonl [...]
       drovx check workspaces|tabs --rex snapshot.json [...]
       drovx check usage|workspaces --usage snapshot.json [...]
Renders the shard headless (no window) to a PNG, prints its JavaScript time and log; exits 1 on
errors or warnings (hard-coded colours and sizes among them). A built-in shard (settings) works too.
  --wait             the shard's own time before the snapshot, in seconds (default 3); commands it
                     starts are awaited for real, up to 30 s
  --fps N            virtual frames per second (1–60, default 60); lower rates can group input events
  --out              the PNG (default: a new file in /tmp each run)
  --size             the panel's size in points (default: its shard.json width x 800)
  --mode             render in the dark or the light theme (default: the settings' mode)
  --mock KEY=ANSWER  a command with an argument equal to KEY is not run and answers instead:
                     exit:<code>:<stderr>  stdout:<text>  @<file> (its stdout)  hang (never answers: loading)
                     e.g. --mock fetch.py=exit:1:boom   --mock 'fetch.py=stdout:{\"items\": []}'
  --script           replay input (clicks, typing, keys) from a Rune input script (drovx dev --help)
  --tree             write the element tree (JSON)
  --recording        the chat only: a recorded AHP conversation to show, the messages an agent host
                     sent, one JSON message per line (a snapshot, then actions); what the chat sends
                     (prompts, cancels) is printed in the log as `chat sends: ...`
  --rex              what @drovx/app's rex() gives the shard (JSON: { connected, status,
                     workspaces: [{ id, label, picked, status }], tabs: [...] }), for the
                     workspace list and the tab bar; else no workspaces
  --usage            local provider snapshot (JSON) for usage or workspaces; checks never fetch";

fn parse_check(args: &[String]) -> Result<Check, String> {
    let name = args.first().filter(|n| !n.starts_with('-')).ok_or(CHECK_USAGE)?;
    let dir = shard::dir(&shards_root(), name);
    let width = Manifest::read(&dir).width.unwrap_or(520.) as u32;
    let check = parse_check_options(name, width, &args[1..])?;
    if !dir.join("init.js").is_file() {
        return Err(format!("no shard {name}: {} has no init.js", dir.display()));
    }
    Ok(check)
}

fn parse_check_options(name: &str, width: u32, args: &[String]) -> Result<Check, String> {
    let mut check = Check { name: name.into(), out: PathBuf::new(), wait: "3".into(), fps: None, size: format!("{width}x800"), mocks: Vec::new(), mode: None, recording: None, script: None, tree: None, rex: None, usage: None };
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or(format!("{flag} needs a value\n{CHECK_USAGE}"))?.clone();
        match flag.as_str() {
            "--out" => check.out = PathBuf::from(value),
            "--wait" => check.wait = value,
            "--fps" => match value.parse() {
                Ok(n @ 1..=60) => check.fps = Some(n),
                _ => return Err("--fps takes an integer from 1 to 60".into()),
            },
            "--size" => check.size = value,
            "--recording" if name == shard::CHAT => check.recording = Some(PathBuf::from(value)),
            "--recording" => return Err("--recording is for the chat only (drovx check chat)".into()),
            "--script" => check.script = Some(PathBuf::from(value)),
            "--tree" => check.tree = Some(PathBuf::from(value)),
            "--rex" => check.rex = Some(PathBuf::from(value)),
            "--usage" if matches!(name, "workspaces" | "usage") => check.usage = Some(PathBuf::from(value)),
            "--mode" if value == "dark" || value == "light" => check.mode = Some(value),
            "--mode" => return Err(format!("--mode takes dark or light, got {value:?}")),
            "--mock" => {
                let (key, answer) = value.split_once('=').ok_or(format!("--mock takes KEY=ANSWER, got {value:?}"))?;
                check.mocks.push((key.to_owned(), answer.to_owned()));
            }
            _ => return Err(format!("unknown flag {flag}\n{CHECK_USAGE}")),
        }
    }
    if check.rex.is_some() && !matches!(name, "workspaces" | "tabs") {
        return Err("--rex is for the workspaces and tabs shards (drovx check workspaces|tabs --rex snapshot.json)".into());
    }
    Ok(check)
}

#[test]
fn check_fps_is_optional_and_bounded() {
    let parse = |args: &[String]| parse_check_options("chat", 520, args);
    assert_eq!(parse(&[]).unwrap().fps, None);
    for fps in [1, 20, 30, 60] {
        assert_eq!(parse(&["--fps".into(), fps.to_string()]).unwrap().fps, Some(fps));
    }
    for invalid in ["0", "-1", "1.5", "61", "fast"] {
        assert!(parse(&["--fps".into(), invalid.into()]).is_err());
    }
    assert!(parse(&["--fps".into()]).is_err());
}

/// `drovx check`, the outer process: picks a fresh PNG name (so no viewer shows a stale one), runs
/// the render in a child, and passes on only what concerns the shard (not Rune's frame stats).
fn check_outer(mut c: Check) -> ! {
    if c.out.as_os_str().is_empty() {
        c.out = fresh_png(&format!("drovx-check-{}-", c.name));
    }
    let mut args = vec!["check".to_owned(), c.name.clone(), "--out".into(), c.out.display().to_string(), "--wait".into(), c.wait.clone(), "--size".into(), c.size.clone()];
    if let Some(fps) = c.fps {
        args.extend(["--fps".into(), fps.to_string()]);
    }
    for (key, answer) in &c.mocks {
        args.push("--mock".into());
        args.push(format!("{key}={answer}"));
    }
    if let Some(mode) = &c.mode {
        args.push("--mode".into());
        args.push(mode.clone());
    }
    for (flag, path) in [("--recording", &c.recording), ("--script", &c.script), ("--tree", &c.tree), ("--rex", &c.rex), ("--usage", &c.usage)] {
        if let Some(path) = path {
            args.push(flag.into());
            args.push(path.display().to_string());
        }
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

/// A new PNG path in /tmp named `<prefix><ms>.png`, after removing the older ones with that prefix.
fn fresh_png(prefix: &str) -> PathBuf {
    let tmp = std::env::temp_dir();
    for old in std::fs::read_dir(&tmp).into_iter().flatten().flatten() {
        if old.file_name().to_string_lossy().starts_with(prefix) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    tmp.join(format!("{prefix}{ms}.png"))
}

const SNAP_USAGE: &str = "usage: drovx snap [--out x.png] [--wait seconds] [--size WxH]
Draws what the drovx window shows right now to a PNG and prints its path: a second drovx,
offscreen, on the same Rex server, so Leo's live workspaces, tabs and panes (terminals, a
terminal-browser page) are in it; not his window's size or which pane has the focus.
  --wait  seconds to connect and draw before the snapshot (default 5)
  --out   the PNG (default: a new file in /tmp each run)
  --size  the window's size in points (default 1600x1000); drawn at scale 1";

/// `drovx snap`: runs `drovx dev --snap` in a child, keeping Rune's and the GPU driver's chatter
/// out unless it fails.
fn snap(args: &[String]) -> ! {
    let (mut out, mut wait, mut size) = (None, "5".to_owned(), "1600x1000".to_owned());
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        if flag == "--help" || flag == "-h" {
            println!("{SNAP_USAGE}");
            std::process::exit(0);
        }
        let Some(value) = rest.next().cloned() else {
            eprintln!("{flag} needs a value\n{SNAP_USAGE}");
            std::process::exit(2);
        };
        match flag.as_str() {
            "--out" => out = Some(PathBuf::from(value)),
            "--wait" => wait = value,
            "--size" => size = value,
            _ => {
                eprintln!("unknown flag {flag}\n{SNAP_USAGE}");
                std::process::exit(2);
            }
        }
    }
    let out = out.unwrap_or_else(|| fresh_png("drovx-snap-"));
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("drovx"));
    let args = ["dev", "--snap", &out.display().to_string(), "--at", &wait, "--size", &size, "--scale", "1"].map(String::from);
    match std::process::Command::new(exe).args(args).env("RUNE_PERF_WARN", "0").output() {
        Ok(o) if o.status.success() && out.is_file() => {
            println!("{}", out.display());
            std::process::exit(0);
        }
        Ok(o) => {
            eprint!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            eprintln!("drovx snap: no picture ({})", o.status);
        }
        Err(e) => eprintln!("drovx snap: cannot run drovx: {e}"),
    }
    std::process::exit(1);
}

/// The shard's JavaScript time during a check: (calls, total, renders), for the report.
static CHECK_METRICS: Mutex<(u64, std::time::Duration, u64)> = Mutex::new((0, std::time::Duration::ZERO, 0));

const USAGE: &str = "drovx: a window of panels (shards) that your agent writes in JavaScript.

usage:
  drovx                      open the window
  drovx check <shard> [...]  render one shard headless, print its log (drovx check --help)
  drovx snap [...]           draw what the window shows now (live panes) to a PNG (drovx snap --help)
  drovx --skill              print the agent skill for building shards (Markdown)
  drovx skills [...]         agent skills locally or over SSH: status, setup (drovx skills --help)
  drovx dev <flags>          Rune's developer tools: --snap, --script, --tree, ... (drovx dev --help)
  drovx --version            the version and build
  drovx --help               this help

Files: ~/.config/drovx/ (settings.json, shards/, themes/, kit/, lib/); logs in ~/.local/state/drovx/logs/.
$DROVX_HOME moves both to $DROVX_HOME/config and $DROVX_HOME/state (a development build's own).";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let check = match args.first().map(String::as_str) {
        None | Some("dev") => None,
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            std::process::exit(0);
        }
        Some("--version" | "-V") => {
            println!("drovx {}", version());
            std::process::exit(0);
        }
        Some("--skill") => {
            print!("{}", skills::CARRIED);
            std::process::exit(0);
        }
        Some("snap") => snap(&args[1..]),
        Some("skills") => skills::command(&args[1..]),
        Some("check") if args.get(1).is_some_and(|a| a == "--help" || a == "-h") => {
            println!("{CHECK_USAGE}");
            std::process::exit(0);
        }
        Some("check") => match parse_check(&args[1..]) {
            Ok(c) if std::env::var_os("DROVX_CHECK_CHILD").is_none() => check_outer(c),
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        },
        Some(other) => {
            eprintln!("drovx: unknown command {other:?}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    let rune_args = match &check {
        Some(c) => {
            *ONLY.lock().unwrap() = Some(c.name.clone());
            *host::MOCKS.lock().unwrap() = c.mocks.clone();
            *CHECK_DARK.lock().unwrap() = c.mode.as_deref().map(|m| m == "dark");
            *CHECK_DEADLINE.lock().unwrap() = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
            if c.name == shard::CHAT {
                let lines = match &c.recording {
                    Some(path) => std::fs::read_to_string(path).unwrap_or_else(|e| {
                        eprintln!("cannot read {}: {e}", path.display());
                        std::process::exit(2);
                    }),
                    None => String::new(),
                };
                if let Err(e) = agent::Conversation::recorded("check", &lines) {
                    eprintln!("{}: {e}", c.recording.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
                    std::process::exit(2);
                }
            }
            for (kind, path) in [("rex", &c.rex), ("usage", &c.usage)] {
                let Some(path) = path else { continue };
                let snapshot = std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|e| e.to_string()));
                match snapshot {
                    Ok(v) if kind == "usage" => *usage::SNAPSHOT.lock().unwrap() = v,
                    Ok(v) => *rex::client::SNAPSHOT.lock().unwrap() = v.to_string(),
                    Err(e) => {
                        eprintln!("cannot read {}: {e}", path.display());
                        std::process::exit(2);
                    }
                }
            }
            let mut rune = vec!["--snap".into(), c.out.display().to_string(), "--size".into(), c.size.clone(), "--at".into(), c.wait.clone()];
            if let Some(fps) = c.fps {
                rune.extend(["--fps".into(), fps.to_string()]);
            }
            for (flag, path) in [("--script", &c.script), ("--tree", &c.tree)] {
                if let Some(path) = path {
                    rune.push(flag.into());
                    rune.push(path.display().to_string());
                }
            }
            rune
        }
        None => args.into_iter().skip(1).collect(),
    };
    // The window only: a check keeps the CPU's pixels, the same on every machine.
    let dzn = check.is_none() && rune_args.is_empty() && choose_wsl_gpu();
    // Fonts are the settings' when installed, else the bundled Inter and the system monospace;
    // a change applies at once (`apply`).
    let settings = Settings::read();
    let (sans, mono) = families(&settings);
    let families: (&'static str, &'static str) = (Box::leak(sans.into_boxed_str()), Box::leak(mono.into_boxed_str()));
    let spec = AppSpec { setup: Some(setup), poll: Some(poll), on_key: Some(on_key), families, ..AppSpec::new("drovx", (1280., 800.), init, view) };
    // The leader and a key being recorded come before any focused field.
    // Under WSLg, Rune's window loses its Wayland connection right after it maps ("Broken pipe")
    // unless it is borderless, so there drovx draws its own frame (frame.rs). (Through X11 the
    // normal frame works, but WSLg hides the mouse pointer over the window.)
    let app = rune::App::new(spec)
        .on_key_capture(on_key_capture)
        .on_modifiers(links::modifiers)
        // Resolve clicks before later motion or modifier changes in the same display frame.
        .pointer_dispatch(rune::PointerDispatch::Immediate)
        .args(rune_args)
        .color_scheme(settings.scheme())
        .window_options(rune::WindowOptions { borderless: own_frame(), ..Default::default() })
        // Without dzn, WSLg's GPU is a software one (lavapipe): Rune would stay on its CPU painter
        // and hand over to the GPU on the first frame that needs it, and that path never redraws
        // only what changed. Opening on the GPU, a keystroke repaints a cell, not the window.
        .cpu_first(if wsl() { rune::CpuFirst::Off } else { rune::CpuFirst::default() });
    if dzn {
        if let Err(e) = app.try_run() {
            restart_on_cpu(&e);
        }
    } else {
        app.run();
    }
    if let Some(c) = check {
        for warning in shard::hex_warnings(&shard::dir(&shards_root(), &c.name)) {
            shard::CHECK_LOG.lock().unwrap().push(format!("check Warn: {warning}"));
        }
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
