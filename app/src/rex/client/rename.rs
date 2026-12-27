//! Keep the original target even if Rex moves focus while the name is being edited.
use super::{Client, Dialog, HostCommand, HostModel, TextEdit, json};
use crate::agent::LABEL;

pub struct Rename {
    session: String,
    epoch: u64,
    target: Target,
}

enum Target {
    Workspace,
    Tab(String),
    Pane { block: String, agent: bool },
}

/// Remote socket forwarding depends on the agent marker surviving a rename.
pub(super) fn agent_name(label: &str) -> Option<&str> {
    match label.strip_prefix(LABEL)? {
        "" => Some(""),
        rest => rest.strip_prefix(": "),
    }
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
        let label = pane.label.as_deref().unwrap_or_default();
        let name = agent_name(label);
        self.rename(
            session,
            Target::Pane {
                block,
                agent: name.is_some(),
            },
            name.unwrap_or(label).to_owned(),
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
            Target::Pane { block, .. } => tabs
                .flat_map(|w| &w.layers)
                .flat_map(|l| &l.blocks)
                .any(|b| b.block_id.as_ref() == Some(block)),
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
        let label = match self.target {
            Target::Pane { agent: true, .. } => format!("{LABEL}: {name}"),
            Target::Pane { agent: false, .. } if agent_name(name).is_some() => {
                return Err("That name is reserved for agent panes.");
            }
            _ => name.to_owned(),
        };
        if label.chars().count() > 128 {
            return Err(if matches!(self.target, Target::Pane { agent: true, .. }) {
                "Use 115 characters or fewer for an agent pane."
            } else {
                "Use 128 characters or fewer."
            });
        }
        Ok(label)
    }

    pub(super) fn command(&self, label: String) -> HostCommand {
        let mut payload = json!({"session_id": self.session, "label": label});
        let method = match &self.target {
            Target::Workspace => "session.set_label",
            Target::Tab(id) => {
                payload["window_id"] = json!(id);
                "session.set_window_label"
            }
            Target::Pane { block, .. } => {
                payload["block_id"] = json!(block);
                "session.set_block_label"
            }
        };
        HostCommand::Request {
            method: method.into(),
            payload,
        }
    }
}
