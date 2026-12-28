//! The Pi adapter: runs `pi --mode rpc` as the host's child and maps its RPC records onto the
//! conversation (Pi's own docs: `rpc.md`, `rpc-commands.md`, `json.md`).
//!
//! - A turn drovx starts (`chat/turnStarted`) becomes a `prompt`; a turn Pi starts on its own (an
//!   extension's prompt) becomes a `chat/turnStarted` from the user message Pi reports.
//! - Each text block of each assistant message is one Markdown response part: `text_start` adds
//!   it, `text_delta` streams into it (`chat/delta`). Each thinking block is a reasoning part
//!   (`chat/reasoning`), timed.
//! - Each tool call is an AHP tool call (`steps.rs` labels it): `toolcall_start` starts it, its
//!   arguments stream in (`chat/toolCallDelta`), `tool_execution_start` runs it
//!   (`chat/toolCallReady`, no confirmation), `tool_execution_update` shows its partial output
//!   (`chat/toolCallContentChanged`) and `tool_execution_end` completes it, failed when Pi says
//!   it is an error. A step still running when the turn is cancelled ends cancelled.
//! - `agent_settled` ends the turn: complete, cancelled (aborted) or error (the provider's error).
//! - A message Leo sends while the agent works is an AHP pending message
//!   (`chat/pendingMessageSet`): steering (Pi's `steer`, delivered after the current step) or
//!   queued (Pi's `follow_up`, delivered when the run has nothing left to do), both sent as a
//!   `prompt` with its `streamingBehavior` once the agent has taken the turn's own message. When
//!   Pi delivers one (a user message mid-run), the turn so far completes and the message starts
//!   the next turn (`queuedMessageId`, which takes it off the pending list), as a resumed
//!   conversation reads it: each user message starts a turn. One set while the agent is idle
//!   starts a turn at once. Messages Pi queued and will not deliver (its run ended early) are
//!   cleared from its queue and started in turn. A cancel drops them all (`clear_queue` before
//!   `abort`, which would go on with them; the chat gives Leo their text back).
//! - `/` completions (AHP's `completions`) list drovx's own commands first ([`BUILTINS`], source
//!   `drovx`: the chat runs them, they never reach the agent), then Pi's commands, skills and
//!   prompt templates (`get_commands`), whose name starts with what was typed.
//! - Model and thinking level: the models Pi has credentials for (`get_available_models`) are the
//!   root's agent's `models` (`root/agentsChanged`; ID `provider/id`, `vendor` Pi's provider);
//!   the current model's thinking levels (`get_available_thinking_levels`) are its config
//!   schema's `thinkingLevel` enum (Pi lists them for the current model only). The current model
//!   and level are the chat's config values `model` and `thinkingLevel` (`chat/configChanged`),
//!   from `get_state` and `thinking_level_changed`. A client sets either with
//!   `chat/configChanged`: a model once Pi has switched to it (`set_model`; refused with Pi's
//!   reason, such as no API key), its levels then asked again (Pi clamps the level to them); a
//!   level only among the current model's.
//! - Conversations, as drovx's own actions (AHP has none of these): `drovx/newConversation`
//!   (Pi's `new_session`), `drovx/resumeConversation` with a conversation ID (`switch_session`
//!   with its file, found in Pi's session folder: the folder of `get_state`'s `sessionFile`),
//!   `drovx/forkConversation` with a turn ID (the user message `get_fork_messages` lists for the
//!   turn's message, then `fork`) and `drovx/compactConversation` with optional `instructions`
//!   (`compact`). Each is published once Pi has done it, or refused with Pi's reason (or an
//!   extension's cancel); refused at once while the agent works, compacts or changes
//!   conversations. A new, resumed or forked conversation replaces the chat's
//!   (`drovx/conversationChanged`, with the forked message's text), its saved turns loaded as at
//!   start. `listSessions` lists the folder's conversations (`sessions.rs`).
//! - The conversation's tree (Pi's /tree), which RPC can read but not move in: Pi's default command
//!   loads drovx's bridge extension (`bridge.js`, `-e`). `drovx/conversationTree` (a request)
//!   lists Leo's messages on every branch (`get_tree`, `tree.rs`); `drovx/treeConversation` with
//!   an `entryId`, and `summarize` and `instructions` for a summary of the branch left, goes back
//!   to just before that message in the same conversation: once `get_commands` says the bridge
//!   is there, its command goes as a `prompt` (it never reaches the model), and the bridge says
//!   how it went in a status (`setStatus`) before the prompt's answer. Published, the chat then
//!   reloads as for a fork (`drovx/conversationChanged`, reason `tree`, with the message's text),
//!   else refused with why. A branch's summary shows as a compaction does (`kind: "branch"`).
//! - `drovx/reloadAgent` (the chat's `/reload`, which RPC lacks too): the bridge's other command,
//!   sent the same way once `get_commands` lists it, has Pi reload its settings, extensions,
//!   skills, prompt templates and context files in the same conversation. The reloaded bridge
//!   says it is back in a status; a reload that fails is Pi's `extension_error` for the command.
//!   Published once reloaded (the models, model and thinking level then asked again), else
//!   refused with why; refused at once while the agent works, as a conversation action is.
//! - Compaction (asked for, or Pi's own when the context fills up): `compaction_start` and
//!   `compaction_end` are the chat's compactions (`drovx/compactions`: where in the conversation,
//!   running, done with the tokens before and after and the summary, failed with why, or
//!   stopped). No turn starts while one runs. A resumed conversation's compaction summary shows
//!   as a done one.
//! - What a turn used: each assistant message's `usage` (Pi's tokens and cost) and the model
//!   that answered, summed over the turn and published after each message as `chat/usage`
//!   (`inputTokens`, `outputTokens`, `cacheReadTokens`, `model` as `provider/id`; in `_meta`,
//!   `drovx/cost`, `drovx/cacheWriteTokens`, `drovx/provider` and `drovx/thinking`, the level the
//!   turn ran at). A resumed conversation's turns get theirs from the saved messages, without
//!   the level, which Pi does not keep with them.
//! - Extension dialogs and `ask_user` are the chat's input requests (`dialogs.rs`); they end with
//!   the turn.
//! - Before Pi's own command runs, `pi --version` says Pi is there and no older than [`MIN_PI`];
//!   else the agent fails with what to do (install it, update it). An agent that exits, crashes or
//!   cannot start can start again (`drovx/restartAgent`, refused while it runs): on the
//!   conversation it was on once saved (`--session`; one it never loaded is left for a new one),
//!   the chat then showing that conversation as the agent loads it.
//! - After each run the host asks which conversation the agent is on (`get_state`) and tells Rex
//!   how to bring it back (`term::resume`) and drovx which conversation the pane is on
//!   (`drovx/conversation`); started with `--session`, it loads the conversation's saved messages
//!   (`get_messages`) as finished turns.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::time::Instant;

use ahp_types::actions::{ActionOrigin, StateAction};
use serde_json::{Value, json};
use std::sync::mpsc::Sender as Out;

use crate::{Shared, log, login, steps};

/// How the agent is started, and started again after a Rex server restart.
#[derive(Default)]
pub struct Launch {
    /// The agent's command as given to the host, empty for Pi's default (`pi --mode rpc`).
    pub agent: Vec<String>,
    /// The conversation to resume.
    pub session: Option<String>,
    /// The agent's folder (labels show paths inside it relative to it).
    pub cwd: PathBuf,
    /// drovx's bridge extension for Pi ([`bridge`]), loaded into Pi's default command.
    pub bridge: Option<PathBuf>,
}

/// drovx's bridge extension for Pi (`bridge.js`): what Pi's RPC mode lacks, as an extension's
/// command the host sends as a prompt.
const BRIDGE: &str = include_str!("bridge.js");

/// The bridge's command: a jump in the conversation's tree, and the status it reports with.
const TREE_COMMAND: &str = "drovx-tree";

/// The bridge's command that reloads Pi's resources, and the status the reloaded bridge reports with.
const RELOAD_COMMAND: &str = "drovx-reload";

const LOGIN_COMMAND: &str = "drovx-login";

/// The bridge's own commands: the host sends them, Leo never sees them.
const BRIDGE_COMMANDS: &[&str] = &[TREE_COMMAND, RELOAD_COMMAND, LOGIN_COMMAND];

/// Writes the bridge extension into `dir` (once per content: hosts of other builds keep theirs)
/// and returns its path.
pub fn bridge(dir: &std::path::Path) -> Option<PathBuf> {
    let hash = BRIDGE.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let path = dir.join(format!("pi-bridge-{hash:016x}.js"));
    if std::fs::read_to_string(&path).is_ok_and(|s| s == BRIDGE) {
        return Some(path);
    }
    // Whole or not at all: another host may start Pi on it meanwhile.
    let tmp = dir.join(format!(".pi-bridge-{}.js", std::process::id()));
    let written = std::fs::write(&tmp, BRIDGE).and_then(|_| std::fs::rename(&tmp, &path));
    match written {
        Ok(()) => Some(path),
        Err(e) => {
            log(&format!("error: cannot write drovx's Pi extension to {}: {e} (/tree and /reload will not work)", path.display()));
            None
        }
    }
}

impl Launch {
    /// The agent's command line, with `--session ID` when it resumes a conversation.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = if self.agent.is_empty() { ["pi", "--mode", "rpc"].map(String::from).to_vec() } else { self.agent.clone() };
        if let Some(bridge) = self.bridge.as_ref().filter(|_| self.agent.is_empty()) {
            argv.extend(["-e".into(), bridge.display().to_string()]);
        }
        if let Some(id) = &self.session {
            argv.extend(["--session".into(), id.clone()]);
        }
        argv
    }

    /// The host's own command that brings this agent pane back on conversation `session`: what
    /// Rex runs after a restart (the agent's own command follows when it is not Pi's default).
    fn relaunch(&self, session: &str) -> Option<Vec<String>> {
        let exe = std::env::current_exe().ok()?.display().to_string();
        // drovx installed a newer host over this one while it runs: its path is the same.
        let exe = exe.strip_suffix(" (deleted)").unwrap_or(&exe).to_owned();
        let mut argv = vec![exe, "--session".into(), session.into()];
        if !self.agent.is_empty() {
            argv.push("--".into());
            argv.extend(self.agent.iter().cloned());
        }
        Some(argv)
    }
}

/// What the adapter knows of the agent between records.
#[derive(Default)]
pub struct Agent {
    /// Lines for the agent's stdin.
    stdin: Option<Sender<String>>,
    pub running: bool,
    /// Why the agent is not running, when it is not.
    pub down: Option<String>,
    run: Option<Run>,
    launch: Launch,
    /// The conversation Rex was last told to resume.
    resumable: Option<String>,
    /// Messages sent while the agent works, until it takes them, in the order they came.
    pending: Vec<Pending>,
    /// `completions` requests waiting for the agent's commands.
    completing: Vec<Completing>,
    /// Numbers the host's own requests to the agent.
    requests: u64,
    /// The models the agent can use (Pi's model objects), and the current one's thinking levels.
    models: Vec<Value>,
    provider: Option<String>,
    levels: Vec<String>,
    /// A client's model changes sent to the agent: (request ID, the action, its origin).
    setting: Vec<(String, StateAction, Option<ActionOrigin>)>,
    /// A client's conversation actions sent to the agent, until it answers.
    ops: Vec<Op>,
    /// The agent's conversation file (`get_state`'s `sessionFile`): its folder has the others.
    session_file: Option<PathBuf>,
    /// The conversation the agent is on (`get_state`'s `sessionId`).
    session_id: Option<String>,
    /// `listSessions` requests waiting for the agent's state: (request ID, where the answer goes,
    /// the JSON-RPC ID).
    listing: Vec<(String, Out<String>, Value)>,
    /// The conversation's compactions, as the chat's `_meta["drovx/compactions"]` has them.
    compactions: Vec<Value>,
    /// The agent is compacting the conversation.
    compacting: bool,
    /// The agent's questions open in the chat (`dialogs.rs`).
    dialogs: crate::dialogs::Dialogs,
    /// `drovx/conversationTree` requests waiting for the agent's tree: (request ID, where the
    /// answer goes, the JSON-RPC ID).
    treeing: Vec<(String, Out<String>, Value)>,
    /// What the bridge said of its last command (its status, or Pi's `extension_error` for it),
    /// until the command's prompt is answered.
    said: Option<Value>,
}

/// drovx's own `/` commands, which the chat runs itself: (name, description).
pub const BUILTINS: &[(&str, &str)] = &[
    ("new", "Start a new conversation"),
    ("resume", "Resume one of this folder's conversations"),
    ("fork", "Start a new conversation from one of your messages"),
    ("compact", "Compact the conversation; what follows says what the summary should keep"),
    ("tree", "Go back to one of your messages, on any branch of this conversation"),
    ("model", "Pick the model the agent answers with"),
    ("reload", "Reload the agent's extensions, skills, prompt templates and settings"),
];

/// Whether `text` is one of drovx's own `/` commands (a drovx too old to run it sent it as a
/// message): it never reaches the agent.
pub fn builtin(text: &str) -> Option<&'static str> {
    let name = text.trim().strip_prefix('/')?.split_whitespace().next()?;
    BUILTINS.iter().find(|(n, _)| *n == name).map(|(n, _)| *n)
}

/// A client's conversation action, sent to the agent: what it asked for, and the action to
/// publish or refuse when the agent answers.
struct Op {
    request: String,
    kind: OpKind,
    action: StateAction,
    origin: Option<ActionOrigin>,
}

enum OpKind {
    New,
    /// Finding conversation `id`'s file: in the folder of the agent's own (`get_state`).
    ResumeFrom(String),
    Resume,
    /// Finding the user message to fork from: the turn's text, and how many later turns have
    /// the same text.
    ForkFrom { text: String, later: usize },
    Fork,
    Compact,
    /// Checking the bridge is loaded (`get_commands`), then the jump: the bridge's command.
    TreeFrom(String),
    Tree,
    /// Checking the bridge is loaded (`get_commands`), then the reload.
    ReloadFrom,
    Reload,
    LoginFrom,
    Login,
}

/// The ID of the `get_state` asked for the model and thinking level only.
const CONFIG_STATE: &str = "drovx-config";

/// The chat's config keys for the model and the thinking level.
const MODEL: &str = "model";
const THINKING: &str = "thinkingLevel";

/// AHP clients treat the ID as opaque. Escape the provider so the first slash
/// separates it from the model ID even when either contains slashes.
fn model_key(provider: &str, id: &str) -> String {
    let provider = provider.replace('%', "%25").replace('/', "%2F");
    format!("{provider}/{id}")
}

fn model_id(model: &Value) -> Option<String> {
    Some(model_key(model["provider"].as_str()?, model["id"].as_str()?))
}

/// A message Leo sent while the agent worked (AHP's pending message).
struct Pending {
    id: String,
    /// Steering (delivered after the current step), else queued (when the run is done).
    steering: bool,
    message: ahp_types::state::Message,
    /// Sent to the agent; and the agent said it queued it.
    sent: bool,
    queued: bool,
}

/// A `completions` request: where its answer goes, and what it completes.
struct Completing {
    /// The `get_commands` request asked for it.
    request: String,
    out: Out<String>,
    id: Value,
    prefix: String,
    /// The end of the typed name, in UTF-16 code units (AHP's offsets).
    offset: i64,
}

/// A content block of the current assistant message, as the conversation shows it.
enum Block {
    /// A Markdown part: its ID and its text so far.
    Text(String, String),
    /// A reasoning part: its ID, its text so far and when it started.
    Thinking(String, String, Instant),
    /// A tool call, by its ID.
    Tool(String),
}

/// A tool call of the run: its tool, its arguments (once known), and when its live output was
/// last sent.
struct Call {
    name: String,
    args: Value,
    previewed: Option<Instant>,
}

/// How often a running tool's live output goes out: Pi sends a command's whole output so far
/// every 100 ms, which every client and the replay buffer would otherwise take in full.
const PREVIEW_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// The turn the agent is working on.
struct Run {
    turn: String,
    started: Instant,
    /// Assistant messages so far (each message's text blocks are new parts).
    message: u32,
    /// The current message's blocks, by content index.
    parts: HashMap<u64, Block>,
    /// The run's tool calls, by ID.
    calls: HashMap<String, Call>,
    /// The failed request may have used a different provider than the selected (virtual) model.
    error: Option<(String, Option<String>)>,
    /// drovx cancelled it: the cancel was already published; ignore the rest of the run.
    cancelled: bool,
    /// The agent took the turn's own message (its user message started): it now takes pending
    /// messages, and the next user message is one of them.
    asked: bool,
    /// What the turn's assistant messages used so far.
    usage: Usage,
}

impl Run {
    fn new(turn: &str, asked: bool) -> Run {
        Run { turn: turn.to_owned(), started: Instant::now(), message: 0, parts: HashMap::new(), calls: HashMap::new(), error: None, cancelled: false, asked, usage: Usage::default() }
    }
}

/// What a turn used, summed over its assistant messages (each of Pi's carries its `usage`, with
/// its `cost`, and the `provider` and `model` that answered).
#[derive(Default)]
struct Usage {
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    cost: f64,
    /// The model that answered last, as the chat's `model` config names it (`provider/id`).
    model: Option<String>,
    provider: Option<String>,
    any: bool,
}

impl Usage {
    /// Adds assistant message `m`'s usage; false when it has none.
    fn add(&mut self, m: &Value) -> bool {
        let u = &m["usage"];
        if !u.is_object() {
            return false;
        }
        let n = |k: &str| u[k].as_i64().unwrap_or(0);
        self.input += n("input");
        self.output += n("output");
        self.cache_read += n("cacheRead");
        self.cache_write += n("cacheWrite");
        self.cost += u["cost"]["total"].as_f64().unwrap_or(0.0);
        if let (Some(provider), Some(model)) = (m["provider"].as_str(), m["model"].as_str()) {
            self.model = Some(model_key(provider, model));
            self.provider = Some(provider.to_owned());
        }
        self.any = true;
        true
    }

    /// AHP's `chat/usage` for `turn`, drovx's additions in `_meta`: `drovx/cost` (in dollars, as
    /// Pi prices it), `drovx/cacheWriteTokens`, `drovx/provider` and `drovx/thinking` (the level
    /// the turn ran at, when known).
    fn action(&self, turn: &str, thinking: Option<&str>) -> Value {
        let mut meta = serde_json::Map::new();
        meta.insert("drovx/cost".into(), json!(self.cost));
        meta.insert("drovx/cacheWriteTokens".into(), json!(self.cache_write));
        if let Some(p) = &self.provider {
            meta.insert("drovx/provider".into(), json!(p));
        }
        if let Some(t) = thinking {
            meta.insert("drovx/thinking".into(), json!(t));
        }
        json!({ "type": "chat/usage", "turnId": turn, "usage": {
            "inputTokens": self.input, "outputTokens": self.output, "cacheReadTokens": self.cache_read, "model": self.model, "_meta": meta,
        } })
    }
}

/// Builds an AHP action from its wire form.
pub fn act(v: Value) -> StateAction {
    serde_json::from_value(v).unwrap_or_else(|e| StateAction::Unknown(json!({ "type": "drovx/invalid", "error": e.to_string() })))
}

// A delegate completion can wake an idle parent, or arrive between two
// assistant messages. Its envelope is for the model, not a user prompt.
fn starts_turn(m: &Value) -> bool {
    m["role"] == "user" || (m["role"] == "custom" && m["customType"] == "delegate-completion")
}

fn turn_message(m: &Value) -> Value {
    if m["role"] == "user" {
        return user_message(&m["content"]);
    }
    let details = &m["details"];
    let status = details["status"].as_str().unwrap_or("finished");
    let title = details["title"].as_str().unwrap_or("Untitled task");
    json!({ "text": format!("Subagent {status}: {title}"), "origin": { "kind": "systemNotification" },
        "_meta": { "drovx/subagentStatus": status, "drovx/report": details["output"].as_str() } })
}

// AHP carries screenshots with the message itself, so replay and snapshots need no side channel.
fn user_message(content: &Value) -> Value {
    let mut message = json!({ "text": text_of(content), "origin": { "kind": "user" } });
    let images: Vec<_> = content.as_array().into_iter().flatten()
        .filter(|b| b["type"] == "image" && b["data"].is_string() && b["mimeType"].is_string())
        .enumerate().map(|(i, b)| json!({
            "type": "embeddedResource", "displayKind": "image", "label": format!("Image {}", i + 1),
            "contentType": b["mimeType"], "data": b["data"],
        })).collect();
    if !images.is_empty() {
        message["attachments"] = images.into();
    }
    message
}

fn prompt_record(id: &str, message: &ahp_types::state::Message) -> Value {
    let mut record = json!({ "id": id, "type": "prompt", "message": message.text });
    let images: Vec<_> = message.attachments.iter().flatten().filter_map(|a| match a {
        ahp_types::state::MessageAttachment::EmbeddedResource(r) if r.content_type.starts_with("image/") =>
            Some(json!({ "type": "image", "mimeType": r.content_type, "data": r.data })),
        _ => None,
    }).collect();
    if !images.is_empty() {
        record["images"] = images.into();
    }
    record
}

/// The text of a Pi message's `content`: a string, or text blocks.
pub(crate) fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// The oldest Pi the host works with: its `agent_settled` says whether the run was aborted (1.1.0).
pub const MIN_PI: (u64, u64, u64) = (1, 1, 0);

/// Checks that Pi is installed (`pi` on the PATH) and no older than [`MIN_PI`]; Err says what to
/// do. A Pi whose version cannot be read is given its chance.
pub fn check_pi(cwd: &std::path::Path, path: &std::ffi::OsStr) -> Result<Option<(u64, u64, u64)>, String> {
    let out = match probe(Command::new("pi").arg("--version").env("PATH", path).current_dir(cwd)) {
        Ok((_, out)) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err("Pi is not installed on this machine: `pi` is not on the PATH. Install it (curl -fsSL https://pi.dev/install.sh | sh), then start the agent again.".into());
        }
        Err(e) => return Err(format!("cannot run `pi --version`: {e}")),
    };
    let said = String::from_utf8_lossy(&out);
    let Some(version) = said.split_whitespace().find_map(semver) else {
        log(&format!("cannot tell Pi's version from `pi --version`: {:?}", said.trim()));
        return Ok(None);
    };
    if version < MIN_PI {
        let (v, m) = (version, MIN_PI);
        return Err(format!("Pi {}.{}.{} is older than {}.{}.{}, the oldest drovx's agent host works with. Update it (pi update), then start the agent again.", v.0, v.1, v.2, m.0, m.1, m.2));
    }
    Ok(Some(version))
}

/// The PATH to run `program` with: the host's own, unless `program` is not on it but is on the
/// PATH of Leo's login shell (the host started by a Rex server that systemd runs has systemd's
/// PATH, without what his shell profile adds, like `~/.pi/agent/bin`); then that PATH, followed
/// by the host's own folders it lacks.
pub fn path_for(program: &str, cwd: &std::path::Path) -> Result<std::ffi::OsString, String> {
    let own = std::env::var_os("PATH").unwrap_or_default();
    // The child changes to --cwd before searching PATH, including any relative entries.
    let on_path = |path: &std::ffi::OsStr| {
        std::env::split_paths(path).any(|d| {
            let file = cwd.join(d).join(program);
            file.is_file() && std::ffi::CString::new(file.as_os_str().as_encoded_bytes()).is_ok_and(|name| {
                // Like execvp, skip files this user cannot execute.
                unsafe { libc::faccessat(libc::AT_FDCWD, name.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
            })
        })
    };
    if program.contains('/') || on_path(&own) {
        return Ok(own);
    }
    let shell = shell_path()?;
    if !on_path(&shell) {
        return Ok(own);
    }
    log(&format!("`{program}` is not on the host's PATH: using the login shell's"));
    let mut dirs: Vec<_> = std::env::split_paths(&shell).collect();
    for d in std::env::split_paths(&own) {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    Ok(std::env::join_paths(dirs).unwrap_or(own))
}

/// Ask afresh on Start again: the shell or its PATH may have changed.
fn shell_path() -> Result<std::ffi::OsString, String> {
    use std::os::unix::ffi::OsStrExt;

    const MARK: &str = ":drovx-path:";
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty()).unwrap_or("/bin/sh".into());
    let (status, out) = probe(Command::new(shell).args(["-l", "-i", "-c", &format!("printf '\\n{MARK}%s\\n' \"$PATH\"")]))
        .map_err(|e| format!("cannot get PATH from the login shell: {e}"))?;
    if !status.success() {
        return Err(format!("cannot get PATH from the login shell: {status}"));
    }
    // Ignore greetings, titles and other output from an interactive shell.
    out.split(|&b| b == b'\n')
        .find_map(|line| line.strip_prefix(MARK.as_bytes()))
        .filter(|path| !path.is_empty())
        .map(|path| std::ffi::OsStr::from_bytes(path).to_owned())
        .ok_or_else(|| "the login shell did not report its PATH".into())
}

// One probe at a time per host. Defer pane hangup until its detached session is gone.
static HUNG_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn defer_hangup(_: libc::c_int) {
    HUNG_UP.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Neither the login shell nor `pi --version` may prompt in the pane or hold up startup.
fn probe(command: &mut Command) -> std::io::Result<(std::process::ExitStatus, Vec<u8>)> {
    use std::os::unix::process::CommandExt;

    // Null stdin alone leaves /dev/tty accessible. setsid is async-signal-safe and gives
    // the probe its own process group so we can stop its helpers too.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.env("SSH_ASKPASS_REQUIRE", "never").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let previous = unsafe { libc::signal(libc::SIGHUP, defer_hangup as *const () as libc::sighandler_t) };
    if previous == libc::SIG_ERR {
        return Err(std::io::Error::last_os_error());
    }
    let result = command.spawn().and_then(|mut child| {
        let out = read_probe(&mut child);
        stop_probe(child.id() as libc::pid_t);
        Ok((child.wait()?, out?))
    });
    unsafe { libc::signal(libc::SIGHUP, previous) };
    if HUNG_UP.swap(false, std::sync::atomic::Ordering::Relaxed) {
        unsafe { libc::raise(libc::SIGHUP) };
    }
    result
}

/// The unreaped leader reserves the session ID. Jobs such as `timeout` can make their own
/// process groups in that session. Pin each such process before signalling it: a recycled
/// PID must never target an unrelated process.
fn stop_probe(session: libc::pid_t) {
    unsafe { libc::killpg(session, libc::SIGKILL) };
    let Ok(entries) = std::fs::read_dir("/proc") else { return };
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<libc::pid_t>() else { continue };
        if pid == session || unsafe { libc::getsid(pid) } != session {
            continue;
        }
        unsafe {
            let fd = libc::syscall(libc::SYS_pidfd_open, pid, 0) as libc::c_int;
            if fd >= 0 {
                if libc::getsid(pid) == session {
                    libc::syscall(libc::SYS_pidfd_send_signal, fd, libc::SIGKILL, std::ptr::null::<libc::siginfo_t>(), 0);
                }
                libc::close(fd);
            }
        }
    }
}

fn read_probe(child: &mut std::process::Child) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind, Read};
    use std::os::fd::AsRawFd;
    use std::time::Duration;

    let pid = child.id();
    let mut stdout = child.stdout.take().expect("piped").take(1024 * 1024);
    // A background helper can keep stdout open after the shell exits. Don't wait for EOF.
    if unsafe { libc::fcntl(stdout.get_ref().as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
        return Err(Error::last_os_error());
    }
    let mut out = Vec::new();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if HUNG_UP.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ErrorKind::Interrupted.into());
        }
        // Leave the PID reserved until we have signalled the group.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        if unsafe { libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) } == -1 {
            return Err(Error::last_os_error());
        }
        if let Err(e) = stdout.read_to_end(&mut out) && e.kind() != ErrorKind::WouldBlock {
            return Err(e);
        }
        if stdout.limit() == 0 {
            return Err(Error::other("too much output"));
        }
        if unsafe { info.si_pid() } != 0 {
            return Ok(out);
        }
        if Instant::now() >= end {
            return Err(Error::new(ErrorKind::TimedOut, "timed out after 5 s"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `1.9.1` (or `v1.9.1`, `1.9.1-beta`) as numbers.
fn semver(word: &str) -> Option<(u64, u64, u64)> {
    let mut parts = word.trim_start_matches('v').splitn(3, '.');
    let (a, b) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let c = parts.next()?.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()?;
    Some((a, b, c))
}

/// Starts the agent, with a reader for its records and a watcher for its exit. A resumed
/// conversation's history is loaded into the chat.
pub fn start(shared: &Shared, launch: Launch, new_pane: bool) {
    let (argv, cwd, pi) = (launch.argv(), launch.cwd.clone(), launch.agent.is_empty());
    shared.lock().unwrap().agent.launch = launch;
    let failed = |why: String| {
        log(&format!("error: {why}"));
        let mut h = shared.lock().unwrap();
        h.agent.down = Some(why.clone());
        h.hub.agent("failed", &why);
    };
    // Pi's own command: Pi must be there, and recent enough.
    let path = match path_for(&argv[0], &cwd) {
        Ok(path) => path,
        Err(why) => return failed(why),
    };
    if pi && let Err(why) = check_pi(&cwd, &path) {
        return failed(why);
    }
    let mut command = Command::new(&argv[0]);
    if !new_pane {
        command.env_remove("DROVX_DEFAULT_MODEL");
    }
    let child = command.args(&argv[1..]).env("PATH", &path).current_dir(&cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return failed(format!("`{}` is not installed on this machine (not found on PATH)", argv[0])),
        Err(e) => return failed(format!("cannot start `{}`: {e}", argv.join(" "))),
    };
    let (tx, rx) = channel::<String>();
    let mut stdin = child.stdin.take().expect("piped");
    std::thread::spawn(move || {
        for line in rx {
            if stdin.write_all(line.as_bytes()).and_then(|_| stdin.write_all(b"\n")).and_then(|_| stdin.flush()).is_err() {
                break;
            }
        }
    });
    {
        let mut h = shared.lock().unwrap();
        h.agent.stdin = Some(tx);
        h.agent.running = true;
        h.agent.down = None;
        h.hub.agent("running", "");
        h.agent.send(json!({ "id": CONFIG_STATE, "type": "get_state" }));
        if let Some(id) = h.agent.launch.session.clone() {
            log(&format!("resuming conversation {id}"));
            h.agent.send(json!({ "id": "drovx-history", "type": "get_messages" }));
        }
        // Its models, the one it is on and its thinking levels.
        h.agent.send(json!({ "id": "drovx-models", "type": "get_available_models" }));
        h.agent.send(json!({ "id": "drovx-levels", "type": "get_available_thinking_levels" }));
    }
    // Questions whose dialogs the agent stops waiting for (a timeout) are withdrawn.
    static TICKER: std::sync::Once = std::sync::Once::new();
    let ticker = shared.clone();
    TICKER.call_once(|| {
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(100));
                let mut h = ticker.lock().unwrap();
                let crate::Host { hub, agent } = &mut *h;
                agent.expire(hub);
            }
        });
    });
    let stdout = child.stdout.take().expect("piped");
    let reader = shared.clone();
    std::thread::spawn(move || {
        // Records split on LF only (Pi's framing: U+2028 inside a string is not a break).
        let mut children = crate::subagents::Children::default();
        let mut r = BufReader::new(stdout);
        let mut buf = Vec::new();
        while r.read_until(b'\n', &mut buf).map(|n| n > 0).unwrap_or(false) {
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim_end_matches(['\n', '\r']);
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                let mut h = reader.lock().unwrap();
                if v["statusKey"] == "drovx-tasks" || v["command"] == "get_messages" {
                    // Read saved child messages off the host lock, in Pi's event order.
                    let id = h.agent.session_id.clone();
                    let file = h.agent.session_file.clone();
                    drop(h);
                    let updates = children.record(&v, id.as_deref(), file.as_deref(), &cwd);
                    h = reader.lock().unwrap();
                    let chat = h.hub.chat_uri.clone();
                    for action in updates {
                        h.hub.emit(&chat, action, None);
                    }
                }
                let crate::Host { hub, agent } = &mut *h;
                agent.record(hub, &v);
            }
            buf.clear();
        }
        let mut h = reader.lock().unwrap();
        let chat = h.hub.chat_uri.clone();
        for action in children.report(&[], None, &cwd) {
            h.hub.emit(&chat, action, None);
        }
    });
    let stderr = child.stderr.take().expect("piped");
    // The agent's last word on stderr: why it exited, often ("No session found matching …").
    let last = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let said = last.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let line = login::message(&line);
            log(&format!("agent: {line}"));
            // The logged-out startup diagnostic ends with two documentation paths.
            let mut last = said.lock().unwrap();
            if !line.trim().is_empty() && *last != login::REQUIRED {
                *last = line.trim().to_owned();
            }
        }
    });
    let watcher = shared.clone();
    std::thread::spawn(move || {
        let status = child.wait();
        // Its last lines may still be on their way.
        std::thread::sleep(std::time::Duration::from_millis(100));
        let last = last.lock().unwrap().clone();
        let why = match status {
            Ok(s) if s.success() => "the agent exited".to_owned(),
            Ok(s) if last.is_empty() => format!("the agent exited ({s})"),
            Ok(s) => format!("the agent exited ({s}): {last}"),
            Err(e) => format!("the agent is gone: {e}"),
        };
        log(&why);
        let mut h = watcher.lock().unwrap();
        let crate::Host { hub, agent } = &mut *h;
        agent.running = false;
        agent.stdin = None;
        // An auth failure before history loads doesn't invalidate --session.
        if last == login::REQUIRED || hub.login().is_some() {
            agent.down = Some(login::REQUIRED.into());
            hub.exited_login(agent.provider.as_deref());
            return agent.fail(hub, login::REQUIRED);
        }
        // Otherwise a failed resume points at a missing session. Don't retry it forever.
        if let Some(id) = agent.launch.session.take() {
            log(&format!("conversation {id} did not load"));
        }
        agent.down = Some(why.clone());
        agent.fail(hub, &why);
        hub.agent("exited", &why);
    });
}

/// Sends `record` to the agent on `stdin`, while it runs.
fn send_to(stdin: &Option<Sender<String>>, record: Value) {
    if let Some(tx) = stdin {
        let _ = tx.send(record.to_string());
    }
}

impl Agent {
    fn send(&self, record: Value) {
        send_to(&self.stdin, record);
    }

    /// The turn ends: the questions still open in it are withdrawn.
    fn end_dialogs(&mut self, hub: &mut crate::hub::Hub) {
        let stdin = &self.stdin;
        self.dialogs.end_turn(hub, &|r| send_to(stdin, r));
    }

    /// A client's answer to a question (`chat/inputCompleted`).
    pub fn answer(&mut self, hub: &mut crate::hub::Hub, action: StateAction, origin: Option<ActionOrigin>, a: &ahp_types::actions::ChatInputCompletedAction) {
        let stdin = &self.stdin;
        self.dialogs.answer(hub, action, origin, a, &|r| send_to(stdin, r));
    }

    /// A client's draft answer (`chat/inputAnswerChanged`).
    pub fn draft(&mut self, hub: &mut crate::hub::Hub, action: StateAction, origin: Option<ActionOrigin>, request: &str) {
        self.dialogs.draft(hub, action, origin, request);
    }

    /// Withdraws the questions the agent stopped waiting for (their timeout passed).
    fn expire(&mut self, hub: &mut crate::hub::Hub) {
        if self.dialogs.timed() {
            let stdin = &self.stdin;
            self.dialogs.expire(hub, &|r| send_to(stdin, r));
        }
    }

    /// The agent's conversation is `id` (saved): Rex is told how to bring it back, and drovx
    /// which conversation the pane is on, once per conversation.
    fn resumable(&mut self, hub: &mut crate::hub::Hub, id: &str) {
        if self.resumable.as_deref() == Some(id) {
            return;
        }
        self.resumable = Some(id.to_owned());
        crate::term::resume(self.launch.relaunch(id).as_deref(), &self.launch.cwd);
        hub.conversation(Some(id), &self.launch.cwd);
    }

    /// Refresh Pi in place: an unsaved fork may still have its parent's resume ID.
    pub fn logged_in(&mut self, hub: &mut crate::hub::Hub) -> Result<(), String> {
        if !self.running {
            self.restart(hub);
        } else if let Some(why) = self.refuse_conversation() {
            return Err(why);
        } else {
            self.op(OpKind::LoginFrom, json!({ "type": "get_commands" }), StateAction::Unknown(json!({"type":"drovx/loggedIn"})), None);
        }
        Ok(())
    }

    /// Why the agent cannot start again now: it runs, or is starting.
    pub fn refuse_restart(&self) -> Option<String> {
        if self.running {
            return Some("The agent is running; there is nothing to start again".into());
        }
        if self.down.is_none() {
            return Some("The agent is starting".into());
        }
        None
    }

    /// Starts the agent again (it exited, crashed or could not start), on the conversation it was
    /// on once saved, else on a new one: the chat shows that conversation as the agent loads it.
    pub fn restart(&mut self, hub: &mut crate::hub::Hub) {
        let old = std::mem::take(self);
        let launch = Launch { session: old.resumable.or(old.launch.session), ..old.launch };
        log(&match &launch.session {
            Some(id) => format!("starting the agent again on conversation {id}"),
            None => "starting the agent again on a new conversation".to_owned(),
        });
        // After a failed resume, clear the stale target before both reducers classify the restart.
        if launch.session.is_none() {
            hub.conversation(None, &launch.cwd);
        }
        let chat = hub.chat_uri.clone();
        hub.emit(&chat, StateAction::Unknown(json!({ "type": crate::hub::CONVERSATION_CHANGED, "reason": "restart" })), None);
        hub.loaded = 0;
        if let Some(id) = launch.session.as_deref() {
            hub.conversation(Some(id), &launch.cwd);
        }
        hub.agent("starting", "");
        let Some(shared) = crate::HOST.get().cloned() else { return };
        // Off the lock: checking Pi takes a moment.
        std::thread::spawn(move || start(&shared, launch, false));
    }

    /// Why a new turn cannot start now, if it cannot.
    pub fn refuse_turn(&self) -> Option<String> {
        if !self.running {
            return Some(format!("The agent is not running: {}", self.down.as_deref().unwrap_or("it has not started")));
        }
        if self.run.is_some() {
            return Some("The agent is working; wait for it to finish".into());
        }
        self.refuse_busy()
    }

    /// Why nothing new can start now while the agent compacts or changes conversations.
    fn refuse_busy(&self) -> Option<String> {
        if self.compacting || self.ops.iter().any(|o| matches!(o.kind, OpKind::Compact)) {
            return Some("The agent is compacting the conversation; wait for it to finish".into());
        }
        if self.ops.iter().any(|o| matches!(o.kind, OpKind::ReloadFrom | OpKind::Reload)) {
            return Some("The agent is reloading its extensions, skills and prompt templates; wait for it to finish".into());
        }
        if !self.ops.is_empty() {
            return Some("The agent is changing conversations; wait for it to finish".into());
        }
        None
    }

    /// Why the conversation cannot change now (new, resume, fork, compact), if it cannot.
    fn refuse_conversation(&self) -> Option<String> {
        if !self.running {
            return Some(format!("The agent is not running: {}", self.down.as_deref().unwrap_or("it has not started")));
        }
        if self.run.is_some() || !self.pending.is_empty() {
            return Some("The agent is working; stop it or wait for it to finish".into());
        }
        self.refuse_busy()
    }

    /// A client's conversation action (`raw`, `drovx/…Conversation`): sent to the agent, and
    /// published or refused once it answers; refused at once when it cannot run now.
    pub fn converse(&mut self, hub: &mut crate::hub::Hub, action: StateAction, origin: Option<ActionOrigin>, raw: &Value) {
        let chat = hub.chat_uri.clone();
        let refuse = |hub: &mut crate::hub::Hub, action: StateAction, origin: Option<ActionOrigin>, why: &str| {
            hub.reject(&chat, action, origin, why);
        };
        if let Some(why) = self.refuse_conversation() {
            return refuse(hub, action, origin, &why);
        }
        let (kind, record) = match raw["type"].as_str().unwrap_or("") {
            "drovx/newConversation" => (OpKind::New, json!({ "type": "new_session" })),
            "drovx/resumeConversation" => {
                let id = raw["conversation"].as_str().unwrap_or("").to_owned();
                (OpKind::ResumeFrom(id), json!({ "type": "get_state" }))
            }
            "drovx/forkConversation" => {
                let turn = raw["turnId"].as_str().unwrap_or("");
                let turns = &hub.chat.turns;
                let Some(at) = turns.iter().position(|t| t.id == turn) else {
                    return refuse(hub, action, origin, &format!("No message {turn} in this conversation"));
                };
                if turns[at].message.origin.kind != ahp_types::state::MessageKind::User {
                    return refuse(hub, action, origin, "Only a user message can be forked");
                }
                let text = turns[at].message.text.clone();
                let later = turns[at + 1..].iter().filter(|t| t.message.origin.kind == ahp_types::state::MessageKind::User && t.message.text == text).count();
                (OpKind::ForkFrom { text, later }, json!({ "type": "get_fork_messages" }))
            }
            "drovx/compactConversation" => {
                let mut record = json!({ "type": "compact" });
                if let Some(i) = raw["instructions"].as_str().map(str::trim).filter(|i| !i.is_empty()) {
                    record["customInstructions"] = i.into();
                }
                (OpKind::Compact, record)
            }
            "drovx/treeConversation" => {
                let Some(entry) = raw["entryId"].as_str().filter(|e| !e.is_empty()) else {
                    return refuse(hub, action, origin, "No message to go back to (entryId)");
                };
                let mut args = json!({ "entryId": entry, "summarize": raw["summarize"] == true });
                if let Some(i) = raw["instructions"].as_str().map(str::trim).filter(|i| !i.is_empty()) {
                    args["instructions"] = i.into();
                }
                (OpKind::TreeFrom(format!("/{TREE_COMMAND} {args}")), json!({ "type": "get_commands" }))
            }
            "drovx/reloadAgent" => (OpKind::ReloadFrom, json!({ "type": "get_commands" })),
            _ => return refuse(hub, action, origin, "drovx's agent host does not take this action yet"),
        };
        self.op(kind, record, action, origin);
    }

    /// Sends `record` to the agent for a client's conversation action.
    fn op(&mut self, kind: OpKind, mut record: Value, action: StateAction, origin: Option<ActionOrigin>) {
        self.requests += 1;
        let request = format!("drovx-op-{}", self.requests);
        record["id"] = request.clone().into();
        self.send(record);
        self.ops.push(Op { request, kind, action, origin });
    }

    /// The agent's answer to a conversation action: refused with its reason (or an extension's
    /// cancel); else, the fork's message found, then forked; a compaction published (its
    /// progress came as events); a new, resumed or forked conversation shown in the chat.
    fn answered(&mut self, hub: &mut crate::hub::Hub, op: Op, v: &Value) {
        let chat = hub.chat_uri.clone();
        if v["success"] == false || v["data"]["cancelled"] == true {
            if matches!(op.kind, OpKind::LoginFrom | OpKind::Login) {
                hub.login_refresh_failed();
                return self.flush(hub);
            }
            let why = self.failure(hub, v["error"].as_str().unwrap_or("An extension of the agent cancelled it"));
            log(&format!("error: {} refused: {why}", v["command"].as_str().unwrap_or("command")));
            hub.reject(&chat, op.action, op.origin, why);
            return self.flush(hub);
        }
        // The message forked from, or gone back to: it comes back to the composer.
        let mut text = v["data"]["text"].as_str().map(str::to_owned);
        let reason = match op.kind {
            OpKind::ResumeFrom(id) => {
                self.session_file = v["data"]["sessionFile"].as_str().map(PathBuf::from);
                let Some(dir) = self.session_file.as_deref().and_then(std::path::Path::parent) else {
                    hub.reject(&chat, op.action, op.origin, "The agent keeps no conversations (it has no session folder)");
                    return;
                };
                let Some(path) = crate::sessions::find(dir, &id) else {
                    hub.reject(&chat, op.action, op.origin, &format!("No conversation {id} in this folder"));
                    return;
                };
                return self.op(OpKind::Resume, json!({ "type": "switch_session", "sessionPath": path }), op.action, op.origin);
            }
            OpKind::ForkFrom { text, later } => {
                let same: Vec<&Value> = v["data"]["messages"].as_array().into_iter().flatten().filter(|m| m["text"].as_str().map(str::trim) == Some(text.trim())).collect();
                let entry = same.len().checked_sub(later + 1).and_then(|i| same[i]["entryId"].as_str());
                let Some(entry) = entry else {
                    hub.reject(&chat, op.action, op.origin, "The agent has no such message to fork from");
                    return;
                };
                return self.op(OpKind::Fork, json!({ "type": "fork", "entryId": entry }), op.action, op.origin);
            }
            OpKind::Compact => {
                hub.emit(&chat, op.action, op.origin);
                return self.flush(hub);
            }
            OpKind::TreeFrom(prompt) => {
                let commands = v["data"]["commands"].as_array().into_iter().flatten();
                if !commands.into_iter().any(|c| c["name"] == TREE_COMMAND) {
                    let why = "The agent cannot go back in its conversation: drovx's extension for Pi did not load (see the agent pane's log)";
                    hub.reject(&chat, op.action, op.origin, why);
                    return self.flush(hub);
                }
                self.said = None;
                return self.op(OpKind::Tree, json!({ "type": "prompt", "message": prompt }), op.action, op.origin);
            }
            OpKind::LoginFrom => {
                if let Some(login) = hub.login()
                    && v["data"]["commands"].as_array().into_iter().flatten().any(|c| c["name"] == LOGIN_COMMAND)
                {
                    self.said = None;
                    let prompt = format!("/{LOGIN_COMMAND} {}", login["provider"]);
                    return self.op(OpKind::Login, json!({ "type":"prompt", "message":prompt }), op.action, None);
                }
                hub.login_refresh_failed();
                return self.flush(hub);
            }
            OpKind::Login => {
                if self.said.take().is_some_and(|s| s["ready"] == true) {
                    hub.clear_login();
                    self.send(json!({ "id": "drovx-models", "type": "get_available_models" }));
                    self.send(json!({ "id": "drovx-levels", "type": "get_available_thinking_levels" }));
                    self.send(json!({ "id": CONFIG_STATE, "type": "get_state" }));
                } else {
                    hub.login_refresh_failed();
                }
                return self.flush(hub);
            }
            OpKind::ReloadFrom => {
                let commands = v["data"]["commands"].as_array().into_iter().flatten();
                if !commands.into_iter().any(|c| c["name"] == RELOAD_COMMAND) {
                    let why = "The agent cannot reload: drovx's extension for Pi did not load (see the agent pane's log)";
                    hub.reject(&chat, op.action, op.origin, why);
                    return self.flush(hub);
                }
                self.said = None;
                return self.op(OpKind::Reload, json!({ "type": "prompt", "message": format!("/{RELOAD_COMMAND}") }), op.action, op.origin);
            }
            OpKind::Reload => {
                let said = self.said.take().unwrap_or_else(|| json!({ "error": "The agent did not say it reloaded" }));
                if said["reloaded"] != true {
                    let why = self.failure(hub, said["error"].as_str().unwrap_or("The agent did not say it reloaded"));
                    log(&format!("error: reload failed: {why}"));
                    hub.reject(&chat, op.action, op.origin, &format!("The agent could not reload: {why}"));
                    return self.flush(hub);
                }
                log("reloaded extensions, skills and prompt templates");
                hub.emit(&chat, op.action, op.origin);
                // Extensions may bring models of their own, or settings another model or level.
                self.send(json!({ "id": "drovx-models", "type": "get_available_models" }));
                self.send(json!({ "id": "drovx-levels", "type": "get_available_thinking_levels" }));
                self.send(json!({ "id": CONFIG_STATE, "type": "get_state" }));
                return self.flush(hub);
            }
            OpKind::Tree => {
                let said = self.said.take().unwrap_or_else(|| json!({ "error": "The agent did not say where it went" }));
                let why = said["error"].as_str().or(said["cancelled"].as_bool().filter(|c| *c).map(|_| "An extension of the agent cancelled it"));
                if let Some(why) = why {
                    let why = self.failure(hub, why);
                    log(&format!("error: tree jump refused: {why}"));
                    hub.reject(&chat, op.action, op.origin, why);
                    return self.flush(hub);
                }
                text = said["text"].as_str().map(str::to_owned);
                "tree"
            }
            OpKind::New => "new",
            OpKind::Resume => "resume",
            OpKind::Fork => "fork",
        };
        hub.clear_login();
        log(&format!("conversation: {reason}"));
        hub.emit(&chat, op.action, op.origin);
        let mut changed = json!({ "type": crate::hub::CONVERSATION_CHANGED, "reason": reason });
        if let Some(text) = text {
            changed["text"] = text.into();
        }
        hub.emit(&chat, StateAction::Unknown(changed), None);
        self.session_id = None;
        self.compactions.clear();
        hub.loaded = 0;
        // Its saved turns, model and thinking level; a resumed one is saved: Rex may bring it back.
        self.send(json!({ "id": if reason == "resume" { "drovx-state" } else { CONFIG_STATE }, "type": "get_state" }));
        self.send(json!({ "id": "drovx-history", "type": "get_messages" }));
        self.levels.clear();
        self.send(json!({ "id": "drovx-levels", "type": "get_available_thinking_levels" }));
    }

    /// A `listSessions` request: answered on `out` with the folder's conversations once the agent
    /// says where they are and which it is on.
    pub fn list(&mut self, out: Out<String>, id: Value) {
        self.requests += 1;
        let request = format!("drovx-list-{}", self.requests);
        self.send(json!({ "id": request, "type": "get_state" }));
        self.listing.push((request, out, id));
    }

    /// A `drovx/conversationTree` request: answered on `out` with Leo's messages on every branch
    /// of the conversation (`tree.rs`) once the agent sends its tree.
    pub fn tree(&mut self, out: Out<String>, id: Value) {
        self.requests += 1;
        let request = format!("drovx-tree-{}", self.requests);
        self.send(json!({ "id": request, "type": "get_tree" }));
        self.treeing.push((request, out, id));
    }

    /// Session token totals count the same context many times. Ask for Pi's current estimate.
    fn request_context(&self) {
        self.send(json!({ "id": "drovx-context", "type": "get_session_stats" }));
    }

    /// Publishes the chat's compactions.
    fn publish_compactions(&self, hub: &mut crate::hub::Hub) {
        let action = json!({ "type": crate::hub::COMPACTIONS, "compactions": self.compactions });
        hub.emit(&hub.chat_uri.clone(), StateAction::Unknown(action), None);
    }

    /// Where a compaction shows: after the turns so far (the one running included).
    fn turns_so_far(hub: &crate::hub::Hub) -> usize {
        hub.chat.turns.len() + usize::from(hub.chat.active_turn.is_some())
    }

    /// A turn drovx started (already published): send it to the agent.
    pub fn prompt(&mut self, turn: &str, message: &ahp_types::state::Message) {
        self.run = Some(Run::new(turn, false));
        log(&format!("working: {}", message.text.lines().next().unwrap_or("")));
        self.send(prompt_record(turn, message));
    }

    /// drovx cancelled `turn`: abort the agent, and drop the pending messages. Returns the turn's
    /// duration when it was the running one (the cancel is then published by the caller).
    pub fn cancel(&mut self, hub: &mut crate::hub::Hub, turn: &str) -> Option<i64> {
        let run = self.run.as_mut().filter(|r| r.turn == turn && !r.cancelled)?;
        run.cancelled = true;
        let duration = run.started.elapsed().as_millis() as i64;
        self.end_dialogs(hub);
        if !self.pending.is_empty() {
            // Before the abort: Pi goes on with what is left in its queue after one.
            self.send(json!({ "type": "clear_queue" }));
            self.drop_pending(hub);
        }
        self.send(json!({ "type": "abort" }));
        Some(duration)
    }

    fn failure<'a>(&self, hub: &mut crate::hub::Hub, why: &'a str) -> &'a str {
        let why = login::message(why);
        if why == login::REQUIRED {
            hub.require_login(self.provider.as_deref());
        }
        why
    }

    /// The agent died: end its turn with `why`; its pending messages go.
    fn fail(&mut self, hub: &mut crate::hub::Hub, why: &str) {
        self.end_dialogs(hub);
        if let Some(run) = self.run.take().filter(|r| !r.cancelled) {
            let chat = hub.chat_uri.clone();
            hub.emit(&chat, error_action(&run.turn, run.started.elapsed().as_millis() as i64, why), None);
        }
        self.drop_pending(hub);
    }

    /// Why a pending message `id` cannot be taken now, if it cannot.
    pub fn refuse_pending(&self, id: &str) -> Option<String> {
        if !self.running {
            return Some(format!("The agent is not running: {}", self.down.as_deref().unwrap_or("it has not started")));
        }
        if self.pending.iter().any(|p| p.id == id) {
            return Some("This message is already pending; a sent message cannot change".into());
        }
        self.refuse_busy()
    }

    /// A message to deliver while the agent works (its `chat/pendingMessageSet` published).
    pub fn queue(&mut self, hub: &mut crate::hub::Hub, id: &str, steering: bool, message: ahp_types::state::Message) {
        log(&format!("{}: {}", if steering { "steering" } else { "queued" }, message.text.lines().next().unwrap_or("")));
        self.pending.push(Pending { id: id.to_owned(), steering, message, sent: false, queued: false });
        self.flush(hub);
    }

    /// The first pending message `which` takes, steering before queued (Pi's delivery order).
    fn next_pending(&self, which: impl Fn(&Pending) -> bool) -> Option<usize> {
        let p = &self.pending;
        p.iter().position(|m| m.steering && which(m)).or_else(|| p.iter().position(|m| !m.steering && which(m)))
    }

    /// Sends the pending messages the agent does not have yet: into its run, once the agent has
    /// taken the turn's own message; when it is idle, the first one starts a turn.
    fn flush(&mut self, hub: &mut crate::hub::Hub) {
        match &self.run {
            Some(run) if run.asked && !run.cancelled => {
                for p in self.pending.iter_mut().filter(|p| !p.sent) {
                    p.sent = true;
                    let behavior = if p.steering { "steer" } else { "followUp" };
                    let mut record = prompt_record(&p.id, &p.message);
                    record["streamingBehavior"] = behavior.into();
                    if let Some(tx) = &self.stdin {
                        let _ = tx.send(record.to_string());
                    }
                }
            }
            Some(_) => {}
            None if self.running && self.refuse_busy().is_none() => {
                // Messages Pi queued and will not deliver now (its run ended early, or before it
                // took them): out of its queue, to be started in turn.
                if self.pending.iter().any(|p| p.queued) {
                    self.send(json!({ "type": "clear_queue" }));
                    for p in self.pending.iter_mut().filter(|p| p.queued) {
                        (p.sent, p.queued) = (false, false);
                    }
                }
                // Not while one the agent has not answered yet may start a run of its own.
                if self.pending.iter().any(|p| p.sent) {
                    return;
                }
                let Some(i) = self.next_pending(|p| !p.sent) else { return };
                let p = self.pending.remove(i);
                let turn = format!("turn-{}", hub.seq() + 1);
                let started = json!({ "type": "chat/turnStarted", "turnId": turn, "startedAt": crate::hub::now(), "message": p.message, "queuedMessageId": p.id });
                hub.emit(&hub.chat_uri.clone(), act(started), None);
                self.prompt(&turn, &p.message);
            }
            None => {}
        }
    }

    /// Removes pending message `i` without delivering it.
    fn unqueue(&mut self, hub: &mut crate::hub::Hub, i: usize) {
        let p = self.pending.remove(i);
        let kind = if p.steering { "steering" } else { "queued" };
        hub.emit(&hub.chat_uri.clone(), act(json!({ "type": "chat/pendingMessageRemoved", "kind": kind, "id": p.id })), None);
    }

    fn drop_pending(&mut self, hub: &mut crate::hub::Hub) {
        while !self.pending.is_empty() {
            self.unqueue(hub, 0);
        }
    }

    /// Pi delivered a message. Only user messages can take a pending prompt.
    fn begin(&mut self, hub: &mut crate::hub::Hub, message: &Value) {
        let turn = format!("turn-{}", hub.seq() + 1);
        let mut started = json!({ "type": "chat/turnStarted", "turnId": turn, "startedAt": crate::hub::now(), "message": turn_message(message) });
        if message["role"] == "user" && let Some(i) = self.next_pending(|p| p.sent) {
            let p = self.pending.remove(i);
            started["message"] = json!(p.message);
            started["queuedMessageId"] = p.id.into();
        }
        hub.emit(&hub.chat_uri.clone(), act(started), None);
        self.run = Some(Run::new(&turn, true));
        self.flush(hub);
    }

    /// A `completions` request for `prefix` (a command's name being typed, up to UTF-16
    /// `offset`): answered on `out` once the agent lists its commands.
    pub fn complete(&mut self, out: Out<String>, id: Value, prefix: String, offset: i64) {
        self.requests += 1;
        let request = format!("drovx-commands-{}", self.requests);
        self.send(json!({ "id": request, "type": "get_commands" }));
        self.completing.push(Completing { request, out, id, prefix, offset });
    }

    /// The agent's commands (`get_commands`) for the request waiting on them.
    fn commands(&mut self, v: &Value) {
        let Some(i) = self.completing.iter().position(|c| v["id"].as_str() == Some(c.request.as_str())) else { return };
        let c = self.completing.remove(i);
        if v["success"] == false {
            let _ = c.out.send(crate::hub::error(&c.id, -32603, v["error"].as_str().unwrap_or("the agent did not list its commands")));
            return;
        }
        let builtins = BUILTINS.iter().map(|(name, description)| json!({ "name": name, "description": description, "source": "drovx" }));
        let items: Vec<Value> = builtins
            .chain(v["data"]["commands"].as_array().into_iter().flatten().filter(|c| !c["name"].as_str().is_some_and(|n| BRIDGE_COMMANDS.contains(&n))).cloned())
            .filter_map(|cmd| {
                let name = format!("/{}", cmd["name"].as_str()?);
                name.starts_with(&c.prefix).then(|| {
                    let meta = json!({ "drovx/description": cmd["description"].as_str().unwrap_or(""), "drovx/source": cmd["source"] });
                    let attachment = json!({ "type": "simple", "label": name, "displayKind": "command", "_meta": meta });
                    json!({ "insertText": format!("{name} "), "rangeStart": 0, "rangeEnd": c.offset, "attachment": attachment })
                })
            })
            .collect();
        let _ = c.out.send(crate::hub::result(&c.id, json!({ "items": items })));
    }

    /// The agent's answer to pending message `i` being sent: refused or consumed at once (an
    /// extension's command, an input handler), it goes; queued, Pi delivers it later.
    fn sent(&mut self, hub: &mut crate::hub::Hub, i: usize, v: &Value) {
        if v["success"] == false {
            let why = self.failure(hub, v["error"].as_str().unwrap_or(""));
            log(&format!("error: pending message refused: {why}"));
            self.unqueue(hub, i);
        } else {
            match v["data"]["disposition"].as_str() {
                Some("handled") => self.unqueue(hub, i),
                Some("queued") => self.pending[i].queued = true,
                _ => {}
            }
        }
        self.flush(hub);
    }

    /// The chat's model and thinking level now (its config values).
    fn selected(hub: &crate::hub::Hub, key: &str) -> Option<String> {
        hub.chat.config.as_ref()?.values.get(key)?.as_str().map(str::to_owned)
    }

    /// The current model's name, for messages.
    fn model_name(&self, hub: &crate::hub::Hub) -> String {
        let id = Self::selected(hub, MODEL);
        let model = self.models.iter().find(|m| model_id(m) == id);
        model.and_then(|m| m["name"].as_str()).map(str::to_owned).or(id).unwrap_or_else(|| "The model".into())
    }

    /// Publishes the chat's model or thinking level as the agent has it now, when it changed.
    fn configure(&mut self, hub: &mut crate::hub::Hub, key: &str, value: Option<&str>) {
        let Some(value) = value.filter(|v| Self::selected(hub, key).as_deref() != Some(*v)) else { return };
        log(&format!("{}: {value}", if key == MODEL { "model" } else { "thinking level" }));
        hub.emit(&hub.chat_uri.clone(), act(json!({ "type": "chat/configChanged", "config": { key: value } })), None);
    }

    /// Publishes the agent's models (the root's agent's), the current one with its thinking
    /// levels, when they changed.
    fn publish_models(&mut self, hub: &mut crate::hub::Hub) {
        let current = Self::selected(hub, MODEL);
        let models: Vec<Value> = self
            .models
            .iter()
            .filter_map(|m| {
                let id = model_id(m)?;
                let mut info = json!({ "id": id, "provider": "pi", "name": m["name"].as_str().unwrap_or(&id), "vendor": m["provider"] });
                if let Some(n) = m["contextWindow"].as_i64() {
                    info["maxContextWindow"] = n.into();
                }
                if let Some(n) = m["maxTokens"].as_i64() {
                    info["maxOutputTokens"] = n.into();
                }
                if let Some(input) = m["input"].as_array() {
                    info["supportsVision"] = input.iter().any(|i| i == "image").into();
                }
                if current.as_deref() == Some(id.as_str()) && !self.levels.is_empty() {
                    let level = json!({ "type": "string", "title": "Thinking level", "enum": self.levels });
                    info["configSchema"] = json!({ "type": "object", "properties": { THINKING: level } });
                }
                Some(info)
            })
            .collect();
        let mut agents = serde_json::to_value(&hub.root.agents).unwrap_or_else(|_| json!([]));
        if agents[0]["models"] == json!(models) {
            return;
        }
        agents[0]["models"] = json!(models);
        hub.emit(ahp_types::ROOT_RESOURCE_URI, act(json!({ "type": "root/agentsChanged", "agents": agents })), None);
    }

    /// A client's `chat/configChanged` (`config`, the values it sets): the model, set once the
    /// agent has switched to it, or the thinking level, among the current model's. Published or
    /// refused here (a model, when the agent answers).
    pub fn set_config(&mut self, hub: &mut crate::hub::Hub, action: StateAction, origin: Option<ActionOrigin>, config: &serde_json::Map<String, Value>) {
        let chat = hub.chat_uri.clone();
        let refuse = |hub: &mut crate::hub::Hub, why: String| {
            hub.reject(&chat, action.clone(), origin.clone(), &why);
        };
        if !self.running {
            return refuse(hub, format!("The agent is not running: {}", self.down.as_deref().unwrap_or("it has not started")));
        }
        let (key, value) = match config.iter().next() {
            Some((k, Value::String(v))) if config.len() == 1 && (k == MODEL || k == THINKING) => (k.as_str(), v.as_str()),
            _ => return refuse(hub, "drovx's agent host sets the model and thinkingLevel, one at a time, as text".into()),
        };
        if key == THINKING {
            if !self.levels.iter().any(|l| l == value) {
                return refuse(hub, format!("{} does not support thinking level {value:?} (it supports {})", self.model_name(hub), self.levels.join(", ")));
            }
            hub.emit(&chat, action, origin);
            self.send(json!({ "type": "set_thinking_level", "level": value }));
            return;
        }
        let Some(model) = self.models.iter().find(|m| model_id(m).as_deref() == Some(value)) else {
            return refuse(hub, format!("{value} is not one of the agent's models"));
        };
        self.requests += 1;
        let request = format!("drovx-model-{}", self.requests);
        self.send(json!({ "id": request, "type": "set_model", "provider": model["provider"], "modelId": model["id"] }));
        self.setting.push((request, action, origin));
    }

    /// The agent's answer to a client's model change `i`: published, then the new model's levels
    /// asked for; or refused with the agent's reason.
    fn model_set(&mut self, hub: &mut crate::hub::Hub, i: usize, v: &Value) {
        let (_, action, origin) = self.setting.remove(i);
        let chat = hub.chat_uri.clone();
        if v["success"] == false {
            let why = login::message(v["error"].as_str().unwrap_or("the agent did not switch models"));
            if why == login::REQUIRED {
                let id = json!(action)["config"][MODEL].clone();
                let model = self.models.iter().find(|m| model_id(m).as_deref() == id.as_str());
                hub.require_login(model.and_then(|m| m["provider"].as_str()));
            }
            log(&format!("error: model refused: {why}"));
            hub.reject(&chat, action, origin, why);
            return;
        }
        hub.clear_login();
        log(&format!("model: {}", model_id(&v["data"]).unwrap_or_default()));
        hub.emit(&chat, action, origin);
        // The old model's levels are no longer the current one's.
        self.levels.clear();
        self.send(json!({ "id": "drovx-levels", "type": "get_available_thinking_levels" }));
        self.send(json!({ "id": CONFIG_STATE, "type": "get_state" }));
    }

    /// One record from the agent.
    pub fn record(&mut self, hub: &mut crate::hub::Hub, v: &Value) {
        let chat = hub.chat_uri.clone();
        let pending = v["id"].as_str().and_then(|id| self.pending.iter().position(|p| p.id == id)).filter(|_| v["type"] == "response");
        if let Some(i) = pending {
            return self.sent(hub, i, v);
        }
        let setting = v["id"].as_str().and_then(|id| self.setting.iter().position(|s| s.0 == id)).filter(|_| v["type"] == "response");
        if let Some(i) = setting {
            return self.model_set(hub, i, v);
        }
        let op = v["id"].as_str().and_then(|id| self.ops.iter().position(|o| o.request == id)).filter(|_| v["type"] == "response");
        if let Some(i) = op {
            let op = self.ops.remove(i);
            return self.answered(hub, op, v);
        }
        let treeing = v["id"].as_str().and_then(|id| self.treeing.iter().position(|t| t.0 == id)).filter(|_| v["type"] == "response");
        if let Some(i) = treeing {
            let (_, out, id) = self.treeing.remove(i);
            let _ = out.send(if v["success"] == false {
                crate::hub::error(&id, -32603, v["error"].as_str().unwrap_or("the agent did not send its conversation's tree"))
            } else {
                crate::hub::result(&id, json!({ "items": crate::tree::rows(&v["data"]) }))
            });
            return;
        }
        match v["type"].as_str().unwrap_or("") {
            "response" if v["command"] == "get_commands" => self.commands(v),
            "response" if v["command"] == "get_session_stats" => {
                let usage = &v["data"]["contextUsage"];
                // Tokens can be null after compaction. Never retain the pre-compaction count.
                let usage = json!({ "tokens": usage["tokens"].as_u64(), "contextWindow": usage["contextWindow"].as_u64() });
                if hub.chat.meta.as_ref().and_then(|m| m.get(crate::hub::CONTEXT)) != Some(&usage) {
                    hub.emit(&chat, StateAction::Unknown(json!({ "type": crate::hub::CONTEXT, "usage": usage })), None);
                }
            }
            "response" if v["success"] == false => {
                let why = login::message(v["error"].as_str().unwrap_or("the agent refused the command"));
                let ours = self.run.as_ref().is_some_and(|r| v["id"].as_str() == Some(r.turn.as_str()));
                log(&format!("error: {} failed: {why}", v["command"].as_str().unwrap_or("command")));
                if ours {
                    let why = self.failure(hub, why);
                    self.fail(hub, why);
                }
            }
            "response" if v["command"] == "prompt" && v["data"]["disposition"] == "handled" => {
                // An extension's command took the prompt: no run follows.
                if let Some(run) = self.run.take_if(|r| v["id"].as_str() == Some(r.turn.as_str()) && !r.asked && !r.cancelled) {
                    self.end_dialogs(hub);
                    hub.emit(&chat, act(json!({ "type": "chat/turnComplete", "turnId": run.turn, "duration": run.started.elapsed().as_millis() as i64 })), None);
                    self.flush(hub);
                }
            }
            "response" if v["command"] == "get_state" => {
                self.session_file = v["data"]["sessionFile"].as_str().map(PathBuf::from);
                self.session_id = v["data"]["sessionId"].as_str().map(str::to_owned);
                // After a run (the conversation is saved by then), not before the first message.
                if let Some(id) = v["data"]["sessionId"].as_str().filter(|_| v["id"] == "drovx-state") {
                    self.resumable(hub, id);
                }
                if let Some(i) = self.listing.iter().position(|l| v["id"].as_str() == Some(l.0.as_str())) {
                    let (_, out, id) = self.listing.remove(i);
                    let (dir, cwd, current) = (self.session_file.as_deref().and_then(std::path::Path::parent).map(PathBuf::from), self.launch.cwd.clone(), self.session_id.clone());
                    // Off the lock: a folder of long conversations takes a while to read.
                    std::thread::spawn(move || {
                        let items = dir.map(|d| crate::sessions::list(&d, &cwd, current.as_deref())).unwrap_or_default();
                        let _ = out.send(crate::hub::result(&id, json!({ "items": items })));
                    });
                }
                self.provider = v["data"]["model"]["provider"].as_str().map(str::to_owned);
                let model = model_id(&v["data"]["model"]);
                self.configure(hub, MODEL, model.as_deref());
                self.configure(hub, THINKING, v["data"]["thinkingLevel"].as_str());
                self.publish_models(hub);
                // Startup, conversation/model changes and settled runs, not list requests.
                if v["id"] == CONFIG_STATE || v["id"] == "drovx-state" {
                    self.request_context();
                }
            }
            "response" if v["command"] == "get_available_models" => {
                self.models = v["data"]["models"].as_array().cloned().unwrap_or_default();
                if self.provider.is_none() && v["data"]["models"].as_array().is_some_and(Vec::is_empty) && hub.login().is_none() {
                    hub.require_login(None);
                }
                self.publish_models(hub);
            }
            "response" if v["command"] == "get_available_thinking_levels" => {
                self.levels = v["data"]["levels"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_owned)).collect();
                self.publish_models(hub);
            }
            "thinking_level_changed" => self.configure(hub, THINKING, v["level"].as_str()),
            "response" if v["command"] == "get_messages" => {
                let messages = v["data"]["messages"].as_array().cloned().unwrap_or_default();
                self.history(hub, &messages);
                // The agent found the conversation it started on: Rex may bring it back again.
                if let Some(id) = self.launch.session.take() {
                    self.resumable(hub, &id);
                }
            }
            "compaction_start" => {
                self.compacting = true;
                log("compacting the conversation");
                let at = Self::turns_so_far(hub);
                self.compactions.push(json!({ "id": format!("compaction-{}", hub.seq() + 1), "turns": at, "state": "running", "reason": v["reason"], "startedAt": crate::hub::now() }));
                self.publish_compactions(hub);
            }
            "compaction_end" => {
                self.compacting = false;
                self.request_context();
                let r = &v["result"];
                let Some(c) = self.compactions.iter_mut().rev().find(|c| c["state"] == "running") else { return };
                if r.is_object() {
                    c["state"] = "done".into();
                    (c["tokensBefore"], c["tokensAfter"], c["summary"]) = (r["tokensBefore"].clone(), r["estimatedTokensAfter"].clone(), r["summary"].clone());
                    log(&format!("compacted: {} → {} tokens", r["tokensBefore"], r["estimatedTokensAfter"]));
                } else if v["aborted"] == true {
                    c["state"] = "stopped".into();
                    log("compaction stopped");
                } else {
                    c["state"] = "failed".into();
                    let why = login::message(v["errorMessage"].as_str().unwrap_or("the compaction failed"));
                    if why == login::REQUIRED {
                        hub.require_login(self.provider.as_deref());
                    }
                    c["error"] = why.into();
                    log(&format!("error: compaction failed: {}", c["error"].as_str().unwrap_or("")));
                }
                self.publish_compactions(hub);
                self.flush(hub);
            }
            "message_start" if starts_turn(&v["message"]) => {
                let message = &v["message"];
                match self.run.as_mut() {
                    Some(run) if run.cancelled => {}
                    // The turn's own message: the agent takes pending messages from now on.
                    Some(run) if !run.asked => {
                        run.asked = true;
                        self.flush(hub);
                    }
                    // A message Pi delivered mid-run: the turn so far is done; it starts the next.
                    Some(run) => {
                        let (turn, duration) = (run.turn.clone(), run.started.elapsed().as_millis() as i64);
                        self.end_dialogs(hub);
                        hub.emit(&chat, act(json!({ "type": "chat/turnComplete", "turnId": turn, "duration": duration })), None);
                        self.begin(hub, message);
                    }
                    // A turn the agent started itself (an extension's prompt, a message it queued).
                    None => self.begin(hub, message),
                }
            }
            "message_start" if v["message"]["role"] == "assistant" => {
                if let Some(run) = &mut self.run {
                    run.message += 1;
                    run.parts.clear();
                }
            }
            "message_update" => {
                let Some(run) = self.run.as_mut().filter(|r| !r.cancelled) else { return };
                let e = &v["assistantMessageEvent"];
                let index = e["contentIndex"].as_u64().unwrap_or(0);
                let event = e["type"].as_str().unwrap_or("");
                match event {
                    "text_start" | "thinking_start" => {
                        block(hub, run, index, event.starts_with("thinking"));
                    }
                    "text_delta" | "thinking_delta" => {
                        stream(hub, run, index, event.starts_with("thinking"), e["delta"].as_str().unwrap_or(""), false);
                    }
                    "text_end" | "thinking_end" => {
                        // The authoritative text: send what the deltas missed, if any.
                        let full = e["content"].as_str().unwrap_or("");
                        let thinking = event.starts_with("thinking");
                        block(hub, run, index, thinking);
                        let so_far = match run.parts.get(&index) {
                            Some(Block::Text(_, t) | Block::Thinking(_, t, _)) => t.clone(),
                            _ => String::new(),
                        };
                        let rest = full.strip_prefix(so_far.as_str()).unwrap_or("");
                        stream(hub, run, index, thinking, rest, true);
                    }
                    "toolcall_start" => {
                        let id = e["id"].as_str().unwrap_or("").to_owned();
                        let name = e["toolName"].as_str().unwrap_or("tool").to_owned();
                        start_call(hub, run, &id, &name);
                        run.parts.insert(index, Block::Tool(id));
                    }
                    "toolcall_delta" => {
                        if let Some(Block::Tool(id)) = run.parts.get(&index) {
                            let delta = e["delta"].as_str().unwrap_or("");
                            hub.emit(&chat, act(json!({ "type": "chat/toolCallDelta", "turnId": run.turn, "toolCallId": id, "content": delta })), None);
                        }
                    }
                    "toolcall_end" => {
                        let call = &e["toolCall"];
                        let id = call["id"].as_str().unwrap_or("").to_owned();
                        if let Some(c) = run.calls.get_mut(&id) {
                            c.args = call["arguments"].clone();
                            let label = steps::invocation(&c.name, &c.args, &self.launch.cwd);
                            hub.emit(&chat, act(json!({ "type": "chat/toolCallDelta", "turnId": run.turn, "toolCallId": id, "invocationMessage": label })), None);
                        }
                    }
                    _ => {}
                }
            }
            "tool_execution_start" => {
                let Some(run) = self.run.as_mut().filter(|r| !r.cancelled) else { return };
                let (id, name, args) = (v["toolCallId"].as_str().unwrap_or(""), v["toolName"].as_str().unwrap_or("tool"), &v["args"]);
                if !run.calls.contains_key(id) {
                    start_call(hub, run, id, name);
                }
                if let Some(c) = run.calls.get_mut(id) {
                    c.args = args.clone();
                }
                self.dialogs.call_started(id, name, args);
                let label = steps::invocation(name, args, &self.launch.cwd);
                let input = serde_json::to_string(args).unwrap_or_default();
                let ready = json!({ "type": "chat/toolCallReady", "turnId": run.turn, "toolCallId": id, "invocationMessage": label, "toolInput": input, "confirmed": "not-needed" });
                hub.emit(&chat, act(ready), None);
            }
            "tool_execution_update" => {
                let Some(run) = self.run.as_mut().filter(|r| !r.cancelled) else { return };
                let Some(call) = v["toolCallId"].as_str().and_then(|id| run.calls.get_mut(id)) else { return };
                if call.previewed.is_some_and(|at| at.elapsed() < PREVIEW_EVERY) {
                    return;
                }
                call.previewed = Some(Instant::now());
                let content = steps::preview(&v["partialResult"]["content"]);
                let action = json!({ "type": "chat/toolCallContentChanged", "turnId": run.turn, "toolCallId": v["toolCallId"], "content": content });
                hub.emit(&chat, act(action), None);
            }
            "tool_execution_end" => {
                let Some(run) = self.run.as_ref().filter(|r| !r.cancelled) else { return };
                let id = v["toolCallId"].as_str().unwrap_or("");
                let name = v["toolName"].as_str().unwrap_or("tool");
                let args = run.calls.get(id).map(|c| c.args.clone()).unwrap_or(Value::Null);
                let action = steps::complete(&run.turn, id, name, &args, v, &self.launch.cwd);
                log(&format!("  {}", action["result"]["pastTenseMessage"].as_str().unwrap_or(name)));
                let stdin = &self.stdin;
                self.dialogs.call_ended(hub, id, &|r| send_to(stdin, r));
                hub.emit(&chat, act(action), None);
            }
            "message_end" if v["message"]["role"] == "assistant" => {
                if v["message"]["stopReason"] == "toolUse" {
                    self.request_context();
                }
                let thinking = Self::selected(hub, THINKING);
                if let Some(run) = &mut self.run {
                    let m = &v["message"];
                    if m["stopReason"] == "error" {
                        let why = login::message(m["errorMessage"].as_str().unwrap_or("the model failed"));
                        let provider = m["provider"].as_str().or(self.provider.as_deref());
                        run.error = Some((why.to_owned(), provider.map(str::to_owned)));
                    } else {
                        run.error = None;
                        // A post-answer compaction can need login before agent_settled.
                        if !run.cancelled && m["stopReason"] != "aborted" {
                            hub.clear_login();
                        }
                    }
                    // What the turn used so far, after each of its messages.
                    if !run.cancelled && run.usage.add(m) {
                        hub.emit(&chat, act(run.usage.action(&run.turn, thinking.as_deref())), None);
                    }
                }
            }
            "agent_settled" => {
                // The conversation is saved now (its first message at the latest): which is it?
                self.send(json!({ "id": "drovx-state", "type": "get_state" }));
                self.end_dialogs(hub);
                if let Some(run) = self.run.take().filter(|r| !r.cancelled) {
                    let duration = run.started.elapsed().as_millis() as i64;
                    if v["aborted"] == true {
                        log("aborted");
                        hub.emit(&chat, act(json!({ "type": "chat/turnCancelled", "turnId": run.turn, "duration": duration })), None);
                    } else if let Some((why, provider)) = run.error {
                        if why == login::REQUIRED {
                            hub.require_login(provider.as_deref());
                        }
                        log(&format!("error: {why}"));
                        hub.emit(&chat, error_action(&run.turn, duration, &why), None);
                    } else {
                        log(&format!("done in {:.1} s", duration as f64 / 1000.));
                        hub.emit(&chat, act(json!({ "type": "chat/turnComplete", "turnId": run.turn, "duration": duration })), None);
                    }
                }
                self.flush(hub);
            }
            "extension_ui_request" if v["statusKey"] == "drovx-tasks" => {}
            // The bridge's word on a jump in the tree, before its prompt's answer.
            "extension_ui_request" if v["method"] == "setStatus" && v["statusKey"].as_str().is_some_and(|k| BRIDGE_COMMANDS.contains(&k)) => {
                self.said = v["statusText"].as_str().and_then(|s| serde_json::from_str(s).ok());
            }
            // A bridge command that threw (a reload that failed), before its prompt's answer.
            "extension_error" if v["extensionPath"] == format!("command:{RELOAD_COMMAND}") => {
                self.said = Some(json!({ "error": v["error"].as_str().unwrap_or("the reload failed") }));
            }
            "extension_ui_request" => {
                let stdin = &self.stdin;
                self.dialogs.request(hub, v, &|r| send_to(stdin, r));
            }
            _ => {}
        }
    }
}

impl Agent {
    /// A resumed conversation's saved messages (Pi's `get_messages`) as finished turns: each user
    /// message or delegate completion starts one; the assistant's text, thinking and tool calls (with their results)
    /// are its parts; its last answer's stop reason ends it. The status counts only later turns.
    fn history(&mut self, hub: &mut crate::hub::Hub, messages: &[Value]) {
        let chat = hub.chat_uri.clone();
        hub.loaded = hub.chat.turns.len() + messages.iter().filter(|m| starts_turn(m)).count();
        let at = |m: &Value| m["timestamp"].as_i64().unwrap_or(0);
        // The turn being rebuilt: its ID, when it started and last changed, and its last answer;
        // what its answers used.
        let mut turn: Option<(String, i64, i64, Value)> = None;
        let mut usage = Usage::default();
        let mut calls: HashMap<String, (String, Value)> = HashMap::new();
        let end = |hub: &mut crate::hub::Hub, turn: Option<(String, i64, i64, Value)>, usage: &mut Usage| {
            let Some((id, started, last, answer)) = turn else { return };
            let duration = (last - started).max(0);
            // What it used (the thinking level it ran at is not saved with the messages).
            let used = std::mem::take(usage);
            if used.any {
                hub.emit(&hub.chat_uri.clone(), act(used.action(&id, None)), None);
            }
            let action = match answer["stopReason"].as_str() {
                Some("error") => error_action(&id, duration, answer["errorMessage"].as_str().unwrap_or("the model failed")),
                Some("aborted") => act(json!({ "type": "chat/turnCancelled", "turnId": id, "duration": duration })),
                _ => act(json!({ "type": "chat/turnComplete", "turnId": id, "duration": duration })),
            };
            hub.emit(&hub.chat_uri.clone(), action, None);
        };
        for (n, m) in messages.iter().enumerate() {
            match m["role"].as_str().unwrap_or("") {
                _ if starts_turn(m) => {
                    end(hub, turn.take(), &mut usage);
                    let id = format!("past-{n}");
                    let started = jiff::Timestamp::from_millisecond(at(m)).map(|t| t.to_string()).unwrap_or_else(|_| crate::hub::now());
                    let message = turn_message(m);
                    hub.emit(&chat, act(json!({ "type": "chat/turnStarted", "turnId": id, "startedAt": started, "message": message })), None);
                    turn = Some((id, at(m), at(m), Value::Null));
                }
                "assistant" => {
                    let Some((id, _, last, answer)) = turn.as_mut() else { continue };
                    for (i, block) in m["content"].as_array().into_iter().flatten().enumerate() {
                        let part = format!("{id}-m{n}-{i}");
                        match block["type"].as_str().unwrap_or("") {
                            "text" => {
                                let part = json!({ "kind": "markdown", "id": part, "content": block["text"] });
                                hub.emit(&chat, act(json!({ "type": "chat/responsePart", "turnId": id, "part": part })), None);
                            }
                            "thinking" if block["thinking"].as_str().is_some_and(|t| !t.trim().is_empty()) => {
                                let part = json!({ "kind": "reasoning", "id": part, "content": block["thinking"] });
                                hub.emit(&chat, act(json!({ "type": "chat/responsePart", "turnId": id, "part": part })), None);
                            }
                            "toolCall" => {
                                let (call, name, args) = (block["id"].as_str().unwrap_or(""), block["name"].as_str().unwrap_or("tool"), &block["arguments"]);
                                let label = steps::invocation(name, args, &self.launch.cwd);
                                hub.emit(&chat, act(json!({ "type": "chat/toolCallStart", "turnId": id, "toolCallId": call, "toolName": name, "displayName": name })), None);
                                let input = serde_json::to_string(args).unwrap_or_default();
                                let ready = json!({ "type": "chat/toolCallReady", "turnId": id, "toolCallId": call, "invocationMessage": label, "toolInput": input, "confirmed": "not-needed" });
                                hub.emit(&chat, act(ready), None);
                                calls.insert(call.to_owned(), (name.to_owned(), args.clone()));
                            }
                            _ => {}
                        }
                    }
                    *last = at(m);
                    *answer = m.clone();
                    usage.add(m);
                }
                "compactionSummary" => {
                    let at = Self::turns_so_far(hub);
                    self.compactions.push(json!({ "id": format!("past-compaction-{n}"), "turns": at, "state": "done", "tokensBefore": m["tokensBefore"], "summary": m["summary"] }));
                }
                // What a jump in the tree kept of the branch it left: shown as a compaction is.
                "branchSummary" => {
                    let at = Self::turns_so_far(hub);
                    self.compactions.push(json!({ "id": format!("past-branch-{n}"), "turns": at, "state": "done", "kind": "branch", "summary": m["summary"] }));
                }
                "toolResult" => {
                    let Some((id, _, last, _)) = turn.as_mut() else { continue };
                    let call = m["toolCallId"].as_str().unwrap_or("");
                    let Some((name, args)) = calls.get(call) else { continue };
                    let end = json!({ "result": { "content": m["content"], "details": m["details"] }, "isError": m["isError"] });
                    if name == crate::dialogs::ASK_TOOL && m["details"].get("answers").is_some() {
                        crate::dialogs::past_ask(hub, call, args, &m["details"]["answers"]);
                    }
                    hub.emit(&chat, act(steps::complete(id, call, name, args, &end, &self.launch.cwd)), None);
                    *last = at(m);
                }
                _ => {}
            }
        }
        end(hub, turn, &mut usage);
        if !self.compactions.is_empty() {
            self.publish_compactions(hub);
        }
        log(&format!("loaded {} earlier turns", hub.chat.turns.len()));
    }
}

/// The part for text or thinking block `index` of the current message (Markdown or reasoning),
/// made (and published) the first time.
fn block(hub: &mut crate::hub::Hub, run: &mut Run, index: u64, thinking: bool) -> String {
    if let Some(Block::Text(id, _) | Block::Thinking(id, _, _)) = run.parts.get(&index) {
        return id.clone();
    }
    let id = format!("{}-m{}-{index}", run.turn, run.message);
    let chat = hub.chat_uri.clone();
    let part = if thinking {
        json!({ "kind": "reasoning", "id": id, "content": "", "startedAt": crate::hub::now() })
    } else {
        json!({ "kind": "markdown", "id": id, "content": "" })
    };
    hub.emit(&chat, act(json!({ "type": "chat/responsePart", "turnId": run.turn, "part": part })), None);
    run.parts.insert(index, if thinking { Block::Thinking(id.clone(), String::new(), Instant::now()) } else { Block::Text(id.clone(), String::new()) });
    id
}

/// Appends `delta` to text or thinking block `index`; `end`: the block is complete (a thinking
/// block then records how long it took).
fn stream(hub: &mut crate::hub::Hub, run: &mut Run, index: u64, thinking: bool, delta: &str, end: bool) {
    let id = block(hub, run, index, thinking);
    let chat = hub.chat_uri.clone();
    let (text, started) = match run.parts.get_mut(&index) {
        Some(Block::Text(_, t)) => (t, None),
        Some(Block::Thinking(_, t, at)) => (t, Some(*at)),
        _ => return,
    };
    text.push_str(delta);
    if thinking {
        let duration = started.filter(|_| end).map(|at| at.elapsed().as_millis() as i64);
        if delta.is_empty() && duration.is_none() {
            return;
        }
        let mut action = json!({ "type": "chat/reasoning", "turnId": run.turn, "partId": id, "content": delta });
        if let Some(ms) = duration {
            action["duration"] = ms.into();
        }
        hub.emit(&chat, act(action), None);
    } else if !delta.is_empty() {
        hub.emit(&chat, act(json!({ "type": "chat/delta", "turnId": run.turn, "partId": id, "content": delta })), None);
    }
}

/// A tool call starts: it streams its arguments until the agent runs it.
fn start_call(hub: &mut crate::hub::Hub, run: &mut Run, id: &str, name: &str) {
    let chat = hub.chat_uri.clone();
    hub.emit(&chat, act(json!({ "type": "chat/toolCallStart", "turnId": run.turn, "toolCallId": id, "toolName": name, "displayName": name })), None);
    run.calls.insert(id.to_owned(), Call { name: name.to_owned(), args: Value::Null, previewed: None });
}

fn error_action(turn: &str, duration: i64, why: &str) -> StateAction {
    let why = login::message(why);
    let kind = if why == login::REQUIRED { "auth" } else { "agent" };
    act(json!({ "type": "chat/error", "turnId": turn, "duration": duration, "part": { "kind": "error", "error": { "errorType": kind, "message": why } } }))
}
