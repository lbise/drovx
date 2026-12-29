//! Window-local tabs and the one right sidebar. Only the foreground client carries them.
use std::collections::BTreeMap;

use rex_client::{connection::HostCommand, layout};
use rune::{Cursor, El, col, el, row, text};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Client, Dialog, LOCAL, State, body, small};
use crate::keymap::ShardAction;
use crate::shard::Manifest;

pub(super) const PREFIX: &str = "drovx:shard:";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Place { Tab, Sidebar, Closed }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arrangement {
    placements: BTreeMap<String, Place>,
    pub(super) selected: Option<String>,
    hidden: bool,
}

struct Installed {
    name: String,
    id: String,
    manifest: Manifest,
}

/// The preview borrows the sidebar, not the saved pin or its visibility.
struct Preview {
    block: String,
    name: String,
    visible: bool,
}

impl Arrangement {
    /// Claim a fresh user folder atomically, including against other simultaneous builders.
    pub fn reserve_panel(&self, request: &str) -> Result<String, String> {
        let root = crate::shards_root();
        let mut stem = request
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .take(5)
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase();
        stem.truncate(48);
        if stem.is_empty() {
            stem = "panel".into();
        }
        for i in 1..=1000 {
            let name = if i == 1 {
                stem.clone()
            } else {
                format!("{stem}-{i}")
            };
            if self.placements.contains_key(&name)
                || crate::shard::BUILTIN.iter().any(|(n, _)| *n == name)
            {
                continue;
            }
            match std::fs::create_dir(root.join(&name)) {
                Ok(()) => return Ok(name),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Cannot create the panel folder: {e}")),
            }
        }
        Err("No free panel folder. Try a different name.".into())
    }
}

#[derive(Default)]
pub(super) struct LocalTabs {
    preview: Option<Preview>,
    pub(super) builtins: Vec<&'static str>,
    pub(super) active: Option<String>,
    installed: Vec<Installed>,
    pub(super) layout: Arrangement,
}

impl LocalTabs {
    /// ID, label, icon and whether the tab can move to the sidebar.
    pub(super) fn tabs(&self) -> impl Iterator<Item = (&str, &str, &str, bool)> {
        let builtins = self.builtins.iter().filter_map(|id| LOCAL.iter().find(|t| t.0 == *id));
        builtins.map(|&(id, label, icon)| (id, label, icon, false))
            .chain(self.at(Place::Tab).map(|sh| (sh.id.as_str(), sh.name.as_str(), "squares-four", !sh.manifest.tab_only)))
    }

    fn at(&self, place: Place) -> impl Iterator<Item = &Installed> {
        self.installed.iter().filter(move |sh| self.layout.placements[&sh.name] == place)
    }

    fn select_pin(&mut self) {
        if !self.at(Place::Sidebar).any(|sh| Some(&sh.name) == self.layout.selected.as_ref()) {
            let first = self.at(Place::Sidebar).next().map(|sh| sh.name.clone());
            self.layout.selected = first;
        }
    }
}

impl State {
    pub fn new_panel(&mut self) -> Result<(), String> {
        // Shards are local even when the foreground workspace is on an SSH host.
        let local = if self.rex.remote.is_none() {
            &self.rex
        } else {
            &self.background[""]
        };
        if !local.model.connected {
            return Err("New panel needs a local Rex connection. Try again when connected.".into());
        }
        let root = std::path::absolute(&self.root)
            .map_err(|e| format!("Cannot locate the shards folder: {e}"))?;
        std::fs::create_dir_all(&root)
            .map_err(|e| format!("Cannot create the shards folder: {e}"))?;
        let cwd = root
            .to_str()
            .ok_or("The shards folder path is not UTF-8.")?;
        let builder = crate::agent::Builder::at_launch();
        let label = format!(
            "{}{}",
            crate::agent::PANEL_LABEL,
            jiff::Timestamp::now().as_nanosecond()
        );
        let mut layout = local.new_agent_layout(crate::install::host_program());
        layout["block"]["label"] = json!(label);
        layout::with_cwd(&mut layout, cwd);
        let options = &mut layout["block"]["options"];
        options["env"]["DROVX_SHARDS"] = json!(cwd);
        options["command"].as_array_mut().unwrap().extend([
            json!("--cwd"),
            json!(cwd),
            json!("--title"),
            json!(crate::agent::PANEL_TITLE),
        ]);
        let command = match &local.model.selected {
            Some(session) => HostCommand::Request {
                method: "session.new_window".into(),
                payload: json!({"session_id":session, "window_label":"New panel", "layout":layout, "focus":true}),
            },
            None => HostCommand::CreateSessionWithLayout(layout),
        };
        if !local
            .host
            .as_ref()
            .is_some_and(|h| h.commands.try_send(command).is_ok())
        {
            return Err("Could not start the panel agent. Try again.".into());
        }
        let draft = std::mem::take(&mut self.rex.panel_draft);
        self.activate("");
        self.rex.show_rex();
        self.rex.panel_draft = draft;
        self.rex.set_dialog(Some(Dialog::Panel { label, builder }));
        Ok(())
    }

    pub fn discover_shards(&mut self, names: Vec<String>) {
        let local = &mut self.rex.local;
        local.layout = self.settings.shards.clone();
        local.installed = names.into_iter().map(|name| {
            let manifest = Manifest::read(&self.root.join(&name));
            if let Some(preview) = &mut local.preview
                && preview.name == name && !local.layout.placements.contains_key(&name)
            {
                local.layout.placements.insert(name.clone(), Place::Tab);
                preview.visible = !manifest.tab_only;
            }
            let place = local.layout.placements.entry(name.clone()).or_insert(if manifest.initial_pin { Place::Sidebar } else { Place::Tab });
            if manifest.tab_only && *place == Place::Sidebar {
                *place = Place::Tab;
            }
            Installed { id: format!("{PREFIX}{name}"), name, manifest }
        }).collect();
        local.installed.sort_by(|a, b| (a.manifest.order, &a.name).cmp(&(b.manifest.order, &b.name)));
        local.select_pin();
        if local.preview_name().is_some_and(|name| {
            !local
                .at(Place::Tab)
                .any(|sh| sh.name == name && !sh.manifest.tab_only)
        }) {
            local.preview = None;
        }
        if !local.tabs().any(|t| Some(t.0) == local.active.as_deref()) {
            local.active = None;
        }
        self.reconcile_shards();
        self.rex.invalidate();
    }

    /// After a user action, before the file watcher can read the old settings back.
    pub fn flush_shards(&mut self) -> bool {
        if self.settings.shards == self.rex.local.layout {
            return false;
        }
        self.reconcile_shards();
        true
    }

    /// Only close or uninstall drops a VM. Moving a shard never opens another.
    fn reconcile_shards(&mut self) {
        let local = &self.rex.local;
        if self.settings.shards != local.layout {
            self.settings.shards = local.layout.clone();
            if let Err(e) = self.settings.save_shards() {
                eprintln!("drovx: cannot save shard placement: {e}");
            }
        }
        let open = |name: &str| local.layout.placements.get(name) != Some(&Place::Closed);
        self.shards.retain(|sh| open(&sh.name) && local.installed.iter().any(|i| i.name == sh.name));
        for i in local.installed.iter().filter(|i| open(&i.name)) {
            if let Some(sh) = self.shards.iter_mut().find(|sh| sh.name == i.name) {
                sh.manifest = i.manifest.clone();
            } else {
                let sh = crate::Shard::open(&i.name, &self.root.join(&i.name), &self.log_dir, &self.looks, &self.settings, self.dark, &self.kit);
                if let Some(w) = &self.waker {
                    sh.script.set_waker(w.clone());
                }
                self.shards.push(sh);
            }
        }
    }
}

impl LocalTabs {
    pub(super) fn has_shards(&self) -> bool {
        !self.installed.is_empty()
    }

    pub(super) fn preview_name(&self) -> Option<&str> {
        self.preview
            .as_ref()
            .filter(|p| p.visible)
            .map(|p| p.name.as_str())
    }

    pub(super) fn active_shard(&self) -> Option<&str> {
        self.active.as_deref()?.strip_prefix(PREFIX)
    }

    pub(super) fn visible_pin(&self) -> Option<&str> {
        if self.active.is_none() && self.preview_name().is_none() && !self.layout.hidden {
            self.layout.selected.as_deref()
        } else {
            None
        }
    }

    pub(super) fn close_shard(&mut self, id: &str) {
        if let Some(name) = id.strip_prefix(PREFIX)
            && let Some(place @ Place::Tab) = self.layout.placements.get_mut(name) {
            *place = Place::Closed;
            if self.preview_name() == Some(name) {
                self.preview = None;
            }
        }
    }
}

impl Client {
    // Match only the block tagged by this launch. Rex may report the layout before focusing it.
    pub fn launching_panel(&self, block: &str) -> bool {
        let Some(Dialog::Panel { label, .. }) = &self.dialog else {
            return false;
        };
        self.remote.is_none()
            && self
                .model
                .views
                .values()
                .flat_map(|v| &v.windows)
                .flat_map(|w| &w.layers)
                .flat_map(|l| &l.blocks)
                .any(|b| b.block_id.as_deref() == Some(block) && b.label.as_ref() == Some(label))
    }

    pub fn take_builder(&mut self) -> (crate::agent::Builder, String) {
        let Some(Dialog::Panel { builder, .. }) = self.dialog.take() else {
            unreachable!()
        };
        self.invalidate();
        (builder, std::mem::take(&mut self.panel_draft.text))
    }

    pub fn preview_panel(&mut self, block: String, name: String) {
        self.local.preview = Some(Preview {
            block,
            name,
            visible: false,
        });
    }

    pub fn end_preview_if_away(&mut self) -> bool {
        if let Some(p) = &self.local.preview
            && (self.remote.is_some() || self.focused().as_ref() != Some(&p.block))
        {
            self.local.preview = None;
            return true;
        }
        false
    }

    pub(super) fn shard_available(&self, action: ShardAction) -> bool {
        let l = &self.local;
        if l.preview_name().is_some() {
            return !matches!(action, ShardAction::Toggle | ShardAction::Switch);
        }
        match action {
            ShardAction::New | ShardAction::Pick => true,
            ShardAction::Pin => l.tabs().any(|(id, _, _, pin)| pin && Some(id) == l.active.as_deref()),
            ShardAction::ToTab => l.visible_pin().is_some(),
            ShardAction::Toggle | ShardAction::Switch => l.layout.selected.is_some(),
            ShardAction::Close => l.active_shard().or_else(|| l.visible_pin()).is_some(),
        }
    }

    pub(super) fn shard_action(&mut self, action: ShardAction) {
        if !self.shard_available(action) {
            return;
        }
        let l = &mut self.local;
        match action {
            ShardAction::New => {
                // Rune routes the next key in this batch before the next poll can start Rex.
                self.panel_draft = Default::default();
                self.dialog = Some(Dialog::StartPanel);
            }
            ShardAction::Pick | ShardAction::Switch => {
                self.dialog = Some(Dialog::Shards { pins: action == ShardAction::Switch });
            }
            ShardAction::Pin => {
                let name = l
                    .preview_name()
                    .or_else(|| l.active_shard())
                    .unwrap()
                    .to_owned();
                l.preview = None;
                l.layout.placements.insert(name.clone(), Place::Sidebar);
                l.layout.selected = Some(name);
                l.layout.hidden = false;
                l.active = None;
            }
            ShardAction::Toggle => {
                l.layout.hidden = l.visible_pin().is_some();
                l.active = None;
            }
            ShardAction::ToTab | ShardAction::Close if l.preview_name().is_some() => {
                l.preview = None
            }
            ShardAction::ToTab | ShardAction::Close => {
                let name = l.active_shard().or_else(|| l.visible_pin()).unwrap().to_owned();
                let tab = action == ShardAction::ToTab;
                l.layout.placements.insert(name.clone(), if tab { Place::Tab } else { Place::Closed });
                l.active = tab.then(|| format!("{PREFIX}{name}"));
                l.select_pin();
            }
        }
        self.invalidate();
    }

    fn pick_shard(&mut self, name: &str) {
        self.set_dialog(None);
        let l = &mut self.local;
        let Some(sh) = l.installed.iter().find(|sh| sh.name == name) else { return };
        l.preview = None;
        if l.layout.placements[name] == Place::Sidebar {
            l.active = None;
            l.layout.selected = Some(name.into());
            l.layout.hidden = false;
        } else {
            l.layout.placements.insert(name.into(), Place::Tab);
            l.active = Some(sh.id.clone());
        }
        self.invalidate();
    }
}

/// Rune forgets a scroll viewport on unmount. Keep the same keyed child in both
/// placements, parking previously shown views at their last size outside flex layout.
pub(super) fn views(mut area: El, s: &State, cx: &mut rune::Cx<State>) -> El {
    let l = &s.rex.local;
    for sh in &s.shards {
        let key = format!("view:{}", sh.name);
        let pinned = l.preview_name().or_else(|| l.visible_pin()) == Some(&sh.name);
        let mut panel = col().key(key.clone()).motion(super::STILL).min_h(0.).min_w(0.).clip_soft(0.);
        panel = if l.active_shard() == Some(&sh.name) {
            panel.grow(1.).h_full()
        } else if pinned {
            panel.w_frac(0.5).max_w(sh.manifest.width.unwrap_or(480.).max(240.)).h_full()
        } else if let Some([w, h]) = cx.layout_size(&key) {
            panel.absolute(0., 0.).size(w, h).opacity(0.).inert().a11y_hidden()
        } else {
            continue;
        };
        panel = panel.child(sh.script.view(cx));
        if pinned {
            panel = panel.child(el().pin(Some(0.), Some(0.), None, Some(0.)).w(1.).fill(s.theme().c("border")));
        }
        area = area.child(panel);
    }
    area
}

/// Keep keystrokes and paste out of the previous pane until Rex hands back the builder.
pub(super) fn starting(s: &State, failure: Option<(&str, El)>) -> El {
    let t = s.theme();
    let (title, ink) = match &failure {
        Some((why, _)) => (*why, "danger"),
        None => ("Starting the panel agent…", "text"),
    };
    let input = rune::text_input(&s.rex.panel_draft, body(s, 400.))
        .key("panel-draft")
        .label("Describe your panel")
        .autofocus()
        .w_full()
        .wrap_anywhere()
        .placeholder("Describe your panel", t.c("muted"))
        .color(t.c("text"))
        .caret(t.c("accent"), t.c("accent").alpha(0.32))
        .on_edit(|s: &mut State| &mut s.rex.panel_draft);
    let mut dialog = col()
        .key("panel-start")
        .role("dialog")
        .label("New panel")
        .modal(false, |s: &mut State| s.rex.set_dialog(None))
        .w_full()
        .max_w(480.)
        .padding(16.)
        .gap(10.)
        .radius(6.)
        .fill(t.c("card"))
        .border(1., t.c("border"))
        .child(
            text(title.to_owned())
                .font(body(s, 600.))
                .color(t.c(ink))
                .w_full()
                .wrap_anywhere(),
        )
        .child(
            el().w_full()
                .px(10.)
                .py(8.)
                .radius(6.)
                .fill(t.c("surface"))
                .border(1., t.c("accent"))
                .child(input),
        )
        .child(
            text("Your draft will move to the chat. Esc to dismiss.")
                .font(small(s))
                .color(t.c("muted"))
                .w_full()
                .wrap(),
        );
    if let Some((_, retry)) = failure {
        dialog = dialog.child(row().w_full().justify_end().child(retry));
    }
    el().pin(Some(0.), Some(0.), Some(0.), Some(0.))
        .padding(16.)
        .center()
        .fill(rune::Color::BLACK.alpha(0.48))
        .child(dialog)
}

pub(super) fn picker(s: &State, pins: bool) -> El {
    let t = s.theme();
    let l = &s.rex.local;
    let title = if pins { "Pinned shards" } else { "Shards" };
    let mut list = col().w_full().min_h(0.).shrink().scroll(Default::default()).role("listbox").focus_group();
    let current = if pins { l.layout.selected.as_deref() } else { l.active_shard() };
    let mut count = 0;
    for sh in &l.installed {
        let place = l.layout.placements[&sh.name];
        if pins && place != Place::Sidebar { continue; }
        let status = match place {
            Place::Tab => "Tab",
            Place::Sidebar => "Pinned",
            Place::Closed => "Closed",
        };
        let name = sh.name.clone();
        let mut item = row().key(format!("pick:{name}")).w_full().px(10.).py(8.).gap(12.).items_center().radius(4.)
            .role("option").label(format!("{name}, {status}")).focusable(true).press_on_return()
            .hover(t.c("hover")).focus_within_ring(1., -1., t.c("accent")).cursor(Cursor::Pointer)
            .child(text(name.clone()).font(body(s, 500.)).color(t.c("text")).grow(1.).min_w(0.).truncate())
            .child(text(status).font(small(s)).color(t.c("muted")))
            .on_press(move |s: &mut State| s.rex.pick_shard(&name));
        if current.map_or(count == 0, |n| n == sh.name) {
            item = item.autofocus();
        }
        list = list.child(item);
        count += 1;
    }
    if count == 0 {
        let new = row()
            .key("first-panel")
            .px(10.)
            .py(8.)
            .items_center()
            .radius(4.)
            .role("button")
            .label("New panel")
            .focusable(true)
            .autofocus()
            .press_on_return()
            .hover(t.c("hover"))
            .focus_within_ring(1., -1., t.c("accent"))
            .cursor(Cursor::Pointer)
            .child(text("New panel").font(body(s, 600.)).color(t.c("accent")))
            .on_press(|s: &mut State| {
                s.rex.set_dialog(None);
                s.rex.shard_action(ShardAction::New);
            });
        list = list
            .child(
                text("Ask an agent to build your first panel. Try “Show my open pull requests”.")
                    .font(body(s, 400.))
                    .color(t.c("muted"))
                    .padding(10.)
                    .w_full()
                    .wrap(),
            )
            .child(new);
    }
    let dialog = col().key("shard-picker").role("dialog").label(title)
        .modal(true, |s: &mut State| s.rex.set_dialog(None))
        .w_full().max_w(400.).max_h(420.).shrink().min_h(0.).padding(8.).gap(6.)
        .radius(6.).fill(t.c("card")).border(1., t.c("border"))
        .child(row().w_full().px(10.).py(6.).items_center()
            .child(text(title).font(body(s, 600.)).color(t.c("text")).grow(1.))
            .child(text("Esc to cancel").font(small(s)).color(t.c("muted"))))
        .child(list);
    el().pin(Some(0.), Some(0.), Some(0.), Some(0.)).padding(16.).center()
        .fill(rune::Color::BLACK.alpha(0.48)).child(dialog)
}
