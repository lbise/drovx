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

/// What setup does for an item. Existing entries carry their non-following stat identity.
#[derive(Clone, Debug, PartialEq)]
enum Fix {
    CreateUi { dir: String },
    UpdateUi { dir: String, id: String },
    ReplaceUi { dir: String, id: String, directory: bool },
    Link { link: String, target: String, old: Option<String> },
    /// Sets the transport of terminal-browser (the program at `program`) to inline.
    Transport { program: String },
    /// Runs `rex skill setup`.
    Rex(Vec<String>),
}

/// Settings returns the approval unchanged. The endpoint and entry identities bind the displayed changes to the preview.
#[derive(Clone, Debug, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct Approval {
    pub changes: Vec<String>,
    pub endpoint: String,
    entries: Vec<String>,
}

/// What a status or setup found: every item, what setup changed (or, in a dry run, would
/// change), and what it could not change.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    /// The machine's `$HOME`, which the paths start with.
    pub home: String,
    pub items: Vec<Item>,
    pub approval: Approval,
    pub failed: Vec<String>,
    #[serde(rename = "dryRun")]
    pub dry_run: bool,
}

/// NUL terminates each field: links and paths may contain newlines or backslashes.
/// The carried skill comes on stdin, to compare.
const PROBE: &str = r#"PATH="$PATH:$HOME/.local/bin"
field() { printf '%s=%s\0' "$1" "$2"; }
field home "$HOME"; d="$HOME/.agents/skills"; field dir "$d"
u="$d/drovx-ui"
if [ -L "$u" ] || [ -e "$u" ]; then field ui.id "$(LC_ALL=C stat -c '%d:%i:%f|%z' "$u" 2>/dev/null)"; fi
if [ -L "$u" ]; then field ui :link; field ui.to "$(readlink "$u")"
elif [ ! -e "$u" ]; then field ui :missing
elif [ ! -d "$u" ]; then field ui :file
elif [ -f "$u/.drovx" ] && [ ! -L "$u/.drovx" ]; then
  if cmp -s - "$u/SKILL.md"; then field ui :same; else field ui :differs; fi
  field ui.by "$(head -n 1 "$u/.drovx")"
else field ui :foreign; fi
cat > /dev/null
field tb "$(command -v terminal-browser 2>/dev/null)"
s="${XDG_DATA_HOME:-$HOME/.local/share}/terminal-browser/app/skills/default/terminal-browser"
if [ -f "$s/SKILL.md" ]; then field tb.skill "$s"; else s=; fi
l="$d/terminal-browser"
if [ -L "$l" ] && [ -n "$s" ] && [ "$l" -ef "$s" ]; then field tb.link :same
elif [ -L "$l" ]; then
  field tb.link :link; field tb.to "$(readlink "$l")"
  field tb.id "$(LC_ALL=C stat -c '%d:%i:%f|%z' "$l" 2>/dev/null)"
elif [ -e "$l" ]; then field tb.link :foreign
else field tb.link :missing; fi
field rex "$(command -v rex 2>/dev/null)""#;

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
    let get = |key: &str| said.split_terminator('\0').find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or("");
    let dir = get("dir");
    if !dir.starts_with('/') {
        return Err(format!("cannot tell where the machine's skills go: {said:?}"));
    }
    let mut items = vec![drovx_ui(dir, get("ui"), get("ui.to"), get("ui.by"), get("ui.id"))];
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
    items.extend(terminal_browser(dir, tb, get("tb.skill"), get("tb.link"), get("tb.to"), get("tb.id"), transport.trim()));
    if get("rex").is_empty() {
        items.push(Item { skill: "rex", path: format!("{dir}/rex"), state: State::NotApplicable, note: "Rex is not installed".into(), fix: None });
    } else {
        let json = m.sh(REX, &["status", "--json"], None).map_err(|e| format!("rex skill status: {e}"))?;
        let mut targets = rex(&json, dir)?;
        rex_destinations(m, &mut targets)?;
        items.extend(targets);
    }
    Ok(Report { home: get("home").to_owned(), items, ..Report::default() })
}

fn drovx_ui(dir: &str, found: &str, to: &str, by: &str, id: &str) -> Item {
    let path = format!("{dir}/drovx-ui");
    let (state, note) = match found {
        ":missing" => (State::Missing, String::new()),
        ":same" if by == format!("drovx {}", crate::version()) => (State::Current, String::new()),
        ":same" | ":differs" if by.starts_with("drovx ") => (State::Outdated, format!("written by {by}")),
        ":link" => (State::Conflict, format!("a link to {to:?}, not written by drovx")),
        ":file" => (State::Conflict, "a file not written by drovx".into()),
        _ => (State::Conflict, "a directory not written by drovx".into()),
    };
    let fix = match state {
        State::Missing => Some(Fix::CreateUi { dir: path.clone() }),
        State::Outdated => Some(Fix::UpdateUi { dir: path.clone(), id: id.to_owned() }),
        State::Conflict => Some(Fix::ReplaceUi { dir: path.clone(), id: id.to_owned(), directory: !matches!(found, ":link" | ":file") }),
        _ => None,
    };
    Item { skill: "drovx-ui", path, state, note, fix }
}

fn terminal_browser(dir: &str, program: &str, skill: &str, link: &str, to: &str, id: &str, transport: &str) -> Vec<Item> {
    let path = format!("{dir}/terminal-browser");
    if program.is_empty() {
        return vec![Item { skill: "terminal-browser", path, state: State::NotApplicable, note: format!("not installed (install: {BROWSER_INSTALL})"), fix: None }];
    }
    let (state, note) = match link {
        _ if skill.is_empty() => (State::NotApplicable, "cannot find the skill its install ships".into()),
        ":same" => (State::Current, String::new()),
        ":missing" => (State::Missing, String::new()),
        ":foreign" => (State::Conflict, "not a link to terminal-browser's skill".into()),
        ":link" if to.ends_with("/terminal-browser/app/skills/default/terminal-browser") => (State::Outdated, format!("links to {to:?}")),
        _ => (State::Conflict, format!("a link to {to:?}, not terminal-browser's skill")),
    };
    let fix = matches!(state, State::Missing | State::Outdated).then(|| Fix::Link {
        link: path.clone(), target: skill.to_owned(), old: (state == State::Outdated).then(|| id.to_owned()),
    });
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
                items.push(Item { skill, path: path.to_owned(), state, note: note.into(), fix: None });
            }
        }
    }
    Ok(items)
}

/// Rex follows a symlink at a skill directory even when it calls the step "created".
/// Check its destinations on the same machine, not the local filesystem.
const REX_LINKS: &str = r#"for p do
    if [ -L "$p" ] || [ -L "$p/SKILL.md" ]; then printf '%s\0' "$p"; fi
done"#;

fn rex_destinations(m: &dyn Machine, items: &mut [Item]) -> Result<(), String> {
    let paths: Vec<_> = items.iter().map(|i| i.path.as_str()).collect();
    let links = m.sh(REX_LINKS, &paths, None)?;
    for i in items.iter_mut() {
        if links.split_terminator('\0').any(|p| p == i.path) {
            i.state = State::Conflict;
            i.note = "Rex would follow a symlink".into();
        }
    }
    // Rex exits nonzero for the whole batch even if it could separately install a hook.
    if items.iter().any(|i| i.state == State::Conflict) {
        for i in items.iter_mut().filter(|i| i.state != State::Current) {
            i.note = match i.state {
                State::Conflict => format!("Rex setup skipped: {}", i.note),
                _ => "Rex setup skipped: resolve the Rex conflict first".into(),
            };
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct RexPreview {
    dry_run: bool,
    steps: Vec<RexStep>,
}

#[derive(serde::Deserialize)]
struct RexStep {
    change: String,
    kind: String,
    path: Option<String>,
    harnesses: Vec<String>,
}

/// The Rex command runs once. The confirmation includes each operation, not just a list
/// of paths: a change from creating to updating must invalidate the previous approval.
fn rex_preview(m: &dyn Machine, items: &[Item]) -> Result<Option<(String, Fix)>, String> {
    let rex: Vec<_> = items.iter().filter(|i| matches!(i.skill, "rex" | "rex hook")).collect();
    if rex.iter().any(|i| i.state == State::Conflict) || !rex.iter().any(|i| matches!(i.state, State::Missing | State::Outdated)) {
        return Ok(None);
    }
    let json = m.sh(REX, &["setup", "--dry-run", "--json"], None).map_err(|e| format!("rex skill setup --dry-run: {e}"))?;
    let preview: RexPreview = serde_json::from_str(&json).map_err(|e| format!("rex skill setup --dry-run: {e}"))?;
    if !preview.dry_run {
        return Err("Rex did not return a dry run".into());
    }
    let mut steps = vec![];
    let mut paths = vec![];
    for step in preview.steps {
        let verb = match step.change.as_str() {
            "unchanged" | "skipped" => continue,
            "created" => "create",
            "updated" => "update",
            other => return Err(format!("Rex setup stopped: unexpected change {other:?}")),
        };
        let path = step.path.ok_or("Rex did not name a destination")?;
        let skill = match step.kind.as_str() {
            "skill" => "rex",
            "hook" => "rex hook",
            _ => return Err("Rex reported an unknown step".into()),
        };
        if !rex.iter().any(|i| i.skill == skill && i.path == path) {
            return Err(format!("Rex reported an unexpected destination: {path}"));
        }
        steps.push(format!("{verb} {} at {path:?} for {}", step.kind, step.harnesses.join(", ")));
        paths.push(path);
    }
    Ok((!steps.is_empty()).then(|| (format!("run rex skill setup: {}", steps.join("; ")), Fix::Rex(paths))))
}

/// Force only authorizes the explicitly previewed replacement of a foreign drovx-ui.
fn plan(m: &dyn Machine, items: &[Item], force: bool) -> Result<Vec<(String, Fix)>, String> {
    let mut plan = Vec::new();
    plan.extend(rex_preview(m, items)?);
    for i in items {
        let Some(fix) = &i.fix else { continue };
        let words = match fix {
            Fix::CreateUi { dir } => format!("write drovx-ui to {dir}"),
            Fix::UpdateUi { dir, .. } => format!("update drovx-ui in {dir} ({})", i.note),
            Fix::ReplaceUi { dir, directory, .. } if force => {
                if *directory {
                    format!("remove the directory and all its contents at {dir} and install drovx-ui")
                } else {
                    format!("replace {dir} ({}) with drovx-ui", i.note)
                }
            }
            Fix::Link { link, target, old: None } => format!("link {link} to {target}"),
            Fix::Link { link, target, old: Some(_) } => format!("replace the link {link} ({}) with a link to {target}", i.note),
            Fix::Transport { .. } => "set terminal-browser's render.transport to inline".to_owned(),
            _ => continue,
        };
        plan.push((words, fix.clone()));
    }
    Ok(plan)
}

/// Publish without clobbering. For replacements, isolate the old entry and verify
/// what moved before removing it. Never recursively clean up an unverified entry.
const PUBLISH: &str = r#"set -eu
    d=$1; id=$2
    changed() { echo "The entry at $d changed. Review a new preview." >&2; exit 1; }
    mkdir -p "${d%/*}"
    cd -P "${d%/*}"
    name="./${d##*/}"
    tmp=$(mktemp -d "$name.drovx-new.XXXXXXXX")
    cleanup() {
        if [ -e "$tmp/old" ] || [ -L "$tmp/old" ]; then mv -nT "$tmp/old" "$name"; fi
        rm -f "$tmp/pin"
        rm -rf "$tmp/new"; rmdir "$tmp"
    }
    trap cleanup EXIT
    if [ "$3" = ui ]; then
        mkdir -m 700 "$tmp/new"
        cat > "$tmp/new/SKILL.md"; printf 'drovx %s\n' "$4" > "$tmp/new/.drovx"
    fi
    if [ -n "$id" ]; then
        [ "$3" != link ] || [ -L "$name" ] || changed
        # Keep the inode allocated across mv, even if the name is unlinked and recreated.
        if [ ! -L "$name" ] && [ -d "$name" ]; then
            exec 3<"$name/"
            [ "$(LC_ALL=C stat -Lc '%d:%i:%f|%z' /proc/self/fd/3)" = "$id" ] || changed
        else
            # Pin the entry itself, never a symlink's target. Hard-linking changes ctime,
            # so check birth time across ln and refuse to guess when it isn't available.
            before=$(LC_ALL=C stat -c '%d:%i:%f|%z|%w' "$name")
            [ "${before%|*}" = "$id" ] || changed
            birth=${before##*|}
            case "$birth" in ""|-|\?) echo "Cannot verify the birth time of $d" >&2; exit 1;; esac
            ln -PT "$name" "$tmp/pin"
            [ "$(LC_ALL=C stat -c '%d:%i:%f|%w' "$tmp/pin")" = "${id%%|*}|$birth" ] || changed
        fi
        mv -T "$name" "$tmp/old"
        [ "$(stat -c '%d:%i:%f' "$tmp/old")" = "${id%%|*}" ] || changed
    fi
    if [ "$3" = link ]; then
        ln -sT "$4" "$name" || changed
        rm -f "$tmp/old"
    else
        mv -nT "$tmp/new" "$name"
        [ ! -d "$tmp/new" ] || changed
        rm -rf "$tmp/old"
    fi"#;

/// Pin the managed directory as cwd. A concurrent rename can make the update
/// fail, but neither move can follow a new symlink at the old pathname.
const UPDATE_UI: &str = r#"set -eu
    d=$1; id=$2
    changed() { echo "The entry at $d changed. Review a new preview." >&2; exit 1; }
    check() { [ "$(stat -c '%d:%i:%f' "$d")" = "${id%%|*}" ] || changed; }
    cd -P "$d" || changed
    [ "$(LC_ALL=C stat -c '%d:%i:%f|%z' .)" = "$id" ] || changed
    check
    [ ! -L .drovx ] && [ -f .drovx ] || changed
    case "$(head -n 1 .drovx)" in "drovx "*) ;; *) changed;; esac
    tmp=$(mktemp -d ./.drovx-new.XXXXXXXX); trap 'rm -rf "$tmp"' EXIT
    cat > "$tmp/SKILL.md"; printf 'drovx %s\n' "$3" > "$tmp/.drovx"
    mv -fT "$tmp/SKILL.md" ./SKILL.md
    check
    mv -fT "$tmp/.drovx" ./.drovx
    check"#;

fn apply(m: &dyn Machine, fix: &Fix) -> Result<(), String> {
    let skill = Some(CARRIED.as_bytes());
    match fix {
        Fix::CreateUi { dir } => m.sh(PUBLISH, &[dir, "", "ui", &crate::version()], skill).map(drop),
        Fix::ReplaceUi { dir, id, .. } => m.sh(PUBLISH, &[dir, id, "ui", &crate::version()], skill).map(drop),
        Fix::UpdateUi { dir, id } => m.sh(UPDATE_UI, &[dir, id, &crate::version()], skill).map(drop),
        Fix::Link { link, target, old } => m.sh(PUBLISH, &[link, old.as_deref().unwrap_or(""), "link", target], None).map(drop),
        Fix::Transport { program } => m.sh(BROWSER_CONFIG, &[program, "set", "render.transport", "inline"], None).map(drop),
        Fix::Rex(paths) => {
            let paths: Vec<_> = paths.iter().map(String::as_str).collect();
            if !m.sh(REX_LINKS, &paths, None)?.is_empty() {
                return Err("Rex destination changed to a symlink".into());
            }
            m.sh(REX, &["setup"], None).map(drop)
        }
    }
}

/// None previews; only a matching confirmation may apply the plan. A host or its
/// installed skills may have changed while the question was on screen.
fn setup(m: &dyn Machine, force: bool, approved: Option<&Approval>) -> Result<Report, String> {
    let found = status(m)?;
    let plan = plan(m, &found.items, force)?;
    let changes = plan.iter().map(|(words, _)| words.clone()).collect();
    let entries: Vec<_> = plan.iter().filter_map(|(_, fix)| match fix {
        Fix::UpdateUi { id, .. } | Fix::ReplaceUi { id, .. } | Fix::Link { old: Some(id), .. } => Some(id.clone()),
        _ => None,
    }).collect();
    if entries.iter().any(String::is_empty) {
        return Err("Cannot identify an existing skill for safe setup. Check stat on this machine.".into());
    }
    let approval = Approval { changes, entries, ..Approval::default() };
    let Some(approved) = approved else {
        return Ok(Report { approval, dry_run: true, ..found });
    };
    if approved.changes != approval.changes || approved.entries != approval.entries {
        return Err("The skills changed. Review the new preview before setting up.".into());
    }
    if plan.is_empty() {
        return Ok(found);
    }
    let mut failed = Vec::new();
    for (words, fix) in &plan {
        if let Err(e) = apply(m, fix) {
            failed.push(format!("{words}: {e}"));
            break;
        }
    }
    let after = status(m)?;
    if failed.is_empty() && plan.iter().any(|(_, fix)| matches!(fix, Fix::Transport { .. }))
        && !after.items.iter().any(|i| i.path == "render.transport" && i.state == State::Current)
    {
        failed.push("terminal-browser did not save render.transport as inline".into());
    }
    Ok(Report { approval, failed, ..after })
}

/// What Settings asks of a machine.
pub enum Op {
    Status,
    Preview,
    Setup(Approval),
}

pub fn run(m: &dyn Machine, endpoint: &str, op: &Op) -> Result<Report, String> {
    let mut report = match op {
        Op::Status => status(m),
        Op::Preview => setup(m, false, None),
        Op::Setup(approved) if approved.endpoint == endpoint => setup(m, false, Some(approved)),
        Op::Setup(_) => return Err("The SSH destination changed. Review a new preview.".into()),
    }?;
    report.approval.endpoint = endpoint.to_owned();
    Ok(report)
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

const USAGE: &str = "usage: drovx skills status [--host TARGET]
       drovx skills setup [--host TARGET] [--dry-run] [--force]
The skills an agent in drovx needs on the selected machine, in ~/.agents/skills (Pi, Codex, OpenCode):
drovx-ui (the one drovx carries), terminal-browser's (when it is installed; and its frames sent
inline) and Rex's (rex skill setup). Each is missing, current, outdated, a conflict (a drovx-ui
drovx did not write), or not applicable (its program is not installed).
  --dry-run  say what setup would change, and change nothing
  --force    replace only a conflicting drovx-ui entry (a link is removed, not written through)
  --host     use an SSH target saved in Settings → Hosts instead of this machine.";

/// `drovx skills ...`.
pub fn command(args: &[String]) -> ! {
    let (mut dry_run, mut force) = (false, false);
    let what = args.first().map(String::as_str);
    let mut target = None;
    let mut rest = args.iter().skip(1);
    while let Some(flag) = rest.next() {
        match (what, flag.as_str()) {
            (Some("status" | "setup"), "--host") if target.is_none() => {
                let Some(name) = rest.next().filter(|s| !s.starts_with('-') && !s.is_empty()) else {
                    eprintln!("--host needs a saved SSH target\n{USAGE}");
                    std::process::exit(2);
                };
                target = Some(name);
            }
            (Some("setup"), "--dry-run") => dry_run = true,
            (Some("setup"), "--force") => force = true,
            _ => {
                eprintln!("drovx skills: unknown flag {flag:?}\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let run = |m: &dyn Machine| match what {
        Some("status") => status(m),
        Some("setup") => setup(m, force, None).and_then(|preview| {
            if preview.approval.changes.is_empty() {
                println!("nothing to change");
            } else {
                for c in &preview.approval.changes {
                    println!("would {c}");
                }
                if !dry_run {
                    eprint!("Apply these changes? [y/N] ");
                    let mut answer = String::new();
                    std::io::stdin().read_line(&mut answer).map_err(|e| e.to_string())?;
                    if matches!(answer.trim().to_ascii_lowercase().as_str(), "yes" | "y") {
                        return setup(m, force, Some(&preview.approval));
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
    let result = if let Some(target) = target {
        let settings = crate::theme::Settings::read();
        match settings.hosts.iter().find(|h| h.target == *target) {
            Some(host) => {
                println!("SSH host: {}", host.address());
                crate::ssh::with_machine(host, run)
            }
            None => Err(format!("No saved SSH host {target:?}. Check Settings → Hosts.")),
        }
    } else {
        run(&Local::default())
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
    #[serde(flatten)]
    approval: Approval,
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

/// Remember declines by displayed changes, but keep the full preview for a yes.
fn offer(approval: Approval, declined: &Path) -> Option<Offer> {
    let changes = &approval.changes;
    if changes.is_empty() || std::fs::read_to_string(declined).is_ok_and(|no| no == changes.join("\n")) {
        return None;
    }
    Some(Offer { approval, ..Offer::default() })
}

/// Looks at this machine's skills (off the UI thread) and makes the offer if there is something
/// to set up.
pub fn check() {
    match setup(&Local::default(), false, None) {
        Ok(r) => *OFFER.lock().unwrap() = offer(r.approval, &declined_path()),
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
        let _ = std::fs::write(declined, offer.approval.changes.join("\n"));
        *o = None;
        return;
    }
    offer.busy = true;
    offer.problem = None;
    let approved = offer.approval.clone();
    std::thread::spawn(move || {
        let m = Local::default();
        let problem = match setup(&m, false, Some(&approved)) {
            Ok(r) if r.failed.is_empty() => None,
            Ok(r) => Some(r.failed.join("\n")),
            Err(e) => Some(e),
        };
        let retry = problem.map(|why| {
            let approval = setup(&m, false, None).map(|r| r.approval).unwrap_or(approved);
            Offer { approval, busy: false, problem: Some(why) }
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
        if dry_run { Ok(preview) } else { super::setup(m, force, Some(&preview.approval)) }
    }

    #[test]
    fn a_new_change_after_the_preview_requires_new_consent() {
        let h = Home::new("changed");
        let preview = run(&h.m, "", &Op::Preview).unwrap();
        h.browser();
        assert!(run(&h.m, "", &Op::Setup(preview.approval)).is_err());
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
            for tool in ["sh", "cat", "cmp", "head", "readlink", "mkdir", "ln", "rm", "mv", "touch", "mktemp", "env", "cp", "rmdir", "stat"] {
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
        assert_eq!(dry.approval.changes.len(), 1, "{dry:?}");
        assert!(!h.skills().join("drovx-ui").exists(), "a dry run changes nothing");
        let r = setup(&h.m, false, false).unwrap();
        assert!(r.failed.is_empty(), "{r:?}");
        assert_eq!(std::fs::read_to_string(h.skills().join("drovx-ui/SKILL.md")).unwrap(), CARRIED);
        assert_eq!(std::fs::read_to_string(h.skills().join("drovx-ui/.drovx")).unwrap(), format!("drovx {}\n", crate::version()));
        assert_eq!(h.state("drovx-ui", "/drovx-ui"), State::Current);
        assert_eq!(setup(&h.m, false, false).unwrap().approval.changes, Vec::<String>::new(), "a second run changes nothing");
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
        std::fs::write(ui.join("notes.md"), "keep").unwrap();
        setup(&h.m, false, true).unwrap();
        assert_eq!(std::fs::read_to_string(ui.join("notes.md")).unwrap(), "keep");
        assert_eq!(std::fs::read_to_string(ui.join("SKILL.md")).unwrap(), CARRIED);
    }

    #[test]
    fn managed_update_rejects_a_swap_to_a_checkout_during_the_first_move() {
        let h = Home::new("managed-swap");
        let ui = h.skills().join("drovx-ui");
        let checkout = h.dir.join("checkout");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join(".drovx"), "drovx old\n").unwrap();
        std::fs::create_dir(&checkout).unwrap();
        std::fs::write(checkout.join("SKILL.md"), "personal").unwrap();
        std::fs::rename(h.dir.join("bin/mv"), h.dir.join("bin/real-mv")).unwrap();
        h.program("mv", r#"if [ "$1" = -fT ] && [ ! -e "$HOME/original" ]; then
            d="$HOME/.agents/skills/drovx-ui"
            real-mv "$d" "$HOME/original"
            ln -s "$HOME/checkout" "$d"
        fi
        exec real-mv "$@""#);

        let result = setup(&h.m, false, false).unwrap();
        assert!(ui.is_symlink());
        assert_eq!(std::fs::read_to_string(checkout.join("SKILL.md")).unwrap(), "personal");
        assert!(!checkout.join(".drovx").exists());
        assert!(!result.failed.is_empty());
    }

    #[test]
    fn a_drovx_ui_drovx_did_not_write_is_left_alone_unless_forced() {
        let h = Home::new("conflict");
        let ui = h.skills().join("drovx-ui");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("SKILL.md"), "Leo's own").unwrap();
        assert_eq!(h.state("drovx-ui", "/drovx-ui"), State::Conflict);
        let r = setup(&h.m, false, false).unwrap();
        assert!(r.approval.changes.is_empty(), "{r:?}");
        assert_eq!(std::fs::read_to_string(ui.join("SKILL.md")).unwrap(), "Leo's own");
        let r = setup(&h.m, true, true).unwrap();
        assert_eq!(r.approval.changes.len(), 1);
        assert_eq!(std::fs::read_to_string(ui.join("SKILL.md")).unwrap(), "Leo's own", "a forced dry run changes nothing either");
        setup(&h.m, false, true).unwrap();
        assert_eq!(std::fs::read_to_string(ui.join("SKILL.md")).unwrap(), CARRIED);
    }

    #[test]
    fn force_only_removes_the_entry_in_the_preview() {
        let h = Home::new("force-swap");
        let ui = h.skills().join("drovx-ui");
        std::fs::create_dir_all(h.skills()).unwrap();
        std::fs::write(&ui, "foreign file").unwrap();
        let file = super::setup(&h.m, true, None).unwrap();
        std::fs::remove_file(&ui).unwrap();
        std::fs::create_dir(&ui).unwrap();
        std::fs::write(ui.join("notes.md"), "keep").unwrap();
        assert!(super::setup(&h.m, true, Some(&file.approval)).is_err());
        assert!(file.approval.changes[0].contains("file"));

        let directory = super::setup(&h.m, true, None).unwrap();
        assert!(directory.approval.changes[0].contains("directory and all its contents"));
        std::fs::rename(&ui, h.dir.join("original")).unwrap();
        std::fs::create_dir(&ui).unwrap();
        std::fs::write(ui.join("notes.md"), "new notes").unwrap();
        assert!(super::setup(&h.m, true, Some(&directory.approval)).is_err());
        // Even a swap after the final plan check must not remove the new directory.
        assert!(apply(&h.m, directory.items[0].fix.as_ref().unwrap()).is_err());
        assert_eq!(std::fs::read_to_string(ui.join("notes.md")).unwrap(), "new notes");
        assert_eq!(std::fs::read_to_string(h.dir.join("original/notes.md")).unwrap(), "keep");
        assert!(setup(&h.m, false, true).unwrap().failed.is_empty());
    }

    #[test]
    fn a_swap_during_the_move_is_restored_not_deleted() {
        let h = Home::new("force-move");
        let ui = h.skills().join("drovx-ui");
        std::fs::create_dir_all(h.skills()).unwrap();
        std::fs::write(&ui, "foreign file").unwrap();
        swap_during_move(&h, r#"real-mv "$2" "$HOME/original"; mkdir "$2"; echo keep > "$2/notes.md""#);
        let result = setup(&h.m, false, true).unwrap();
        assert!(!result.failed.is_empty());
        assert_eq!(std::fs::read_to_string(ui.join("notes.md")).unwrap(), "keep\n");
    }

    fn swap_during_move(h: &Home, swap: &str) {
        std::fs::rename(h.dir.join("bin/mv"), h.dir.join("bin/real-mv")).unwrap();
        h.program("mv", &format!(r#"set -e
            if [ "$1" = -T ]; then
                {swap}
            fi
            exec real-mv "$@""#));
    }

    #[test]
    fn a_recreated_directory_during_force_keeps_its_new_contents() {
        let h = Home::new("recreate-directory");
        let ui = h.skills().join("drovx-ui");
        std::fs::create_dir_all(&ui).unwrap();
        // Unlike a rename, removing the approved directory lets the filesystem reuse its inode.
        swap_during_move(&h, r#"rmdir "$2"; mkdir "$2"; echo keep > "$2/notes.md""#);
        let result = setup(&h.m, false, true).unwrap();
        assert!(!result.failed.is_empty(), "accepted the recreated directory");
        assert_eq!(std::fs::read_to_string(ui.join("notes.md")).unwrap(), "keep\n");
        assert!(!ui.join(".drovx").exists());
    }

    #[test]
    fn a_recreated_browser_link_during_replacement_is_restored() {
        let h = Home::new("recreate-link");
        h.browser();
        std::fs::create_dir_all(h.skills()).unwrap();
        let link = h.skills().join("terminal-browser");
        std::os::unix::fs::symlink("old/terminal-browser/app/skills/default/terminal-browser", &link).unwrap();
        swap_during_move(&h, r#"rm "$2"; ln -s "$HOME/checkout" "$2""#);
        let result = setup(&h.m, false, false).unwrap();
        assert!(!result.failed.is_empty(), "accepted the recreated link");
        assert_eq!(std::fs::read_link(link).unwrap(), h.dir.join("checkout"));
    }

    #[test]
    fn force_refuses_an_unverifiable_link() {
        let h = Home::new("no-birth-time");
        let ui = h.skills().join("drovx-ui");
        std::fs::create_dir_all(h.skills()).unwrap();
        std::os::unix::fs::symlink("personal", &ui).unwrap();
        std::fs::rename(h.dir.join("bin/stat"), h.dir.join("bin/real-stat")).unwrap();
        h.program("stat", r#"case "$2" in
            *%w) exec real-stat "$1" "${2%\%w}-" "$3";;
            *) exec real-stat "$@";;
        esac"#);
        let result = setup(&h.m, false, true).unwrap();
        assert!(result.failed.iter().any(|e| e.contains("birth time")));
        assert_eq!(std::fs::read_link(ui).unwrap(), Path::new("personal"));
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
    fn a_multiline_link_target_cannot_supply_probe_fields() {
        let h = Home::new("multiline");
        std::fs::create_dir_all(h.skills()).unwrap();
        let target = "first line\ntb=/not-a-browser\nrex=not-rex\nlast line";
        std::os::unix::fs::symlink(target, h.skills().join("drovx-ui")).unwrap();
        let preview = run(&h.m, "", &Op::Preview).unwrap();
        assert!(preview.approval.changes.is_empty());
        assert_eq!(preview.items[0].state, State::Conflict);
        assert!(preview.items[0].note.contains("last line"));
        assert!(!preview.items[0].note.contains('\n'));
        assert!(preview.items[1..].iter().all(|i| i.state == State::NotApplicable));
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
        assert!(setup(&h.m, false, false).unwrap().approval.changes.is_empty(), "a second run changes nothing");
    }

    #[test]
    fn a_browser_link_appearing_during_rex_setup_is_left_alone() {
        let h = Home::new("browser-appeared");
        h.browser();
        fake_rex(&h);
        std::fs::create_dir_all(h.skills()).unwrap();
        std::fs::create_dir(h.dir.join("checkout")).unwrap();
        let result = setup(&h.m, false, false).unwrap();
        assert!(h.dir.join("done").exists());
        assert_eq!(std::fs::read_link(h.skills().join("terminal-browser")).unwrap(), h.dir.join("checkout"));
        assert!(!result.failed.is_empty());
        assert_eq!(std::fs::read_to_string(h.dir.join("transport")).unwrap(), "auto\n", "stop for a fresh preview");
    }

    #[test]
    fn only_the_previewed_outdated_browser_link_can_be_replaced() {
        let h = Home::new("browser-replaced");
        let skill = h.browser();
        std::fs::create_dir_all(h.skills()).unwrap();
        let link = h.skills().join("terminal-browser");
        let old = h.dir.join("old/terminal-browser/app/skills/default/terminal-browser");
        std::os::unix::fs::symlink(&old, &link).unwrap();
        let preview = run(&h.m, "", &Op::Preview).unwrap();
        std::fs::rename(&link, h.dir.join("previous")).unwrap();
        std::os::unix::fs::symlink(&old, &link).unwrap();
        assert!(run(&h.m, "", &Op::Setup(preview.approval)).is_err());
        assert!(apply(&h.m, preview.items[1].fix.as_ref().unwrap()).is_err());
        assert_eq!(std::fs::read_link(&link).unwrap(), old);
        assert!(setup(&h.m, false, false).unwrap().failed.is_empty());
        assert_eq!(std::fs::read_link(link).unwrap(), skill);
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
        assert!(dry.approval.changes.iter().any(|c| c.contains("render.transport")));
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
        assert!(!r.approval.changes.iter().any(|c| c.contains("transport")), "{r:?}");
        assert!(setup(&h.m, false, false).unwrap().approval.changes.is_empty());
    }

    // Status and setup are separate: the dry run can report a different operation on the
    // very same path. A conflict still produces JSON but exits nonzero (Rex 1.0.2-preview.3).
    fn fake_rex(h: &Home) {
        h.program("rex", r#"
            echo "$@" >> "$HOME/rex.log"
            path="$HOME/.agents/skills/rex"
            state=missing
            [ ! -e "$HOME/done" ] || state=current
            [ ! -e "$HOME/foreign" ] || state=foreign
            hook=missing
            [ ! -e "$HOME/done" ] || hook=current
            case "$3" in
                status) echo "{\"harnesses\":[{\"detected\":true,\"items\":[{\"kind\":\"skill\",\"path\":\"$path\",\"state\":\"$state\"},{\"kind\":\"hook\",\"path\":\"$HOME/hooks.json\",\"state\":\"$hook\"}]}]}" ;;
                setup) if [ "$4" = --dry-run ]; then
                    change=created
                    [ ! -e "$HOME/updated" ] || change=updated
                    [ "$state" != foreign ] || change=conflict
                    [ "$state" != current ] || change=unchanged
                    echo "{\"dry_run\":true,\"scope\":\"user\",\"action\":\"install\",\"steps\":[{\"harnesses\":[\"codex\"],\"kind\":\"skill\",\"path\":\"$path\",\"change\":\"$change\"},{\"harnesses\":[\"codex\"],\"kind\":\"hook\",\"path\":\"$HOME/hooks.json\",\"change\":\"created\"}]}"
                    [ "$state" != foreign ]
                else
                    if [ -d "$HOME/checkout" ]; then ln -s "$HOME/checkout" "$HOME/.agents/skills/terminal-browser"; fi
                    touch "$HOME/done"
                fi ;;
            esac"#);
    }

    #[test]
    fn rex_rechecks_the_steps_not_just_the_paths_and_never_inherits_force() {
        let h = Home::new("rex");
        fake_rex(&h);
        let preview = super::setup(&h.m, true, None).unwrap();
        assert!(preview.approval.changes.iter().any(|c| c.contains("create skill") && c.contains("/rex") && c.contains("create hook")), "{preview:?}");
        std::fs::write(h.dir.join("updated"), "").unwrap();
        assert!(super::setup(&h.m, true, Some(&preview.approval)).is_err());
        std::fs::write(h.dir.join("foreign"), "").unwrap();
        assert!(super::setup(&h.m, true, Some(&preview.approval)).is_err());
        assert!(!h.dir.join("done").exists());
        assert!(!h.skills().exists());
        std::fs::remove_file(h.dir.join("foreign")).unwrap();
        let r = setup(&h.m, false, true).unwrap();
        assert!(r.failed.is_empty() && h.dir.join("done").exists(), "{r:?}");
        let calls = std::fs::read_to_string(h.dir.join("rex.log")).unwrap();
        assert!(calls.lines().all(|l| l.starts_with("--autostart=false skill ") && !l.contains("--force")), "{calls}");
        assert!(calls.contains("skill setup --dry-run --json"), "{calls}");
        assert!(setup(&h.m, false, false).unwrap().approval.changes.is_empty());
    }

    #[test]
    fn conflicting_rex_and_missing_hooks_do_not_block_other_skills() {
        let h = Home::new("rex-conflict");
        fake_rex(&h);
        std::fs::write(h.dir.join("foreign"), "").unwrap();
        let preview = run(&h.m, "", &Op::Preview).unwrap();
        assert_eq!(preview.approval.changes.len(), 1);
        assert!(offer(preview.approval.clone(), &h.dir.join("declined")).is_some());
        assert!(preview.items.iter().any(|i| i.skill == "rex" && i.state == State::Conflict));
        let r = run(&h.m, "", &Op::Setup(preview.approval)).unwrap();
        assert_eq!(r.items[0].state, State::Current);
        assert!(!h.dir.join("done").exists());
    }

    #[test]
    fn rex_cannot_create_a_skill_through_a_symlink() {
        let h = Home::new("rex-link");
        fake_rex(&h);
        std::fs::create_dir_all(h.skills()).unwrap();
        std::os::unix::fs::symlink(&h.dir, h.skills().join("rex")).unwrap();
        let r = setup(&h.m, false, true).unwrap();
        assert!(!h.dir.join("done").exists());
        assert!(r.items.iter().any(|i| i.skill == "rex" && i.state == State::Conflict));
        assert_eq!(r.items[0].state, State::Current);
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
        let approval = Approval { changes: changes.clone(), entries: vec!["entry".into()], ..Approval::default() };
        assert!(offer(Approval::default(), &declined).is_none(), "nothing to change, nothing offered");
        let shown = offer(approval.clone(), &declined).unwrap();
        assert_eq!(shown.approval, approval);
        assert_eq!(serde_json::json!(shown)["changes"], serde_json::json!(changes));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&declined, changes.join("\n")).unwrap();
        assert!(offer(approval, &declined).is_none(), "a no is remembered");
        assert!(offer(Approval { changes: vec!["update drovx-ui".into()], ..Approval::default() }, &declined).is_some(), "other changes are offered again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
