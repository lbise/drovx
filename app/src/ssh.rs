//! Saved OpenSSH destinations. Authentication, keys and jump hosts belong in ~/.ssh/config.
mod host_key;
mod restart;
use crate::install::{self, Machine};
use host_key::{Failure, Prompt};
pub use restart::Setup;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Host {
    pub target: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub port: String,
    #[serde(default)]
    pub socket: String,
    #[serde(default)]
    pub startup: bool,
}

impl Host {
    pub fn address(&self) -> String {
        if self.port.is_empty() { self.target.clone() } else { format!("{}:{}", self.target, self.port) }
    }
}

pub fn hosts(value: &serde_json::Value) -> Result<Vec<Host>, &'static str> {
    let mut hosts = Vec::<Host>::deserialize(value).map_err(|_| "Expected a list of SSH hosts.")?;
    for (i, h) in hosts.iter().enumerate() {
        if h.target.is_empty()
            || h.target.starts_with('-')
            || h.target.len() > 160
            || !h.target.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_@".contains(&b))
            || h.target.split('@').any(str::is_empty)
            || h.target.matches('@').count() > 1
        {
            return Err("Enter an SSH alias, hostname or user@hostname, without options.");
        }
        if !h.port.is_empty() && (!h.port.bytes().all(|b| b.is_ascii_digit()) || !h.port.parse::<u16>().is_ok_and(|p| p > 0)) {
            return Err("Use a port from 1 to 65535, or leave it blank.");
        }
        if !h.socket.is_empty() && !socket_path(&h.socket) {
            return Err("Use an absolute Rex socket path without : or %, or leave it blank.");
        }
        if hosts[..i].iter().any(|other| other.target == h.target) {
            return Err("That host is already saved. Use a different SSH alias.");
        }
    }
    for h in &mut hosts {
        h.nickname = h.nickname.trim().to_owned();
    }
    Ok(hosts)
}

fn socket_path(path: &str) -> bool {
    path.starts_with('/') && !path.contains([':', '%']) && !path.chars().any(char::is_control)
}

/// The UI only deals in stable local paths. One worker owns the SSH connection, restores
/// its forwards after a drop, and installs the carried host on demand, never on the UI thread.
pub struct Tunnel {
    pub host: Host,
    dir: PathBuf,
    requests: Sender<Request>,
    pub updates: Receiver<Update>,
    pub setup: std::sync::Arc<Setup>,
    agents: HashSet<String>,
    pub status: String,
    pub blocked: bool,
    pub prompt: Option<Prompt>,
}

enum Request {
    Accept,
    Agents(HashSet<String>),
    Install(PathBuf),
    Restart(String, bool),
    Skills(crate::skills::Op, rune_psychoscript::Completer),
}

pub enum Update {
    HostKey(Result<Prompt, String>),
    Status(String, Option<HashMap<String, String>>),
    Installed(Result<String, String>),
    Restart(serde_json::Value),
}

impl Tunnel {
    #[cfg(test)]
    pub fn stub(host: Host) -> Self {
        Self {
            host,
            dir: PathBuf::new(),
            requests: mpsc::channel().0,
            setup: std::sync::Arc::new(Setup::new(mpsc::channel().0)),
            updates: mpsc::channel().1,
            agents: HashSet::new(),
            status: String::new(),
            blocked: false,
            prompt: None,
        }
    }

    pub fn open(host: Host, wake: rune::Waker) -> Result<Self, String> {
        let tmp = socket_dir()?;
        let dir = tmp.path().to_owned();
        let (requests, rx) = mpsc::channel();
        let (tx, updates) = mpsc::channel();
        let config = host.clone();
        std::thread::spawn(move || {
            let send = |update| {
                let _ = tx.send(update);
                wake();
            };
            let mut agents = HashSet::new();
            let remote = Remote(tmp.path());
            loop {
                let mut offer = None;
                let retry = match remote.session(&config, &rx, &mut agents, &send) {
                    Ok(()) => break,
                    Err(Failure::Retry(e)) => {
                        send(Update::Status(format!("{e} Retrying…"), None));
                        true
                    }
                    Err(Failure::Key(log, master)) => {
                        match host_key::scan(&config, &log, master) {
                            Ok(key) => {
                                send(Update::HostKey(Ok(Prompt::new(&key))));
                                offer = Some(key);
                            }
                            Err(e) => send(Update::HostKey(Err(e))),
                        }
                        false
                    }
                };
                loop {
                    // A key refusal pauses automatic retries until approval or detach.
                    let request = if retry {
                        rx.recv_timeout(Duration::from_secs(3))
                    } else {
                        rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    };
                    match request {
                        Ok(Request::Accept) => {
                            if let Some(key) = offer.take() {
                                send(Update::Status("Checking SSH host key…".into(), None));
                                match host_key::trust(&key) {
                                    Ok(()) => break,
                                    Err(e) => send(Update::HostKey(Err(e))),
                                }
                            }
                        }
                        Ok(Request::Agents(next)) => agents = next,
                        Ok(Request::Install(_)) => send(Update::Installed(Err(
                            "SSH disconnected. Try New agent again.".into(),
                        ))),
                        Ok(Request::Restart(..)) => {} // Offers expire with the SSH session.
                        Ok(Request::Skills(_, done)) => crate::host::settle_skills(done, Err("SSH disconnected. Try again once it reconnects.".into())),
                        Err(RecvTimeoutError::Disconnected) => return,
                        Err(RecvTimeoutError::Timeout) => break,
                    }
                }
            }
        });
        Ok(Self {
            host,
            dir,
            setup: std::sync::Arc::new(Setup::new(requests.clone())),
            requests,
            updates,
            agents: HashSet::new(),
            status: "Connecting over SSH…".into(),
            blocked: false,
            prompt: None,
        })
    }

    pub fn accept(&mut self, id: &str) {
        if self.prompt.as_ref().is_some_and(|p| p.id == id) {
            self.prompt = None;
            let _ = self.requests.send(Request::Accept);
        }
    }

    pub fn endpoint(&self) -> String {
        format!("unix://{}/rex", self.dir.display())
    }

    pub fn socket(&self, block: &str) -> Option<PathBuf> {
        self.agents.contains(block).then(|| self.dir.join(format!("agent-{}", block.trim_start_matches("block:"))))
    }

    pub fn forward(&mut self, mut agents: HashSet<String>) {
        // Never let server-supplied block IDs name paths outside our socket directory.
        agents.retain(|b| {
            let id = b.trim_start_matches("block:");
            !id.is_empty() && id.len() <= 64 && id.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'-' || v == b'_')
        });
        if agents != self.agents {
            self.agents = agents;
            let _ = self.requests.send(Request::Agents(self.agents.clone()));
        }
    }

    pub fn install(&self) {
        let _ = self.requests.send(Request::Install(install::carried()));
    }

    /// Looks at or sets up the host's agent skills (`skills.rs`), on the SSH worker.
    pub fn skills(&self, op: crate::skills::Op, done: rune_psychoscript::Completer) {
        if let Err(mpsc::SendError(Request::Skills(_, done))) = self.requests.send(Request::Skills(op, done)) {
            crate::host::settle_skills(done, Err("SSH is not running.".into()));
        }
    }
}

fn socket_dir() -> Result<tempfile::TempDir, String> {
    // Short paths (sockaddr_un), private even when several clients use the same alias.
    tempfile::Builder::new().prefix("drovx-").permissions(std::fs::Permissions::from_mode(0o700)).tempdir_in("/tmp").map_err(|e| e.to_string())
}

/// CLI operations share a private connection through confirmation and application.
/// No Rex discovery or forwards: even a machine without Rex can be set up.
pub fn with_machine<T>(host: &Host, run: impl FnOnce(&dyn Machine) -> Result<T, String>) -> Result<T, String> {
    let tmp = socket_dir()?;
    let remote = Remote(tmp.path());
    let _master = remote.master(host, None).map_err(Failure::into_message)?;
    run(&remote)
}

// Stable across retries and explicit detach/reattach, but not across drovx
// processes, aliases or changes to the configured port or Rex socket.
fn x11_command(host: &Host) -> String {
    static INSTANCE: std::sync::LazyLock<RandomState> = std::sync::LazyLock::new(RandomState::new);
    let owner = INSTANCE.hash_one((&host.target, &host.port, &host.socket));
    let script = quote(include_str!("x11.py"));
    // Missing Python, no forward or a busy endpoint: keep the ordinary tunnel.
    format!(r#"python3 -I -c {script} {owner} 2>/dev/null || exec sh -c '
        printf "\ndrovx-x11\n\n\n"
        exec cat >/dev/null
    '"#)
}

fn x11_env(stream: &UnixStream, master: &mut Child, log: &Path) -> Option<HashMap<String, String>> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut lines = BufReader::new(stream.take(8192)).lines();
    loop {
        match lines.next()?.ok()?.as_str() {
            "drovx-x11?" => break,
            "drovx-x11" => return None,
            _ => {}
        }
    }
    // DISPLAY may already name somebody else's login when sshd refuses X11.
    // Only the local OpenSSH client can confirm this master's request succeeded.
    // Keep the cursor at the end of the pre-probe log. A login hook might
    // already have opened an X11 channel with the same source port.
    let mut log = std::fs::File::open(log).ok()?;
    let mut prior = String::new();
    log.read_to_string(&mut prior).ok()?;
    let accepted = prior.lines().any(|line| {
        line.starts_with("debug2: clientloop.c:client_status_confirm():")
            && line.contains(&format!("(pid={}): X11 forwarding request accepted on channel ", master.id()))
    });
    if !accepted { return None }
    let pid = master.id();
    let input = master.stdin.as_mut()?;
    input.write_all(b"+").ok()?;
    // Acceptance alone doesn't identify the port. A login wrapper can restore
    // another login's DISPLAY before starting the shell. Match the empty probe
    // to the X11 channel opened by this master before authorizing the relay.
    let origin = lines.next()?.ok()?;
    let request = format!("(pid={pid}): client_request_x11: request from {origin}");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut fresh = String::new();
    loop {
        log.read_to_string(&mut fresh).ok()?;
        if fresh.lines().any(|line| {
            line.starts_with("debug1: clientloop.c:client_request_x11():") && line.ends_with(&request)
        }) { break }
        if Instant::now() >= deadline { return None }
        std::thread::sleep(Duration::from_millis(25));
    }
    input.write_all(b"+").ok()?;
    if lines.next()?.ok()? != "drovx-x11" { return None }
    let display = lines.next()?.ok()?;
    let authority = lines.next()?.ok()?;
    let (number, screen) = display.strip_prefix("unix:")?.split_once('.')?;
    if number.parse::<u32>().is_err() || screen.parse::<u16>().is_err() || !authority.starts_with("/tmp/drovx-x11-") {
        return None;
    }
    Some(HashMap::from([("DISPLAY".into(), display), ("XAUTHORITY".into(), authority)]))
}

#[cfg(test)]
#[test]
fn x11_follows_the_live_master_only_on_opted_in_hosts() {
    if let Some(dir) = std::env::var_os("DROVX_TEST_X11") {
        let remote = Remote(Path::new(&dir));
        use std::net::TcpListener;
        use std::os::linux::net::SocketAddrExt;

        let mut original = None;
        let mut occupied = Vec::new();
        for target in ["on", "off", "refused", "desktop", "stale", "other", "missing", "relative", "stalled", "old", "lost", "on"] {
            let host = Host { target: target.into(), nickname: String::new(), port: String::new(), socket: "/rex".into(), startup: false };
            // Keep the old port occupied. A stale route won't reach this listener.
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::fs::write(remote.0.join("display"), format!("localhost:{}.0", port - 6000)).unwrap();
            // Only this master's own listener produces a matching X11 channel
            // report. "other" has a valid DISPLAY and cookie before shell startup.
            if matches!(target, "on" | "relative" | "missing") {
                let server = listener.try_clone().unwrap();
                let dir = remote.0.to_owned();
                std::thread::spawn(move || {
                    let (_probe, peer) = server.accept().unwrap();
                    let pid = std::fs::read_to_string(dir.join("control")).unwrap();
                    let mut log = std::fs::OpenOptions::new().append(true).open(dir.join("ssh.log")).unwrap();
                    writeln!(log, "debug1: clientloop.c:client_request_x11():1 (pid={pid}): client_request_x11: request from {} {}", peer.ip(), peer.port()).unwrap();
                });
            }
            let (keep, requests) = mpsc::channel();
            if target == "lost" {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(5));
                    drop(keep);
                });
            } else {
                drop(keep);
            }
            let (tx, rx) = mpsc::channel();
            let result = remote.session(&host, &requests, &mut HashSet::new(), &|update| {
                let Update::Status(status, vars) = update else { panic!("missing status") };
                assert!(status.is_empty());
                assert_eq!(vars.is_some(), matches!(target, "on" | "relative" | "lost"), "{target}");
                if target == "lost" { return }
                if let Some(vars) = &vars {
                    let number = vars["DISPLAY"].strip_prefix("unix:").unwrap().strip_suffix(".0").unwrap();
                    let addr = std::os::unix::net::SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{number}")).unwrap();
                    let mut client = UnixStream::connect_addr(&addr).unwrap();
                    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                    let server = listener.try_clone().unwrap();
                    std::thread::spawn(move || {
                        let (mut stream, _) = server.accept().unwrap();
                        stream.write_all(b"ok").unwrap();
                    });
                    let mut buf = [0; 2];
                    client.read_exact(&mut buf).unwrap();
                    assert_eq!(&buf, b"ok");
                }
                tx.send(vars).unwrap();
            });
            if target == "lost" {
                assert!(result.is_err(), "a dead relay must end the session even if ssh is still alive");
                continue;
            }
            result.unwrap();
            if let Some(vars) = rx.try_recv().unwrap() {
                let path = Path::new(&vars["XAUTHORITY"]);
                // The relay unlinks auth before removing its directory. Wait for both
                // before recreating a stale authority, or the final rmdir can race us.
                let dir = path.parent().unwrap();
                for _ in 0..100 {
                    if !dir.exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(!path.exists() && !dir.exists());
                if target == "on" {
                    if original.is_none() {
                        // Simulate SIGKILL leaving a stale private authority.
                        std::fs::create_dir_all(dir).unwrap();
                        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
                        std::fs::write(path, "stale").unwrap();
                    }
                    assert_eq!(original.get_or_insert(vars.clone()), &vars);
                    occupied.push(listener);
                } else {
                    assert_ne!(original.as_ref().unwrap()["DISPLAY"], vars["DISPLAY"]);
                }
            }
        }
        return;
    }

    let dir = socket_dir().unwrap();
    install::tests::write_program(&dir.path().join("xauth"), r#"#!/bin/sh
        test "$1" = -i || exit 1
        case "$2" in
            list) test "$XAUTHORITY" != /missing || exit 1
                  echo "fake MIT-MAGIC-COOKIE-1 00000000000000000000000000000000";;
            -f) cat > "$3";;
        esac"#);
    install::tests::write_program(&dir.path().join("ssh"), r#"#!/bin/sh
        for command do :; done
        case "$1" in
            -G) case " $* " in
                *" -- off "*) echo 'forwardx11 no';;
                *" -- stalled "*) sleep 5; echo 'forwardx11 yes';;
                *) echo 'forwardx11 yes';;
            esac;;
            -T)
                printf %s "$$" > "$4"
                export XAUTHORITY="/remote/auth file" DISPLAY="$(cat "$DROVX_TEST_X11/display")"
                case " $* " in
                    *" -- refused "*) exec sh -c "$command";;
                esac
                echo "debug2: clientloop.c:client_status_confirm():839 (pid=$$): X11 forwarding request accepted on channel 0" >&2
                case " $* " in
                    *" -- old "*|*" -- lost "*)
                        channel="debug1: clientloop.c:client_request_x11():1 (pid=$$): client_request_x11: request from 127.0.0.1 12345"
                        case " $* " in *" -- old "*) echo "$channel" >&2;; esac
                        printf "\ndrovx-x11?\n"
                        dd bs=1 count=1 >/dev/null 2>&1
                        case " $* " in *" -- lost "*) echo "$channel" >&2;; esac
                        printf "127.0.0.1 12345\ndrovx-x11\nunix:1234567890.0\n/tmp/drovx-x11-test/auth\n"
                        dd bs=1 count=2 >/dev/null 2>&1
                        printf '!'
                        exec cat >/dev/null;;
                    *" -- desktop "*) export DISPLAY=:0;;
                    *" -- stale "*) unset DISPLAY; command="export DISPLAY=localhost:10.0; $command";;
                    *" -- missing "*) export XAUTHORITY=/missing;;
                    *" -- relative "*) cd /tmp; export XAUTHORITY="auth file";;
                esac
                echo "login banner"
                exec sh -c "$command";;
            *) case " $* " in *" -O forward "*) exit 0;; *) printf /remote/agents;; esac;;
        esac"#);
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
        .env("DROVX_TEST_X11", dir.path())
        .env("DISPLAY", ":0")
        .status().unwrap();
    assert!(status.success());
}

struct Master(Child);

impl Drop for Master {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Remote<'a>(&'a Path);

/// Run the real SSH Machine with a stand-in for ssh that hands the quoted command and
/// stdin to a shell in a different home. Give only the test child this PATH.
#[cfg(test)]
#[test]
fn skills_on_a_remote_machine() {
    use crate::skills::{self, Op};

    if let Some(home) = std::env::var_os("DROVX_TEST_FAKE_REMOTE") {
        let remote = Remote(Path::new(&home));
        let mut host = Host { target: "user@lab".into(), nickname: String::new(), port: "2200".into(), socket: String::new(), startup: false };
        let preview = skills::run(&remote, &host.address(), &Op::Preview).unwrap();
        assert_eq!(Path::new(&preview.home), Path::new(&home));
        let file = Path::new(&home).join(".agents/skills/drovx-ui/SKILL.md");
        assert!(!file.exists());
        // Same alias, home and operations, but another port can mean another machine.
        host.port = "2201".into();
        let next = skills::run(&remote, &host.address(), &Op::Preview).unwrap();
        assert_eq!(preview.approval.changes, next.approval.changes);
        assert!(skills::run(&remote, &host.address(), &Op::Setup(preview.approval)).is_err());
        assert!(!file.exists());
        let result = skills::run(&remote, &host.address(), &Op::Setup(next.approval)).unwrap();
        assert!(result.failed.is_empty(), "{result:?}");
        assert_eq!(std::fs::read_to_string(file).unwrap(), skills::CARRIED);
        assert!(skills::run(&remote, &host.address(), &Op::Preview).unwrap().approval.changes.is_empty());
        return;
    }
    fake_remote();
}

#[cfg(test)]
fn fake_remote() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("host's home");
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for tool in [
        "sh", "cat", "chmod", "cmp", "cp", "head", "ln", "mkdir", "mktemp", "mv", "rm", "rmdir",
        "stat",
    ] {
        std::os::unix::fs::symlink(Path::new("/usr/bin").join(tool), bin.join(tool)).unwrap();
    }
    install::tests::write_program(
        &bin.join("ssh"),
        r#"#!/bin/sh
        case "$1:$2" in
          -G:*) exit 0 ;;
          -T:-M) : > "$4"; read line; exit ;;
        esac
        [ "$6" = -O ] && exit 0
        for command do :; done
        export HOME="$DROVX_TEST_FAKE_REMOTE"
        if [ -f "$HOME/relocated" ]; then export XDG_DATA_HOME="$HOME/other data"; fi
        exec sh -c "$command""#,
    );
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env_clear()
        .env("PATH", bin)
        .env("HOME", dir.path())
        .env("DROVX_TEST_FAKE_REMOTE", home)
        .status().unwrap();
    assert!(status.success());
    assert!(!dir.path().join(".agents").exists());
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl Machine for Remote<'_> {
    fn rex_config(&self, args: &[&str]) -> Result<String, String> {
        // Use the same PATH as the tunnel's `rex whoami`.
        self.sh(
            r#"PATH="$PATH:$HOME/.local/bin" rex config "$@""#,
            args,
            None,
        )
    }

    fn sh(&self, script: &str, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
        // ssh joins arguments into a single shell command. Quote every word, including
        // absolute paths returned by the other machine.
        let mut command = format!("sh -c {} sh", quote(script));
        for arg in args {
            command.push(' ');
            command.push_str(&quote(arg));
        }
        install::run(self.slave().args(["drovx", &command]), input)
    }
}

impl Remote<'_> {
    fn slave(&self) -> Command {
        let mut cmd = Command::new("ssh");
        // Never fall back to a fresh connection if our private master has gone away.
        cmd.args(["-F", "/dev/null", "-oProxyCommand=false", "-S"]).arg(self.0.join("control"));
        cmd
    }

    fn forward(&self, name: &str, remote: &str, add: bool) -> Result<(), String> {
        let local = self.0.join(name);
        if add {
            let _ = std::fs::remove_file(&local);
        }
        let spec = format!("{}:{remote}", local.display());
        install::run(self.slave().args(["-O", if add { "forward" } else { "cancel" }, "-L", &spec, "drovx"]), None)?;
        Ok(())
    }

    fn master(&self, host: &Host, report: Option<UnixStream>) -> Result<Master, Failure> {
        let control = self.0.join("control");
        let _ = std::fs::remove_file(&control);
        let mut cmd = Command::new("ssh");
        cmd.args(["-T", "-M", "-S"]).arg(&control).args([
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oLogLevel=INFO",
            "-oFingerprintHash=sha256",
            "-oControlPersist=no",
            "-oConnectTimeout=10",
            "-oServerAliveInterval=5",
            "-oServerAliveCountMax=2",
            "-oClearAllForwardings=yes",
            "-oForwardAgent=no",
        ]);
        let port: &[&str] = if host.port.is_empty() {
            &[]
        } else {
            &["-p", &host.port]
        };
        // A remote profile can set DISPLAY even on an alias without forwarding.
        const CONFIRM: &str =
            ",clientloop.c:client_status_confirm():*,clientloop.c:client_request_x11():*";
        let command = x11_command(host);
        // Older OpenSSH clients reject LogVerbose. Probe without reading configuration
        // or contacting the host; missing diagnostics disable offers, not strict SSH.
        let diagnostics = Command::new("ssh")
            .args([
                "-G",
                "-F",
                "/dev/null",
                rex_client::ssh::LOGIN_LOG,
                "--",
                "drovx",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let report = report.filter(|_| diagnostics).filter(|_| {
            // Match exec can block even in config-only mode. Bound the whole process group.
            Command::new("timeout").args(["-k", "1", "3", "ssh", "-G"]).args(cmd.get_args()).args(port).args(["--", &host.target, &command])
                .stderr(Stdio::null()).output()
                .is_ok_and(|out| out.status.success() && out.stdout.split(|b| *b == b'\n').any(|line| line == b"forwardx11 yes"))
        });
        if diagnostics {
            let mut verbose = String::from(rex_client::ssh::LOGIN_LOG);
            if report.is_some() {
                verbose.push_str(CONFIRM);
            }
            cmd.arg(verbose);
        }
        cmd.args(port).args(["--", &host.target]);
        // EOF when drovx exits also ends the master, even on a process::exit.
        let log = self.0.join("ssh.log");
        let err = std::fs::File::create(&log).map_err(|e| e.to_string())?;
        let mut master = Master(
            cmd.arg(if report.is_some() { &command } else { "exec sh -c 'read line'" })
                .stdin(Stdio::piped())
                .stdout(report.map_or_else(Stdio::null, |s| Stdio::from(OwnedFd::from(s))))
                .stderr(err)
                .spawn()
                .map_err(|e| format!("Cannot run ssh: {e}"))?,
        );
        let start = Instant::now();
        while !control.exists() {
            if master.0.try_wait().map_err(|e| e.to_string())?.is_some() {
                let bytes = std::fs::read(log).unwrap_or_default();
                return Err(Failure::login(
                    String::from_utf8_lossy(&bytes).trim().to_owned(),
                    &cmd,
                ));
            }
            if start.elapsed() > Duration::from_secs(15) {
                return Err("SSH timed out.".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(master)
    }

    fn session(&self, host: &Host, rx: &Receiver<Request>, agents: &mut HashSet<String>, send: &impl Fn(Update)) -> Result<(), Failure> {
        let (reader, writer) = std::env::var_os("DISPLAY").filter(|v| !v.is_empty())
            .and_then(|_| UnixStream::pair().ok()).unzip();
        let mut master = self.master(host, writer)?;
        let x11 = reader.as_ref().and_then(|s| x11_env(s, &mut master.0, &self.0.join("ssh.log")));
        let heartbeat = reader.filter(|_| x11.is_some()).map(|mut stream| {
            // Don't depend on the SSH worker finishing a host install. Dropping
            // the sender on detach also closes stdin if ssh hasn't exited yet.
            let (guard, stop) = mpsc::channel::<()>();
            let mut input = master.0.stdin.take().unwrap();
            let task = std::thread::spawn(move || {
                // Active mux forwards can outlive the master login's command.
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut reply = [0];
                while input.write_all(b".").is_ok() && stream.read_exact(&mut reply).is_ok() && reply == *b"." {
                    if stop.recv_timeout(Duration::from_secs(2)) != Err(RecvTimeoutError::Timeout) { break }
                }
            });
            (guard, task)
        });
        let rex = if host.socket.is_empty() {
            let info = self.sh(r#"PATH="$PATH:$HOME/.local/bin" rex whoami --json"#, &[], None)?;
            let json: serde_json::Value = serde_json::from_str(&info).map_err(|e| format!("rex whoami: {e}"))?;
            json["endpoint"].as_str().and_then(|e| e.strip_prefix("unix://")).filter(|p| socket_path(p)).ok_or("Rex did not report a Unix socket.")?.to_owned()
        } else {
            host.socket.clone()
        };
        let base = self.sh(r#"printf '%s' "${XDG_STATE_HOME:-$HOME/.local/state}/drovx/agents""#, &[], None)?;
        if !socket_path(&base) {
            return Err("Invalid remote agent directory.".into());
        }
        self.forward("rex", &rex, true)?;
        send(Update::Status(String::new(), x11));
        let mut forwarded = HashSet::new();
        let mut restart = restart::Restart::new(self, host.address(), &rex);
        loop {
            if heartbeat.as_ref().is_some_and(|(_, task)| task.is_finished()) {
                return Err("SSH display relay disconnected.".into());
            }
            if forwarded != *agents {
                for block in forwarded.symmetric_difference(agents) {
                    let id = block.trim_start_matches("block:");
                    self.forward(&format!("agent-{id}"), &format!("{base}/{id}.sock"), agents.contains(block))?;
                }
                forwarded.clone_from(agents);
            }
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(Request::Accept) => {}
                Ok(Request::Agents(next)) => *agents = next,
                Ok(Request::Install(carried)) => {
                    let installed = install::install(self, &carried);
                    send(Update::Installed(installed.clone()));
                    if let Ok(path) = installed {
                        send(Update::Restart(restart.check(&path)));
                    }
                }
                Ok(Request::Restart(id, yes)) => {
                    if let Some(preview) = restart.answer(&id, yes) {
                        send(Update::Restart(preview));
                    }
                }
                Ok(Request::Skills(op, done)) => crate::host::settle_skills(done, crate::skills::run(self, &host.address(), &op)),
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {
                    if master.0.try_wait().map_err(|e| e.to_string())?.is_some() {
                        return Err("SSH disconnected.".into());
                    }
                }
            }
        }
    }
}
