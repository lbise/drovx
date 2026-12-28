//! The worker keeps the actual known_hosts record. Settings can only approve its current offer.
use super::Host;
use rex_client::ssh::{KeyProblem, Target, auth_hint, hostkey, key_problem, last_line};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{ffi::OsString, process::Command};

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
    Key(String, Vec<OsString>),
    Retry(String),
}

impl Failure {
    pub(super) fn login(log: String, master: &Command) -> Self {
        if key_problem(&log).is_some() {
            Self::Key(log, master.get_args().map(OsString::from).collect())
        } else {
            Self::Retry(message(log))
        }
    }

    pub(super) fn into_message(self) -> String {
        match self {
            Self::Key(log, _) => message(log),
            Self::Retry(reason) => reason,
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
            let fp = hostkey::presented(&log).map_or("Fingerprint unavailable.", |(_, fp)| fp);
            return format!("Unknown SSH host key. {fp} {}", hostkey::MANUAL);
        }
        None => {}
    }
    if log.contains("Host key verification failed") {
        return "SSH could not verify the host key. Check the certificate and known_hosts in a terminal.".into();
    }
    if let Some(hint) = auth_hint(&log) {
        return hint;
    }
    if log.contains("No route to host") || log.contains("Network is unreachable") {
        return "No route to the SSH host. Check your network or VPN.".into();
    }
    last_line(&log).unwrap_or_else(|| "SSH exited before connecting.".into())
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

pub(super) fn scan(
    host: &Host,
    log: &str,
    master: Vec<OsString>,
) -> Result<hostkey::Offer, String> {
    if key_problem(log) != Some(KeyProblem::Unknown) {
        return Err(hostkey::changed_warning(log));
    }
    let Some((_, fp)) = hostkey::presented(log) else {
        return Err(format!(
            "Unknown SSH host key. OpenSSH did not report a fingerprint. {}",
            hostkey::MANUAL
        ));
    };
    let target = Target::parse(&format!("ssh://{}", host.address()))
        .map_err(|e| e.to_string())?
        .ok_or("Invalid SSH target")?;
    let offer = runtime()?
        .block_on(hostkey::scan(&target, master, None))
        .map_err(|e| {
            if e.downcast_ref::<KeyProblem>() == Some(&KeyProblem::Changed) {
                return e.to_string();
            }
            let mut reason = format!("Unknown SSH host key. {fp} {e:#}");
            if !reason.contains(hostkey::MANUAL) {
                reason.push(' ');
                reason.push_str(hostkey::MANUAL);
            }
            reason
        })?;
    if fp != offer.fingerprint {
        return Err(hostkey::handshake_changed(fp, &offer.fingerprint));
    }
    Ok(offer)
}

pub(super) fn trust(key: &hostkey::Offer) -> Result<(), String> {
    runtime()?
        .block_on(hostkey::trust(key, None))
        .map_err(|e| format!("{e:#}"))
}

#[test]
fn ssh_security_refusals_pause_without_offering_a_key() {
    for (refusal, advice) in [
        (
            "Host key ED25519 SHA256:revoked revoked by file /keys/revoked",
            "revocation",
        ),
        (
            "Warning: the ED25519 host key for 'box' differs from the key for the IP address '192.0.2.2'\nOffending key for IP in known_hosts:2",
            "IP address",
        ),
    ] {
        let log = format!(
            "debug1: Server host key: ssh-ed25519 SHA256:presented\n{refusal}\nHost key verification failed."
        );
        let Failure::Key(log, args) = Failure::login(log, &Command::new("unused")) else {
            panic!("should pause")
        };
        let host = super::hosts(&serde_json::json!([{"target":"box"}]))
            .unwrap()
            .remove(0);
        let warning = scan(&host, &log, args).unwrap_err();
        assert!(
            warning.contains("Possible attack")
                && warning.contains("SHA256:presented")
                && warning.contains(advice),
            "{warning}"
        );
        let mixed = format!(
            "{log}\nNo ED25519 host key is known for box and you have requested strict checking."
        );
        assert_eq!(key_problem(&mixed), Some(KeyProblem::Changed));
    }
}

#[test]
fn ssh_discovery_noise_is_not_a_signing_or_identity_failure() {
    let binding = "debug1: get_agent_identities: ssh_agent_bind_hostkey: agent refused operation";
    assert_eq!(auth_hint(binding), None);
    for noise in [
        binding,
        "debug3: sshconnect2.c:load_identity_file():1 (pid=1): no such identity: id_rsa: No such file or directory",
    ] {
        let log = format!(
            "debug1: Offering public key: ED25519\n{noise}\nuser@box: Permission denied (publickey)."
        );
        assert!(message(log).contains("authorized public key"), "{noise}");
    }
}

#[test]
fn ssh_interactive_second_factor_is_not_a_missing_key() {
    for methods in [
        "password",
        "keyboard-interactive",
        "password,keyboard-interactive",
    ] {
        let log = format!(
            "debug1: agent contains no identities\ndebug1: Offering public key: ED25519\ndebug1: Server accepts key: ED25519\nAuthenticated using publickey with partial success.\nuser@box: Permission denied ({methods})."
        );
        let reason = message(log);
        assert!(
            reason.contains(methods)
                && reason.contains("interactive step")
                && reason.contains("prompts are disabled"),
            "{reason}"
        );
    }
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
        (
            "debug1: agent contains no identities\ndebug1: Offering public key: ED25519\ndebug1: Server accepts key: ED25519",
            "ssh-add",
        ),
        (
            "debug1: ssh_get_authentication_socket: Connection refused\ndebug1: Offering public key: ED25519",
            "SSH agent unavailable",
        ),
        (
            "debug1: Offering public key: ED25519\ndebug1: Server accepts key: ED25519",
            "private key",
        ),
        (
            "debug1: Offering public key: ED25519\nLoad key /id: bad permissions",
            "IdentityFile",
        ),
        (
            "debug1: Offering public key: ED25519\nno such identity: configured: No such file or directory",
            "IdentityFile",
        ),
        ("", "authentication refused"),
    ] {
        let log = format!("{detail}\nuser@box: Permission denied (publickey).");
        assert!(message(log).contains(expected), "{detail}");
    }
    let reason = "tailscale: tailnet policy does not permit you to SSH as user \"me\"";
    assert_eq!(
        message(format!(
            "{reason}\nConnection closed by 100.1.2.3 port 22\ndebug1: closing"
        )),
        reason
    );
    assert!(
        message("ssh: connect to host box port 22: No route to host".into())
            .contains("network or VPN")
    );
    assert!(
        message("ssh: connect to host box port 22: Connection refused".into())
            .contains("Connection refused")
    );
}
