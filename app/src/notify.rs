//! Agent notifications follow live Rex reports per pane, not the tab's roll-up. Only the
//! worker talks to the desktop. A click follows the same conversation, never a tab index.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use futures_util::StreamExt;
use rex_client::connection::activity::{BlockedKind, ProgramState, StatusRecord};
use rune::AppHandle;
use tokio::sync::mpsc;
use zbus::{Connection, Proxy};

use crate::{State, agent::Conversation};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Preferences {
    needs: bool,
    error: bool,
    done: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { needs: true, error: true, done: true }
    }
}

impl Preferences {
    // A typo in one switch must never undo another switch's opt-out.
    pub fn read(value: &serde_json::Value) -> Self {
        let defaults = Self::default();
        Self {
            needs: value["needs"].as_bool().unwrap_or(defaults.needs),
            error: value["error"].as_bool().unwrap_or(defaults.error),
            done: value["done"].as_bool().unwrap_or(defaults.done),
        }
    }
}

#[derive(Default)]
pub struct Reported {
    last: Option<(u64, ProgramState, u64)>,
    // History revision and active AHP turn during the preceding Rex Working/Blocked state.
    turn: Option<(u64, String)>,
    // One open AHP request can match several Rex reports, including across a reconnect.
    question: Option<(u64, String, String)>,
}

enum Body {
    Text(String),
    Completed(u64, String),
}

pub type Desktop = mpsc::Sender<Note>;

pub struct Note {
    pane: Weak<Conversation>,
    summary: String,
    body: Body,
}

pub fn poll(s: &mut State, shown: &HashSet<String>) {
    let Some(desktop) = &s.notifications else { return };
    let prefs = &s.settings.notifications;
    let covered = s.rex.dialog.is_none() && crate::focused_chat(s).is_some_and(|c| c.fullscreen());
    for (id, p) in &mut s.agents {
        let client = if p.target == s.rex.target() { &s.rex } else { &s.background[&p.target] };
        let m = &client.model;
        let record = m.activity.get(&p.block).and_then(|records| records.values().max_by_key(|r| r.state));
        // A status read can precede its live confirmation by a frame.
        let Some(r) = record.filter(|r| r.live) else {
            p.reported.last = None;
            p.reported.turn = None;
            continue;
        };
        let stamp = (m.activity_epoch, r.state, r.transition);
        let previous = p.reported.last;
        if matches!(r.state, ProgramState::Working | ProgramState::Blocked) && (previous != Some(stamp) || p.reported.turn.is_none()) {
            p.reported.turn = p.conversation.working_turn();
        }
        if previous == Some(stamp) {
            continue;
        }
        let enabled = match r.state {
            ProgramState::Blocked => prefs.needs,
            ProgramState::Error => prefs.error,
            ProgramState::Done => prefs.done,
            _ => false,
        };
        // Consume visible or disabled transitions. Defer unseen news until the host and
        // workspace are ready, even when the next poll only changes the layout.
        let workspace = if !enabled || (s.rex.window_focused && !covered && shown.contains(id)) {
            p.reported.last = Some(stamp);
            None
        } else {
            if !m.connected {
                continue;
            }
            let Some(session) = client.session_of(&p.block) else { continue };
            let Some(workspace) = m.sessions.iter().find(|w| w.session_id == session) else { continue };
            Some(workspace)
        };
        if r.state == ProgramState::Blocked && r.kind == Some(BlockedKind::Question) {
            let Some(key) = p.conversation.live_question(r.msg.as_deref().unwrap_or_default()) else { continue };
            if p.reported.question.as_ref() == Some(&key) {
                continue;
            }
            p.reported.question = Some(key);
        }
        let Some(workspace) = workspace else { continue };
        p.reported.last = Some(stamp);
        let (kind, body) = match r.state {
            ProgramState::Blocked => ("Needs you", Body::Text(question(r).to_owned())),
            ProgramState::Error => ("Error", Body::Text(failure(r.msg.as_deref().unwrap_or_default()).to_owned())),
            ProgramState::Done => {
                // Do not borrow counts from a previous turn when a whole turn fit between polls.
                let adjacent = matches!(previous, Some((epoch, ProgramState::Working | ProgramState::Blocked, n))
                    if epoch == m.activity_epoch && n.wrapping_add(1) == r.transition);
                let body = match p.reported.turn.take() {
                    Some((revision, id)) if adjacent => Body::Completed(revision, id),
                    _ => Body::Text(REPLIED.into()),
                };
                ("Done", body)
            }
            _ => continue,
        };
        let name: String = workspace.label.chars().filter(|c| !c.is_control()).take(80).collect();
        let _ = desktop.try_send(Note { pane: Arc::downgrade(&p.conversation), summary: format!("{kind} · {name}"), body });
    }
}

// The host reports the question title only. Don't forward markup, paths, links, credentials
// or opaque identifiers. The full question and its choices belong inside the chat.
fn question(r: &StatusRecord) -> &str {
    match r.kind {
        Some(BlockedKind::Auth) => return "The agent needs you to sign in.",
        Some(BlockedKind::Permission) => return "The agent is asking for permission.",
        _ => {}
    }
    let text = r.msg.as_deref().unwrap_or_default().trim();
    let lower = text.to_lowercase();
    if text.is_empty()
        || text.chars().count() > 120
        || !text.chars().all(|c| c.is_alphabetic() || " ,.'?!-’".contains(c))
        || text.split_whitespace().any(|w| w.len() > 24)
        || ["password", "secret", "token", "key", "bearer", "passphrase", "credential", "code", "auth"]
            .iter()
            .any(|word| lower.contains(word))
    {
        return "The agent has a question for you.";
    }
    text
}

// Never put raw diagnostics (which may contain keys or command output) on the lock screen.
fn failure(message: &str) -> &'static str {
    let why = message.to_lowercase();
    if why.contains("auth") || why.contains("api key") || why.contains("401") {
        "The agent couldn't sign in."
    } else if why.contains("rate limit") || why.contains("429") {
        "The agent reached a rate limit."
    } else if why.contains("timed out") || why.contains("timeout") {
        "The agent's request timed out."
    } else if why.contains("exited") || why.contains("start") {
        "The agent stopped running."
    } else {
        "The agent couldn't finish its turn."
    }
}

const REPLIED: &str = "The agent finished its reply.";

pub fn install(handle: AppHandle<State>) {
    let (tx, rx) = mpsc::channel(64);
    handle.update(move |s, _| s.notifications = Some(tx));
    let _ = std::thread::Builder::new().name("notifications".into()).spawn(move || {
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
            rt.block_on(run(rx, handle));
        }
    });
}

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

struct Bus {
    proxy: Proxy<'static>,
    signals: zbus::proxy::SignalStream<'static>,
    // IDs belong to one notification daemon. Never reuse them across a daemon restart.
    active: HashMap<u32, (Weak<Conversation>, String)>,
}

async fn send(bus: &mut Option<Bus>, note: Note) -> zbus::Result<()> {
    let Some(chat) = note.pane.upgrade() else { return Ok(()) };
    let body = match note.body {
        Body::Text(text) => text,
        Body::Completed(revision, id) => chat.completed_work((revision, id)).unwrap_or_else(|| REPLIED.into()),
    };
    let conn = match bus {
        Some(b) => b.proxy.connection().clone(),
        None => Connection::session().await?,
    };
    // This also starts an installed, activatable daemon. Pin calls and signals to its unique name.
    let info = conn.call_method(Some(SERVICE), PATH, Some(SERVICE), "GetServerInformation", &()).await?;
    let Some(owner) = info.header().sender().map(|o| o.to_owned()) else { return Ok(()) };
    if bus.as_ref().is_none_or(|b| b.proxy.destination().as_str() != owner.as_str()) {
        let proxy = Proxy::new_owned(conn, owner, PATH, SERVICE).await?;
        let signals = proxy.receive_all_signals().await?;
        *bus = Some(Bus { proxy, signals, active: HashMap::new() });
    }
    let b = bus.as_mut().unwrap();
    b.active.retain(|_, (pane, _)| pane.strong_count() != 0);
    let replaces = b.active.iter().find(|(_, (p, _))| p.ptr_eq(&note.pane)).map_or(0, |(&id, _)| id);
    let hints = HashMap::from([("desktop-entry", zbus::zvariant::Value::from("drovx"))]);
    let args = ("drovx", replaces, "drovx", note.summary, body, ["default", "Show pane"].as_slice(), hints, -1i32);
    let id: u32 = b.proxy.call("Notify", &args).await?;
    b.active.remove(&replaces);
    b.active.insert(id, (note.pane, String::new()));
    Ok(())
}

fn open(handle: &AppHandle<State>, pane: Weak<Conversation>, token: String) {
    let window = handle.clone();
    handle.update(move |s, tx| {
        let Some(chat) = pane.upgrade() else { return };
        let Some(p) = s.agents.get(&chat.id).filter(|p| Arc::ptr_eq(&chat, &p.conversation)) else { return };
        let client = if p.target == s.rex.target() { &s.rex } else { &s.background[&p.target] };
        if !client.model.connected {
            return;
        }
        let Some(session) = client.session_of(&p.block) else { return };
        let (target, block) = (p.target.clone(), p.block.clone());
        if s.activate(&target) {
            chat.exit_fullscreen();
            s.rex.show_agent(session, block);
            tx.clear_text_selection();
            tx.focus_when_shown(crate::agent::composer_key(&chat.id), false);
            window.activate(token);
        }
    });
}

async fn run(mut notes: mpsc::Receiver<Note>, handle: AppHandle<State>) {
    let mut bus: Option<Bus> = None;
    loop {
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else { return };
                if tokio::time::timeout(Duration::from_secs(3), send(&mut bus, note)).await.is_err() {
                    bus = None;
                }
            }
            signal = async {
                match &mut bus {
                    Some(b) => b.signals.next().await,
                    None => std::future::pending().await,
                }
            } => {
                let Some(signal) = signal else { bus = None; continue };
                let active = &mut bus.as_mut().unwrap().active;
                match signal.header().member().map(|m| m.as_str()) {
                    Some("NotificationClosed") => {
                        if let Ok((id, _)) = signal.body().deserialize::<(u32, u32)>() {
                            active.remove(&id);
                        }
                    }
                    Some("ActivationToken") => {
                        if let Ok((id, token)) = signal.body().deserialize::<(u32, String)>() && let Some(entry) = active.get_mut(&id) {
                            entry.1 = token;
                        }
                    }
                    Some("ActionInvoked") => {
                        if let Ok((id, "default")) = signal.body().deserialize::<(u32, &str)>()
                            && let Some((pane, token)) = active.remove(&id) {
                            open(&handle, pane, token);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}
