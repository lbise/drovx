use super::*;
use rune::{Key, Runtime};

fn fixture() -> (Runtime<State>, flume::Receiver<HostCommand>) {
    let size = (1000., 600.);
    let spec = rune::AppSpec {
        on_key: Some(crate::on_key),
        ..rune::AppSpec::new("Test", size, crate::init, crate::view)
    };
    let mut rt = rune::App::new(spec)
        .on_key_capture(crate::on_key_capture)
        .headless_runtime(size, rune::Env::new(true, 1.));
    let (commands, rx) = flume::unbounded();
    let c = &mut rt.state.rex;
    c.host = Some(HostConnection {
        model: Default::default(),
        commands,
        wake: flume::unbounded().1,
    });
    c.model.connected = true;
    c.model.sessions = serde_json::from_value(json!([
        {"session_id":"dev", "label":"Local"}, {"session_id":"two", "label":"Tools"}
    ]))
    .unwrap();
    c.model.selected = Some("dev".into());
    c.model.views.insert("dev".into(), serde_json::from_value(json!({
        "revision": 1, "active_window_id":"second", "windows":[
            {"window_id":"first"},
            {"window_id":"second", "label":"Shell", "focused_block_id":"a", "layers":[{
                "kind":"tiled", "layout":{"split":{"direction":"horizontal","ratio":0.5,
                "before":{"block_id":"a"}, "after":{"block_id":"b"}}},
                "blocks":[{"block_id":"a","label":"Editor"}, {"block_id":"b","label":"drovx agent"}]
            }]},
            {"window_id":"last"}
        ]
    })).unwrap());
    rt.frame(0.05);
    (rt, rx)
}

fn press(rt: &mut Runtime<State>, key: Key, shift: bool) {
    rt.key(KeyEvent {
        key,
        mods: Mods {
            shift,
            ..Default::default()
        },
    });
    rt.frame(0.05);
}

fn leader(rt: &mut Runtime<State>) {
    rt.key(KeyEvent {
        key: Key::Command(' '),
        mods: Mods {
            ctrl: true,
            ..Default::default()
        },
    });
    rt.frame(0.05);
    assert!(rt.state.leader);
}

fn request(rx: &flume::Receiver<HostCommand>, expected: &str, args: Value) {
    let HostCommand::Request { method, payload } = rx.try_recv().unwrap() else {
        panic!("expected {expected}")
    };
    assert_eq!(method, expected);
    assert_eq!(payload, args);
}

#[test]
fn workspace_keys_follow_sidebar_order_even_with_duplicate_ids_on_different_hosts() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    let s = &mut rt.state;
    s.settings.hosts = crate::ssh::hosts(&json!([{"target":"lab"}])).unwrap();
    let mut remote = Client::new();
    remote.remote = Some(crate::ssh::Tunnel::stub(s.settings.hosts[0].clone()));
    remote.model.connected = true;
    remote.model.sessions =
        serde_json::from_value(json!([{"session_id":"dev","label":"Remote"}])).unwrap();
    remote.model.selected = Some("dev".into());
    s.background.insert("lab".into(), remote);
    leader(&mut rt);
    press(&mut rt, Key::Text("2".into()), false);
    assert!(matches!(rx.try_recv(), Ok(HostCommand::Navigate {session, ..}) if session == "two"));
    leader(&mut rt);
    press(&mut rt, Key::PageUp, false);
    assert_eq!(rt.state.rex.target(), "lab");
    leader(&mut rt);
    press(&mut rt, Key::PageDown, false);
    assert_eq!(rt.state.rex.target(), "");
    assert!(
        rx.try_iter()
            .any(|cmd| matches!(cmd, HostCommand::Navigate {session, ..} if session == "dev"))
    );
    leader(&mut rt);
    press(&mut rt, Key::Text("9".into()), false);
    assert!(rx.is_empty());
}

#[test]
fn tab_and_pane_keys_send_rex_layout_requests_but_never_target_hidden_panes() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    let bar = |rt: &Runtime<State>| rt.presented("leader-bar").unwrap().0;
    leader(&mut rt);
    assert!(bar(&rt)[1] >= 0. && bar(&rt)[3] > 0.);
    press(&mut rt, Key::PageUp, true);
    request(
        &rx,
        "session.move_window",
        json!({"session_id":"dev", "window_id":"second", "before_window_id":"first"}),
    );
    leader(&mut rt);
    press(&mut rt, Key::PageDown, true);
    request(
        &rx,
        "session.move_window",
        json!({"session_id":"dev", "window_id":"second"}),
    );
    rt.state
        .rex
        .model
        .views
        .get_mut("dev")
        .unwrap()
        .active_window_id = Some("first".into());
    leader(&mut rt);
    press(&mut rt, Key::PageUp, true);
    assert!(rx.is_empty());
    leader(&mut rt);
    press(&mut rt, Key::PageDown, true);
    request(
        &rx,
        "session.move_window",
        json!({"session_id":"dev", "window_id":"first", "before_window_id":"last"}),
    );
    rt.state
        .rex
        .model
        .views
        .get_mut("dev")
        .unwrap()
        .active_window_id = Some("second".into());
    leader(&mut rt);
    press(&mut rt, Key::Right, true);
    request(
        &rx,
        "session.resize_pane",
        json!({"session_id":"dev", "before_block_id":"a", "after_block_id":"b", "direction":"horizontal", "ratio":0.55}),
    );
    leader(&mut rt);
    press(&mut rt, Key::Text("L".into()), true);
    request(
        &rx,
        "session.swap_blocks",
        json!({"session_id":"dev", "block_id":"a", "other_block_id":"b"}),
    );
    leader(&mut rt);
    press(&mut rt, Key::Text("H".into()), true);
    assert!(rx.is_empty());
    rt.state.rex.toggle_settings();
    for (key, shift) in [
        (Key::PageUp, true),
        (Key::Right, true),
        (Key::Text("L".into()), true),
        (Key::Text("R".into()), true),
        (Key::Text("e".into()), false),
        (Key::Delete, false),
    ] {
        leader(&mut rt);
        press(&mut rt, key, shift);
    }
    assert!(!rt.state.rex.local_active());
    assert!(rx.is_empty());
}

#[test]
fn close_shortcuts_share_the_mouse_confirmations_and_rebinding() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    rt.state.keymap = keymap::Keymap::build(&json!({"tab.close":"f8"}));
    press(&mut rt, Key::Function(8), false);
    assert!(rt.state.rex.dialog.is_some() && rx.is_empty());
    press(&mut rt, Key::Escape, false);
    assert!(rt.state.rex.dialog.is_none() && rx.is_empty());
    rt.state.rex.confirm_close = false;
    press(&mut rt, Key::Function(8), false);
    request(
        &rx,
        "session.close_window",
        json!({"session_id":"dev", "window_id":"second"}),
    );
    leader(&mut rt);
    press(&mut rt, Key::Delete, true);
    assert!(rt.state.rex.dialog.is_some() && rx.is_empty());
    press(&mut rt, Key::Enter, false);
    request(&rx, "session.destroy", json!({"session_id":"dev"}));
}

#[test]
fn rename_keeps_the_target_and_agent_marker_and_rejects_stale_requests() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    assert_eq!(
        rt.state.rex.snapshot(|_| None)["tabs"][1]["label"],
        "Editor"
    );
    leader(&mut rt);
    press(&mut rt, Key::Text("R".into()), true);
    press(&mut rt, Key::Text("Window notes".into()), false);
    press(&mut rt, Key::Enter, false);
    request(
        &rx,
        "session.set_window_label",
        json!({"session_id":"dev", "window_id":"second", "label":"Window notes"}),
    );
    leader(&mut rt);
    press(&mut rt, Key::Text("e".into()), false);
    let c = &mut rt.state.rex;
    assert_eq!(c.name_edit.text, "Editor");
    c.model.views.get_mut("dev").unwrap().windows[1].focused_block_id = Some("b".into());
    c.name_edit.text = "drovx agent: fake".into();
    c.accept_dialog();
    assert!(rx.is_empty());
    c.name_edit.text = "  Build  ".into();
    c.accept_dialog();
    request(
        &rx,
        "session.set_block_label",
        json!({"session_id":"dev", "block_id":"a", "label":"Build"}),
    );
    c.ask_rename_pane();
    c.name_edit.text = "Review".into();
    c.accept_dialog();
    request(
        &rx,
        "session.set_block_label",
        json!({"session_id":"dev", "block_id":"b", "label":"drovx agent: Review"}),
    );
    c.model.views.get_mut("dev").unwrap().windows[1].layers[0].blocks[1].label =
        Some("drovx agent: Review".into());
    let tab = &c.snapshot(|_| None)["tabs"][1];
    assert_eq!(tab["label"], "Review");
    assert_eq!(tab["icon"], "robot");
    c.model.views.get_mut("dev").unwrap().windows[1].label = Some("Window notes".into());
    assert_eq!(c.snapshot(|_| None)["tabs"][1]["label"], "Window notes");
    c.ask_rename_pane();
    assert_eq!(c.name_edit.text, "Review");
    c.model.connection_epoch += 1;
    c.accept_dialog();
    assert!(rx.is_empty());
}
