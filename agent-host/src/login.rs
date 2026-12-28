//! The login split is a second process on the same Rex server. Pi owns sign-in. Only the
//! provider ID and completion go back to the host, never Pi's terminal I/O.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::Command;

use serde_json::{Value, json};

pub const REQUIRED: &str = "Log in to Pi to continue.";

/// Failed routing leaves the *virtual* API on the message. Only a physical model
/// or response identifies the provider; never extract an account from error prose.
pub fn physical_provider(model: &Value) -> Option<&str> {
    if matches!(model["api"].as_str()?, "" | "unknown" | "pi-virtual") {
        return None;
    }
    let id = model["provider"].as_str()?;
    (id.starts_with(|c: char| c.is_ascii_alphanumeric()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))).then_some(id)
}

/// Pi can pass through an SDK's JSON error or report a labelled HTTP status as text.
fn unauthorized(s: &str) -> bool {
    if s.trim_start().starts_with('{')
        && let Ok(body) = serde_json::from_str::<Value>(s)
    {
        return body["error"]["code"] == 401;
    }
    s.match_indices("401").any(|(at, _)| {
        let (before, after) = (&s[..at], &s[at + 3..]);
        (before.ends_with('(') && after.starts_with(')'))
            || (before.is_empty() || before.ends_with(": ") || before.ends_with("http ") || before.ends_with("status=") || before.ends_with("status "))
                && (after.is_empty() || after.starts_with([':', ';', ')', ' ', '\n']))
    })
}

fn needs_login(s: &str) -> bool {
    s.starts_with("no api key")
        || s.starts_with("authentication failed")
        || s.starts_with("not logged in")
        || s.starts_with("login required")
        || s.starts_with("provider is not configured:")
        || (s.contains("no model") && s.contains("/login"))
        || s.starts_with("virtual model ") && s.contains(", which has no credentials.")
        || unauthorized(s)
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
}

/// Even an unrecognized provider failure can contain the full HTTP body. Only
/// host-owned messages may reach the log, chat, history and replay buffer.
pub fn message(why: &str) -> &'static str {
    let mut detail = why;
    while let Some((label, inner)) = detail.split_once(" failed: ") {
        match label {
            "Branch summarization" | "Summarization" | "Turn prefix summarization" | "Compaction" | "Auto-compaction" | "Context overflow recovery" => detail = inner,
            _ => break,
        }
    }
    let s = detail.to_ascii_lowercase();
    if needs_login(&s) {
        return REQUIRED;
    }
    if s.contains("oauth refresh failed") || s.contains("token refresh failed") {
        return "Pi could not refresh the login. Check the connection and try again.";
    }
    match detail {
        "No model available for summarization" => "No model available for summarization",
        "Wait for compaction to finish before reloading." => "Wait for compaction to finish before reloading.",
        "FATAL ERROR: JavaScript heap out of memory" => "FATAL ERROR: JavaScript heap out of memory",
        _ if s.starts_with("no session found matching ") => "Pi could not find the requested conversation.",
        _ if s.starts_with("529 ") => "529 overloaded",
        _ if s.starts_with("429 ") => "Pi reached the provider’s rate limit. Try again later.",
        _ => "Pi could not complete the request.",
    }
}

pub fn failure(hub: &mut crate::hub::Hub, why: &str, provider: Option<&str>) -> &'static str {
    let message = message(why);
    if message == REQUIRED {
        hub.require_login(provider);
    }
    message
}

fn request(stream: &mut BufReader<UnixStream>, method: &str, id: &str, provider: Option<&str>) -> Result<Value, String> {
    let request = json!({"jsonrpc":"2.0", "method":method, "id":1, "params":{"login":id, "provider":provider}});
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
    let login = request(&mut stream, "drovx/login", id, None)?;
    let cwd = std::path::Path::new(login["cwd"].as_str().ok_or("Missing agent folder")?);
    let path = crate::pi::path_for("pi", cwd)?;
    let mut pi = Command::new("pi");
    pi.current_dir(cwd).env("PATH", &path);
    let mut entered = String::new();
    let mut selected = login["provider"].as_str();
    // Before 1.5.1 `auth login` would be sent to a model as a prompt.
    if crate::pi::check_pi(cwd, &path)?.is_some_and(|v| v >= (1, 5, 1)) {
        let provider = match selected {
            Some(p) => p,
            None => {
                eprint!("Pi provider ID (e.g. anthropic, openai, openai-codex; not a key): ");
                std::io::stdin().read_line(&mut entered).map_err(|_| "Cannot read provider")?;
                entered.trim_end_matches(['\r', '\n'])
            }
        };
        if provider.is_empty() || provider.starts_with('-') || provider.trim() != provider || provider.chars().any(char::is_control) {
            return Err("Expected a Pi provider ID".into());
        }
        selected = Some(provider);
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
    request(&mut stream, "drovx/loggedIn", id, selected)?;
    Ok(())
}

#[test]
fn pi_login_requires_physical_metadata_for_automatic_selection() {
    for model in [
        json!({"provider":"router","api":"pi-virtual"}),
        json!({"provider":"router"}),
        json!({"provider":"radius: work","api":"responses"}),
        json!({"provider":"--help","api":"responses"}),
    ] {
        assert_eq!(physical_provider(&model), None);
    }
    assert_eq!(physical_provider(&json!({"provider":"radius.","api":"responses"})), Some("radius."));
}

#[test]
fn pi_login_errors_do_not_expose_provider_bodies() {
    for why in [
        "No model selected.\n\nUse /login to log into a provider",
        "Authentication failed for \"anthropic\". Run '/login anthropic' to re-authenticate.",
        "OAuth refresh failed for anthropic: status=400; body=Refresh token expired",
        "Meta session expired (status 401). Run `/login meta` to sign in again.",
        "OAuth refresh failed for google-ai-ultra: Google token refresh failed: 401",
        "401 Unauthorized",
        "Compaction failed: Summarization failed: 401: Unauthorized",
        "Context overflow recovery failed: Turn prefix summarization failed: 401 Unauthorized",
        "OAuth refresh failed for anthropic: HTTP request failed. status=401; body=rejected",
        "OAuth refresh failed for anthropic: 401: Unauthorized",
        "OAuth refresh failed for openai-codex: OpenAI Codex token refresh failed (401): rejected",
        "OAuth refresh failed for openai-codex: refresh_token_invalidated",
    ] {
        assert_eq!(message(&format!("{why} private")), REQUIRED);
    }
    for why in ["429 Too many requests", "No models match pattern", "500: backend unavailable", "HTTP 4010", "status=4012", "request (1401): failed", "timeout after 401 ms"] {
        let safe = message(&format!("{why} fake-private"));
        assert_ne!(safe, REQUIRED);
        assert!(!safe.contains("fake-private"));
    }
}
