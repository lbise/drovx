//! This client's own tab per session (#237) on the production host worker, against a small
//! fake Rex server that keeps sessions, tabs and an active tab, and lets a second client
//! change them underneath.
use super::*;

const S: &str = SESSION;
const R: &str = OTHER;

#[derive(Clone)]
struct Tab {
    id: String,
    blocks: Vec<String>,
    focused: Option<String>,
}

#[derive(Clone)]
struct Sess {
    id: String,
    tabs: Vec<Tab>,
    active: Option<String>,
    revision: u64,
}

enum Closed {
    Tab(String, usize, Tab),
    Session(usize, Sess),
}

/// A request as it arrived, with the server's active tab in its session at that moment.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    payload: Value,
    active: Option<String>,
}

#[derive(Default)]
struct Fake {
    sessions: Vec<Sess>,
    seq: u64,
    closed: Vec<Closed>,
    log: Vec<Seen>,
    next: u32,
    /// Another client opens and focuses a tab just before a `session.new_window` reply.
    interleave: bool,
    /// Where `focus_history.reverse` goes.
    history: Option<(String, String)>,
    /// The tab a config `client.action` focuses, as a Lua action may.
    action_switch: Option<String>,
    /// Refuse `session.focus_window`, as for a tab that just closed.
    refuse_focus: bool,
    /// Accept `session.focus_window` but leave the active tab, as when another client
    /// switches it straight back.
    focus_undone: bool,
    /// Another client focuses this tab while a `session.move_block` is handled.
    switch_on_move: Option<String>,
}

fn tab(id: &str, blocks: &[&str]) -> Tab {
    Tab {
        id: id.into(),
        blocks: blocks.iter().map(|b| (*b).into()).collect(),
        focused: blocks.first().map(|b| (*b).into()),
    }
}

fn layout(blocks: &[String]) -> Value {
    match blocks {
        [] => Value::Null,
        [one] => json!({"block_id": one}),
        [first, rest @ ..] => json!({"split": {"direction": "horizontal", "ratio": 0.5,
            "before": {"block_id": first}, "after": layout(rest)}}),
    }
}

type Reply = std::result::Result<Value, &'static str>;

impl Fake {
    fn with(sessions: Vec<(&str, Vec<Tab>, &str)>) -> Self {
        Self {
            sessions: sessions
                .into_iter()
                .map(|(id, tabs, active)| Sess {
                    id: id.into(),
                    tabs,
                    active: Some(active.into()),
                    revision: 1,
                })
                .collect(),
            ..Default::default()
        }
    }

    fn session(&mut self, id: &str) -> Option<&mut Sess> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    fn view(&self, id: &str) -> Value {
        let s = self.sessions.iter().find(|s| s.id == id).unwrap();
        json!({
            "session_id": s.id, "label": s.id, "revision": s.revision,
            "active_window_id": s.active,
            "windows": s.tabs.iter().map(|t| json!({
                "window_id": t.id, "label": t.id, "focused_block_id": t.focused,
                "layers": if t.blocks.is_empty() { json!([]) } else { json!([{
                    "kind": "tiled", "bounds": [0, 0, 1, 1], "layout": layout(&t.blocks),
                    "blocks": t.blocks.iter().map(|b| json!({"block_id": b,
                        "creator_name": activity::TERMINAL})).collect::<Vec<_>>(),
                }]) },
            })).collect::<Vec<_>>(),
        })
    }

    fn listed(&self) -> Value {
        json!(
            self.sessions
                .iter()
                .map(|s| json!({"session_id": s.id, "label": s.id}))
                .collect::<Vec<_>>()
        )
    }

    /// The session's layout changed: a new revision and its event.
    fn changed(&mut self, id: &str) -> Value {
        self.seq += 1;
        let s = self.session(id).unwrap();
        s.revision += 1;
        let revision = s.revision;
        json!({"type": "event", "seq": self.seq, "payload": {"type": "session_event",
            "payload": {"session_id": id, "event": {"type": "session_view_changed",
            "payload": {"revision": revision}}}}})
    }

    fn focus(
        &mut self,
        session: &str,
        window: &str,
    ) -> std::result::Result<Vec<Value>, &'static str> {
        let s = self.session(session).ok_or("session_not_found")?;
        if !s.tabs.iter().any(|t| t.id == window) {
            return Err("conflict");
        }
        s.active = Some(window.into());
        Ok(vec![self.changed(session)])
    }

    fn new_tab(&mut self, session: &str, focus: bool) -> (String, Vec<Value>) {
        self.next += 1;
        let id = format!("n{}", self.next);
        let block = format!("block:{id}");
        let s = self.session(session).unwrap();
        s.tabs.push(tab(&id, &[&block]));
        if focus {
            s.active = Some(id.clone());
        }
        (id, vec![self.changed(session)])
    }

    /// Close a tab; the one now at its place, or the last, becomes active if it was.
    fn close(&mut self, session: &str, window: &str) -> Vec<Value> {
        let s = self.session(session).unwrap();
        let index = s.tabs.iter().position(|t| t.id == window).unwrap();
        let closed = s.tabs.remove(index);
        if s.active.as_deref() == Some(window) {
            s.active = s
                .tabs
                .get(index.min(s.tabs.len() - 1))
                .map(|t| t.id.clone());
        }
        self.closed.push(Closed::Tab(session.into(), index, closed));
        vec![self.changed(session)]
    }

    fn handle(&mut self, method: &str, payload: &Value) -> (Reply, Vec<Value>) {
        let session = payload["session_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let active = self
            .sessions
            .iter()
            .find(|s| s.id == session)
            .and_then(|s| s.active.clone());
        self.log.push(Seen {
            method: method.into(),
            payload: payload.clone(),
            active,
        });
        let exists = self.sessions.iter().any(|s| s.id == session);
        match method {
            "session.bootstrap" => {
                let mut boot = serde_json::to_value(boot()).unwrap();
                boot["attach_all"]["sessions"] = self.listed();
                match payload["attach_session_ids"].as_array() {
                    Some(ids) => {
                        boot["selected_session"] = Value::Null;
                        boot["attached_sessions"] = json!(
                            ids.iter()
                                .filter_map(Value::as_str)
                                .filter(|id| self.sessions.iter().any(|s| s.id == *id))
                                .map(|id| json!({"session": {"session_id": id, "label": id},
                                    "view": self.view(id)}))
                                .collect::<Vec<_>>()
                        );
                    }
                    None => {
                        let id = self.sessions[0].id.clone();
                        boot["selected_session"] = json!({"session": {"session_id": id,
                            "label": id}, "view": self.view(&id)});
                    }
                }
                (Ok(boot), vec![])
            }
            "session.attach_all" => (Ok(json!({"sessions": self.listed()})), vec![]),
            "session.attach" | "session.view" if !exists => (Err("session_not_found"), vec![]),
            "session.attach" => (
                Ok(json!({"client_id": "client:test", "view": self.view(&session)})),
                vec![],
            ),
            "session.view" => (Ok(self.view(&session)), vec![]),
            "session.focus_window" if self.refuse_focus => (Err("conflict"), vec![]),
            "session.focus_window" if self.focus_undone => {
                (Ok(json!({})), vec![self.changed(&session)])
            }
            "session.focus_window" => {
                match self.focus(&session, payload["window_id"].as_str().unwrap()) {
                    Ok(events) => (Ok(json!({})), events),
                    Err(code) => (Err(code), vec![]),
                }
            }
            "session.new_window" => {
                let mut events = Vec::new();
                if self.interleave {
                    events.extend(self.new_tab(&session, true).1);
                }
                let (id, more) = self.new_tab(&session, payload["focus"] != json!(false));
                events.extend(more);
                if self.interleave {
                    events.extend(self.new_tab(&session, true).1);
                }
                let revision = self.session(&session).unwrap().revision;
                (
                    Ok(
                        json!({"window_id": id, "block_ids": [format!("block:{id}")],
                        "revision": revision}),
                    ),
                    events,
                )
            }
            "session.close_window" => {
                let events = self.close(&session, payload["window_id"].as_str().unwrap());
                (Ok(json!({})), events)
            }
            "session.destroy" => {
                let index = self.sessions.iter().position(|s| s.id == session).unwrap();
                let gone = self.sessions.remove(index);
                self.closed.push(Closed::Session(index, gone));
                self.seq += 1;
                let event = json!({"type": "event", "seq": self.seq, "payload": {
                    "type": "session_destroyed", "payload": {"session_id": session}}});
                (Ok(json!({})), vec![event])
            }
            "client.undo_close" => match self.closed.pop() {
                Some(Closed::Tab(session, index, tab)) => {
                    let id = tab.id.clone();
                    let s = self.session(&session).unwrap();
                    s.tabs.insert(index.min(s.tabs.len()), tab);
                    s.active = Some(id.clone());
                    let events = vec![self.changed(&session)];
                    (Ok(json!({"session_id": session, "window_id": id})), events)
                }
                Some(Closed::Session(index, s)) => {
                    let id = s.id.clone();
                    self.sessions.insert(index, s);
                    (Ok(json!({"session_id": id})), vec![])
                }
                None => (Err("not_found"), vec![]),
            },
            "session.focus_next_window" | "session.focus_previous_window" => {
                let s = self.session(&session).unwrap();
                let at = s
                    .tabs
                    .iter()
                    .position(|t| Some(&t.id) == s.active.as_ref())
                    .unwrap();
                let to = if method.ends_with("next_window") {
                    (at + 1).min(s.tabs.len() - 1)
                } else {
                    at.saturating_sub(1)
                };
                s.active = Some(s.tabs[to].id.clone());
                (Ok(json!({})), vec![self.changed(&session)])
            }
            "session.focus_block" => {
                let block = payload["block_id"].as_str().unwrap();
                let s = self.session(&session).unwrap();
                let window = s.tabs.iter().find(|t| t.blocks.iter().any(|b| b == block));
                s.active = window.map(|t| t.id.clone());
                (Ok(json!({})), vec![self.changed(&session)])
            }
            // The moved block goes beside its anchor. Moving the active tab's focused pane
            // takes the active tab with it; any other pane leaves it.
            "session.move_block" => {
                let block = payload["block_id"].as_str().unwrap().to_owned();
                let anchor = payload["anchor_block_id"].as_str().unwrap();
                let s = self.session(&session).unwrap();
                let from = s
                    .tabs
                    .iter()
                    .position(|t| t.blocks.contains(&block))
                    .unwrap();
                let to = s
                    .tabs
                    .iter()
                    .position(|t| t.blocks.iter().any(|b| b == anchor))
                    .unwrap();
                let focused = s.active.as_ref() == Some(&s.tabs[from].id)
                    && s.tabs[from].focused.as_ref() == Some(&block);
                s.tabs[from].blocks.retain(|b| *b != block);
                s.tabs[from].focused = s.tabs[from].blocks.first().cloned();
                s.tabs[to].blocks.push(block);
                if focused {
                    s.active = Some(s.tabs[to].id.clone());
                }
                if let Some(window) = self.switch_on_move.take() {
                    self.session(&session).unwrap().active = Some(window);
                }
                (Ok(json!({})), vec![self.changed(&session)])
            }
            "focus_history.reverse" => {
                let (session, window) = self.history.clone().unwrap();
                let events = self.focus(&session, &window).unwrap();
                (
                    Ok(json!({"reversed": true, "cursor": 1, "session_id": session,
                        "window_id": window})),
                    events,
                )
            }
            "client.action" => {
                let mut events = Vec::new();
                if let Some(window) = self.action_switch.take() {
                    events = self.focus(&session, &window).unwrap();
                }
                (Ok(json!({"client_actions": []})), events)
            }
            "data.connect" => (Err("not_found"), vec![]),
            _ => (Ok(json!({})), vec![]),
        }
    }

    fn count(&self, method: &str) -> usize {
        self.log.iter().filter(|s| s.method == method).count()
    }
}

type Act = Box<dyn FnOnce(&mut Fake) -> Vec<Value> + Send>;

enum Other {
    /// Change the state, send the events, then say so.
    Act(Act, tokio::sync::oneshot::Sender<()>),
    Hang,
}

/// The fake server and its second client.
struct Server {
    fake: Arc<Mutex<Fake>>,
    other: tokio::sync::mpsc::UnboundedSender<Other>,
    task: tokio::task::JoinHandle<()>,
    endpoint: String,
}

impl Server {
    async fn start(fake: Fake) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let fake = Arc::new(Mutex::new(fake));
        let (other, mut acts) = tokio::sync::mpsc::unbounded_channel();
        let shared = fake.clone();
        let task = tokio::spawn(async move {
            loop {
                let mut ws = accept(&listener, "rex.control.v1").await;
                welcome(&mut ws, 21).await;
                loop {
                    tokio::select! {
                        message = ws.next() => {
                            let text = match message {
                                Some(Ok(Message::Text(text))) => text,
                                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                                Some(Ok(_)) => continue,
                            };
                            let request: Value = serde_json::from_str(&text).unwrap();
                            let method = request["method"].as_str().unwrap_or_default().to_owned();
                            let (result, events) = shared.lock().unwrap().handle(&method, &request["payload"]);
                            let seq = shared.lock().unwrap().seq;
                            let response = match result {
                                Ok(payload) => json!({"type": "response", "id": request["id"],
                                    "seq": seq, "payload": payload}),
                                Err(code) => json!({"type": "response", "id": request["id"],
                                    "error": {"code": code, "message": "fake refusal",
                                    "status": if code == "conflict" { 409 } else { 404 }}}),
                            };
                            send(&mut ws, response).await;
                            for event in events {
                                send(&mut ws, event).await;
                            }
                        }
                        act = acts.recv() => match act {
                            Some(Other::Act(act, done)) => {
                                let events = act(&mut shared.lock().unwrap());
                                for event in events {
                                    send(&mut ws, event).await;
                                }
                                let _ = done.send(());
                            }
                            Some(Other::Hang) => break,
                            None => return,
                        },
                    }
                }
            }
        });
        Self {
            fake,
            other,
            task,
            endpoint,
        }
    }

    /// What another client does: changes the server's state and its events go out.
    async fn other(&self, act: impl FnOnce(&mut Fake) -> Vec<Value> + Send + 'static) {
        let (done, sent) = tokio::sync::oneshot::channel();
        self.other.send(Other::Act(Box::new(act), done)).unwrap();
        sent.await.unwrap();
    }

    fn with<T>(&self, read: impl FnOnce(&mut Fake) -> T) -> T {
        read(&mut self.fake.lock().unwrap())
    }

    fn spawn(&self, visible: bool) -> HostConnection {
        HostConnection::spawn(self.endpoint.clone(), None, None, None, visible, None)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn tab_of(m: &HostModel, session: &str) -> Option<String> {
    m.active_window_id(session).map(str::to_owned)
}

/// The tab this client shows in `session` once its view has `revision`.
async fn shown(host: &HostConnection, session: &str, revision: u64) -> Option<String> {
    until(host, |m| {
        m.views.get(session).is_some_and(|v| v.revision >= revision)
    })
    .await;
    tab_of(&host.model.lock().unwrap(), session)
}

fn revision(server: &Server, session: &str) -> u64 {
    server.with(|f| f.session(session).unwrap().revision)
}

async fn navigated(host: &HostConnection, id: u64, session: &str, window: Option<&str>) {
    host.commands
        .send(HostCommand::Navigate {
            id,
            deadline: Instant::now() + Duration::from_secs(8),
            session: session.into(),
            window: window.map(str::to_owned),
            block: None,
        })
        .unwrap();
    until(host, |m| m.navigation_result == Some((id, true))).await;
}

fn request(host: &HostConnection, method: &str, mut payload: Value) {
    payload["session_id"] = json!(payload["session_id"].as_str().unwrap_or(S));
    host.commands
        .send(HostCommand::Request {
            method: method.into(),
            payload,
        })
        .unwrap();
}

/// Wait until the fake has seen `count` requests of `method`, then for the worker's follow-up.
async fn served(server: &Server, host: &HostConnection, method: &str, count: usize) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while server.with(|f| f.count(method)) < count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{method} #{count} never arrived"));
    // A refresh ends every request; wait for the view the fake has now.
    let revision = revision(server, S);
    until(host, |m| {
        m.views.get(S).is_none_or(|v| v.revision >= revision)
    })
    .await;
}

fn sent_after(server: &Server, from: usize) -> Vec<Seen> {
    server.with(|f| f.log[from..].to_vec())
}

fn log_len(server: &Server) -> usize {
    server.with(|f| f.log.len())
}

#[tokio::test]
async fn another_clients_new_tab_is_neither_shown_nor_streamed() {
    let server = Server::start(Fake::with(vec![(S, vec![tab("t1", &["block:t1"])], "t1")])).await;
    let host = server.spawn(true);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1") && m.terminals.contains_key("block:t1")
    })
    .await;
    assert_eq!(host.model.lock().unwrap().local_tabs[S].window_id, "t1");
    // Another client opens a tab and focuses it.
    server.other(|f| f.new_tab(S, true).1).await;
    assert_eq!(shown(&host, S, 2).await.as_deref(), Some("t1"));
    {
        let m = host.model.lock().unwrap();
        assert_eq!(m.server_active_window_id(S), Some("n1"));
        assert_eq!(m.window().unwrap().window_id.as_deref(), Some("t1"));
        assert_eq!(m.focused(), Some("block:t1"));
        assert!(
            !m.terminals.contains_key("block:n1"),
            "the other tab is not streamed"
        );
    }
    assert!(
        server.with(|f| f
            .log
            .iter()
            .all(|s| s.method != "data.connect" || s.payload["block_id"] == "block:t1")),
        "data.connect only for this client's tab"
    );
    // Choosing the other tab here shows it, and the other client's later switch back
    // does not move this one.
    navigated(&host, 1, S, Some("n1")).await;
    assert_eq!(
        tab_of(&host.model.lock().unwrap(), S).as_deref(),
        Some("n1")
    );
    until(&host, |m| m.terminals.contains_key("block:n1")).await;
    server.other(|f| f.focus(S, "t1").unwrap()).await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("n1"));
}

#[tokio::test]
async fn a_new_tab_is_shown_from_its_reply_not_from_whatever_landed_last() {
    let server = Server::start(Fake::with(vec![(S, vec![tab("t1", &[])], "t1")])).await;
    let host = server.spawn(false);
    until(&host, |m| tab_of(m, S).as_deref() == Some("t1")).await;
    server.with(|f| f.interleave = true);
    request(&host, "session.new_window", json!({"focus": true}));
    served(&server, &host, "session.new_window", 1).await;
    // n1 by another client, then this client's n2, then n3 by another client.
    until(&host, |m| tab_of(m, S).as_deref() == Some("n2")).await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("n2"));
    server.with(|f| f.interleave = false);
    // A tab opened without focus leaves this client where it is.
    request(&host, "session.new_window", json!({"focus": false}));
    served(&server, &host, "session.new_window", 2).await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("n2"));
    assert_eq!(server.with(|f| f.session(S).unwrap().tabs.len()), 5);
}

#[tokio::test]
async fn closes_undo_and_focus_history_choose_this_clients_tab() {
    let server = Server::start(Fake::with(vec![
        (
            S,
            vec![tab("t1", &[]), tab("t2", &[]), tab("t3", &[])],
            "t2",
        ),
        (R, vec![tab("r1", &[]), tab("r2", &[])], "r1"),
    ]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| tab_of(m, S).as_deref() == Some("t2")).await;
    let epoch = host.model.lock().unwrap().connection_epoch;
    // Another client focuses t1 and closes this client's tab: the one now in its place.
    server
        .other(|f| {
            let mut events = f.focus(S, "t1").unwrap();
            events.extend(f.close(S, "t2"));
            events
        })
        .await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("t3"));
    assert_eq!(
        server
            .with(|f| f.session(S).unwrap().active.clone())
            .as_deref(),
        Some("t1")
    );
    // This client undoes the close: it shows the tab it brought back.
    host.commands
        .send(HostCommand::UndoClose { epoch })
        .unwrap();
    until(&host, |m| tab_of(m, S).as_deref() == Some("t2")).await;
    // This client closes its own tab, then the session it is in, and undoes both.
    host.commands
        .send(HostCommand::Close {
            kind: HumanClose::Tab,
            payload: json!({"session_id": S, "window_id": "t2"}),
            epoch: None,
        })
        .unwrap();
    until(&host, |m| {
        m.views.get(S).is_some_and(|v| v.windows.len() == 2)
            && tab_of(m, S).as_deref() == Some("t3")
    })
    .await;
    host.commands
        .send(HostCommand::UndoClose { epoch })
        .unwrap();
    until(&host, |m| tab_of(m, S).as_deref() == Some("t2")).await;

    // Focus history steps back to a tab of another session: that session and that tab.
    server.with(|f| f.history = Some((R.into(), "r2".into())));
    host.commands
        .send(HostCommand::ReverseFocusHistory {
            epoch,
            id: 1,
            scope: FocusHistoryScope::Any,
            cursor: None,
            deadline: Instant::now() + Duration::from_secs(8),
        })
        .unwrap();
    until(&host, |m| m.selected.as_deref() == Some(R)).await;
    {
        let m = host.model.lock().unwrap();
        assert_eq!(tab_of(&m, R).as_deref(), Some("r2"));
        assert_eq!(m.window().unwrap().window_id.as_deref(), Some("r2"));
        assert_eq!(tab_of(&m, S).as_deref(), Some("t2"), "S keeps its own tab");
    }

    // A destroyed and restored session starts again on the server's tab.
    host.commands
        .send(HostCommand::Close {
            kind: HumanClose::Session,
            payload: json!({"session_id": R}),
            epoch: None,
        })
        .unwrap();
    until(&host, |m| {
        !m.local_tabs.contains_key(R) && m.selected.as_deref() != Some(R)
    })
    .await;
    host.commands
        .send(HostCommand::UndoClose { epoch })
        .unwrap();
    until(&host, |m| {
        m.selected.as_deref() == Some(R) && m.views.contains_key(R)
    })
    .await;
    assert_eq!(
        tab_of(&host.model.lock().unwrap(), R).as_deref(),
        Some("r2")
    );
}

#[tokio::test]
async fn relative_verbs_and_coming_back_align_the_server_only_when_it_drifted() {
    let server = Server::start(Fake::with(vec![
        (S, vec![tab("t1", &[]), tab("t2", &[])], "t1"),
        (R, vec![tab("r1", &[])], "r1"),
    ]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1")
    })
    .await;
    // In step: the verb goes alone.
    let from = log_len(&server);
    request(
        &host,
        "session.focus_direction",
        json!({"direction": "right"}),
    );
    served(&server, &host, "session.focus_direction", 1).await;
    let sent = sent_after(&server, from);
    assert_eq!(
        sent.iter()
            .filter(|s| s.method == "session.focus_window")
            .count(),
        0
    );
    // Another client moves the server's tab: the verb acts on this client's tab.
    server.other(|f| f.focus(S, "t2").unwrap()).await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("t1"));
    let from = log_len(&server);
    request(&host, "session.focus_next_pane", json!({"wrap": true}));
    served(&server, &host, "session.focus_next_pane", 1).await;
    let sent = sent_after(&server, from);
    let focus = sent
        .iter()
        .position(|s| s.method == "session.focus_window")
        .unwrap();
    let verb = sent
        .iter()
        .position(|s| s.method == "session.focus_next_pane")
        .unwrap();
    assert!(focus < verb, "{sent:?}");
    assert_eq!(sent[focus].payload["window_id"], "t1");
    assert_eq!(sent[verb].active.as_deref(), Some("t1"));

    // Away to R, while another client moves S's tab, then back to S without naming a tab:
    // the server is told this client's tab, which records it in focus history.
    navigated(&host, 1, R, None).await;
    server.other(|f| f.focus(S, "t2").unwrap()).await;
    let latest = revision(&server, S);
    shown(&host, S, latest).await;
    let from = log_len(&server);
    navigated(&host, 2, S, None).await;
    let sent = sent_after(&server, from);
    assert!(
        sent.iter()
            .any(|s| s.method == "session.focus_window" && s.payload["window_id"] == "t1"),
        "{sent:?}"
    );
    assert!(
        !sent
            .iter()
            .any(|s| s.method == "session.view" && s.payload["session_id"] == S),
        "the focus records the visit, not a view read: {sent:?}"
    );
    assert_eq!(
        tab_of(&host.model.lock().unwrap(), S).as_deref(),
        Some("t1")
    );
    // In step again: coming back reads the view as before.
    navigated(&host, 3, R, None).await;
    let from = log_len(&server);
    navigated(&host, 4, S, None).await;
    let sent = sent_after(&server, from);
    assert!(
        !sent.iter().any(|s| s.method == "session.focus_window"),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|s| s.method == "session.view" && s.payload["session_id"] == S)
    );
}

#[tokio::test]
async fn dropped_events_and_reconnects_keep_the_tab_or_its_neighbour() {
    let server = Server::start(Fake::with(vec![(
        S,
        vec![tab("t1", &[]), tab("t2", &[]), tab("t3", &[])],
        "t1",
    )]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1")
    })
    .await;
    navigated(&host, 1, S, Some("t2")).await;
    // Another client focuses t3 and its event is lost.
    server
        .other(|f| {
            f.session(S).unwrap().active = Some("t3".into());
            f.session(S).unwrap().revision += 1;
            f.seq += 1;
            vec![
                json!({"type": "event", "seq": f.seq, "payload": {"type": "event_dropped",
            "payload": {"session_id": S, "event_type": "session_view_changed"}}}),
            ]
        })
        .await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("t2"));
    // A reconnect keeps it.
    let epoch = host.model.lock().unwrap().connection_epoch;
    host.commands.send(HostCommand::Reconnect).unwrap();
    host.commands.send(HostCommand::Reconnect).unwrap();
    until(&host, |m| {
        m.connected && m.connection_epoch > epoch && m.views.contains_key(S)
    })
    .await;
    assert_eq!(
        tab_of(&host.model.lock().unwrap(), S).as_deref(),
        Some("t2")
    );
    // The tab closes while this client is away: its neighbour, by its saved place.
    let epoch = host.model.lock().unwrap().connection_epoch;
    server.other.send(Other::Hang).unwrap();
    until(&host, |m| !m.connected).await;
    server.with(|f| {
        f.close(S, "t2");
    });
    host.commands.send(HostCommand::Reconnect).unwrap();
    until(&host, |m| {
        m.connected && m.connection_epoch > epoch && m.views.contains_key(S)
    })
    .await;
    let m = host.model.lock().unwrap();
    assert_eq!(tab_of(&m, S).as_deref(), Some("t3"));
    assert_eq!(m.local_tabs[S].index, 1);
}

fn action(host: &HostConnection, name: &str) {
    let mut request = rexrs::api::client::Action::new(name).origin("key");
    request.session_id = Some(S.into());
    host.commands
        .send(HostCommand::Action {
            generation: 0,
            request: Box::new(request),
        })
        .unwrap();
}

#[tokio::test]
async fn a_config_action_shows_the_tab_it_switched_to_but_a_block_action_does_not() {
    let server = Server::start(Fake::with(vec![(
        S,
        vec![tab("t1", &[]), tab("t2", &[]), tab("t3", &[])],
        "t1",
    )]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1")
    })
    .await;
    server.other(|f| f.focus(S, "t2").unwrap()).await;
    let latest = revision(&server, S);
    shown(&host, S, latest).await;
    // The action runs on this client's tab and switches nothing: still t1.
    let from = log_len(&server);
    action(&host, "layout");
    served(&server, &host, "client.action", 1).await;
    let sent = sent_after(&server, from);
    let action_at = sent
        .iter()
        .position(|s| s.method == "client.action")
        .unwrap();
    assert_eq!(sent[action_at].active.as_deref(), Some("t1"), "{sent:?}");
    until(&host, |m| m.actions_in_flight == 0).await;
    assert_eq!(
        tab_of(&host.model.lock().unwrap(), S).as_deref(),
        Some("t1")
    );
    // A config action that switches the tab: this client follows it.
    server.with(|f| f.action_switch = Some("t3".into()));
    action(&host, "next_project");
    served(&server, &host, "client.action", 2).await;
    until(&host, |m| tab_of(m, S).as_deref() == Some("t3")).await;
    // A block action is never aligned or followed.
    server.with(|f| f.action_switch = Some("t1".into()));
    let from = log_len(&server);
    action(&host, "com.superlogical.terminal.copy");
    served(&server, &host, "client.action", 3).await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("t3"));
    assert!(
        !sent_after(&server, from)
            .iter()
            .any(|s| s.method == "session.focus_window")
    );
}

fn move_block(host: &HostConnection, block: &str, anchor: &str) {
    request(
        host,
        "session.move_block",
        json!({"block_id": block, "anchor_block_id": anchor}),
    );
}

#[tokio::test]
async fn moving_a_pane_shows_its_tab_only_when_it_was_the_focused_pane() {
    let server = Server::start(Fake::with(vec![(
        S,
        vec![
            tab("t1", &["block:a", "block:x"]),
            tab("t2", &["block:b"]),
            tab("t3", &["block:c"]),
        ],
        "t1",
    )]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1")
    })
    .await;
    // An unfocused pane, while another client switches the server to t3 at the same moment:
    // this client stays where it is.
    server.with(|f| f.switch_on_move = Some("t3".into()));
    move_block(&host, "block:x", "block:b");
    served(&server, &host, "session.move_block", 1).await;
    assert_eq!(
        server
            .with(|f| f.session(S).unwrap().active.clone())
            .as_deref(),
        Some("t3")
    );
    assert_eq!(
        tab_of(&host.model.lock().unwrap(), S).as_deref(),
        Some("t1")
    );
    // The focused pane: this client goes with it, although another client had already left
    // the server on that tab (so the server's tab does not change).
    server.other(|f| f.focus(S, "t2").unwrap()).await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("t1"));
    move_block(&host, "block:a", "block:b");
    served(&server, &host, "session.move_block", 2).await;
    until(&host, |m| tab_of(m, S).as_deref() == Some("t2")).await;
}

#[tokio::test]
async fn focusing_a_pane_shows_its_tab_even_when_the_server_is_already_there() {
    let server = Server::start(Fake::with(vec![(
        S,
        vec![tab("t1", &["block:a"]), tab("t2", &["block:b"])],
        "t1",
    )]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1")
    })
    .await;
    server.other(|f| f.focus(S, "t2").unwrap()).await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("t1"));
    request(&host, "session.focus_block", json!({"block_id": "block:b"}));
    served(&server, &host, "session.focus_block", 1).await;
    until(&host, |m| tab_of(m, S).as_deref() == Some("t2")).await;
    // Zooming a pane of the tab on screen keeps it, whatever the server had.
    server.other(|f| f.focus(S, "t1").unwrap()).await;
    request(&host, "session.zoom_block", json!({"block_id": "block:b"}));
    served(&server, &host, "session.zoom_block", 1).await;
    assert_eq!(
        tab_of(&host.model.lock().unwrap(), S).as_deref(),
        Some("t2")
    );
}

#[tokio::test]
async fn a_config_action_is_not_sent_when_the_server_cannot_show_this_clients_tab() {
    let server = Server::start(Fake::with(vec![(
        S,
        vec![tab("t1", &[]), tab("t2", &[])],
        "t1",
    )]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1")
    })
    .await;
    server.other(|f| f.focus(S, "t2").unwrap()).await;
    let latest = revision(&server, S);
    shown(&host, S, latest).await;
    server.with(|f| f.refuse_focus = true);
    action(&host, "layout");
    until(&host, |m| m.notice.as_deref() == Some(ACTION_NOT_ALIGNED)).await;
    // Anything sent after it arrives after it: the action never went.
    request(
        &host,
        "session.set_window_label",
        json!({"window_id": "t1", "label": "x"}),
    );
    served(&server, &host, "session.set_window_label", 1).await;
    assert_eq!(server.with(|f| f.count("session.focus_window")), 1);
    assert_eq!(server.with(|f| f.count("client.action")), 0);
    assert_eq!(
        tab_of(&host.model.lock().unwrap(), S).as_deref(),
        Some("t1")
    );
}

#[tokio::test]
async fn a_config_action_is_not_sent_when_the_server_still_shows_another_tab_after_aligning() {
    let server = Server::start(Fake::with(vec![(
        S,
        vec![tab("t1", &[]), tab("t2", &[])],
        "t1",
    )]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1")
    })
    .await;
    server.other(|f| f.focus(S, "t2").unwrap()).await;
    let latest = revision(&server, S);
    shown(&host, S, latest).await;
    // The focus succeeds, but the view read after it still names t2.
    server.with(|f| f.focus_undone = true);
    action(&host, "layout");
    until(&host, |m| m.notice.as_deref() == Some(ACTION_NOT_ALIGNED)).await;
    request(
        &host,
        "session.set_window_label",
        json!({"window_id": "t1", "label": "x"}),
    );
    served(&server, &host, "session.set_window_label", 1).await;
    assert_eq!(server.with(|f| f.count("session.focus_window")), 1);
    assert_eq!(server.with(|f| f.count("client.action")), 0);
    let m = host.model.lock().unwrap();
    assert_eq!(m.server_active_window_id(S), Some("t2"));
    assert_eq!(tab_of(&m, S).as_deref(), Some("t1"));
}

#[tokio::test]
async fn coming_back_after_this_clients_tab_closed_unseen_settles_on_its_neighbour() {
    let server = Server::start(Fake::with(vec![
        (S, vec![tab("t1", &[]), tab("t2", &[])], "t1"),
        (R, vec![tab("r1", &[])], "r1"),
    ]))
    .await;
    let host = server.spawn(false);
    until(&host, |m| {
        m.connected && tab_of(m, S).as_deref() == Some("t1")
    })
    .await;
    navigated(&host, 1, S, Some("t2")).await;
    navigated(&host, 2, R, None).await;
    server.other(|f| f.focus(S, "t1").unwrap()).await;
    let latest = revision(&server, S);
    assert_eq!(shown(&host, S, latest).await.as_deref(), Some("t2"));
    // Another client closes t2; its event has not reached this client yet.
    server.with(|f| {
        f.close(S, "t2");
    });
    let from = log_len(&server);
    navigated(&host, 3, S, None).await;
    let sent = sent_after(&server, from);
    assert!(
        sent.iter()
            .any(|s| s.method == "session.focus_window" && s.payload["window_id"] == "t2"),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|s| s.method == "session.view" && s.payload["session_id"] == S)
    );
    let m = host.model.lock().unwrap();
    assert_eq!(m.selected.as_deref(), Some(S));
    assert_eq!(tab_of(&m, S).as_deref(), Some("t1"));
}

#[tokio::test]
async fn a_startup_block_shows_its_tab() {
    let server = Server::start(Fake::with(vec![(
        S,
        vec![tab("t1", &["block:a"]), tab("t2", &["block:b"])],
        "t1",
    )]))
    .await;
    let host = HostConnection::spawn(
        server.endpoint.clone(),
        None,
        None,
        Some("block:b".into()),
        false,
        None,
    );
    until(&host, |m| m.connected).await;
    let m = host.model.lock().unwrap();
    assert_eq!(tab_of(&m, S).as_deref(), Some("t2"));
    assert_eq!(m.focused(), Some("block:b"));
}
