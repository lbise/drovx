//! Keep the original target even if Rex moves focus while the name is being edited.
use super::{Client, Dialog, HostCommand, HostModel, TextEdit, json};
use crate::agent::LABEL;

pub struct Rename {
    session: String,
    epoch: u64,
    target: Target,
    pub(super) save_failed: bool,
}

enum Target {
    Workspace,
    Tab(String),
    Pane { block: String, agent: bool },
}

/// The snapshot and the dialog must agree about which Rex labels won't be shown.
pub(super) fn default_tab_name(label: &str, id: &str) -> bool {
    label.is_empty()
        || label == super::DEFAULT_TAB_LABEL
        || super::generated_label(label, "Window ", Some(id))
}

pub(super) fn default_pane_name(label: &str, id: Option<&str>) -> bool {
    label.is_empty() || label == "shell" || super::generated_label(label, "Block ", id)
}

impl Client {
    fn rename(&mut self, session: String, target: Target, label: String) {
        if !self.model.connected {
            return;
        }
        self.name_edit = TextEdit::new(&label);
        self.name_edit.anchor = 0;
        self.name_edit.focused = true;
        self.set_dialog(Some(Dialog::Rename(Rename {
            session,
            epoch: self.model.connection_epoch,
            target,
            save_failed: false,
        })));
    }

    pub(super) fn ask_rename_workspace(&mut self, session: String) {
        if let Some(w) = self.model.sessions.iter().find(|w| w.session_id == session) {
            self.rename(session, Target::Workspace, w.label.clone());
        }
    }

    pub(super) fn ask_rename_tab(&mut self) {
        if !self.local_active()
            && let Some(session) = self.model.selected.clone()
            && let Some(tab) = self.model.window()
            && let Some(id) = tab.window_id.clone()
        {
            self.rename(
                session,
                Target::Tab(id),
                tab.label.clone().unwrap_or_default(),
            );
        }
    }

    pub(super) fn ask_rename_pane(&mut self) {
        let (Some(session), Some(block), Some(tab)) = (
            self.model.selected.clone(),
            self.focused(),
            self.model.window(),
        ) else {
            return;
        };
        let Some(pane) = tab
            .layers
            .iter()
            .flat_map(|l| &l.blocks)
            .find(|b| b.block_id.as_ref() == Some(&block))
        else {
            return;
        };
        let agent = pane.label.as_deref() == Some(LABEL);
        let name = if agent {
            self.agent_names.get(&block).and_then(Option::as_deref)
        } else {
            pane.label.as_deref()
        };
        self.rename(
            session,
            Target::Pane { block, agent },
            name.unwrap_or_default().to_owned(),
        );
    }
}

impl Rename {
    pub(super) fn valid(&self, model: &HostModel) -> bool {
        if !model.connected || self.epoch != model.connection_epoch {
            return false;
        }
        let mut tabs = model
            .views
            .get(&self.session)
            .into_iter()
            .flat_map(|v| &v.windows);
        match &self.target {
            Target::Workspace => model.sessions.iter().any(|s| s.session_id == self.session),
            Target::Tab(id) => tabs.any(|w| w.window_id.as_ref() == Some(id)),
            Target::Pane { block, agent } => tabs
                .flat_map(|w| &w.layers)
                .flat_map(|l| &l.blocks)
                .any(|b| {
                    b.block_id.as_ref() == Some(block)
                        && (b.label.as_deref() == Some(LABEL)) == *agent
                }),
        }
    }

    pub(super) fn labels(&self) -> (&'static str, &'static str) {
        match self.target {
            Target::Workspace => ("Rename workspace", "Workspace name"),
            Target::Tab(_) => ("Rename tab", "Tab name"),
            Target::Pane { .. } => ("Rename pane", "Pane name"),
        }
    }

    pub(super) fn name(&self, input: &str) -> Result<String, &'static str> {
        let name = input.trim();
        if name.is_empty() {
            return Err(match self.target {
                Target::Workspace => "Enter a workspace name.",
                Target::Tab(_) => "Enter a tab name.",
                Target::Pane { .. } => "Enter a pane name.",
            });
        }
        if name.chars().any(char::is_control) {
            return Err("Remove control characters from the name.");
        }
        if name.chars().count() > 128 {
            return Err("Use 128 characters or fewer.");
        }
        match &self.target {
            Target::Tab(id) if default_tab_name(name, id) => {
                Err("That's the default tab label. Choose another name.")
            }
            Target::Pane { agent: false, .. } if name == LABEL => {
                Err("That name is reserved for agent panes.")
            }
            Target::Pane {
                block,
                agent: false,
            } if default_pane_name(name, Some(block)) => {
                Err("That's the default pane label. Choose another name.")
            }
            _ => Ok(name.to_owned()),
        }
    }

    pub(super) fn apply(
        &self,
        client: &mut Client,
        label: String,
    ) -> std::io::Result<Option<HostCommand>> {
        let mut payload = json!({"session_id": self.session, "label": label});
        let method = match &self.target {
            Target::Workspace => "session.set_label",
            Target::Tab(id) => {
                payload["window_id"] = json!(id);
                "session.set_window_label"
            }
            Target::Pane { block, agent: true } => {
                crate::agent::save_pane_name(&client.agent_id(block), &label)?;
                client.agent_names.insert(block.clone(), Some(label));
                return Ok(None);
            }
            Target::Pane {
                block,
                agent: false,
            } => {
                payload["block_id"] = json!(block);
                "session.set_block_label"
            }
        };
        Ok(Some(HostCommand::Request {
            method: method.into(),
            payload,
        }))
    }
}
