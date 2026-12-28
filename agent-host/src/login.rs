//! The login split is a second process on the same Rex server. Only Pi talks to the
//! terminal during sign-in. The original host gets a completion, never the terminal I/O.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::Command;

use serde_json::{Value, json};

pub const REQUIRED: &str = "Log in to Pi, then resend your message.";

/// Pi's prompt preflight and provider errors. A failed refresh can also just be offline.
pub fn message(why: &str) -> &str {
    let s = why.to_ascii_lowercase();
    if s.starts_with("no api key")
        || s.starts_with("authentication failed")
        || s.starts_with("not logged in")
        || s.starts_with("login required")
        || s.starts_with("provider is not configured:")
        || (s.contains("no model") && s.contains("/login"))
        || s.starts_with("401 ")
        || s.starts_with("http 401")
        || s.contains("status=401")
        || s.contains("token refresh failed (401)")
        || s.contains("refresh_token_invalidated")
        || s.contains("unauthorized") && s.contains("token refresh")
        || s.contains("invalid_grant")
        || s.contains("expired_token")
        || s.contains("token_expired")
        || s.contains("invalid_token")
        || s.contains("invalid_api_key")
        || s.contains("authentication_error")
        || s.contains("token expired")
        || s.contains("token has expired")
        || s.contains("token is expired")
        || s.contains("login expired")
        || s.contains("/login") && s.contains("sign in again")
    {
        REQUIRED
    } else if s.contains("oauth refresh failed") || s.contains("token refresh failed") {
        "Pi could not refresh the login. Check the connection and try again."
    } else {
        why
    }
}

fn request(stream: &mut BufReader<UnixStream>, method: &str, id: &str) -> Result<Value, String> {
    let request = json!({"jsonrpc":"2.0", "method":method, "id":1, "params":{"login":id}});
    let mut line = String::new();
    writeln!(stream.get_mut(), "{request}").and_then(|_| stream.read_line(&mut line)).map_err(|_| "Lost the agent host")?;
    let reply: Value = serde_json::from_str(&line).map_err(|_| "No reply from the agent host")?;
    reply.get("result").cloned().ok_or_else(|| "The chat changed. Return to it and try again.".into())
}

pub fn run(block: &str, id: &str, remote: bool) -> Result<(), String> {
    if block.contains('/') {
        return Err("Invalid agent block".into());
    }
    let socket = crate::agents_dir().join(format!("{}.sock", block.trim_start_matches("block:")));
    let mut stream = BufReader::new(UnixStream::connect(socket).map_err(|_| "Cannot reach the agent host")?);
    let login = request(&mut stream, "drovx/login", id)?;
    let cwd = std::path::Path::new(login["cwd"].as_str().ok_or("Missing agent folder")?);
    let path = crate::pi::path_for("pi", cwd)?;
    let mut pi = Command::new("pi");
    pi.current_dir(cwd).env("PATH", &path);
    // Before 1.5.1 `auth login` would be sent to a model as a prompt.
    if crate::pi::check_pi(cwd, &path)?.is_some_and(|v| v >= (1, 5, 1)) {
        let mut provider = String::new();
        let provider = match login["provider"].as_str() {
            Some(p) => p,
            None => {
                eprint!("Pi provider ID (e.g. anthropic, openai, openai-codex; not a key): ");
                std::io::stdin().read_line(&mut provider).map_err(|_| "Cannot read provider")?;
                provider.trim()
            }
        };
        if provider.is_empty() || provider.starts_with('-') || provider.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("Expected a Pi provider ID".into());
        }
        pi.args(["auth", "login", provider]);
        if remote {
            pi.arg("--no-browser");
        }
    } else {
        eprintln!("Run /login in Pi, then exit Pi to return to this chat.");
        pi.arg("--no-session");
    }
    if !pi.status().map_err(|_| "Cannot start Pi")?.success() {
        return Err("Pi login did not finish. Try again from the chat.".into());
    }
    request(&mut stream, "drovx/loggedIn", id)?;
    Ok(())
}

#[test]
fn pi_login_errors_do_not_expose_provider_bodies() {
    for why in [
        "No model selected.\n\nUse /login to log into a provider",
        "Authentication failed for \"anthropic\". Run '/login anthropic' to re-authenticate.",
        "OAuth refresh failed for anthropic: status=400; body=Refresh token expired",
        "Meta session expired (status 401). Run `/login meta` to sign in again.",
        "401 Unauthorized",
        "OAuth refresh failed for openai-codex: OpenAI Codex token refresh failed (401): rejected",
        "OAuth refresh failed for openai-codex: refresh_token_invalidated",
    ] {
        assert_eq!(message(&format!("{why} private")), REQUIRED);
    }
    for why in ["429 Too many requests", "No models match pattern", "500: backend unavailable"] {
        assert_eq!(message(why), why);
    }
}
