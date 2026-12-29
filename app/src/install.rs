//! The agent host on a machine (ADR 0004): drovx carries it, the `drovx-agent-host` beside its own
//! executable, and copies it to the machine's `<data>/drovx/drovx-agent-host` (`$XDG_DATA_HOME`,
//! else `~/.local/share`, as the machine has them) when the copy there is missing or says another
//! version; agent panes run that copy. Everything is done through [`Machine`], by `sh` commands
//! and their input and output, so a remote machine (over SSH) takes the same path as the local one.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The host drovx carries: beside its own executable (a build of this workspace).
pub fn carried() -> PathBuf {
    std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("drovx-agent-host"))).unwrap_or_else(|| "drovx-agent-host".into())
}

/// The local machine's host, once installed this run, or why it could not be.
static HOST: Mutex<Option<Result<String, String>>> = Mutex::new(None);

/// The offer to add the trust rule, once checked and while it stands.
static OFFER: Mutex<Option<Offer>> = Mutex::new(None);

/// Where Leo's "no" to the trust rule is kept.
fn declined_path() -> PathBuf {
    crate::state_dir().join("rex-trust-declined")
}

/// The program agent panes run: the installed host, installed first when it is not yet this run
/// (or the last try failed). A host that cannot be installed is run from where drovx carries it
/// ([`problem`] says why).
pub fn host_program() -> String {
    let mut host = HOST.lock().unwrap();
    if !host.as_ref().is_some_and(Result::is_ok) {
        let r = install(&Local::default(), &carried());
        if let Err(why) = &r {
            eprintln!("drovx: {why}");
        }
        *host = Some(r);
    }
    match host.as_ref() {
        Some(Ok(path)) => path.clone(),
        _ => carried().display().to_string(),
    }
}

/// Why the host could not be installed, if it could not.
pub fn problem() -> Option<String> {
    HOST.lock().unwrap().as_ref().and_then(|r| r.as_ref().err()).map(|why| format!("drovx could not install its agent host: {why}"))
}

/// Installs the host and checks the trust rule and the agent skills (`skills.rs`), off the UI
/// thread; `wake` when done.
pub fn setup(wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let host = host_program();
        if HOST.lock().unwrap().as_ref().is_some_and(Result::is_ok) {
            match trust(&Local::default(), &host) {
                Ok(t) => *OFFER.lock().unwrap() = offer(&t, &host, &declined_path()),
                Err(why) => eprintln!("drovx: {why}"),
            }
        }
        crate::skills::check();
        wake();
    });
}

/// The offer to add the trust rule, while it stands.
pub fn current_offer() -> Option<Offer> {
    OFFER.lock().unwrap().clone()
}

/// Leo's answer to the offer: yes adds the rule and has Rex apply it; no is remembered for this
/// install path. Err says what went wrong (the offer then stands).
pub fn answer(yes: bool) -> Result<(), String> {
    let Some(o) = current_offer() else { return Ok(()) };
    if !yes {
        decline(&o.host, &declined_path())?;
        *OFFER.lock().unwrap() = None;
        return Ok(());
    }
    let m = Local::default();
    prepare_reload(&m, &o, false)?;
    reload(&m, None)?;
    *OFFER.lock().unwrap() = None;
    Ok(())
}

/// Where commands run: the machine of the Rex server the agent panes are on.
pub trait Machine {
    fn command(&self, script: &str, args: &[&str]) -> std::process::Command;

    /// Runs `script` with `sh -c` (`args` its `$1`, `$2`...), `input` on its stdin: its stdout, or
    /// why it failed.
    fn sh(&self, script: &str, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
        run(&mut self.command(script, args), input)
    }

    fn rex_config(&self, args: &[&str]) -> Result<String, String> {
        self.sh(r#"rex config "$@""#, args, None)
    }
}

/// This machine, with `env` added to the commands' environment.
#[derive(Default)]
pub struct Local {
    pub env: Vec<(String, String)>,
}

impl Machine for Local {
    fn command(&self, script: &str, args: &[&str]) -> std::process::Command {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", script, "sh"])
            .args(args)
            .envs(self.env.iter().map(|(k, v)| (k, v)));
        cmd
    }
}

pub fn run(cmd: &mut std::process::Command, input: Option<&[u8]>) -> Result<String, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = cmd
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run command: {e}"))?;
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take())
        && let Err(e) = stdin.write_all(bytes)
    {
        drop(stdin);
        let _ = child.wait();
        return Err(format!("cannot send input: {e}"));
    }
    finish(child)
}

fn finish(child: std::process::Child) -> Result<String, String> {
    let out = child.wait_with_output().map_err(|e| format!("sh: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{} ({})", err.trim(), out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Installs the carried host (`carried`) on the machine unless the copy there says the same
/// version: the copy's absolute path, or why it could not be installed.
pub fn install(m: &dyn Machine, carried: &Path) -> Result<String, String> {
    let want = version(carried)?;
    // Where the copy goes, and what it says it is (nothing when it is not there).
    let probe = r#"f="${XDG_DATA_HOME:-$HOME/.local/share}/drovx/drovx-agent-host"; printf '%s\n' "$f"; [ -x "$f" ] && "$f" --version 2>/dev/null; true"#;
    let said = m.sh(probe, &[], None)?;
    let mut lines = said.lines();
    let path = lines
        .next()
        .filter(|p| {
            p.starts_with('/')
                && p.ends_with("/drovx/drovx-agent-host")
                && !p.chars().any(char::is_control)
        })
        .ok_or_else(|| format!("cannot tell where the agent host goes on the machine: {said:?}"))?
        .to_owned();
    if lines.next().map(str::trim) == Some(want.as_str()) {
        return Ok(path);
    }
    let bytes = std::fs::read(carried).map_err(|e| format!("cannot read {}: {e}", carried.display()))?;
    // Written beside it, then renamed over it: a host running from the old copy keeps its file.
    // Check compatibility on the destination before replacing a working binary.
    let copy = r#"f="$1"; tmp="$f.new.$$"; trap 'rm -f "$tmp"' EXIT
        mkdir -p "${f%/*}" && cat > "$tmp" && chmod 755 "$tmp" &&
        [ "$("$tmp" --version)" = "$2" ] && mv -f "$tmp" "$f""#;
    m.sh(copy, &[&path, &want], Some(&bytes)).map_err(|e| format!("cannot install the agent host in {path}: {e}"))?;
    Ok(path)
}

/// Whether Rex brings agent panes back after a restart: a trust rule names the host's command.
#[derive(Debug, PartialEq)]
pub struct Trust {
    pub file: String,
    pub trusted: bool,
}

/// The `init.lua` line that lets Rex run the host at `host` again after a restart, on the
/// conversation its agent pane was on (ADR 0005).
pub fn trust_line(host: &str) -> String {
    let quoted = host.replace('\\', "\\\\").replace('"', "\\\"");
    format!(r#"rex.set("resume.trust.drovx_agent", {{ command = {{ "{quoted}", "--session", rex.match.uuid }} }})"#)
}

/// Whether a trust rule in force names the host at `host` (`rex config check`, Rex's own reading
/// of its configuration).
pub fn trust(m: &dyn Machine, host: &str) -> Result<Trust, String> {
    let said = m
        .rex_config(&["check", "--json"])
        .map_err(|e| format!("cannot read Rex's configuration: {e}"))?;
    checked_rule(&said, host)
}

fn checked_rule(said: &str, host: &str) -> Result<Trust, String> {
    let check: serde_json::Value =
        serde_json::from_str(said).map_err(|e| format!("rex config check: {e}"))?;
    let want = serde_json::json!([host, "--session", { "match": "uuid" }]);
    let rules = check["resume_rules"]
        .as_array()
        .ok_or("rex config check reports no resume rules")?;
    let trusted = rules.iter().any(|r| r["rule"]["command"] == want);
    let file = check["path"]
        .as_str()
        .filter(|s| s.starts_with('/') && !s.chars().any(char::is_control))
        .ok_or("rex config check names no absolute init.lua path")?;
    Ok(Trust {
        file: file.to_owned(),
        trusted,
    })
}

/// Never open the reviewed name for writing. Pin its directory, check a private copy with
/// Rex, then rename within the directory. `mv -T` cannot follow a replacement link.
const PREPARE_RELOAD: &str = r#"set -eu
    umask 077
    changed() { echo "Rex configuration changed or is not a regular file. Check $1" >&2; exit 1; }
    cd -P /
    rest=${1#/}; dir=
    while [ "${rest#*/}" != "$rest" ]; do
        part=${rest%%/*}; rest=${rest#*/}; dir=$dir/$part
        if [ "$2" = add ] && [ ! -e "./$part" ]; then mkdir "./$part"; fi
        cd -P "./$part"
        [ "$(pwd -P)" = "$dir" ] || changed "$1"
    done
    name=./$rest
    [ ! -L "$name" ] || changed "$1"
    if [ "$2" = verify ]; then [ -f "$name" ] || changed "$1"; exit 0; fi

    tmp=$(mktemp -d ./.drovx-rex.XXXXXXXX)
    trap 'rm -f "$tmp/init.lua"; rmdir "$tmp"' EXIT
    stamp() { LC_ALL=C stat -c '%d:%i:%f:%s:%z' "$1"; }
    old=
    if [ -e "$name" ]; then
        [ -f "$name" ] && [ -w "$name" ] || changed "$1"
        old=$(stamp "$name")
        cp -P --preserve=mode,ownership,xattr "$name" "$tmp/init.lua"
        [ ! -L "$tmp/init.lua" ] && [ -f "$tmp/init.lua" ] || changed "$1"
    fi
    printf '%s' "$3" >> "$tmp/init.lua"
    candidate=$(stamp "$tmp/init.lua")
    printf '%s\n' "$dir/${tmp#./}/init.lua"
    PATH="$PATH:$HOME/.local/bin" rex config check "$tmp/init.lua" --json </dev/null || {
        echo 'Rex rejected the proposed configuration. The original file was not changed.' >&2; exit 1
    }
    printf '\0'
    IFS= read -r action
    [ "$action" = publish ] || exit 0
    [ "$(stamp "$tmp/init.lua")" = "$candidate" ] || changed "$1"
    parent=${dir:-/}
    [ "$(cd -P "$parent" && pwd -P)" = "$parent" ] && [ "$parent" -ef . ] || changed "$1"
    if [ -n "$old" ]; then
        [ "$(stamp "$name")" = "$old" ] || changed "$1"
        mv -fT "$tmp/init.lua" "$name"
    else
        mv -nT "$tmp/init.lua" "$name"
        [ ! -e "$tmp/init.lua" ] || changed "$1"
    fi"#;

/// Keep the candidate and directory pinned in one shell until we have checked Rex's
/// effective command. The NUL ends the JSON; only an explicit publish releases the rename.
fn publish(m: &dyn Machine, o: &Offer, lines: &str) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let mut child = m
        .command(PREPARE_RELOAD, &[&o.file, "add", lines])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run command: {e}"))?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    // Drain stderr concurrently, including when the configuration check fails early.
    std::thread::scope(|scope| {
        let check = scope.spawn(move || {
            let mut bytes = Vec::new();
            BufReader::new(output)
                .read_until(0, &mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.pop() != Some(0) {
                return Err("Incomplete Rex configuration check".into());
            }
            let report = String::from_utf8(bytes).map_err(|e| e.to_string())?;
            let (path, json) = report.split_once('\n').ok_or("Missing candidate path")?;
            let checked = checked_rule(json, &o.host);
            let ok = checked.as_ref().is_ok_and(|t| t.file == path && t.trusted);
            input
                .write_all(if ok { b"publish\n" } else { b"cancel\n" })
                .map_err(|e| e.to_string())?;
            checked?;
            if !ok {
                return Err("Rex does not enable the reviewed rule in the proposed file.".into());
            }
            Ok(())
        });
        finish(child)?;
        check.join().unwrap()
    })
}

/// A reload-only retry must never write, even if the rule has since disappeared.
pub fn prepare_reload(m: &dyn Machine, o: &Offer, reload_only: bool) -> Result<(), String> {
    let now = trust(m, &o.host)?;
    if now.file != o.file {
        return Err("Rex's configuration path changed. Review the new file first.".into());
    }
    if reload_only && !now.trusted {
        return Err("The rule is no longer in the file. Review it again before adding it.".into());
    }
    if now.trusted {
        m.sh(PREPARE_RELOAD, &[&o.file, "verify"], None).map(drop)
    } else {
        let lines = format!(
            "\n-- drovx: after a restart, Rex runs drovx's agent host again in its agent panes, on their conversations.\n{}\n",
            o.line
        );
        publish(m, o, &lines)
    }
    .map_err(|e| format!("cannot prepare {} for reload: {e}", o.file))
}

/// The offer to add the trust rule: for the host at `host`, to Rex's configuration `file`, the
/// line itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub host: String,
    pub file: String,
    pub line: String,
}

/// The offer to add the trust rule, unless one is in force or Leo said no to it for this install
/// path (kept in `declined`).
pub fn offer(trust: &Trust, host: &str, declined: &Path) -> Option<Offer> {
    if trust.trusted {
        return None;
    }
    let file = &trust.file;
    if std::fs::read_to_string(declined).is_ok_and(|no| no.lines().any(|path| path == host)) {
        return None;
    }
    Some(Offer { host: host.into(), file: file.clone(), line: trust_line(host) })
}

/// Remembers that Leo does not want the trust rule for the host at `host` (in `declined`).
pub fn decline(host: &str, declined: &Path) -> Result<(), String> {
    use std::io::Write;
    let save = || -> std::io::Result<()> {
        if let Some(dir) = declined.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Older clients wrote a single path without a final newline.
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(declined)?;
        if file.metadata()?.len() > 0 {
            writeln!(file)?;
        }
        write!(file, "{host}")
    };
    save().map_err(|e| format!("Cannot remember the refusal: {e}"))
}

/// Makes the Rex server read its configuration again.
pub fn reload(m: &dyn Machine, socket: Option<&str>) -> Result<(), String> {
    let result = match socket {
        Some(path) => m.rex_config(&["reload", "--server", &format!("unix://{path}")]),
        None => m.rex_config(&["reload"]),
    };
    result
        .map(|_| ())
        .map_err(|e| format!("rex config reload: {e}"))
}

/// What the host at `program` (on this machine) says it is: `drovx-agent-host 0.2.0 (v0.2.0)`.
fn version(program: &Path) -> Result<String, String> {
    let out = std::process::Command::new(program).arg("--version").output().map_err(|e| format!("cannot run {}: {e}", program.display()))?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() || said.is_empty() {
        return Err(format!("{} --version said nothing ({})", program.display(), out.status));
    }
    Ok(said)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// A folder of its own for one test.
    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("drovx-install-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A stand-in for the host drovx carries, saying it is `version`.
    fn carried(dir: &Path, version: &str) -> PathBuf {
        let path = dir.join("carried/drovx-agent-host");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_program(&path, &format!("#!/bin/sh\necho 'drovx-agent-host {version}'\n"));
        path
    }

    /// Writes a program for a test to run, by a child process: a file the tests' own process
    /// held open for writing could leak into a command another test starts meanwhile, and running
    /// it would then fail ("Text file busy").
    pub fn write_program(path: &Path, script: &str) {
        let r = run(std::process::Command::new("sh").args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"]).arg(path), Some(script.as_bytes()));
        r.unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
    }

    /// The machine, with its data folder in `dir/data`.
    fn machine(dir: &Path) -> Local {
        Local { env: vec![("XDG_DATA_HOME".into(), dir.join("data").display().to_string())] }
    }

    #[test]
    fn a_machine_without_the_host_gets_a_copy_in_its_data_folder() {
        let dir = temp("fresh");
        let host = carried(&dir, "0.3.0 (v0.3.0)");
        let installed = install(&machine(&dir), &host).unwrap();
        assert_eq!(installed, dir.join("data/drovx/drovx-agent-host").display().to_string());
        assert_eq!(std::fs::read(&installed).unwrap(), std::fs::read(&host).unwrap());
        let mode = std::fs::metadata(&installed).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "it runs");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn inode(path: &str) -> u64 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).unwrap().ino()
    }

    #[test]
    fn a_copy_of_the_same_version_stays_and_another_version_is_replaced() {
        let dir = temp("update");
        let m = machine(&dir);
        let installed = install(&m, &carried(&dir, "0.3.0 (v0.3.0)")).unwrap();
        let first = inode(&installed);
        assert_eq!(install(&m, &carried(&dir, "0.3.0 (v0.3.0)")).unwrap(), installed);
        assert_eq!(inode(&installed), first, "an up-to-date copy is not rewritten");
        let newer = carried(&dir, "0.4.0 (v0.4.0)");
        assert_eq!(install(&m, &newer).unwrap(), installed);
        assert_ne!(inode(&installed), first, "another version is replaced");
        assert_eq!(std::fs::read(&installed).unwrap(), std::fs::read(&newer).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The machine with its Rex configuration in `dir/rex/init.lua`; `None` when there is no
    /// `rex` to check it with.
    fn with_rex(dir: &Path) -> Option<Local> {
        let found = std::process::Command::new("rex").arg("version").output().is_ok_and(|o| o.status.success());
        if !found {
            eprintln!("no rex on the PATH: skipped");
            return None;
        }
        let mut m = machine(dir);
        m.env.push(("REX_CONFIG".into(), dir.join("rex/init.lua").display().to_string()));
        Some(m)
    }

    #[test]
    fn the_trust_rule_is_missing_until_added_once_for_this_hosts_path() {
        let dir = temp("trust");
        let Some(m) = with_rex(&dir) else { return };
        let host = "/home/you/.local/share/drovx/drovx-agent-host";
        let file = dir.join("rex/init.lua").display().to_string();
        let before = trust(&m, host).unwrap();
        assert_eq!(before.file, file);
        let o = offer(&before, host, &dir.join("declined")).unwrap();
        prepare_reload(&m, &o, false).unwrap();
        assert!(trust(&m, host).unwrap().trusted);
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains(&trust_line(host)), "{written}");
        prepare_reload(&m, &o, false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), written, "never twice");
        assert!(!trust(&m, "/elsewhere/drovx-agent-host").unwrap().trusted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lua_return_cannot_break_or_silently_skip_the_restart_rule() {
        let dir = tempfile::tempdir().unwrap();
        let Some(m) = with_rex(dir.path()) else {
            return;
        };
        let file = dir.path().join("rex/init.lua");
        std::fs::create_dir(file.parent().unwrap()).unwrap();
        let host = "/opt/fixture/drovx-agent-host";
        for (lua, reason) in [
            ("return;\n", "Rex rejected"),
            ("do return end\n", "does not enable"),
        ] {
            std::fs::write(&file, lua).unwrap();
            let before = trust(&m, host).unwrap();
            let o = offer(&before, host, &dir.path().join("declined")).unwrap();
            let error = prepare_reload(&m, &o, false).unwrap_err();
            assert!(error.contains(reason), "{error}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), lua);
        }
    }

    #[test]
    fn the_trust_line_names_the_hosts_absolute_path_and_a_conversation() {
        assert_eq!(
            trust_line("/home/you/.local/share/drovx/drovx-agent-host"),
            r#"rex.set("resume.trust.drovx_agent", { command = { "/home/you/.local/share/drovx/drovx-agent-host", "--session", rex.match.uuid } })"#
        );
    }

    #[test]
    fn the_offer_stands_until_leo_says_no_to_it_for_this_install_path() {
        let dir = temp("offer");
        let declined = dir.join("state/rex-trust-declined");
        let (host, file) = ("/home/you/.local/share/drovx/drovx-agent-host", "/home/you/.config/rex/init.lua");
        let missing = Trust {
            file: file.into(),
            trusted: false,
        };
        let o = offer(&missing, host, &declined).expect("offered");
        assert_eq!((o.host.as_str(), o.file.as_str(), o.line), (host, file, trust_line(host)));
        let trusted = Trust {
            file: file.into(),
            trusted: true,
        };
        assert_eq!(offer(&trusted, host, &declined), None);
        decline(host, &declined).unwrap();
        assert_eq!(offer(&missing, host, &declined), None, "a no is remembered");
        assert!(offer(&missing, "/opt/drovx/drovx-agent-host", &declined).is_some(), "a new install path is offered again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_host_that_cannot_be_installed_says_why() {
        let dir = temp("fails");
        std::fs::write(dir.join("data"), "a file where the folder should be").unwrap();
        let why = install(&machine(&dir), &carried(&dir, "0.3.0")).unwrap_err();
        assert!(why.contains("cannot install the agent host"), "{why}");
        let why = install(&machine(&dir), &dir.join("missing/drovx-agent-host")).unwrap_err();
        assert!(why.contains("missing/drovx-agent-host"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
