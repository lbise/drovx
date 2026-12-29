//! The window's shard tabs, with a private settings file and no Rex server.
use super::*;
use rune::{Key, Mods, Runtime};
use serde_json::json;

pub(super) fn isolated() -> bool {
    window_fixture(&[false])
}

fn install(name: &str, manifest: serde_json::Value) {
    let dir = shards_root().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("init.js"), "module.exports = { render() { return require('@rune/ui').text('Hello'); } };").unwrap();
    std::fs::write(dir.join("shard.json"), manifest.to_string()).unwrap();
}

#[test]
fn discovery_opens_background_tabs_and_remembers_choices_across_restarts() {
    if !isolated() { return; }
    install("build", json!({"width": 480, "order": 1}));
    install("prs", json!({"initialPlacement": "sidebar"}));
    let mut s = init();
    let tabs = &s.rex.snapshot(|_| None)["tabs"];
    assert_eq!(tabs.as_array().unwrap().len(), 1);
    assert_eq!(tabs[0]["label"], "build");
    assert_eq!(tabs[0]["picked"], false);
    assert!(!s.rex.local_active());
    drop(s);

    install("build", json!({"initialPlacement": "sidebar"}));
    install("prs", json!({}));
    s = init();
    assert_eq!(s.rex.snapshot(|_| None)["tabs"], *tabs);
}

#[test]
fn tab_only_overrules_both_requested_and_saved_pins() {
    if !isolated() { return; }
    install("build", json!({"placements":["tab"], "initialPlacement":"sidebar"}));
    install("prs", json!({"initialPlacement":"sidebar"}));
    install("wide", json!({"initialPlacement":"sidebar"}));
    drop(init());
    install("wide", json!({"placements":["tab"]}));
    let s = init();
    let snap = s.rex.snapshot(|_| None);
    assert_eq!(snap["tabs"].as_array().unwrap().len(), 2);
    assert_eq!(snap["sidebar"], "prs");
    for tab in snap["tabs"].as_array().unwrap() {
        assert_eq!(tab["pinnable"], false);
    }
}

fn window() -> Runtime<State> {
    let size = (1280., 700.);
    let spec = AppSpec {
        poll: Some(poll), on_key: Some(on_key),
        ..AppSpec::new("Test", size, init, view)
    };
    let mut rt = rune::App::new(spec).on_key_capture(on_key_capture).headless_runtime(size, rune::Env::new(true, 1.));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..12 { rt.frame(0.05); }
}

fn press(rt: &mut Runtime<State>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    settle(rt);
}

fn queue_leader(rt: &mut Runtime<State>, key: &str) {
    rt.key(KeyEvent {
        key: Key::Command(' '),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.key(KeyEvent {
        key: Key::Text(key.into()),
        mods: Mods::default(),
    });
}

fn leader(rt: &mut Runtime<State>, key: &str) {
    queue_leader(rt, key);
    settle(rt);
}

// A parent-created marker and a previously nonexistent home, never an inherited boolean.
fn window_fixture(variants: &[bool]) -> bool {
    use std::{fs, os::unix::fs::PermissionsExt};
    let test = std::thread::current().name().unwrap().to_owned();
    if let Some(root) = std::env::var_os("DROVX_PANEL_TEST").map(PathBuf::from) {
        assert_eq!(root.parent(), Some(std::path::Path::new("/tmp")));
        assert!(
            root.file_name()
                .unwrap()
                .as_encoded_bytes()
                .starts_with(b"drovx-panel-")
        );
        assert_eq!(root.canonicalize().unwrap(), root);
        assert_eq!(root.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::read_to_string(root.join("owner")).unwrap(), test);
        let private = root.join("home");
        assert_eq!(home(), private);
        assert_eq!(config_dir(), private.join(".config/drovx"));
        assert_eq!(state_dir(), private.join(".local/state/drovx"));
        assert!(std::env::var_os("XDG_DATA_HOME").is_none());
        assert_eq!(std::env::var_os("PATH").unwrap(), root.join("bin"));
        let custom = std::env::var_os("DROVX_SHARDS").is_some();
        assert!(variants.contains(&custom));
        assert_eq!(
            shards_root(),
            private.join(if custom {
                "New panel"
            } else {
                ".config/drovx/shards"
            })
        );
        fs::create_dir(&private).expect("only a fresh fixture home can run the panel test");
        return true;
    }
    for &custom in variants {
        let fixture = tempfile::Builder::new()
            .prefix("drovx-panel-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let root = fixture.path();
        let home = root.join("home");
        fs::write(root.join("owner"), &test).unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        for tool in [
            "sh", "cat", "cmp", "head", "readlink", "mkdir", "ln", "rm", "mv", "mktemp", "env",
            "cp", "rmdir", "stat",
        ] {
            std::os::unix::fs::symlink(format!("/usr/bin/{tool}"), root.join("bin").join(tool))
                .unwrap();
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env_clear()
            .env("DROVX_PANEL_TEST", root)
            .env("HOME", &home)
            .env("PATH", root.join("bin"));
        if custom {
            child.env("DROVX_SHARDS", home.join("New panel"));
        }
        if !custom && variants.len() > 1 {
            let sentinel = root.join("sentinel");
            fs::create_dir(&sentinel).unwrap();
            fs::write(sentinel.join("untouched"), "safe").unwrap();
            let bad = child.env("DROVX_SHARDS", &sentinel).output().unwrap();
            assert!(!bad.status.success());
            assert!(!home.exists());
            assert_eq!(fs::read_dir(&sentinel).unwrap().count(), 1);
            assert_eq!(
                fs::read_to_string(sentinel.join("untouched")).unwrap(),
                "safe"
            );
            child.env_remove("DROVX_SHARDS");
        }
        assert!(child.status().unwrap().success());
    }
    false
}

fn ssh_shell() -> (
    Runtime<State>,
    flume::Receiver<rex_client::connection::HostCommand>,
) {
    use rex_client::connection::{Connection, TerminalSender};
    let mut rt = window();
    rt.use_clipboard(&rune::clipboard::memory());
    rt.window_focus(true);
    let (send, recv) = flume::unbounded();
    rt.update(|s, _| {
        let mut remote = rex::client::Client::new();
        remote.remote = Some(ssh::Tunnel::stub(ssh::hosts(&json!([{"target":"lab"}])).unwrap().remove(0)));
        remote.model.selected = Some("dev".into());
        remote.model.views.insert("dev".into(), serde_json::from_value(json!({"revision":1,"windows":[{
            "window_id":"old", "focused_block_id":"shell", "layers":[{"kind":"tiled", "layout":{"block_id":"shell"}, "blocks":[{"block_id":"shell"}]}]
        }]})).unwrap());
        remote.terms.insert("shell".into(), rex::term::Term::new(Connection {
            model: Default::default(), commands: TerminalSender::new(send, "dev".into(), "shell".into()),
            wake: flume::unbounded().1,
        }));
        s.background.insert("lab".into(), remote);
        assert!(s.activate("lab"));
    });
    settle(&mut rt);
    assert_eq!(rt.state.rex.focused().as_deref(), Some("shell"));
    (rt, recv)
}

fn no_shell_input(recv: &flume::Receiver<rex_client::connection::HostCommand>) {
    use rex_client::connection::{Command, HostCommand};
    assert!(!recv.try_iter().any(|cmd| matches!(
        cmd,
        HostCommand::Terminal {
            command: Command::Key(_) | Command::Paste(_),
            ..
        }
    )));
}

#[test]
fn new_panel_keeps_same_frame_input_out_of_the_ssh_shell() {
    if !isolated() {
        return;
    }
    let (mut rt, recv) = ssh_shell();
    let local = rt.state.background.get_mut("").unwrap();
    local.model.connected = true;
    let _local = local.capture_commands();
    queue_leader(&mut rt, "m");
    rt.key(KeyEvent {
        key: Key::Text("b".into()),
        mods: Mods::default(),
    });
    rt.paste("uild");
    settle(&mut rt);
    no_shell_input(&recv);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some("panel-draft"))
    );
    assert_eq!(rt.state.rex.take_builder().1, "build");
}

#[test]
fn new_panel_failed_launch_keeps_the_draft_until_retry_or_dismissal() {
    use rex_client::connection::HostCommand;
    if !isolated() {
        return;
    }
    let (mut rt, shell) = ssh_shell();
    let failed = |rt: &Runtime<State>, why: &str| {
        no_shell_input(&shell);
        assert_eq!(rt.state.rex.target(), "lab");
        let elements = rt.elements();
        assert!(
            elements
                .iter()
                .any(|e| e.focused && e.key.as_deref() == Some("panel-draft"))
        );
        assert!(
            elements
                .iter()
                .any(|e| e.text.as_deref().is_some_and(|s| s.contains(why)))
        );
        assert!(rt.find("Retry").is_some());
    };
    leader(&mut rt, "m");
    failed(&rt, "local Rex connection");
    press(&mut rt, Key::Escape);
    assert!(rt.find("panel-draft").is_none());
    assert_eq!(rt.state.rex.focused().as_deref(), Some("shell"));

    queue_leader(&mut rt, "m");
    press(&mut rt, Key::Text("b".into()));
    press(&mut rt, Key::Text("u".into()));
    rt.paste("ild");
    settle(&mut rt);
    failed(&rt, "local Rex connection");

    let local = rt.state.background.get_mut("").unwrap();
    local.model.connected = true;
    let commands = local.capture_commands();
    settle(&mut rt);
    failed(&rt, "local Rex connection");
    assert!(commands.is_empty(), "reconnecting must not retry");

    rt.state.root = home().join("not-a-directory");
    std::fs::write(&rt.state.root, "fixture").unwrap();
    press(&mut rt, Key::Tab);
    press(&mut rt, Key::Enter);
    rt.paste(" a");
    settle(&mut rt);
    failed(&rt, "Cannot create the shards folder");
    assert!(commands.is_empty());

    rt.state.root = shards_root();
    drop(commands);
    rt.click("Retry");
    settle(&mut rt);
    rt.paste(" panel");
    settle(&mut rt);
    failed(&rt, "Could not start the panel agent");

    let commands = rt.state.background.get_mut("").unwrap().capture_commands();
    settle(&mut rt);
    assert!(commands.is_empty());
    rt.click("Retry");
    settle(&mut rt);
    no_shell_input(&shell);
    assert_eq!(rt.state.rex.target(), "");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some("panel-draft"))
    );
    assert_eq!(
        commands
            .try_iter()
            .filter(|c| matches!(c, HostCommand::CreateSessionWithLayout(_)))
            .count(),
        1
    );
    assert_eq!(rt.state.rex.take_builder().1, "build a panel");
}

#[test]
fn new_panel_from_empty_and_existing_workspaces() {
    if window_fixture(&[false, true]) {
        panel_session(false);
    }
}

#[test]
fn new_panel_switch_before_first_turn() {
    if window_fixture(&[true]) {
        panel_session(true);
    }
}

fn panel_session(switch: bool) {
    use rex_client::connection::HostCommand;
    use serde_json::Value;
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::time::{Duration, Instant};
    let wait = |rt: &mut Runtime<State>, ready: &dyn Fn(&Runtime<State>) -> bool| {
        let until = Instant::now() + Duration::from_secs(5);
        while !ready(rt) {
            assert!(Instant::now() < until, "timed out: {}", rt.state.snapshot());
            std::thread::sleep(Duration::from_millis(10));
            settle(rt);
        }
    };
    skills::check();
    let skill = home().join(".agents/skills/drovx-ui/SKILL.md");
    let custom = std::env::var_os("DROVX_SHARDS").is_some();
    let root = home().join(if custom {
        "New panel"
    } else {
        ".config/drovx/shards"
    });
    if custom {
        skills::answer(true);
        install("other", json!({"initialPlacement":"sidebar"}));
        fs::write(root.join("other/init.js"), "module.exports = {render(){return require('@rune/ui').col({},[require('@rune/ui').input({key:'filter',label:'Filter',value:'',onChange:()=>{}})]);}};").unwrap();
    }
    let mut rt = window();
    rt.use_clipboard(&rune::clipboard::memory());
    rt.window_focus(true);
    assert!(rt.find("shard.new").is_some());
    rt.state.rex.model.connected = true;
    if custom {
        wait(&mut rt, &|_| skills::current_offer().is_none());
        rt.state.rex.model.selected = Some("dev".into());
        rt.state.rex.model.views.insert("dev".into(), serde_json::from_value(json!({"revision":1,"windows":[{
            "window_id":"old", "focused_block_id":"shell", "layers":[{"kind":"tiled", "layout":{"block_id":"shell"}, "blocks":[{"block_id":"shell"}]}]
        }]})).unwrap());
    } else {
        leader(&mut rt, "o");
        assert!(rt.find("first-panel").is_some());
        press(&mut rt, Key::Escape);
    }
    let rx = rt.state.rex.capture_commands();
    if custom {
        rt.update(|s, _| {
            let mut remote = rex::client::Client::new();
            remote.remote = Some(ssh::Tunnel::stub(
                ssh::hosts(&json!([{"target":"lab"}])).unwrap().remove(0),
            ));
            s.background.insert("lab".into(), remote);
            assert!(s.activate("lab"));
        });
        settle(&mut rt);
        rt.click("filter");
        settle(&mut rt);
        assert_eq!(rt.state.rex.input_focus.as_deref(), Some("filter"));
        if switch {
            rt.click("shard.new");
        } else {
            queue_leader(&mut rt, "m");
            rt.key(KeyEvent {
                key: Key::Text("b".into()),
                mods: Mods::default(),
            });
        }
    } else {
        rt.click("shard.new");
    }
    settle(&mut rt);
    assert_eq!(rt.state.rex.target(), "");
    assert!(rt.find("panel-draft").is_some());
    rt.paste(if switch {
        "ordinary question"
    } else if custom {
        "uild"
    } else {
        "build"
    });
    settle(&mut rt);
    let layout = match rx
        .try_iter()
        .find(|cmd| !matches!(cmd, HostCommand::Visibility(_)))
        .unwrap()
    {
        HostCommand::CreateSessionWithLayout(layout) if !custom => layout,
        HostCommand::Request { method, payload } if custom => {
            assert_eq!(method, "session.new_window");
            assert_eq!(payload["session_id"], "dev");
            assert_eq!(payload["focus"], true);
            payload["layout"].clone()
        }
        _ => panic!("expected a local agent, not a terminal inheriting another pane's cwd"),
    };
    assert!(!rt.state.rex.local_active());
    let options = &layout["block"]["options"];
    assert_eq!(options["cwd"], json!(root));
    assert_eq!(options["env"]["DROVX_SHARDS"], json!(root));
    let args = options["command"].as_array().unwrap();
    assert_eq!(
        &args[1..],
        &[
            json!("--cwd"),
            json!(root),
            json!("--title"),
            json!("New panel")
        ]
    );

    // Deliver Rex, initialize and subscribe separately, with a real private socket but no Pi.
    let lines = json!({"jsonrpc":"2.0", "id":2, "result":{"snapshot":{"resource":"ahp-chat:/panel", "fromSeq":3, "state":{
        "resource":"ahp-chat:/panel", "title":args[4], "status":1, "modifiedAt":"2026-01-01T00:00:00Z", "turns":[],
        "_meta":{"drovx/agent":{"state":"running", "message":""}, "drovx/conversation":{"cwd":args[2]}}
    }}}});
    fs::create_dir_all(agent::agents_dir()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(agent::socket_for("builder")).unwrap();
    rt.update(|s, _| {
        s.waker = Some(Arc::new(|| {}));
        let mut model = s.rex.model.clone();
        model.selected = Some("dev".into());
        model.views.insert("dev".into(), serde_json::from_value(json!({"revision":1, "windows":[{
            "window_id":"panel", "focused_block_id":"builder", "layers":[{"kind":"tiled", "layout":{"block_id":"builder"}, "blocks":[{"block_id":"builder","label":layout["block"]["label"]}]}]
        }]})).unwrap());
        s.rex.model = model;
        let _ = s.rex.capture_commands();
    });
    settle(&mut rt);
    let chat = rt.state.agents["builder"].conversation.clone();
    assert_eq!(
        rt.state.rex.input_focus.as_deref(),
        Some("composer:builder")
    );
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut next = || -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let init = next();
    assert_eq!(init["method"], "initialize");
    let draft = if switch { "ordinary question" } else { "build" };
    press(&mut rt, Key::Enter);
    assert_eq!(chat.describe()["draft"], draft);
    if !custom {
        let replace = |rt: &mut Runtime<State>, text: &str| {
            rt.key(KeyEvent {
                key: Key::Command('a'),
                mods: Mods {
                    ctrl: true,
                    ..Mods::default()
                },
            });
            rt.paste(text);
            settle(rt);
            assert_eq!(chat.describe()["draft"], text);
        };
        replace(&mut rt, "/reload");
        // Slash completion has a direct RPC reply, independent of action subscriptions.
        assert_eq!(next()["method"], "completions");
        press(&mut rt, Key::Enter);
        assert!(chat.describe()["reload"].is_null());
        assert_eq!(chat.describe()["draft"], "/reload");
        replace(&mut rt, draft);
    }
    writeln!(stream, "{}", json!({"id":1,"result":{"_meta":{"drovx/chat":"ahp-chat:/panel", "drovx/instance":"local"}}})).unwrap();
    assert_eq!(next()["method"], "subscribe");
    if !custom {
        assert!(chat.new_conversation().is_err());
        assert!(chat.reload().is_err());
    }
    press(&mut rt, Key::Enter);
    assert_eq!(chat.describe()["draft"], draft);
    writeln!(stream, "{lines}").unwrap();
    wait(&mut rt, &|rt| {
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("What should your panel show?"))
    });
    let echo = |seq: u64, action: Value| {
        json!({"method":"action", "params":{
            "serverSeq":seq, "channel":"ahp-chat:/panel", "action":action,
            "origin":{"clientId":init["params"]["clientId"], "clientSeq":1}
        }})
    };
    if custom {
        chat.resume("saved").unwrap();
        let resume = next()["params"].clone();
        assert_eq!(resume["action"]["type"], "drovx/resumeConversation");
        press(&mut rt, Key::Enter);
        assert_eq!(chat.describe()["draft"], draft);
        assert!(chat.describe()["turns"].as_array().unwrap().is_empty());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let mut refusal = echo(4, resume["action"].clone());
        refusal["params"]["origin"]["clientSeq"] = resume["clientSeq"].clone();
        refusal["params"]["rejectionReason"] = json!("Not available");
        writeln!(stream, "{refusal}").unwrap();
        wait(&mut rt, &|_| chat.describe()["notice"] == "Not available");
        assert_eq!(chat.describe()["newPanel"], true);
        assert_eq!(chat.describe()["draft"], draft);
    }
    if switch {
        let mods = Mods {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        rt.key_with(
            KeyEvent {
                key: Key::Command('m'),
                mods,
            },
            rune::PhysicalKeyCode::KeyM,
            Some('m'),
        );
        settle(&mut rt);
        assert!(rt.find("menu:new").is_some());
        press(&mut rt, Key::Enter);
        let new = next()["params"].clone();
        assert_eq!(new["action"]["type"], "drovx/newConversation");
        press(&mut rt, Key::Enter);
        assert_eq!(chat.describe()["draft"], draft);
        // An accepted command is echoed before the history is replaced.
        let mut accepted = echo(5, new["action"].clone());
        accepted["params"]["origin"]["clientSeq"] = new["clientSeq"].clone();
        writeln!(stream, "{accepted}").unwrap();
        writeln!(
            stream,
            "{}",
            echo(
                6,
                json!({"type":"drovx/agent", "state":"running", "message":"marker"})
            )
        )
        .unwrap();
        wait(&mut rt, &|_| {
            chat.describe()["agent"]["message"] == "marker"
        });
        press(&mut rt, Key::Enter);
        assert_eq!(chat.describe()["draft"], draft);
        writeln!(
            stream,
            "{}",
            echo(
                7,
                json!({"type":"drovx/conversationChanged", "reason":"new"})
            )
        )
        .unwrap();
        wait(&mut rt, &|_| chat.describe()["newPanel"] == false);
        assert_eq!(chat.describe()["draft"], draft);
        press(&mut rt, Key::Enter);
        assert_eq!(next()["params"]["action"]["message"]["text"], draft);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        chat.close();
        return;
    }
    if !custom {
        press(&mut rt, Key::Enter);
        assert!(!skill.exists());
        assert_eq!(chat.describe()["draft"], "build");
        rt.click("skills-yes");
        wait(&mut rt, &|_| chat.describe()["reload"] == "running");
        let reload = next()["params"]["action"].clone();
        assert_eq!(reload["type"], "drovx/reloadAgent");
        press(&mut rt, Key::Enter);
        assert_eq!(chat.describe()["draft"], "build");
        writeln!(stream, "{}", echo(4, reload)).unwrap();
        wait(&mut rt, &|_| chat.describe()["reload"] == "done");
    }
    assert_eq!(fs::read_to_string(skill).unwrap(), skills::CARRIED);
    press(&mut rt, Key::Enter);
    let sent = next();
    assert_eq!(sent["params"]["channel"], "ahp-chat:/panel");
    let turn = &sent["params"]["action"];
    assert_eq!(turn["type"], "chat/turnStarted");
    let prompt = turn["message"]["text"].as_str().unwrap();
    assert!(
        prompt.starts_with("/skill:drovx-ui ")
            && prompt.contains("./build/")
            && prompt.ends_with("build")
    );
    assert!(root.join("build").is_dir());
    writeln!(stream, "{}", echo(5, turn.clone())).unwrap();
    wait(&mut rt, &|_| {
        chat.describe()["turns"][0]["state"] == "running"
    });
    let discover = |rt: &mut Runtime<State>| {
        let names = shard::scan(&root);
        let stamp = stamp(&root, &names);
        *rt.state.found.lock().unwrap() = (names, stamp);
        settle(rt);
    };
    if !custom {
        install("other", json!({"initialPlacement":"sidebar"}));
    }
    discover(&mut rt);
    let snap = |rt: &Runtime<State>| rt.state.rex.snapshot(|_| None);
    assert_eq!(snap(&rt)["sidebar"], "other");
    assert!(snap(&rt)["preview"].is_null());
    install("build", json!({}));
    discover(&mut rt);
    assert_eq!(snap(&rt)["preview"], "build");
    assert!(rt.find("view:build").is_some());
    assert_eq!(rt.state.rex.focused().as_deref(), Some("builder"));
    fs::write(
        root.join("build/init.js"),
        "module.exports = {render(){return require('@rune/ui').text('Ready',{key:'live'});}};",
    )
    .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !rt
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("Ready"))
    {
        assert!(
            std::time::Instant::now() < until,
            "preview did not reload: {}",
            snap(&rt)
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        settle(&mut rt);
    }
    rt.click(if custom {
        "shard.pin"
    } else {
        "shard.move_to_tab"
    });
    settle(&mut rt);
    assert!(snap(&rt)["preview"].is_null());
    assert_eq!(snap(&rt)["sidebar"], if custom { "build" } else { "other" });
    assert_eq!(snap(&rt)["sidebarVisible"], true);
    if !custom {
        assert_eq!(snap(&rt)["tabs"][1]["label"], "build");
    }
    writeln!(
        stream,
        "{}",
        echo(
            6,
            json!({"type":"chat/turnComplete", "turnId":turn["turnId"], "duration":5})
        )
    )
    .unwrap();
    wait(&mut rt, &|_| chat.describe()["working"] == false);
    chat.new_conversation().unwrap();
    assert_eq!(next()["params"]["action"]["type"], "drovx/newConversation");
    writeln!(
        stream,
        "{}",
        echo(
            7,
            json!({"type":"drovx/conversationChanged", "reason":"new"})
        )
    )
    .unwrap();
    wait(&mut rt, &|_| chat.describe()["turns"] == json!([]));
    chat.send("ordinary question").unwrap();
    assert_eq!(
        next()["params"]["action"]["message"]["text"],
        "ordinary question"
    );
    let same = agent::Conversation::recorded("other-agent", &lines.to_string()).unwrap();
    assert_eq!(same.describe()["newPanel"], false);
    same.send("ordinary question").unwrap();
    assert_eq!(same.describe()["turns"][0]["user"], "ordinary question");
    same.close();
    chat.close();
}

#[test]
fn new_panel_never_reuses_saved_names_builtins_or_existing_paths() {
    if !isolated() {
        return;
    }
    let root = shards_root();
    std::fs::create_dir_all(root.join("usage-3")).unwrap();
    std::fs::write(root.join("usage-3/init.js"), "existing").unwrap();
    let saved = r#"{"shards":{"placements":{"usage-2":"closed","usage-4":"sidebar"}}}"#;
    std::fs::write(Settings::path(), saved).unwrap();
    let arrangement = Settings::read().shards;
    assert_eq!(arrangement.reserve_panel("Usage").unwrap(), "usage-5");
    assert_eq!(arrangement.reserve_panel("Usage").unwrap(), "usage-6");
    assert!(!root.join("usage").exists());
    assert!(!root.join("usage-2").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("usage-3/init.js")).unwrap(),
        "existing"
    );
    assert_eq!(std::fs::read_to_string(Settings::path()).unwrap(), saved);
}

#[test]
fn new_panel_never_previews_tab_only_or_changes_a_hidden_sidebar() {
    if !isolated() {
        return;
    }
    install("saved", json!({"initialPlacement":"sidebar"}));
    let mut rt = window();
    leader(&mut rt, "b");
    rt.update(|s, _| {
        s.rex.model.selected = Some("dev".into());
        s.rex.model.views.insert("dev".into(), serde_json::from_value(json!({"revision":1, "windows":[{
            "window_id":"panel", "focused_block_id":"builder", "layers":[{"kind":"tiled", "layout":{"block_id":"builder"}, "blocks":[{"block_id":"builder"}]}]
        }]})).unwrap());
        s.rex.preview_panel("builder".into(), "wide".into());
    });
    install(
        "wide",
        json!({"placements":["tab"], "initialPlacement":"sidebar"}),
    );
    rt.update(|s, _| s.discover_shards(shard::scan(&s.root)));
    settle(&mut rt);
    let snap = |rt: &Runtime<State>| rt.state.rex.snapshot(|_| None);
    assert!(snap(&rt)["preview"].is_null());
    assert!(rt.find("view:wide").is_none());
    install("small", json!({"initialPlacement":"sidebar"}));
    rt.update(|s, _| {
        s.rex.preview_panel("builder".into(), "small".into());
        s.discover_shards(shard::scan(&s.root));
    });
    settle(&mut rt);
    assert_eq!(snap(&rt)["preview"], "small");
    leader(&mut rt, "u");
    leader(&mut rt, "u");
    assert!(snap(&rt)["preview"].is_null());
    assert_eq!(snap(&rt)["sidebar"], "saved");
    assert_eq!(snap(&rt)["sidebarVisible"], false);
    assert_eq!(snap(&rt)["tabs"].as_array().unwrap().len(), 3);
}

#[test]
fn moves_close_and_reopen_go_through_the_window_not_rex() {
    if !isolated() { return; }
    install("build", json!({"placements":["tab"]}));
    install("prs", json!({}));
    let mut rt = window();
    leader(&mut rt, "o");
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Enter);
    let snap = |rt: &Runtime<State>| rt.state.rex.snapshot(|_| None);
    assert_eq!(snap(&rt)["tabs"][1]["picked"], true);
    leader(&mut rt, "i");
    assert_eq!(snap(&rt)["sidebar"], "prs");
    assert_eq!(snap(&rt)["sidebarVisible"], true);
    assert_eq!(snap(&rt)["tabs"].as_array().unwrap().len(), 1);
    leader(&mut rt, "b");
    leader(&mut rt, "o");
    press(&mut rt, Key::Enter);
    leader(&mut rt, "i");
    assert_eq!(snap(&rt)["tabs"][0]["picked"], true, "tab-only ignores Pin");
    leader(&mut rt, "x");
    drop(rt);

    install("another", json!({"initialPlacement":"sidebar"}));
    let mut rt = window();
    assert_eq!(snap(&rt)["tabs"], json!([]));
    assert_eq!(snap(&rt)["sidebar"], "prs");
    assert_eq!(snap(&rt)["sidebarVisible"], false);
    leader(&mut rt, "o");
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Enter);
    assert_eq!(snap(&rt)["tabs"][0]["label"], "build");
    leader(&mut rt, "w");
    press(&mut rt, Key::Enter);
    assert_eq!(snap(&rt)["sidebarVisible"], true);
    leader(&mut rt, "t");
    assert_eq!(snap(&rt)["tabs"][1]["picked"], true);
    assert_eq!(snap(&rt)["sidebar"], "another");
}

#[test]
fn pin_switch_hide_and_return_keep_the_live_view_and_scroll_position() {
    if !isolated() { return; }
    install("prs", json!({"width":420}));
    install("tickets", json!({"initialPlacement":"sidebar"}));
    let path = shards_root().join("prs/init.js");
    let source = r#"
        const ui = require("@rune/ui");
        let filtered = false;
        module.exports = {
          saveHotState() { return {filtered}; },
          loadHotState(state) { filtered = state.filtered; },
          render() {
            return ui.col({ w:"full", h:"full" }, [
                ui.text("Filter", {key:"filter", onPress:() => {filtered = true;}}),
                ui.col({key:"report", w:"full", grow:1, minH:0, scrollY:true}, [
                    ui.box({h:360}, []),
                    ui.text("Mine", {key:filtered ? "mine" : "all"}),
                    ui.box({h:1000}, [])
                ])
            ]);
        }};
    "#;
    std::fs::write(&path, source).unwrap();
    let mut rt = window();
    let width = |rt: &Runtime<State>, key: &str| rt.presented(key).unwrap_or_else(|| panic!("missing {key}")).0[2].round();
    let split = width(&rt, "rex-area");
    leader(&mut rt, "o");
    press(&mut rt, Key::Enter);
    let full = width(&rt, "report");
    assert!(full > split && full > 800., "full {full}, split {split}");
    rt.click("filter");
    settle(&mut rt);
    let y = |rt: &Runtime<State>| rt.find("mine").unwrap().1.round();
    let top = y(&rt);
    rt.wheel(1000., 250., -160.);
    settle(&mut rt);
    let scrolled = y(&rt);
    assert!(scrolled < top);
    leader(&mut rt, "i");
    assert_eq!(width(&rt, "report"), 420.);
    let reload = |rt: &mut Runtime<State>, key: &str| {
        std::fs::write(&path, source.replace("\"filter\"", &format!("\"{key}\""))).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while rt.find(key).is_none() {
            assert!(std::time::Instant::now() < deadline, "no hot reload");
            std::thread::sleep(std::time::Duration::from_millis(10));
            settle(rt);
        }
    };
    reload(&mut rt, "reloaded-pin");
    assert_eq!(y(&rt), scrolled);
    leader(&mut rt, "w");
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.rex.snapshot(|_| None)["sidebar"], "tickets");
    leader(&mut rt, "o");
    press(&mut rt, Key::Enter);
    leader(&mut rt, "b");
    assert_eq!(width(&rt, "rex-area"), full);
    leader(&mut rt, "b");
    assert_eq!(y(&rt), scrolled);
    leader(&mut rt, "t");
    assert_eq!(width(&rt, "report"), full);
    reload(&mut rt, "reloaded-tab");
    assert_eq!(y(&rt), scrolled);
}

#[test]
fn tab_bar_offers_only_valid_moves_and_keeps_controls_reachable() {
    if !isolated() { return; }
    install("build", json!({"placements":["tab"]}));
    install("prs", json!({}));
    install("tickets", json!({"initialPlacement":"sidebar"}));
    let mut rt = window();
    let click = |rt: &mut Runtime<State>, key| { rt.click(key); settle(rt); };
    click(&mut rt, "drovx:shard:build");
    assert!(rt.find("shard.pin").is_none());
    click(&mut rt, "drovx:shard:prs");
    click(&mut rt, "shard.pin");
    click(&mut rt, "shard.switch");
    click(&mut rt, "pick:tickets");
    assert_eq!(rt.state.rex.snapshot(|_| None)["sidebar"], "tickets");
    click(&mut rt, "shard.sidebar");
    assert_eq!(rt.state.rex.snapshot(|_| None)["sidebarVisible"], false);
    click(&mut rt, "shard.sidebar");
    click(&mut rt, "shard.move_to_tab");
    assert_eq!(rt.state.rex.snapshot(|_| None)["tabs"][1]["picked"], true);
}

#[test]
fn the_picker_reveals_an_offscreen_tab_and_escape_cancels() {
    if !isolated() { return; }
    for i in 0..18 {
        install(&format!("report-{i:02}"), json!({}));
    }
    let mut rt = window();
    leader(&mut rt, "o");
    press(&mut rt, Key::End);
    press(&mut rt, Key::Enter);
    let (x, _) = rt.find("drovx:shard:report-17").unwrap();
    let [start, _, width, _] = rt.presented("strip").unwrap().0;
    assert!((start..start + width).contains(&x), "tab at {x}, strip {start} + {width}");
    leader(&mut rt, "o");
    press(&mut rt, Key::Home);
    press(&mut rt, Key::Escape);
    assert!(rt.find("shard-picker").is_none());
    assert_eq!(rt.state.rex.snapshot(|_| None)["tabs"][17]["picked"], true);
}

#[test]
fn discovery_keeps_the_focused_pane_and_a_workspace_change_restores_the_sidebar() {
    if !isolated() { return; }
    install("prs", json!({"initialPlacement":"sidebar"}));
    let mut rt = window();
    rt.update(|s, _| {
        s.rex.model.selected = Some("dev".into());
        s.rex.model.views.insert("dev".into(), serde_json::from_value(json!({
            "revision": 1,
            "windows": [{"window_id":"terminal", "focused_block_id":"shell",
                "layers":[{"kind":"tiled","layout":{"block_id":"shell"},"blocks":[{"block_id":"shell"}]}]}]
        })).unwrap());
    });
    settle(&mut rt);
    let width = |rt: &Runtime<State>| rt.presented("rex-area").unwrap().0[2].round();
    let before = width(&rt);
    install("build", json!({"placements":["tab"], "width":1200}));
    rt.update(|s, _| s.discover_shards(shard::scan(&s.root)));
    settle(&mut rt);
    assert_eq!(rt.state.rex.focused().as_deref(), Some("shell"));
    assert_eq!(before, width(&rt));
    leader(&mut rt, "u");
    assert_eq!(rt.state.rex.focused(), None);
    assert!(width(&rt) > before);
    rt.update(|s, _| s.rex.show("other".into(), None));
    settle(&mut rt);
    assert_eq!(width(&rt), before);
    assert_eq!(rt.state.rex.snapshot(|_| None)["sidebar"], "prs");
}

#[test]
fn live_host_nicknames_leave_workspace_routes_and_agent_panes_on_their_targets() {
    if !isolated() { return; }
    let mut rt = window();
    rt.update(|s, _| {
        s.settings.hosts = ssh::hosts(&json!([
            {"target":"one", "port":"2222", "socket":"/run/rex", "startup":true},
            {"target":"two", "nickname":"  Lab  "}
        ])).unwrap();
        for h in &s.settings.hosts {
            let mut client = rex::client::Client::new();
            client.remote = Some(ssh::Tunnel::stub(h.clone()));
            client.model.connected = true;
            client.model.sessions = serde_json::from_value(json!([{"session_id":format!("ws-{}", h.target), "label":"Dev"}])).unwrap();
            s.background.insert(h.target.clone(), client);
        }
        assert!(s.activate("one"));
        s.rex.model.selected = Some("ws-one".into());
        s.rex.model.views.insert("ws-one".into(), serde_json::from_value(json!({
            "revision": 1,
            "windows": [{"window_id":"chat", "focused_block_id":"agent",
                "layers":[{"kind":"tiled","layout":{"block_id":"agent"},"blocks":[{"block_id":"agent"}]}]}]
        })).unwrap());
        let id = s.rex.agent_id("agent");
        let conversation = agent::Conversation::recorded(&id, include_str!("../tests/fixtures/conversation.jsonl")).unwrap();
        let dir = shard::dir(&s.root, shard::CHAT);
        let shard = Shard::open_for(shard::CHAT, Some(&id), &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit);
        s.agents.insert(id, AgentPane { target: "one".into(), block: "agent".into(), conversation, shard });
    });
    settle(&mut rt);
    let count = |rt: &Runtime<State>, text: &str| rt.elements().iter().filter(|e| e.text.as_deref() == Some(text)).count();
    assert_eq!(count(&rt, "Local"), 1);
    assert_eq!(count(&rt, "Lab"), 1);
    let id = rt.state.rex.agent_id("agent");
    let chat = rt.state.agents[&id].conversation.clone();
    let rename = |rt: &mut Runtime<State>, name: &str| {
        rt.update(|s, tx| {
            let mut settings = s.settings.clone();
            settings.hosts[0].nickname = name.into();
            apply(s, settings, s.themes.clone(), tx);
        });
        settle(rt);
    };
    rename(&mut rt, "Lab");
    assert_eq!(count(&rt, "Lab"), 2);
    assert_eq!(count(&rt, "one"), 1);
    assert_eq!(count(&rt, "two"), 1);
    assert_eq!(rt.state.rex.target(), "one");
    assert_eq!(rt.state.rex.focused().as_deref(), Some("agent"));
    assert!(Arc::ptr_eq(&chat, &rt.state.agents[&id].conversation));

    rt.click("ws-two");
    settle(&mut rt);
    assert_eq!(rt.state.rex.target(), "two");
    rt.click("new-one");
    settle(&mut rt);
    assert_eq!(rt.state.rex.target(), "one");
    rename(&mut rt, "");
    assert_eq!(count(&rt, "Lab"), 1);
    assert_eq!(count(&rt, "one"), 1);
    assert!(Arc::ptr_eq(&chat, &rt.state.agents[&rt.state.rex.agent_id("agent")].conversation));
}

#[test]
fn ssh_host_key_confirmation_is_bound_to_the_displayed_offer() {
    use std::{
        fs,
        time::{Duration, Instant},
    };
    const KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f";
    const FP: &str = "SHA256:ZkAslGjFiUHdGf/WUL8rQvkib4PTvQatUV0OUQSncCA";
    let Some(dir) = std::env::var_os("DROVX_TEST_HOST_KEY") else {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join("config")).unwrap();
        fs::write(
            dir.join("config/settings.json"),
            r#"{"hosts":[{"target":"lab","port":"2222","socket":"/rex"}]}"#,
        )
        .unwrap();
        // Only these stand-ins on PATH. ssh-keygen fingerprints a synthetic public key.
        std::os::unix::fs::symlink("/usr/bin/ssh-keygen", dir.join("ssh-keygen")).unwrap();
        install::tests::write_program(
            &dir.join("ssh-keyscan"),
            "#!/bin/sh\n[ -f \"$DROVX_TEST_HOST_KEY/empty\" ] || echo ignored \"$KEY\"\n",
        );
        install::tests::write_program(
            &dir.join("ssh"),
            r#"#!/bin/sh
            cd "$DROVX_TEST_HOST_KEY" || exit 1
            case " $* " in *LogVerbose*)
                if [ -f legacy ]; then echo 'Bad configuration option: logverbose' >&2; exit 255; fi;;
            esac
            case " $* " in
                *" -G "*)
                    # Match sessiontype exec, then Match command for the actual master.
                    file=wrong
                    case " $* " in
                        *" -- lab true "*) file=known;;
                        *" -- lab exec sh -c 'read line' "*) file=known; [ ! -f mismatch ] || file=other;;
                    esac
                    if [ -f check_ip ]; then echo 'checkhostip yes'; else echo 'checkhostip no'; fi
                    printf 'hostname box\nport 2222\nuserknownhostsfile %s/%s\n' "$PWD" "$file"; exit 0;;
                *" -O forward "*) : > forwarded; exit 0;;
                *" -F /dev/null "*) printf /remote/agents; exit 0;;
            esac
            case " $* " in *BatchMode=yes*StrictHostKeyChecking=yes*UpdateHostKeys=no*) ;; *) exit 99;; esac
            case " $* " in *" -p 2222 "*) ;; *) exit 98;; esac
            if [ -f changed ]; then
                echo 'WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!' >&2
                echo 'SHA256:replacement.' >&2
                exit 255
            fi
            if [ ! -f known ]; then
                if [ -f switch_key ] && [ "$2" = -M ]; then FP=SHA256:first; fi
                [ -f legacy ] || echo "debug1: sshconnect.c:verify_host_key():1 (pid=$$): Server host key: ssh-ed25519 $FP" >&2
                echo 'No ED25519 host key is known for [box]:2222 and you have requested strict checking.' >&2
                echo 'Host key verification failed.' >&2
                exit 255
            fi
            if [ "$2" = -M ]; then : > "$4"; read line; fi
            exit 0"#,
        );
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env_clear()
            .env("PATH", dir)
            .env("HOME", dir)
            .env("DROVX_HOME", dir)
            .env("DROVX_TEST_HOST_KEY", dir)
            .env("KEY", KEY)
            .env("FP", FP)
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    let dir = std::path::Path::new(&dir);
    let known = dir.join("known");
    let mut rt = window();
    rt.update(|s, _| {
        s.waker = Some(Arc::new(|| {}));
        s.rex.toggle_settings();
    });
    settle(&mut rt);
    let click = |rt: &mut Runtime<State>, key| {
        rt.click(key);
        settle(rt);
    };
    let wait = |rt: &mut Runtime<State>, ready: &dyn Fn(&Runtime<State>) -> bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while !ready(rt) {
            assert!(Instant::now() < end, "{}", rt.state.snapshot());
            std::thread::sleep(Duration::from_millis(10));
            settle(rt);
        }
    };
    click(&mut rt, "section-hosts");
    let prompt = |rt: &Runtime<State>| rt.find("accept-key-lab").is_some();
    let manual = |rt: &Runtime<State>| {
        let tunnel = rt.state.background["lab"].remote.as_ref().unwrap();
        tunnel.blocked && tunnel.status.contains("terminal") && !prompt(rt)
    };
    fs::write(dir.join("wrong"), "conflicting entry").unwrap();
    // Strict SSH can report only an unknown name before checking the IP pin.
    for marker in ["legacy", "empty", "mismatch", "check_ip"] {
        fs::write(dir.join(marker), "").unwrap();
        click(&mut rt, "connect-lab");
        wait(&mut rt, &manual);
        let status = &rt.state.background["lab"].remote.as_ref().unwrap().status;
        if marker == "empty" {
            assert!(status.contains(FP) && status.contains("scan") && !status.contains("Settings"));
        } else if marker == "check_ip" {
            assert!(status.contains(FP) && status.contains("CheckHostIP"));
        }
        click(&mut rt, "connect-lab");
        fs::remove_file(dir.join(marker)).unwrap();
        assert!(!known.exists());
    }
    fs::write(dir.join("switch_key"), "").unwrap();
    fs::write(dir.join("empty"), "").unwrap();
    for empty in [true, false] {
        if !empty {
            fs::remove_file(dir.join("empty")).unwrap();
        }
        click(&mut rt, "connect-lab");
        wait(&mut rt, &manual);
        let status = &rt.state.background["lab"].remote.as_ref().unwrap().status;
        assert!(status.contains("First attempt: SHA256:first"), "{status}");
        assert!(status.contains(&format!("Latest attempt: {FP}")));
        assert!(status.contains("Possible attack") && status.contains("independently"));
        assert!(!status.contains("replace"));
        click(&mut rt, "connect-lab");
        assert!(!known.exists());
    }
    fs::remove_file(dir.join("switch_key")).unwrap();
    for marker in ["mismatch", "check_ip"] {
        click(&mut rt, "connect-lab");
        wait(&mut rt, &prompt);
        fs::write(dir.join(marker), "").unwrap();
        click(&mut rt, "accept-key-lab");
        wait(&mut rt, &manual);
        assert!(!known.exists() && !dir.join("other").exists());
        click(&mut rt, "connect-lab");
        fs::remove_file(dir.join(marker)).unwrap();
    }
    click(&mut rt, "connect-lab");
    wait(&mut rt, &prompt);
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some(FP)));
    let stale = rt.state.background["lab"]
        .remote
        .as_ref()
        .unwrap()
        .prompt
        .as_ref()
        .unwrap()
        .id
        .clone();
    click(&mut rt, "cancel-key-lab");
    assert!(!rt.state.background.contains_key("lab") && !known.exists());
    click(&mut rt, "connect-lab");
    wait(&mut rt, &prompt);
    request(Request::AcceptHostKey("lab".into(), stale));
    settle(&mut rt);
    assert!(prompt(&rt) && !known.exists());
    click(&mut rt, "accept-key-lab");
    wait(&mut rt, &|_| dir.join("forwarded").exists());
    let record = format!("[box]:2222 {KEY}\n");
    assert_eq!(fs::read_to_string(&known).unwrap(), record);
    assert_eq!(
        fs::read_to_string(dir.join("wrong")).unwrap(),
        "conflicting entry"
    );
    click(&mut rt, "connect-lab");
    fs::remove_file(dir.join("forwarded")).unwrap();
    fs::write(dir.join("legacy"), "").unwrap();
    click(&mut rt, "connect-lab");
    wait(&mut rt, &|_| dir.join("forwarded").exists());
    click(&mut rt, "connect-lab");
    fs::remove_file(dir.join("legacy")).unwrap();
    fs::write(dir.join("changed"), "").unwrap();
    click(&mut rt, "connect-lab");
    wait(&mut rt, &|rt| {
        rt.elements().iter().any(|e| {
            e.text.as_ref().is_some_and(|s| {
                s.contains("Possible attack")
                    && s.contains("SHA256:replacement")
                    && s.contains("known_hosts")
            })
        })
    });
    assert!(!prompt(&rt));
    assert_eq!(fs::read_to_string(known).unwrap(), record);
}

#[test]
fn automatic_discovery_does_not_overwrite_a_broken_settings_edit() {
    if !isolated() { return; }
    install("build", json!({}));
    let original = r#"{"shards":{"placements":{"report":"closed"},"hidden":"typo"}}"#;
    std::fs::write(Settings::path(), original).unwrap();
    drop(init());
    assert_eq!(std::fs::read_to_string(Settings::path()).unwrap(), original);
}
