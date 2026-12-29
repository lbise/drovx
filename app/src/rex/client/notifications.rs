//! A real notification round trip; no login bus, Rex server, agent process or user files.
use super::*;
use crate::{AgentPane, agent::Conversation, notify, shard};
use rex_client::connection::activity::{BlockEvent, ProgramState::*, StatusRecord};
use std::sync::Mutex;

const PATH: &str = "/org/freedesktop/Notifications";
const SERVICE: &str = "org.freedesktop.Notifications";

struct Daemon(flume::Sender<(u32, String, String)>);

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
        self.0.send((replaces, summary, body)).unwrap();
        73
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
    let daemon =
        zbus::connection::Builder::session().unwrap().name(SERVICE).unwrap().serve_at(PATH, Daemon(tx)).unwrap().build().await.unwrap();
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
            "revision": 1, "windows": [{"window_id": "one", "focused_block_id": "shell",
            "layers": [{"kind": "tiled", "blocks": [{"block_id": "shell"}, {"block_id": "agent"}]}]}]
        }))
        .unwrap(),
    );
    let model = Arc::new(Mutex::new(model));
    let (commands, requests) = flume::unbounded();
    let s = &mut rt.state;
    s.rex.host = Some(HostConnection { model: model.clone(), commands, wake: flume::unbounded().1 });
    let lines = include_str!("../../../tests/fixtures/work.jsonl").lines().take(59).collect::<Vec<_>>().join("\n");
    let conversation = Conversation::recorded("agent", &lines).unwrap();
    let dir = shard::dir(&s.root, shard::CHAT);
    let shard = shard::Shard::open_for(shard::CHAT, Some("agent"), &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit);
    s.agents.insert(
        "agent".into(),
        AgentPane { target: String::new(), block: "agent".into(), conversation, shard, reported: Default::default() },
    );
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
    report(&mut rt, Working, true, "");
    report(&mut rt, Blocked, true, "Deploy to staging?");
    assert_eq!(next(), (0, "Needs you · Firmware".into(), "Deploy to staging?".into()));
    rt.window_focus(true);
    model.lock().unwrap().views.get_mut("s").unwrap().windows[0].zoomed_block_id = Some("shell".into());
    report(&mut rt, Error, true, "401: Bearer private-secret");
    assert_eq!(next(), (73, "Error · Firmware".into(), "The agent couldn't sign in.".into()));
    rt.state.settings.notifications = serde_json::from_value(json!({"done": false})).unwrap();
    report(&mut rt, Done, true, "private");
    rt.state.settings.notifications = Default::default();
    report(&mut rt, Done, true, "still disabled for this turn");
    rt.state.rex.toggle_settings();
    report(&mut rt, Blocked, true, "<a href='file:///private'>secret</a>");
    assert_eq!(next().2, "The agent has a question for you.");
    report(&mut rt, Done, true, "private");
    let (_, summary, body) = next();
    assert_eq!(summary, "Done · Firmware");
    assert!(body.contains("edited 1 file") && body.contains("command"), "{body}");
    assert!(!body.contains("private"));
    // A whole turn can fit between UI polls. The second Done isn't a repeat.
    model.lock().unwrap().apply_block_event(
        "s",
        "agent".into(),
        BlockEvent::StatusChanged { id: "pi".into(), record: StatusRecord { state: Working, live: true, ..Default::default() } },
    );
    report(&mut rt, Done, true, "again");
    assert_eq!(next().1, summary);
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
