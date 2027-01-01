//! drovx's agent host: the program an agent pane's Rex block runs. It starts one agent headless
//! as its child (`pi --mode rpc` for Pi) and serves the agent's conversation over Microsoft's
//! Agent Host Protocol (AHP) on a Unix socket, for drovx (ADR 0004). The agent works on while no
//! client is connected. Its terminal is what other Rex clients see (`term.rs`): a short status
//! log, the agent's status (OSC 7501) and, once the conversation is saved, the command that
//! brings the pane back after a Rex server restart (OSC 7577, ADR 0005).
//!
//! The socket is `<state>/drovx/agents/<block>.sock` (`$XDG_STATE_HOME`, else `~/.local/state`;
//! the folder is the user's only, mode 700), named by the block's ID (`$REX_BLOCK`) so drovx
//! finds it from the pane. The wire is AHP's JSON-RPC, one message per line. The host serves the
//! root channel and one chat (its URI is in `initialize`'s `_meta["drovx/chat"]`), keeps a replay
//! buffer for `reconnect` (a fresh snapshot when the client is further behind, or knew another run
//! of the host: `_meta["drovx/instance"]`), and takes `chat/turnStarted` (a prompt),
//! `chat/pendingMessageSet` (a steering or queued message while the agent works) and
//! `chat/turnCancelled` (abort), `chat/configChanged` (the model or the thinking level, `pi.rs`)
//! and `chat/inputCompleted` and `chat/inputAnswerChanged` (answers to the agent's questions,
//! `dialogs.rs`; a client that answers them says so in `initialize`'s or `reconnect`'s
//! `_meta["drovx/asks"]`)
//! from clients, and drovx's own conversation actions (`drovx/newConversation`,
//! `drovx/resumeConversation`, `drovx/forkConversation`, `drovx/compactConversation`,
//! `drovx/treeConversation`, `pi.rs`), `drovx/reloadAgent` (Pi reloads its extensions, skills and
//! prompt templates, `pi.rs`) and `drovx/restartAgent` (the agent exited, crashed or could not start: start it again, on
//! the conversation it was on once saved);
//! other actions are refused with a reason. The root channel lists the agent's models. The
//! `completions` command completes `/` commands and `@` files (`completionTriggerCharacters`); `listSessions`
//! lists the folder's conversations (`sessions.rs`), newest first; `drovx/conversationTree` lists
//! Leo's messages on every branch of the conversation (`tree.rs`). A turn whose message is one of
//! drovx's own `/` commands (from a drovx too old to run it) is refused.
//! Pi's default command loads drovx's bridge extension, written next to the socket (`pi.rs`).
//! `--session ID` resumes a conversation: the agent starts on it and its turns are loaded.
//!
//! The agent is started with the user's own setup, in the pane's folder: Pi loads its
//! extensions, skills, prompts, AGENTS.md and settings as its TUI does.

mod dialogs;
mod files;
mod hub;
mod login;
mod pi;
mod sessions;
mod steps;
mod subagents;
mod term;
mod tree;

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use ahp_types::actions::{ActionOrigin, StateAction};
use hub::{Hub, error, result};
use serde_json::{Value, json};

pub struct Host {
    pub hub: Hub,
    pub agent: pi::Agent,
}

pub type Shared = Arc<Mutex<Host>>;

/// The host's one [`Shared`], for what starts threads of its own (the agent starting again).
pub static HOST: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();

pub use term::log;

/// What drovx and the host say to each other beyond AHP (`drovx/` actions and `_meta`), as a
/// number `initialize` gives (`_meta["drovx/protocol"]`): drovx checks it can speak with the host
/// in a pane, which may come from another drovx build. Raise it when a change would break the
/// other side's last release.
pub const PROTOCOL: u64 = 1;

const USAGE: &str = "usage: drovx-agent-host [--socket PATH] [--cwd DIR] [--title TITLE] [--session ID] [-- AGENT [ARGS]...]
Runs AGENT (default: pi --mode rpc) headless and serves its conversation over AHP on a Unix socket
(default: <state>/drovx/agents/<$REX_BLOCK>.sock). --session resumes conversation ID (passed to
the agent as --session ID).";

struct Args {
    socket: PathBuf,
    cwd: PathBuf,
    title: String,
    /// The agent's command as given (`-- AGENT...`), empty for Pi's default.
    agent: Vec<String>,
    session: Option<String>,
    replay: usize,
}

/// `<state>/drovx/agents`: the sockets' folder.
fn agents_dir() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into())).join(".local/state"));
    state.join("drovx/agents")
}

fn parse_args() -> Result<Args, String> {
    let mut args = std::env::args().skip(1);
    let (mut socket, mut cwd, mut title, mut agent, mut session, mut replay) = (None, None, None, Vec::new(), None, hub::REPLAY);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--cwd" => cwd = args.next().map(PathBuf::from),
            "--title" => title = args.next(),
            "--session" => session = args.next(),
            // How many actions to keep for `reconnect` (tests use a small one).
            "--replay" => replay = args.next().and_then(|n| n.parse().ok()).unwrap_or(hub::REPLAY),
            "--version" => {
                println!("drovx-agent-host {} ({})", env!("CARGO_PKG_VERSION"), option_env!("DROVX_BUILD").unwrap_or("dev"));
                std::process::exit(0);
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--" => {
                agent = args.by_ref().collect();
                break;
            }
            other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
        }
    }
    let socket = match socket {
        Some(s) => s,
        None => {
            let block = std::env::var("REX_BLOCK").map_err(|_| format!("not in a Rex block ($REX_BLOCK unset): give --socket\n{USAGE}"))?;
            agents_dir().join(format!("{}.sock", block.trim_start_matches("block:")))
        }
    };
    let cwd = cwd.or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| PathBuf::from("/"));
    let title = title.unwrap_or_else(|| cwd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Pi".into()));
    Ok(Args { socket, cwd, title, agent, session, replay })
}

/// Makes the socket's folder (only the user may enter it) and removes this block's old socket
/// (an earlier run's, before a Rex restart). Other panes' dead sockets stay: they tell drovx that
/// those panes' agents ended, and drovx removes them with their panes.
fn prepare(socket: &Path) -> std::io::Result<()> {
    let dir = socket.parent().unwrap_or(Path::new("."));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    if UnixStream::connect(socket).is_ok() {
        return Err(std::io::Error::other("another agent host serves this block"));
    }
    let _ = std::fs::remove_file(socket);
    Ok(())
}

fn main() {
    term::take_token();
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--login") {
        let (Some(block), Some(id)) = (args.next(), args.next()) else { std::process::exit(2) };
        if let Err(why) = login::run(&block, &id, args.next().as_deref() == Some("--no-browser")) {
            eprintln!("{why}\nPress Enter to close.");
            let _ = std::io::stdin().read_line(&mut String::new());
            std::process::exit(1);
        }
        return;
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = prepare(&args.socket) {
        eprintln!("cannot prepare {}: {e}", args.socket.display());
        std::process::exit(1);
    }
    let listener = match UnixListener::bind(&args.socket) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {}: {e}", args.socket.display());
            std::process::exit(1);
        }
    };
    let chat = format!("ahp-chat:/{}", args.socket.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "main".into()));
    let shared: Shared = Arc::new(Mutex::new(Host { hub: Hub::new(&chat, &args.title, args.replay), agent: pi::Agent::default() }));
    let _ = HOST.set(shared.clone());
    let bridge = args.socket.parent().and_then(pi::bridge);
    let launch = pi::Launch { agent: args.agent, session: args.session, cwd: args.cwd, bridge };
    shared.lock().unwrap().hub.conversation(launch.session.as_deref(), &launch.cwd);
    log(&format!("drovx agent host {}: `{}` in {}", env!("CARGO_PKG_VERSION"), launch.argv().join(" "), launch.cwd.display()));
    log("this is an agent pane: drovx shows it as a chat");
    let new_pane = launch.session.is_none();
    let cwd = launch.cwd.clone();
    pi::start(&shared, launch, new_pane);
    for stream in listener.incoming().flatten() {
        let shared = shared.clone();
        let cwd = cwd.clone();
        std::thread::spawn(move || serve(shared, stream, cwd));
    }
}

/// One client connection: JSON-RPC requests and notifications in, results and actions out.
fn serve(shared: Shared, stream: UnixStream, cwd: PathBuf) {
    let Ok(mut writer) = stream.try_clone() else { return };
    let (tx, rx) = channel::<String>();
    std::thread::spawn(move || {
        for line in rx {
            if writer.write_all(line.as_bytes()).and_then(|_| writer.write_all(b"\n")).is_err() {
                break;
            }
        }
        let _ = writer.shutdown(std::net::Shutdown::Both);
    });
    let mut client: Option<(u64, String)> = None;
    let mut files = None;
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    while reader.read_until(b'\n', &mut buf).map(|n| n > 0).unwrap_or(false) {
        let line = String::from_utf8_lossy(&buf).into_owned();
        buf.clear();
        let Ok(msg) = serde_json::from_str::<Value>(line.trim_end()) else {
            let _ = tx.send(error(&Value::Null, -32700, "parse error"));
            continue;
        };
        let (id, method, params) = (msg.get("id").cloned(), msg["method"].as_str().unwrap_or(""), &msg["params"]);
        // Bulk replies use their own short-lived connections. Even a stalled
        // SSH reader cannot hold up the action stream. Pin to the run which
        // advertised the capability, not a new host at the same socket.
        if matches!(method, "drovx/readImage" | "drovx/listImages") && client.is_none() {
            let current = params["instance"] == shared.lock().unwrap().hub.instance;
            let path = params["path"].as_str().filter(|p| current && p.len() <= 4096).map(|p| cwd.join(p));
            if let Some(id) = id {
                let value = if method == "drovx/listImages" {
                    json!(path.as_deref().and_then(image_siblings))
                } else {
                    // Older clients bound the socket reply to a 5 MiB image.
                    let max = params["maxBytes"].as_u64().unwrap_or(5 << 20).min(20 << 20);
                    match path.as_deref().ok_or("stale").and_then(|p| read_image(p, max)) {
                        Ok(data) => Value::String(data),
                        Err("large") if params["explain"] == true => json!({"reason":"large", "maxBytes":max}),
                        Err(reason) if params["explain"] == true => json!({"reason": reason}),
                        Err(_) => Value::Null,
                    }
                };
                let _ = tx.send(result(&id, value));
            }
            return;
        }
        // The composer sends only the active @ token. Never walk under the hub lock,
        // or hold up this connection's next prompt, cancellation or ping.
        if method == "completions" && let Some(token) = params["text"].as_str().filter(|t| t.starts_with('@')) {
            if let Some(id) = id {
                let worker = files.get_or_insert_with(|| files::worker(cwd.clone(), tx.clone()));
                let _ = worker.send((id, token.to_owned()));
            }
            continue;
        }
        // The reply is queued under the lock, so it reaches the client before any action
        // published after the snapshot it carries.
        let mut h = shared.lock().unwrap();
        let reply = handle(&mut h, &mut client, &tx, id.as_ref(), method, params);
        if let (Some(id), Some(reply)) = (id, reply) {
            let _ = tx.send(match reply {
                Ok(value) => result(&id, value),
                Err((code, message)) => error(&id, code, &message),
            });
        }
        drop(h);
    }
    if let Some((id, who)) = client {
        shared.lock().unwrap().hub.drop_client(id);
        log(&format!("{} left", name(&who)));
    }
}

// Names only, never image contents. Don't report a partial directory as the whole sequence.
fn image_siblings(path: &Path) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut remaining = 128 * 1024usize;
    for (i, entry) in std::fs::read_dir(path.parent()?).ok()?.enumerate() {
        if i >= 4096 { return None; }
        let entry = entry.ok()?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        let Some(ext) = Path::new(&name).extension() else { continue };
        if ["png", "jpg", "jpeg", "webp", "gif"].iter().any(|e| ext.eq_ignore_ascii_case(e)) && entry.file_type().ok()?.is_file() {
            remaining = remaining.checked_sub(name.len())?;
            names.push(name);
        }
    }
    names.sort_unstable();
    Some(names)
}

fn read_image(path: &Path, max: u64) -> Result<String, &'static str> {
    use base64::Engine;
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    if !path.is_file() {
        return Err("missing");
    }
    // Even a FIFO swapped in before open must not strand the reader.
    let file = std::fs::File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path).map_err(|_| "unreadable")?;
    let meta = file.metadata().map_err(|_| "unreadable")?;
    if !meta.is_file() { return Err("missing"); }
    if meta.len() > max { return Err("large"); }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).map_err(|_| "unreadable")?;
    if bytes.len() > max as usize { return Err("large"); }
    let image = bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"));
    if !image { return Err("format"); }
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// A client as the status log names it: drovx, or the ID it gave.
fn name(client_id: &str) -> &str {
    if client_id.starts_with("drovx-") { "drovx" } else { client_id }
}

type Reply = Result<Value, (i64, String)>;

/// A request `id` (`None`: a notification): its reply, or `None` when it comes later on `tx`.
fn handle(h: &mut Host, client: &mut Option<(u64, String)>, tx: &std::sync::mpsc::Sender<String>, id: Option<&Value>, method: &str, params: &Value) -> Option<Reply> {
    if method == "completions" {
        return complete(h, tx, id, params);
    }
    if method == "listSessions" {
        if !h.agent.running {
            return Some(Err((-32603, format!("The agent is not running: {}", h.agent.down.as_deref().unwrap_or("it has not started")))));
        }
        h.agent.list(tx.clone(), id?.clone());
        return None;
    }
    if method == "drovx/conversationTree" {
        if !h.agent.running {
            return Some(Err((-32603, format!("The agent is not running: {}", h.agent.down.as_deref().unwrap_or("it has not started")))));
        }
        h.agent.tree(tx.clone(), id?.clone());
        return None;
    }
    Some(respond(h, client, tx, method, params))
}

fn respond(h: &mut Host, client: &mut Option<(u64, String)>, tx: &std::sync::mpsc::Sender<String>, method: &str, params: &Value) -> Reply {
    match method {
        "ping" => Ok(json!({})),
        "drovx/login" | "drovx/loggedIn" => {
            let Some(login) = h.hub.login().filter(|l| l["id"] == params["login"]) else {
                return Err((-32602, "This login is no longer needed".into()));
            };
            if method == "drovx/login" {
                Ok(json!({ "provider": login["provider"], "cwd": h.hub.chat.meta.as_ref().unwrap()[hub::CONVERSATION]["cwd"] }))
            } else {
                let provider = login["provider"].as_str().or_else(|| params["provider"].as_str()).map(str::to_owned);
                h.agent.logged_in(&mut h.hub, provider).map_err(|why| (-32603, why))?;
                Ok(json!({}))
            }
        }
        "initialize" => {
            let offered: Vec<String> = params["protocolVersions"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            let Some(version) = offered.iter().find(|v| v.starts_with("1.")).cloned() else {
                return Err((-32005, format!("unsupported protocol versions {offered:?}: this host speaks {}", ahp_types::PROTOCOL_VERSION)));
            };
            let client_id = params["clientId"].as_str().unwrap_or("anonymous").to_owned();
            let subs: HashSet<String> = params["initialSubscriptions"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            let snapshots: Vec<Value> = subs.iter().filter_map(|s| h.hub.snapshot(s)).map(|s| serde_json::to_value(s).unwrap_or(Value::Null)).collect();
            let value = json!({
                "protocolVersion": version,
                "serverSeq": h.hub.seq(),
                "serverInfo": { "name": "drovx-agent-host", "version": env!("CARGO_PKG_VERSION") },
                "_meta": { "drovx/chat": h.hub.chat_uri, "drovx/instance": h.hub.instance, "drovx/protocol": PROTOCOL, "drovx/images": true, "drovx/readImage": true, "drovx/listImages": true },
                "snapshots": snapshots,
                "completionTriggerCharacters": ["/", "@"],
            });
            register(h, client, tx, client_id, subs, params["_meta"]["drovx/asks"] == true, value)
        }
        "reconnect" => {
            let client_id = params["clientId"].as_str().unwrap_or("anonymous").to_owned();
            let last = params["lastSeenServerSeq"].as_i64().unwrap_or(0).max(0) as u64;
            let wanted: HashSet<String> = params["subscriptions"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            let (subs, missing): (HashSet<String>, Vec<String>) = {
                let known: HashSet<String> = wanted.iter().filter(|s| h.hub.snapshot(s).is_some()).cloned().collect();
                let missing = wanted.iter().filter(|s| !known.contains(*s)).cloned().collect();
                (known, missing)
            };
            // A client of an earlier run of the host (the pane's program came back after a Rex
            // restart) gets a fresh snapshot: that run's sequence numbers mean nothing here.
            let same_run = params["_meta"]["drovx/instance"].as_str().is_none_or(|i| i == h.hub.instance);
            let meta = json!({ "drovx/instance": h.hub.instance, "drovx/protocol": PROTOCOL, "drovx/images": true, "drovx/readImage": true, "drovx/listImages": true });
            let value = match h.hub.replay(last, &subs).filter(|_| same_run) {
                Some(actions) => json!({ "type": "replay", "actions": actions, "missing": missing, "_meta": meta }),
                None => {
                    let snapshots: Vec<Value> = subs.iter().filter_map(|s| h.hub.snapshot(s)).map(|s| serde_json::to_value(s).unwrap_or(Value::Null)).collect();
                    json!({ "type": "snapshot", "snapshots": snapshots, "_meta": meta })
                }
            };
            register(h, client, tx, client_id, subs, params["_meta"]["drovx/asks"] == true, value)
        }
        "subscribe" => {
            let channel = params["channel"].as_str().unwrap_or("").to_owned();
            let Some((id, _)) = client.clone() else { return Err((-32002, "initialize first".into())) };
            let Some(snapshot) = h.hub.snapshot(&channel) else { return Err((-32004, format!("no channel {channel}"))) };
            if let Some(c) = h.hub.client(id) {
                c.subscriptions.insert(channel);
            }
            Ok(json!({ "snapshot": snapshot }))
        }
        "unsubscribe" => {
            let channel = params["channel"].as_str().unwrap_or("");
            if let Some(c) = client.as_ref().and_then(|(id, _)| h.hub.client(*id)) {
                c.subscriptions.remove(channel);
            }
            Ok(Value::Null)
        }
        "dispatchAction" => {
            let Some((_, client_id)) = client.clone() else { return Err((-32002, "initialize first".into())) };
            dispatch(h, &client_id, params);
            Ok(Value::Null)
        }
        other => Err((-32601, format!("method not found: {other}"))),
    }
}

/// `completions`: a `/` command being typed at the start of the message completes to the
/// agent's commands, skills and prompt templates (answered once the agent lists them); anything
/// else has none.
fn complete(h: &mut Host, tx: &std::sync::mpsc::Sender<String>, id: Option<&Value>, params: &Value) -> Option<Reply> {
    let text = params["text"].as_str().unwrap_or("");
    let offset = params["offset"].as_i64().unwrap_or(0).max(0);
    // The text before the offset (UTF-16 code units).
    let mut units = 0;
    let prefix: String = text.chars().take_while(|c| {
        units += c.len_utf16() as i64;
        units <= offset
    }).collect();
    if !prefix.starts_with('/') || prefix.chars().any(char::is_whitespace) {
        return Some(Ok(json!({ "items": [] })));
    }
    if !h.agent.running {
        return Some(Err((-32603, format!("The agent is not running: {}", h.agent.down.as_deref().unwrap_or("it has not started")))));
    }
    h.agent.complete(tx.clone(), id?.clone(), prefix, offset);
    None
}

/// Registers the client (replacing an earlier registration of this connection); `value` is the
/// reply.
fn register(h: &mut Host, client: &mut Option<(u64, String)>, tx: &std::sync::mpsc::Sender<String>, client_id: String, subs: HashSet<String>, asks: bool, value: Value) -> Reply {
    match client.take() {
        Some((old, _)) => h.hub.drop_client(old),
        None => log(&format!("{} connected", name(&client_id))),
    }
    let id = h.hub.add_client(client_id.clone(), subs, asks, tx.clone());
    *client = Some((id, client_id));
    Ok(value)
}

/// A client's action: a new turn (a prompt) or a cancel (abort); anything else is refused.
fn dispatch(h: &mut Host, client_id: &str, params: &Value) {
    let channel = params["channel"].as_str().unwrap_or("").to_owned();
    let origin = Some(ActionOrigin { client_id: client_id.to_owned(), client_seq: params["clientSeq"].as_i64().unwrap_or(0) });
    let action: StateAction = serde_json::from_value(params["action"].clone()).unwrap_or_else(|_| StateAction::Unknown(params["action"].clone()));
    if channel != h.hub.chat_uri {
        h.hub.reject(&channel, action, origin, "this host serves one chat");
        return;
    }
    match &action {
        StateAction::ChatTurnStarted(a) if pi::builtin(&a.message.text).is_some() => {
            let name = pi::builtin(&a.message.text).unwrap_or_default();
            h.hub.reject(&channel, action, origin, &format!("drovx runs /{name} itself, and this drovx is too old to: update drovx"));
        }
        StateAction::ChatTurnStarted(a) => match h.agent.refuse_turn() {
            Some(why) => {
                h.hub.reject(&channel, action, origin, &why);
            }
            None => {
                let (turn, message) = (a.turn_id.clone(), a.message.clone());
                h.hub.emit(&channel, action, origin);
                h.agent.prompt(&turn, &message);
            }
        },
        StateAction::ChatPendingMessageSet(a) => match h.agent.refuse_pending(&a.id) {
            Some(why) => {
                h.hub.reject(&channel, action, origin, &why);
            }
            None => {
                let (id, steering, message) = (a.id.clone(), a.kind == ahp_types::state::PendingMessageKind::Steering, a.message.clone());
                h.hub.emit(&channel, action, origin);
                h.agent.queue(&mut h.hub, &id, steering, message);
            }
        },
        StateAction::ChatConfigChanged(a) => {
            let config = a.config.clone();
            h.agent.set_config(&mut h.hub, action, origin, &config);
        }
        StateAction::ChatTurnCancelled(a) => match h.agent.cancel(&mut h.hub, &a.turn_id) {
            Some(duration) => {
                let action = pi::act(json!({ "type": "chat/turnCancelled", "turnId": a.turn_id, "duration": duration }));
                h.hub.emit(&channel, action, origin);
            }
            None => {
                h.hub.reject(&channel, action, origin, "No turn is running");
            }
        },
        StateAction::ChatInputCompleted(a) => {
            let a = a.clone();
            h.agent.answer(&mut h.hub, action, origin, &a);
        }
        StateAction::ChatInputAnswerChanged(a) => {
            let request = a.request_id.clone();
            h.agent.draft(&mut h.hub, action, origin, &request);
        }
        StateAction::Unknown(raw) if raw["type"] == "drovx/restartAgent" => match h.agent.refuse_restart() {
            Some(why) => {
                h.hub.reject(&channel, action, origin, &why);
            }
            None => {
                h.hub.emit(&channel, action, origin);
                let crate::Host { hub, agent } = h;
                agent.restart(hub);
            }
        },
        StateAction::Unknown(raw) if raw["type"].as_str().is_some_and(|t| (t.starts_with("drovx/") && t.ends_with("Conversation")) || t == "drovx/reloadAgent") => {
            let raw = raw.clone();
            h.agent.converse(&mut h.hub, action, origin, &raw);
        }
        _ => {
            h.hub.reject(&channel, action, origin, "drovx's agent host does not take this action yet");
        }
    }
}
