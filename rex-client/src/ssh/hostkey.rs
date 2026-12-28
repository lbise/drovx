//! OpenSSH decides whether a key is known. Scanning only supplies the fingerprint
//! and bytes that the person can choose to append.
use super::{KeyProblem, LOGIN_LOG, Target, auth_hint, key_problem, last_line};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};

pub const MANUAL: &str =
    "Verify the host key independently, then connect once with ssh in a terminal.";
const FILE_HELP: &str = "Set UserKnownHostsFile to a writable regular file, not a symlink.";

#[derive(Clone, Debug)]
pub struct Offer {
    pub name: String,
    pub key_type: &'static str,
    pub fingerprint: String,
    pub file: PathBuf,
    target: Target,
    master: Vec<OsString>,
    config: Config,
    record: String,
    make_parent: bool,
}

struct Tools<'a> {
    ssh: &'a OsStr,
    keyscan: &'a OsStr,
    keygen: &'a OsStr,
}

fn system_tools() -> Tools<'static> {
    Tools {
        ssh: OsStr::new("ssh"),
        keyscan: OsStr::new("ssh-keyscan"),
        keygen: OsStr::new("ssh-keygen"),
    }
}

async fn output(
    program: &OsStr,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    agent: Option<&Path>,
) -> Result<Output> {
    let mut cmd = tokio::process::Command::new(program);
    super::apply_agent_tokio(&mut cmd, agent);
    tokio::time::timeout(
        Duration::from_secs(15),
        cmd.args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .with_context(|| format!("{} timed out", program.to_string_lossy()))?
    .with_context(|| format!("Couldn't run {}", program.to_string_lossy()))
}

#[derive(Clone, Debug, PartialEq)]
struct Config {
    host: String,
    port: u16,
    alias: Option<String>,
    hash: bool,
    files: String,
    proxied: bool,
    check_host_ip: bool,
    trust_options: Vec<String>,
}

impl Config {
    fn name(&self) -> String {
        if let Some(alias) = &self.alias {
            alias.clone()
        } else if self.port == 22 {
            self.host.clone()
        } else {
            format!("[{}]:{}", self.host, self.port)
        }
    }

    fn file(&self, home: &Path) -> Result<(PathBuf, bool)> {
        ensure!(!self.proxied, "{MANUAL}");
        // A strict unknown-name refusal can precede a conflicting IP check.
        ensure!(
            !self.check_host_ip,
            "CheckHostIP requires verifying the hostname and IP address together. {MANUAL}"
        );
        // ssh -G drops quotes. Only the standard pair is recognizable as a list;
        // e.g. `/known /extra` may be one path, not two absolute paths.
        let first = match self.files.split_once(' ') {
            Some((first, second)) => {
                ensure!(
                    (first == "~/.ssh/known_hosts"
                        || first == home.join(".ssh/known_hosts").as_os_str())
                        && second == format!("{first}2"),
                    "{MANUAL}"
                );
                first
            }
            None => &self.files,
        };
        ensure!(
            !first.contains(char::is_whitespace) && !first.contains(char::is_control),
            "{MANUAL}"
        );
        let file = match first.strip_prefix("~/") {
            Some(relative) => {
                ensure!(home.is_absolute() && !relative.starts_with('/'), "{MANUAL}");
                home.join(relative)
            }
            None => {
                ensure!(first.starts_with('/'), "{FILE_HELP} {MANUAL}");
                PathBuf::from(first)
            }
        };
        let parent = file.parent().context(MANUAL)?;
        let make_parent = home.is_absolute() && parent == home.join(".ssh");
        crate::platform::fs::check_ssh_key_access(&file, make_parent)
            .with_context(|| format!("{FILE_HELP} {MANUAL}"))?;
        Ok((file, make_parent))
    }
}

async fn config(target: &Target, ssh: &OsStr, agent: Option<&Path>) -> Result<Config> {
    let mut args = target.config_options();
    args.extend(["--".into(), target.destination()]);
    config_for(&args, ssh, agent).await
}

async fn config_for(
    args: &[impl AsRef<OsStr>],
    ssh: &OsStr,
    agent: Option<&Path>,
) -> Result<Config> {
    crate::platform::local::require_ssh()?;
    let args = std::iter::once(OsStr::new("-G")).chain(args.iter().map(AsRef::as_ref));
    let result = output(ssh, args, agent).await?;
    ensure!(
        result.status.success(),
        "Couldn't read the OpenSSH configuration"
    );
    let text = std::str::from_utf8(&result.stdout)?;
    let get = |name: &str| {
        text.split('\n')
            .find_map(|line| {
                let (key, value) = line.split_once(' ')?;
                (key == name).then_some(value)
            })
            .filter(|v| !v.is_empty())
    };
    ensure!(
        !matches!(get("stricthostkeychecking"), Some("no" | "false" | "off")),
        "SSH configuration disables strict host key checking. Enable it before using SSH setup."
    );
    Ok(Config {
        host: get("hostname")
            .context("OpenSSH did not report a host name")?
            .to_ascii_lowercase(),
        port: get("port")
            .context("OpenSSH did not report a port")?
            .parse()?,
        alias: get("hostkeyalias").map(str::to_owned),
        hash: get("hashknownhosts") == Some("yes"),
        files: get("userknownhostsfile").unwrap_or_default().into(),
        // `none` disables a proxy, but is a literal HostKeyAlias.
        proxied: ["proxyjump", "proxycommand"]
            .iter()
            .any(|key| get(key).is_some_and(|value| value != "none")),
        check_host_ip: !matches!(get("checkhostip"), Some("no" | "false" | "off")),
        trust_options: text
            .split('\n')
            .filter(|line| {
                matches!(
                    line.split_once(' '),
                    Some((
                        "user"
                            | "globalknownhostsfile"
                            | "knownhostscommand"
                            | "revokedhostkeys"
                            | "verifyhostkeydns"
                            | "hostkeyalgorithms",
                        _
                    ))
                )
            })
            .map(str::to_owned)
            .collect(),
    })
}

pub(super) async fn require_safe_config(target: &Target, agent: Option<&Path>) -> Result<()> {
    config(target, system_tools().ssh, agent).await?;
    Ok(())
}

/// The name OpenSSH uses in known_hosts, including aliases and non-default ports.
pub async fn known_host_name(target: &Target, agent: Option<&Path>) -> Result<String> {
    Ok(config(target, system_tools().ssh, agent).await?.name())
}

/// OpenSSH's negotiated key, not just a key returned by ssh-keyscan.
pub fn presented(stderr: &str) -> Option<(&str, &str)> {
    stderr.lines().find_map(|line| {
        let (_, key) = line
            .strip_prefix("debug1: ")?
            .split_once("Server host key: ")?;
        let (algorithm, fingerprint) = key.split_once(' ')?;
        fingerprint
            .starts_with("SHA256:")
            .then_some((algorithm, fingerprint))
    })
}

/// Two unknown handshakes disagreed; there need not be a saved key to replace.
fn handshake_changed(first: &str, latest: &str) -> String {
    format!(
        "SSH host key changed between attempts. Possible attack!\nFirst attempt: {first}\nLatest attempt: {latest}\nVerify the destination and key independently with the server administrator before retrying in a terminal."
    )
}

pub fn changed_warning(stderr: &str) -> String {
    let fingerprint = presented(stderr)
        .map(|(_, fp)| fp)
        .or_else(|| {
            stderr
                .split_ascii_whitespace()
                .find(|word| word.starts_with("SHA256:"))
        })
        .unwrap_or("Fingerprint unavailable.");
    let advice = if stderr.contains(" revoked by file ")
        || stderr.contains("REVOKED HOST KEY DETECTED")
    {
        "The key is revoked. Ask the server administrator to verify the revocation and install a valid key. Do not remove the revocation."
    } else if stderr.contains("differs from the key for the IP address")
        || stderr.contains("POSSIBLE DNS SPOOFING DETECTED")
    {
        "Verify the hostname, IP address and key with the server administrator before correcting the conflicting known_hosts entry by hand."
    } else {
        "Verify the key with the server administrator. Only after confirming a rotation, replace the old entry in known_hosts by hand and reconnect."
    };
    format!("SSH host key changed or revoked. Possible attack! {fingerprint} {advice}")
}

fn check_args(target: &Target) -> Vec<String> {
    let mut args = target.options();
    args.extend([
        "-oClearAllForwardings=yes".into(),
        "-oLogLevel=INFO".into(),
        "-oFingerprintHash=sha256".into(),
        "-oForwardAgent=no".into(),
        LOGIN_LOG.into(),
        "-T".into(),
        "--".into(),
        target.destination(),
        "true".into(),
    ]);
    args
}

// Match sessiontype/command can change the trust store. Resolve both exact
// invocations again on approval; never infer the store from a shell login.
async fn trust_config(
    target: &Target,
    master: &[OsString],
    ssh: &OsStr,
    agent: Option<&Path>,
) -> Result<Config> {
    let config = config_for(master, ssh, agent).await?;
    ensure!(
        config == config_for(&check_args(target), ssh, agent).await?,
        "SSH checks and the connection use different settings. {MANUAL}"
    );
    Ok(config)
}

/// None means trusted. Only an explicit unknown-key refusal with a fingerprint
/// may produce an offer or allow an append. Never run Rex during these checks.
async fn check(
    target: &Target,
    ssh: &OsStr,
    agent: Option<&Path>,
) -> Result<Option<(String, String)>> {
    let result = output(ssh, check_args(target), agent).await?;
    if result.status.success() {
        return Ok(None);
    }
    let stderr = String::from_utf8_lossy(&result.stderr);
    match key_problem(&stderr) {
        Some(KeyProblem::Changed) => {
            Err(anyhow::Error::new(KeyProblem::Changed).context(changed_warning(&stderr)))
        }
        Some(KeyProblem::Unknown) => {
            let (algorithm, fingerprint) = presented(&stderr).context(MANUAL)?;
            Ok(Some((algorithm.into(), fingerprint.into())))
        }
        None => {
            let detail = last_line(&stderr).unwrap_or_else(|| "SSH check failed.".into());
            if let Some(hint) = auth_hint(&stderr) {
                bail!("{hint} {detail}");
            }
            bail!("{detail}");
        }
    }
}

pub async fn scan(
    target: &Target,
    master: Vec<OsString>,
    first: &str,
    agent: Option<&Path>,
) -> Result<Offer> {
    scan_with(
        target,
        master,
        first,
        &system_tools(),
        &crate::platform::dirs::home(),
        agent,
    )
    .await
}

async fn scan_with(
    target: &Target,
    master: Vec<OsString>,
    first: &str,
    tools: &Tools<'_>,
    home: &Path,
    agent: Option<&Path>,
) -> Result<Offer> {
    let config = trust_config(target, &master, tools.ssh, agent).await?;
    let (file, make_parent) = config.file(home)?;
    // A fresh strict lookup, not a scan or the saved status, grants the offer.
    let (negotiated, expected) = check(target, tools.ssh, agent)
        .await?
        .context("OpenSSH already trusts this host's key.")?;
    if first != expected {
        return Err(
            anyhow::Error::new(KeyProblem::Changed).context(handshake_changed(first, &expected))
        );
    }
    let name = config.name();
    ensure!(
        name.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-[]:%".contains(&c)),
        "{MANUAL}"
    );
    let keys = output(
        tools.keyscan,
        [
            "-T",
            "10",
            "-t",
            "ed25519,ecdsa,rsa",
            "-p",
            &config.port.to_string(),
            "--",
            &config.host,
        ],
        None,
    )
    .await?;
    let keys = std::str::from_utf8(&keys.stdout)?;
    let (algorithm, key_type, key) = [
        ("ssh-ed25519", "ED25519"),
        ("ecdsa-sha2-nistp256", "ECDSA"),
        ("ecdsa-sha2-nistp384", "ECDSA"),
        ("ecdsa-sha2-nistp521", "ECDSA"),
        ("ssh-rsa", "RSA"),
    ]
    .into_iter()
    .find_map(|(algorithm, key_type)| {
        keys.lines().find_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let _ = fields.next()?;
            if algorithm != negotiated || fields.next()? != algorithm {
                return None;
            }
            let key = fields.next()?;
            key.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c))
                .then_some((algorithm, key_type, key))
        })
    })
    .context("OpenSSH could not scan a supported key for this host.")?;
    let record = format!("{name} {algorithm} {key}");
    let scratch = tempfile::tempdir()?;
    let path = scratch.path().join("key");
    std::fs::write(&path, format!("{record}\n"))?;
    let result = output(tools.keygen, [OsStr::new("-lf"), path.as_os_str()], None).await?;
    ensure!(
        result.status.success(),
        "Couldn't read the host key fingerprint."
    );
    let text = std::str::from_utf8(&result.stdout)?;
    let fingerprint = text
        .split_ascii_whitespace()
        .nth(1)
        .filter(|s| s.starts_with("SHA256:"))
        .context("OpenSSH did not report a SHA256 fingerprint")?
        .to_owned();
    ensure!(
        fingerprint == expected,
        "The scanned key differs from the SSH handshake. {MANUAL}"
    );
    let record = if config.hash {
        let result = output(
            tools.keygen,
            [OsStr::new("-H"), OsStr::new("-f"), path.as_os_str()],
            None,
        )
        .await?;
        ensure!(result.status.success(), "Couldn't hash the host name.");
        let hashed = std::fs::read_to_string(path)?;
        let (hashed_name, hashed_key) = hashed
            .trim_end()
            .split_once(' ')
            .context("No hashed host name")?;
        ensure!(
            hashed_name.starts_with("|1|") && hashed_key == format!("{algorithm} {key}"),
            "OpenSSH did not hash this key"
        );
        hashed.trim_end().into()
    } else {
        record
    };
    Ok(Offer {
        name,
        key_type,
        fingerprint,
        file,
        target: target.clone(),
        master,
        config,
        record,
        make_parent,
    })
}

pub async fn trust(offer: &Offer, agent: Option<&Path>) -> Result<()> {
    trust_with(
        offer,
        &system_tools(),
        &crate::platform::dirs::home(),
        agent,
    )
    .await
}

async fn trust_with(
    offer: &Offer,
    tools: &Tools<'_>,
    home: &Path,
    agent: Option<&Path>,
) -> Result<()> {
    let config = trust_config(&offer.target, &offer.master, tools.ssh, agent).await?;
    let (file, _) = config.file(home)?;
    ensure!(
        file == offer.file && config == offer.config && config.name() == offer.name,
        "The SSH configuration changed. Disconnect and check again. {MANUAL}"
    );
    let (_, fingerprint) = check(&offer.target, tools.ssh, agent)
        .await?
        .context("OpenSSH already trusts this host's key.")?;
    ensure!(
        fingerprint == offer.fingerprint,
        "{}",
        handshake_changed(&offer.fingerprint, &fingerprint)
    );
    crate::platform::fs::append_ssh_key(&offer.file, &offer.record, offer.make_parent)
        .with_context(|| {
            format!(
                "Couldn't append the key to {}. {FILE_HELP} {MANUAL}",
                offer.file.display()
            )
        })?;
    if check(&offer.target, tools.ssh, agent)
        .await
        .with_context(|| {
            format!(
                "Appended the key to {}, but OpenSSH's follow-up check failed",
                offer.file.display()
            )
        })?
        .is_some()
    {
        bail!(
            "Appended the key to {}, but OpenSSH still does not trust this host. {MANUAL}",
            offer.file.display()
        );
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    struct Fixture {
        dir: tempfile::TempDir,
        ssh: PathBuf,
        scan: PathBuf,
        keygen: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let script = |name: &str, body: &str| {
                let path = home.join(name);
                fs::write(
                    &path,
                    format!("#!/bin/sh\ncd '{}'\n{body}\n", home.display()),
                )
                .unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                path
            };
            let ssh = script(
                "ssh",
                r#"
case " $* " in
  *" -G "*) cat config; exit 0;;
  *" StrictHostKeyChecking=yes "*) ;;
  *) exit 99;;
esac
if [ -f changed ]; then echo 'REMOTE HOST IDENTIFICATION HAS CHANGED!' >&2; exit 255; fi
if [ -f deny_after_append ] && grep -qs 'ssh-ed25519 cGlu' known; then
  echo 'fixture: Permission denied (publickey).' >&2; exit 255
fi
if [ -f recognized ] && grep -qs 'ssh-ed25519 cGlu' .ssh/known_hosts known; then
  echo 'none tester'; exit 0
fi
echo "debug1: sshconnect.c:verify_host_key():1 (pid=$$): Server host key: ssh-ed25519 SHA256:$(cat fingerprint 2>/dev/null || echo fixture)" >&2
name=fixture
grep -qx 'hostkeyalias none' config && name=none
echo "No ED25519 host key is known for $name and you have requested strict checking." >&2
echo 'Host key verification failed.' >&2
exit 255"#,
            );
            let scan = script(
                "ssh-keyscan",
                r#"
printf '%s\n' "$*" > scanned
echo 'untrusted ssh-rsa b3RoZXI='
echo 'untrusted ssh-ed25519 cGlu'"#,
            );
            let keygen = script(
                "ssh-keygen",
                r#"
case "$1" in
  -lf) echo '256 SHA256:fixture printable (ED25519)';;
  -H) read -r name rest < "$3"; printf '|1|salt|hash %s\n' "$rest" > "$3";;
  *) exit 99;;
esac"#,
            );
            Self {
                dir,
                ssh,
                scan,
                keygen,
            }
        }

        fn tools(&self) -> Tools<'_> {
            Tools {
                ssh: self.ssh.as_os_str(),
                keyscan: self.scan.as_os_str(),
                keygen: self.keygen.as_os_str(),
            }
        }

        fn config(&self, files: &str, extra: &str) {
            fs::write(self.dir.path().join("config"), format!(
                "hostname parsed.example\nport 2201\nstricthostkeychecking ask\ncheckhostip no\nuserknownhostsfile {files}\n{extra}"
            )).unwrap();
        }

        async fn offer(&self) -> Result<Offer> {
            self.offer_for("SHA256:fixture").await
        }

        async fn offer_for(&self, first: &str) -> Result<Offer> {
            let target = Target::parse("ssh://tester@alias").unwrap().unwrap();
            scan_with(
                &target,
                vec!["tester@alias".into(), "command".into()],
                first,
                &self.tools(),
                self.dir.path(),
                None,
            )
            .await
        }

        async fn trust(&self, offer: &Offer) -> Result<()> {
            trust_with(offer, &self.tools(), self.dir.path(), None).await
        }
    }

    #[tokio::test]
    async fn auth_failure_after_append_names_the_modified_file() {
        let f = Fixture::new();
        let known = f.dir.path().join("known");
        f.config(known.to_str().unwrap(), "");
        fs::write(f.dir.path().join("deny_after_append"), "").unwrap();
        let offer = f.offer().await.unwrap();
        let error = format!("{:#}", f.trust(&offer).await.unwrap_err());
        assert!(error.contains(&format!("Appended the key to {}", known.display())));
        assert!(error.contains("Permission denied (publickey)"));
        assert_eq!(
            fs::read_to_string(known).unwrap(),
            "[parsed.example]:2201 ssh-ed25519 cGlu\n"
        );
    }

    #[tokio::test]
    async fn default_alias_hash_and_permissions() {
        let f = Fixture::new();
        f.config(
            "~/.ssh/known_hosts ~/.ssh/known_hosts2",
            "hostkeyalias exact-alias\nhashknownhosts yes\n",
        );
        fs::write(f.dir.path().join("recognized"), "").unwrap();
        let offer = f.offer().await.unwrap();
        assert_eq!(offer.name, "exact-alias");
        assert_eq!(offer.key_type, "ED25519");
        assert_eq!(offer.fingerprint, "SHA256:fixture");
        assert_eq!(
            fs::read_to_string(f.dir.path().join("scanned"))
                .unwrap()
                .trim(),
            "-T 10 -t ed25519,ecdsa,rsa -p 2201 -- parsed.example"
        );
        f.trust(&offer).await.unwrap();
        assert_eq!(
            fs::read_to_string(&offer.file).unwrap(),
            "|1|salt|hash ssh-ed25519 cGlu\n"
        );
        assert_eq!(
            fs::metadata(&offer.file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(offer.file.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert!(
            f.trust(&offer).await.is_err(),
            "a second press must not append"
        );
    }

    #[tokio::test]
    async fn host_key_alias_none_is_a_literal_name() {
        let f = Fixture::new();
        let known = f.dir.path().join("known");
        f.config(
            known.to_str().unwrap(),
            "hostkeyalias none\nproxycommand none\n",
        );
        fs::write(&known, "[parsed.example]:2201 old entry\n").unwrap();
        fs::write(f.dir.path().join("recognized"), "").unwrap();
        let offer = f.offer().await.unwrap();
        assert_eq!(offer.name, "none");
        f.trust(&offer).await.unwrap();
        assert_eq!(
            fs::read_to_string(known).unwrap(),
            "[parsed.example]:2201 old entry\nnone ssh-ed25519 cGlu\n"
        );
    }

    #[tokio::test]
    async fn different_handshakes_stop_before_a_scan_can_return_the_first_key() {
        let f = Fixture::new();
        let known = f.dir.path().join("known");
        f.config(known.to_str().unwrap(), "");
        fs::write(f.dir.path().join("fingerprint"), "different").unwrap();
        let error = f.offer().await.unwrap_err();
        let reason = error.to_string();
        assert!(reason.contains("First attempt: SHA256:fixture"), "{reason}");
        assert!(reason.contains("Latest attempt: SHA256:different"));
        assert!(reason.contains("Possible attack") && reason.contains("independently"));
        assert_eq!(
            error.downcast_ref::<KeyProblem>(),
            Some(&KeyProblem::Changed)
        );
        assert!(!f.dir.path().join("scanned").exists() && !known.exists());
    }

    #[tokio::test]
    async fn rejects_a_different_scan_or_a_new_unknown_key_at_confirmation() {
        let f = Fixture::new();
        let known = f.dir.path().join("known");
        f.config(known.to_str().unwrap(), "");
        let offer = f.offer().await.unwrap();
        fs::write(f.dir.path().join("fingerprint"), "different").unwrap();
        assert!(
            f.offer_for("SHA256:different")
                .await
                .unwrap_err()
                .to_string()
                .contains("differs")
        );
        let error = f.trust(&offer).await.unwrap_err().to_string();
        assert!(error.contains("Possible attack") && error.contains("SHA256:different"));
        assert!(error.contains("SHA256:fixture") && error.contains("independently"));
        assert!(!known.exists());
    }

    #[tokio::test]
    async fn a_changed_destination_or_symlink_cannot_redirect_approval() {
        let f = Fixture::new();
        let known = f.dir.path().join("known");
        f.config(known.to_str().unwrap(), "hostkeyalias fixed\n");
        let offer = f.offer().await.unwrap();
        let path = f.dir.path().join("config");
        let config = fs::read_to_string(&path).unwrap();
        fs::write(&path, config.replace("port 2201", "port 2202")).unwrap();
        assert!(
            f.trust(&offer)
                .await
                .unwrap_err()
                .to_string()
                .contains("configuration changed")
        );
        assert!(!known.exists());
        fs::write(&path, config).unwrap();
        let other = f.dir.path().join("other");
        fs::write(&other, "untouched").unwrap();
        std::os::unix::fs::symlink(&other, &known).unwrap();
        for error in [
            f.offer().await.unwrap_err(),
            f.trust(&offer).await.unwrap_err(),
        ] {
            let reason = format!("{error:#}");
            assert!(
                reason.contains("UserKnownHostsFile") && reason.contains("terminal"),
                "{reason}"
            );
        }
        assert_eq!(fs::read_to_string(other).unwrap(), "untouched");
        fs::remove_file(&known).unwrap();
        fs::create_dir(&known).unwrap();
        let reason = f.offer().await.unwrap_err().to_string();
        assert!(reason.contains("UserKnownHostsFile") && reason.contains("terminal"));
    }

    #[tokio::test]
    async fn only_offer_when_this_process_can_update_the_store() {
        // Root can bypass the permission checks this fixture exercises.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let f = Fixture::new();
        let store = f.dir.path().join("store");
        fs::create_dir(&store).unwrap();
        let known = store.join("known");
        f.config(known.to_str().unwrap(), "");
        let offer = f.offer().await.unwrap();
        assert!(!known.exists());
        fs::write(&known, "old entry").unwrap();
        // Group bits allow both operations; the owner's bits deny one.
        for mode in [0o460, 0o260] {
            fs::set_permissions(&known, fs::Permissions::from_mode(mode)).unwrap();
            assert!(
                f.offer()
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("UserKnownHostsFile")
            );
            assert!(f.trust(&offer).await.is_err());
        }
        fs::set_permissions(&known, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(fs::read_to_string(&known).unwrap(), "old entry");
        fs::remove_file(&known).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o570)).unwrap();
        assert!(
            f.offer()
                .await
                .unwrap_err()
                .to_string()
                .contains("UserKnownHostsFile")
        );
        assert!(f.trust(&offer).await.is_err());
        assert!(!known.exists());
    }

    #[tokio::test]
    async fn custom_append_and_immediate_checks() {
        let f = Fixture::new();
        let known = f.dir.path().join("known");
        f.config(known.to_str().unwrap(), "");
        fs::write(&known, "# do not replace me").unwrap();
        let offer = f.offer().await.unwrap();
        assert_eq!(offer.name, "[parsed.example]:2201");
        fs::write(f.dir.path().join("changed"), "").unwrap();
        assert_eq!(
            f.trust(&offer)
                .await
                .unwrap_err()
                .downcast_ref::<KeyProblem>(),
            Some(&KeyProblem::Changed)
        );
        assert_eq!(fs::read_to_string(&known).unwrap(), "# do not replace me");
        fs::remove_file(f.dir.path().join("changed")).unwrap();
        let error = f.trust(&offer).await.unwrap_err().to_string();
        assert!(error.contains(known.to_str().unwrap()) && error.contains("still does not trust"));
        assert_eq!(
            fs::read_to_string(&known).unwrap(),
            "# do not replace me\n[parsed.example]:2201 ssh-ed25519 cGlu\n"
        );
    }

    #[tokio::test]
    async fn refuses_ambiguous_missing_parent_and_proxy_before_scan() {
        let f = Fixture::new();
        let work = f.dir.path().display();
        // A quoted filename and separate filenames can produce the same unquoted `ssh -G` line.
        let known = f.dir.path().join("known");
        fs::write(&known, "old key").unwrap();
        f.config(known.to_str().unwrap(), "");
        let offer = f.offer().await.unwrap();
        fs::remove_file(f.dir.path().join("scanned")).unwrap();
        for files in [
            format!("{work}/known "),
            format!("{work}/known /extra"),
            format!("{work}/known primary {work}/extra"),
            format!("{work}/known {work}/primary {work}/extra"),
            format!("{work}/absent/known"),
        ] {
            f.config(&files, "");
            assert!(f.offer().await.unwrap_err().to_string().contains(MANUAL));
            assert!(f.trust(&offer).await.is_err());
            assert_eq!(fs::read_to_string(&known).unwrap(), "old key");
        }
        for config in ["proxyjump bastion\n", "proxycommand ssh bastion\n"] {
            f.config(&format!("{work}/known"), config);
            super::config(
                &Target::parse("ssh://alias").unwrap().unwrap(),
                f.tools().ssh,
                None,
            )
            .await
            .expect("setup may use a proxy whose key is already trusted");
            assert_eq!(f.offer().await.unwrap_err().to_string(), MANUAL);
        }
        f.config(&format!("{work}/known"), "stricthostkeychecking no\n");
        let text = fs::read_to_string(f.dir.path().join("config"))
            .unwrap()
            .replace("stricthostkeychecking ask\n", "");
        fs::write(f.dir.path().join("config"), text).unwrap();
        assert!(
            f.offer()
                .await
                .unwrap_err()
                .to_string()
                .contains("disables strict")
        );
        assert!(!f.dir.path().join("scanned").exists());
    }

    #[tokio::test]
    async fn scan_and_trust_propagate_ssh_auth_sock_without_identity_agent_flag() {
        let f = Fixture::new();
        let known = f.dir.path().join("known");
        f.config(known.to_str().unwrap(), "");
        fs::write(f.dir.path().join("recognized"), "").unwrap();
        let sock_log = f.dir.path().join("sock.log");
        let args_log = f.dir.path().join("args.log");
        let wrapped = f.dir.path().join("ssh-wrapped");
        fs::write(
            &wrapped,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"${{SSH_AUTH_SOCK-UNSET}}\" >> '{}'\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
                sock_log.display(),
                args_log.display(),
                f.ssh.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&wrapped, fs::Permissions::from_mode(0o700)).unwrap();
        let tools = Tools {
            ssh: wrapped.as_os_str(),
            keyscan: f.scan.as_os_str(),
            keygen: f.keygen.as_os_str(),
        };
        let agent = f.dir.path().join("agent.sock");
        let target = Target::parse("ssh://tester@alias").unwrap().unwrap();
        let offer = scan_with(
            &target,
            vec!["tester@alias".into(), "command".into()],
            "SHA256:fixture",
            &tools,
            f.dir.path(),
            Some(&agent),
        )
        .await
        .unwrap();
        trust_with(&offer, &tools, f.dir.path(), Some(&agent))
            .await
            .unwrap();
        let logged = fs::read_to_string(&sock_log).unwrap();
        assert!(!logged.is_empty());
        assert!(logged.lines().all(|line| line == agent.to_str().unwrap()));
        assert!(
            !fs::read_to_string(&args_log)
                .unwrap()
                .to_ascii_lowercase()
                .contains("identityagent")
        );
    }
}
