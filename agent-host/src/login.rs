//! The login split is a second process on the same Rex server. Only Pi talks to the
//! terminal during sign-in. The original host gets a completion, never the terminal I/O.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::Command;

use serde_json::{Value, json};

pub const REQUIRED: &str = "Log in to Pi to continue.";

/// Pi can pass through an SDK's JSON error or report an HTTP status as text.
fn unauthorized(s: &str) -> bool {
    if s.trim_start().starts_with('{')
        && let Ok(body) = serde_json::from_str::<Value>(s)
    {
        return body["error"]["code"] == 401;
    }
    s.match_indices("401").any(|(at, _)| {
        let (before, after) = (&s[..at], &s[at + 3..]);
        (before.ends_with('(') && after.starts_with(')'))
            || (before.is_empty() || before.ends_with("http ") || before.ends_with("status=") || before.ends_with("status ") || before.ends_with("token request failed: "))
                && (after.is_empty() || after.starts_with([':', ';', ')', ' ', '\n']))
    })
}

/// Either ID could contain a slash, so don't guess if there's more than one.
fn model_provider(target: &str) -> Option<&str> {
    let (id, model) = target.split_once('/')?;
    (!model.is_empty() && !model.contains('/')).then_some(id)
}

/// Only use IDs in Pi's diagnostic header. Display labels and response bodies aren't IDs.
fn provider<'a>(detail: &'a str, fallback: Option<&'a str>) -> Option<&'a str> {
    let line = detail.lines().next()?;
    let id = if let Some(route) = line.strip_prefix("Virtual model ") {
        let target = route.strip_suffix(", which has no credentials.")?.split_once(" routed to ")?.1;
        model_provider(target)?
    } else if let Some(error) = line.strip_prefix("Authentication failed for \"") {
        error.split_once('"')?.0
    } else if let Some(id) = line.strip_prefix("No API key found for ").or_else(|| line.strip_prefix("No API key provided for provider ")) {
        id.trim_end_matches('.').trim_matches('"')
    } else if let Some(id) = line.strip_prefix("No API key for provider: ").or_else(|| line.strip_prefix("Provider is not configured: ")) {
        id
    } else if let Some(id) = line.strip_prefix("No API key for ") {
        if id.contains('/') { model_provider(id)? } else { id }
    } else {
        fallback?
    };
    (id.starts_with(|c: char| c.is_ascii_alphanumeric()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))).then_some(id)
}

/// Keep the provider with the safe message: a virtual model can fail before dispatch,
/// and Pi can route a summary independently of the selected model.
pub fn diagnostic<'a>(why: &'a str, mut fallback: Option<&str>) -> (&'a str, Option<String>) {
    let mut detail = why;
    while let Some((label, inner)) = detail.split_once(" failed: ") {
        match label {
            "Branch summarization" | "Summarization" | "Turn prefix summarization" | "Compaction" | "Auto-compaction" | "Context overflow recovery" => {
                detail = inner;
                fallback = None;
            }
            _ => break,
        }
    }
    // ModelsError joins the provider and cause with ": ". A colon alone can be part
    // of the ID. Validate the entire ID, and never infer one from the response body.
    let refresh = detail.strip_prefix("OAuth refresh failed for ");
    let (id, cause) = refresh.and_then(|header| header.split_once(": ")).unzip();
    let fallback = if refresh.is_some() { id } else { fallback };
    let s = cause.unwrap_or(detail).to_ascii_lowercase();
    if s.starts_with("no api key")
        || s.starts_with("authentication failed")
        || s.starts_with("not logged in")
        || s.starts_with("login required")
        || s.starts_with("provider is not configured:")
        || (s.contains("no model") && s.contains("/login"))
        || s.starts_with("virtual model ") && s.contains(", which has no credentials.")
        || unauthorized(&s)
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
        (REQUIRED, provider(detail, fallback).map(str::to_owned))
    } else if refresh.is_some() || s.contains("oauth refresh failed") || s.contains("token refresh failed") {
        ("Pi could not refresh the login. Check the connection and try again.", None)
    } else {
        (why, None)
    }
}

pub fn failure<'a>(hub: &mut crate::hub::Hub, why: &'a str, fallback: Option<&str>) -> &'a str {
    let (message, provider) = diagnostic(why, fallback);
    if message == REQUIRED {
        hub.require_login(provider.as_deref());
    }
    message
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
fn pi_login_asks_rather_than_guessing_a_provider() {
    for why in [
        "Virtual model router/auto routed to a/b/model, which has no credentials.",
        "OAuth refresh failed for radius:work: Radius OAuth token request failed: invalid_grant",
        "OAuth refresh failed for radius:work --help: invalid_grant",
        "OAuth refresh failed for --help: invalid_grant",
        "OAuth refresh failed for a;echo: invalid_grant",
        "No API key found for the selected model.",
        "Auto-compaction failed: Summarization failed: OpenAI API error (401): OAuth refresh failed for fake-private: invalid_grant",
    ] {
        assert_eq!(diagnostic(why, Some("router")), (REQUIRED, None));
    }
}

#[test]
fn pi_login_uses_the_token_request_status_without_a_response_body() {
    let error = "OAuth refresh failed for radius: Radius OAuth token request failed: 401";
    assert_eq!(diagnostic(error, Some("router")), (REQUIRED, Some("radius".into())));
}

#[test]
fn pi_login_errors_do_not_expose_provider_bodies() {
    for why in [
        "No model selected.\n\nUse /login to log into a provider",
        "Authentication failed for \"anthropic\". Run '/login anthropic' to re-authenticate.",
        "OAuth refresh failed for anthropic: status=400; body=Refresh token expired",
        "Meta session expired (status 401). Run `/login meta` to sign in again.",
        "401 Unauthorized",
        "Compaction failed: Summarization failed: 401: Unauthorized",
        "Context overflow recovery failed: Turn prefix summarization failed: 401 Unauthorized",
        "OAuth refresh failed for anthropic: HTTP request failed. status=401; body=rejected",
        "OAuth refresh failed for anthropic: 401: Unauthorized",
        "OAuth refresh failed for openai-codex: OpenAI Codex token refresh failed (401): rejected",
        "OAuth refresh failed for openai-codex: refresh_token_invalidated",
    ] {
        assert_eq!(diagnostic(&format!("{why} private"), None).0, REQUIRED);
    }
    for why in ["429 Too many requests", "No models match pattern", "500: backend unavailable", "HTTP 4010", "status=4012", "request (1401): failed", "timeout after 401 ms"] {
        assert_eq!(diagnostic(why, None).0, why);
    }
}
