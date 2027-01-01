//! Agent panes: a pane whose Rex block runs drovx's agent host (`agent-host/`), shown as the
//! chat instead of a terminal (ADR 0004).
//!
//! On SSH hosts Rex's block label identifies the pane and drovx forwards its socket to
//! a private directory. IDs for drafts and chats are scoped to that host.
//! Locally drovx finds an agent pane by its socket: the host serves the conversation over AHP on
//! `<state>/drovx/agents/<block>.sock`, named by the block's ID (the same rule as the host's).
//! Every agent pane of every workspace gets a [`Conversation`] (main.rs), which keeps an AHP
//! client connected: it initializes, subscribes to the chat the host names, applies the actions
//! it receives with the shared `ahp` reducers, and reconnects (`reconnect`, from the last action
//! it saw and the run of the host it knew) when the connection drops; a reply still streaming
//! comes back whole. A socket nobody listens on is a host that is gone: the pane says its agent
//! ended, and drovx keeps trying, since Rex may bring the host back (ADR 0005). The chat shard
//! reads it through `@drovx/chat` (host.rs) and sends prompts, steering and queued messages
//! (`chat/pendingMessageSet`) and cancels as AHP actions, and asks for `/` and `@` completions (AHP's
//! `completions`). It also reads the root channel, which lists the models the agent can use; the
//! chat's model and thinking level are its config values, set with `chat/configChanged`. The
//! conversation changes with drovx's own actions (agent-host's `pi.rs`): `drovx/newConversation`,
//! `drovx/resumeConversation`, `drovx/forkConversation` and `drovx/compactConversation`, refused
//! here at once while the agent works; the host's `drovx/conversationChanged` replaces the chat's
//! turns, and `drovx/compactions` lists the compactions. AHP's `listSessions` lists the folder's
//! conversations. `/tree`: the host's `drovx/conversationTree` request lists Leo's messages on every
//! branch of the conversation, and `drovx/treeConversation` goes back to one of them in the same
//! conversation (with a summary of the branch left, if asked), its turns then replaced as for a
//! fork; while it goes, `state()`'s `moving` says so. `/reload`: `drovx/reloadAgent` has the agent
//! reload its extensions, skills, prompt templates and settings in the same conversation;
//! `state()`'s `reload` says it runs, then that it is done (or the refusal is the notice).
//! A host too old to take it refuses it as unknown: the notice then says what to do. The agent's questions (AHP input requests: Pi's dialogs and `ask_user`) are
//! `state()`'s `ask` while one is open, answered with `chat/inputCompleted` (accepted with the
//! answers, or declined: dismissed), and each turn's `asks` once answered (`ask.rs`); the agent
//! status is then Needs you. drovx says it answers them (`initialize`'s and `reconnect`'s
//! `_meta["drovx/asks"]`): to a drovx that does not, the host cancels them as before. The composer's unsent text (the draft) is kept on disk per agent pane,
//! `<state>/drovx/drafts/<block>.txt`, until the pane goes.
//!
//! When the agent is down the chat can start it again ([`Conversation::start_again`]): the host
//! starts its agent again (`drovx/restartAgent`) when the agent exited, crashed or could not
//! start; a pane whose host is gone, or speaks another drovx protocol than this drovx
//! (`initialize`'s `_meta["drovx/protocol"]`), is replaced by a new agent pane on the
//! conversation it was on, in its folder (`drovx/conversation`, kept on disk in
//! `<state>/drovx/panes/<block>.json` so it outlives the host). Agent panes' blocks are labelled
//! [`LABEL`]: one whose host exited before serving its socket could not start, and shows its
//! terminal with a line saying so (`rex/client.rs`).
//!
//! `drovx check chat --recording FILE` feeds a recorded conversation instead ([`Conversation::recorded`]):
//! the lines the host sent (snapshots and actions), one JSON message per line; what the chat
//! sends goes to the check's log instead of a host.

pub mod images;
mod inline;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ahp_types::actions::{ActionEnvelope, StateAction};
use ahp_types::state::{ChatState, ResponsePart, RootState};
use serde_json::{Value, json};

/// The `_meta` key and action type of the host's report on its agent (agent-host's `hub.rs`).
const AGENT_META: &str = "drovx/agent";

/// The `_meta` key and action type of the conversation's compactions (agent-host's `hub.rs`).
const COMPACTIONS: &str = "drovx/compactions";

/// Latest context estimate (tokens and window), also carried in snapshots.
const CONTEXT: &str = "drovx/contextUsage";

/// The `_meta` key and action type of the conversation the pane is on and its folder (agent-host's
/// `hub.rs`).
const CONVERSATION: &str = "drovx/conversation";

/// What drovx says to its agent host beyond AHP, as a number (agent-host's `PROTOCOL`): a host
/// that says another one comes from a drovx build this one cannot speak with.
const PROTOCOL: u64 = 1;

/// Applies the host's own chat actions as the host does (agent-host's `hub.rs` `apply_drovx`).
fn apply_drovx(chat: &mut ChatState, raw: &Value) {
    match raw["type"].as_str().unwrap_or("") {
        AGENT_META => {
            chat.meta.get_or_insert_with(Default::default).insert(AGENT_META.into(), json!({ "state": raw["state"], "message": raw["message"] }));
        }
        CONTEXT => {
            chat.meta.get_or_insert_with(Default::default).insert(CONTEXT.into(), raw["usage"].clone());
        }
        "drovx/subagent" => {
            let Some(id) = raw["task"]["id"].as_str() else { return };
            let tasks = chat.meta.get_or_insert_with(Default::default).entry("drovx/subagents").or_insert_with(|| json!({}));
            let child = &mut tasks[id];
            child["task"] = raw["task"].clone();
            if let (Some(messages), Some(rows)) = (child["messages"].as_array_mut(), raw["append"].as_array()) {
                messages.extend_from_slice(rows);
            } else {
                child["messages"] = raw["append"].clone();
            }
        }
        COMPACTIONS => {
            chat.meta.get_or_insert_with(Default::default).insert(COMPACTIONS.into(), raw["compactions"].clone());
        }
        CONVERSATION => {
            chat.meta.get_or_insert_with(Default::default).insert(CONVERSATION.into(), json!({ "id": raw["id"], "cwd": raw["cwd"] }));
        }
        "drovx/conversationChanged" => {
            chat.turns.clear();
            chat.active_turn = None;
            chat.queued_messages = None;
            chat.steering_message = None;
            if let Some(meta) = chat.meta.as_mut() {
                meta.remove(COMPACTIONS);
                meta.remove(CONTEXT);
                meta.remove("drovx/subagents");
            }
        }
        _ => {}
    }
}

/// Why the conversation cannot change while the agent works.
const WORKING: &str = "The agent is working; stop it or wait for it to finish";

/// The action that has the agent reload its resources (agent-host's `pi.rs`).
const RELOAD: &str = "drovx/reloadAgent";
const RELOADING: &str = "The agent is reloading its extensions, skills and prompt templates; wait for it to finish";

/// What a host refuses an action it does not know with (agent-host's `main.rs`), and what the
/// chat says instead when the action was a reload.
const OLD_HOST: &str = "drovx's agent host does not take this action yet";
const OLD_HOST_RELOAD: &str = "This agent pane's host comes from an older drovx and cannot reload the agent: open a new agent pane (and /resume this conversation there) to reload";

/// The chat's config keys for its model and thinking level (agent-host's `pi.rs`).
const MODEL: &str = "model";
const THINKING: &str = "thinkingLevel";

/// `<state>/drovx/agents`: where agent hosts put their sockets (the host's own rule, so not under
/// `$DROVX_HOME`).
pub fn agents_dir() -> PathBuf {
    crate::shared_state_dir().join("agents")
}

/// The socket of the agent host in `block`, if it is an agent pane.
pub fn socket_for(block: &str) -> PathBuf {
    agents_dir().join(format!("{}.sock", block.trim_start_matches("block:")))
}

/// What an agent pane whose host is gone says.
const ENDED: &str = "The agent ended: its agent host is no longer running (the program stopped, or Rex restarted without bringing it back). Start it again on the same conversation, or close the pane.";

/// Removes the dead sockets (nobody listens) in `dir` whose panes are gone: no block of that name
/// among `blocks`, every block of every workspace. A live host's socket and an ended pane's stay.
pub fn sweep(dir: &Path, blocks: &std::collections::HashSet<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(name) = path.file_stem().and_then(|n| n.to_str()).filter(|_| path.extension().is_some_and(|e| e == "sock")) else { continue };
        let gone = !blocks.iter().any(|b| b.trim_start_matches("block:") == name);
        if gone && UnixStream::connect(&path).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The key of an agent pane's composer (`ui.input` in the chat shard), to focus it.
pub fn composer_key(block: &str) -> String {
    format!("composer:{block}")
}

/// The label of an agent pane's block: drovx knows the pane by it before its host has a socket,
/// or when the host could not start.
pub const LABEL: &str = "drovx agent";

fn saved_id(chat: &ChatState) -> Option<&str> {
    chat.meta.as_ref()?.get(CONVERSATION)?["id"].as_str()
}

/// Across host runs only a saved ID survives. On older hosts a missed switch can
/// reuse every past-N key: prefer resetting over guessing from a common prefix.
fn matches_snapshot(old: &ChatState, new: &ChatState, unbound: bool, new_run: bool) -> bool {
    fn prompts(c: &ChatState) -> impl Iterator<Item = (&str, Option<&str>, &str)> {
        c.turns.iter().map(|t| (t.id.as_str(), t.started_at.as_deref(), t.message.text.as_str()))
            .chain(c.active_turn.iter().map(|t| (t.id.as_str(), Some(t.started_at.as_str()), t.message.text.as_str())))
    }
    let mut shared_live_turn = false;
    for (a, b) in prompts(old).zip(prompts(new)) {
        if a.2 != b.2 { return false; }
        shared_live_turn |= a == b && !a.0.starts_with("past-");
    }
    if !unbound && let Some(id) = saved_id(old) {
        return saved_id(new) == Some(id) && (new_run || shared_live_turn);
    }
    !new_run && shared_live_turn
}

/// What the chat shows of one conversation.
#[derive(Default)]
pub struct View {
    pub chat_uri: String,
    pub chat: Option<ChatState>,
    /// Unlike image handles, the reading position survives a snapshot of the same conversation.
    transcript: u64,
    /// Server sequence of the last history switch within this host run (hub.rs).
    generation: Option<u64>,
    /// New and Fork initially carry the previous history's resumable ID, not their own.
    unbound: bool,
    /// The root channel: the agent and the models it can use.
    pub root: Option<RootState>,
    /// The last server sequence seen (for `reconnect`).
    pub seq: i64,
    pub connected: bool,
    /// The host is gone: its socket is there but nobody listens (it was closed, crashed, or Rex
    /// restarted without bringing it back).
    pub ended: bool,
    /// The run of the host the view comes from (`_meta["drovx/instance"]`): a reconnect to
    /// another run gets a fresh snapshot.
    pub instance: String,
    /// Why there is no connection, or what it is doing.
    pub status: String,
    /// Why the host refused what the chat last sent.
    pub notice: Option<String>,
    /// A prompt sent and not yet echoed: (turn ID, text).
    pub pending: Option<(String, String)>,
    /// The last `/` or `@` completions: the text they complete, and their items as the chat reads them.
    pub completions: Option<(String, Vec<Value>)>,
    /// The `completions` request awaiting its answer: its JSON-RPC ID and text.
    completing: Option<(u64, String)>,
    /// A recording's completion items (AHP's), which its completions come from.
    recorded_items: Vec<Value>,
    /// The folder's conversations as the chat reads them (`listSessions`), once listed.
    pub conversations: Option<Vec<Value>>,
    /// The `listSessions` request awaiting its answer, and why the last one failed.
    listing: Option<u64>,
    listing_error: Option<String>,
    /// A recording's conversations (AHP's session summaries).
    recorded_conversations: Option<Vec<Value>>,
    /// Leo's messages on every branch of the conversation (`drovx/conversationTree`), once listed;
    /// the request awaiting its answer, and why the last one failed.
    pub tree: Option<Vec<Value>>,
    tree_listing: Option<u64>,
    tree_error: Option<String>,
    /// A recording's tree rows.
    recorded_tree: Option<Vec<Value>>,
    /// The chat asked to go back in the tree and the host has not said yet: whether it summarizes
    /// the branch left.
    moving: Option<bool>,
    /// The chat asked the agent to reload (`/reload`): `false` until the host says, `true` once
    /// it reloaded (until the chat sends something else).
    reload: Option<bool>,
    /// The composer's unsent text.
    pub draft: String,
    images: images::Images,
    inline: inline::Inline,
    /// The question the chat answered or dismissed, until the host says (its card goes at once).
    answered: Option<String>,
    /// The host speaks another drovx protocol than this drovx (it comes from another build):
    /// what it is.
    incompatible: Option<String>,
}

/// An AHP completion item as the chat reads it: what to insert over `[start, end)`, its label,
/// description and source (`skill`, `prompt`, `extension`).
fn completion(item: &Value) -> Value {
    let a = &item["attachment"];
    json!({
        "insert": item["insertText"], "label": a["label"], "description": a["_meta"]["drovx/description"],
        "source": a["_meta"]["drovx/source"], "start": item["rangeStart"], "end": item["rangeEnd"],
    })
}

/// An AHP session summary as the chat reads it: the conversation's ID, title, last activity (ms
/// since the epoch), message count, whether the agent is on it, the skill its first message
/// called and that message (without the skill's text; longer than the title).
fn conversation(item: &Value) -> Value {
    let m = &item["_meta"];
    let at = item["modifiedAt"].as_str().and_then(|a| a.parse::<jiff::Timestamp>().ok()).map(|t| t.as_millisecond());
    json!({ "id": m["drovx/conversation"], "title": item["title"], "modifiedAt": at, "messages": m["drovx/messages"], "current": m["drovx/current"] == true,
        "skill": m["drovx/skill"], "prompt": m["drovx/prompt"] })
}

/// Whether `text` is a `/` command's name being typed: what completes.
fn command_typed(text: &str) -> bool {
    text.starts_with('/') && !text.chars().any(char::is_whitespace)
}

/// A turn's questions (its input requests) as the chat reads them (`ask.rs`).
fn asks(parts: &[ResponsePart], inline: &mut inline::Inline) -> Vec<Value> {
    parts.iter().filter_map(|p| if let ResponsePart::InputRequest(r) = p { Some(inline.ask(r)) } else { None }).collect()
}

/// What a message from the host asks of the client next.
#[derive(Debug, PartialEq)]
pub enum Next {
    Nothing,
    /// `initialize` named the chat: subscribe to it.
    Subscribe(String),
}

impl View {
    /// Clears the line over the composer (what the host last refused, or that the agent reloaded):
    /// the chat sent something new.
    fn quiet(&mut self) {
        self.notice = None;
        self.reload = self.reload.filter(|done| !done);
    }

    /// One message from the host: a response (initialize, subscribe, reconnect) or an action.
    /// `me` is this client's ID (its own refused actions show their reason).
    pub fn take(&mut self, mut msg: Value, me: &str) -> Next {
        if msg["method"] == "action" {
            if let Ok(env) = serde_json::from_value::<ActionEnvelope>(msg["params"].clone()) {
                self.apply(&env, me);
            }
            return Next::Nothing;
        }
        if self.listing.take_if(|id| msg["id"].as_u64() == Some(*id)).is_some() {
            match msg["result"]["items"].as_array() {
                Some(items) => {
                    self.conversations = Some(items.iter().map(conversation).collect());
                    self.listing_error = None;
                }
                None => self.listing_error = Some(msg["error"]["message"].as_str().unwrap_or("The agent host did not list the conversations").to_owned()),
            }
            return Next::Nothing;
        }
        if self.tree_listing.take_if(|id| msg["id"].as_u64() == Some(*id)).is_some() {
            match msg["result"]["items"].as_array() {
                Some(items) => {
                    self.tree = Some(items.clone());
                    self.tree_error = None;
                }
                None => self.tree_error = Some(msg["error"]["message"].as_str().unwrap_or("The agent host did not list the conversation's messages").to_owned()),
            }
            return Next::Nothing;
        }
        if let Some((_, text)) = self.completing.take_if(|(id, _)| msg["id"].as_u64() == Some(*id)) {
            let items = msg["result"]["items"].as_array().map(|items| items.iter().map(completion).collect());
            self.completions = items.map(|items| (text, items));
            return Next::Nothing;
        }
        if let Some(e) = msg.get("error") {
            self.status = e["message"].as_str().unwrap_or("the agent host refused").to_owned();
            return Next::Nothing;
        }
        let mut r = msg.get_mut("result").map(Value::take).unwrap_or(msg);
        // `initialize`'s and `reconnect`'s reply: the host must speak drovx's protocol (one of
        // before the protocol number speaks the first).
        let handshake = r["_meta"]["drovx/chat"].is_string() || r["_meta"]["drovx/instance"].is_string();
        if handshake {
            let protocol = r["_meta"]["drovx/protocol"].as_u64().unwrap_or(1);
            if protocol != PROTOCOL {
                let version = r["serverInfo"]["version"].as_str().map(|v| format!(" {v}")).unwrap_or_default();
                let why = format!(
                    "This pane's agent host{version} comes from a drovx this one cannot speak with (protocol {protocol}; this drovx speaks {PROTOCOL}). Start it again to run this drovx's, on the same conversation."
                );
                self.status = why.clone();
                self.incompatible = Some(why);
                self.chat = None;
                return Next::Nothing;
            }
        }

        // Decode before a reconnect can reset the previous run's sequence or reading position.
        let batch = match r.get_mut("snapshots").map(Value::take) {
            Some(Value::Array(snapshots)) => snapshots,
            _ => Vec::new(),
        };
        let mut root = None;
        let mut chat = None;
        for mut s in r.get_mut("snapshot").map(Value::take).into_iter().chain(batch) {
            let Some(state) = s.get_mut("state").map(Value::take) else { continue };
            if s["resource"] == ahp_types::ROOT_RESOURCE_URI {
                root = serde_json::from_value::<RootState>(state).ok();
            } else if state["turns"].is_array() {
                let Some(from_seq) = s["fromSeq"].as_i64().filter(|&n| n >= 0) else { return Next::Nothing };
                let Ok(decoded) = serde_json::from_value::<ChatState>(state) else { return Next::Nothing };
                if decoded.resource.is_empty() || s["resource"] != decoded.resource {
                    return Next::Nothing;
                }
                chat = Some((decoded, from_seq));
            }
        }
        if r["type"] == "snapshot" && chat.is_none() {
            return Next::Nothing;
        }
        if let Some(root) = root {
            self.root = Some(root);
        }
        if handshake {
            self.incompatible = None;
            self.images.supported = r["_meta"]["drovx/images"] == true;
            // Only a replay from this run can keep the selected file. Snapshots
            // and conversationChanged invalidate it along with the transcript.
            let replay = r["type"] == "replay" && !self.instance.is_empty() && r["_meta"]["drovx/instance"] == self.instance;
            self.inline.reconnect(replay);
            self.inline.supported = r["_meta"]["drovx/readImage"] == true;
            self.inline.can_list = r["_meta"]["drovx/listImages"] == true;
        }
        let run = r["_meta"]["drovx/instance"].as_str();
        let new_run = run.is_some_and(|run| run != self.instance);
        if let Some(run) = run {
            self.instance = run.to_owned();
        }
        let subscribe = r["_meta"]["drovx/chat"].as_str();
        if subscribe.is_some() {
            self.seq = r["serverSeq"].as_i64().unwrap_or(0);
        } else if r["type"] == "snapshot" {
            // A fresh start (too far behind, or another run of the host): its sequence rules.
            self.seq = 0;
            self.pending = None;
        }
        if let Some((chat, from_seq)) = chat {
            self.chat_snapshot(chat, from_seq, new_run);
        }
        if let Some(uri) = subscribe {
            if self.chat_uri != uri {
                self.chat = None;
            }
            self.chat_uri = uri.to_owned();
            return Next::Subscribe(uri.to_owned());
        }
        if r["type"] == "replay" {
            for a in r["actions"].as_array().into_iter().flatten() {
                if let Ok(env) = serde_json::from_value::<ActionEnvelope>(a.clone()) {
                    self.apply(&env, me);
                }
            }
        }
        Next::Nothing
    }

    fn chat_snapshot(&mut self, chat: ChatState, from_seq: i64, new_run: bool) {
        self.images.history = images::revision();
        let history = chat.meta.as_ref().and_then(|m| m.get("drovx/history")).unwrap_or(&Value::Null);
        let generation = history["generation"].as_u64();
        let unbound = history["unbound"].as_bool();
        let same = chat.resource == self.chat_uri && self.chat.as_ref().is_some_and(|old| {
            match (self.generation, generation) {
                (Some(a), Some(b)) if !new_run => a == b,
                _ => unbound != Some(true) && matches_snapshot(old, &chat, self.unbound, new_run),
            }
        });
        self.generation = generation;
        self.unbound = unbound.unwrap_or_else(|| same && self.unbound && self.chat.as_ref().and_then(saved_id) == saved_id(&chat));
        if !same {
            self.transcript = self.images.history;
        }
        self.chat_uri.clone_from(&chat.resource);
        self.inline.reset();
        self.chat = Some(chat);
        self.seq = self.seq.max(from_seq);
    }

    fn apply(&mut self, env: &ActionEnvelope, me: &str) {
        self.seq = self.seq.max(env.server_seq as i64);
        let mine = env.origin.as_ref().is_some_and(|o| o.client_id == me);
        let pending_turn = |a: &StateAction| match a {
            StateAction::ChatTurnStarted(t) => Some(t.turn_id.clone()),
            _ => None,
        };
        if self.pending.as_ref().is_some_and(|(id, _)| pending_turn(&env.action).as_ref() == Some(id)) {
            self.pending = None;
            self.images.sending.clear();
        }
        if mine && matches!(&env.action, StateAction::Unknown(raw) if raw["type"] == "drovx/treeConversation") {
            self.moving = None;
        }
        let reload = matches!(&env.action, StateAction::Unknown(raw) if raw["type"] == RELOAD);
        if mine && reload {
            self.reload = env.rejection_reason.is_none().then_some(true);
            // The agent's commands, skills and prompt templates may have changed.
            self.completions = None;
        }
        if let Some(why) = &env.rejection_reason {
            if mine {
                self.notice = Some(if reload && why == OLD_HOST { OLD_HOST_RELOAD.into() } else { why.clone() });
                let message = match &env.action {
                    StateAction::ChatTurnStarted(a) => Some(&a.message),
                    StateAction::ChatPendingMessageSet(a) => Some(&a.message),
                    _ => None,
                };
                if let Some(attachments) = message.and_then(|m| m.attachments.clone()) {
                    self.images.restore(attachments);
                }
                // A refused answer: the question is back.
                if matches!(env.action, StateAction::ChatInputCompleted(_)) {
                    self.answered = None;
                }
            }
            return;
        }
        if env.channel == ahp_types::ROOT_RESOURCE_URI {
            // A recording may have no root snapshot.
            let root = self.root.get_or_insert_with(|| serde_json::from_value(json!({ "agents": [] })).expect("an empty root"));
            let _ = ahp::reducers::apply_action_to_root(root, &env.action);
            return;
        }
        if env.channel != self.chat_uri {
            return;
        }
        if self.chat.is_none() {
            return;
        }
        if mine && pending_turn(&env.action).is_some() {
            self.quiet();
        }
        let Some(chat) = &mut self.chat else { return };
        let _ = ahp::reducers::apply_action_to_chat(chat, &env.action);
        if let StateAction::Unknown(raw) = &env.action {
            // Only conversationChanged switches a live history. CONVERSATION publishes
            // the resumable ID, possibly long after New/Fork or not at all on Resume.
            apply_drovx(chat, raw);
            if raw["type"] == CONVERSATION {
                self.unbound = false;
            } else if raw["type"] == "drovx/conversationChanged" {
                self.images.history = images::revision();
                if raw["reason"] != "restart" || self.unbound || saved_id(chat).is_none() {
                    self.generation = Some(env.server_seq);
                    self.transcript = self.images.history;
                }
                if raw["reason"] != "tree" {
                    self.unbound = matches!(raw["reason"].as_str(), Some("new" | "fork"));
                }
                self.inline.reset();
                self.images.sending.clear();
                // A prompt in flight went to the conversation left; the list's current one changed.
                self.pending = None;
                self.conversations = None;
                self.tree = None;
            }
        }
    }

    /// The chat as the shard reads it (`@drovx/chat`'s `state()`): each turn's message, its work
    /// (steps and work line, `work.rs`) and its answer.
    pub fn describe(&mut self, id: &str) -> Value {
        let ms = |at: Option<&str>| at.and_then(|a| a.parse::<jiff::Timestamp>().ok()).map(|t| t.as_millisecond());
        let mut turns: Vec<Value> = Vec::new();
        let mut working = false;
        let mut ask = Value::Null;
        let (mut title, mut agent) = (String::new(), json!({ "state": "starting", "message": "" }));
        let cwd = self.whereabouts().map(|(_, cwd)| cwd);
        let cwd = cwd.as_deref();
        if let Some(chat) = &self.chat {
            title = chat.title.clone();
            if let Some(a) = chat.meta.as_ref().and_then(|m| m.get(AGENT_META)) {
                agent = a.clone();
            }
            // A parent can reply to a completion without a prompt from the user.
            let notification = |m: &ahp_types::state::Message| {
                (m.origin.kind == ahp_types::state::MessageKind::SystemNotification).then(|| json!({
                    "text":m.text, "status":m.meta.as_ref().and_then(|meta| meta.get("drovx/subagentStatus")),
                    "report":m.meta.as_ref().and_then(|meta| meta.get("drovx/report")),
                }))
            };
            for t in &chat.turns {
                let state = serde_json::to_value(t.state).unwrap_or(Value::Null);
                let at = ms(t.started_at.as_deref());
                let (work, parts) = crate::work::turn(&t.response_parts, false, t.duration, at, cwd, |part, text| self.inline.answer(&t.id, part, text));
                let notice = notification(&t.message);
                turns.push(json!({ "id": t.id, "user": notice.is_none().then_some(&t.message.text), "notification": notice, "images": self.images.refs(&t.id, t.message.attachments.as_deref().unwrap_or_default()), "at": at, "duration": t.duration, "work": work, "parts": parts, "state": state, "asks": asks(&t.response_parts, &mut self.inline), "usage": self.usage(t.usage.as_ref()) }));
            }
            if let Some(t) = &chat.active_turn {
                working = true;
                let at = ms(Some(&t.started_at));
                let (work, parts) = crate::work::turn(&t.response_parts, true, None, at, cwd, |part, text| self.inline.answer(&t.id, part, text));
                // The question open now is the card over the composer, not part of the turn yet.
                let past: Vec<Value> = asks(&t.response_parts, &mut self.inline).into_iter().filter(|a| a["state"] != "open").collect();
                let notice = notification(&t.message);
                turns.push(json!({ "id": t.id, "user": notice.is_none().then_some(&t.message.text), "notification": notice, "images": self.images.refs(&t.id, t.message.attachments.as_deref().unwrap_or_default()), "at": at, "work": work, "parts": parts, "state": "running", "asks": past, "usage": self.usage(t.usage.as_ref()) }));
                ask = t.response_parts.iter().find_map(|p| match p {
                    ResponsePart::InputRequest(r) if r.response.is_none() && self.answered.as_deref() != Some(r.request.id.as_str()) => Some(self.inline.ask(r)),
                    _ => None,
                }).unwrap_or(Value::Null);
            }
        }
        if let Some((turn, text)) = &self.pending {
            turns.push(json!({ "id": turn, "user": text, "images": self.images.refs(turn, &self.images.sending), "work": null, "parts": [], "state": "sending" }));
        }
        // Steering messages first: the agent takes them first.
        let mut pending: Vec<&ahp_types::state::PendingMessage> = self.chat.iter().flat_map(|c| c.queued_messages.iter().flatten()).collect();
        let steering = |m: &ahp_types::state::PendingMessage| m.kind == Some(ahp_types::state::PendingMessageKind::Steering);
        pending.sort_by_key(|m| !steering(m));
        let pending: Vec<Value> = pending.iter().map(|m| json!({ "id": m.id, "kind": if steering(m) { "steering" } else { "queued" }, "text": m.message.text, "images": self.images.refs(&m.id, m.message.attachments.as_deref().unwrap_or_default()) })).collect();
        let completions = self.completions.as_ref().map(|(text, items)| json!({ "text": text, "items": items }));
        let conversations = (self.conversations.is_some() || self.listing.is_some() || self.listing_error.is_some())
            .then(|| json!({ "loading": self.listing.is_some(), "error": self.listing_error, "items": self.conversations.clone().unwrap_or_default() }));
        let tree = (self.tree.is_some() || self.tree_listing.is_some() || self.tree_error.is_some())
            .then(|| json!({ "loading": self.tree_listing.is_some(), "error": self.tree_error, "items": self.tree.clone().unwrap_or_default() }));
        let moving = self.moving.map(|summarizing| json!({ "summarizing": summarizing }));
        let reload = self.reload.map(|done| if done { "done" } else { "running" });
        let compactions = self.chat.as_ref().and_then(|c| c.meta.as_ref()?.get(COMPACTIONS).cloned()).unwrap_or_else(|| json!([]));
        let mut subagents = vec![];
        if let Some(tasks) = self.chat.as_ref().and_then(|c| c.meta.as_ref()?.get("drovx/subagents")?.as_object()) {
            for child in tasks.values() {
                let mut task = child["task"].clone();
                if let Some(tool) = task["currentTool"].as_str() {
                    let label = child["messages"].as_array().and_then(|rows| rows.iter().rev().find(|r| r["tool"] == tool));
                    task["activity"] = crate::work::child_step(tool, label.map(|r| &r["label"]), "running");
                }
                subagents.push(task);
            }
            subagents.sort_by_key(|t| t["startedAt"].as_i64());
        }
        let usage = self.chat.as_ref().and_then(|c| c.meta.as_ref()?.get(CONTEXT));
        let context_window = usage.and_then(|u| u["contextWindow"].as_i64()).or_else(|| self.current_model()?.max_context_window);
        let model = self.current_model().map(|m| json!({ "id": m.id, "name": m.name, "provider": m.vendor }));
        let working = working || self.pending.is_some();
        let failed = matches!(agent["state"].as_str(), Some("exited" | "failed"))
            || self.chat.as_ref().and_then(|c| c.turns.last()).is_some_and(|t| t.state == ahp_types::state::TurnState::Error);
        // Messages waiting for the agent keep it working; a finished turn on screen is seen.
        let agent_status = if !ask.is_null() { "needs" } else if working || !pending.is_empty() { "working" } else if failed { "error" } else { "idle" };
        json!({
            "id": id, "title": title, "cwd": cwd, "connected": self.connected, "ended": self.ended, "status": self.status, "startAgain": self.can_start_again(),
            "loaded": self.chat.is_some(), "agent": agent, "agentStatus": agent_status, "notice": self.notice,
            "working": working, "turns": turns, "historyRevision": self.images.history, "transcript": self.transcript, "pending": pending, "subagents": subagents,
            "completions": completions, "draft": self.draft, "images": self.images.refs("", &self.images.draft), "conversations": conversations, "compactions": compactions,
            "tree": tree, "moving": moving, "reload": reload,
            "contextWindow": context_window, "contextTokens": usage.and_then(|u| u["tokens"].as_u64()),
            "model": model, "thinking": self.selected(THINKING), "thinkingLevels": self.thinking_levels(), "ask": ask,
        })
    }

    /// The conversation the pane is on (its ID once the agent saved it) and the pane's folder, as
    /// the host reports them.
    pub fn whereabouts(&self) -> Option<(Option<String>, String)> {
        let w = self.chat.as_ref()?.meta.as_ref()?.get(CONVERSATION)?;
        Some((w["id"].as_str().map(str::to_owned), w["cwd"].as_str()?.to_owned()))
    }

    /// The agent can start again: it exited or could not start, or its host is gone or speaks
    /// another protocol.
    fn can_start_again(&self) -> bool {
        let state = self.chat.as_ref().and_then(|c| c.meta.as_ref()?.get(AGENT_META)?["state"].as_str().map(str::to_owned));
        self.ended || self.incompatible.is_some() || (self.connected && matches!(state.as_deref(), Some("exited" | "failed")))
    }

    /// The chat's model or thinking level (its config value `key`).
    fn selected(&self, key: &str) -> Option<String> {
        self.chat.as_ref()?.config.as_ref()?.values.get(key)?.as_str().map(str::to_owned)
    }

    /// The models the agent can use (the root's first agent's).
    fn model_list(&self) -> &[ahp_types::state::SessionModelInfo] {
        self.root.as_ref().and_then(|r| r.agents.first()).map(|a| a.models.as_slice()).unwrap_or_default()
    }

    /// What a turn used, as the chat shows it on the reply: `{ model, name, provider, thinking,
    /// input, cacheRead, cacheWrite, output, cost }` (the model's name from the agent's list,
    /// else its ID; null for what the host did not say). Null without usage (a host from before
    /// drovx reported it, or a turn that has not answered yet).
    fn usage(&self, u: Option<&ahp_types::state::UsageInfo>) -> Value {
        let Some(u) = u else { return Value::Null };
        let meta = |k: &str| u.meta.as_ref().and_then(|m| m.get(k)).cloned().unwrap_or(Value::Null);
        let known = u.model.as_ref().and_then(|id| self.model_list().iter().find(|m| &m.id == id));
        let name = known.map(|m| m.name.clone()).or_else(|| u.model.as_ref().map(|id| id.rsplit('/').next().unwrap_or(id).to_owned()));
        let provider = meta("drovx/provider");
        let provider = if provider.is_null() { json!(known.and_then(|m| m.vendor.clone())) } else { provider };
        json!({
            "model": u.model, "name": name, "provider": provider, "thinking": meta("drovx/thinking"),
            "input": u.input_tokens, "cacheRead": u.cache_read_tokens, "cacheWrite": meta("drovx/cacheWriteTokens"), "output": u.output_tokens,
            "cost": meta("drovx/cost"),
        })
    }

    fn current_model(&self) -> Option<&ahp_types::state::SessionModelInfo> {
        let id = self.selected(MODEL)?;
        // An older host may use the same ID for two providers. Don't guess which is active.
        let mut matches = self.model_list().iter().filter(|m| m.id == id);
        let model = matches.next()?;
        matches.next().is_none().then_some(model)
    }

    /// The current model's thinking levels (its config schema's `thinkingLevel`).
    fn thinking_levels(&self) -> Vec<String> {
        let Some(schema) = self.current_model().and_then(|m| m.config_schema.as_ref()) else { return vec![] };
        let levels = schema.properties.get(THINKING).and_then(|p| p.r#enum.as_ref());
        levels.into_iter().flatten().filter_map(|l| serde_json::to_value(l).ok()?.as_str().map(str::to_owned)).collect()
    }

    /// The models for the picker (`@drovx/chat`'s `models()`): `[{ id, name, provider, current }]`.
    pub fn models(&self) -> Value {
        let current = self.current_model().map(|m| m.id.as_str());
        let list: Vec<Value> = self.model_list().iter().map(|m| json!({ "id": m.id, "name": m.name, "provider": m.vendor, "current": current == Some(m.id.as_str()) })).collect();
        Value::Array(list)
    }

    /// Step `step` of turn `turn`, opened (`@drovx/chat`'s `step()`): `null` when there is none.
    pub fn step(&self, turn: &str, step: &str) -> Value {
        let Some(chat) = &self.chat else { return Value::Null };
        let cwd = self.whereabouts().map(|(_, cwd)| cwd);
        if let Some(t) = chat.turns.iter().find(|t| t.id == turn) {
            return crate::work::detail(&t.response_parts, step, false, cwd.as_deref());
        }
        match &chat.active_turn {
            Some(t) if t.id == turn => crate::work::detail(&t.response_parts, step, true, cwd.as_deref()),
            _ => Value::Null,
        }
    }
}

/// One agent pane's conversation: its view, and the way to the host.
pub struct Conversation {
    pub id: String,
    client_id: String,
    pub view: Mutex<View>,
    /// Lines to the host, while connected; `None` for a recording (sends are logged instead).
    out: Mutex<Option<Sender<String>>>,
    #[cfg(test)]
    idle_capacity: Option<Sender<usize>>,
    socket: Option<PathBuf>,
    recorded: bool,
    client_seq: AtomicI64,
    /// Numbers the client's requests after `initialize` and `subscribe` (1 and 2).
    requests: AtomicI64,
    closed: AtomicBool,
    /// Set when the view changed, for the UI thread (which redraws the chat).
    pub news: AtomicBool,
    /// The conversation the pane is on and its folder, as last kept on disk.
    whereabouts: Mutex<Option<(Option<String>, String)>>,
}

static CONVERSATIONS: Mutex<BTreeMap<String, Arc<Conversation>>> = Mutex::new(BTreeMap::new());

/// The conversation with ID `id` (an agent pane's block, or `check`).
pub fn get(id: &str) -> Option<Arc<Conversation>> {
    CONVERSATIONS.lock().unwrap().get(id).cloned()
}

/// Every chat redraws (what they all show changed: the setup offer).
pub fn touch_all() {
    for c in CONVERSATIONS.lock().unwrap().values() {
        c.news.store(true, Ordering::SeqCst);
    }
}

fn now() -> String {
    jiff::Timestamp::now().to_string()
}

/// Where the draft of the conversation `id` is kept.
fn draft_path(id: &str) -> PathBuf {
    crate::state_dir().join("drafts").join(format!("{}.txt", id.trim_start_matches("block:")))
}

/// Where the conversation `id`'s pane keeps the conversation it is on and its folder, so it can
/// start again on it once its host is gone.
fn whereabouts_path(id: &str) -> PathBuf {
    crate::state_dir().join("panes").join(format!("{}.json", id.trim_start_matches("block:")))
}

fn read_whereabouts(id: &str) -> Option<(Option<String>, String)> {
    let w: Value = serde_json::from_str(&std::fs::read_to_string(whereabouts_path(id)).ok()?).ok()?;
    Some((w["conversation"].as_str().map(str::to_owned), w["cwd"].as_str()?.to_owned()))
}

/// Forgets what drovx keeps of the agent pane `id` (its pane is gone): its draft, and the
/// conversation it was on.
pub fn forget(id: &str) {
    let _ = std::fs::remove_file(draft_path(id));
    let _ = std::fs::remove_file(whereabouts_path(id));
}

impl Conversation {
    fn new(id: &str, recorded: bool) -> Conversation {
        Conversation {
            id: id.to_owned(),
            // A recording's is fixed, so its lines can carry the chat's own refused actions.
            client_id: if recorded { format!("drovx-recording-{id}") } else { format!("drovx-{}-{}", std::process::id(), id.trim_start_matches("block:")) },
            view: Mutex::new(View { status: "Connecting to the agent host…".into(), draft: std::fs::read_to_string(draft_path(id)).unwrap_or_default(), ..View::default() }),
            out: Mutex::new(None),
            #[cfg(test)]
            idle_capacity: None,
            socket: None,
            recorded,
            client_seq: AtomicI64::new(0),
            requests: AtomicI64::new(100),
            closed: AtomicBool::new(false),
            news: AtomicBool::new(true),
            whereabouts: Mutex::new(if recorded { None } else { read_whereabouts(id) }),
        }
    }

    /// Keeps the conversation the pane is on and its folder on disk when the host names others.
    fn remember(&self, v: &View) {
        let Some(now) = v.whereabouts() else { return };
        let mut kept = self.whereabouts.lock().unwrap();
        if kept.as_ref() == Some(&now) {
            return;
        }
        let path = whereabouts_path(&self.id);
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")));
        let _ = std::fs::write(&path, json!({ "conversation": now.0, "cwd": now.1 }).to_string());
        *kept = Some(now);
    }

    /// Starts the agent again: the host starts its agent again when the agent exited or could not
    /// start; a pane whose host is gone (or speaks another protocol) is replaced by a new agent
    /// pane, on the conversation it was on, in its folder. Err says why not.
    pub fn start_again(&self) -> Result<(), String> {
        let v = self.view.lock().unwrap();
        if !v.can_start_again() {
            return Err("The agent is running; there is nothing to start again".into());
        }
        if v.connected && v.incompatible.is_none() {
            let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
            return self.dispatch(&v.chat_uri, n, json!({ "type": "drovx/restartAgent" }));
        }
        let (conversation, cwd) = v.whereabouts().or_else(|| self.whereabouts.lock().unwrap().clone()).map_or((None, None), |(c, d)| (c, Some(d)));
        if self.recorded {
            crate::shard::CHECK_LOG.lock().unwrap().push(format!("chat starts a new agent pane in place of {}: conversation {conversation:?}, folder {cwd:?}", self.id));
            return Ok(());
        }
        crate::request(crate::Request::Rex(crate::rex::client::Action::RestartAgent { block: self.id.clone(), conversation, cwd }));
        Ok(())
    }

    /// Connects to the agent host at `socket` and keeps connected until [`Conversation::close`];
    /// `wake` tells the UI thread of news.
    pub fn connect(id: &str, socket: PathBuf, wake: impl Fn() + Send + 'static) -> Arc<Conversation> {
        let conv = Arc::new(Conversation { socket: Some(socket.clone()), ..Conversation::new(id, false) });
        CONVERSATIONS.lock().unwrap().insert(id.to_owned(), conv.clone());
        let c = conv.clone();
        std::thread::spawn(move || c.run(&socket, &wake));
        conv
    }

    /// A conversation played from a recording (`drovx check chat --recording`): the host's lines
    /// in order. Its sends go to the check's log.
    pub fn recorded(id: &str, lines: &str) -> Result<Arc<Conversation>, String> {
        let conv = Conversation::new(id, true);
        {
            let mut v = conv.view.lock().unwrap();
            for (i, line) in lines.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
                let msg: Value = serde_json::from_str(line).map_err(|e| format!("recording line {}: {e}", i + 1))?;
                // A `listSessions` answer (session summaries): the conversations it lists; a
                // `completions` answer: what the recording completes `/` and `@` from.
                if let Some(items) = msg["result"]["items"].as_array() {
                    if items.iter().any(|i| i.get("entryId").is_some()) {
                        v.recorded_tree = Some(items.clone());
                    } else if items.iter().any(|i| i.get("resource").is_some()) {
                        v.recorded_conversations = Some(items.clone());
                    } else {
                        v.recorded_items = items.clone();
                    }
                    continue;
                }
                v.take(msg, &conv.client_id);
            }
            v.connected = v.chat.is_some();
            v.images.supported = true;
            v.status = if v.connected { String::new() } else { "The recording has no chat snapshot".into() };
        }
        let conv = Arc::new(conv);
        CONVERSATIONS.lock().unwrap().insert(id.to_owned(), conv.clone());
        Ok(conv)
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.view.lock().unwrap().inline.reset();
        *self.out.lock().unwrap() = None;
        CONVERSATIONS.lock().unwrap().remove(&self.id);
    }

    /// The chat as the shard reads it, with the machine's setup: the offer of Rex's trust rule
    /// (`install.rs`), why the host could not be installed, and the offer to set up the agent
    /// skills (`skills.rs`).
    pub fn describe(&self) -> Value {
        let mut d = self.view.lock().unwrap().describe(&self.id);
        if !self.recorded && !self.id.starts_with("ssh:") {
            let offer = crate::install::current_offer().map(|o| json!({ "line": o.line, "file": o.file }));
            d["setup"] = json!({ "trust": offer, "problem": crate::install::problem(), "skills": crate::skills::current_offer() });
        }
        d
    }

    pub fn answer_markdown(&self, turn: &str, history: &str) -> Option<String> {
        let v = self.view.lock().unwrap();
        if history != v.images.history.to_string() {
            return None;
        }
        let chat = v.chat.as_ref()?;
        let parts = chat.active_turn.as_ref().filter(|t| t.id == turn).map(|t| &t.response_parts)
            .or_else(|| chat.turns.iter().find(|t| t.id == turn).map(|t| &t.response_parts))?;
        Some(crate::work::answer(parts).iter().filter_map(|p| match p {
            ResponsePart::Markdown(m) => Some(m.content.as_str()),
            _ => None,
        }).collect::<Vec<_>>().join("\n\n"))
    }

    /// The conversation's title (empty until it has one): the top bar shows it on hover.
    pub fn title(&self) -> String {
        self.view.lock().unwrap().chat.as_ref().map(|c| c.title.clone()).unwrap_or_default()
    }

    /// Only project the child being viewed. This never sends a request to the agent.
    pub fn subagent(&self, id: &str) -> Value {
        let view = self.view.lock().unwrap();
        let Some(child) = view.chat.as_ref().and_then(|c| c.meta.as_ref()?.get("drovx/subagents")?.get(id)) else { return Value::Null };
        crate::work::child_messages(child)
    }

    pub fn step(&self, turn: &str, step: &str) -> Value {
        self.view.lock().unwrap().step(turn, step)
    }

    /// Sends a prompt: a new turn. Err says why it cannot be sent now.
    pub fn send(&self, text: &str) -> Result<(), String> {
        let text = text.trim_end();
        let mut v = self.view.lock().unwrap();
        if v.pending.is_some() || v.chat.as_ref().is_some_and(|c| c.active_turn.is_some()) {
            return Err("The agent is working; wait for it to finish".into());
        }
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let turn = format!("{}-{}-{n}", self.client_id, jiff::Timestamp::now().as_millisecond());
        let action = json!({ "type": "chat/turnStarted", "turnId": turn, "startedAt": now(), "message": v.message(text)? });
        self.dispatch(&v.chat_uri, n, action)?;
        v.images.sending = std::mem::take(&mut v.images.draft);
        v.pending = Some((turn, text.to_owned()));
        v.quiet();
        drop(v);
        self.news.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Sends a steering message (`steering`: delivered after the agent's current step) or a
    /// queued one (`queued`: when it finishes), pending until the agent takes it. Err says why not.
    fn pending_message(&self, text: &str, kind: &str) -> Result<(), String> {
        let text = text.trim_end();
        let mut v = self.view.lock().unwrap();
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let id = format!("{}-{}-{n}", self.client_id, jiff::Timestamp::now().as_millisecond());
        let action = json!({ "type": "chat/pendingMessageSet", "kind": kind, "id": id, "message": v.message(text)? });
        self.dispatch(&v.chat_uri, n, action)?;
        v.images.draft.clear();
        v.quiet();
        Ok(())
    }

    /// Steers the agent: `text` is delivered after its current step.
    pub fn steer(&self, text: &str) -> Result<(), String> {
        self.pending_message(text, "steering")
    }

    /// Queues `text` for when the agent finishes.
    pub fn follow_up(&self, text: &str) -> Result<(), String> {
        self.pending_message(text, "queued")
    }

    /// Complete one token on the pane's host. Older hosts return no items for `@`.
    pub fn complete(&self, text: &str) {
        let mut v = self.view.lock().unwrap();
        let file = text.starts_with('@');
        if !file && !command_typed(text) {
            v.completions = None;
            v.completing = None;
            return;
        }
        if v.completions.as_ref().is_some_and(|(t, _)| t == text) || v.completing.as_ref().is_some_and(|(_, t)| t == text) {
            return;
        }
        let id = self.requests.fetch_add(1, Ordering::SeqCst) as u64;
        v.completions = None;
        let offset = text.encode_utf16().count();
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": "completions", "params": { "channel": v.chat_uri, "kind": "userMessage", "text": text, "offset": offset } });
        if self.recorded {
            crate::shard::CHECK_LOG.lock().unwrap().push(format!("chat sends: {msg}"));
            let items = v.recorded_items.iter().filter(|i| {
                let a = &i["attachment"];
                if file { a["_meta"]["drovx/source"] == "file" } else { a["label"].as_str().is_some_and(|l| l.starts_with(text)) }
            }).map(|i| {
                let mut i = i.clone();
                (i["rangeStart"], i["rangeEnd"]) = (json!(0), json!(offset));
                completion(&i)
            });
            v.completions = Some((text.to_owned(), items.collect()));
        } else if let Some(out) = self.out.lock().unwrap().as_ref() {
            let _ = out.send(msg.to_string());
            v.completing = Some((id, text.to_owned()));
        }
        drop(v);
        self.news.store(true, Ordering::SeqCst);
    }

    /// Keeps the composer's unsent text (on disk: it outlives drovx).
    pub fn set_draft(&self, text: &str) {
        let mut v = self.view.lock().unwrap();
        if v.draft == text {
            return;
        }
        v.draft = text.to_owned();
        let path = draft_path(&self.id);
        if text.is_empty() {
            let _ = std::fs::remove_file(&path);
        } else {
            let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")));
            let _ = std::fs::write(&path, text);
        }
    }

    pub fn models(&self) -> Value {
        self.view.lock().unwrap().models()
    }

    /// Asks for the folder's conversations (`listSessions`): `state()`'s `conversations` once the
    /// host answers. A recording lists its recorded ones.
    pub fn list_conversations(&self) {
        let mut v = self.view.lock().unwrap();
        if v.listing.is_some() {
            return;
        }
        let id = self.requests.fetch_add(1, Ordering::SeqCst) as u64;
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": "listSessions", "params": { "channel": ahp_types::ROOT_RESOURCE_URI } });
        if self.recorded {
            crate::shard::CHECK_LOG.lock().unwrap().push(format!("chat sends: {msg}"));
            v.conversations = Some(v.recorded_conversations.iter().flatten().map(conversation).collect());
        } else if let Some(out) = self.out.lock().unwrap().as_ref() {
            let _ = out.send(msg.to_string());
            v.listing = Some(id);
        } else {
            v.listing_error = Some("Not connected to the agent host".into());
        }
        drop(v);
        self.news.store(true, Ordering::SeqCst);
    }

    /// Asks for Leo's messages on every branch of the conversation (`drovx/conversationTree`):
    /// `state()`'s `tree` once the host answers. A recording lists its recorded rows.
    pub fn list_tree(&self) {
        let mut v = self.view.lock().unwrap();
        if v.tree_listing.is_some() {
            return;
        }
        let id = self.requests.fetch_add(1, Ordering::SeqCst) as u64;
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": "drovx/conversationTree", "params": { "channel": v.chat_uri } });
        if self.recorded {
            crate::shard::CHECK_LOG.lock().unwrap().push(format!("chat sends: {msg}"));
            v.tree = Some(v.recorded_tree.clone().unwrap_or_default());
        } else if let Some(out) = self.out.lock().unwrap().as_ref() {
            let _ = out.send(msg.to_string());
            v.tree_listing = Some(id);
        } else {
            v.tree_error = Some("Not connected to the agent host".into());
        }
        drop(v);
        self.news.store(true, Ordering::SeqCst);
    }

    /// Goes back to just before Leo's message `entry` (one of `state()`'s `tree` rows), in the same
    /// conversation; `summarize`: the agent summarizes the branch left, keeping what
    /// `instructions` (may be empty) say.
    pub fn go_to(&self, entry: &str, summarize: bool, instructions: &str) -> Result<(), String> {
        let mut action = json!({ "type": "drovx/treeConversation", "entryId": entry });
        if summarize {
            action["summarize"] = true.into();
            if !instructions.trim().is_empty() {
                action["instructions"] = instructions.trim().into();
            }
        }
        self.converse(action)?;
        self.view.lock().unwrap().moving = Some(summarize);
        self.news.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Sends a conversation action (new, resume, fork, compact, tree, reload); refused while the
    /// agent works.
    fn converse(&self, action: Value) -> Result<(), String> {
        let mut v = self.view.lock().unwrap();
        let queued = v.chat.as_ref().is_some_and(|c| c.queued_messages.as_ref().is_some_and(|q| !q.is_empty()) || c.steering_message.is_some());
        if v.pending.is_some() || v.chat.as_ref().is_some_and(|c| c.active_turn.is_some()) || queued {
            return Err(WORKING.into());
        }
        if v.moving.is_some() {
            return Err("The agent is going back in the conversation; wait for it to finish".into());
        }
        if v.reload == Some(false) {
            return Err(RELOADING.into());
        }
        let reload = action["type"] == RELOAD;
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.dispatch(&v.chat_uri, n, action)?;
        v.quiet();
        // Before the host can answer (the lock is held).
        if reload {
            v.reload = Some(false);
        }
        Ok(())
    }

    /// Starts a new conversation.
    pub fn new_conversation(&self) -> Result<(), String> {
        self.converse(json!({ "type": "drovx/newConversation" }))
    }

    /// Switches the agent to the folder's conversation `id` (one of `state()`'s `conversations`).
    pub fn resume(&self, id: &str) -> Result<(), String> {
        self.converse(json!({ "type": "drovx/resumeConversation", "conversation": id }))
    }

    /// Starts a new conversation from turn `turn`'s message: the turns before it.
    pub fn fork(&self, turn: &str) -> Result<(), String> {
        self.converse(json!({ "type": "drovx/forkConversation", "turnId": turn }))
    }

    /// Compacts the conversation; `instructions` (may be empty) say what the summary should keep.
    pub fn compact(&self, instructions: &str) -> Result<(), String> {
        let mut action = json!({ "type": "drovx/compactConversation" });
        if !instructions.trim().is_empty() {
            action["instructions"] = instructions.trim().into();
        }
        self.converse(action)
    }

    /// Has the agent reload its extensions, skills, prompt templates and settings (Pi's /reload),
    /// in the same conversation: `state()`'s `reload` is `running`, then `done`, or the host
    /// refuses with why (`notice`).
    pub fn reload(&self) -> Result<(), String> {
        self.converse(json!({ "type": RELOAD }))?;
        self.news.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Sets the chat's config value `key` (the model or the thinking level): the host applies it
    /// once the agent has, or refuses it with why (the chat's notice).
    fn configure(&self, key: &str, value: &str) -> Result<(), String> {
        let mut v = self.view.lock().unwrap();
        if key == MODEL && v.model_list().iter().filter(|m| m.id == value).nth(1).is_some() {
            return Err("This agent host can't distinguish these providers. Open a new agent pane to switch models.".into());
        }
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.dispatch(&v.chat_uri, n, json!({ "type": "chat/configChanged", "config": { key: value } }))?;
        v.quiet();
        Ok(())
    }

    /// Switches the agent to model `id` (one of [`Conversation::models`]).
    pub fn set_model(&self, id: &str) -> Result<(), String> {
        self.configure(MODEL, id)
    }

    pub fn set_thinking(&self, level: &str) -> Result<(), String> {
        self.configure(THINKING, level)
    }

    /// The current model's next thinking level, after the last its first.
    pub fn cycle_thinking(&self) -> Result<(), String> {
        let (levels, now, model) = {
            let v = self.view.lock().unwrap();
            (v.thinking_levels(), v.selected(THINKING), v.current_model().map(|m| m.name.clone()))
        };
        if levels.len() < 2 {
            return Err(format!("{} has no thinking levels to choose from", model.as_deref().unwrap_or("The model")));
        }
        let at = now.and_then(|l| levels.iter().position(|x| *x == l));
        let next = at.map_or(0, |i| (i + 1) % levels.len());
        self.set_thinking(&levels[next])
    }

    /// The open question `request` (its input request in the running turn).
    fn open_request(v: &View, request: &str) -> Result<ahp_types::state::ChatInputRequest, String> {
        let parts = v.chat.as_ref().and_then(|c| c.active_turn.as_ref()).map(|t| t.response_parts.as_slice()).unwrap_or_default();
        parts
            .iter()
            .find_map(|p| match p {
                ResponsePart::InputRequest(r) if r.response.is_none() && r.request.id == request => Some(r.request.clone()),
                _ => None,
            })
            .ok_or_else(|| "The agent no longer waits for this answer".to_owned())
    }

    /// Answers the agent's question `request` with `replies`: one `{ selected: [option ID], text }`
    /// per question, in order (`ask.rs`). Err says what is missing.
    pub fn answer(&self, request: &str, replies: &Value) -> Result<(), String> {
        let mut v = self.view.lock().unwrap();
        let answers = crate::ask::answers(&Self::open_request(&v, request)?, replies)?;
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.dispatch(&v.chat_uri, n, json!({ "type": "chat/inputCompleted", "requestId": request, "response": "accept", "answers": answers }))?;
        v.answered = Some(request.to_owned());
        v.quiet();
        drop(v);
        self.news.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Dismisses the agent's question `request`: it gets no answer.
    pub fn dismiss(&self, request: &str) -> Result<(), String> {
        let mut v = self.view.lock().unwrap();
        Self::open_request(&v, request)?;
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.dispatch(&v.chat_uri, n, json!({ "type": "chat/inputCompleted", "requestId": request, "response": "decline" }))?;
        v.answered = Some(request.to_owned());
        v.quiet();
        drop(v);
        self.news.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Stops the turn the agent is working on.
    pub fn cancel(&self) -> Result<(), String> {
        let mut v = self.view.lock().unwrap();
        let Some(turn) = v.chat.as_ref().and_then(|c| c.active_turn.as_ref()).map(|t| t.id.clone()) else {
            return Err("The agent is not working".into());
        };
        let n = self.client_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.dispatch(&v.chat_uri, n, json!({ "type": "chat/turnCancelled", "turnId": turn, "duration": 0 }))?;
        let images: Vec<_> = v.chat.iter().flat_map(|c| c.queued_messages.iter().flatten())
            .flat_map(|m| m.message.attachments.iter().flatten().cloned()).collect();
        v.images.restore(images);
        Ok(())
    }

    fn dispatch(&self, channel: &str, n: i64, action: Value) -> Result<(), String> {
        let msg = json!({ "jsonrpc": "2.0", "method": "dispatchAction", "params": { "channel": channel, "clientSeq": n, "action": action } });
        if self.recorded {
            crate::shard::CHECK_LOG.lock().unwrap().push(format!("chat sends: {msg}"));
            return Ok(());
        }
        match self.out.lock().unwrap().as_ref() {
            Some(out) if out.send(msg.to_string()).is_ok() => Ok(()),
            _ => Err("Not connected to the agent host".into()),
        }
    }

    fn changed(&self, wake: &dyn Fn()) {
        self.news.store(true, Ordering::SeqCst);
        wake();
    }

    /// Connects, and connects again whenever the connection drops, until closed.
    fn run(&self, socket: &Path, wake: &dyn Fn()) {
        let mut tries = 0u32;
        while !self.closed.load(Ordering::SeqCst) {
            match UnixStream::connect(socket) {
                Ok(stream) => {
                    self.session(stream, wake);
                    let mut v = self.view.lock().unwrap();
                    // An SSH forward accepts locally even when the remote socket is gone.
                    tries = if v.connected { 0 } else { tries.saturating_add(1) };
                    v.connected = false;
                    v.completing = None;
                    v.completions = None;
                    if tries >= 10 && self.id.starts_with("ssh:") {
                        v.ended = true;
                        v.status = "The remote agent host is not answering. Check the SSH connection or start the agent again.".into();
                    } else {
                        v.status = "Lost the agent host; reconnecting…".into();
                    }
                    // A prompt in flight may be lost with the connection: the replay shows it
                    // if the host took it. A listing asked for is lost with it.
                    v.pending = None;
                    v.images.sending.clear();
                    v.images.supported = false;
                    v.inline.disconnect();
                    v.listing = None;
                    v.tree_listing = None;
                    // The host may have gone back meanwhile: the replay or snapshot shows it.
                    v.moving = None;
                    v.reload = None;
                    // So is an answer in flight: the question shows again until the host says.
                    v.answered = None;
                    drop(v);
                    self.changed(wake);
                }
                Err(e) => {
                    tries = tries.saturating_add(1);
                    // After a second (the time Rex takes to bring a pane's program back), say why.
                    if tries == 10 {
                        let mut v = self.view.lock().unwrap();
                        // Locally, a socket nobody listens on means its host is gone for good.
                        v.ended = !self.id.starts_with("ssh:") && matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound);
                        v.status = if self.id.starts_with("ssh:") {
                            "Waiting for the SSH connection…".into()
                        } else if v.ended {
                            ENDED.into()
                        } else {
                            format!("Cannot reach the agent host: {e}")
                        };
                        drop(v);
                        self.changed(wake);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(if tries < 10 { 100 } else { 1000 }));
        }
    }

    /// One connection: initialize (or reconnect from the last action seen), subscribe to the
    /// chat, then apply actions until it drops.
    fn session(&self, stream: UnixStream, wake: &dyn Fn()) {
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
        let request = |id: u64, method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        {
            let v = self.view.lock().unwrap();
            let first = if v.chat.is_some() {
                request(1, "reconnect", json!({ "channel": "ahp-root://", "clientId": self.client_id, "lastSeenServerSeq": v.seq, "subscriptions": [ahp_types::ROOT_RESOURCE_URI, v.chat_uri], "_meta": { "drovx/instance": v.instance, "drovx/asks": true } }))
            } else {
                request(1, "initialize", json!({ "channel": "ahp-root://", "protocolVersions": [ahp_types::PROTOCOL_VERSION], "clientId": self.client_id, "initialSubscriptions": ["ahp-root://"], "_meta": { "drovx/asks": true } }))
            };
            let _ = tx.send(first);
        }
        {
            let mut out = self.out.lock().unwrap();
            if self.closed.load(Ordering::SeqCst) {
                return;
            }
            // close() drops the only sender so the writer also wakes a blocked reader.
            *out = Some(tx);
        }
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        while reader.read_until(b'\n', &mut buf).map(|n| n > 0).unwrap_or(false) {
            if self.closed.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(msg) = serde_json::from_slice::<Value>(&buf) {
                let mut v = self.view.lock().unwrap();
                if let Next::Subscribe(chat) = v.take(msg, &self.client_id)
                    && let Some(tx) = self.out.lock().unwrap().as_ref()
                {
                    let _ = tx.send(request(2, "subscribe", json!({ "channel": chat })));
                }
                self.remember(&v);
                if v.chat.is_some() && !v.connected {
                    v.connected = true;
                    v.ended = false;
                    v.status.clear();
                }
                drop(v);
                self.changed(wake);
            }
            // Keep room for streaming actions, not a whole snapshot per idle pane.
            // 64 KiB bounds retained capacity only; read_until can grow past it.
            if buf.capacity() > 64 * 1024 {
                buf = Vec::new();
            } else {
                buf.clear();
            }
            #[cfg(test)]
            if let Some(tx) = &self.idle_capacity {
                tx.send(buf.capacity()).unwrap();
            }
        }
        *self.out.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod clipboard;
    mod transcript;

    fn snapshot() -> Value {
        json!({ "jsonrpc": "2.0", "id": 2, "result": { "snapshot": { "resource": "ahp-chat:/x", "fromSeq": 3, "state": {
            "resource": "ahp-chat:/x", "title": "drovx", "status": 1, "modifiedAt": "2026-01-01T00:00:00Z", "turns": [],
            "_meta": { "drovx/agent": { "state": "running", "message": "" } } } } } })
    }

    fn action(seq: u64, action: Value, origin: Option<&str>) -> Value {
        let mut env = json!({ "channel": "ahp-chat:/x", "serverSeq": seq, "action": action });
        if let Some(o) = origin {
            env["origin"] = json!({ "clientId": o, "clientSeq": 1 });
        }
        json!({ "jsonrpc": "2.0", "method": "action", "params": env })
    }

    fn started(turn: &str, text: &str) -> Value {
        json!({ "type": "chat/turnStarted", "turnId": turn, "startedAt": "2026-01-01T00:00:00Z", "message": { "text": text, "origin": { "kind": "user" } } })
    }

    #[test]
    fn idle_session_reuses_small_buffers_but_releases_large_lines() {
        let (tx, rx) = channel();
        let conv = Conversation { idle_capacity: Some(tx), ..Conversation::new("test-receive", false) };
        std::thread::scope(|scope| {
            let (client, mut host) = UnixStream::pair().unwrap();
            host.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
            scope.spawn(|| conv.session(client, &|| {}));
            let mut send = |line: &str| {
                writeln!(host, "{line}").unwrap();
                let capacity = rx.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(capacity <= 64 * 1024, "retained {capacity} bytes");
                capacity
            };

            let title = "x".repeat(1024 * 1024);
            let mut large = snapshot();
            large["result"]["snapshot"]["state"]["title"] = json!(title);
            send(&large.to_string());
            assert!(conv.view.lock().unwrap().chat.as_ref().unwrap().title == title);

            let small = send(&action(4, started("t1", "hello"), None).to_string());
            let complete = action(5, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }), None);
            assert!(small > 0);
            assert_eq!(send(&complete.to_string()), small, "reuse the streaming buffer");
            send(&title); // Oversized invalid JSON must also release the buffer.
            send(&action(6, started("t2", "again"), None).to_string());
            let v = conv.view.lock().unwrap();
            assert_eq!(v.seq, 6);
            let chat = v.chat.as_ref().unwrap();
            assert_eq!(chat.turns[0].message.text, "hello");
            assert_eq!(chat.active_turn.as_ref().unwrap().message.text, "again");
        });
    }

    #[test]
    fn initialize_names_the_chat_to_subscribe_to() {
        let mut v = View::default();
        let init = json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "1.1.0", "serverSeq": 7, "_meta": { "drovx/chat": "ahp-chat:/x" }, "snapshots": [] } });
        assert_eq!(v.take(init, "me"), Next::Subscribe("ahp-chat:/x".into()));
        assert_eq!(v.seq, 7);
    }

    #[test]
    fn a_streamed_answer_reads_as_one_markdown_part() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.pending = Some(("t1".into(), "hi".into()));
        v.take(action(4, started("t1", "hi"), Some("me")), "me");
        assert!(v.pending.is_none(), "the echo replaces the pending prompt");
        v.take(action(5, json!({ "type": "chat/responsePart", "turnId": "t1", "part": { "kind": "markdown", "id": "p", "content": "" } }), None), "me");
        for (i, d) in ["Hello ", "**world**"].iter().enumerate() {
            v.take(action(6 + i as u64, json!({ "type": "chat/delta", "turnId": "t1", "partId": "p", "content": d }), None), "me");
        }
        let d = v.describe("x");
        assert_eq!(d["working"], true);
        assert_eq!(d["turns"][0]["state"], "running");
        assert_eq!(d["turns"][0]["parts"][0]["text"], "Hello **world**");
        v.take(action(8, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }), None), "me");
        let d = v.describe("x");
        assert_eq!(d["working"], false);
        assert_eq!(d["turns"][0]["state"], "complete");
        assert_eq!(v.seq, 8);
    }

    #[test]
    fn a_refused_image_returns_to_the_draft_and_never_sends_to_an_old_host() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        let mut prompt = started("t1", "");
        prompt["message"]["attachments"] = json!([{ "type": "embeddedResource", "contentType": "image/png", "data": "YWJj", "label": "Screenshot" }]);
        let mut refused = action(4, prompt.clone(), Some("me"));
        refused["params"]["rejectionReason"] = json!("The agent is not running");
        v.take(refused, "me");
        let state = v.describe("x");
        assert_eq!(state["images"][0]["label"], "Screenshot");
        assert!(!state.to_string().contains("YWJj"), "no payload on each render");
        assert!(v.message("look").unwrap_err().contains("host"));
        v.images.supported = true;
        assert_eq!(v.message("").unwrap(), prompt["message"]);
    }

    #[test]
    fn a_refused_prompt_shows_why_and_leaves_no_turn() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.pending = Some(("t1".into(), "hi".into()));
        let mut refused = action(4, started("t1", "hi"), Some("me"));
        refused["params"]["rejectionReason"] = json!("The agent is not running");
        v.take(refused, "me");
        let d = v.describe("x");
        assert_eq!(d["notice"], "The agent is not running");
        assert_eq!(d["turns"].as_array().unwrap().len(), 0);
    }

    fn act(v: &mut View, seq: u64, a: Value) {
        v.take(action(seq, a, None), "me");
    }

    fn tool(v: &mut View, seq: &mut u64, id: &str, name: &str, input: Value, label: &str) {
        let mut next = |v: &mut View, a: Value| {
            *seq += 1;
            act(v, *seq, a)
        };
        next(v, json!({ "type": "chat/toolCallStart", "turnId": "t1", "toolCallId": id, "toolName": name, "displayName": name }));
        next(v, json!({ "type": "chat/toolCallReady", "turnId": "t1", "toolCallId": id, "invocationMessage": label, "toolInput": input.to_string(), "confirmed": "not-needed" }));
    }

    fn done(v: &mut View, seq: &mut u64, id: &str, label: &str, success: bool, content: Value, meta: Value) {
        *seq += 1;
        let mut a = json!({ "type": "chat/toolCallComplete", "turnId": "t1", "toolCallId": id, "result": { "success": success, "pastTenseMessage": label, "content": content } });
        if !meta.is_null() {
            a["_meta"] = meta;
        }
        act(v, *seq, a);
    }

    /// A turn that thought, read a file twice, edited it, ran a command that failed and is
    /// running another, after writing a line of text.
    fn working() -> View {
        let mut v = View::default();
        v.take(snapshot(), "me");
        let mut seq = 4;
        act(&mut v, seq, started("t1", "fix it"));
        seq += 1;
        act(&mut v, seq, json!({ "type": "chat/responsePart", "turnId": "t1", "part": { "kind": "reasoning", "id": "r1", "content": "Look at a.c first.\nThen fix." } }));
        tool(&mut v, &mut seq, "c1", "read", json!({ "path": "a.c" }), "read a.c");
        done(&mut v, &mut seq, "c1", "read a.c", true, json!([{ "type": "text", "text": "int x;" }]), Value::Null);
        tool(&mut v, &mut seq, "c2", "read", json!({ "path": "a.c", "offset": 3 }), "read a.c from line 3");
        done(&mut v, &mut seq, "c2", "read a.c from line 3", true, json!([{ "type": "embeddedResource", "data": "AAAA", "contentType": "image/png" }]), Value::Null);
        tool(&mut v, &mut seq, "c3", "edit", json!({ "path": "a.c" }), "edit a.c");
        done(&mut v, &mut seq, "c3", "edit a.c +1 −1", true, json!([]), json!({ "drovx/diff": "-int x;\n+int y;\n" }));
        seq += 1;
        act(&mut v, seq, json!({ "type": "chat/responsePart", "turnId": "t1", "part": { "kind": "markdown", "id": "m1", "content": "Now the tests." } }));
        tool(&mut v, &mut seq, "c4", "bash", json!({ "command": "make test" }), "bash make test");
        done(&mut v, &mut seq, "c4", "bash make test → exit 2", false, json!([{ "type": "text", "text": "1 failed" }]), Value::Null);
        tool(&mut v, &mut seq, "c5", "bash", json!({ "command": "make test V=1" }), "bash make test V=1");
        v
    }

    #[test]
    fn large_tool_snapshot_survives_decode_and_the_next_action() {
        use ahp_types::state::{ToolCallState, ToolResultContent};

        const SIZE: usize = 8 * 1024 * 1024;
        let lines = {
            let mut msg = snapshot();
            let snap = &mut msg["result"]["snapshot"];
            snap["state"] = json!(working().chat);
            let parts = &mut snap["state"]["activeTurn"]["responseParts"];
            parts[1]["toolCall"]["content"][0]["text"] = Value::String("x".repeat(SIZE));
            parts[2]["toolCall"]["content"][0]["data"] = Value::String("YWJj".repeat(SIZE / 4));
            snap["fromSeq"] = json!(40);
            let complete = action(41, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}), None);
            format!("{msg}\n{complete}")
        };
        let conv = Conversation::recorded("test-large-tool-snapshot", &lines).unwrap();
        {
            let v = conv.view.lock().unwrap();
            assert_eq!(v.seq, 41);
            let chat = v.chat.as_ref().unwrap();
            assert!(chat.active_turn.is_none());
            let parts = &chat.turns[0].response_parts;
            let output = |i: usize| {
                let ResponsePart::ToolCall(part) = &parts[i] else { panic!("missing tool call") };
                let ToolCallState::Completed(call) = &part.tool_call else { panic!("missing result") };
                &call.content.as_ref().unwrap()[0]
            };
            let ToolResultContent::Text(text) = output(1) else { panic!("missing text") };
            let ToolResultContent::EmbeddedResource(image) = output(2) else { panic!("missing image") };
            assert_eq!((text.text.len(), image.data.len()), (SIZE, SIZE));
            assert!(text.text.bytes().all(|b| b == b'x'));
            assert!(image.data.as_bytes().chunks(4).all(|chunk| chunk == b"YWJj"));
        }
        conv.close();
    }

    #[test]
    fn reconnect_only_replaces_valid_state_after_decoding_the_chat() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.pending = Some(("t1".into(), "hi".into()));
        let place = v.transcript;
        let images = v.images.history;
        let root = json!({"resource":"ahp-root://","fromSeq":2,"state":{"agents":[]}});
        let reconnect = |chat: &Value| json!({"result":{"type":"snapshot","snapshots":[root,chat],"_meta":{"drovx/instance":"next"}}});
        let mut chat = snapshot()["result"]["snapshot"].take();
        chat["fromSeq"] = json!(2);
        chat["state"]["_meta"]["drovx/history"] = json!({"generation":1,"unbound":true});
        chat["state"]["title"] = json!("fork");
        for (field, value) in [
            ("/state/title", json!(false)),
            ("/fromSeq", json!("broken")),
            ("/fromSeq", json!(-1)),
            ("/resource", json!("ahp-chat:/y")),
            ("/resource", Value::Null),
        ] {
            let mut bad = chat.clone();
            *bad.pointer_mut(field).unwrap() = value;
            v.take(reconnect(&bad), "me");
            assert_eq!((v.seq, v.instance.as_str()), (3, ""), "{field}");
            assert!(v.pending.is_some());
            assert_eq!(v.chat_uri, "ahp-chat:/x");
            assert_eq!(v.chat.as_ref().unwrap().title, "drovx");
            assert_eq!((v.transcript, v.images.history), (place, images));
        }

        v.take(reconnect(&chat), "me");
        assert!(v.root.is_some());
        assert_eq!((v.seq, v.instance.as_str()), (2, "next"));
        assert!(v.pending.is_none());
        assert_eq!(v.chat.as_ref().unwrap().title, "fork");
        assert_eq!((v.generation, v.unbound), (Some(1), true));
        assert_ne!(v.transcript, place);
        let place = v.transcript;
        let images = v.images.history;
        v.take(reconnect(&chat), "me");
        assert_eq!(v.transcript, place);
        assert_ne!(v.images.history, images);
    }

    #[test]
    fn the_work_line_counts_the_steps_by_kind_and_names_the_one_running() {
        let mut v = working();
        let d = v.describe("x");
        let w = &d["turns"][0]["work"];
        assert_eq!(w["summary"], "Read 1 file, edited 1 file, ran 2 commands", "a file read twice counts once");
        assert_eq!(w["current"], "bash make test V=1");
        assert_eq!(w["failed"], 1);
        let labels: Vec<&str> = w["steps"].as_array().unwrap().iter().map(|s| s["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["Look at a.c first.", "read a.c", "read a.c from line 3", "edit a.c +1 −1", "Now the tests.", "bash make test → exit 2", "bash make test V=1"]);
        let states: Vec<&str> = w["steps"].as_array().unwrap().iter().map(|s| s["state"].as_str().unwrap()).collect();
        assert_eq!(states, ["done", "done", "done", "done", "done", "failed", "running"]);
        assert_eq!(w["steps"][5]["hasOutput"], true);
        assert_eq!(w["steps"][6]["hasOutput"], false, "no need to fetch the tool's input for an empty live tail");
        assert_eq!(d["turns"][0]["parts"].as_array().unwrap().len(), 0, "text before a step is a step, not the answer");
    }

    #[test]
    fn the_text_after_the_last_step_is_the_answer() {
        let mut v = working();
        done(&mut v, &mut 40, "c5", "bash make test V=1", true, json!([]), Value::Null);
        act(&mut v, 41, json!({ "type": "chat/responsePart", "turnId": "t1", "part": { "kind": "markdown", "id": "m2", "content": "Fixed." } }));
        act(&mut v, 42, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 48000 }));
        let d = v.describe("x");
        let t = &d["turns"][0];
        assert_eq!(t["parts"][0]["text"], "Fixed.");
        assert_eq!(t["work"]["duration"], 48000);
        assert_eq!(t["work"]["current"], Value::Null, "nothing runs in a finished turn");
    }

    #[test]
    fn an_opened_step_has_its_input_output_diff_and_pictures() {
        let v = working();
        let bash = v.step("t1", "c4");
        assert_eq!(bash["input"], "make test", "a command shows as its command line");
        assert_eq!(bash["output"], "1 failed");
        assert_eq!(bash["state"], "failed");
        assert_eq!(v.step("t1", "c3")["diff"], "-int x;\n+int y;\n");
        assert_eq!(v.step("t1", "c2")["images"][0], "data:image/png;base64,AAAA");
        assert!(v.step("t1", "c1")["input"].as_str().unwrap().contains("\"path\": \"a.c\""), "other input as JSON");
        assert_eq!(v.step("t1", "r1")["text"], "Look at a.c first.\nThen fix.");
        assert_eq!(v.step("t1", "nope"), Value::Null);
    }

    #[test]
    fn a_cancelled_turn_marks_its_running_step_cancelled() {
        let mut v = working();
        act(&mut v, 40, json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 9000 }));
        let d = v.describe("x");
        let w = &d["turns"][0]["work"];
        assert_eq!(w["steps"][6]["state"], "cancelled");
        assert_eq!(w["cancelled"], 1);
        assert_eq!(d["turns"][0]["state"], "cancelled");
    }

    #[test]
    fn the_agent_report_reaches_the_view() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.take(action(4, json!({ "type": "drovx/agent", "state": "exited", "message": "the agent exited" }), None), "me");
        assert_eq!(v.describe("x")["agent"]["state"], "exited");
    }

    #[test]
    fn a_host_of_another_drovx_protocol_is_not_spoken_to_and_can_be_started_again() {
        let mut v = View::default();
        let init = json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "1.1.0", "serverSeq": 7,
            "serverInfo": { "name": "drovx-agent-host", "version": "9.0.0" }, "_meta": { "drovx/chat": "ahp-chat:/x", "drovx/protocol": 2 }, "snapshots": [] } });
        assert_eq!(v.take(init, "me"), Next::Nothing, "no subscribing to it");
        let d = v.describe("x");
        assert!(d["status"].as_str().unwrap().contains("9.0.0"), "{}", d["status"]);
        assert_eq!(d["startAgain"], true);
        let mut v = View::default();
        let init = json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "1.1.0", "serverSeq": 7, "_meta": { "drovx/chat": "ahp-chat:/x" }, "snapshots": [] } });
        assert_eq!(v.take(init, "me"), Next::Subscribe("ahp-chat:/x".into()), "a host of before the protocol number speaks the first");
    }

    #[test]
    fn an_agent_that_exited_or_could_not_start_or_whose_host_is_gone_can_be_started_again() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.connected = true;
        assert_eq!(v.describe("x")["startAgain"], false, "the agent runs");
        for state in ["exited", "failed"] {
            v.take(action(4, json!({ "type": "drovx/agent", "state": state, "message": "why" }), None), "me");
            assert_eq!(v.describe("x")["startAgain"], true, "{state}");
        }
        let mut v = View { ended: true, ..View::default() };
        assert_eq!(v.describe("x")["startAgain"], true, "the host is gone");
    }

    #[test]
    fn the_conversation_the_pane_is_on_reaches_the_view() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.take(action(4, json!({ "type": "drovx/conversation", "id": null, "cwd": "/src/app" }), None), "me");
        assert_eq!(v.whereabouts(), Some((None, "/src/app".into())));
        v.take(action(5, json!({ "type": "drovx/conversation", "id": "c1", "cwd": "/src/app" }), None), "me");
        assert_eq!(v.whereabouts(), Some((Some("c1".into()), "/src/app".into())));
    }

    #[test]
    fn start_again_asks_the_host_to_start_its_agent_again() {
        let lines = [snapshot(), action(4, json!({ "type": "drovx/agent", "state": "exited", "message": "the agent exited (signal: 9)" }), None)].map(|l| l.to_string()).join("\n");
        let conv = Conversation::recorded("test-start-again", &lines).unwrap();
        conv.start_again().unwrap();
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        assert!(log.iter().any(|l| l.contains("chat sends") && l.contains("drovx/restartAgent")), "{log:?}");
        drop(log);
        conv.close();
        let running = [snapshot()].map(|l| l.to_string()).join("\n");
        let conv = Conversation::recorded("test-start-again-running", &running).unwrap();
        assert!(conv.start_again().is_err(), "nothing to start again while it runs");
        conv.close();
    }

    /// A minimal host on a socket: answers initialize, subscribe and reconnect as the agent host
    /// does, echoes dispatched actions, and hands each request to the test.
    fn fake_host(socket: &Path) -> std::sync::mpsc::Receiver<(Value, std::os::unix::net::UnixStream)> {
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let mut w = stream.try_clone().unwrap();
                    for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok) {
                        let msg: Value = serde_json::from_str(&line).unwrap();
                        let reply = |result: Value| json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result });
                        let out = match msg["method"].as_str().unwrap() {
                            "initialize" => Some(reply(json!({ "protocolVersion": "1.1.0", "serverSeq": 3, "_meta": { "drovx/chat": "ahp-chat:/x", "drovx/instance": "run-1" }, "snapshots": [] }))),
                            "subscribe" => Some(snapshot()),
                            "reconnect" => Some(reply(json!({ "type": "replay", "actions": [action(5, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }), None)["params"]], "missing": [] }))),
                            _ => None,
                        };
                        if let Some(out) = out {
                            writeln!(w, "{out}").unwrap();
                        }
                        tx.send((msg, w.try_clone().unwrap())).unwrap();
                    }
                });
            }
        });
        rx
    }

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(std::time::Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn large_pngs_render_inline_and_open_from_both_sources() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use image::{ImageEncoder, codecs::png::{CompressionType, FilterType, PngEncoder}};
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Uncompressed, FilterType::NoFilter)
            .write_image(&vec![0; 8 << 20], 2048, 1024, image::ExtendedColorType::Rgba8).unwrap();
        assert!(png.len() > 5 << 20);
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("host.sock");
        let requests = fake_host(&socket);
        let chat = Arc::new(Conversation { socket: Some(socket), ..Conversation::new("ssh:test:pane", false) });
        chat.view.lock().unwrap().inline.supported = true;
        for remote in [false, true] {
            if remote { png.resize(20 << 20, 0); }
            let data = STANDARD.encode(&png);
            let src = if remote { "shot.png".into() } else { format!("data:image/png;base64,{data}") };
            let md = chat.view.lock().unwrap().inline.answer("turn", "part", &format!("![shot]({src})"));
            let id = md["pictures"][0]["id"].as_str().unwrap();
            let reply = || {
                if remote {
                    let (msg, mut stream) = requests.recv_timeout(Duration::from_secs(2)).unwrap();
                    assert_eq!(msg["params"]["maxBytes"], 20 << 20);
                    writeln!(stream, r#"{{"id":1,"result":"{data}"}}"#).unwrap();
                }
            };
            chat.load_preview(id);
            reply();
            wait("large preview", || chat.preview(id).is_some());
            chat.inspect(id, None);
            reply();
            wait("large original", || chat.view.lock().unwrap().inline.viewed_size() == Some([2048, 1024]));
        }
    }

    #[test]
    fn inline_files_only_come_from_the_current_agent_even_if_the_desktop_has_them() {
        use base64::Engine;
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("host.sock");
        let requests = fake_host(&socket);
        let chat = Arc::new(Conversation { socket: Some(socket), ..Conversation::new("ssh:test:pane", false) });
        let file = dir.path().join("same name.png");
        let mut desktop = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(12, 9).write_to(&mut desktop, image::ImageFormat::Png).unwrap();
        std::fs::write(&file, desktop.get_ref()).unwrap();
        let path = file.to_str().unwrap();
        let uri = url::Url::from_file_path(&file).unwrap();
        let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        let remote = encode(include_bytes!("../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png"));
        let take = |msg: Value| { chat.view.lock().unwrap().take(msg, "me"); };
        take(snapshot());
        let show = |turn: &str, src: &str| {
            let text = format!("![chart]({src})");
            let md = chat.view.lock().unwrap().inline.answer(turn, "part", &text);
            let id = md["text"].as_str().unwrap().strip_prefix("![chart](").unwrap().strip_suffix(')').unwrap();
            chat.load_preview(id);
            id.to_owned()
        };
        let reply = |file: &str| {
            let (msg, stream) = requests.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(msg["method"], "drovx/readImage");
            assert_eq!(msg["params"]["path"], file);
            assert_eq!(msg["params"]["instance"], "a");
            stream
        };
        let old = show("old", uri.as_str());
        take(json!({"result":{"type":"replay","actions":[],"_meta":{"drovx/instance":"a","drovx/readImage":true}}}));
        for bad in ["https://example.org/p.png", "//example.org/p.png", "file://another/p.png", "data:image/svg+xml;base64,AAAA"] {
            show(bad, bad);
        }
        let restored = show("old", uri.as_str());
        assert_ne!(restored, old, "an offline fallback must not survive replay");
        writeln!(reply(path), "{}", json!({"id":1, "result":remote})).unwrap();
        wait("restored preview", || chat.preview(&restored).is_some());
        let stale = show("1", uri.as_str());
        let mut late = reply(path);
        take(action(6, json!({"type":"drovx/conversationChanged"}), None));
        let current = show("1", uri.as_str());
        writeln!(late, "{}", json!({"id":1, "result":remote})).unwrap();
        writeln!(reply(path), "{}", json!({"id":1, "result":null})).unwrap();
        let good = show("2", uri.as_str());
        writeln!(reply(path), "{}", json!({"id":1, "result":remote})).unwrap();
        wait("remote preview", || chat.preview(&good).is_some());
        assert_eq!(chat.preview(&good).unwrap().size(), Some([32, 32]));
        let changed = show("3", uri.as_str());
        writeln!(reply(path), "{}", json!({"id":1,"result":encode(desktop.get_ref())})).unwrap();
        wait("overwritten file", || chat.preview(&changed).is_some());
        assert_eq!(chat.preview(&changed).unwrap().size(), Some([12, 9]));
        for id in [old, stale, current] {
            assert!(chat.preview(&id).is_none(), "neither the old reply nor the desktop image");
        }
        assert_eq!(show("3", uri.as_str()), changed);
        let lost = show("4", "plots/x.png");
        reply("plots/x.png").shutdown(std::net::Shutdown::Both).unwrap();
        assert!(chat.preview(&lost).is_none());
        assert!(requests.try_recv().is_err(), "no retries on redraw");

        let refs = chat.view.lock().unwrap().inline.answer("files", "part", &format!("renders/front.png and `{path}`"));
        let id = |i: usize| refs["pictures"][i]["id"].as_str().unwrap();
        chat.load_preview(id(0));
        assert!(requests.try_recv().is_err(), "mentioning a file never reads it");
        chat.inspect(id(0), None);
        let mut slow = reply("renders/front.png");
        chat.inspect(id(1), None);
        writeln!(reply(path), "{}", json!({"id":1,"result":remote})).unwrap();
        let size = || chat.view.lock().unwrap().inline.viewed_size();
        wait("viewer reads remote, not desktop", || size() == Some([32, 32]));
        assert!(writeln!(slow, "{}", json!({"id":1,"result":encode(desktop.get_ref())})).is_err(), "previous selection cancelled");
        assert_eq!(size(), Some([32, 32]));
        chat.inspect(id(0), None);
        let mut late = reply("renders/front.png");
        // Adding a Markdown image replaces the plain mention's display handle.
        chat.view.lock().unwrap().inline.answer("files", "part", &format!("renders/front.png and `{path}` ![side](side.png)"));
        chat.news.store(false, Ordering::SeqCst);
        writeln!(late, "{}", json!({"id":1,"result":null})).unwrap();
        wait("failed original", || chat.news.load(Ordering::SeqCst));
        chat.inspect(id(0), None);
        let mut before_drop = reply("renders/front.png");
        chat.view.lock().unwrap().inline.disconnect();
        take(json!({"result":{"type":"replay","actions":[],"_meta":{"drovx/instance":"a","drovx/readImage":true}}}));
        assert!(writeln!(before_drop, "{}", json!({"id":1,"result":remote})).is_err(), "disconnected read cancelled");
        assert_eq!(size(), None);
        chat.inspect(id(0), None);
        let mut late = reply("renders/front.png");
        take(action(7, json!({"type":"drovx/conversationChanged"}), None));
        assert!(writeln!(late, "{}", json!({"id":1,"result":remote})).is_err(), "old history cancelled");
        assert_eq!(size(), None);
        chat.inspect(id(0), None);
        assert!(requests.try_recv().is_err(), "a previous history cannot start another read");
    }

    #[test]
    fn the_client_subscribes_sends_prompts_and_catches_up_after_a_drop() {
        let dir = std::env::temp_dir().join(format!("drovx-agent-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("x.sock");
        let _ = std::fs::remove_file(&socket);
        let requests = fake_host(&socket);
        let conv = Conversation::connect("test-live", socket.clone(), || {});
        let next = |what: &str| loop {
            let (msg, w) = requests.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("no {what}"));
            if msg["method"] == what {
                return (msg, w);
            }
        };
        next("initialize");
        next("subscribe");
        wait("the snapshot", || conv.view.lock().unwrap().connected);
        conv.send("hello").unwrap();
        let (sent, mut w) = next("dispatchAction");
        assert_eq!(sent["params"]["action"]["message"]["text"], "hello");
        let echo = action(4, json!({ "type": "chat/turnStarted", "turnId": "t1", "startedAt": "2026-01-01T00:00:00Z", "message": { "text": "hello", "origin": { "kind": "user" } } }), None);
        writeln!(w, "{echo}").unwrap();
        wait("the turn", || conv.view.lock().unwrap().chat.as_ref().is_some_and(|c| c.active_turn.is_some()));
        // The connection drops; the client reconnects from the last action it saw.
        w.shutdown(std::net::Shutdown::Both).unwrap();
        let (again, _) = next("reconnect");
        assert_eq!(again["params"]["lastSeenServerSeq"], 4);
        assert_eq!(again["params"]["_meta"]["drovx/instance"], "run-1", "the run of the host it knew");
        wait("the replay", || conv.view.lock().unwrap().chat.as_ref().is_some_and(|c| c.turns.len() == 1));
        conv.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_run_of_the_host_replaces_the_conversation_and_its_sequence() {
        let mut v = View::default();
        let init = json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "1.1.0", "serverSeq": 2, "_meta": { "drovx/chat": "ahp-chat:/x", "drovx/instance": "run-1" }, "snapshots": [] } });
        v.take(init, "me");
        v.take(snapshot(), "me");
        for seq in 4..50 {
            act(&mut v, seq, json!({ "type": "drovx/agent", "state": "running", "message": "" }));
        }
        assert_eq!((v.seq, v.instance.as_str()), (49, "run-1"));
        // Rex brought the pane's program back: the new run answers `reconnect` with a snapshot.
        let mut snap = snapshot()["result"]["snapshot"].clone();
        snap["fromSeq"] = json!(5);
        snap["state"]["title"] = json!("again");
        v.take(json!({ "jsonrpc": "2.0", "id": 1, "result": { "type": "snapshot", "snapshots": [snap], "_meta": { "drovx/instance": "run-2" } } }), "me");
        assert_eq!(v.seq, 5, "the next reconnect asks from the new run's sequence");
        assert_eq!(v.instance, "run-2");
        assert_eq!(v.describe("x")["title"], "again");
    }

    #[test]
    fn a_pane_whose_host_is_gone_says_its_agent_ended() {
        let dir = std::env::temp_dir().join(format!("drovx-agent-ended-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("x.sock");
        let _ = std::fs::remove_file(&socket);
        // A dead host's socket: the file, nobody listening (Rex restarted and did not bring it back).
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let conv = Conversation::connect("test-ended", socket.clone(), || {});
        wait("the agent ended", || conv.describe()["ended"] == true);
        let d = conv.describe();
        assert!(d["status"].as_str().unwrap().contains("ended"), "{d}");
        // The pane's program comes back after all (Rex resumed it): the chat reconnects.
        let _ = std::fs::remove_file(&socket);
        let requests = fake_host(&socket);
        requests.recv_timeout(Duration::from_secs(5)).expect("it connects again");
        wait("connected", || conv.describe()["connected"] == true);
        assert_eq!(conv.describe()["ended"], false);
        conv.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_sweep_removes_dead_sockets_of_panes_that_are_gone() {
        let dir = std::env::temp_dir().join(format!("drovx-agent-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _live = std::os::unix::net::UnixListener::bind(dir.join("live.sock")).unwrap();
        for dead in ["gone", "ended"] {
            drop(std::os::unix::net::UnixListener::bind(dir.join(format!("{dead}.sock"))).unwrap());
        }
        let blocks: std::collections::HashSet<String> = ["ended".to_owned(), "terminal".to_owned()].into();
        sweep(&dir, &blocks);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["ended.sock", "live.sock"], "a live host's socket and an ended pane's stay");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn pending_set(id: &str, kind: &str, text: &str) -> Value {
        json!({ "type": "chat/pendingMessageSet", "kind": kind, "id": id, "message": { "text": text, "origin": { "kind": "user" } } })
    }

    #[test]
    fn pending_messages_show_steering_first_until_the_agent_takes_them() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        act(&mut v, 4, started("t1", "go"));
        act(&mut v, 5, pending_set("q1", "queued", "then the docs"));
        act(&mut v, 6, pending_set("s1", "steering", "use tabs"));
        let d = v.describe("x");
        let shown: Vec<(&str, &str)> = d["pending"].as_array().unwrap().iter().map(|p| (p["kind"].as_str().unwrap(), p["text"].as_str().unwrap())).collect();
        assert_eq!(shown, [("steering", "use tabs"), ("queued", "then the docs")]);
        act(&mut v, 7, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }));
        let mut next = started("t2", "use tabs");
        next["queuedMessageId"] = json!("s1");
        act(&mut v, 8, next);
        let d = v.describe("x");
        assert_eq!(d["pending"].as_array().unwrap().len(), 1, "taken: no longer pending");
        assert_eq!(d["turns"][1]["user"], "use tabs");
    }

    #[test]
    fn completions_answer_the_text_they_were_asked_for() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.completing = Some((100, "/sk".into()));
        let item = json!({ "insertText": "/skill:tdd ", "rangeStart": 0, "rangeEnd": 3, "attachment": { "type": "simple", "label": "/skill:tdd", "_meta": { "drovx/description": "Test-driven development", "drovx/source": "skill" } } });
        v.take(json!({ "jsonrpc": "2.0", "id": 100, "result": { "items": [item] } }), "me");
        let c = &v.describe("x")["completions"];
        assert_eq!(c["text"], "/sk");
        assert_eq!(c["items"][0], json!({ "insert": "/skill:tdd ", "label": "/skill:tdd", "description": "Test-driven development", "source": "skill", "start": 0, "end": 3 }));
    }

    #[test]
    fn late_file_replies_cannot_replace_a_newer_completion_or_revive_a_dismissed_one() {
        let c = Conversation::new("ssh:example:files", false);
        let (out, requests) = channel();
        *c.out.lock().unwrap() = Some(out);
        let ask = |token: &str| {
            c.complete(token);
            let req: Value = serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
            assert_eq!(req["method"], "completions");
            assert_eq!(req["params"]["text"], token);
            json!({"id": req["id"], "result": {"items": []}})
        };
        let first = ask("@");
        let second = ask("@src");
        let latest = ask("@s");
        let reply = |msg| { c.view.lock().unwrap().take(msg, "me"); };
        reply(latest);
        reply(first);
        assert_eq!(c.describe()["completions"]["text"], "@s");
        c.complete("");
        reply(second);
        assert!(c.describe()["completions"].is_null());
    }

    #[test]
    fn the_draft_is_kept_on_disk_until_the_pane_goes() {
        let id = format!("block:draft-test-{}", std::process::id());
        let first = Conversation::new(&id, true);
        first.set_draft("half a thought");
        assert_eq!(Conversation::new(&id, true).describe()["draft"], "half a thought", "a new run of drovx reads it back");
        first.set_draft("");
        assert_eq!(Conversation::new(&id, true).describe()["draft"], "");
        first.set_draft("again");
        forget(&id);
        assert_eq!(Conversation::new(&id, true).describe()["draft"], "");
    }

    #[test]
    fn steering_and_follow_ups_go_as_pending_messages_and_slash_asks_for_completions() {
        let item = json!({ "insertText": "/skill:tdd ", "rangeStart": 0, "rangeEnd": 1, "attachment": { "type": "simple", "label": "/skill:tdd", "_meta": { "drovx/description": "TDD" } } });
        let other = json!({ "insertText": "/fix-tests ", "rangeStart": 0, "rangeEnd": 1, "attachment": { "type": "simple", "label": "/fix-tests", "_meta": {} } });
        let lines = [snapshot(), action(4, started("t1", "hi"), Some("other")), json!({ "jsonrpc": "2.0", "id": 9, "result": { "items": [item, other] } })]
            .map(|l| l.to_string())
            .join("\n");
        let conv = Conversation::recorded("test-pending", &lines).unwrap();
        conv.steer("use tabs").unwrap();
        conv.follow_up("then the docs").unwrap();
        conv.complete("/sk");
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        let sent: Vec<Value> = log.iter().filter_map(|l| l.split_once("chat sends: ")).map(|(_, m)| serde_json::from_str(m).unwrap()).collect();
        drop(log);
        let kinds: Vec<&str> = sent.iter().filter(|m| m["params"]["action"]["type"] == "chat/pendingMessageSet").map(|m| m["params"]["action"]["kind"].as_str().unwrap()).collect();
        assert!(kinds.ends_with(&["steering", "queued"]), "{sent:?}");
        let asked = sent.iter().rev().find(|m| m["method"] == "completions").expect("a completions request");
        assert_eq!((asked["params"]["text"].as_str(), asked["params"]["offset"].as_i64()), (Some("/sk"), Some(3)));
        let d = conv.describe();
        let labels: Vec<&str> = d["completions"]["items"].as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["/skill:tdd"], "a recording completes from its recorded commands");
        conv.complete("not a command");
        assert!(conv.describe()["completions"].is_null());
        conv.close();
    }

    fn root_action(seq: u64, action: Value) -> Value {
        json!({ "jsonrpc": "2.0", "method": "action", "params": { "channel": "ahp-root://", "serverSeq": seq, "action": action } })
    }

    /// The agent's models as the host lists them, the current one (`sonnet`) with its levels.
    fn models_listed(seq: u64) -> Value {
        let levels = json!({ "type": "object", "properties": { "thinkingLevel": { "type": "string", "title": "Thinking level", "enum": ["off", "low", "high"] } } });
        root_action(seq, json!({ "type": "root/agentsChanged", "agents": [{ "provider": "pi", "displayName": "Pi", "description": "", "models": [
            { "id": "anthropic/sonnet", "provider": "pi", "name": "Claude Sonnet", "vendor": "anthropic", "configSchema": levels },
            { "id": "openai/mini", "provider": "pi", "name": "GPT mini", "vendor": "openai" },
        ] }] }))
    }

    fn configured(seq: u64, model: &str, level: &str) -> Value {
        action(seq, json!({ "type": "chat/configChanged", "config": { "model": model, "thinkingLevel": level } }), None)
    }

    #[test]
    fn the_model_and_thinking_level_come_from_the_chat_and_the_models_from_the_root() {
        let mut v = View::default();
        let root = json!({ "resource": "ahp-root://", "fromSeq": 1, "state": { "agents": [{ "provider": "pi", "displayName": "Pi", "description": "", "models": [] }] } });
        let init = json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "1.1.0", "serverSeq": 2, "_meta": { "drovx/chat": "ahp-chat:/x" }, "snapshots": [root] } });
        v.take(init, "me");
        v.take(snapshot(), "me");
        assert_eq!(v.describe("x")["model"], Value::Null, "none known yet");
        v.take(models_listed(4), "me");
        v.take(configured(5, "anthropic/sonnet", "high"), "me");
        let d = v.describe("x");
        assert_eq!(d["model"], json!({ "id": "anthropic/sonnet", "name": "Claude Sonnet", "provider": "anthropic" }));
        assert_eq!(d["thinking"], "high");
        assert_eq!(d["thinkingLevels"], json!(["off", "low", "high"]));
        let models = v.models();
        assert_eq!(models, json!([
            { "id": "anthropic/sonnet", "name": "Claude Sonnet", "provider": "anthropic", "current": true },
            { "id": "openai/mini", "name": "GPT mini", "provider": "openai", "current": false },
        ]));
    }

    #[test]
    fn the_composer_and_picker_select_only_the_pinned_provider_when_names_contain_slashes() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        let mut listed = models_listed(4);
        listed["params"]["action"]["agents"][0]["models"] = json!([
            { "id": "team/server/my-model", "provider": "pi", "name": "Other", "vendor": "team" },
            { "id": "team%2Fserver/my-model", "provider": "pi", "name": "Pinned", "vendor": "team/server" }
        ]);
        v.take(listed, "me");
        v.take(configured(5, "team%2Fserver/my-model", "off"), "me");
        assert_eq!(v.describe("x")["model"]["provider"], "team/server");
        assert_eq!(v.models()[0]["current"], false);
        assert_eq!(v.models()[1]["current"], true);
    }

    #[test]
    fn context_estimates_can_be_unknown_and_do_not_follow_a_conversation_switch() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        act(&mut v, 4, json!({ "type": CONTEXT, "usage": { "tokens": 8000, "contextWindow": 128000 } }));
        assert_eq!(v.describe("x")["contextTokens"], 8000);
        act(&mut v, 5, json!({ "type": CONTEXT, "usage": { "tokens": null, "contextWindow": 128000 } }));
        assert!(v.describe("x")["contextTokens"].is_null());
        assert_eq!(v.describe("x")["contextWindow"], 128000);
        act(&mut v, 6, json!({ "type": "drovx/conversationChanged", "reason": "new" }));
        assert!(v.describe("x")["contextWindow"].is_null());
    }

    #[test]
    fn the_agent_status_is_working_error_or_idle() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        assert_eq!(v.describe("x")["agentStatus"], "idle");
        act(&mut v, 4, started("t1", "go"));
        assert_eq!(v.describe("x")["agentStatus"], "working");
        act(&mut v, 5, json!({ "type": "chat/error", "turnId": "t1", "duration": 5, "part": { "kind": "error", "error": { "errorType": "agent", "message": "529" } } }));
        assert_eq!(v.describe("x")["agentStatus"], "error");
        act(&mut v, 6, started("t2", "again"));
        act(&mut v, 7, json!({ "type": "chat/turnComplete", "turnId": "t2", "duration": 5 }));
        assert_eq!(v.describe("x")["agentStatus"], "idle", "a finished turn in view is seen");
        act(&mut v, 8, json!({ "type": "drovx/agent", "state": "exited", "message": "the agent exited" }));
        assert_eq!(v.describe("x")["agentStatus"], "error");
    }

    #[test]
    fn the_model_and_thinking_level_are_set_as_config_changes_and_the_level_cycles() {
        let lines = [snapshot(), models_listed(4), configured(5, "anthropic/sonnet", "low")].map(|l| l.to_string()).join("\n");
        let conv = Conversation::recorded("test-config", &lines).unwrap();
        conv.set_model("openai/mini").unwrap();
        conv.cycle_thinking().unwrap();
        conv.set_thinking("off").unwrap();
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        let sent: Vec<Value> = log.iter().filter_map(|l| l.split_once("chat sends: ")).map(|(_, m)| serde_json::from_str::<Value>(m).unwrap()).filter(|m| m["params"]["channel"] == "ahp-chat:/x").collect();
        drop(log);
        let configs: Vec<Value> = sent.iter().filter(|m| m["params"]["action"]["type"] == "chat/configChanged").map(|m| m["params"]["action"]["config"].clone()).collect();
        assert!(configs.ends_with(&[json!({ "model": "openai/mini" }), json!({ "thinkingLevel": "high" }), json!({ "thinkingLevel": "off" })]), "{configs:?}");
        // At the last level, the cycle starts again.
        let lines = [snapshot(), models_listed(4), configured(5, "anthropic/sonnet", "high")].map(|l| l.to_string()).join("\n");
        let conv2 = Conversation::recorded("test-config-2", &lines).unwrap();
        conv2.cycle_thinking().unwrap();
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        assert!(log.iter().rev().find(|l| l.contains("chat/configChanged")).unwrap().contains(r#""thinkingLevel":"off""#));
        drop(log);
        conv.close();
        conv2.close();
    }

    #[test]
    fn a_model_without_thinking_levels_has_nothing_to_cycle() {
        let lines = [snapshot(), models_listed(4), configured(5, "openai/mini", "off")].map(|l| l.to_string()).join("\n");
        let conv = Conversation::recorded("test-no-levels", &lines).unwrap();
        assert!(conv.cycle_thinking().unwrap_err().contains("GPT mini"));
        conv.close();
    }

    #[test]
    fn a_changed_conversation_replaces_the_turns_and_compactions_show() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        act(&mut v, 4, started("t1", "go"));
        act(&mut v, 5, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }));
        let running = json!([{ "id": "c1", "turns": 1, "state": "running" }]);
        act(&mut v, 6, json!({ "type": "drovx/compactions", "compactions": running }));
        assert_eq!(v.describe("x")["compactions"], running);
        act(&mut v, 7, json!({ "type": "drovx/conversationChanged", "reason": "new" }));
        let d = v.describe("x");
        assert_eq!(d["turns"], json!([]), "the new conversation's turns only");
        assert_eq!(d["compactions"], json!([]));
    }

    #[test]
    fn the_folders_conversations_are_listed_as_the_host_answers() {
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.listing = Some(101);
        assert_eq!(v.describe("x")["conversations"]["loading"], true);
        let item = json!({ "provider": "pi", "title": "Crate rename", "status": 1, "resource": "file:///s/a.jsonl", "createdAt": "2026-12-05T09:00:00Z",
            "modifiedAt": "2026-12-05T09:01:00Z", "_meta": { "drovx/conversation": "abc", "drovx/messages": 2, "drovx/current": true, "drovx/skill": "implement", "drovx/prompt": "rename the crate" } });
        v.take(json!({ "jsonrpc": "2.0", "id": 101, "result": { "items": [item] } }), "me");
        let c = &v.describe("x")["conversations"];
        assert_eq!(c["loading"], false);
        assert_eq!(c["items"][0], json!({ "id": "abc", "title": "Crate rename", "modifiedAt": 1_796_461_260_000i64, "messages": 2, "current": true, "skill": "implement", "prompt": "rename the crate" }));
    }

    #[test]
    fn conversation_actions_go_as_drovx_actions_and_wait_while_the_agent_works() {
        let lines = [snapshot(), action(4, started("t1", "hi"), Some("other")), action(5, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }), None)]
            .map(|l| l.to_string())
            .join("\n");
        // Other tests record actions into the same log concurrently. Give this chat its own channel.
        let conv = Conversation::recorded("test-converse", &lines.replace("ahp-chat:/x", "ahp-chat:/converse")).unwrap();
        conv.new_conversation().unwrap();
        conv.resume("abc").unwrap();
        conv.fork("t1").unwrap();
        conv.compact("  keep the API notes ").unwrap();
        conv.compact("").unwrap();
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        let sent: Vec<Value> = log.iter().filter_map(|l| l.split_once("chat sends: ")).map(|(_, m)| serde_json::from_str::<Value>(m).unwrap())
            .filter(|m| m["params"]["channel"] == "ahp-chat:/converse").map(|m| m["params"]["action"].clone()).collect();
        drop(log);
        assert_eq!(sent, [
            json!({ "type": "drovx/newConversation" }),
            json!({ "type": "drovx/resumeConversation", "conversation": "abc" }),
            json!({ "type": "drovx/forkConversation", "turnId": "t1" }),
            json!({ "type": "drovx/compactConversation", "instructions": "keep the API notes" }),
            json!({ "type": "drovx/compactConversation" }),
        ]);
        conv.close();
        let working = [snapshot(), action(4, started("t1", "hi"), Some("other"))].map(|l| l.to_string()).join("\n");
        let conv = Conversation::recorded("test-converse-working", &working).unwrap();
        assert_eq!(conv.new_conversation().unwrap_err(), WORKING);
        assert_eq!(conv.compact("").unwrap_err(), WORKING);
        conv.close();
    }

    #[test]
    fn the_tree_lists_leos_messages_and_going_back_waits_for_the_host() {
        let row = json!({ "entryId": "u1", "text": "go", "depth": 0, "onPath": true, "here": true, "label": null, "at": 1 });
        let lines = [snapshot(), json!({ "jsonrpc": "2.0", "id": 9, "result": { "items": [row] } })].map(|l| l.to_string()).join("\n");
        let conv = Conversation::recorded("test-tree", &lines).unwrap();
        assert!(conv.describe()["tree"].is_null(), "not asked for yet");
        conv.list_tree();
        assert_eq!(conv.describe()["tree"]["items"], json!([row]));
        conv.go_to("u1", true, " keep the plan ").unwrap();
        assert_eq!(conv.describe()["moving"], json!({ "summarizing": true }));
        assert!(conv.new_conversation().unwrap_err().contains("going back"), "one change at a time");
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        let sent: Vec<Value> = log.iter().filter_map(|l| l.split_once("chat sends: ")).map(|(_, m)| serde_json::from_str::<Value>(m).unwrap()).collect();
        drop(log);
        assert!(sent.iter().any(|m| m["method"] == "drovx/conversationTree"), "{sent:?}");
        let jump = sent.iter().rev().find(|m| m["params"]["action"]["type"] == "drovx/treeConversation").unwrap();
        assert_eq!(jump["params"]["action"], json!({ "type": "drovx/treeConversation", "entryId": "u1", "summarize": true, "instructions": "keep the plan" }));
        conv.close();

        // The host's answer (published or refused) ends the wait; a changed conversation's tree goes.
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.tree = Some(vec![row.clone()]);
        v.moving = Some(false);
        let mut refused = action(4, json!({ "type": "drovx/treeConversation", "entryId": "u1" }), Some("me"));
        refused["params"]["rejectionReason"] = json!("No model available for summarization");
        v.take(refused, "me");
        let d = v.describe("x");
        assert_eq!((d["moving"].clone(), d["notice"].clone()), (Value::Null, json!("No model available for summarization")));
        act(&mut v, 5, json!({ "type": "drovx/conversationChanged", "reason": "tree", "text": "go" }));
        assert!(v.describe("x")["tree"].is_null(), "listed again when asked");
    }

    #[test]
    fn reload_waits_for_the_host_and_says_how_it_went() {
        let conv = Conversation::recorded("test-reload", &snapshot().to_string().replace("ahp-chat:/x", "ahp-chat:/reload")).unwrap();
        conv.reload().unwrap();
        assert_eq!(conv.describe()["reload"], "running");
        assert_eq!(conv.reload().unwrap_err(), RELOADING, "one at a time");
        assert!(conv.compact("").unwrap_err().contains("reloading"));
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        let sent: Vec<Value> = log.iter().filter_map(|l| l.split_once("chat sends: ")).map(|(_, m)| serde_json::from_str::<Value>(m).unwrap())
            .filter(|m| m["params"]["channel"] == "ahp-chat:/reload").map(|m| m["params"]["action"].clone()).collect();
        drop(log);
        assert_eq!(sent, [json!({ "type": "drovx/reloadAgent" })]);
        conv.close();
        let working = [snapshot(), action(4, started("t1", "hi"), Some("other"))].map(|l| l.to_string()).join("\n");
        let conv = Conversation::recorded("test-reload-working", &working).unwrap();
        assert_eq!(conv.reload().unwrap_err(), WORKING);
        assert!(conv.describe()["reload"].is_null());
        conv.close();

        // Published: done (and the completions asked again) until the chat sends something else.
        let mut v = View::default();
        v.take(snapshot(), "me");
        v.reload = Some(false);
        v.completions = Some(("/sk".into(), vec![]));
        v.take(action(4, json!({ "type": RELOAD }), Some("me")), "me");
        let d = v.describe("x");
        assert_eq!((d["reload"].clone(), d["completions"].clone()), (json!("done"), Value::Null));
        v.take(action(5, started("t2", "next"), Some("me")), "me");
        assert!(v.describe("x")["reload"].is_null());

        // Refused: why, the host's own words, or what to do when the host is too old to reload.
        for (why, notice) in [("The agent could not reload: boom", "The agent could not reload: boom"), (OLD_HOST, OLD_HOST_RELOAD)] {
            v.reload = Some(false);
            let mut refused = action(6, json!({ "type": RELOAD }), Some("me"));
            refused["params"]["rejectionReason"] = json!(why);
            v.take(refused, "me");
            let d = v.describe("x");
            assert_eq!((d["reload"].clone(), d["notice"].clone()), (Value::Null, json!(notice)));
        }
    }

    #[test]
    fn a_recording_plays_to_its_last_state_and_logs_what_the_chat_sends() {
        let lines = [snapshot(), action(4, started("t1", "hi"), Some("other")), action(5, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 }), None)]
            .map(|l| l.to_string())
            .join("\n");
        let conv = Conversation::recorded("test-recording", &lines).unwrap();
        assert_eq!(conv.describe()["turns"][0]["user"], "hi");
        conv.send("next question").unwrap();
        let log = crate::shard::CHECK_LOG.lock().unwrap();
        let sent = log.iter().find(|l| l.contains("next question")).expect("logged");
        assert!(sent.contains("chat/turnStarted") && sent.contains("ahp-chat:/x"), "{sent}");
        drop(log);
        assert!(conv.send("again").is_err(), "one prompt at a time");
        conv.close();
    }
}
