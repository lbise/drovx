//! The worker keeps the actual known_hosts record. Settings can only approve its current offer.
use super::Host;
use rex_client::ssh::{KeyProblem, Target, auth_hint, hostkey, key_problem};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Serialize)]
pub struct Prompt {
    pub id: String,
    name: String,
    algorithm: &'static str,
    fingerprint: String,
    file: String,
}

impl Prompt {
    pub(super) fn new(key: &hostkey::Offer) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed).to_string(),
            name: key.name.clone(),
            algorithm: key.key_type,
            fingerprint: key.fingerprint.clone(),
            file: key.file.display().to_string(),
        }
    }
}

#[derive(Debug)]
pub(super) enum Failure {
    Key(String),
    Retry(String),
}

impl Failure {
    pub(super) fn login(log: String) -> Self {
        if key_problem(&log).is_some() {
            Self::Key(log)
        } else {
            Self::Retry(message(log))
        }
    }
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self::Retry(error)
    }
}

impl From<&str> for Failure {
    fn from(error: &str) -> Self {
        Self::Retry(error.into())
    }
}

pub(super) fn message(log: String) -> String {
    match key_problem(&log) {
        Some(KeyProblem::Changed) => return hostkey::changed_warning(&log),
        Some(KeyProblem::Unknown) => {
            let fp = hostkey::presented(&log).map_or("", |(_, fp)| fp);
            return format!("Unknown SSH host key. {fp} Verify it in Settings → Hosts.");
        }
        None => {}
    }
    if log.contains("Host key verification failed") {
        return "SSH could not verify the host key. Check the certificate and known_hosts in a terminal.".into();
    }
    if let Some(hint) = auth_hint(&log) {
        return hint.into();
    }
    if log.contains("No route to host") || log.contains("Network is unreachable") {
        return "No route to the SSH host. Check your network or VPN.".into();
    }
    log.lines()
        .rev()
        .find(|line| !line.starts_with("debug") && !line.is_empty())
        .unwrap_or("SSH exited before connecting.")
        .to_owned()
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

pub(super) fn scan(host: &Host, log: &str) -> Result<hostkey::Offer, String> {
    if key_problem(log) != Some(KeyProblem::Unknown) {
        return Err(hostkey::changed_warning(log));
    }
    let target = Target::parse(&format!("ssh://{}", host.address()))
        .map_err(|e| e.to_string())?
        .ok_or("Invalid SSH target")?;
    let offer = runtime()?
        .block_on(hostkey::scan(&target, None))
        .map_err(|e| format!("{} {e:#}", message(log.into())))?;
    if hostkey::presented(log).is_none_or(|(_, fp)| fp != offer.fingerprint) {
        return Err(hostkey::changed_warning(log));
    }
    Ok(offer)
}

pub(super) fn trust(key: &hostkey::Offer) -> Result<(), String> {
    runtime()?
        .block_on(hostkey::trust(key, None))
        .map_err(|e| format!("{e:#}"))
}

#[test]
fn ssh_failures_distinguish_missing_credentials_from_a_refusal_or_network_failure() {
    for (detail, expected) in [
        (
            "debug1: Trying private key: /path/id_ed25519",
            "No usable SSH key",
        ),
        (
            "no such identity: /missing: No such file or directory",
            "IdentityFile",
        ),
        (
            "debug1: get_agent_identities: agent contains no identities",
            "ssh-add",
        ),
        (
            "debug1: ssh_get_authentication_socket: Connection refused",
            "SSH agent unavailable",
        ),
        (
            "sign_and_send_pubkey: signing failed: agent refused operation",
            "refused to sign",
        ),
        (
            "debug1: Offering public key: ED25519",
            "authorized public key",
        ),
        ("", "authentication refused"),
    ] {
        let log = format!("{detail}\nuser@box: Permission denied (publickey).");
        assert!(message(log).contains(expected), "{detail}");
    }
    assert!(
        message("ssh: connect to host box port 22: No route to host".into())
            .contains("network or VPN")
    );
    assert!(
        message("ssh: connect to host box port 22: Connection refused".into())
            .contains("Connection refused")
    );
}
