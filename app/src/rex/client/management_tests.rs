use super::*;
use crate::{AgentPane, Shard, agent::Conversation, shard};
use keys::Action::{Press, Release, Repeat};
use rune::{Key, PhysicalKeyCode as Code, Runtime};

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

fn repeat(rt: &mut Runtime<State>, key: Key) {
    rt.repeat_key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(0.05);
}

fn physical(rt: &mut Runtime<State>, code: Code, key: Key, action: keys::Action, shift: bool) {
    let mods = Mods {
        shift,
        ..Default::default()
    };
    rt.physical_key_input(
        rune::PhysicalInput::Key {
            key: code,
            mods,
            pressed: !matches!(action, Release),
            repeat: matches!(action, Repeat),
            text: None,
            consumed_mods: Default::default(),
        },
        KeyEvent { key, mods },
        None,
    );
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

fn attach_terminal(c: &mut Client) {
    use rex_client::connection::{Connection, TerminalSender};
    let commands = c.host.as_ref().unwrap().commands.clone();
    c.terms.insert(
        "a".into(),
        Term::new(Connection {
            model: Default::default(),
            commands: TerminalSender::new(commands, "dev".into(), "a".into()),
            wake: flume::unbounded().1,
        }),
    );
}

fn settings_with_remote(rt: &mut Runtime<State>) -> flume::Receiver<HostCommand> {
    let s = &mut rt.state;
    s.rex.model.sessions.truncate(1);
    s.settings.hosts = crate::ssh::hosts(&json!([{"target":"lab"}])).unwrap();
    let mut remote = Client::new();
    remote.remote = Some(crate::ssh::Tunnel::stub(s.settings.hosts[0].clone()));
    remote.model = s.rex.model.clone();
    remote.confirm_close = false;
    let (commands, rx) = flume::unbounded();
    remote.host = Some(HostConnection {
        model: Default::default(),
        commands,
        wake: flume::unbounded().1,
    });
    attach_terminal(&mut remote);
    s.background.insert("lab".into(), remote);
    s.rex.toggle_settings();
    rx
}

fn jump_from_settings(rt: &mut Runtime<State>, key: Key) -> flume::Receiver<HostCommand> {
    let rx = settings_with_remote(rt);
    leader(rt);
    press(rt, key.clone(), false);
    assert_eq!(rt.state.rex.target(), "lab");
    assert_eq!(rt.state.rex.focused().as_deref(), Some("a"));
    // Drain the initial navigation and terminal sizing before observing the repeats.
    assert!(
        rx.drain()
            .any(|cmd| matches!(cmd, HostCommand::Navigate {session, ..} if session == "dev"))
    );
    repeat(rt, key.clone());
    repeat(rt, key);
    for cmd in rx.try_iter() {
        match cmd {
            HostCommand::Request { method, .. } => panic!("held workspace jump sent {method}"),
            HostCommand::Terminal {
                command: Command::Key(payload),
                ..
            } => panic!("held workspace jump typed {}", payload["text"]),
            _ => (),
        }
    }
    rx
}

#[test]
fn held_workspace_jump_cannot_close_a_remote_pane() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, _local) = fixture();
    rt.state.keymap = keymap::Keymap::build(&json!({
        "workspace.go_2":"leader+f8", "pane.close":"f8", "pane.resize_right":"f9"
    }));
    let rx = jump_from_settings(&mut rt, Key::Function(8));
    // An unrelated direct binding still repeats normally.
    press(&mut rt, Key::Function(9), false);
    repeat(&mut rt, Key::Function(9));
    for _ in 0..2 {
        assert!(
            matches!(rx.try_recv(), Ok(HostCommand::Request {method, ..}) if method == "session.resize_pane")
        );
    }
    repeat(&mut rt, Key::Function(8));
    assert!(rx.is_empty());
    press(&mut rt, Key::Function(8), false);
    request(
        &rx,
        "block.close",
        json!({"session_id":"dev", "block_id":"a"}),
    );
}

fn mount_chat(s: &mut State, block: &str, conversation: Arc<Conversation>) {
    let dir = shard::dir(&s.root, shard::CHAT);
    let shard = Shard::open_for(
        shard::CHAT,
        Some(&conversation.id),
        &dir,
        &s.log_dir,
        &s.looks,
        &s.settings,
        s.dark,
        &s.kit,
    );
    s.agents.insert(
        conversation.id.clone(),
        AgentPane {
            target: s.rex.target().to_owned(),
            block: block.to_owned(),
            conversation,
            shard,
        },
    );
}

fn composing_on_ssh(rt: &mut Runtime<State>) -> (flume::Receiver<HostCommand>, String) {
    let rx = settings_with_remote(rt);
    rt.update(|s, _| {
        assert!(s.activate("lab"));
        s.rex.show_rex();
        s.rex.model.views.get_mut("dev").unwrap().windows[1].focused_block_id = Some("b".into());
        let chat = Conversation::recorded(
            &s.rex.agent_id("b"),
            include_str!("../../../tests/fixtures/conversation.jsonl"),
        )
        .unwrap();
        mount_chat(s, "b", chat);
        s.keymap = keymap::Keymap::build(&json!({"workspace.go_9":"shift+f9"}));
    });
    let composer = crate::agent::composer_key(&rt.state.rex.agent_id("b"));
    rt.window_focus(true);
    rt.frame(0.05);
    rt.click(&composer);
    rt.frame(0.05);
    rt.ime(rune::Ime::Preedit("に".into(), None, vec![]));
    rt.frame(0.05);
    assert!(rt.state.inputs[&composer].is_composing());
    drop(rx.drain());
    (rx, composer)
}

#[test]
fn ime_fallback_reserves_one_key_and_restores_terminal_repeats() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, _local) = fixture();
    let (rx, composer) = composing_on_ssh(&mut rt);
    for _ in 0..2 {
        physical(&mut rt, Code::F9, Key::Function(9), Press, true);
        physical(&mut rt, Code::F9, Key::Function(9), Release, true);
    }
    assert!(rx.is_empty() && rt.state.inputs[&composer].is_composing());
    let reservations = rt.state.captured_keys.len();
    rt.ime(rune::Ime::Commit("に".into()));
    rt.frame(0.05);
    assert!(!rt.state.inputs[&composer].is_composing());
    rt.update(|s, tx| {
        tx.blur();
        s.rex.model.views.get_mut("dev").unwrap().windows[1].focused_block_id = Some("a".into());
    });
    physical(&mut rt, Code::F9, Key::Function(9), Press, false);
    physical(&mut rt, Code::F9, Key::Function(9), Repeat, false);
    let keys = rx.try_iter().filter(|cmd| matches!(cmd, HostCommand::Terminal {command: Command::Key(payload), ..} if payload["key"] == "f9")).count();
    assert_eq!(
        (reservations, keys),
        (1, 2),
        "one reservation, then a fresh F9 and its repeat"
    );
}

#[test]
fn ime_fallback_keeps_shift_release_from_closing_the_ssh_chat() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, _local) = fixture();
    let (rx, composer) = composing_on_ssh(&mut rt);
    rt.state.keymap =
        keymap::Keymap::build(&json!({"workspace.go_9":"shift+f9", "pane.close":"f9"}));
    physical(&mut rt, Code::F9, Key::Function(9), Press, true);
    physical(&mut rt, Code::F9, Key::Function(9), Repeat, false);
    assert!(rt.state.inputs[&composer].is_composing());
    assert!(rx.is_empty(), "Shift release reached the remote chat");
    physical(&mut rt, Code::F9, Key::Function(9), Release, false);
    physical(&mut rt, Code::F9, Key::Function(9), Press, false);
    request(
        &rx,
        "block.close",
        json!({"session_id":"dev", "block_id":"b"}),
    );
}

#[test]
fn fullscreen_fallback_cannot_dispatch_one_shot_shortcuts() {
    use base64::Engine;
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, local) = fixture();
    let remote = settings_with_remote(&mut rt);
    let png =
        include_bytes!("../../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png");
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let lines = include_str!("../../../tests/fixtures/conversation.jsonl").replacen(
        "Here is a quick tour",
        &format!("![test](data:image/png;base64,{data})"),
        1,
    );
    let chat = Conversation::recorded("a", &lines).unwrap();
    let image = &chat.describe()["turns"][0]["parts"][0]["pictures"][0]["id"];
    chat.inspect(image.as_str().unwrap(), None);
    rt.update(|s, _| {
        s.rex.toggle_settings();
        s.rex.confirm_close = false;
        mount_chat(s, "a", chat.clone());
        s.keymap = keymap::Keymap::build(&json!({
            "workspace.go_2":"shift+f8", "pane.close":"f8", "workspace.next":"f9",
            "workspace.previous":"f10", "tab.close":"f11"
        }));
    });
    rt.frame(0.05);
    rt.click("viewer:a:fullscreen");
    rt.frame(0.05);
    assert!(chat.fullscreen());
    assert!(local.is_empty() && remote.is_empty());
    physical(&mut rt, Code::F8, Key::Function(8), Press, true);
    physical(&mut rt, Code::F8, Key::Function(8), Repeat, false);
    assert_eq!(rt.state.rex.target(), "");
    assert!(
        local.is_empty() && remote.is_empty(),
        "the held shortcut reached a pane"
    );
    physical(&mut rt, Code::F8, Key::Function(8), Release, false);
    for (code, n) in [(Code::F9, 9), (Code::F10, 10), (Code::F11, 11)] {
        physical(&mut rt, code, Key::Function(n), Press, false);
        physical(&mut rt, code, Key::Function(n), Release, false);
    }
    assert!(chat.fullscreen() && local.is_empty() && remote.is_empty());
    press(&mut rt, Key::Escape, false);
    assert!(!chat.fullscreen());
    physical(&mut rt, Code::F8, Key::Function(8), Press, true);
    assert_eq!(rt.state.rex.target(), "lab");
    assert!(
        remote
            .try_iter()
            .any(|cmd| matches!(cmd, HostCommand::Navigate { .. }))
    );
}

#[test]
fn shifted_leader_needs_a_fresh_second_press_to_jump_to_ssh() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, _local) = fixture();
    let rx = settings_with_remote(&mut rt);
    rt.state.keymap = keymap::Keymap::build(&json!({
        "leader":"shift+f8", "workspace.go_2":"leader+f8", "pane.close":"f8"
    }));
    physical(&mut rt, Code::F8, Key::Function(8), Press, true);
    assert!(rt.state.leader);
    physical(&mut rt, Code::F8, Key::Function(8), Repeat, false);
    physical(&mut rt, Code::F8, Key::Function(8), Repeat, false);
    // Another already-held key must not end the sequence either.
    physical(&mut rt, Code::F9, Key::Function(9), Repeat, false);
    assert!(
        rt.state.leader && rt.state.rex.settings_active() && rx.is_empty(),
        "repeat completed the workspace jump"
    );
    physical(&mut rt, Code::F8, Key::Function(8), Release, false);
    physical(&mut rt, Code::F8, Key::Function(8), Press, false);
    assert_eq!(rt.state.rex.target(), "lab");
    assert!(!rt.state.leader);
    assert!(
        rx.drain()
            .any(|cmd| matches!(cmd, HostCommand::Navigate { .. }))
    );
    physical(&mut rt, Code::F8, Key::Function(8), Repeat, false);
    assert!(rx.is_empty());
}

fn direct_jump_then_fresh_f8(rt: &mut Runtime<State>) -> flume::Receiver<HostCommand> {
    let rx = settings_with_remote(rt);
    // A repeat that first matches the shortcut after Shift is pressed cannot navigate.
    physical(rt, Code::F8, Key::Function(8), Repeat, true);
    assert!(rt.state.rex.settings_active() && rx.is_empty());
    physical(rt, Code::F8, Key::Function(8), Release, true);
    physical(rt, Code::F8, Key::Function(8), Press, true);
    assert_eq!(rt.state.rex.target(), "lab");
    assert!(
        rx.drain()
            .any(|cmd| matches!(cmd, HostCommand::Navigate { .. }))
    );
    physical(rt, Code::F8, Key::Function(8), Repeat, false);
    assert!(
        rx.is_empty(),
        "releasing Shift sent a command to the remote host"
    );
    physical(rt, Code::F8, Key::Function(8), Release, false);
    physical(rt, Code::F8, Key::Function(8), Press, false);
    rx
}

#[test]
fn shifted_direct_jump_cannot_close_a_remote_pane_on_shift_release() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, _local) = fixture();
    rt.state.keymap = keymap::Keymap::build(&json!({
        "workspace.go_2":"shift+f8", "pane.close":"f8"
    }));
    let rx = direct_jump_then_fresh_f8(&mut rt);
    request(
        &rx,
        "block.close",
        json!({"session_id":"dev", "block_id":"a"}),
    );
}

#[test]
fn shifted_direct_cycle_cannot_type_in_a_remote_terminal_on_shift_release() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, _local) = fixture();
    rt.state.keymap = keymap::Keymap::build(&json!({"workspace.next":"shift+f8"}));
    let rx = direct_jump_then_fresh_f8(&mut rt);
    physical(&mut rt, Code::F8, Key::Function(8), Repeat, false);
    for _ in 0..2 {
        assert!(
            matches!(rx.try_recv(), Ok(HostCommand::Terminal {command: Command::Key(payload), ..}) if payload["key"] == "f8")
        );
    }
}

#[test]
fn capture_survives_an_overlapping_local_close_on_ssh() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, _local) = fixture();
    let rx = jump_from_settings(&mut rt, Key::Text("2".into()));
    rt.state.keymap = keymap::Keymap::build(&json!({
        "app.settings":"leader+f8", "pane.close":"f8", "tab.close":"[NumLock]"
    }));
    leader(&mut rt);
    physical(&mut rt, Code::F8, Key::Function(8), Press, false);
    assert!(rt.state.rex.settings_active());
    physical(&mut rt, Code::NumLock, Key::NumLock, Press, false);
    physical(&mut rt, Code::NumLock, Key::NumLock, Release, false);
    assert!(!rt.state.rex.local_active());
    assert!(rx.is_empty());
    physical(&mut rt, Code::F8, Key::Function(8), Repeat, false);
    assert!(rx.is_empty(), "held F8 reached the exposed SSH pane");
    physical(&mut rt, Code::F8, Key::Function(8), Release, false);
    physical(&mut rt, Code::F8, Key::Function(8), Press, false);
    request(
        &rx,
        "block.close",
        json!({"session_id":"dev", "block_id":"a"}),
    );
}

#[test]
fn capture_never_starts_on_a_shifted_resize_repeat() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    rt.state.rex.confirm_close = false;
    rt.state.keymap = keymap::Keymap::build(&json!({
        "pane.resize_right":"f9", "tab.close":"shift+f9"
    }));
    physical(&mut rt, Code::F9, Key::Function(9), Press, false);
    assert!(
        matches!(rx.try_recv(), Ok(HostCommand::Request {method, ..}) if method == "session.resize_pane")
    );
    physical(&mut rt, Code::F9, Key::Function(9), Repeat, true);
    assert!(rx.is_empty(), "shifted repeat closed a tab");
    physical(&mut rt, Code::F9, Key::Function(9), Repeat, false);
    assert!(
        matches!(rx.try_recv(), Ok(HostCommand::Request {method, ..}) if method == "session.resize_pane"),
        "resize stopped after releasing Shift"
    );
}

#[test]
fn held_workspace_jump_cannot_type_in_a_remote_terminal() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, _local) = fixture();
    let two = Key::Text("2".into());
    let rx = jump_from_settings(&mut rt, two.clone());
    press(&mut rt, two.clone(), false);
    repeat(&mut rt, two);
    for _ in 0..2 {
        assert!(
            matches!(rx.try_recv(), Ok(HostCommand::Terminal {command: Command::Key(payload), ..}) if payload["text"] == "2")
        );
    }
}

#[test]
fn disconnected_workspaces_keep_their_numbers_but_never_trap_a_cycle() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    let s = &mut rt.state;
    s.rex.model.sessions.truncate(1);
    s.settings.hosts = crate::ssh::hosts(&json!([{"target":"lab"},{"target":"other"}])).unwrap();
    for h in &s.settings.hosts {
        let mut remote = Client::new();
        remote.remote = Some(crate::ssh::Tunnel::stub(h.clone()));
        remote.model.connected = h.target == "other";
        remote.model.sessions = serde_json::from_value(json!([
            {"session_id":"a","label":"A"}, {"session_id":"b","label":"B"}
        ]))
        .unwrap();
        remote.model.selected = Some("a".into());
        s.background.insert(h.target.clone(), remote);
    }
    leader(&mut rt);
    press(&mut rt, Key::Text("3".into()), false);
    assert_eq!(rt.state.rex.target(), "");
    assert!(rx.is_empty());
    leader(&mut rt);
    press(&mut rt, Key::Text("4".into()), false);
    assert_eq!(rt.state.rex.target(), "other");
    leader(&mut rt);
    press(&mut rt, Key::PageUp, false);
    assert_eq!(rt.state.rex.target(), "");
    assert!(rt.state.activate("lab"));
    leader(&mut rt);
    press(&mut rt, Key::PageDown, false);
    assert_eq!(rt.state.rex.target(), "other");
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
    rt.state.rex.toggle_settings();
    press(&mut rt, Key::Function(8), false);
    assert!(!rt.state.rex.local_active());
    repeat(&mut rt, Key::Function(8));
    assert!(
        rx.is_empty(),
        "holding close must not close the newly exposed Rex tab"
    );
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
fn held_leader_close_cannot_trigger_a_direct_pane_close() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    rt.state.keymap = keymap::Keymap::build(&json!({"tab.close":"leader+f8", "pane.close":"f8"}));
    rt.state.rex.confirm_close = false;
    rt.state.rex.toggle_settings();
    leader(&mut rt);
    press(&mut rt, Key::Function(8), false);
    assert!(!rt.state.rex.local_active());
    repeat(&mut rt, Key::Function(8));
    repeat(&mut rt, Key::Function(8));
    assert!(
        rx.is_empty(),
        "a repeat must not invoke the direct F8 action"
    );
    press(&mut rt, Key::Function(8), false);
    request(
        &rx,
        "block.close",
        json!({"session_id":"dev", "block_id":"a"}),
    );
}

#[test]
fn held_leader_close_does_not_type_delete_or_swallow_other_terminal_keys() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    attach_terminal(&mut rt.state.rex);
    rt.state.rex.toggle_settings();
    leader(&mut rt);
    press(&mut rt, Key::Delete, false);
    assert!(!rt.state.rex.local_active());
    repeat(&mut rt, Key::Delete);
    let keys = || {
        rx.try_iter()
            .filter_map(|cmd| match cmd {
                HostCommand::Terminal {
                    command: Command::Key(payload),
                    ..
                } => Some(payload["key"].clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(
        keys().is_empty(),
        "the exposed terminal received a held Delete"
    );
    repeat(&mut rt, Key::Left);
    assert_eq!(keys(), ["arrow_left"]);
    press(&mut rt, Key::Delete, false);
    repeat(&mut rt, Key::Delete);
    assert_eq!(keys(), ["delete", "delete"]);

    // Releasing Shift while the close key is held changes its text, not its identity.
    rt.state.keymap = keymap::Keymap::build(&json!({"tab.close":"leader+shift+d"}));
    rt.state.rex.toggle_settings();
    leader(&mut rt);
    for (text, shift) in [("D", true), ("d", false)] {
        let mods = Mods {
            shift,
            ..Default::default()
        };
        rt.physical_key_input(
            rune::PhysicalInput::Key {
                key: rune::PhysicalKeyCode::KeyD,
                mods,
                pressed: true,
                repeat: !shift,
                text: None,
                consumed_mods: Default::default(),
            },
            KeyEvent {
                key: Key::Text(text.into()),
                mods,
            },
            Some('d'),
        );
        rt.frame(0.05);
    }
    assert!(!rt.state.rex.local_active() && keys().is_empty());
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
    c.name_edit.text = "drovx agent".into();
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
    c.name_edit.text = "shell".into();
    c.accept_dialog();
    assert!(rx.is_empty(), "an agent display name is not a Rex label");
    let tab = &c.snapshot(|_| None)["tabs"][1];
    assert_eq!(tab["label"], "shell");
    assert_eq!(tab["icon"], "robot");
    c.model.views.get_mut("dev").unwrap().windows[1].label = Some("Window notes".into());
    assert_eq!(c.snapshot(|_| None)["tabs"][1]["label"], "Window notes");
    c.ask_rename_pane();
    assert_eq!(c.name_edit.text, "shell");
    c.name_edit.text = "stale".into();
    c.model.connection_epoch += 1;
    c.accept_dialog();
    c.ask_rename_pane();
    assert_eq!(c.name_edit.text, "shell");
    assert!(rx.is_empty());
}

#[test]
fn names_that_rex_would_hide_are_rejected_before_saving() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    let c = &mut rt.state.rex;
    let window = &mut c.model.views.get_mut("dev").unwrap().windows[1];
    window.window_id = Some("window:12345678".into());
    window.label = Some("Project".into());
    window.focused_block_id = Some("block:12345678".into());
    window.layers[0].blocks[0].block_id = window.focused_block_id.clone();
    c.model.views.get_mut("dev").unwrap().active_window_id = Some("window:12345678".into());
    c.ask_rename_tab();
    for name in ["Shell", "Window 12345678"] {
        c.name_edit.text = name.into();
        c.accept_dialog();
        assert!(c.dialog.is_some() && rx.is_empty(), "{name}");
    }
    c.ask_rename_pane();
    for name in ["shell", "Block 12345678"] {
        c.name_edit.text = name.into();
        c.accept_dialog();
        assert!(c.dialog.is_some() && rx.is_empty(), "{name}");
    }
}

#[test]
fn only_exact_agent_markers_get_remote_sockets_after_a_rename() {
    if !crate::shard_tabs::isolated() {
        return;
    }
    let (mut rt, rx) = fixture();
    let host = crate::ssh::hosts(&json!([{"target":"lab"}]))
        .unwrap()
        .remove(0);
    rt.update(|s, tx| {
        let c = &mut s.rex;
        c.remote = Some(crate::ssh::Tunnel::stub(host.clone()));
        let window = &mut c.model.views.get_mut("dev").unwrap().windows[1];
        window.layers[0].blocks[0].label = Some("drovx agent: Review".into());
        *c.host.as_ref().unwrap().model.lock().unwrap() = c.model.clone();
        c.poll(tx);
        let remote = c.remote.as_ref().unwrap();
        assert!(remote.socket("a").is_none());
        assert!(remote.socket("b").is_some());
        let tab = &c.snapshot(|_| None)["tabs"][1];
        assert_eq!(tab["label"], "drovx agent: Review");
        assert_eq!(tab["icon"], "terminal");
    });
    let c = &mut rt.state.rex;
    c.model.views.get_mut("dev").unwrap().windows[1].focused_block_id = Some("b".into());
    c.ask_rename_pane();
    c.name_edit.text = "Review".into();
    c.accept_dialog();
    assert!(
        !rx.try_iter()
            .any(|cmd| matches!(cmd, HostCommand::Request { .. }))
    );
    assert_eq!(
        c.model.window().unwrap().layers[0].blocks[1]
            .label
            .as_deref(),
        Some("drovx agent")
    );
    assert_eq!(c.snapshot(|_| None)["tabs"][1]["label"], "Review");
    let id = c.agent_id("b");
    assert_eq!(crate::agent::pane_name(&id).as_deref(), Some("Review"));
    assert_eq!(
        crate::agent::pane_name("b"),
        None,
        "local block has the same ID"
    );
    // A fresh client on the same host restores the local name, not a modified marker.
    let mut reopened = Client::new();
    reopened.remote = Some(crate::ssh::Tunnel::stub(host));
    reopened.host = c.host.take();
    *reopened.host.as_ref().unwrap().model.lock().unwrap() = c.model.clone();
    rt.update(|_, tx| {
        reopened.poll(tx);
    });
    assert!(reopened.remote.as_ref().unwrap().socket("b").is_some());
    assert_eq!(reopened.snapshot(|_| None)["tabs"][1]["label"], "Review");
    crate::agent::forget(&id);
    assert!(crate::agent::pane_name(&id).is_none());
}
