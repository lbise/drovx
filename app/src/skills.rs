//! The skills an agent working in drovx needs on its machine, in the shared `~/.agents/skills`
//! that Pi, Codex and OpenCode read (Claude Code's own folder waits for its adapter, #29):
//!
//! - **drovx-ui**, the skill drovx carries (`drovx --skill`), written as a folder with a `.drovx`
//!   marker naming the drovx that wrote it. A `drovx-ui` without the marker (a copy or a link
//!   someone made) is a conflict: left alone unless forced, and then the entry itself is
//!   replaced, never written through.
//! - **terminal-browser**, when it is installed (drovx never installs it): a link to the skill its
//!   install ships, and its `render.transport` set to `inline` (by shared memory, the default,
//!   its pane stays blank in drovx). drovx does not run `terminal-browser setup`, which has no dry
//!   run and asks `sudo` for an AppArmor profile.
//! - **rex**, by the machine's own `rex skill setup` (`--autostart=false`: it never starts a
//!   server), as `rex skill status --json` reports it.
//!
//! Everything goes through [`Machine`], as the agent host is installed, so an SSH host takes the
//! same path as this machine. Nothing changes but by [`setup`]; a second run changes nothing.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use crate::install::{Local, Machine};

/// The drovx-ui skill this drovx carries.
pub const CARRIED: &str = include_str!("../../skills/drovx-ui/SKILL.md");

/// How terminal-browser is installed, for a machine without it.
pub const BROWSER_INSTALL: &str = "curl -fsSL https://terminal-browser.sh/install | bash";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Missing,
    Current,
    Outdated,
    Conflict,
    /// Nothing to set up: the program it is for is not installed, say.
    NotApplicable,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Missing => "missing",
            State::Current => "current",
            State::Outdated => "outdated",
            State::Conflict => "conflict",
            State::NotApplicable => "not applicable",
        }
    }
}

/// One thing a skill needs on the machine: its folder, or a setting.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Item {
    pub skill: &'static str,
    /// The folder or link, or the setting's name.
    pub path: String,
    pub state: State,
    /// Why it is not current, or what to do when setup cannot.
    pub note: String,
    #[serde(skip)]
    fix: Option<Fix>,
}

/// What setup does for an item.
#[derive(Clone, Debug, PartialEq)]
enum Fix {
    /// Writes the carried drovx-ui into `dir`.
    Ui { dir: String },
    /// Points the link at `link` to `target`.
    Link { link: String, target: String },
    /// Sets the transport of terminal-browser (the program at `program`) to inline.
    Transport { program: String },
    /// Runs `rex skill setup`.
    Rex,
}

/// What a status or setup found: every item, what setup changed (or, in a dry run, would
/// change), and what it could not change.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    /// The machine's `$HOME`, which the paths start with.
    pub home: String,
    pub items: Vec<Item>,
    pub changes: Vec<String>,
    pub failed: Vec<String>,
    #[serde(rename = "dryRun")]
    pub dry_run: bool,
}

/// What the machine has: one `key=value` per line. The carried skill comes on stdin, to compare.
const PROBE: &str = r#"PATH="$PATH:$HOME/.local/bin"
echo "home=$HOME"; d="$HOME/.agents/skills"; echo "dir=$d"
u="$d/drovx-ui"
if [ -L "$u" ]; then echo "ui=:link"; echo "ui.to=$(readlink "$u")"
elif [ ! -e "$u" ]; then echo "ui=:missing"
elif [ -f "$u/.drovx" ] && [ ! -L "$u/.drovx" ]; then
  if cmp -s - "$u/SKILL.md"; then echo "ui=:same"; else echo "ui=:differs"; fi
  echo "ui.by=$(head -n 1 "$u/.drovx")"
else echo "ui=:foreign"; fi
cat > /dev/null
tb=$(command -v terminal-browser 2>/dev/null); echo "tb=$tb"
s="${XDG_DATA_HOME:-$HOME/.local/share}/terminal-browser/app/skills/default/terminal-browser"
if [ -f "$s/SKILL.md" ]; then echo "tb.skill=$s"; else s=; fi
l="$d/terminal-browser"
if [ -L "$l" ] && [ -n "$s" ] && [ "$l" -ef "$s" ]; then echo "tb.link=:same"
elif [ -L "$l" ]; then echo "tb.link=$(readlink "$l")"; [ -e "$l" ] || echo "tb.dangling=1"
elif [ -e "$l" ]; then echo "tb.link=:foreign"
else echo "tb.link=:missing"; fi
echo "rex=$(command -v rex 2>/dev/null)"
true"#;

// Even "config get" in v0.19 runs first-use setup (agent links, state and editor settings).
// Give it a private home and no inherited XDG or agent overrides. On reads expose only a
// copy of settings.json. Only the confirmed set gets the user's browser config directory.
const BROWSER_CONFIG: &str = r#"set -eu
cfg="${TERMINAL_BROWSER_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/terminal-browser}"
case "$cfg" in /*) ;; *) echo "Expected an absolute terminal-browser config path" >&2; exit 1;; esac
tmp=$(mktemp -d /tmp/drovx-browser.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
if [ "$2" = get ]; then
    if [ -f "$cfg/settings.json" ]; then cp "$cfg/settings.json" "$tmp/settings.json"; fi
    cfg="$tmp"
fi
program=$1; shift
env -i HOME="$tmp" PATH="$PATH" TERMINAL_BROWSER_CONFIG_DIR="$cfg" "$program" config "$@""#;

const REX: &str = r#"PATH="$PATH:$HOME/.local/bin"; exec rex --autostart=false skill "$@""#;

/// The skills on the machine.
pub fn status(m: &dyn Machine) -> Result<Report, String> {
    let said = m.sh(PROBE, &[], Some(CARRIED.as_bytes())).map_err(|e| format!("cannot look at the machine's skills: {e}"))?;
    let get = |key: &str| said.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or("");
    let dir = get("dir");
    if !dir.starts_with('/') {
        return Err(format!("cannot tell where the machine's skills go: {said:?}"));
    }
    let mut items = vec![drovx_ui(dir, get("ui"), get("ui.to"), get("ui.by"))];
    let tb = get("tb");
    let transport = if tb.is_empty() {
        String::new()
    } else {
        match m.sh(BROWSER_CONFIG, &[tb, "get", "render.transport"], None) {
            Ok(value) => value,
            Err(e) if e.contains("unexpected get") || e.contains("unknown command: config") => ":old".into(),
            Err(e) => return Err(format!("terminal-browser config get render.transport: {e}")),
        }
    };
    items.extend(terminal_browser(dir, tb, get("tb.skill"), get("tb.link"), !get("tb.dangling").is_empty(), transport.trim()));
    if get("rex").is_empty() {
        items.push(Item { skill: "rex", path: format!("{dir}/rex"), state: State::NotApplicable, note: "Rex is not installed".into(), fix: None });
    } else {
        let json = m.sh(REX, &["status", "--json"], None).map_err(|e| format!("rex skill status: {e}"))?;
        items.extend(rex(&json, dir)?);
    }
    Ok(Report { home: get("home").to_owned(), items, ..Report::default() })
}

fn drovx_ui(dir: &str, found: &str, to: &str, by: &str) -> Item {
    let path = format!("{dir}/drovx-ui");
    let fix = Some(Fix::Ui { dir: path.clone() });
    let (state, note) = match found {
        ":missing" => (State::Missing, String::new()),
        ":same" if by == format!("drovx {}", crate::version()) => (State::Current, String::new()),
        ":same" | ":differs" if by.starts_with("drovx ") => (State::Outdated, format!("written by {by}")),
        ":link" => (State::Conflict, format!("a link to {to}, not written by drovx")),
        _ => (State::Conflict, "not written by drovx".into()),
    };
    Item { skill: "drovx-ui", path, state, note, fix }
}

fn terminal_browser(dir: &str, program: &str, skill: &str, link: &str, dangling: bool, transport: &str) -> Vec<Item> {
    let path = format!("{dir}/terminal-browser");
    if program.is_empty() {
        return vec![Item { skill: "terminal-browser", path, state: State::NotApplicable, note: format!("not installed (install: {BROWSER_INSTALL})"), fix: None }];
    }
    let fix = (!skill.is_empty()).then(|| Fix::Link { link: path.clone(), target: skill.to_owned() });
    let (state, note) = match link {
        _ if skill.is_empty() => (State::NotApplicable, "cannot find the skill its install ships".into()),
        ":same" => (State::Current, String::new()),
        ":missing" => (State::Missing, String::new()),
        ":foreign" => (State::Conflict, "not a link to terminal-browser's skill".into()),
        l if dangling || l.ends_with("/terminal-browser/app/skills/default/terminal-browser") => (State::Outdated, format!("links to {l}")),
        l => (State::Conflict, format!("a link to {l}, not terminal-browser's skill")),
    };
    let mut items = vec![Item { skill: "terminal-browser", path, state, note, fix }];
    let setting = "render.transport".to_owned();
    items.push(match transport {
        "inline" => Item { skill: "terminal-browser", path: setting, state: State::Current, note: String::new(), fix: None },
        ":old" => Item {
            skill: "terminal-browser",
            path: setting,
            state: State::Outdated,
            note: "this terminal-browser is too old to set it: run `terminal-browser upgrade`".into(),
            fix: None,
        },
        other => Item {
            skill: "terminal-browser",
            path: setting,
            state: State::Outdated,
            note: format!("{other}: its pane stays blank in drovx unless inline"),
            fix: Some(Fix::Transport { program: program.to_owned() }),
        },
    });
    items
}

/// Rex's items, as `rex skill status --json` reports them: those of the agents it found on the
/// machine (the ones `rex skill setup` sets up), each folder or file once; when it found none,
/// its skill in the shared folder `dir`, where setup then puts it.
fn rex(json: &str, dir: &str) -> Result<Vec<Item>, String> {
    let report: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("rex skill status: {e}"))?;
    let harnesses = report["harnesses"].as_array().ok_or("rex skill status: no harnesses")?;
    let none_found = !harnesses.iter().any(|h| h["detected"] == true);
    let shared = format!("{dir}/rex");
    let mut items: Vec<Item> = Vec::new();
    for h in harnesses.iter().filter(|h| none_found || h["detected"] == true) {
        for i in h["items"].as_array().into_iter().flatten() {
            let (Some(path), Some(state)) = (i["path"].as_str(), i["state"].as_str()) else { continue };
            if none_found && path != shared {
                continue;
            }
            let skill = if i["kind"] == "hook" { "rex hook" } else { "rex" };
            let (state, note) = match state {
                "current" => (State::Current, ""),
                "outdated" => (State::Outdated, "installed by an older Rex, or edited since"),
                "missing" => (State::Missing, ""),
                "foreign" => (State::Conflict, "not installed by Rex"),
                "unreadable" => (State::Conflict, "cannot be read"),
                _ => continue,
            };
            // Two hooks may share one settings file. A current hook must not hide a missing one.
            if let Some(item) = items.iter_mut().find(|x| x.path == path && x.skill == skill) {
                if item.state == State::Current || state == State::Conflict {
                    item.state = state;
                    item.note = note.into();
                }
            } else {
                items.push(Item { skill, path: path.to_owned(), state, note: note.into(), fix: Some(Fix::Rex) });
            }
        }
    }
    Ok(items)
}

/// What setup would change: each change in words, and the fix (Rex's once). A conflict only
/// when forced.
fn plan(items: &[Item], force: bool) -> Vec<(String, Fix)> {
    let mut plan: Vec<(String, Fix)> = Vec::new();
    let mut rex = Vec::new();
    for i in items {
        let Some(fix) = &i.fix else { continue };
        let todo = matches!(i.state, State::Missing | State::Outdated) || (i.state == State::Conflict && force);
        if !todo {
            continue;
        }
        let words = match (fix, i.state) {
            (Fix::Rex, _) => {
                rex.push(i.path.clone());
                continue;
            }
            (Fix::Ui { dir }, State::Missing) => format!("write drovx-ui to {dir}"),
            (Fix::Ui { dir }, State::Outdated) => format!("update drovx-ui in {dir} ({})", i.note),
            (Fix::Ui { dir }, _) => format!("replace {dir} ({}) with drovx-ui", i.note),
            (Fix::Link { link, target }, State::Conflict) => format!("replace {link} ({}) with a link to {target}", i.note),
            (Fix::Link { link, target }, _) => format!("link {link} to {target}"),
            (Fix::Transport { .. }, _) => "set terminal-browser's render.transport to inline".to_owned(),
        };
        plan.push((words, fix.clone()));
    }
    if !rex.is_empty() {
        rex.dedup();
        plan.push((format!("run rex skill setup{} ({})", if force { " --force" } else { "" }, rex.join(", ")), Fix::Rex));
    }
    plan
}

fn apply(m: &dyn Machine, fix: &Fix, force: bool) -> Result<(), String> {
    let replace = if force { "force" } else { "" };
    match fix {
        // Checked again here: what is not drovx's own goes only when forced. `rm -rf` on a link
        // removes the link, not what it points to.
        Fix::Ui { dir } => {
            let write = r#"set -eu
                d="$1"; mkdir -p "${d%/*}"
                tmp=$(mktemp -d "$d.drovx-new.XXXXXXXX"); trap 'rm -rf "$tmp"' EXIT
                cat > "$tmp/SKILL.md"; printf 'drovx %s\n' "$2" > "$tmp/.drovx"
                if [ -e "$d" ] || [ -L "$d" ]; then
                    if [ "$3" != force ]; then
                        [ ! -L "$d" ] && [ ! -L "$d/.drovx" ] && [ -f "$d/.drovx" ] || exit 1
                        case "$(head -n 1 "$d/.drovx")" in "drovx "*) ;; *) exit 1;; esac
                        mv -fT "$tmp/SKILL.md" "$d/SKILL.md"
                        mv -fT "$tmp/.drovx" "$d/.drovx"
                        exit
                    fi
                    rm -rf "$d"
                fi
                mv -T "$tmp" "$d""#;
            m.sh(write, &[dir, &crate::version(), replace], Some(CARRIED.as_bytes())).map(drop)
        }
        Fix::Link { link, target } => {
            let relink = r#"l="$1"
                if [ -e "$l" ] && [ ! -L "$l" ]; then
                  [ "$3" = force ] || { echo "$l is not a link" >&2; exit 1; }
                  rm -rf "$l"; fi
                mkdir -p "${l%/*}" && ln -sfn "$2" "$l""#;
            m.sh(relink, &[link, target, replace], None).map(drop)
        }
        Fix::Transport { program } => m.sh(BROWSER_CONFIG, &[program, "set", "render.transport", "inline"], None).map(drop),
        Fix::Rex => {
            let args: &[&str] = if force { &["setup", "--force"] } else { &["setup"] };
            m.sh(REX, args, None).map(drop)
        }
    }
}

/// None previews; only a matching confirmation may apply the plan. A host or its
/// installed skills may have changed while the question was on screen.
fn setup(m: &dyn Machine, force: bool, approved: Option<&[String]>) -> Result<Report, String> {
    let found = status(m)?;
    let plan = plan(&found.items, force);
    if plan.iter().any(|(_, fix)| *fix == Fix::Rex) {
        let args: &[&str] = if force { &["setup", "--dry-run", "--force"] } else { &["setup", "--dry-run"] };
        m.sh(REX, args, None).map_err(|e| format!("rex skill setup --dry-run: {e}"))?;
    }
    let changes: Vec<String> = plan.iter().map(|(words, _)| words.clone()).collect();
    let Some(approved) = approved else {
        return Ok(Report { changes, dry_run: true, ..found });
    };
    if approved != changes {
        return Err("The skills changed. Review the new preview before setting up.".into());
    }
    if plan.is_empty() {
        return Ok(found);
    }
    let mut failed: Vec<_> = plan.iter().filter_map(|(words, fix)| apply(m, fix, force).err().map(|e| format!("{words}: {e}"))).collect();
    let after = status(m)?;
    if failed.is_empty() && plan.iter().any(|(_, fix)| matches!(fix, Fix::Transport { .. }))
        && !after.items.iter().any(|i| i.path == "render.transport" && i.state == State::Current)
    {
        failed.push("terminal-browser did not save render.transport as inline".into());
    }
    Ok(Report { changes, failed, ..after })
}

/// What Settings asks of a machine.
pub enum Op {
    Status,
    Preview,
    Setup(Vec<String>),
}

pub fn run(m: &dyn Machine, op: &Op) -> Result<Report, String> {
    match op {
        Op::Status => status(m),
        Op::Preview => setup(m, false, None),
        Op::Setup(approved) => setup(m, false, Some(approved)),
    }
}

/// The report as `drovx skills status` prints it: one line per item.
pub fn table(r: &Report) -> String {
    let (home, items) = (&r.home, &r.items);
    let short = |p: &str| match p.strip_prefix(home.as_str()) {
        Some(rest) if !home.is_empty() && rest.starts_with('/') => format!("~{rest}"),
        _ => p.to_owned(),
    };
    let rows: Vec<[String; 4]> = items.iter().map(|i| [i.skill.to_owned(), short(&i.path), i.state.word().to_owned(), i.note.clone()]).collect();
    let width = |c: usize| rows.iter().map(|r| r[c].chars().count()).max().unwrap_or(0);
    let (a, b, c) = (width(0), width(1), width(2));
    rows.iter().map(|r| format!("{:a$}  {:b$}  {:c$}  {}", r[0], r[1], r[2], r[3]).trim_end().to_owned() + "\n").collect()
}

const USAGE: &str = "usage: drovx skills status
       drovx skills setup [--dry-run] [--force]
The skills an agent in drovx needs on this machine, in ~/.agents/skills (Pi, Codex, OpenCode):
drovx-ui (the one drovx carries), terminal-browser's (when it is installed; and its frames sent
inline) and Rex's (rex skill setup). Each is missing, current, outdated, a conflict (a drovx-ui
drovx did not write), or not applicable (its program is not installed).
  --dry-run  say what setup would change, and change nothing
  --force    replace a conflicting drovx-ui or terminal-browser entry (the entry itself: a link is
             removed, not written through), and pass --force to rex skill setup
SSH hosts: Settings → Skills.";

/// `drovx skills ...`.
pub fn command(args: &[String]) -> ! {
    let (mut dry_run, mut force) = (false, false);
    let what = args.first().map(String::as_str);
    for flag in args.iter().skip(1) {
        match (what, flag.as_str()) {
            (Some("setup"), "--dry-run") => dry_run = true,
            (Some("setup"), "--force") => force = true,
            _ => {
                eprintln!("drovx skills: unknown flag {flag:?}\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let m = Local::default();
    let result = match what {
        Some("status") => status(&m),
        Some("setup") => setup(&m, force, None).and_then(|preview| {
            if preview.changes.is_empty() {
                println!("nothing to change");
            } else {
                for c in &preview.changes {
                    println!("would {c}");
                }
                if !dry_run {
                    eprint!("Apply these changes? [y/N] ");
                    let mut answer = String::new();
                    std::io::stdin().read_line(&mut answer).map_err(|e| e.to_string())?;
                    if matches!(answer.trim().to_ascii_lowercase().as_str(), "yes" | "y") {
                        return setup(&m, force, Some(&preview.changes));
                    }
                    println!("Cancelled. Nothing changed.");
                }
            }
            Ok(preview)
        }),
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            std::process::exit(0);
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    match result {
        Ok(r) => {
            print!("{}", table(&r));
            for f in &r.failed {
                eprintln!("failed: {f}");
            }
            std::process::exit(i32::from(!r.failed.is_empty()));
        }
        Err(e) => {
            eprintln!("drovx skills: {e}");
            std::process::exit(1);
        }
    }
}

/// The offer to set up this machine's skills, made in the chat once drovx has started (as Rex's
/// trust rule is offered): what setup would change, while Leo has not said no to those changes.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Offer {
    pub changes: Vec<String>,
    /// Setup runs.
    pub busy: bool,
    /// Why the last setup did not finish.
    pub problem: Option<String>,
}

static OFFER: Mutex<Option<Offer>> = Mutex::new(None);

/// Where Leo's "no" to the offer is kept: the changes he said no to.
fn declined_path() -> PathBuf {
    crate::state_dir().join("skills-declined")
}

/// The offer for `changes`: none when there is nothing to change or Leo said no to these.
fn offer(changes: Vec<String>, declined: &Path) -> Option<Offer> {
    if changes.is_empty() || std::fs::read_to_string(declined).is_ok_and(|no| no == changes.join("\n")) {
        return None;
    }
    Some(Offer { changes, ..Offer::default() })
}

/// Looks at this machine's skills (off the UI thread) and makes the offer if there is something
/// to set up.
pub fn check() {
    match setup(&Local::default(), false, None) {
        Ok(r) => *OFFER.lock().unwrap() = offer(r.changes, &declined_path()),
        Err(e) => eprintln!("drovx: {e}"),
    }
}

pub fn current_offer() -> Option<Offer> {
    OFFER.lock().unwrap().clone()
}

/// Leo's answer to the offer: no is remembered for these changes; yes runs setup on a thread of
/// its own, the chats redrawn when it is done.
pub fn answer(yes: bool) {
    let mut o = OFFER.lock().unwrap();
    let Some(offer) = o.as_mut().filter(|o| !o.busy) else { return };
    if !yes {
        let declined = declined_path();
        if let Some(dir) = declined.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(declined, offer.changes.join("\n"));
        *o = None;
        return;
    }
    offer.busy = true;
    offer.problem = None;
    let approved = offer.changes.clone();
    std::thread::spawn(move || {
        let m = Local::default();
        let problem = match setup(&m, false, Some(&approved)) {
            Ok(r) if r.failed.is_empty() => None,
            Ok(r) => Some(r.failed.join("\n")),
            Err(e) => Some(e),
        };
        let retry = problem.map(|why| {
            let changes = setup(&m, false, None).map(|r| r.changes).unwrap_or(approved);
            Offer { changes, busy: false, problem: Some(why) }
        });
        *OFFER.lock().unwrap() = retry;
        crate::agent::touch_all();
        crate::wake();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(m: &dyn Machine, dry_run: bool, force: bool) -> Result<Report, String> {
        let preview = super::setup(m, force, None)?;
        if dry_run { Ok(preview) } else { super::setup(m, force, Some(&preview.changes)) }
    }

    #[test]
    fn a_new_change_after_the_preview_requires_new_consent() {
        let h = Home::new("changed");
        let preview = run(&h.m, &Op::Preview).unwrap();
        h.browser();
        assert!(run(&h.m, &Op::Setup(preview.changes)).is_err());
        assert!(!h.skills().exists());
        assert_eq!(std::fs::read_to_string(h.dir.join("transport")).unwrap(), "auto\n");
    }

    /// A home of its own for one test, with a `bin` folder for its PATH: the shell's tools, and
    /// only the programs a test puts there (never this machine's rex or terminal-browser).
    struct Home {
        dir: PathBuf,
        m: Local,
    }

    impl Home {
        fn new(name: &str) -> Home {
            let dir = std::env::temp_dir().join(format!("drovx-skills-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            for tool in ["sh", "cat", "cmp", "head", "readlink", "mkdir", "ln", "rm", "mv", "touch", "mktemp", "env", "cp"] {
                let found = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists()).unwrap();
                std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
            }
            let path = bin.display().to_string();
            let env = [("HOME", dir.display().to_string()), ("PATH", path), ("XDG_DATA_HOME", dir.join("data").display().to_string())];
            Home { m: Local { env: env.map(|(k, v)| (k.to_owned(), v)).into() }, dir }
        }

        fn skills(&self) -> PathBuf {
            self.dir.join(".agents/skills")
        }

        fn program(&self, name: &str, script: &str) {
            crate::install::tests::write_program(&self.dir.join("bin").join(name), &format!("#!/bin/sh\n{script}\n"));
        }

        /// A terminal-browser that keeps its transport in a file, and the skill its install ships.
        fn browser(&self) -> PathBuf {
            let skill = self.dir.join("data/terminal-browser/app/skills/default/terminal-browser");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(skill.join("SKILL.md"), "terminal-browser").unwrap();
            let t = self.dir.join("transport");
            std::fs::write(&t, "auto\n").unwrap();
            self.program(
                "terminal-browser",
                &format!(r#"[ "$1 $3" = "config render.transport" ] || exit 1; [ "$2" = get ] && cat '{t}' && exit 0; [ "$2" = set ] && echo "$4" > '{t}'"#, t = t.display()),
            );
            skill
        }

        fn state(&self, skill: &str, path_end: &str) -> State {
            let items = status(&self.m).unwrap().items;
            items.iter().find(|i| i.skill == skill && i.path.ends_with(path_end)).unwrap_or_else(|| panic!("no {skill} {path_end} in {items:?}")).state
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_bare_machine_gets_drovx_ui_and_a_second_run_changes_nothing() {
        let h = Home::new("bare");
        assert_eq!(h.state("drovx-ui", "/.agents/skills/drovx-ui"), State::Missing);
        assert_eq!(h.state("terminal-browser", "/terminal-browser"), State::NotApplicable);
        assert_eq!(h.state("rex", "/rex"), State::NotApplicable);
        let dry = setup(&h.m, true, false).unwrap();
        assert_eq!(dry.changes.len(), 1, "{dry:?}");
        assert!(!h.skills().join("drovx-ui").exists(), "a dry run changes nothing");
        let r = setup(&h.m, false, false).unwrap();
        assert!(r.failed.is_empty(), "{r:?}");
        assert_eq!(std::fs::read_to_string(h.skills().join("drovx-ui/SKILL.md")).unwrap(), CARRIED);
        assert_eq!(std::fs::read_to_string(h.skills().join("drovx-ui/.drovx")).unwrap(), format!("drovx {}\n", crate::version()));
        assert_eq!(h.state("drovx-ui", "/drovx-ui"), State::Current);
        assert_eq!(setup(&h.m, false, false).unwrap().changes, Vec::<String>::new(), "a second run changes nothing");
    }

    #[test]
    fn drovx_ui_written_by_drovx_is_updated_when_it_differs() {
        let h = Home::new("outdated");
        let ui = h.skills().join("drovx-ui");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("SKILL.md"), "an older skill").unwrap();
        std::fs::write(ui.join(".drovx"), "drovx 0.0.1 (v0.0.1)\n").unwrap();
        let items = status(&h.m).unwrap().items;
        assert_eq!((items[0].state, items[0].note.as_str()), (State::Outdated, "written by drovx 0.0.1 (v0.0.1)"));
        std::fs::write(ui.join("SKILL.md"), CARRIED).unwrap();
        assert_eq!(h.state("drovx-ui", "/drovx-ui"), State::Outdated, "different writer version");
        setup(&h.m, false, false).unwrap();
        assert_eq!(h.state("drovx-ui", "/drovx-ui"), State::Current);
        std::fs::write(ui.join("SKILL.md"), "edited").unwrap();
        setup(&h.m, false, false).unwrap();
        assert_eq!(std::fs::read_to_string(ui.join("SKILL.md")).unwrap(), CARRIED);
    }

    #[test]
    fn a_drovx_ui_drovx_did_not_write_is_left_alone_unless_forced() {
        let h = Home::new("conflict");
        let ui = h.skills().join("drovx-ui");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("SKILL.md"), "Leo's own").unwrap();
        assert_eq!(h.state("drovx-ui", "/drovx-ui"), State::Conflict);
        let r = setup(&h.m, false, false).unwrap();
        assert!(r.changes.is_empty(), "{r:?}");
        assert_eq!(std::fs::read_to_string(ui.join("SKILL.md")).unwrap(), "Leo's own");
        let r = setup(&h.m, true, true).unwrap();
        assert_eq!(r.changes.len(), 1);
        assert_eq!(std::fs::read_to_string(ui.join("SKILL.md")).unwrap(), "Leo's own", "a forced dry run changes nothing either");
        setup(&h.m, false, true).unwrap();
        assert_eq!(std::fs::read_to_string(ui.join("SKILL.md")).unwrap(), CARRIED);
    }

    #[test]
    fn a_linked_drovx_ui_is_a_conflict_and_forcing_replaces_the_link_not_its_target() {
        let h = Home::new("link");
        let checkout = h.dir.join("checkout/skills/drovx-ui");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::write(checkout.join("SKILL.md"), "the repository's").unwrap();
        std::fs::create_dir_all(h.skills()).unwrap();
        std::os::unix::fs::symlink(&checkout, h.skills().join("drovx-ui")).unwrap();
        let items = status(&h.m).unwrap().items;
        assert_eq!(items[0].state, State::Conflict);
        assert!(items[0].note.contains("checkout/skills/drovx-ui"), "{:?}", items[0]);
        setup(&h.m, false, false).unwrap();
        assert!(h.skills().join("drovx-ui").is_symlink(), "left alone");
        setup(&h.m, false, true).unwrap();
        assert!(!h.skills().join("drovx-ui").is_symlink());
        assert_eq!(std::fs::read_to_string(h.skills().join("drovx-ui/SKILL.md")).unwrap(), CARRIED);
        assert_eq!(std::fs::read_to_string(checkout.join("SKILL.md")).unwrap(), "the repository's", "never written through");
        assert!(!checkout.join(".drovx").exists());
    }

    #[test]
    fn terminal_browser_gets_its_skill_linked_and_its_frames_inline() {
        let h = Home::new("browser");
        let skill = h.browser();
        assert_eq!(h.state("terminal-browser", "/.agents/skills/terminal-browser"), State::Missing);
        assert_eq!(h.state("terminal-browser", "render.transport"), State::Outdated);
        let r = setup(&h.m, false, false).unwrap();
        assert!(r.failed.is_empty(), "{r:?}");
        assert_eq!(std::fs::read_link(h.skills().join("terminal-browser")).unwrap(), skill);
        assert_eq!(std::fs::read_to_string(h.dir.join("transport")).unwrap().trim(), "inline");
        assert!(r.items.iter().filter(|i| i.skill == "terminal-browser").all(|i| i.state == State::Current), "{r:?}");
        assert!(setup(&h.m, false, false).unwrap().changes.is_empty(), "a second run changes nothing");
    }

    #[test]
    fn browser_first_run_effects_stay_out_of_the_users_home_even_on_config_get() {
        let mut h = Home::new("first-run");
        h.browser();
        let config = h.dir.join("my config/terminal-browser");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("settings.json"), "shared\n").unwrap();
        for (name, dir) in [("XDG_CONFIG_HOME", "my config"), ("XDG_STATE_HOME", "state"), ("AGENT_SKILLS_HOME", "custom-skills")] {
            h.m.env.push((name.into(), h.dir.join(dir).display().to_string()));
        }
        h.program("terminal-browser", r#"
            # v0.19 runs its own setup before both config get and config set.
            touch "$HOME/auto-setup" "${XDG_STATE_HOME:-$HOME}/receipt" "${AGENT_SKILLS_HOME:-$HOME}/link" "${XDG_CONFIG_HOME:-$HOME}/editor"
            f="${TERMINAL_BROWSER_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/terminal-browser}/settings.json"
            case "$2" in get) cat "$f";; set) echo "$4" > "$f";; esac"#);
        for dir in ["state", "custom-skills"] {
            std::fs::create_dir_all(h.dir.join(dir)).unwrap();
        }
        let clean = || {
            for file in ["auto-setup", "state/receipt", "custom-skills/link", "my config/editor"] {
                assert!(!h.dir.join(file).exists(), "browser setup leaked: {file}");
            }
        };
        let r = status(&h.m).unwrap();
        clean();
        assert!(r.items.iter().any(|i| i.note.starts_with("shared:")));
        let dry = setup(&h.m, true, true).unwrap();
        clean();
        assert!(!h.skills().exists());
        assert!(dry.changes.iter().any(|c| c.contains("render.transport")));
        let r = setup(&h.m, false, false).unwrap();
        clean();
        assert!(r.failed.is_empty(), "{r:?}");
        assert_eq!(std::fs::read_to_string(config.join("settings.json")).unwrap(), "inline\n");
    }

    #[test]
    fn a_terminal_browser_too_old_to_set_is_reported_not_changed() {
        let h = Home::new("old-browser");
        h.browser();
        h.program("terminal-browser", "echo 'unexpected get' >&2; exit 1");
        let items = status(&h.m).unwrap().items;
        let t = items.iter().find(|i| i.path == "render.transport").unwrap();
        assert_eq!(t.state, State::Outdated);
        assert!(t.note.contains("terminal-browser upgrade"), "{t:?}");
        let r = setup(&h.m, false, false).unwrap();
        assert!(!r.changes.iter().any(|c| c.contains("transport")), "{r:?}");
        assert!(setup(&h.m, false, false).unwrap().changes.is_empty());
    }

    #[test]
    fn rex_is_set_up_by_its_own_command_without_starting_a_server() {
        let h = Home::new("rex");
        let log = h.dir.join("rex.log");
        let done = h.dir.join("rex.done");
        let status_json = |state: &str| {
            format!(r#"{{"harnesses":[{{"id":"pi","detected":true,"items":[{{"kind":"skill","path":"{}/.agents/skills/rex","state":"{state}"}},{{"kind":"hook","path":null,"state":"unsupported"}}]}},{{"id":"claude","detected":false,"items":[{{"kind":"skill","path":"/x","state":"missing"}}]}}]}}"#, h.dir.display())
        };
        h.program(
            "rex",
            &format!(
                "echo \"$@\" >> '{log}'\nif [ \"$4\" = --dry-run ]; then exit 0; fi\nif [ \"$3\" = setup ]; then touch '{done}'; exit 0; fi\nif [ -e '{done}' ]; then echo '{}'; else echo '{}'; fi",
                status_json("current"),
                status_json("missing"),
                log = log.display(),
                done = done.display()
            ),
        );
        let items: Vec<Item> = status(&h.m).unwrap().items.into_iter().filter(|i| i.skill.starts_with("rex")).collect();
        assert_eq!(items.len(), 1, "only the agents Rex found, without what they cannot hold: {items:?}");
        assert_eq!(items[0].state, State::Missing);
        let r = setup(&h.m, false, false).unwrap();
        assert!(r.failed.is_empty() && r.changes.iter().any(|c| c.starts_with("run rex skill setup")), "{r:?}");
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(calls.lines().all(|l| l.starts_with("--autostart=false skill ")), "{calls}");
        assert!(calls.contains("skill setup --dry-run\n--autostart=false skill setup\n"), "{calls}");
        assert!(setup(&h.m, false, false).unwrap().changes.is_empty());
    }

    #[test]
    fn rex_previews_a_missing_hook_even_if_another_in_the_same_file_is_current() {
        let json = r#"{"harnesses":[{"detected":true,"items":[
            {"kind":"hook","path":"/h/hooks.json","state":"current"},
            {"kind":"hook","path":"/h/hooks.json","state":"missing"}]}]}"#;
        let items = rex(json, "/h/.agents/skills").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].state, State::Missing);
    }

    #[test]
    fn with_no_agent_found_rex_reports_its_skill_in_the_shared_folder() {
        let json = r#"{"harnesses":[
            {"id":"claude","detected":false,"items":[{"kind":"skill","path":"/h/.claude/skills/rex","state":"missing"}]},
            {"id":"codex","detected":false,"items":[{"kind":"skill","path":"/h/.agents/skills/rex","state":"missing"},{"kind":"hook","path":"/h/.codex/hooks.json","state":"missing"}]},
            {"id":"pi","detected":false,"items":[{"kind":"skill","path":"/h/.agents/skills/rex","state":"missing"}]}]}"#;
        let items = rex(json, "/h/.agents/skills").unwrap();
        assert_eq!(items.iter().map(|i| (i.skill, i.path.as_str(), i.state)).collect::<Vec<_>>(), [("rex", "/h/.agents/skills/rex", State::Missing)]);
    }

    #[test]
    fn the_offer_stands_until_leo_says_no_to_those_changes() {
        let dir = std::env::temp_dir().join(format!("drovx-skills-{}-offer", std::process::id()));
        let declined = dir.join("skills-declined");
        let changes = vec!["write drovx-ui to /home/you/.agents/skills/drovx-ui".to_owned()];
        assert!(offer(vec![], &declined).is_none(), "nothing to change, nothing offered");
        assert_eq!(offer(changes.clone(), &declined).unwrap().changes, changes);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&declined, changes.join("\n")).unwrap();
        assert!(offer(changes.clone(), &declined).is_none(), "a no is remembered");
        assert!(offer(vec!["update drovx-ui".into()], &declined).is_some(), "other changes are offered again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
