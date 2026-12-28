//! The conversation as AHP serves it: the root and chat channels' state, the server sequence, a
//! replay buffer for `reconnect`, and the connected clients. Every change goes through
//! [`Hub::emit`], which runs the shared `ahp` reducer on the state the host serves, numbers the
//! action and sends it to the clients subscribed to its channel; so a snapshot plus the actions
//! after it always equals the live state. Each change of the chat also tells Rex the agent's
//! status (`term.rs`).
//!
//! drovx's own additions travel as namespaced actions other AHP clients ignore (their reducers
//! treat unknown actions as no-ops): `drovx/agent` says whether the agent runs (also kept in the
//! chat's `_meta`, so snapshots carry it); `drovx/conversation` names the conversation the pane
//! is on, once saved, and its folder (`_meta["drovx/conversation"]`); `drovx/compactions` lists the conversation's
//! compactions (`_meta["drovx/compactions"]`, `pi.rs`); `drovx/conversationChanged` says the chat
//! now shows another conversation (new, resumed or forked, or the same one after a jump in its tree): its turns, pending messages and
//! compactions and delegated runs go, and the new conversation's turns follow. `drovx/subagent`
//! updates one run and appends new messages (`_meta["drovx/subagents"]`). A finished tool call's `_meta` may
//! carry `drovx/diff` (an edit's unified patch) and `drovx/durationMs` (`steps.rs`).

use std::collections::{HashSet, VecDeque};
use std::sync::mpsc::Sender;

use ahp_types::actions::{ActionEnvelope, ActionOrigin, StateAction};
use ahp_types::state::{ChatState, RootState, Snapshot, SnapshotState};
use serde_json::{Value, json};

/// How many actions the host keeps for clients that reconnect, by default; a client further behind
/// gets fresh snapshots instead.
pub const REPLAY: usize = 20_000;

/// The `_meta` key (on the chat) and the action type of drovx's agent report.
pub const AGENT_META: &str = "drovx/agent";

/// The `_meta` key (on the chat) and the action type of the conversation's compactions.
pub const COMPACTIONS: &str = "drovx/compactions";

/// Latest context estimate (tokens and window), also carried in snapshots.
pub const CONTEXT: &str = "drovx/contextUsage";

/// The `_meta` key (on the chat) and the action type of the conversation the pane is on: its ID
/// once the agent saved it (null before), and the pane's folder. drovx keeps them to start the
/// agent pane again if its host is gone.
pub const CONVERSATION: &str = "drovx/conversation";

/// The action type that says the chat shows another conversation.
pub const CONVERSATION_CHANGED: &str = "drovx/conversationChanged";

/// Applies drovx's own chat actions (`raw`), which AHP's reducer leaves alone. drovx's client
/// applies them the same way (`app/src/agent.rs`).
pub fn apply_drovx(chat: &mut ChatState, raw: &Value) {
    match raw["type"].as_str().unwrap_or("") {
        AGENT_META => {
            let meta = chat.meta.get_or_insert_with(Default::default);
            let mut agent = json!({ "state": raw["state"], "message": raw["message"] });
            if let Some(login) = raw.get("login") {
                agent["login"] = login.clone();
            }
            meta.insert(AGENT_META.into(), agent);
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
        CONVERSATION_CHANGED => {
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

pub struct Client {
    pub id: u64,
    pub client_id: String,
    pub subscriptions: HashSet<String>,
    /// It answers the agent's questions (it said `_meta["drovx/asks"]`; drovx before it did not).
    pub asks: bool,
    /// Lines to write to the client, in order (a writer thread drains it).
    pub out: Sender<String>,
}

pub struct Hub {
    pub chat_uri: String,
    pub root: RootState,
    pub chat: ChatState,
    seq: u64,
    /// Sequence of the last switch, scoped to this host instance. New/Fork keep the
    /// parent's resumable ID until the first save; it cannot identify their history.
    generation: u64,
    unbound: bool,
    buffer: VecDeque<ActionEnvelope>,
    replay_cap: usize,
    pub clients: Vec<Client>,
    next_client: u64,
    /// The turns a resumed conversation had when the host loaded it (its status counts only the
    /// turns after them).
    pub loaded: usize,
    /// This run of the host, for clients that reconnect: another run's server sequence means
    /// nothing here, so they get a fresh snapshot (`_meta["drovx/instance"]`).
    pub instance: String,
}

pub fn now() -> String {
    jiff::Timestamp::now().to_string()
}

impl Hub {
    pub fn new(chat_uri: &str, title: &str, replay_cap: usize) -> Hub {
        let root: RootState = serde_json::from_value(json!({
            "agents": [{ "provider": "pi", "displayName": "Pi", "description": "Pi, run headless (pi --mode rpc)", "models": [] }]
        }))
        .expect("root state");
        let chat: ChatState = serde_json::from_value(json!({
            "resource": chat_uri, "title": title, "status": 1, "modifiedAt": now(), "turns": [],
            "_meta": { AGENT_META: { "state": "starting" } },
        }))
        .expect("chat state");
        let instance = format!("{}-{}", std::process::id(), jiff::Timestamp::now().as_nanosecond());
        Hub { chat_uri: chat_uri.to_owned(), root, chat, seq: 0, generation: 0, unbound: false, buffer: VecDeque::new(), replay_cap, clients: Vec::new(), next_client: 1, loaded: 0, instance }
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Applies `action` to the chat (on the chat channel), numbers it and sends it to the
    /// subscribers of `channel`. Returns its server sequence.
    pub fn emit(&mut self, channel: &str, action: StateAction, origin: Option<ActionOrigin>) -> u64 {
        if channel == self.chat_uri {
            let _ = ahp::reducers::apply_action_to_chat(&mut self.chat, &action);
            if let StateAction::Unknown(raw) = &action {
                if raw["type"] == CONVERSATION_CHANGED {
                    let saved = self.chat.meta.as_ref().and_then(|m| m.get(CONVERSATION)).is_some_and(|c| c["id"].is_string());
                    if raw["reason"] != "restart" || self.unbound || !saved {
                        self.generation = self.seq + 1;
                    }
                    if raw["reason"] != "tree" {
                        self.unbound = matches!(raw["reason"].as_str(), Some("new" | "fork"));
                    }
                } else if raw["type"] == CONVERSATION {
                    self.unbound = false;
                }
                apply_drovx(&mut self.chat, raw);
            }
            self.report_status();
        } else if channel == ahp_types::ROOT_RESOURCE_URI {
            let _ = ahp::reducers::apply_action_to_root(&mut self.root, &action);
        }
        self.publish(ActionEnvelope { channel: channel.to_owned(), action, server_seq: 0, origin, rejection_reason: None })
    }

    /// Echoes a client's action unapplied, saying why it was refused.
    pub fn reject(&mut self, channel: &str, action: StateAction, origin: Option<ActionOrigin>, reason: &str) -> u64 {
        self.publish(ActionEnvelope { channel: channel.to_owned(), action, server_seq: 0, origin, rejection_reason: Some(reason.to_owned()) })
    }

    fn publish(&mut self, mut envelope: ActionEnvelope) -> u64 {
        self.seq += 1;
        envelope.server_seq = self.seq;
        let line = notification("action", serde_json::to_value(&envelope).unwrap_or(Value::Null));
        self.clients.retain(|c| !c.subscriptions.contains(&envelope.channel) || c.out.send(line.clone()).is_ok());
        self.buffer.push_back(envelope);
        while self.buffer.len() > self.replay_cap {
            self.buffer.pop_front();
        }
        self.seq
    }

    /// Tells Rex the agent's status (OSC 7501), when it changed.
    pub fn report_status(&self) {
        let agent = self.chat.meta.as_ref().and_then(|m| m.get(AGENT_META)).cloned().unwrap_or_default();
        let agent = (agent["state"].as_str().unwrap_or("starting"), agent["message"].as_str().unwrap_or(""));
        crate::term::status(crate::term::Status::of(&self.chat, agent, self.loaded, self.login().is_some()));
    }

    pub fn login(&self) -> Option<&Value> {
        self.chat.meta.as_ref()?.get(AGENT_META)?.get("login")
    }

    fn offer(&self, provider: Option<&str>) -> Value {
        json!({ "id": format!("{}-{}", self.instance, self.seq + 1), "provider": provider })
    }

    pub fn require_login(&mut self, provider: Option<&str>) {
        self.report_agent("running", crate::login::REQUIRED, Some(self.offer(provider)));
    }

    /// Preserve an in-flight helper's offer and the lifecycle that older clients understand.
    pub fn exited_login(&mut self, provider: Option<&str>) {
        let login = self.login().cloned().unwrap_or_else(|| self.offer(provider));
        self.report_agent("exited", crate::login::REQUIRED, Some(login));
    }

    pub fn login_refresh_failed(&mut self) {
        if let Some(login) = self.login() {
            let message = "Pi couldn't load the login. Check the provider and try again.";
            self.report_agent("running", message, Some(login.clone()));
        }
    }

    pub fn clear_login(&mut self) {
        if self.login().is_some() {
            self.loaded = self.chat.turns.len();
            self.agent("running", "");
        }
    }

    /// The agent's state for drovx (`starting`, `running`, `exited`, `failed`) and a message.
    pub fn agent(&mut self, state: &str, message: &str) {
        self.report_agent(state, message, None);
    }

    fn report_agent(&mut self, state: &str, message: &str, login: Option<Value>) {
        let mut action = json!({ "type": AGENT_META, "state": state, "message": message });
        if let Some(login) = login {
            action["login"] = login;
        }
        self.emit(&self.chat_uri.clone(), StateAction::Unknown(action), None);
    }

    /// The conversation the pane is on (`id`, once saved) and its folder.
    pub fn conversation(&mut self, id: Option<&str>, cwd: &std::path::Path) {
        let chat = self.chat_uri.clone();
        let action = StateAction::Unknown(json!({ "type": CONVERSATION, "id": id, "cwd": cwd.display().to_string() }));
        self.emit(&chat, action, None);
    }

    pub fn snapshot(&self, resource: &str) -> Option<Snapshot> {
        let state = if resource == self.chat_uri {
            let mut chat = self.chat.clone();
            chat.meta.get_or_insert_with(Default::default).insert("drovx/history".into(), json!({
                "generation": self.generation, "unbound": self.unbound
            }));
            SnapshotState::Chat(Box::new(chat))
        } else if resource == ahp_types::ROOT_RESOURCE_URI {
            SnapshotState::Root(Box::new(self.root.clone()))
        } else {
            return None;
        };
        Some(Snapshot { resource: resource.to_owned(), state, from_seq: self.seq as i64 })
    }

    /// The actions after `last_seen` on `channels`, or `None` when the buffer no longer reaches
    /// back that far.
    pub fn replay(&self, last_seen: u64, channels: &HashSet<String>) -> Option<Vec<ActionEnvelope>> {
        let oldest = self.buffer.front().map_or(self.seq + 1, |e| e.server_seq);
        if last_seen + 1 < oldest || last_seen > self.seq {
            return None;
        }
        Some(self.buffer.iter().filter(|e| e.server_seq > last_seen && channels.contains(&e.channel)).cloned().collect())
    }

    pub fn add_client(&mut self, client_id: String, subscriptions: HashSet<String>, asks: bool, out: Sender<String>) -> u64 {
        let id = self.next_client;
        self.next_client += 1;
        self.clients.retain(|c| c.client_id != client_id);
        self.clients.push(Client { id, client_id, subscriptions, asks, out });
        id
    }

    pub fn client(&mut self, id: u64) -> Option<&mut Client> {
        self.clients.iter_mut().find(|c| c.id == id)
    }

    /// Whether the agent's questions can be put to Leo: a client here answers them, or none is
    /// connected (he will come back to them). Only clients that cannot answer: they cannot.
    pub fn can_ask(&self) -> bool {
        self.clients.is_empty() || self.clients.iter().any(|c| c.asks)
    }

    pub fn drop_client(&mut self, id: u64) {
        self.clients.retain(|c| c.id != id);
    }
}

/// A JSON-RPC notification, as one line.
pub fn notification(method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string()
}

/// A JSON-RPC result, as one line.
pub fn result(id: &Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

/// A JSON-RPC error, as one line.
pub fn error(id: &Value, code: i64, message: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }).to_string()
}
