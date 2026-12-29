//! One Rex client per connected machine. Only the foreground one takes input or sizes panes.
use crate::{
    State,
    rex::client::Client,
    skills,
    ssh::{Host, Tunnel},
};

impl State {
    pub fn activate(&mut self, target: &str) -> bool {
        if self.rex.target() == target {
            return true;
        }
        let Some(next) = self.background.remove(target) else { return false };
        let old = self.rex.switch_to(next);
        self.background.insert(old.target().to_owned(), old);
        true
    }

    pub fn connect_host(&mut self, host: Host) {
        let Some(wake) = self.waker.clone() else { return };
        if self.rex.target() == host.target || self.background.contains_key(&host.target) {
            return;
        }
        let target = host.target.clone();
        let mut client = Client::new();
        client.remote = match Tunnel::open(host, wake.clone()) {
            Ok(tunnel) => Some(tunnel),
            Err(e) => {
                eprintln!("drovx: {target}: cannot create SSH socket directory: {e}");
                return;
            }
        };
        client.restyle(self.settings.font_size, self.theme());
        client.confirm_close = self.settings.confirm_close;
        client.connect(wake);
        self.background.insert(target, client);
        self.rex.invalidate();
    }

    pub fn connection(&mut self, target: &str, connect: bool) {
        if target.is_empty() || self.only.is_some() {
            return;
        }
        if connect {
            if let Some(h) = self.settings.hosts.iter().find(|h| h.target == target) {
                self.connect_host(h.clone());
            }
        } else {
            if self.rex.target() == target {
                self.activate("");
            }
            self.background.remove(target);
            // This is a detach, not a pane close: keep drafts and conversation IDs.
            self.agents.retain(|_, p| {
                if p.target == target {
                    p.conversation.close();
                    return false;
                }
                true
            });
        }
        self.rex.invalidate();
    }

    /// Settings' look at, or setup of, the agent skills on a machine: this one (`""`) on a thread
    /// of its own, a connected host by its SSH worker.
    pub fn skills(&self, target: &str, op: skills::Op, done: rune_psychoscript::Completer) {
        if target.is_empty() {
            rune_psychoscript::spawn_blocking(move || {
                let r = skills::run(&crate::install::Local::default(), "", &op);
                if matches!(op, skills::Op::Setup(_)) {
                    skills::check();
                    crate::agent::touch_all();
                }
                crate::host::settle_skills(done, r);
            });
            return;
        }
        let client = if self.rex.target() == target { Some(&self.rex) } else { self.background.get(target) };
        match client.and_then(|c| c.remote.as_ref()) {
            Some(tunnel) => tunnel.skills(op, done),
            None => crate::host::settle_skills(done, Err(format!("{target} is not connected"))),
        }
    }

    pub fn configure_hosts(&mut self, next: &[Host]) {
        for old in self.settings.hosts.clone() {
            let new = next.iter().find(|h| h.target == old.target);
            if new.is_none_or(|h| h.port != old.port || h.socket != old.socket) {
                let connected = self.rex.target() == old.target || self.background.contains_key(&old.target);
                self.connection(&old.target, false);
                if connected && let Some(h) = new {
                    self.connect_host(h.clone());
                }
            }
        }
        for h in next {
            if h.startup && !self.settings.hosts.iter().any(|old| old.target == h.target && old.startup) {
                self.connect_host(h.clone());
            }
        }
        // A nickname edit changes the sidebar without any news from Rex.
        self.rex.invalidate();
    }

    /// The sidebar and workspace keys share one order: local, then Settings' hosts.
    fn sidebar_hosts(&self) -> impl Iterator<Item = (&Client, &str)> {
        std::iter::once(("", ""))
            .chain(self.settings.hosts.iter().map(|h| (h.target.as_str(), h.nickname.as_str())))
            .filter_map(|(target, nickname)| {
                let client = if target == self.rex.target() { &self.rex } else { self.background.get(target)? };
                Some((client, nickname))
            })
    }

    pub fn navigate_workspace(&mut self, action: crate::keymap::Action) {
        use crate::keymap::Action::*;
        let workspaces: Vec<_> = self.sidebar_hosts().flat_map(|(client, _)| {
            client.model.sessions.iter().map(move |s| (client, s.session_id.as_str()))
        }).collect();
        // Cached sessions keep their sidebar positions, but Rex rejects navigation while reconnecting.
        let destination = match action {
            GoWorkspace(n @ 1..=9) => workspaces.get(usize::from(n) - 1).filter(|(c, _)| c.model.connected),
            NextWorkspace | PreviousWorkspace => {
                let current = workspaces.iter().position(|&(c, id)| c.target() == self.rex.target() && self.rex.model.selected.as_deref() == Some(id));
                let next = action == NextWorkspace;
                let (before, after) = workspaces.split_at(current.map_or(0, |i| i + usize::from(next)));
                let mut cycle = after.iter().chain(before).filter(|(c, _)| c.model.connected);
                if next { cycle.next() } else { cycle.next_back() }
            }
            _ => return,
        };
        let Some(&(client, session)) = destination else { return };
        let (target, session) = (client.target().to_owned(), session.to_owned());
        if self.activate(&target) {
            self.rex.show(session, None);
        }
    }

    pub fn snapshot(&self) -> String {
        let mut snapshot = self.rex.snapshot(|id| self.agents.get(id).map(|p| p.conversation.title()));
        // Labels come from current settings, not the tunnel's startup configuration.
        let groups: Vec<_> = self.sidebar_hosts()
            .map(|(client, nickname)| {
                let mut group = client.group();
                if !nickname.is_empty() {
                    group["nickname"] = nickname.into();
                }
                group
            })
            .collect();
        snapshot["hosts"] = groups.into();
        snapshot.to_string()
    }
}
