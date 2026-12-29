//! A real notification round trip; no login bus, Rex server, agent process or user files.
use super::*;
use crate::{AgentPane, agent::Conversation, notify, shard};
use rex_client::connection::activity::{BlockEvent, ProgramState::*, StatusRecord};
use std::sync::Mutex;

const PATH: &str = "/org/freedesktop/Notifications";
const SERVICE: &str = "org.freedesktop.Notifications";

struct Daemon {
    tx: flume::Sender<(u32, String, String)>,
    next: std::sync::atomic::AtomicU32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Daemon {
    fn get_server_information(&self) -> (&str, &str, &str, &str) {
        ("fixture", "fixture", "1", "1.2")
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app: &str,
        replaces: u32,
        _icon: &str,
        summary: String,
        body: String,
        actions: Vec<String>,
        _hints: HashMap<String, zbus::zvariant::OwnedValue>,
        _timeout: i32,
    ) -> u32 {
        assert_eq!(app, "drovx");
        assert_eq!(actions, ["default", "Show pane"]);
        self.tx.send((replaces, summary, body)).unwrap();
        if replaces == 0 { self.next.fetch_add(1, Ordering::Relaxed) } else { replaces }
    }
}

#[test]
fn agent_notifications() {
    if let Some(dir) = std::env::var_os("DROVX_NOTIFICATION_TEST") {
        let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap();
        assert!(bus.starts_with(&format!("unix:path={}/bus,", dir.to_string_lossy())));
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(exercise());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("bus.conf");
    std::fs::write(
        &config,
        format!(
            r#"<busconfig><type>session</type><listen>unix:path={}/bus</listen>
        <policy context="default"><allow own="*"/><allow send_destination="*"/><allow receive_sender="*"/></policy></busconfig>"#,
            dir.path().display()
        ),
    )
    .unwrap();
    let status = std::process::Command::new("dbus-run-session")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir.path())
        .env("DROVX_NOTIFICATION_TEST", dir.path())
        .arg(format!("--config-file={}", config.display()))
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
        .status()
        .unwrap();
    assert!(status.success());
}

async fn exercise() {
    let (tx, notes) = flume::unbounded();
    let service = Daemon { tx, next: 73.into() };
    let daemon =
        zbus::connection::Builder::session().unwrap().name(SERVICE).unwrap().serve_at(PATH, service).unwrap().build().await.unwrap();
    let size = (800., 600.);
    let spec = rune::AppSpec { poll: Some(crate::poll), ..rune::AppSpec::new("Test", size, crate::init, crate::view) };
    let app = rune::App::new(spec).on_focus(crate::window_focus);
    notify::install(app.handle());
    let mut rt = app.headless_runtime(size, rune::Env::new(true, 1.));
    let mut model = HostModel {
        connected: true,
        visible: true,
        selected: Some("s".into()),
        sessions: serde_json::from_value(json!([{"session_id": "s", "label": "Firmware"}])).unwrap(),
        ..Default::default()
    };
    model.views.insert(
        "s".into(),
        serde_json::from_value(json!({
            "revision": 1, "windows": [{"window_id": "one", "focused_block_id": "other",
            "layers": [{"kind": "tiled", "bounds":[0,0,1,1], "blocks": [{"block_id": "other"}, {"block_id": "agent"}],
                "layout":{"split":{"direction":"horizontal","ratio":0.5,"before":{"block_id":"other"},"after":{"block_id":"agent"}}}}]}]
        }))
        .unwrap(),
    );
    let model = Arc::new(Mutex::new(model));
    let (commands, requests) = flume::unbounded();
    let s = &mut rt.state;
    s.rex.host = Some(HostConnection { model: model.clone(), commands, wake: flume::unbounded().1 });
    let mut work = include_str!("../../../tests/fixtures/work.jsonl").lines();
    let lines = work.by_ref().take(58).collect::<Vec<_>>().join("\n").replace("parser test passes.", "parser test passes. See example.png");
    let asks = include_str!("../../../tests/fixtures/ask.jsonl")
        .lines()
        .take(10)
        .collect::<Vec<_>>()
        .join("\n")
        .replace("Which database should the cache use?", r"  Which database\t should the cache use?  \nMore details");
    for (block, recording) in [("agent", &lines), ("other", &asks)] {
        let conversation = Conversation::recorded(block, recording).unwrap();
        let dir = shard::dir(&s.root, shard::CHAT);
        let shard = shard::Shard::open_for(shard::CHAT, Some(block), &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit);
        s.agents.insert(
            block.into(),
            AgentPane { target: String::new(), block: block.into(), conversation, shard, reported: Default::default() },
        );
    }
    let agent = s.agents["agent"].conversation.clone();
    rt.frame(0.05);
    rt.window_focus(true);
    let report = |rt: &mut rune::Runtime<State>, state, live, text: &str| {
        let record = StatusRecord { state, live, msg: Some(text.into()), ..Default::default() };
        model.lock().unwrap().apply_block_event("s", "agent".into(), BlockEvent::StatusChanged { id: "pi".into(), record });
        rt.state.rex.invalidate();
        rt.frame(0.05);
    };
    let next = || notes.recv_timeout(Duration::from_secs(5)).unwrap();
    // Seen even though a different split has keyboard focus. Switching away is not a transition.
    report(&mut rt, Blocked, true, "Visible?");
    assert!(rt.state.rex.window_focused && rt.state.rex.shown().contains("agent"));
    rt.window_focus(false);
    report(&mut rt, Blocked, true, "Repeat?");
    report(&mut rt, Error, false, "Read back");
    // The status sweep won the race. report_seq::confirm only changes the live bit.
    let refresh = |rt: &mut rune::Runtime<State>| {
        rt.state.rex.invalidate();
        rt.frame(0.05);
    };
    model.lock().unwrap().activity.get_mut("agent").unwrap().get_mut("pi").unwrap().live = true;
    refresh(&mut rt);
    assert_eq!(next().1, "Error · Firmware");
    report(&mut rt, Error, true, "Repeat");
    // News can also arrive before a connection finishes reading the workspace list.
    model.lock().unwrap().connected = false;
    report(&mut rt, Done, true, "");
    model.lock().unwrap().connected = true;
    refresh(&mut rt);
    assert_eq!(next().1, "Done · Firmware");
    let sessions = std::mem::take(&mut model.lock().unwrap().sessions);
    report(&mut rt, Error, true, "");
    model.lock().unwrap().sessions = sessions;
    refresh(&mut rt);
    assert_eq!(next().1, "Error · Firmware");
    report(&mut rt, Working, true, "");
    report(&mut rt, Blocked, true, "Deploy to staging?");
    assert_eq!(next(), (73, "Needs you · Firmware".into(), "Deploy to staging?".into()));
    rt.window_focus(true);
    model.lock().unwrap().views.get_mut("s").unwrap().windows[0].zoomed_block_id = Some("other".into());
    report(&mut rt, Error, true, "401: Bearer private-secret");
    assert_eq!(next(), (73, "Error · Firmware".into(), "The agent couldn't sign in.".into()));
    rt.state.settings.notifications = serde_json::from_value(json!({"done": false})).unwrap();
    report(&mut rt, Done, true, "private");
    rt.state.settings.notifications = Default::default();
    report(&mut rt, Done, true, "still disabled for this turn");
    rt.state.rex.toggle_settings();
    report(&mut rt, Blocked, true, "<a href='file:///private'>secret</a>");
    assert_eq!(next().2, "The agent has a question for you.");
    let turn = agent.working_turn().unwrap();
    let editing = agent.view.lock().unwrap().chat.clone();
    agent.view.lock().unwrap().take(&serde_json::from_str(work.next().unwrap()).unwrap(), "me");
    report(&mut rt, Done, true, "private");
    let (_, summary, body) = next();
    assert_eq!(summary, "Done · Firmware");
    assert!(body.contains("edited 1 file") && body.contains("command"), "{body}");
    assert!(!body.contains("private"));
    // Replay with a Done read that overtook Done A / Working B / Done B. Chat
    // has completed A and has neither B nor a queued message to warn us about B.
    let completed = std::mem::replace(&mut agent.view.lock().unwrap().chat, editing);
    report(&mut rt, Working, true, "");
    agent.view.lock().unwrap().chat = completed;
    {
        let mut m = model.lock().unwrap();
        let r = m.activity.get_mut("agent").unwrap().get_mut("pi").unwrap();
        let mut read = StatusRecord { state: Done, ..Default::default() };
        read.observe_read(r);
        *r = read;
    }
    refresh(&mut rt);
    assert_eq!(next().2, "The agent finished its reply.");
    // A whole turn can fit between UI polls. The second Done isn't a repeat.
    model.lock().unwrap().apply_block_event(
        "s",
        "agent".into(),
        BlockEvent::StatusChanged { id: "pi".into(), record: StatusRecord { state: Working, live: true, ..Default::default() } },
    );
    report(&mut rt, Done, true, "again");
    let (_, again, body) = next();
    assert_eq!(again, summary);
    assert_eq!(body, "The agent finished its reply.", "AHP is one turn behind");
    agent.view.lock().unwrap().connected = false;
    assert!(agent.completed_work(turn.clone()).is_none());
    agent.view.lock().unwrap().connected = true;

    // The real viewer covers both splits, even in a focused window.
    rt.state.rex.close_settings();
    {
        let mut m = model.lock().unwrap();
        let w = &mut m.views.get_mut("s").unwrap().windows[0];
        w.zoomed_block_id = None;
        w.focused_block_id = Some("agent".into());
    }
    let picture = agent.describe()["turns"][0]["parts"][0]["pictures"][0]["id"].as_str().unwrap().to_owned();
    agent.inspect(&picture, None);
    for _ in 0..5 {
        refresh(&mut rt);
    }
    rt.click("viewer:agent:fullscreen");
    refresh(&mut rt);
    assert!(agent.fullscreen());
    let other = |rt: &mut rune::Runtime<State>, session, state, msg: &str| {
        let kind = (state == Blocked).then_some(rex_client::connection::activity::BlockedKind::Question);
        let record = StatusRecord { state, live: true, kind, msg: Some(msg.into()), ..Default::default() };
        model.lock().unwrap().apply_block_event(session, "other".into(), BlockEvent::StatusChanged { id: "pi".into(), record });
        refresh(rt);
    };
    // A mixed-build host can still emit a transient Blocked for a saved turn.
    let chat = rt.state.agents["other"].conversation.clone();
    let turn_id = |id: &str| chat.view.lock().unwrap().chat.as_mut().unwrap().active_turn.as_mut().unwrap().id = id.into();
    turn_id("past-0");
    other(&mut rt, "s", Blocked, "Historical question?");
    turn_id("t1");
    refresh(&mut rt); // Chat reached the live question while Rex still has the historical title.
    let title = "Which database should the cache use?";
    other(&mut rt, "s", Working, "");
    // Another saved request has the same first line as the live request.
    turn_id("past-1");
    other(&mut rt, "s", Blocked, title);
    turn_id("t1");
    refresh(&mut rt);
    other(&mut rt, "s", Working, "");
    other(&mut rt, "s", Blocked, title);
    assert_eq!(next(), (0, "Needs you · Firmware".into(), title.into()));
    // A later turn must not supply work to a notification still waiting on the desktop.
    agent.view.lock().unwrap().take(&serde_json::from_str(work.next().unwrap()).unwrap(), "me");
    assert!(agent.completed_work(turn).is_none());
    rt.window_focus(false);
    report(&mut rt, Error, true, "timeout");
    assert_eq!(next().0, 73, "no duplicate for the same open question");
    // A different request in the same turn may repeat the exact title.
    other(&mut rt, "s", Working, "");
    {
        let mut view = chat.view.lock().unwrap();
        let turn = view.chat.as_mut().unwrap().active_turn.as_mut().unwrap();
        for part in &mut turn.response_parts {
            if let ahp_types::state::ResponsePart::InputRequest(r) = part
                && r.response.is_none()
            {
                r.request.id = "another-request".into();
            }
        }
    }
    other(&mut rt, "s", Blocked, title);
    assert_eq!(next(), (74, "Needs you · Firmware".into(), title.into()));
    // Two outstanding IDs in different workspaces: click the first, not the most recent.
    {
        let mut m = model.lock().unwrap();
        m.sessions.push(serde_json::from_value(json!({"session_id":"lab", "label":"Lab"})).unwrap());
        m.views.get_mut("s").unwrap().windows[0].layers[0].blocks.remove(0);
        m.views.insert(
            "lab".into(),
            serde_json::from_value(json!({"revision":1, "windows":[{"window_id":"two",
            "layers":[{"kind":"tiled","blocks":[{"block_id":"other"}]}]}]}))
            .unwrap(),
        );
    }
    other(&mut rt, "lab", Error, "timeout");
    assert_eq!(next(), (74, "Error · Lab".into(), "The agent's request timed out.".into()));
    rt.state.rex.toggle_settings();
    daemon.emit_signal(None::<&str>, PATH, SERVICE, "ActivationToken", &(73u32, "test-token")).await.unwrap();
    for id in [17u32, 73, 73] {
        daemon.emit_signal(None::<&str>, PATH, SERVICE, "ActionInvoked", &(id, "default")).await.unwrap();
    }
    let end = Instant::now() + Duration::from_secs(5);
    while rt.state.rex.settings_active() && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(10)).await;
        rt.frame(0.05);
    }
    assert!(!rt.state.rex.settings_active());
    assert!(!agent.fullscreen());
    let focus: Vec<_> = requests
        .try_iter()
        .filter_map(|c| match c {
            HostCommand::Request { method, payload } if method == "session.focus_block" => Some(payload),
            _ => None,
        })
        .collect();
    assert_eq!(focus, [json!({"session_id": "s", "block_id": "agent"})]);
    assert!(notes.is_empty());
}
