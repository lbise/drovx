//! drovx's keymap: every shortcut is a named [`Action`] with default keys, which the `keys`
//! section of `settings.json` rebinds:
//!
//! ```json
//! "keys": { "leader": "ctrl+b", "pane.split_right": "leader+%", "tab.next": ["leader+n", "ctrl+tab"], "pane.zoom": null }
//! ```
//!
//! A chord is spelled as Rex spells it (`rex_client::keymap::Chord`: `ctrl+shift+t`, `alt+[KeyT]`);
//! a list gives an action several keys, `null` or `[]` takes its keys away, and an action left out
//! keeps its defaults.
//!
//! The **leader** (`"leader"`, Ctrl+Space by default) starts a key sequence, as tmux's prefix:
//! `leader+x` is the leader, then X. Most window actions are on the leader by default. The window
//! takes the key after the leader whatever has focus (`main.rs`'s key capture); the leader twice
//! sends the leader itself to the pane, Escape cancels, and a key with no action does nothing.
//! The leader's own key, and the chat's (the composer's), cannot use the leader.
//! What cannot be used (an unknown action, a chord that does not parse, two
//! actions on one chord) is a [`Problem`]: logged, shown in the Settings tab, never fatal, and
//! never a key silently lost. An override that does not read leaves the action its defaults; of
//! two actions on one chord, a rebound one beats a default one, else the one listed first in
//! [`ACTIONS`] wins, and the other keeps its other keys.
//!
//! Keys no action takes go on to the focused pane. The chat's actions (`chat.*`) are the
//! composer's: it handles them while it has focus (`@drovx/chat`'s `keys()`), and the window never
//! takes them; a chord they share with a window action is a conflict all the same, since the
//! composer would hide it.

use std::sync::Mutex;

use rex_client::keymap::{Chord, Key as ChordKey, Modifiers};
use rex_client::layout::Side;
use rune::{Key, KeyEvent, PhysicalKeyCode as Code};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Not an action: the key that starts a leader sequence.
    Leader,
    Settings,
    Usage,
    Shard(ShardAction),
    NewWorkspace,
    RenameWorkspace,
    CloseWorkspace,
    NextWorkspace,
    PreviousWorkspace,
    GoWorkspace(u8),
    NewTab,
    RenameTab,
    CloseTab,
    MoveTabLeft,
    MoveTabRight,
    NextTab,
    PreviousTab,
    /// Shows the workspace's tab N (1 to 9), as the top bar numbers them.
    GoTab(u8),
    SplitRight,
    SplitDown,
    NewAgent,
    SplitAgentRight,
    SplitAgentDown,
    ClosePane,
    RenamePane,
    ResizePane(Side),
    MovePane(Side),
    Zoom,
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    Copy,
    Paste,
    PageUp,
    PageDown,
    ChatSend,
    ChatFollowUp,
    ChatStop,
    ChatRecall,
    ChatModel,
    ChatCycleModel,
    ChatThinking,
    ChatConversations,
    ChatSubagents,
    ChatPrevious,
    ChatNext,
    ChatLatest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShardAction { Pick, Pin, ToTab, Toggle, Switch, Close }

/// An action as the keymap knows it: its name in `settings.json`, what it does, where the
/// Settings tab lists it, and its default keys.
pub struct Spec {
    pub action: Action,
    pub name: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub defaults: &'static [&'static str],
}

const APP: &str = "App";
const TABS: &str = "Workspaces and tabs";
const PANES: &str = "Panes";
const CHAT: &str = "Chat";

/// Every action, in the order the Settings tab lists them (which also breaks ties between two
/// default bindings on one chord). Window management is on the leader (tmux's and Herdr's keys);
/// the clipboard, scrolling, the settings and the chat keep direct chords.
pub const ACTIONS: &[Spec] = &[
    Spec { action: Action::Leader, name: "leader", label: "Leader: press it, then a key", group: APP, defaults: &["ctrl+space"] },
    Spec { action: Action::Settings, name: "app.settings", label: "Open or close the settings", group: APP, defaults: &["ctrl+,"] },
    Spec { action: Action::Usage, name: "app.usage", label: "Open or close usage", group: APP, defaults: &["leader+u"] },
    Spec { action: Action::Shard(ShardAction::Pick), name: "shard.pick", label: "Open shard picker", group: APP, defaults: &["leader+o"] },
    Spec { action: Action::Shard(ShardAction::Pin), name: "shard.pin", label: "Pin shard to sidebar", group: APP, defaults: &["leader+i"] },
    Spec { action: Action::Shard(ShardAction::ToTab), name: "shard.move_to_tab", label: "Move pin to a tab", group: APP, defaults: &["leader+t"] },
    Spec { action: Action::Shard(ShardAction::Toggle), name: "shard.sidebar", label: "Toggle shard sidebar", group: APP, defaults: &["leader+b"] },
    Spec { action: Action::Shard(ShardAction::Switch), name: "shard.switch", label: "Switch pinned shard", group: APP, defaults: &["leader+w"] },
    Spec { action: Action::Shard(ShardAction::Close), name: "shard.close", label: "Close shard", group: APP, defaults: &["leader+shift+x"] },
    Spec { action: Action::NewWorkspace, name: "workspace.new", label: "New workspace", group: TABS, defaults: &["leader+shift+n"] },
    Spec { action: Action::RenameWorkspace, name: "workspace.rename", label: "Rename workspace", group: TABS, defaults: &["leader+r"] },
    Spec { action: Action::CloseWorkspace, name: "workspace.close", label: "Close workspace", group: TABS, defaults: &["leader+shift+delete"] },
    Spec { action: Action::NextWorkspace, name: "workspace.next", label: "Next workspace", group: TABS, defaults: &["leader+pagedown"] },
    Spec { action: Action::PreviousWorkspace, name: "workspace.previous", label: "Previous workspace", group: TABS, defaults: &["leader+pageup"] },
    Spec { action: Action::GoWorkspace(1), name: "workspace.go_1", label: "Go to workspace 1", group: TABS, defaults: &["leader+1"] },
    Spec { action: Action::GoWorkspace(2), name: "workspace.go_2", label: "Go to workspace 2", group: TABS, defaults: &["leader+2"] },
    Spec { action: Action::GoWorkspace(3), name: "workspace.go_3", label: "Go to workspace 3", group: TABS, defaults: &["leader+3"] },
    Spec { action: Action::GoWorkspace(4), name: "workspace.go_4", label: "Go to workspace 4", group: TABS, defaults: &["leader+4"] },
    Spec { action: Action::GoWorkspace(5), name: "workspace.go_5", label: "Go to workspace 5", group: TABS, defaults: &["leader+5"] },
    Spec { action: Action::GoWorkspace(6), name: "workspace.go_6", label: "Go to workspace 6", group: TABS, defaults: &["leader+6"] },
    Spec { action: Action::GoWorkspace(7), name: "workspace.go_7", label: "Go to workspace 7", group: TABS, defaults: &["leader+7"] },
    Spec { action: Action::GoWorkspace(8), name: "workspace.go_8", label: "Go to workspace 8", group: TABS, defaults: &["leader+8"] },
    Spec { action: Action::GoWorkspace(9), name: "workspace.go_9", label: "Go to workspace 9", group: TABS, defaults: &["leader+9"] },
    Spec { action: Action::NewTab, name: "tab.new", label: "New tab", group: TABS, defaults: &["leader+c"] },
    Spec { action: Action::RenameTab, name: "tab.rename", label: "Rename tab", group: TABS, defaults: &["leader+shift+r"] },
    Spec { action: Action::CloseTab, name: "tab.close", label: "Close tab", group: TABS, defaults: &["leader+delete"] },
    Spec { action: Action::MoveTabLeft, name: "tab.move_left", label: "Move tab left", group: TABS, defaults: &["leader+shift+pageup"] },
    Spec { action: Action::MoveTabRight, name: "tab.move_right", label: "Move tab right", group: TABS, defaults: &["leader+shift+pagedown"] },
    Spec { action: Action::NextTab, name: "tab.next", label: "Next tab", group: TABS, defaults: &["leader+n"] },
    Spec { action: Action::PreviousTab, name: "tab.previous", label: "Previous tab", group: TABS, defaults: &["leader+p"] },
    Spec { action: Action::GoTab(1), name: "tab.go_1", label: "Go to tab 1", group: TABS, defaults: &["ctrl+1"] },
    Spec { action: Action::GoTab(2), name: "tab.go_2", label: "Go to tab 2", group: TABS, defaults: &["ctrl+2"] },
    Spec { action: Action::GoTab(3), name: "tab.go_3", label: "Go to tab 3", group: TABS, defaults: &["ctrl+3"] },
    Spec { action: Action::GoTab(4), name: "tab.go_4", label: "Go to tab 4", group: TABS, defaults: &["ctrl+4"] },
    Spec { action: Action::GoTab(5), name: "tab.go_5", label: "Go to tab 5", group: TABS, defaults: &["ctrl+5"] },
    Spec { action: Action::GoTab(6), name: "tab.go_6", label: "Go to tab 6", group: TABS, defaults: &["ctrl+6"] },
    Spec { action: Action::GoTab(7), name: "tab.go_7", label: "Go to tab 7", group: TABS, defaults: &["ctrl+7"] },
    Spec { action: Action::GoTab(8), name: "tab.go_8", label: "Go to tab 8", group: TABS, defaults: &["ctrl+8"] },
    Spec { action: Action::GoTab(9), name: "tab.go_9", label: "Go to tab 9", group: TABS, defaults: &["ctrl+9"] },
    Spec { action: Action::SplitRight, name: "pane.split_right", label: "Split right", group: PANES, defaults: &["leader+v"] },
    Spec { action: Action::SplitDown, name: "pane.split_down", label: "Split down", group: PANES, defaults: &["leader+s"] },
    Spec { action: Action::NewAgent, name: "pane.new_agent", label: "New agent, in a new tab", group: PANES, defaults: &["leader+a"] },
    Spec { action: Action::SplitAgentRight, name: "pane.split_agent_right", label: "Split right with an agent", group: PANES, defaults: &["leader+shift+v"] },
    Spec { action: Action::SplitAgentDown, name: "pane.split_agent_down", label: "Split down with an agent", group: PANES, defaults: &["leader+shift+s"] },
    Spec { action: Action::ClosePane, name: "pane.close", label: "Close the pane", group: PANES, defaults: &["leader+x"] },
    Spec { action: Action::RenamePane, name: "pane.rename", label: "Rename pane", group: PANES, defaults: &["leader+e"] },
    Spec { action: Action::ResizePane(Side::Left), name: "pane.resize_left", label: "Resize pane left", group: PANES, defaults: &["leader+shift+left"] },
    Spec { action: Action::ResizePane(Side::Right), name: "pane.resize_right", label: "Resize pane right", group: PANES, defaults: &["leader+shift+right"] },
    Spec { action: Action::ResizePane(Side::Up), name: "pane.resize_up", label: "Resize pane up", group: PANES, defaults: &["leader+shift+up"] },
    Spec { action: Action::ResizePane(Side::Down), name: "pane.resize_down", label: "Resize pane down", group: PANES, defaults: &["leader+shift+down"] },
    Spec { action: Action::MovePane(Side::Left), name: "pane.move_left", label: "Swap pane left", group: PANES, defaults: &["leader+shift+h"] },
    Spec { action: Action::MovePane(Side::Right), name: "pane.move_right", label: "Swap pane right", group: PANES, defaults: &["leader+shift+l"] },
    Spec { action: Action::MovePane(Side::Up), name: "pane.move_up", label: "Swap pane up", group: PANES, defaults: &["leader+shift+k"] },
    Spec { action: Action::MovePane(Side::Down), name: "pane.move_down", label: "Swap pane down", group: PANES, defaults: &["leader+shift+j"] },
    Spec { action: Action::Zoom, name: "pane.zoom", label: "Zoom the pane", group: PANES, defaults: &["leader+z"] },
    Spec { action: Action::FocusLeft, name: "pane.focus_left", label: "Focus the pane on the left", group: PANES, defaults: &["leader+h", "leader+left"] },
    Spec { action: Action::FocusRight, name: "pane.focus_right", label: "Focus the pane on the right", group: PANES, defaults: &["leader+l", "leader+right"] },
    Spec { action: Action::FocusUp, name: "pane.focus_up", label: "Focus the pane above", group: PANES, defaults: &["leader+k", "leader+up"] },
    Spec { action: Action::FocusDown, name: "pane.focus_down", label: "Focus the pane below", group: PANES, defaults: &["leader+j", "leader+down"] },
    Spec { action: Action::Copy, name: "pane.copy", label: "Copy", group: PANES, defaults: &["ctrl+shift+c"] },
    Spec { action: Action::Paste, name: "pane.paste", label: "Paste", group: PANES, defaults: &["ctrl+shift+v"] },
    Spec { action: Action::PageUp, name: "pane.page_up", label: "Scroll up a page", group: PANES, defaults: &["shift+pageup"] },
    Spec { action: Action::PageDown, name: "pane.page_down", label: "Scroll down a page", group: PANES, defaults: &["shift+pagedown"] },
    Spec { action: Action::ChatSend, name: "chat.send", label: "Send (steers while the agent works)", group: CHAT, defaults: &["enter"] },
    Spec { action: Action::ChatFollowUp, name: "chat.follow_up", label: "Queue a follow-up while the agent works", group: CHAT, defaults: &["alt+enter"] },
    Spec { action: Action::ChatStop, name: "chat.stop", label: "Stop the agent", group: CHAT, defaults: &["escape"] },
    Spec { action: Action::ChatRecall, name: "chat.recall", label: "Bring back the last message (empty composer)", group: CHAT, defaults: &["up"] },
    Spec { action: Action::ChatModel, name: "chat.model", label: "Pick the model", group: CHAT, defaults: &["ctrl+l"] },
    Spec { action: Action::ChatCycleModel, name: "chat.cycle_model", label: "Next model in the cycle", group: CHAT, defaults: &["ctrl+p"] },
    Spec { action: Action::ChatThinking, name: "chat.thinking", label: "Next thinking level", group: CHAT, defaults: &["shift+tab"] },
    Spec { action: Action::ChatSubagents, name: "chat.subagents", label: "View subagents", group: CHAT, defaults: &["alt+s"] },
    Spec { action: Action::ChatConversations, name: "chat.conversations", label: "Conversation menu: new, resume, fork, compact", group: CHAT, defaults: &["ctrl+shift+m"] },
    Spec { action: Action::ChatPrevious, name: "chat.previous_message", label: "Go to your previous message", group: CHAT, defaults: &["alt+up"] },
    Spec { action: Action::ChatNext, name: "chat.next_message", label: "Go to your next message", group: CHAT, defaults: &["alt+down"] },
    Spec { action: Action::ChatLatest, name: "chat.latest", label: "Jump to the latest", group: CHAT, defaults: &["ctrl+end"] },
];

/// The chat's actions, by the names `@drovx/chat`'s `keys()` gives them.
const CHAT_ACTIONS: [(Action, &str); 12] = [
    (Action::ChatSend, "send"),
    (Action::ChatFollowUp, "followUp"),
    (Action::ChatStop, "stop"),
    (Action::ChatRecall, "recall"),
    (Action::ChatModel, "model"),
    (Action::ChatCycleModel, "cycleModel"),
    (Action::ChatThinking, "thinking"),
    (Action::ChatConversations, "conversations"),
    (Action::ChatSubagents, "subagents"),
    (Action::ChatPrevious, "previous"),
    (Action::ChatNext, "next"),
    (Action::ChatLatest, "latest"),
];

/// The chat's keys as the keymap in use has them ([`Keymap::chat_keys`]), for `@drovx/chat`.
pub static CHAT_KEYS: Mutex<Option<Value>> = Mutex::new(None);

impl Action {
    pub fn spec(self) -> &'static Spec {
        ACTIONS.iter().find(|s| s.action == self).expect("every action is in ACTIONS")
    }

    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn named(name: &str) -> Option<Action> {
        ACTIONS.iter().find(|s| s.name == name).map(|s| s.action)
    }

    /// These direct shortcuts must own the press before they can change tabs or hosts.
    pub fn capture_only(self) -> bool {
        matches!(self, Self::CloseTab | Self::GoWorkspace(_) | Self::NextWorkspace | Self::PreviousWorkspace)
    }

    /// The composer's, not the window's.
    pub fn in_chat(self) -> bool {
        CHAT_ACTIONS.iter().any(|(a, _)| *a == self)
    }

    /// May be on a leader sequence (not the leader itself, nor the composer's keys).
    fn takes_leader(self) -> bool {
        self != Action::Leader && !self.in_chat()
    }
}

/// A key that does an action: a chord, or the leader then a chord (`leader+x`).
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub leader: bool,
    pub chord: Chord,
}

const LEADER: &str = "leader+";

impl Binding {
    pub fn parse(spelling: &str) -> Result<Binding, String> {
        let trimmed = spelling.trim();
        let (leader, rest) = match trimmed.get(..LEADER.len()) {
            Some(head) if head.eq_ignore_ascii_case(LEADER) => (true, &trimmed[LEADER.len()..]),
            _ => (false, trimmed),
        };
        let chord = Chord::parse(rest).map_err(|e| format!("cannot read {spelling:?} ({e})"))?;
        Ok(Binding { leader, chord })
    }

    pub fn spelling(&self) -> String {
        if self.leader { format!("{LEADER}{}", self.chord.spelling()) } else { self.chord.spelling() }
    }
}

/// A binding as a person reads it: `Ctrl+Shift+T`, `Leader X`.
pub fn caps(b: &Binding) -> String {
    let chord = chord_caps(&b.chord);
    if b.leader { format!("Leader {chord}") } else { chord }
}

/// A chord as a person reads it: `Ctrl+Shift+T`.
pub fn chord_caps(chord: &Chord) -> String {
    chord.keycaps_on(false).join("+")
}

/// Something in the `keys` section drovx cannot use, and the actions it concerns.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub message: String,
    pub actions: Vec<Action>,
}

/// A key press, as the keymap matches it: the event, its physical key and the character the key
/// types without modifiers (Rune's `Tx::physical_key` and `Tx::key_base`), when known.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    pub event: &'a KeyEvent,
    pub code: Option<Code>,
    pub base: Option<char>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keymap {
    /// The bindings in effect, each on one action.
    bindings: Vec<(Binding, Action)>,
    /// Actions whose keys `settings.json` sets.
    custom: Vec<Action>,
    pub problems: Vec<Problem>,
}

impl Keymap {
    /// The keymap for a `keys` section (`Value::Null` when there is none).
    pub fn build(keys: &Value) -> Keymap {
        let mut problems = Vec::new();
        let mut overrides: Vec<(Action, Vec<Binding>)> = Vec::new();
        match keys {
            Value::Null => {}
            Value::Object(map) => {
                for (name, value) in map {
                    let Some(action) = Action::named(name) else {
                        problems.push(Problem { message: format!("{name:?} is not an action: ignored"), actions: vec![] });
                        continue;
                    };
                    match read_bindings(value, action) {
                        Ok(bindings) => overrides.push((action, bindings)),
                        Err(why) => problems.push(Problem { message: format!("{name}: {why}; it keeps its default keys"), actions: vec![action] }),
                    }
                }
            }
            _ => problems.push(Problem { message: "\"keys\" must be an object of action names: ignored".into(), actions: vec![] }),
        }
        let custom: Vec<Action> = overrides.iter().map(|(a, _)| *a).collect();
        // Rebound actions claim their chords first, then the defaults, each in `ACTIONS` order.
        let mut wanted: Vec<(Action, Vec<Binding>)> = Vec::new();
        for spec in ACTIONS.iter().filter(|s| custom.contains(&s.action)) {
            let chords = overrides.iter().find(|(a, _)| *a == spec.action).map(|(_, c)| c.clone()).unwrap_or_default();
            wanted.push((spec.action, chords));
        }
        for spec in ACTIONS.iter().filter(|s| !custom.contains(&s.action)) {
            wanted.push((spec.action, spec.defaults.iter().filter_map(|d| Binding::parse(d).ok()).collect()));
        }
        let mut bindings: Vec<(Binding, Action)> = Vec::new();
        for (action, list) in wanted {
            for binding in list {
                match bindings.iter().find(|(b, _)| *b == binding) {
                    Some((_, holder)) if *holder == action => {}
                    Some((_, holder)) => problems.push(Problem {
                        message: format!("{} is on both {} and {}: {} keeps it", caps(&binding), holder.name(), action.name(), holder.name()),
                        actions: vec![*holder, action],
                    }),
                    None => bindings.push((binding, action)),
                }
            }
        }
        let has_leader = bindings.iter().any(|(_, a)| *a == Action::Leader);
        let mut stranded: Vec<Action> = bindings.iter().filter(|(b, _)| b.leader && !has_leader).map(|(_, a)| *a).collect();
        stranded.dedup();
        if !stranded.is_empty() {
            let names: Vec<&str> = stranded.iter().map(|a| a.name()).collect();
            problems.push(Problem { message: format!("the leader has no key, so the leader keys of {} do nothing", names.join(", ")), actions: stranded });
        }
        Keymap { bindings, custom, problems }
    }

    /// The window action `input` presses, if any (the chat's are the composer's; the leader's
    /// sequences are [`Keymap::is_leader`]'s and [`Keymap::after_leader`]'s).
    pub fn action(&self, input: &Input) -> Option<Action> {
        self.bindings.iter().find(|(b, a)| !b.leader && *a != Action::Leader && !a.in_chat() && matches(&b.chord, input)).map(|(_, a)| *a)
    }

    /// Whether `input` is the leader.
    pub fn is_leader(&self, input: &Input) -> bool {
        self.bindings.iter().any(|(b, a)| *a == Action::Leader && matches(&b.chord, input))
    }

    /// The action of `input` pressed after the leader, if any.
    pub fn after_leader(&self, input: &Input) -> Option<Action> {
        self.bindings.iter().find(|(b, _)| b.leader && matches(&b.chord, input)).map(|(_, a)| *a)
    }

    /// What the leader leads to, for the bar shown while it waits: each action on it, in
    /// [`ACTIONS`] order, with its keys after the leader (`X`) and its label.
    pub fn leader_menu(&self, available: impl Fn(Action) -> bool) -> Vec<(Vec<String>, &'static str)> {
        ACTIONS
            .iter()
            .filter(|spec| available(spec.action))
            .map(|spec| (self.bindings.iter().filter(|(b, a)| b.leader && *a == spec.action).map(|(b, _)| chord_caps(&b.chord)).collect::<Vec<_>>(), spec.label))
            .filter(|(keys, _)| !keys.is_empty())
            .collect()
    }

    /// How `action`'s first key reads (`Leader X`), if it has one: for hints and tooltips.
    pub fn label(&self, action: Action) -> Option<String> {
        self.chords(action).first().map(|b| caps(b))
    }

    /// The chat's keys: `{ send, followUp, stop, recall, model, thinking, conversations }`, each `{ keys: [chord spelling],
    /// label: "Alt+Enter" | null }`.
    pub fn chat_keys(&self) -> Value {
        let mut out = serde_json::Map::new();
        for (action, name) in CHAT_ACTIONS {
            let chords = self.chords(action);
            let keys: Vec<String> = chords.iter().map(|b| b.spelling()).collect();
            out.insert(name.into(), json!({ "keys": keys, "label": chords.first().map(|b| caps(b)) }));
        }
        Value::Object(out)
    }

    /// The bindings `action` is on now.
    pub fn chords(&self, action: Action) -> Vec<&Binding> {
        self.bindings.iter().filter(|(_, a)| *a == action).map(|(c, _)| c).collect()
    }

    pub fn is_custom(&self, action: Action) -> bool {
        self.custom.contains(&action)
    }

    /// What the Settings tab shows (`@drovx/app`'s `keys()`).
    pub fn describe(&self) -> Value {
        let actions: Vec<Value> = ACTIONS
            .iter()
            .map(|s| {
                let defaults: Vec<String> = s.defaults.iter().filter_map(|d| Binding::parse(d).ok()).map(|b| caps(&b)).collect();
                json!({
                    "name": s.name,
                    "label": s.label,
                    "group": s.group,
                    "keys": self.chords(s.action).into_iter().map(caps).collect::<Vec<_>>(),
                    "defaults": defaults,
                    "custom": self.is_custom(s.action),
                    "problem": self.problems.iter().any(|p| p.actions.contains(&s.action)),
                })
            })
            .collect();
        let recording = RECORDING.lock().unwrap().clone();
        json!({
            "actions": actions,
            "problems": self.problems.iter().map(|p| p.message.clone()).collect::<Vec<_>>(),
            "recording": recording.as_ref().map(|r| r.action.name()),
            "afterLeader": recording.as_ref().is_some_and(|r| r.after_leader),
            "note": recording.and_then(|r| r.note),
            "leader": self.label(Action::Leader),
        })
    }
}

/// An override's bindings: one, a list, or null (none). The leader's own key, and the chat's, may
/// not use the leader.
fn read_bindings(value: &Value, action: Action) -> Result<Vec<Binding>, String> {
    let spellings: Vec<&Value> = match value {
        Value::Null => vec![],
        Value::String(_) => vec![value],
        Value::Array(list) => list.iter().collect(),
        _ => return Err(format!("{value} is not a chord, a list of chords or null")),
    };
    let mut out: Vec<Binding> = Vec::new();
    for v in spellings {
        let Some(spelling) = v.as_str() else { return Err(format!("{v} is not a chord")) };
        let binding = Binding::parse(spelling)?;
        if binding.leader && !action.takes_leader() {
            return Err(format!("{spelling:?} cannot use the leader"));
        }
        if !out.contains(&binding) {
            out.push(binding);
        }
    }
    Ok(out)
}

/// Sets one action's override in a `keys` section: `Some(keys)` (spellings; empty unbinds) or
/// `None` (back to its defaults). A section that is not an object is replaced.
pub fn set_override(keys: &mut Value, action: Action, chords: Option<Vec<String>>) {
    if !keys.is_object() {
        *keys = json!({});
    }
    let map = keys.as_object_mut().expect("an object");
    match chords {
        Some(list) if list.len() == 1 => map.insert(action.name().into(), json!(list[0])),
        Some(list) if list.is_empty() => map.insert(action.name().into(), Value::Null),
        Some(list) => map.insert(action.name().into(), json!(list)),
        None => map.remove(action.name()),
    };
}

// ---- Recording a key from the Settings tab --------------------------------------------------

/// The action the Settings tab waits for a key for, whether the leader was pressed (the next
/// key completes a leader sequence), and why the last press was refused.
#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    pub action: Action,
    pub after_leader: bool,
    pub note: Option<String>,
}

/// Set by the tab (`@drovx/app`'s `recordKey`); the window's key handler takes the next press.
pub static RECORDING: Mutex<Option<Recording>> = Mutex::new(None);

pub fn record(action: Option<Action>) {
    *RECORDING.lock().unwrap() = action.map(|action| Recording { action, after_leader: false, note: None });
}

pub fn recording() -> Option<Recording> {
    RECORDING.lock().unwrap().clone()
}

/// What a press does while the tab records a key for `rec.action`: `None` for a lone modifier;
/// the leader (when the action may use it) starts a leader sequence, whose next key is taken as
/// it is; else `Err(why)` for a chord that would take a key programs need (a letter, Enter, an
/// arrow alone; for the chat's actions, which only the composer sees, a key that types), else
/// the binding.
pub fn recorded(map: &Keymap, input: &Input, rec: &Recording) -> Option<Result<Recorded, String>> {
    let action = rec.action;
    let chord = chord_of(input)?;
    if rec.after_leader {
        return Some(Ok(Recorded::Binding(Binding { leader: true, chord })));
    }
    if action.takes_leader() && map.is_leader(input) {
        return Some(Ok(Recorded::Leader));
    }
    let chord = match check_direct(chord, action) {
        Ok(chord) => chord,
        Err(why) => return Some(Err(why)),
    };
    Some(Ok(Recorded::Binding(Binding { leader: false, chord })))
}

/// A recorded press: the leader (a sequence starts), or the binding to save.
#[derive(Debug, PartialEq)]
pub enum Recorded {
    Leader,
    Binding(Binding),
}

fn check_direct(chord: Chord, action: Action) -> Result<Chord, String> {
    let m = chord.modifiers;
    let function = matches!(chord.key, ChordKey::Named(n) if n.starts_with('f') && n.len() > 1);
    let shifted_page = m.shift && matches!(chord.key, ChordKey::Named("pageup" | "pagedown" | "home" | "end" | "insert"));
    let named = matches!(chord.key, ChordKey::Named(n) if n != "space");
    if m.ctrl || m.alt || m.logo || function || shifted_page || (action.in_chat() && named) {
        Ok(chord)
    } else if action.in_chat() {
        Err(format!("{} types into the composer: add Ctrl or Alt, or use a key such as Enter or an arrow", chord_caps(&chord)))
    } else if action == Action::Leader {
        Err(format!("{} alone goes to your programs: add Ctrl, Alt or Super", chord_caps(&chord)))
    } else {
        Err(format!("{} alone goes to your programs: add Ctrl, Alt or Super, or press the leader first", chord_caps(&chord)))
    }
}

// ---- Matching ----------------------------------------------------------------------------------
// From rex-rune's `src/app/bindings.rs` (commit 59d37c34, MIT, Copyright (c) 2026 shuv), with
// shortcuts on Control (Linux).

fn modifiers(m: rune::Mods) -> Modifiers {
    Modifiers { ctrl: crate::rex::platform::keys::control(m), alt: m.alt, shift: m.shift, logo: m.logo }
}

/// The US character on a physical key, for layouts whose own character is not ASCII.
fn us_character(code: Code) -> Option<char> {
    let name = format!("{code:?}");
    if let Some(letter) = name.strip_prefix("Key").filter(|s| s.len() == 1) {
        return letter.chars().next().map(|c| c.to_ascii_lowercase());
    }
    if let Some(digit) = name.strip_prefix("Digit").filter(|s| s.len() == 1) {
        return digit.chars().next();
    }
    Some(match code {
        Code::Comma => ',',
        Code::Period => '.',
        Code::Slash => '/',
        Code::Backslash => '\\',
        Code::Semicolon => ';',
        Code::Quote => '\'',
        Code::BracketLeft => '[',
        Code::BracketRight => ']',
        Code::Backquote => '`',
        Code::Minus => '-',
        Code::Equal => '=',
        Code::Space => ' ',
        _ => return None,
    })
}

/// The character a key event is on: a real keyboard's Ctrl+letter comes as `Key::Command('n')`
/// (lowercase), a script's as `Key::Text`.
fn character(key: &Key) -> Option<char> {
    match key {
        Key::Command(c) => Some(*c),
        Key::Text(t) if t.chars().count() == 1 => t.chars().next(),
        _ => None,
    }
}

fn named(key: &Key) -> Option<&'static str> {
    Some(match key {
        Key::Enter => "enter",
        Key::Escape => "escape",
        Key::Tab => "tab",
        Key::Backspace => "backspace",
        Key::Delete => "delete",
        Key::Insert => "insert",
        Key::Left => "left",
        Key::Right => "right",
        Key::Up => "up",
        Key::Down => "down",
        Key::Home => "home",
        Key::End => "end",
        Key::PageUp => "pageup",
        Key::PageDown => "pagedown",
        key if character(key) == Some(' ') => "space",
        _ => return None,
    })
}

pub fn matches(chord: &Chord, input: &Input) -> bool {
    let m = input.event.mods;
    if chord.modifiers != modifiers(m) {
        return false;
    }
    match &chord.key {
        ChordKey::Physical(name) => input.code.is_some_and(|code| {
            let code = match code {
                Code::SuperLeft => "MetaLeft".into(),
                Code::SuperRight => "MetaRight".into(),
                code => format!("{code:?}"),
            };
            code == *name
        }),
        ChordKey::Character(wanted) => {
            let typed = character(&input.event.key);
            let logical = input.base.or(typed);
            match logical {
                Some(c) if c.eq_ignore_ascii_case(wanted) => true,
                Some(c) if c.is_ascii_alphanumeric() || c.is_ascii_punctuation() || c == ' ' => {
                    // Without a base, a shifted symbol still has its physical unshifted spelling.
                    // Not for letters: Dvorak stays logical.
                    input.base.is_none() && m.shift && c.is_ascii_punctuation() && input.code.and_then(us_character) == Some(*wanted)
                }
                _ => input.code.and_then(us_character) == Some(*wanted),
            }
        }
        ChordKey::Named(wanted) => match &input.event.key {
            Key::Function(n) => *wanted == format!("f{n}"),
            key => named(key) == Some(*wanted),
        },
    }
}

/// The chord a key press spells, for recording a shortcut: one [`matches`] finds this press by.
/// A named key by its name, a character as the layout's own when that is ASCII, else as the
/// key's US character; a key with neither by its physical code. None for a lone modifier.
pub fn chord_of(input: &Input) -> Option<Chord> {
    if matches!(input.event.key, Key::Modifier { .. }) {
        return None;
    }
    let typed = character(&input.event.key);
    let mut spellings: Vec<String> = Vec::new();
    match &input.event.key {
        Key::Function(n) => spellings.push(format!("f{n}")),
        key => spellings.extend(named(key).map(String::from)),
    }
    let characters = [input.base, typed, input.code.and_then(us_character)];
    for ascii in [true, false] {
        for c in characters.into_iter().flatten() {
            if c.is_ascii() == ascii {
                spellings.extend(c.to_lowercase().next().map(String::from));
            }
        }
    }
    if let Some(code) = input.code {
        spellings.push(match code {
            Code::SuperLeft => "[MetaLeft]".into(),
            Code::SuperRight => "[MetaRight]".into(),
            code => format!("[{code:?}]"),
        });
    }
    let mods = modifiers(input.event.mods);
    spellings
        .iter()
        .filter_map(|key| {
            let mut chord = Chord::parse(key).ok()?;
            chord.modifiers = mods;
            Some(chord)
        })
        .find(|chord| matches(chord, input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn press(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    /// Ctrl as a real Linux keyboard sends it through Rune: `ctrl` and `cmd` set, a letter as
    /// `Key::Command` (lowercase).
    fn ctrl(shift: bool, alt: bool) -> Mods {
        Mods { ctrl: true, cmd: true, shift, alt, ..Mods::default() }
    }

    fn plain(c: &str) -> KeyEvent {
        press(Key::Text(c.into()), Mods::default())
    }

    fn input(ev: &KeyEvent) -> Input<'_> {
        Input { event: ev, code: None, base: None }
    }

    fn action_of(map: &Keymap, ev: &KeyEvent) -> Option<Action> {
        map.action(&input(ev))
    }

    fn after_leader(map: &Keymap, ev: &KeyEvent) -> Option<Action> {
        map.after_leader(&input(ev))
    }

    fn leader() -> KeyEvent {
        press(Key::Command(' '), ctrl(false, false))
    }

    fn defaults() -> Keymap {
        Keymap::build(&Value::Null)
    }

    #[test]
    fn chords_parse_as_rex_spells_them() {
        for spelling in ["ctrl+shift+t", "ctrl+,", "shift+pageup", "ctrl+alt+left", "ctrl+[KeyT]", "f5", "leader+x", "leader+shift+n", "leader+left"] {
            assert_eq!(Binding::parse(spelling).unwrap().spelling(), spelling);
        }
        assert_eq!(Binding::parse("Leader+X").unwrap(), Binding { leader: true, chord: Chord::parse("x").unwrap() });
        assert_eq!(caps(&Binding::parse("ctrl+shift+enter").unwrap()), "Ctrl+Shift+Enter");
        assert_eq!(caps(&Binding::parse("leader+shift+n").unwrap()), "Leader Shift+N");
        for bad in ["", "ctrl+", "hyper+k", "ctrl+b>c", "ctrl+k+t", "leader+", "leader"] {
            assert!(Binding::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn every_default_parses_and_no_two_actions_share_one() {
        for spec in ACTIONS {
            for d in spec.defaults {
                let b = Binding::parse(d).unwrap_or_else(|e| panic!("{}: {e}", spec.name));
                assert!(!b.leader || spec.action.takes_leader(), "{}: {d} cannot use the leader", spec.name);
            }
        }
        assert_eq!(defaults().problems, vec![]);
        // Names are unique.
        for spec in ACTIONS {
            assert_eq!(Action::named(spec.name), Some(spec.action));
        }
    }

    #[test]
    fn real_keyboard_chords_press_the_direct_defaults() {
        let map = defaults();
        let cases = [
            (press(Key::Command(','), ctrl(false, false)), Action::Settings),
            (press(Key::Command('c'), ctrl(true, false)), Action::Copy),
            (press(Key::Command('v'), ctrl(true, false)), Action::Paste),
            (press(Key::PageUp, Mods { shift: true, ..Mods::default() }), Action::PageUp),
            (press(Key::PageDown, Mods { shift: true, ..Mods::default() }), Action::PageDown),
            (press(Key::Command('1'), ctrl(false, false)), Action::GoTab(1)),
            (press(Key::Command('9'), ctrl(false, false)), Action::GoTab(9)),
        ];
        for (ev, want) in cases {
            assert_eq!(action_of(&map, &ev), Some(want), "{ev:?}");
        }
        // Window management is on the leader only.
        for ev in [press(Key::Command('w'), ctrl(true, false)), press(Key::Command('t'), ctrl(true, false)), press(Key::Tab, ctrl(false, false))] {
            assert_eq!(action_of(&map, &ev), None, "{ev:?}");
        }
    }

    #[test]
    fn the_leader_then_a_key_presses_the_leader_defaults() {
        let map = defaults();
        assert!(map.is_leader(&input(&leader())));
        // A scripted Ctrl+Space.
        assert!(map.is_leader(&input(&press(Key::Text(" ".into()), Mods { ctrl: true, ..Mods::default() }))));
        assert_eq!(action_of(&map, &leader()), None, "the leader is not a window action");
        let cases = [
            (plain("x"), Action::ClosePane),
            (press(Key::Text("X".into()), Mods { shift: true, ..Mods::default() }), Action::Shard(ShardAction::Close)),
            (plain("v"), Action::SplitRight),
            (plain("s"), Action::SplitDown),
            (plain("a"), Action::NewAgent),
            (press(Key::Text("V".into()), Mods { shift: true, ..Mods::default() }), Action::SplitAgentRight),
            (press(Key::Text("S".into()), Mods { shift: true, ..Mods::default() }), Action::SplitAgentDown),
            (plain("z"), Action::Zoom),
            (plain("r"), Action::RenameWorkspace),
            (plain("c"), Action::NewTab),
            (plain("n"), Action::NextTab),
            (plain("p"), Action::PreviousTab),
            (plain("h"), Action::FocusLeft),
            (plain("j"), Action::FocusDown),
            (plain("k"), Action::FocusUp),
            (plain("l"), Action::FocusRight),
            (press(Key::Left, Mods::default()), Action::FocusLeft),
            (press(Key::Text("N".into()), Mods { shift: true, ..Mods::default() }), Action::NewWorkspace),
        ];
        for (ev, want) in cases {
            assert_eq!(after_leader(&map, &ev), Some(want), "{ev:?}");
            assert_eq!(action_of(&map, &ev), None, "{ev:?} alone goes to the pane");
        }
        let menu = map.leader_menu(|_| true);
        assert!(menu.contains(&(vec!["X".into()], "Close the pane")), "{menu:?}");
        assert!(menu.contains(&(vec!["H".into(), "Left".into()], "Focus the pane on the left")), "{menu:?}");
        assert_eq!(map.label(Action::ClosePane).as_deref(), Some("Leader X"));
        assert_eq!(map.label(Action::Leader).as_deref(), Some("Ctrl+Space"));
    }

    #[test]
    fn management_defaults_are_leader_only_and_listed_in_settings_and_the_bar() {
        let map = defaults();
        let menu = map.leader_menu(|_| true);
        let settings = map.describe();
        let check = |key, shift, action: Action| {
            let event = press(key, Mods { shift, ..Mods::default() });
            assert_eq!(after_leader(&map, &event), Some(action));
            // Without the leader, Shift+PageUp/PageDown still scroll the terminal.
            let direct = match action {
                Action::MoveTabLeft => Some(Action::PageUp),
                Action::MoveTabRight => Some(Action::PageDown),
                _ => None,
            };
            assert_eq!(action_of(&map, &event), direct);
            let spec = action.spec();
            assert!(menu.contains(&(vec![chord_caps(&chord_of(&input(&event)).unwrap())], spec.label)));
            assert!(settings["actions"].as_array().unwrap().iter().any(|a| a["name"] == spec.name));
        };
        for n in 1..=9 {
            check(Key::Text(n.to_string()), false, Action::GoWorkspace(n));
        }
        check(Key::PageDown, false, Action::NextWorkspace);
        check(Key::PageUp, false, Action::PreviousWorkspace);
        check(Key::Delete, true, Action::CloseWorkspace);
        check(Key::Text("R".into()), true, Action::RenameTab);
        check(Key::Delete, false, Action::CloseTab);
        check(Key::PageUp, true, Action::MoveTabLeft);
        check(Key::PageDown, true, Action::MoveTabRight);
        check(Key::Text("e".into()), false, Action::RenamePane);
        for (side, arrow, letter) in [(Side::Left, Key::Left, "H"), (Side::Down, Key::Down, "J"), (Side::Up, Key::Up, "K"), (Side::Right, Key::Right, "L")] {
            check(arrow, true, Action::ResizePane(side));
            check(Key::Text(letter.into()), true, Action::MovePane(side));
        }
    }

    #[test]
    fn the_leader_rebinds_and_leader_keys_mix_with_direct_ones() {
        let map = Keymap::build(&json!({ "leader": "ctrl+b", "pane.close": ["leader+q", "ctrl+shift+w"] }));
        assert_eq!(map.problems, vec![]);
        assert!(map.is_leader(&input(&press(Key::Command('b'), ctrl(false, false)))));
        assert!(!map.is_leader(&input(&leader())));
        assert_eq!(after_leader(&map, &plain("q")), Some(Action::ClosePane));
        assert_eq!(after_leader(&map, &plain("x")), None);
        assert_eq!(action_of(&map, &press(Key::Command('w'), ctrl(true, false))), Some(Action::ClosePane));
    }

    #[test]
    fn the_leader_and_the_chat_cannot_use_the_leader() {
        let map = Keymap::build(&json!({ "leader": "leader+a", "chat.send": "leader+enter" }));
        assert_eq!(map.problems.len(), 2, "{:?}", map.problems);
        assert!(map.is_leader(&input(&leader())), "the leader keeps its default");
        assert_eq!(map.chat_keys()["send"]["keys"], json!(["enter"]));
    }

    #[test]
    fn an_unbound_leader_strands_the_leader_keys() {
        let map = Keymap::build(&json!({ "leader": null }));
        assert_eq!(map.problems.len(), 1, "{:?}", map.problems);
        assert!(map.problems[0].message.contains("the leader has no key"));
        assert!(map.problems[0].actions.contains(&Action::ClosePane));
    }

    #[test]
    fn a_layout_finds_chords_by_the_key_s_own_character() {
        let map = Keymap::build(&json!({ "tab.new": "ctrl+shift+t" }));
        // Ctrl+Shift+T on a Russian layout: Rune sends the US key, the base is the layout's.
        let ev = press(Key::Command('t'), ctrl(true, false));
        let input = Input { event: &ev, code: Some(Code::KeyT), base: Some('е') };
        assert_eq!(map.action(&input), Some(Action::NewTab));
    }

    #[test]
    fn an_override_rebinds_and_frees_the_default() {
        let map = Keymap::build(&json!({ "pane.split_right": "ctrl+alt+l" }));
        assert_eq!(map.problems, vec![]);
        assert_eq!(action_of(&map, &press(Key::Command('l'), ctrl(false, true))), Some(Action::SplitRight));
        assert_eq!(after_leader(&map, &plain("v")), None);
        assert!(map.is_custom(Action::SplitRight) && !map.is_custom(Action::SplitDown));
    }

    #[test]
    fn a_list_gives_several_keys_and_null_or_empty_unbinds() {
        let map = Keymap::build(&json!({ "pane.zoom": ["ctrl+shift+z", "f11"], "pane.copy": null, "pane.paste": [] }));
        assert_eq!(map.problems, vec![]);
        let zoom: Vec<String> = map.chords(Action::Zoom).into_iter().map(caps).collect();
        assert_eq!(zoom, ["Ctrl+Shift+Z", "F11"]);
        assert_eq!(action_of(&map, &press(Key::Function(11), Mods::default())), Some(Action::Zoom));
        assert!(map.chords(Action::Copy).is_empty() && map.chords(Action::Paste).is_empty());
        // An unbound action's key goes to the pane.
        assert_eq!(action_of(&map, &press(Key::Command('c'), ctrl(true, false))), None);
    }

    #[test]
    fn unknown_actions_and_unreadable_chords_are_reported_and_keep_the_defaults() {
        let map = Keymap::build(&json!({ "pane.explode": "ctrl+e", "pane.zoom": "ctrl+hyper+z", "tab.new": 3, "pane.close": ["ctrl+q", 4] }));
        assert_eq!(map.problems.len(), 4, "{:?}", map.problems);
        assert!(map.problems.iter().any(|p| p.message.contains("\"pane.explode\" is not an action")));
        assert!(map.problems.iter().any(|p| p.actions == [Action::Zoom] && p.message.contains("ctrl+hyper+z")));
        assert_eq!(after_leader(&map, &plain("z")), Some(Action::Zoom));
        assert_eq!(after_leader(&map, &plain("c")), Some(Action::NewTab));
        assert_eq!(after_leader(&map, &plain("x")), Some(Action::ClosePane));
        assert_eq!(action_of(&map, &press(Key::Command('q'), ctrl(false, false))), None);
        assert!(!map.is_custom(Action::Zoom));
    }

    #[test]
    fn a_section_that_is_not_an_object_is_reported() {
        let map = Keymap::build(&json!(["ctrl+t"]));
        assert_eq!(map.problems.len(), 1);
        assert_eq!(map.chords(Action::NewTab).len(), 1);
    }

    #[test]
    fn two_actions_on_one_binding_are_reported_and_the_rebound_one_wins() {
        // A rebound action takes a key another holds by default.
        let map = Keymap::build(&json!({ "pane.zoom": "leader+c" }));
        assert_eq!(map.problems.len(), 1);
        assert_eq!(map.problems[0].actions, [Action::Zoom, Action::NewTab]);
        assert!(map.problems[0].message.contains("Leader C"));
        assert_eq!(after_leader(&map, &plain("c")), Some(Action::Zoom));
        assert!(map.chords(Action::NewTab).is_empty());
        // Two rebound actions on one chord: the one listed first wins; the other keeps its others.
        let map = Keymap::build(&json!({ "tab.next": ["ctrl+j", "ctrl+tab"], "app.settings": "ctrl+j" }));
        assert_eq!(map.problems.len(), 1);
        assert_eq!(map.problems[0].actions, [Action::Settings, Action::NextTab]);
        assert_eq!(action_of(&map, &press(Key::Command('j'), ctrl(false, false))), Some(Action::Settings));
        assert_eq!(action_of(&map, &press(Key::Tab, ctrl(false, false))), Some(Action::NextTab));
        // A rebound action on the leader's chord takes it: the leader keys then do nothing.
        let map = Keymap::build(&json!({ "pane.zoom": "ctrl+space" }));
        assert_eq!(map.problems.len(), 2, "{:?}", map.problems);
        assert_eq!(map.problems[0].actions, [Action::Zoom, Action::Leader]);
        assert!(map.problems[1].message.contains("the leader has no key"));
        // Leader X and X are different keys.
        let map = Keymap::build(&json!({ "pane.zoom": "ctrl+x" }));
        assert_eq!(map.problems, vec![]);
    }

    #[test]
    fn set_override_writes_the_section() {
        let mut keys = Value::Null;
        set_override(&mut keys, Action::Zoom, Some(vec!["ctrl+shift+z".into()]));
        set_override(&mut keys, Action::Copy, Some(vec![]));
        set_override(&mut keys, Action::NextTab, Some(vec!["leader+n".into(), "f6".into()]));
        assert_eq!(keys, json!({ "pane.zoom": "ctrl+shift+z", "pane.copy": null, "tab.next": ["leader+n", "f6"] }));
        set_override(&mut keys, Action::Zoom, None);
        assert_eq!(keys, json!({ "pane.copy": null, "tab.next": ["leader+n", "f6"] }));
    }

    #[test]
    fn the_chats_keys_are_the_composers_not_the_windows() {
        let map = defaults();
        assert_eq!(action_of(&map, &press(Key::Enter, Mods::default())), None, "Enter goes on to the pane");
        assert_eq!(action_of(&map, &press(Key::Escape, Mods::default())), None);
        let keys = map.chat_keys();
        assert_eq!(keys["send"], json!({ "keys": ["enter"], "label": "Enter" }));
        assert_eq!(keys["followUp"]["keys"], json!(["alt+enter"]));
        assert_eq!(keys["stop"]["keys"], json!(["escape"]));
        assert_eq!(keys["recall"]["keys"], json!(["up"]));
        assert_eq!(keys["model"], json!({ "keys": ["ctrl+l"], "label": "Ctrl+L" }));
        assert_eq!(keys["cycleModel"], json!({ "keys": ["ctrl+p"], "label": "Ctrl+P" }), "Pi's key");
        assert_eq!(keys["thinking"], json!({ "keys": ["shift+tab"], "label": "Shift+Tab" }), "Pi's key");
        assert_eq!(keys["conversations"], json!({ "keys": ["ctrl+shift+m"], "label": "Ctrl+Shift+M" }));
        assert_eq!(action_of(&map, &press(Key::Command('m'), ctrl(true, false))), None, "Ctrl+Shift+M is the composer's");
        assert_eq!(action_of(&map, &press(Key::Command('p'), ctrl(false, false))), None, "Ctrl+P is the composer's");
        assert_eq!(action_of(&map, &press(Key::Tab, Mods { shift: true, ..Mods::default() })), None);
        let map = Keymap::build(&json!({ "chat.send": "ctrl+enter", "chat.recall": null }));
        assert_eq!(map.problems, vec![]);
        let keys = map.chat_keys();
        assert_eq!(keys["send"], json!({ "keys": ["ctrl+enter"], "label": "Ctrl+Enter" }));
        assert_eq!(keys["recall"], json!({ "keys": [], "label": null }));
        // A chat key on a window action's chord is a conflict: the composer would hide it.
        let map = Keymap::build(&json!({ "chat.stop": "ctrl+,", "pane.copy": "ctrl+shift+c" }));
        assert_eq!(map.problems.len(), 1, "{:?}", map.problems);
    }

    fn rec(action: Action, after_leader: bool, ev: KeyEvent, code: Option<Code>) -> Option<Result<Recorded, String>> {
        recorded(&defaults(), &Input { event: &ev, code, base: None }, &Recording { action, after_leader, note: None })
    }

    fn bound(r: Option<Result<Recorded, String>>) -> String {
        match r {
            Some(Ok(Recorded::Binding(b))) => b.spelling(),
            other => panic!("not a binding: {other:?}"),
        }
    }

    #[test]
    fn a_chat_action_records_enter_or_an_arrow_alone_but_not_a_letter_nor_the_leader() {
        assert_eq!(bound(rec(Action::ChatSend, false, press(Key::Enter, Mods::default()), None)), "enter");
        assert_eq!(bound(rec(Action::ChatSend, false, press(Key::Down, Mods::default()), None)), "down");
        assert!(rec(Action::ChatSend, false, plain("j"), None).unwrap().is_err());
        assert!(rec(Action::ChatSend, false, plain(" "), None).unwrap().is_err());
        assert_eq!(bound(rec(Action::ChatSend, false, leader(), None)), "ctrl+space");
    }

    #[test]
    fn a_recorded_press_is_its_chord_unless_programs_need_the_key() {
        let chord = bound(rec(Action::Zoom, false, press(Key::Command('l'), ctrl(false, true)), Some(Code::KeyL)));
        assert_eq!(chord, "ctrl+alt+l");
        assert_eq!(bound(rec(Action::Zoom, false, press(Key::Function(5), Mods::default()), Some(Code::F5))), "f5");
        assert_eq!(bound(rec(Action::Zoom, false, press(Key::PageUp, Mods { shift: true, ..Mods::default() }), None)), "shift+pageup");
        assert!(rec(Action::Zoom, false, plain("j"), Some(Code::KeyJ)).unwrap().is_err());
        assert!(rec(Action::Zoom, false, press(Key::Text("J".into()), Mods { shift: true, ..Mods::default() }), Some(Code::KeyJ)).unwrap().is_err());
        assert!(rec(Action::Zoom, false, press(Key::Up, Mods::default()), None).unwrap().is_err());
        // A recorded chord presses its action.
        let map = Keymap::build(&json!({ "pane.zoom": chord }));
        assert_eq!(action_of(&map, &press(Key::Command('l'), ctrl(false, true))), Some(Action::Zoom));
    }

    #[test]
    fn the_leader_then_any_key_records_a_leader_sequence() {
        assert_eq!(rec(Action::Zoom, false, leader(), None), Some(Ok(Recorded::Leader)));
        assert_eq!(bound(rec(Action::Zoom, true, plain("m"), Some(Code::KeyM))), "leader+m");
        assert_eq!(bound(rec(Action::Zoom, true, press(Key::Up, Mods::default()), None)), "leader+up");
        // Recording the leader itself: Ctrl+Space is its new chord, a lone letter is refused.
        assert_eq!(bound(rec(Action::Leader, false, leader(), None)), "ctrl+space");
        assert!(rec(Action::Leader, false, plain("b"), None).unwrap().is_err());
        assert_eq!(bound(rec(Action::Leader, false, press(Key::Command('b'), ctrl(false, false)), Some(Code::KeyB))), "ctrl+b");
    }
}
