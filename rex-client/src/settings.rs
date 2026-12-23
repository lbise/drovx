pub mod interface;
pub mod recent_paths;
pub mod recorded;
pub mod shortcuts;
pub mod ssh;
pub mod terminal;
pub mod typography;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Links a saved host row to a record in a Rex server's shared host list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedLink {
    pub id: String,
    pub from: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Host {
    pub label: String,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote_control: bool,
    /// Whether a prompt-capable app may show this host's Lua questions.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub prompts: bool,
    #[serde(default)]
    pub collapsed: bool,
    /// The shell new terminals on this host start (`zsh`, `/bin/zsh`); none uses the server
    /// user's login shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Present when this host is linked to a record in a Rex server's shared host list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedLink>,
}

/// A tab this client keeps quiet: no activity word or progress bar on it and no desktop
/// notification from it. Local to this client; the server and other clients never see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutedTab {
    /// The saved host's endpoint.
    pub endpoint: String,
    pub session: String,
    /// The Rex window id, unique on its server.
    pub window: String,
}

/// The window corner in-app notices stack in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticePosition {
    #[default]
    TopRight,
    BottomRight,
}

/// The space and decorations around terminal panes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneDensity {
    Compact,
    #[default]
    Comfortable,
}

/// When a pane shows its header: its name, its program's activity and the Split, Zoom and
/// Close buttons. A value this version doesn't know reads as Auto.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneHeader {
    /// On every pane, a single one included, in either density.
    Always,
    /// Over the top of a pane while the pointer rests there; the terminal keeps its size.
    OnHover,
    Hidden,
    /// With the density: on the cards of a split or zoomed tab in Comfortable, never in
    /// Compact, and a single pane stays edge to edge.
    #[default]
    #[serde(other)]
    Auto,
}

/// What program activity shows in tabs and which changes become desktop notifications.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    pub show_in_tabs: bool,
    pub system_notifications: bool,
    /// Independent local sound channel; updates must never start making noise.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub play_sounds: bool,
    /// Notify when a background tab's programs move into each state.
    pub working: bool,
    pub blocked: bool,
    pub error: bool,
    pub done: bool,
    /// Pass on OSC 9 and OSC 777 notifications that programs send themselves.
    pub program_messages: bool,
}
impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            show_in_tabs: true,
            system_notifications: true,
            play_sounds: false,
            working: false,
            blocked: true,
            error: true,
            done: true,
            program_messages: true,
        }
    }
}

/// Whether the client checks for signed release metadata in the background.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    pub check: bool,
    pub install_automatically: bool,
}
impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            check: true,
            install_automatically: false,
        }
    }
}

/// Where downloaded files are saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadsConfig {
    /// The folder, absolute or starting with `~`, as the person wrote it. None is the XDG
    /// download folder (`xdg-user-dir DOWNLOAD`, else `~/Downloads`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

pub use crate::chrome_theme::ChromeTheme;

/// The terminal theme this client declares to the server, saved as `follow_server`,
/// `builtin_default`, `follow_chrome` or `named:<id>`. An id is a Ghostty theme's file name,
/// or a built-in theme's after `rex/`. A value this version doesn't know reads as Follow
/// server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TerminalThemeChoice {
    /// Declare nothing: panes show whatever colours the server gives them.
    #[default]
    FollowServer,
    /// Declare Rex's built-in colours.
    RexDefault,
    /// Declare the built-in theme paired with the chrome palette, whose background is the
    /// chrome's ground.
    FollowChrome,
    Named(String),
}
impl From<String> for TerminalThemeChoice {
    fn from(value: String) -> Self {
        match value.as_str() {
            "builtin_default" => Self::RexDefault,
            "follow_chrome" => Self::FollowChrome,
            _ => match value.strip_prefix("named:") {
                Some(id) if !id.is_empty() => Self::Named(id.to_owned()),
                _ => Self::FollowServer,
            },
        }
    }
}
impl From<TerminalThemeChoice> for String {
    fn from(choice: TerminalThemeChoice) -> Self {
        match choice {
            TerminalThemeChoice::FollowServer => "follow_server".into(),
            TerminalThemeChoice::RexDefault => "builtin_default".into(),
            TerminalThemeChoice::FollowChrome => "follow_chrome".into(),
            TerminalThemeChoice::Named(id) => format!("named:{id}"),
        }
    }
}

/// Local ordering of the Activity popup; not a server or notification preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityView {
    Session,
    #[default]
    #[serde(other)]
    Priority,
}

impl ActivityView {
    pub fn is_priority(&self) -> bool {
        *self == Self::Priority
    }
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hosts: Vec<Host>,
    /// Sync hosts read-only from this machine's Rex server (`hosts.list` / `hosts_changed`).
    /// Default on and omitted from `workspace.json` when true.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub sync_shared_hosts: bool,
    /// None follows the current hostname rather than persisting a snapshot of it.
    pub client_label: Option<String>,
    pub last_host: Option<String>,
    pub sessions: HashMap<String, String>,
    pub sidebar_width: f32,
    /// The sidebar was open when the app last saved, so it opens again at launch.
    pub sidebar_open: bool,
    /// The last non-maximized window size in window points, independent of interface zoom.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<[f32; 2]>,
    pub interface: interface::InterfaceConfig,
    pub vertical_tabs: bool,
    pub pane_density: PaneDensity,
    pub pane_header: PaneHeader,
    pub pane_padding: f32,
    /// The terminal font size in points.
    pub font_size: f32,
    /// What `font_size` counts. A file saved before sizes were points has no marker and held
    /// logical pixels; [`Self::load`] converts it once where the two differ.
    #[serde(default = "FontSizeUnit::unmarked")]
    pub font_size_unit: FontSizeUnit,
    pub terminal: terminal::TerminalConfig,
    pub font_family: String,
    pub font_fallbacks: Vec<String>,
    pub ui_scale: f32,
    pub notice_position: NoticePosition,
    pub notifications: NotificationsConfig,
    #[serde(skip_serializing_if = "ActivityView::is_priority")]
    pub activity_view: ActivityView,
    pub updates: UpdatesConfig,
    pub downloads: DownloadsConfig,
    #[serde(skip_serializing_if = "ssh::SshConfig::is_default")]
    pub ssh: ssh::SshConfig,
    /// Passed to `rex skill setup` as `--session-naming`, always explicitly.
    pub agent_session_naming: bool,
    pub chrome_theme: ChromeTheme,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub match_system_appearance: bool,
    #[serde(skip_serializing_if = "ChromeTheme::is_default")]
    pub dark_chrome_theme: ChromeTheme,
    #[serde(skip_serializing_if = "ChromeTheme::is_light_default")]
    pub light_chrome_theme: ChromeTheme,
    /// Seed from the manual theme only once, even when both slots are still defaults.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub appearance_slots_seeded: bool,
    pub terminal_theme: TerminalThemeChoice,
    /// The user picked a terminal theme themselves at least once, so choosing a chrome
    /// palette leaves it alone. Until then a palette brings its paired theme (Follow chrome).
    pub terminal_theme_chosen: bool,
    /// This client has declared a terminal theme to some server at least once. Rex keeps a
    /// client's last declaration per block across launches, so Follow server then resets
    /// eligible blocks to Rex's colours. Never cleared automatically.
    pub terminal_theme_declared: bool,
    /// Prefer foreground program and directory over shell-set titles. Display only.
    pub generated_titles: bool,
    /// Wait 10 s after a cancelled script prompt before another may auto-open.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub prompt_cancel_cooldown: bool,
    /// Tabs muted from their menu, until unmuted or closed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub muted_tabs: Vec<MutedTab>,
    /// Recently pasted paths on this computer, newest first per saved host endpoint.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub recent_paths: HashMap<String, Vec<recent_paths::RecentPath>>,
    /// Shortcuts recorded in Settings → Shortcuts: a keymap layer above `shortcut_file`.
    #[serde(skip_serializing_if = "recorded::Recorded::is_empty")]
    pub recorded_shortcuts: recorded::Recorded,
    /// Read-only sibling file, never serialized into workspace.json.
    #[serde(skip)]
    pub shortcut_file: shortcuts::Shortcuts,
    /// What this process last read or wrote, serialized. Another window may share the file,
    /// so [`Self::save_merged`] writes only the fields that changed here since then.
    #[serde(skip)]
    pub saved_base: SettingsBaseline,
}

/// What a [`Settings`] last read or wrote, opaque outside this module.
#[derive(Clone, Debug, Default)]
pub struct SettingsBaseline(Option<Map<String, Value>>);

/// The unit a saved `font_size` is in, saved beside it so its one-time conversion from
/// logical pixels to points never runs twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontSizeUnit {
    /// Logical pixels, what every file without the marker held.
    Px,
    /// Points, and any unit a newer version names: never converted.
    #[serde(other)]
    Pt,
}

impl FontSizeUnit {
    fn unmarked() -> Self {
        Self::Px
    }
}

const FONT_SIZE_UNIT: &str = "font_size_unit";

/// The file's unit says logical pixels: it has none, or `px`. Any other is left alone.
fn in_pixels(unit: Option<&Value>) -> bool {
    unit.is_none_or(|unit| unit.as_str() == Some("px"))
}

/// Converts a `font_size` saved in logical pixels to points at the 96 dpi reference, to the
/// nearest half point within the 8-48 pt range, and marks the file as points; true when it
/// did. Changes nothing where the file saved no size (the default applies), names another
/// unit, or `pixels_differ` is false (macOS, where a point is a logical pixel).
fn migrate_font_size(object: &mut Map<String, Value>, pixels_differ: bool) -> bool {
    if !pixels_differ || !in_pixels(object.get(FONT_SIZE_UNIT)) {
        return false;
    }
    let Some(px) = object.get("font_size").and_then(Value::as_f64) else {
        return false;
    };
    let pt = ((px * 72. / 96. * 2.).round() / 2.).clamp(8., 48.);
    object.insert("font_size".to_owned(), Value::from(pt));
    object.insert(FONT_SIZE_UNIT.to_owned(), Value::from("pt"));
    true
}

/// A settings file's object as read, before [`migrate_font_size`].
struct Unmigrated {
    object: Map<String, Value>,
    /// Its `font_size` was converted to points.
    converted: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            hosts: vec![Host {
                label: local_host_label(),
                endpoint: crate::transport::local_endpoint(),
                remote_control: false,
                prompts: true,
                collapsed: false,
                shell: None,
                shared: None,
            }],
            sync_shared_hosts: true,
            client_label: None,
            last_host: None,
            sessions: HashMap::new(),
            sidebar_width: 236.,
            sidebar_open: false,
            window_size: None,
            interface: interface::InterfaceConfig::default(),
            vertical_tabs: false,
            pane_density: PaneDensity::default(),
            pane_header: PaneHeader::default(),
            pane_padding: 8.,
            font_size: crate::platform::DEFAULT_FONT_SIZE,
            font_size_unit: FontSizeUnit::Pt,
            terminal: Default::default(),
            font_family: "JetBrainsMono Nerd Font".into(),
            font_fallbacks: Vec::new(),
            ui_scale: 1.,
            notice_position: NoticePosition::default(),
            notifications: NotificationsConfig::default(),
            activity_view: ActivityView::default(),
            updates: UpdatesConfig::default(),
            downloads: DownloadsConfig::default(),
            ssh: ssh::SshConfig::default(),
            agent_session_naming: false,
            chrome_theme: ChromeTheme::default(),
            match_system_appearance: false,
            dark_chrome_theme: ChromeTheme::Midnight,
            light_chrome_theme: ChromeTheme::light_default(),
            appearance_slots_seeded: false,
            terminal_theme: TerminalThemeChoice::default(),
            terminal_theme_chosen: false,
            terminal_theme_declared: false,
            generated_titles: false,
            prompt_cancel_cooldown: true,
            muted_tabs: Vec::new(),
            recent_paths: HashMap::new(),
            recorded_shortcuts: recorded::Recorded::default(),
            shortcut_file: shortcuts::Shortcuts::default(),
            saved_base: SettingsBaseline::default(),
        }
    }
}
impl Settings {
    pub fn client_label(&self) -> String {
        self.client_label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(hostname)
    }

    pub fn path() -> PathBuf {
        crate::platform::dirs::config().join("workspace.json")
    }
    pub fn load_default() -> Result<(Self, PathBuf)> {
        let path = Self::path();
        let settings = Self::load(&path)?;
        Ok((settings, path))
    }
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_for(path, crate::platform::PIXELS_ARE_NOT_POINTS)
    }
    /// [`Self::load`] where a logical pixel is a point (`pixels_differ` false) or is not.
    fn load_for(path: &Path, pixels_differ: bool) -> Result<Self> {
        let (mut settings, unmigrated) = Self::load_unbased(path, pixels_differ)?;
        let mut base = settings.to_object()?;
        let Some(Unmigrated { object, converted }) = unmigrated else {
            settings.saved_base = SettingsBaseline(Some(base));
            return Ok(settings);
        };
        // What the file holds, where it is not yet marked as points (or its size not yet
        // converted), so the next merged save writes the points and the marker.
        let mut as_on_disk = |key: &str| match object.get(key) {
            Some(value) => base.insert(key.to_owned(), value.clone()),
            None => base.remove(key),
        };
        if in_pixels(object.get(FONT_SIZE_UNIT)) {
            as_on_disk(FONT_SIZE_UNIT);
        }
        if converted {
            as_on_disk("font_size");
        }
        settings.saved_base = SettingsBaseline(Some(base));
        // A converted size is written now, so it holds if nothing else is saved; when this
        // fails (a read-only file still loads), the next save writes it.
        if converted && let Err(error) = settings.save_merged(path) {
            eprintln!("Could not save the terminal font size in points: {error:#}");
        }
        Ok(settings)
    }
    /// The settings, and the file's object as read, before its font size was converted.
    fn load_unbased(path: &Path, pixels_differ: bool) -> Result<(Self, Option<Unmigrated>)> {
        if !path.exists() {
            return Ok((
                Self {
                    shortcut_file: shortcuts::Shortcuts::load(path),
                    ..Self::default()
                },
                None,
            ));
        }
        let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)
            .with_context(|| format!("Unable to read {}", path.display()))?;
        let mut unmigrated = None;
        if let Value::Object(object) = &mut value {
            let before = object.clone();
            let converted = migrate_font_size(object, pixels_differ);
            unmigrated = Some(Unmigrated {
                object: before,
                converted,
            });
        }
        let mut settings: Self = serde_json::from_value(value.clone())
            .with_context(|| format!("Unable to read {}", path.display()))?;
        // Points already, read as such where a point is a logical pixel.
        settings.font_size_unit = FontSizeUnit::Pt;
        for host in &mut settings.hosts {
            if host.label.trim().is_empty() {
                host.label = if host.endpoint == crate::platform::local::default_socket_endpoint()
                    || host.endpoint == crate::transport::local_endpoint()
                {
                    local_host_label()
                } else {
                    endpoint_label(&host.endpoint)
                };
            }
            validate_host(&host.label, &host.endpoint)?;
        }
        ensure!(
            !settings.hosts.is_empty(),
            "workspace needs at least one host"
        );
        (settings.font_family, settings.font_fallbacks) =
            normalize_font_preferences(&settings.font_family, &settings.font_fallbacks)?;
        settings.font_size = settings.font_size.clamp(8., 48.);
        settings.pane_padding = settings.pane_padding.clamp(0., 32.);
        settings.interface.normalize();
        settings.normalize_recent_paths();
        settings.sidebar_width = settings.sidebar_width.clamp(200., 360.);
        settings.ui_scale = normalize_ui_scale(settings.ui_scale);
        // Import before the first save loses nivox's unknown keybindings field.
        let imported = shortcuts::import_nivox(&value, &shortcuts::Shortcuts::path(path));
        settings.shortcut_file = shortcuts::Shortcuts::load(path);
        match imported {
            Ok(count) => settings.shortcut_file.imported = count,
            Err(error) => settings
                .shortcut_file
                .problem(format!("Unable to import nivox shortcuts: {error}")),
        }
        Ok((settings, unmigrated))
    }
    /// A full, untracked write of every field, replacing whatever the file holds, for
    /// fixtures and standalone files. It does not advance the baseline [`Self::save_merged`]
    /// diffs against.
    pub fn save(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_locked(path, || Ok(bytes))
    }

    /// Writes what changed in this process since it loaded or last saved, over what the file
    /// holds now, so another window's changes to other fields (or keys this version doesn't
    /// know) survive, then advances the baseline. With no baseline, or a file that is missing
    /// or not a JSON object, it writes every field; a file that can't be read is an error.
    pub fn save_merged(&mut self, path: &Path) -> Result<()> {
        let next = self.to_object()?;
        write_locked(path, || {
            let disk = read_object(path)?;
            if let Some(base) = &self.saved_base.0
                && let Some(mut disk) = disk
            {
                merge_settings(&mut disk, base, &next)?;
                return Ok(serde_json::to_vec_pretty(&disk)?);
            }
            Ok(serde_json::to_vec_pretty(self)?)
        })?;
        // The baseline is what this process wanted, not the merge: a later save would
        // otherwise see another window's change as one to undo.
        self.saved_base = SettingsBaseline(Some(next));
        Ok(())
    }

    /// Takes these top-level fields' current values as already saved, for values derived at
    /// startup rather than chosen, so the next [`Self::save_merged`] leaves them alone.
    pub fn rebase(&mut self, keys: &[&str]) -> Result<()> {
        let now = self.to_object()?;
        if let Some(base) = &mut self.saved_base.0 {
            for key in keys {
                match now.get(*key) {
                    Some(value) => base.insert((*key).to_owned(), value.clone()),
                    None => base.remove(*key),
                };
            }
        }
        Ok(())
    }

    /// Through text, as the file has it: `to_value` widens an `f32` 1.2 to 1.2000000476837158.
    fn to_object(&self) -> Result<Map<String, Value>> {
        match serde_json::from_slice(&serde_json::to_vec(self)?)? {
            Value::Object(map) => Ok(map),
            _ => anyhow::bail!("settings did not serialize to an object"),
        }
    }
}

/// The file's current object; none when it is missing, not JSON or not an object, which a
/// full write replaces. Any other read failure is an error, never a reason to overwrite.
fn read_object(path: &Path) -> Result<Option<Map<String, Value>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(match serde_json::from_slice(&bytes) {
            Ok(Value::Object(map)) => Some(map),
            _ => None,
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Unable to read {}", path.display())),
    }
}

/// What makes a list item the same one across windows; none for an item it can't key.
type Identity = fn(&Value) -> Option<Value>;

/// Lists merged item by item: `hosts` by endpoint, so another window's consent changes stay,
/// and `muted_tabs` by endpoint and window, as `Workspace::tab_muted` matches them.
const KEYED_LISTS: [(&str, Identity); 2] = [
    ("hosts", |host| {
        host.get("endpoint").filter(|e| e.is_string()).cloned()
    }),
    ("muted_tabs", |tab| {
        let field = |name| tab.get(name).filter(|v| v.is_string()).cloned();
        Some(Value::Array(vec![field("endpoint")?, field("window")?]))
    }),
];

fn merge_settings(
    disk: &mut Map<String, Value>,
    base: &Map<String, Value>,
    next: &Map<String, Value>,
) -> Result<()> {
    let (mut base, mut next) = (base.clone(), next.clone());
    for (key, identity) in KEYED_LISTS {
        let (old, new) = (base.remove(key), next.remove(key));
        if old == new {
            continue;
        }
        // `load` reads a file without hosts as the default local host.
        if key == "hosts"
            && !disk.contains_key(key)
            && let Ok(hosts) = serde_json::to_value(Settings::default().hosts)
        {
            disk.insert(key.to_owned(), hosts);
        }
        match merge_list(disk, key, old.as_ref(), new.as_ref(), identity) {
            Listed::Merged => {}
            // Writing this window's hosts whole could bring back consent another window
            // revoked, so a hand-edited list two hosts share an endpoint in is not saved.
            Listed::Ambiguous if key == "hosts" => {
                anyhow::bail!("Unable to merge saved hosts with duplicate or missing endpoints")
            }
            Listed::Ambiguous | Listed::Replace => {
                match new {
                    Some(value) => disk.insert(key.to_owned(), value),
                    None => disk.remove(key),
                };
            }
        }
    }
    merge_object(disk, &base, &next);
    // History off anywhere means none on disk, whoever turned it off and whatever a stale
    // window still holds.
    if disk
        .get("terminal")
        .and_then(|terminal| terminal.get("show_recent_paths"))
        == Some(&Value::Bool(false))
    {
        disk.remove("recent_paths");
    }
    Ok(())
}

enum Listed {
    Merged,
    /// For the caller to write this window's list.
    Replace,
    /// An item in this window's lists or the file's has no identity or a repeated one.
    Ambiguous,
}

/// Merges one list by item identity: drops what this window removed, merges the fields it
/// changed into the file's copy, adds what it added after its predecessor, and keeps the rest
/// of the file's items in their order.
fn merge_list(
    disk: &mut Map<String, Value>,
    key: &str,
    base: Option<&Value>,
    next: Option<&Value>,
    identity: Identity,
) -> Listed {
    fn keyed(list: Option<&Value>, identity: Identity) -> Option<Vec<(Value, &Value)>> {
        let items = match list {
            None => return Some(Vec::new()),
            Some(Value::Array(items)) => items,
            Some(_) => return None,
        };
        let mut keyed: Vec<(Value, &Value)> = Vec::new();
        for item in items {
            let id = identity(item)?;
            if keyed.iter().any(|(seen, _)| *seen == id) {
                return None;
            }
            keyed.push((id, item));
        }
        Some(keyed)
    }
    fn find<'a>(list: &[(Value, &'a Value)], id: &Value) -> Option<&'a Value> {
        list.iter()
            .find(|(seen, _)| seen == id)
            .map(|(_, item)| *item)
    }
    if disk.get(key).is_some_and(|list| !list.is_array()) {
        return Listed::Replace;
    }
    let (Some(base), Some(next), Some(on_disk)) = (
        keyed(base, identity),
        keyed(next, identity),
        keyed(disk.get(key), identity),
    ) else {
        return Listed::Ambiguous;
    };
    let unmerged: Vec<Value> = on_disk.iter().map(|(_, item)| (*item).clone()).collect();
    let mut merged: Vec<(Value, Value)> = Vec::new();
    for (id, item) in on_disk {
        let mut item = item.clone();
        match (find(&base, &id), find(&next, &id)) {
            (Some(_), None) => continue,
            (old, Some(new)) if old != Some(new) => match (old, new, &mut item) {
                (Some(Value::Object(old)), Value::Object(new), Value::Object(item)) => {
                    merge_fields(item, old, new)
                }
                (None, Value::Object(new), Value::Object(item)) => {
                    merge_fields(item, &Map::new(), new)
                }
                _ => item = new.clone(),
            },
            _ => {}
        }
        merged.push((id, item));
    }
    for (index, (id, item)) in next.iter().enumerate() {
        if find(&base, id).is_some() || merged.iter().any(|(seen, _)| seen == id) {
            continue;
        }
        let at = next[..index]
            .iter()
            .rev()
            .find_map(|(before, _)| merged.iter().position(|(seen, _)| seen == before))
            .map_or(0, |position| position + 1);
        merged.insert(at, (id.clone(), (*item).clone()));
    }
    let merged: Vec<Value> = merged.into_iter().map(|(_, item)| item).collect();
    if merged.is_empty() {
        // A file needs a host. When two windows removed different ones, the file's list is
        // the one with current consent; this window's would bring back a host removed there.
        // `muted_tabs` is omitted when empty.
        if key != "hosts" {
            disk.remove(key);
            return Listed::Merged;
        }
        if unmerged.is_empty() {
            return Listed::Replace;
        }
        disk.insert(key.to_owned(), Value::Array(unmerged));
        return Listed::Merged;
    }
    disk.insert(key.to_owned(), Value::Array(merged));
    Listed::Merged
}

/// One level of [`merge_object`], for list items: a host's `shared` link is one value, never
/// one window's `id` with another's `from`.
fn merge_fields(
    disk: &mut Map<String, Value>,
    base: &Map<String, Value>,
    next: &Map<String, Value>,
) {
    for (key, value) in next {
        if base.get(key) != Some(value) {
            disk.insert(key.clone(), value.clone());
        }
    }
    for key in base.keys().filter(|key| !next.contains_key(*key)) {
        disk.remove(key);
    }
}

/// Applies this process's changes from `base` to `next` onto `disk`. A key whose value is the
/// same in both is someone else's to change; one gone from `next` was reset to an omitted
/// default and leaves `disk`; objects merge key by key, so an object this window empties or
/// changes keeps the keys another window added and doesn't bring back ones it removed.
fn merge_object(
    disk: &mut Map<String, Value>,
    base: &Map<String, Value>,
    next: &Map<String, Value>,
) {
    for (key, value) in next {
        let old = base.get(key);
        if old == Some(value) {
            continue;
        }
        match (old, value, disk.get_mut(key)) {
            (None, Value::Object(next), Some(Value::Object(disk))) => {
                merge_object(disk, &Map::new(), next)
            }
            (Some(Value::Object(base)), Value::Object(next), Some(Value::Object(disk))) => {
                merge_object(disk, base, next)
            }
            (Some(Value::Object(base)), Value::Object(next), None) => {
                let mut delta = Map::new();
                merge_object(&mut delta, base, next);
                if !delta.is_empty() {
                    disk.insert(key.clone(), Value::Object(delta));
                }
            }
            _ => {
                disk.insert(key.clone(), value.clone());
            }
        }
    }
    for (key, old) in base.iter().filter(|(key, _)| !next.contains_key(*key)) {
        if let (Value::Object(old), Some(Value::Object(current))) = (old, disk.get_mut(key)) {
            merge_object(current, old, &Map::new());
            if !current.is_empty() {
                continue;
            }
        }
        disk.remove(key);
    }
}

/// Writes `path` atomically while holding an exclusive lock on a sibling `.lock` file, so two
/// processes never interleave a read-merge-write or share a temporary file. Where the
/// filesystem has no locks it writes unlocked: the rename still never leaves a torn file, but
/// two windows' merges can then race.
fn write_locked(path: &Path, contents: impl FnOnce() -> Result<Vec<u8>>) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .context("settings path has no file name")?
        .to_string_lossy()
        .into_owned();
    // The lock file stays: removing it would let a newcomer lock a fresh file while an
    // older writer still holds the unlinked one.
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path.with_file_name(format!("{name}.lock")))?;
    if let Err(error) = lock.lock()
        && error.kind() != std::io::ErrorKind::Unsupported
    {
        return Err(error).context("Unable to lock preferences");
    }
    let bytes = contents()?;
    let mut attempts = 0;
    let (temporary, mut file) = loop {
        let temporary = path.with_file_name(format!(
            "{name}.{}.{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempts < 64 => {
                attempts += 1;
            }
            Err(error) => return Err(error.into()),
        }
    };
    // Only a file this call created is ever removed.
    let written = file.write_all(&bytes);
    drop(file);
    let written = written.and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written?;
    drop(lock);
    Ok(())
}

pub fn hostname() -> String {
    hostname_label(&gethostname::gethostname().to_string_lossy())
}

pub fn local_host_label() -> String {
    local_host_label_from(&gethostname::gethostname().to_string_lossy())
}

fn local_host_label_from(name: &str) -> String {
    host_label_or(name, "Local")
}

fn hostname_label(name: &str) -> String {
    host_label_or(name, "Rex Rune")
}

fn host_label_or(name: &str, fallback: &str) -> String {
    let name = name.trim();
    if name.is_empty() { fallback } else { name }.to_owned()
}

pub fn parse_font_family(family: &str) -> std::result::Result<String, String> {
    let family = family.trim();
    if family.is_empty() || family.chars().any(|c| c.is_control() || c == ',') {
        return Err("Enter one font family name, without commas or control characters.".into());
    }
    Ok(family.to_owned())
}

pub fn normalize_font_preferences(
    family: &str,
    fallbacks: &[String],
) -> Result<(String, Vec<String>)> {
    let family = parse_font_family(family).map_err(anyhow::Error::msg)?;
    let mut names: Vec<String> = Vec::new();
    for fallback in fallbacks {
        let fallback = parse_font_family(fallback).map_err(anyhow::Error::msg)?;
        if !fallback.eq_ignore_ascii_case(&family)
            && !names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&fallback))
        {
            names.push(fallback);
        }
    }
    Ok((family, names))
}

pub fn normalize_ui_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        (scale * 10.).round().clamp(7., 15.) / 10.
    } else {
        1.
    }
}
pub fn validate_host(label: &str, endpoint: &str) -> Result<()> {
    ensure!(!label.trim().is_empty(), "Enter a host name");
    if let Some(path) = endpoint.strip_prefix("unix://") {
        ensure!(path.starts_with('/'), "Unix socket paths must be absolute");
    } else if crate::ssh::Target::parse(endpoint)?.is_none() {
        let url =
            url::Url::parse(endpoint).context("Use an https://, ssh:// or unix:// endpoint")?;
        ensure!(
            matches!(url.scheme(), "https" | "http" | "ws" | "wss") && url.host_str().is_some(),
            "Use an https://, ssh:// or unix:// endpoint"
        );
    }
    Ok(())
}

/// A name for a host from its endpoint alone: the machine for a URL or SSH target, the socket
/// path otherwise.
pub fn endpoint_label(endpoint: &str) -> String {
    let endpoint = endpoint.trim();
    if endpoint.is_empty() {
        return "Host".into();
    }
    if let Ok(Some(target)) = crate::ssh::Target::parse(endpoint) {
        return target.host;
    }
    if !endpoint.starts_with("unix://")
        && let Ok(url) = url::Url::parse(endpoint)
        && let Some(host) = url.host_str().filter(|h| !h.is_empty())
    {
        return host.to_owned();
    }
    endpoint.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_host_labels_trim_and_fall_back_when_blank() {
        assert_eq!(local_host_label_from(""), "Local");
        assert_eq!(local_host_label_from("  \n "), "Local");
        assert_eq!(local_host_label_from("fedora\n"), "fedora");
    }

    #[test]
    fn load_repairs_blank_saved_host_labels_but_still_validates_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut saved = serde_json::json!({
            "hosts": [
                {"label": "", "endpoint": crate::platform::local::default_socket_endpoint()},
                {"label": "", "endpoint": "ssh://user@example.ac.in"},
                {"label": " \t ", "endpoint": "https://other.example"}
            ]
        });
        std::fs::write(&path, saved.to_string()).unwrap();
        let settings = Settings::load(&path).unwrap();
        assert_eq!(settings.hosts[0].label, local_host_label());
        assert_eq!(settings.hosts[1].label, "example.ac.in");
        assert_eq!(settings.hosts[2].label, "other.example");

        for invalid in [" ", "foo:///bar"] {
            saved["hosts"][1]["endpoint"] = serde_json::json!(invalid);
            std::fs::write(&path, saved.to_string()).unwrap();
            assert_eq!(
                Settings::load(&path).err().unwrap().to_string(),
                "Use an https://, ssh:// or unix:// endpoint"
            );
        }
        assert_eq!(
            validate_host("", "https://box").unwrap_err().to_string(),
            "Enter a host name"
        );
    }

    #[test]
    fn endpoint_labels_ignore_surrounding_space_and_fall_back_when_blank() {
        assert_eq!(endpoint_label(""), "Host");
        assert_eq!(endpoint_label(" \t\n "), "Host");
        assert_eq!(endpoint_label("foo:///bar"), "foo:///bar");
        assert_eq!(
            endpoint_label(" ssh://user@example.ac.in\n"),
            "example.ac.in"
        );
    }

    #[test]
    fn pane_padding_defaults_clamps_and_round_trips_zero() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.pane_padding, 8.);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rex-padding-settings.json");
        for (padding, expected) in [(-1., 0.), (0., 0.), (12., 12.), (100., 32.)] {
            Settings {
                pane_padding: padding,
                ..Settings::default()
            }
            .save(&path)
            .unwrap();
            assert_eq!(Settings::load(&path).unwrap().pane_padding, expected);
        }
    }

    #[test]
    fn font_preferences_survive_a_save_and_reload() {
        let json = serde_json::json!({
            "font_family": "TX02 Nerd Font Mono",
            "font_fallbacks": ["Noto Sans CJK JP", "Noto Color Emoji"]
        });
        let settings: Settings = serde_json::from_value(json.clone()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rex-font-settings.json");
        settings.save(&path).unwrap();
        let saved = serde_json::to_value(Settings::load(&path).unwrap()).unwrap();
        assert_eq!(saved["font_family"], json["font_family"]);
        assert_eq!(saved["font_fallbacks"], json["font_fallbacks"]);
    }

    #[test]
    fn font_preferences_default_normalize_and_reject_invalid_names() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.font_family, "JetBrainsMono Nerd Font");
        assert!(old.font_fallbacks.is_empty());
        let (family, fallbacks) = normalize_font_preferences(
            "  IBM Plex Mono  ",
            &[
                "Noto Sans CJK JP".into(),
                " noto sans cjk jp ".into(),
                "IBM Plex Mono".into(),
            ],
        )
        .unwrap();
        assert_eq!(family, "IBM Plex Mono");
        assert_eq!(fallbacks, ["Noto Sans CJK JP"]);
        for invalid in ["", "   ", "bad\nname", "two,families"] {
            assert!(
                normalize_font_preferences(invalid, &[]).is_err(),
                "{invalid:?}"
            );
            assert!(normalize_font_preferences("IBM Plex Mono", &[invalid.into()]).is_err());
        }
        assert!(normalize_font_preferences("IBM Plex Mono", &[]).is_ok());
    }

    #[test]
    fn client_label_follows_hostname_unless_explicit_and_loads_existing_strings() {
        for json in [r#"{}"#, r#"{"client_label":null}"#] {
            let settings: Settings = serde_json::from_str(json).unwrap();
            assert!(settings.client_label.is_none());
            assert_eq!(settings.client_label(), hostname());
            let saved = serde_json::to_value(&settings).unwrap();
            assert!(
                saved["client_label"].is_null(),
                "saving must not freeze the hostname"
            );
        }
        let settings: Settings = serde_json::from_str(r#"{"client_label":"My laptop"}"#).unwrap();
        assert_eq!(settings.client_label.as_deref(), Some("My laptop"));
        assert_eq!(settings.client_label(), "My laptop");
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(saved["client_label"], "My laptop");
        // Old files with an empty label still load and get a usable default.
        let empty: Settings = serde_json::from_str(r#"{"client_label":""}"#).unwrap();
        assert_eq!(empty.client_label(), hostname());
        assert_eq!(
            hostname(),
            hostname_label(&gethostname::gethostname().to_string_lossy())
        );
        assert_eq!(hostname_label("  workstation\n"), "workstation");
        assert_eq!(hostname_label(""), "Rex Rune");
        assert_eq!(hostname_label(" \n "), "Rex Rune");
    }

    #[test]
    fn older_files_load_and_the_notice_corner_round_trips() {
        let old: Settings = serde_json::from_str(
            r#"{"hosts":[{"label":"a","endpoint":"unix:///run/rex.sock"}],"font_size":14}"#,
        )
        .unwrap();
        assert!(!old.hosts[0].remote_control);
        assert!(old.client_label.is_none());
        assert_eq!(old.client_label(), hostname());
        assert!(
            serde_json::to_value(&old).unwrap()["hosts"][0]
                .get("remote_control")
                .is_none()
        );
        assert_eq!(old.notice_position, NoticePosition::TopRight);
        assert_eq!(old.notifications, NotificationsConfig::default());
        let partial: Settings =
            serde_json::from_str(r#"{"notifications":{"done":false}}"#).unwrap();
        assert!(!partial.notifications.done && partial.notifications.blocked);
        let mut s = old;
        s.notice_position = NoticePosition::BottomRight;
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["notice_position"], "bottom_right");
        let back: Settings = serde_json::from_value(json).unwrap();
        assert_eq!(back.notice_position, NoticePosition::BottomRight);
    }

    #[test]
    fn generated_titles_default_off_for_old_files_and_round_trip() {
        let old: Settings =
            serde_json::from_str(r#"{"font_size":17,"vertical_tabs":true}"#).unwrap();
        assert!(!old.generated_titles);
        assert_eq!(old.font_size, 17.);
        assert!(old.vertical_tabs);
        for generated_titles in [true, false] {
            let settings = Settings {
                generated_titles,
                ..Settings::default()
            };
            let saved = serde_json::to_value(&settings).unwrap();
            assert_eq!(saved["generated_titles"], generated_titles);
            let back: Settings = serde_json::from_value(saved).unwrap();
            assert_eq!(back.generated_titles, generated_titles);
        }
    }

    #[test]
    fn the_terminal_theme_round_trips_and_unknown_values_follow_the_server() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.terminal_theme, TerminalThemeChoice::FollowServer);
        assert!(!old.terminal_theme_declared && !old.terminal_theme_chosen);
        for (choice, saved) in [
            (TerminalThemeChoice::FollowServer, "follow_server"),
            (TerminalThemeChoice::RexDefault, "builtin_default"),
            (TerminalThemeChoice::FollowChrome, "follow_chrome"),
            (
                TerminalThemeChoice::Named("rex/midnight".into()),
                "named:rex/midnight",
            ),
            (
                TerminalThemeChoice::Named("Catppuccin Mocha".into()),
                "named:Catppuccin Mocha",
            ),
        ] {
            let s = Settings {
                terminal_theme: choice.clone(),
                ..Settings::default()
            };
            let json = serde_json::to_value(&s).unwrap();
            assert_eq!(json["terminal_theme"], saved);
            let back: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(back.terminal_theme, choice);
        }
        for unknown in ["follow_wallpaper", "named:", "Catppuccin Mocha"] {
            let s: Settings =
                serde_json::from_value(serde_json::json!({ "terminal_theme": unknown })).unwrap();
            assert_eq!(
                s.terminal_theme,
                TerminalThemeChoice::FollowServer,
                "{unknown}"
            );
        }
    }

    #[test]
    fn pane_density_defaults_to_comfortable_and_round_trips() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.pane_density, PaneDensity::Comfortable);
        for (density, saved) in [
            (PaneDensity::Compact, "compact"),
            (PaneDensity::Comfortable, "comfortable"),
        ] {
            let settings = Settings {
                pane_density: density,
                ..Settings::default()
            };
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["pane_density"], saved);
            let back: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(back.pane_density, density);
        }
    }

    #[test]
    fn the_downloads_directory_defaults_to_none_and_round_trips() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.downloads.directory, None);
        assert!(
            serde_json::to_value(&old).unwrap()["downloads"]
                .get("directory")
                .is_none(),
            "an unset folder is not written"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rex-downloads-settings.json");
        for directory in [Some("~/Downloads/rex"), Some("/srv/files"), None] {
            let mut settings = Settings::default();
            settings.downloads.directory = directory.map(str::to_owned);
            settings.save(&path).unwrap();
            let saved = std::fs::read_to_string(&path).unwrap();
            assert_eq!(saved.contains("\"directory\""), directory.is_some());
            assert_eq!(
                Settings::load(&path)
                    .unwrap()
                    .downloads
                    .directory
                    .as_deref(),
                directory
            );
        }
        std::fs::write(&path, r#"{"downloads":{"directory":"/a/b"}}"#).unwrap();
        assert_eq!(
            Settings::load(&path)
                .unwrap()
                .downloads
                .directory
                .as_deref(),
            Some("/a/b"),
            "the key is downloads.directory"
        );
    }

    #[test]
    fn pane_header_defaults_to_auto_round_trips_and_reads_an_unknown_value_as_auto() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.pane_header, PaneHeader::Auto);
        for (header, saved) in [
            (PaneHeader::Auto, "auto"),
            (PaneHeader::Always, "always"),
            (PaneHeader::OnHover, "on_hover"),
            (PaneHeader::Hidden, "hidden"),
        ] {
            let settings = Settings {
                pane_header: header,
                ..Settings::default()
            };
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["pane_header"], saved);
            let back: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(back.pane_header, header);
        }
        let newer: Settings =
            serde_json::from_value(serde_json::json!({ "pane_header": "on_focus" })).unwrap();
        assert_eq!(newer.pane_header, PaneHeader::Auto);
    }

    #[test]
    fn host_prompts_default_to_true_and_only_opt_out_is_saved() {
        let original = serde_json::json!({
            "label": "test", "endpoint": "https://rex.example", "collapsed": false
        });
        let mut host: Host = serde_json::from_value(original.clone()).unwrap();
        assert!(host.prompts);
        assert!(!host.remote_control);
        assert_eq!(serde_json::to_value(&host).unwrap(), original);

        host.prompts = false;
        let persisted = serde_json::to_value(&host).unwrap();
        assert_eq!(persisted["prompts"], false);
        assert!(!serde_json::from_value::<Host>(persisted).unwrap().prompts);

        let mut explicit_true = original.clone();
        explicit_true["prompts"] = true.into();
        let host: Host = serde_json::from_value(explicit_true).unwrap();
        assert!(host.prompts);
        assert_eq!(serde_json::to_value(host).unwrap(), original);
    }

    #[test]
    fn updates_check_defaults_to_true_and_round_trips() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.updates.check);
        assert!(!old.updates.install_automatically);
        let old: UpdatesConfig = serde_json::from_str(r#"{"check":true}"#).unwrap();
        assert!(!old.install_automatically);
        for automatic in [false, true] {
            let config = UpdatesConfig {
                install_automatically: automatic,
                ..UpdatesConfig::default()
            };
            let back: UpdatesConfig =
                serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
            assert_eq!(back.install_automatically, automatic);
        }
        for check in [false, true] {
            let settings = Settings {
                updates: UpdatesConfig {
                    check,
                    ..UpdatesConfig::default()
                },
                ..Settings::default()
            };
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["updates"]["check"], check);
            let back: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(back.updates.check, check);
        }
    }

    #[test]
    fn the_chrome_theme_round_trips_and_unknown_values_are_midnight() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.chrome_theme, ChromeTheme::Midnight);
        for (chrome, saved) in [
            (ChromeTheme::Midnight, "midnight"),
            (ChromeTheme::RosePine, "rose_pine"),
            (ChromeTheme::RosePineMoon, "rose_pine_moon"),
            (ChromeTheme::GruvboxDark, "gruvbox_dark"),
        ] {
            let s = Settings {
                chrome_theme: chrome.clone(),
                terminal_theme_chosen: true,
                ..Settings::default()
            };
            let json = serde_json::to_value(&s).unwrap();
            assert_eq!(json["chrome_theme"], saved);
            let back: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(back.chrome_theme, chrome);
            assert!(back.terminal_theme_chosen);
        }
        let s: Settings =
            serde_json::from_value(serde_json::json!({ "chrome_theme": "solarized_light" }))
                .unwrap();
        assert_eq!(s.chrome_theme, ChromeTheme::Midnight);
    }

    #[test]
    fn hosts_take_https_ssh_and_unix_endpoints() {
        for ok in [
            "https://box.tail1234.ts.net",
            "http://box:8080",
            "ssh://me@box.tail1234.ts.net",
            "ssh://box:2222",
            "ssh://ops@box/run/rex/server.sock",
            "unix:///run/user/1000/rex/server.sock",
        ] {
            validate_host("box", ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        for (bad, words) in [
            ("ftp://box", "https://, ssh:// or unix://"),
            ("box", "https://, ssh:// or unix://"),
            ("ssh://", "ssh://user@host"),
            ("ssh://box/", "absolute socket path"),
            ("ssh://box/a b.sock", "ssh://user@host"),
            ("unix://relative.sock", "absolute"),
        ] {
            let error = validate_host("box", bad).unwrap_err().to_string();
            assert!(error.contains(words), "{bad}: {error}");
        }
        assert!(validate_host("  ", "https://box").is_err());
        assert_eq!(
            endpoint_label("ssh://me@box.tail1234.ts.net"),
            "box.tail1234.ts.net"
        );
        assert_eq!(
            endpoint_label("https://box.tail1234.ts.net:8443"),
            "box.tail1234.ts.net"
        );
        assert_eq!(
            endpoint_label("unix:///tmp/rex.sock"),
            "unix:///tmp/rex.sock"
        );
    }

    #[test]
    fn shared_host_settings_default_omit_and_round_trip() {
        let old: Settings =
            serde_json::from_str(r#"{"hosts":[{"label":"a","endpoint":"unix:///run/rex.sock"}]}"#)
                .unwrap();
        assert!(old.sync_shared_hosts);
        assert_eq!(old.hosts[0].shared, None);
        let default_json = serde_json::to_value(&old).unwrap();
        assert!(
            default_json.get("sync_shared_hosts").is_none(),
            "sync_shared_hosts is omitted when default true"
        );
        assert!(
            default_json["hosts"][0].get("shared").is_none(),
            "shared link is omitted when None"
        );

        let mut modified = old;
        modified.sync_shared_hosts = false;
        modified.hosts[0].shared = Some(SharedLink {
            id: "host:0199abcd-1234-7abc-8def-0123456789ab".into(),
            from: "unix:///run/user/1000/rex/server.sock".into(),
        });
        let saved = serde_json::to_value(&modified).unwrap();
        assert_eq!(saved["sync_shared_hosts"], false);
        assert_eq!(
            saved["hosts"][0]["shared"]["id"],
            "host:0199abcd-1234-7abc-8def-0123456789ab"
        );
        let back: Settings = serde_json::from_value(saved).unwrap();
        assert!(!back.sync_shared_hosts);
        assert_eq!(back.hosts[0].shared, modified.hosts[0].shared);
    }

    fn on_disk(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn prompt_cancel_cooldown_defaults_on_and_round_trips() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(settings.prompt_cancel_cooldown);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");

        settings.prompt_cancel_cooldown = false;
        settings.save(&path).unwrap();
        let mut settings = Settings::load(&path).unwrap();
        assert!(!settings.prompt_cancel_cooldown);
        assert_eq!(on_disk(&path)["prompt_cancel_cooldown"], false);

        settings.prompt_cancel_cooldown = true;
        settings.save(&path).unwrap();
        assert!(Settings::load(&path).unwrap().prompt_cancel_cooldown);
        assert!(on_disk(&path).get("prompt_cancel_cooldown").is_none());
    }

    #[test]
    fn merged_prompt_cancel_cooldown_reset_omits_key_and_keeps_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        std::fs::write(&path, r#"{"from_the_future":{"x":1}}"#).unwrap();
        let mut settings = Settings::load(&path).unwrap();
        settings.prompt_cancel_cooldown = false;
        settings.save_merged(&path).unwrap();
        let mut settings = Settings::load(&path).unwrap();
        assert!(!settings.prompt_cancel_cooldown);
        assert_eq!(on_disk(&path)["prompt_cancel_cooldown"], false);

        let mut other = Settings::load(&path).unwrap();
        other.sidebar_open = true;
        other.save_merged(&path).unwrap();

        settings.prompt_cancel_cooldown = true;
        settings.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert!(saved.get("prompt_cancel_cooldown").is_none());
        assert_eq!(saved["from_the_future"], json!({"x": 1}));
        let reloaded = Settings::load(&path).unwrap();
        assert!(reloaded.prompt_cancel_cooldown);
        assert!(reloaded.sidebar_open);
    }

    #[test]
    fn a_stale_window_saving_keeps_another_windows_theme() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        Settings {
            chrome_theme: ChromeTheme::from_id("ghostty:Iceberg Dark"),
            ..Settings::default()
        }
        .save(&path)
        .unwrap();
        let mut a = Settings::load(&path).unwrap();
        let mut b = Settings::load(&path).unwrap();

        b.chrome_theme = ChromeTheme::from_id("s2-dark");
        b.save_merged(&path).unwrap();
        a.sessions
            .insert("unix:///run/rex.sock".into(), "work".into());
        a.save_merged(&path).unwrap();
        a.window_size = Some([1200., 800.]);
        a.save_merged(&path).unwrap();

        let saved = on_disk(&path);
        assert_eq!(saved["chrome_theme"], "s2-dark");
        assert_eq!(saved["sessions"]["unix:///run/rex.sock"], "work");
        assert_eq!(saved["window_size"], json!([1200., 800.]));
        assert_eq!(Settings::load(&path).unwrap().chrome_theme.id(), "s2-dark");

        a.chrome_theme = ChromeTheme::Midnight;
        a.save_merged(&path).unwrap();
        assert_eq!(on_disk(&path)["chrome_theme"], "midnight");
    }

    #[test]
    fn nested_changes_from_two_windows_both_survive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut a = Settings::load(&path).unwrap();
        let mut b = Settings::load(&path).unwrap();
        a.interface.tab_numbers = true;
        a.save_merged(&path).unwrap();
        b.interface.pane_padding_vertical = Some(12.);
        b.save_merged(&path).unwrap();
        let saved = Settings::load(&path).unwrap();
        assert!(saved.interface.tab_numbers);
        assert_eq!(saved.interface.pane_padding_vertical, Some(12.));

        let mut disk = json!({"ssh": {"agent": "one"}, "kept": 1})
            .as_object()
            .cloned()
            .unwrap();
        let next = json!({"ssh": {"other": true}})
            .as_object()
            .cloned()
            .unwrap();
        merge_object(&mut disk, &Map::new(), &next);
        assert_eq!(
            Value::Object(disk),
            json!({"ssh": {"agent": "one", "other": true}, "kept": 1}),
            "an object this window first adds joins the one another window added"
        );
    }

    #[test]
    fn a_reset_to_an_omitted_default_leaves_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut a = Settings::load(&path).unwrap();
        a.match_system_appearance = true;
        a.save_merged(&path).unwrap();
        let mut b = Settings::load(&path).unwrap();
        assert!(b.match_system_appearance);
        b.match_system_appearance = false;
        b.save_merged(&path).unwrap();
        assert!(on_disk(&path).get("match_system_appearance").is_none());
        assert!(!Settings::load(&path).unwrap().match_system_appearance);
    }

    #[test]
    fn keys_from_a_newer_version_survive_a_merged_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        Settings::default().save(&path).unwrap();
        let mut saved = on_disk(&path);
        saved["from_the_future"] = json!({"x": 1});
        std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        let mut a = Settings::load(&path).unwrap();
        a.ui_scale = 1.3;
        a.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert_eq!(saved["from_the_future"], json!({"x": 1}));
        assert_eq!(saved["ui_scale"], 1.3);
    }

    #[test]
    fn a_missing_or_corrupt_file_is_written_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut a = Settings::load(&path).unwrap();
        a.font_size = 18.;
        a.save_merged(&path).unwrap();

        std::fs::remove_file(&path).unwrap();
        a.save_merged(&path).unwrap();
        assert_eq!(
            on_disk(&path),
            Value::Object(a.to_object().unwrap()),
            "a deleted file comes back whole"
        );

        std::fs::write(&path, b"{not json").unwrap();
        a.ui_scale = 1.2;
        a.save_merged(&path).unwrap();
        assert_eq!(on_disk(&path), Value::Object(a.to_object().unwrap()));
        assert_eq!(on_disk(&path)["ui_scale"], 1.2);
        assert_eq!(Settings::load(&path).unwrap().ui_scale, 1.2);
    }

    #[test]
    fn a_fresh_file_starts_at_the_default_in_points_and_is_never_converted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let fresh = Settings::load(&path).unwrap();
        assert_eq!(fresh.font_size, crate::platform::DEFAULT_FONT_SIZE);
        assert_eq!(fresh.font_size_unit, FontSizeUnit::Pt);
        #[cfg(not(target_os = "macos"))]
        assert_eq!(fresh.font_size, 11.);
        #[cfg(target_os = "macos")]
        assert_eq!(fresh.font_size, 15.);
        assert!(!path.exists(), "reading writes nothing");
        fresh.save(&path).unwrap();
        assert_eq!(on_disk(&path)[FONT_SIZE_UNIT], "pt");
        for pixels_differ in [true, false] {
            let back = Settings::load_for(&path, pixels_differ).unwrap();
            assert_eq!(back.font_size, crate::platform::DEFAULT_FONT_SIZE);
        }
    }

    #[test]
    fn a_saved_pixel_size_converts_to_the_nearest_half_point_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        for (px, pt) in [
            (15., 11.5),
            (16., 12.),
            (14., 10.5),
            (13., 10.),
            (12., 9.),
            (11.25, 8.5),
            (10., 8.),
            (8., 8.),
            (48., 36.),
            (64., 48.),
        ] {
            std::fs::write(&path, json!({"font_size": px, "kept": 1}).to_string()).unwrap();
            let loaded = Settings::load_for(&path, true).unwrap();
            assert_eq!(loaded.font_size, pt, "{px} px");
            // Launching and quitting at once still leaves the file in points.
            let saved = on_disk(&path);
            assert_eq!(saved["font_size"], pt, "{px} px");
            assert_eq!(saved[FONT_SIZE_UNIT], "pt");
            assert_eq!(saved["kept"], 1);
            let written = std::fs::read(&path).unwrap();
            for _ in 0..2 {
                assert_eq!(Settings::load_for(&path, true).unwrap().font_size, pt);
            }
            assert_eq!(std::fs::read(&path).unwrap(), written, "converted once");
        }
    }

    #[test]
    fn a_marked_size_is_never_converted_or_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        for (pt, expected) in [(11.25, 11.25), (15., 15.), (60., 48.)] {
            let raw = json!({"font_size": pt, FONT_SIZE_UNIT: "pt"}).to_string();
            std::fs::write(&path, &raw).unwrap();
            for pixels_differ in [true, false] {
                let loaded = Settings::load_for(&path, pixels_differ).unwrap();
                assert_eq!(loaded.font_size, expected);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
            }
        }
    }

    #[test]
    fn a_file_without_a_size_is_untouched_and_marked_by_its_next_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let raw = r#"{"sidebar_open":true}"#;
        std::fs::write(&path, raw).unwrap();
        let mut loaded = Settings::load_for(&path, true).unwrap();
        assert_eq!(loaded.font_size, crate::platform::DEFAULT_FONT_SIZE);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            raw,
            "nothing to convert"
        );

        loaded.ui_scale = 1.2;
        loaded.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert_eq!(saved[FONT_SIZE_UNIT], "pt");
        assert!(
            saved.get("font_size").is_none(),
            "the default is not pinned"
        );
        assert_eq!(saved["ui_scale"], 1.2);
        assert_eq!(
            Settings::load_for(&path, true).unwrap().font_size,
            crate::platform::DEFAULT_FONT_SIZE
        );
    }

    #[test]
    fn where_a_point_is_a_pixel_a_saved_size_stays_and_its_next_save_marks_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let raw = r#"{"font_size":15}"#;
        std::fs::write(&path, raw).unwrap();
        let mut loaded = Settings::load_for(&path, false).unwrap();
        assert_eq!(loaded.font_size, 15.);
        assert_eq!(loaded.font_size_unit, FontSizeUnit::Pt);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        loaded.sidebar_open = true;
        loaded.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert_eq!(saved["font_size"], 15.);
        // So the same file read where points are not pixels is not shrunk.
        assert_eq!(saved[FONT_SIZE_UNIT], "pt");
        for pixels_differ in [false, true] {
            assert_eq!(
                Settings::load_for(&path, pixels_differ).unwrap().font_size,
                15.
            );
        }
    }

    #[test]
    fn an_explicit_pixel_unit_converts_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        std::fs::write(&path, br#"{"font_size":15,"font_size_unit":"px"}"#).unwrap();
        assert_eq!(Settings::load_for(&path, true).unwrap().font_size, 11.5);
        let saved = on_disk(&path);
        assert_eq!(saved["font_size"], 11.5);
        assert_eq!(saved[FONT_SIZE_UNIT], "pt");
        assert_eq!(Settings::load_for(&path, true).unwrap().font_size, 11.5);
    }

    #[test]
    fn an_unknown_unit_loads_and_is_never_converted_or_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        for unit in ["em", "PT"] {
            let raw = json!({"font_size": 15, FONT_SIZE_UNIT: unit}).to_string();
            for pixels_differ in [true, false] {
                std::fs::write(&path, &raw).unwrap();
                let mut loaded = Settings::load_for(&path, pixels_differ).unwrap();
                assert_eq!(loaded.font_size, 15., "{unit}");
                assert_eq!(loaded.font_size_unit, FontSizeUnit::Pt);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
                loaded.sidebar_open = true;
                loaded.save_merged(&path).unwrap();
                let saved = on_disk(&path);
                assert_eq!(saved["font_size"], 15);
                assert_eq!(saved[FONT_SIZE_UNIT], unit, "another unit is kept");
            }
        }
    }

    #[test]
    fn merged_saves_after_the_conversion_keep_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        std::fs::write(&path, br#"{"font_size":16}"#).unwrap();
        let mut a = Settings::load_for(&path, true).unwrap();
        let mut b = Settings::load_for(&path, true).unwrap();
        assert_eq!((a.font_size, b.font_size), (12., 12.));

        a.ui_scale = 1.2;
        a.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert_eq!(saved["font_size"], 12.);
        assert_eq!(saved[FONT_SIZE_UNIT], "pt");

        // Another window's later choice survives this one saving something else.
        b.font_size = 14.;
        b.save_merged(&path).unwrap();
        a.sidebar_open = true;
        a.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert_eq!(saved["font_size"], 14.);
        assert_eq!(saved[FONT_SIZE_UNIT], "pt");
        assert_eq!(saved["ui_scale"], 1.2);
        assert_eq!(Settings::load_for(&path, true).unwrap().font_size, 14.);
    }

    #[test]
    fn a_file_that_cannot_be_written_still_loads_and_converts_on_the_next_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let raw = r#"{"font_size":15}"#;
        std::fs::write(&path, raw).unwrap();
        // A directory where the lock file goes fails every write, even as root.
        let lock = dir.path().join("workspace.json.lock");
        std::fs::create_dir(&lock).unwrap();
        let mut loaded = Settings::load_for(&path, true).unwrap();
        assert_eq!(loaded.font_size, 11.5);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);

        std::fs::remove_dir(&lock).unwrap();
        loaded.sidebar_open = true;
        loaded.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert_eq!(saved["font_size"], 11.5);
        assert_eq!(saved[FONT_SIZE_UNIT], "pt");
        assert_eq!(saved["sidebar_open"], true);
        assert_eq!(Settings::load_for(&path, true).unwrap().font_size, 11.5);
    }

    fn host(endpoint: &str, remote_control: bool) -> Host {
        Host {
            label: "host".into(),
            endpoint: endpoint.into(),
            remote_control,
            prompts: true,
            collapsed: false,
            shell: None,
            shared: None,
        }
    }

    const E1: &str = "unix:///run/rex-one.sock";
    const E2: &str = "unix:///run/rex-two.sock";

    fn two_hosts() -> Settings {
        Settings {
            hosts: vec![host(E1, false), host(E2, false)],
            ..Settings::default()
        }
    }

    fn recent(paths: &[&str]) -> Vec<recent_paths::RecentPath> {
        paths
            .iter()
            .map(|path| recent_paths::RecentPath {
                path: (*path).into(),
                directory: true,
            })
            .collect()
    }

    #[test]
    fn a_stale_window_never_brings_back_revoked_consent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        Settings {
            hosts: vec![host(E1, true), host(E2, false)],
            ..Settings::default()
        }
        .save(&path)
        .unwrap();
        let mut a = Settings::load(&path).unwrap();
        let mut b = Settings::load(&path).unwrap();

        a.hosts[0].remote_control = false;
        a.save_merged(&path).unwrap();
        b.hosts[0].collapsed = true;
        b.hosts[1].label = "renamed".into();
        b.save_merged(&path).unwrap();
        let saved = Settings::load(&path).unwrap();
        assert!(!saved.hosts[0].remote_control);
        assert!(saved.hosts[0].collapsed);
        assert_eq!(saved.hosts[1].label, "renamed");

        a.hosts.push(host("unix:///run/rex-three.sock", false));
        a.save_merged(&path).unwrap();
        b.hosts.remove(1);
        b.save_merged(&path).unwrap();
        let saved = Settings::load(&path).unwrap();
        let endpoints: Vec<_> = saved.hosts.iter().map(|h| h.endpoint.as_str()).collect();
        assert_eq!(endpoints, [E1, "unix:///run/rex-three.sock"]);
        assert!(!saved.hosts[0].remote_control);
    }

    #[test]
    fn two_windows_removing_each_others_last_hosts_restore_no_consent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        Settings {
            hosts: vec![host(E1, true), host(E2, false)],
            ..Settings::default()
        }
        .save(&path)
        .unwrap();
        let mut a = Settings::load(&path).unwrap();
        let mut stale = Settings::load(&path).unwrap();
        a.hosts[0].remote_control = false;
        a.hosts[0].prompts = false;
        a.save_merged(&path).unwrap();
        a.hosts.remove(0);
        a.save_merged(&path).unwrap();

        stale.hosts.remove(1);
        stale.save_merged(&path).unwrap();
        let saved = Settings::load(&path).unwrap();
        let endpoints: Vec<_> = saved.hosts.iter().map(|h| h.endpoint.as_str()).collect();
        assert_eq!(
            endpoints,
            [E2],
            "the removed host with its old consent stays gone"
        );
    }

    #[test]
    fn hosts_sharing_an_endpoint_are_not_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        Settings {
            hosts: vec![host(E1, true), host(E1, false), host(E2, false)],
            ..Settings::default()
        }
        .save(&path)
        .unwrap();
        let mut stale = Settings::load(&path).unwrap();
        let mut other = Settings::load(&path).unwrap();
        assert_eq!(stale.hosts.len(), 3, "load keeps a hand-edited repeat");
        let mut raw = on_disk(&path);
        raw["hosts"][0]["remote_control"] = json!(false);
        raw["hosts"][0]["prompts"] = json!(false);
        std::fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let revoked = std::fs::read(&path).unwrap();

        let before = stale.saved_base.0.clone();
        stale.hosts[2].collapsed = true;
        let error = stale.save_merged(&path).unwrap_err();
        assert!(format!("{error:#}").contains("duplicate"), "{error:#}");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            revoked,
            "the file is untouched"
        );
        assert_eq!(stale.saved_base.0, before, "the baseline is not advanced");

        other.font_size = 19.;
        other.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert_eq!(
            saved["hosts"], raw["hosts"],
            "unchanged hosts are left alone"
        );
        assert_eq!(saved["font_size"], 19.);
    }

    #[test]
    fn a_host_link_changes_as_one_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let link = |id: &str| SharedLink {
            id: id.into(),
            from: "unix:///run/rex/server.sock".into(),
        };
        let mut linked = host(E1, false);
        linked.shared = Some(link("host:one"));
        Settings {
            hosts: vec![linked, host(E2, false)],
            ..Settings::default()
        }
        .save(&path)
        .unwrap();
        let mut a = Settings::load(&path).unwrap();
        let mut b = Settings::load(&path).unwrap();
        b.hosts[0].shared = None;
        b.save_merged(&path).unwrap();
        a.hosts[0].shared = Some(link("host:two"));
        a.save_merged(&path).unwrap();
        assert_eq!(
            Settings::load(&path).unwrap().hosts[0].shared,
            Some(link("host:two"))
        );

        let mut raw = on_disk(&path);
        raw["hosts"][0]["shared"]["from_the_future"] = json!(1);
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        let mut a = Settings::load(&path).unwrap();
        a.hosts[0].shared = None;
        a.save_merged(&path).unwrap();
        assert!(on_disk(&path)["hosts"][0].get("shared").is_none());
        assert_eq!(Settings::load(&path).unwrap().hosts[0].shared, None);
    }

    #[test]
    fn a_file_without_hosts_keeps_its_implicit_local_host() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        std::fs::write(&path, b"{}").unwrap();
        let mut a = Settings::load(&path).unwrap();
        let local = a.hosts[0].endpoint.clone();
        a.hosts.push(host(E2, false));
        a.save_merged(&path).unwrap();
        let saved = Settings::load(&path).unwrap();
        let endpoints: Vec<_> = saved.hosts.iter().map(|h| h.endpoint.as_str()).collect();
        assert_eq!(endpoints, [local.as_str(), E2]);
    }

    #[test]
    fn muted_tabs_merge_as_a_set() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let tab = |window: &str| MutedTab {
            endpoint: E1.into(),
            session: "work".into(),
            window: window.into(),
        };
        Settings {
            muted_tabs: vec![tab("y")],
            ..two_hosts()
        }
        .save(&path)
        .unwrap();
        let mut a = Settings::load(&path).unwrap();
        let mut b = Settings::load(&path).unwrap();
        a.muted_tabs.push(tab("x"));
        a.save_merged(&path).unwrap();
        b.muted_tabs.retain(|t| t.window != "y");
        b.save_merged(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap().muted_tabs, [tab("x")]);

        a.muted_tabs.clear();
        a.save_merged(&path).unwrap();
        assert!(on_disk(&path).get("muted_tabs").is_none());

        let mut raw = on_disk(&path);
        raw["muted_tabs"] = json!([
            {"endpoint": E1, "session": "work", "window": "z", "future": true},
            {"endpoint": E1, "session": "work", "window": "kept", "future": true}
        ]);
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        let mut a = Settings::load(&path).unwrap();
        a.muted_tabs.retain(|t| t.window != "z");
        a.save_merged(&path).unwrap();
        assert_eq!(
            on_disk(&path)["muted_tabs"],
            json!([{"endpoint": E1, "session": "work", "window": "kept", "future": true}]),
            "unmuting matches by endpoint and window, whatever else a newer client wrote"
        );
    }

    #[test]
    fn emptied_and_missing_objects_keep_other_windows_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        Settings {
            recent_paths: HashMap::from([(E1.into(), recent(&["/one"]))]),
            ..two_hosts()
        }
        .save(&path)
        .unwrap();
        let mut a = Settings::load(&path).unwrap();
        let mut b = Settings::load(&path).unwrap();
        b.remember_path(E2, "/two".into(), true);
        b.save_merged(&path).unwrap();
        a.recent_paths.clear();
        a.save_merged(&path).unwrap();
        let saved = Settings::load(&path).unwrap();
        assert_eq!(
            saved.recent_paths,
            HashMap::from([(E2.into(), recent(&["/two"]))])
        );

        let mut raw = on_disk(&path);
        raw["ssh"] = json!({"agent": "/run/agent.sock", "from_the_future": 1});
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        let mut a = Settings::load(&path).unwrap();
        assert_eq!(a.ssh.agent.socket(), Some("/run/agent.sock"));
        a.ssh.agent = ssh::SshAgent::System;
        a.save_merged(&path).unwrap();
        assert_eq!(on_disk(&path)["ssh"], json!({"from_the_future": 1}));

        let mut raw = on_disk(&path);
        raw["recent_paths"] = json!({E1: [{"path": "/one", "directory": true}], E2: [{"path": "/two", "directory": true}]});
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        let mut a = Settings::load(&path).unwrap();
        let mut b = Settings::load(&path).unwrap();
        b.recent_paths.clear();
        b.save_merged(&path).unwrap();
        assert!(on_disk(&path).get("recent_paths").is_none());
        a.remember_path(E1, "/three".into(), true);
        a.save_merged(&path).unwrap();
        assert_eq!(
            Settings::load(&path).unwrap().recent_paths,
            HashMap::from([(E1.into(), recent(&["/three", "/one"]))]),
            "another window's cleared paths stay cleared"
        );
    }

    #[test]
    fn turning_history_off_clears_it_on_disk_for_every_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        two_hosts().save(&path).unwrap();
        let mut disabler = Settings::load(&path).unwrap();
        let mut a = Settings::load(&path).unwrap();
        a.remember_path(E1, "/one".into(), true);
        a.save_merged(&path).unwrap();
        let mut stale = Settings::load(&path).unwrap();
        assert_eq!(stale.recent_paths.len(), 1);

        disabler.terminal.show_recent_paths = false;
        disabler.recent_paths.clear();
        disabler.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert_eq!(saved["terminal"]["show_recent_paths"], false);
        assert!(
            saved.get("recent_paths").is_none(),
            "history the disabling window never saw is gone"
        );

        stale.remember_path(E1, "/two".into(), true);
        stale.save_merged(&path).unwrap();
        let saved = on_disk(&path);
        assert!(saved.get("recent_paths").is_none());
        assert_eq!(saved["terminal"]["show_recent_paths"], false);
        assert!(
            !String::from_utf8(std::fs::read(&path).unwrap())
                .unwrap()
                .contains("/two")
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        assert!(read_object(&path).unwrap().is_none(), "missing");
        std::fs::write(&path, b"[1]").unwrap();
        assert!(read_object(&path).unwrap().is_none(), "not an object");
        std::fs::remove_file(&path).unwrap();

        let based = Settings::load(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("kept"), b"x").unwrap();
        assert!(read_object(&path).is_err());
        for (name, mut settings) in [("based", based), ("unbased", Settings::default())] {
            settings.font_size = 20.;
            let error = settings.save_merged(&path).unwrap_err();
            assert!(
                format!("{error:#}").starts_with("Unable to read"),
                "{name}: {error:#}"
            );
            assert_eq!(std::fs::read(path.join("kept")).unwrap(), b"x");
            let names: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".tmp"))
                .collect();
            assert!(names.is_empty(), "{name}: {names:?}");
        }
    }

    #[test]
    fn concurrent_merged_saves_keep_every_windows_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        Settings::default().save(&path).unwrap();
        let windows: Vec<Settings> = (0..8).map(|_| Settings::load(&path).unwrap()).collect();
        std::thread::scope(|scope| {
            for (index, mut window) in windows.into_iter().enumerate() {
                let path = &path;
                scope.spawn(move || {
                    window
                        .sessions
                        .insert(format!("unix:///host-{index}"), format!("s{index}"));
                    window.save_merged(path).unwrap();
                });
            }
        });
        let saved = on_disk(&path);
        for index in 0..8 {
            assert_eq!(
                saved["sessions"][format!("unix:///host-{index}")],
                format!("s{index}")
            );
        }
    }

    #[test]
    fn concurrent_saves_never_fail_or_leave_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        Settings::default().save(&path).unwrap();
        std::thread::scope(|scope| {
            for writer in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    let mut settings = Settings::load(path).unwrap();
                    for round in 0..25 {
                        settings.window_size = Some([writer as f32 * 100., round as f32]);
                        if round % 2 == 0 {
                            settings.save_merged(path).unwrap();
                        } else {
                            settings.save(path).unwrap();
                        }
                        Settings::load(path).unwrap();
                    }
                });
            }
        });
        Settings::load(&path).unwrap();
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(left.is_empty(), "temporary files left: {left:?}");
    }
}
