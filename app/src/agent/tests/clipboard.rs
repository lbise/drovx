//! Real chat shard, pointer and key dispatch, and Rune's clipboard, without a display.
use super::*;
use crate::State;
use rune::{AppSpec, Key, KeyEvent, Mods, Runtime};

pub(super) fn chat(source: &str, test: impl FnOnce(&mut Runtime<State>, &rune::clipboard::MemoryClipboard, &Conversation)) {
    exchange("hi", source, test);
}

fn exchange(user: &str, source: &str, test: impl FnOnce(&mut Runtime<State>, &rune::clipboard::MemoryClipboard, &Conversation)) {
    exchange_at(user, source, None, test);
}

fn recording(user: &str, source: &str) -> String {
    [
        snapshot(),
        action(4, started("t1", user), None),
        action(5, json!({ "type": "chat/responsePart", "turnId": "t1",
            "part": { "kind": "markdown", "id": "p", "content": source } }), None),
    ].map(|v| v.to_string()).join("\n")
}

fn exchange_at(user: &str, source: &str, socket: Option<PathBuf>, test: impl FnOnce(&mut Runtime<State>, &rune::clipboard::MemoryClipboard, &Conversation)) {
    // Isolate the app's process-wide recording, settings, and request queue.
    if std::env::var_os("DROVX_CLIPBOARD_TEST").is_none() {
        let home = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env("DROVX_CLIPBOARD_TEST", "1").env("DROVX_HOME", home.path()).env_remove("DROVX_SHARDS")
            .output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        return;
    }
    let mut conv = Conversation::recorded("check", &recording(user, source)).unwrap();
    if let Some(socket) = socket {
        let mut chats = CONVERSATIONS.lock().unwrap();
        chats.remove("check");
        Arc::get_mut(&mut conv).unwrap().socket = Some(socket);
        conv.view.lock().unwrap().take(&json!({"result":{"type":"replay", "actions":[], "_meta":{
            "drovx/instance":"remote", "drovx/readImage":true, "drovx/listImages":true
        }}}), "me");
        chats.insert("check".into(), conv.clone());
    }
    *crate::ONLY.lock().unwrap() = Some("chat".into());
    let size = (780., 900.);
    let spec = AppSpec {
        setup: Some(|s: &mut State, wake| {
            crate::setup(s, wake);
            // Mount the recording inside a Rex agent pane, just like a live chat.
            s.only = None;
            s.rex.model.selected = Some("session".into());
            s.rex.model.views.insert("session".into(), serde_json::from_value(json!({
                "revision": 1,
                "windows": [{"window_id": "one", "focused_block_id": "check",
                    "layers": [{"kind": "tiled", "layout": {"block_id": "check"}, "blocks": [{"block_id": "check"}]}]}]
            })).unwrap());
            s.agents.insert("check".into(), crate::AgentPane {
                target: String::new(), block: "check".into(),
                conversation: get("check").unwrap(), shard: s.shards.pop().unwrap(),
            });
        }),
        poll: Some(crate::poll), on_key: Some(crate::on_key),
        ..AppSpec::new("Test", size, crate::init, crate::view)
    };
    let mut rt = rune::App::new(spec).on_key_capture(crate::on_key_capture)
        .on_modifiers(crate::links::modifiers).headless_runtime(size, rune::Env::new(true, 1.));
    let clip = rune::clipboard::memory();
    rt.use_clipboard(&clip);
    rt.window_focus(true);
    settle(&mut rt);
    rt.click("composer:check");
    settle(&mut rt);
    test(&mut rt, &clip, &conv);
}

#[test]
fn ctrl_click_chat_links() {
    let user = "Try (http://localhost:8080#start). git+https://git.example /tmp/https://path.example";
    let reply = "[guide](https://docs.example/path) or https://plain.example#test. view-source:https://outer.example [file](file:///tmp/x) [mail](mailto:a@example.org) git+https://repo.example `http://localhost:3000` `/tmp/a` `https://ignore.example and more`";
    exchange(user, reply, |rt, clip, _| {
        let guide = "https://docs.example/path";
        let plain = "https://plain.example#test";
        let local = "http://localhost:8080#start";
        let (x, y) = rt.find(guide).unwrap();
        let (px, py) = rt.find(plain).unwrap();
        let (ux, uy) = rt.find(local).unwrap();
        for excluded in ["file:///tmp/x", "mailto:a@example.org", "https://git.example", "https://repo.example", "https://path.example", "https://outer.example", "/tmp/a", "https://ignore.example and more"] {
            assert!(rt.find(excluded).is_none(), "{excluded}");
        }
        let ctrl = |rt: &mut Runtime<State>, ctrl| {
            rt.physical_input(rune::PhysicalInput::Modifiers(Mods { ctrl, ..Default::default() }));
            settle(rt);
        };
        rt.pointer_move(x, y);
        settle(rt);
        assert!(rt.find("link-preview").is_none());
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
        ctrl(rt, true);
        assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("https://docs.example")));
        rt.pointer_down(x, y);
        settle(rt);
        assert!(rt.state.links.opened.is_empty());
        rt.pointer_up(x, y);
        rt.pointer_move(0., 0.);
        ctrl(rt, false); // Ctrl-up can arrive after the click but before Rune dispatches it.
        assert_eq!(rt.state.links.opened, [guide]);
        ctrl(rt, true);
        rt.pointer_down(x, y);
        rt.pointer_up(px, py);
        settle(rt);
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        settle(rt);
        rt.pointer_leave();
        rt.pointer_up(x, y);
        settle(rt);
        assert_eq!(rt.state.links.opened, [guide]);
        rt.pointer_move(x, y);
        rt.button_down(x, y, rune::PointerButton::Middle);
        rt.button_up(x, y, rune::PointerButton::Middle);
        settle(rt);
        rt.pointer_down(px, py);
        ctrl(rt, false);
        rt.pointer_up(px, py);
        settle(rt);
        assert!(rt.find("link-preview").is_none());
        rt.pointer_down(px, py);
        ctrl(rt, true);
        rt.pointer_up(px, py);
        settle(rt);
        for (x, y) in [(px, py), (ux, uy)] {
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(rt);
        }
        let inline = "http://localhost:3000";
        let (ix, iy) = rt.find(inline).unwrap();
        rt.pointer_move(ix, iy);
        settle(rt);
        assert!(rt.find("link-preview").is_some());
        // Native PointerDispatch::Immediate drains button edges before later motion.
        // The headless driver needs explicit zero-time steps for that policy.
        rt.pointer_down(ix, iy);
        rt.frame(0.);
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods { ctrl: true, ..Default::default() }));
        rt.pointer_up(ix, iy);
        rt.frame(0.);
        rt.pointer_move(0., 0.);
        settle(rt);
        assert_eq!(rt.state.links.opened, [guide, plain, local, inline]);

        ctrl(rt, false);
        rt.pointer_down(ux, uy);
        rt.pointer_move(ux + 45., uy);
        rt.pointer_up(ux + 45., uy);
        settle(rt);
        let selected = rt.selected_text().unwrap();
        assert!(!selected.is_empty() && user.contains(&selected));
        rt.key_with(KeyEvent { key: Key::Command('c'), mods: Mods { ctrl: true, ..Default::default() } },
            rune::PhysicalKeyCode::KeyC, Some('c'));
        settle(rt);
        assert_eq!(clip.text().unwrap().as_str(), selected);
        assert_eq!(rt.state.links.opened.len(), 4);
    });
}

#[test]
fn plain_urls_keep_login_details_and_skip_nested_schemes() {
    let address = "https://public.example%40mail.example@private.example/path";
    let line = format!("data:text/plain,https://data.example magnet:?xs=https://other.example URL=https://docs.example ({address}) \
            ║https://x.io║ 'https://a.io' https://b.io/O'Reilly https://public.example'john@private.example/path");
    exchange(&line, &line, |rt, _, _| {
        let elements = rt.elements();
        let count = |key| elements.iter().filter(|e| e.key.as_deref() == Some(key)).count();
        for key in [address, "https://docs.example", "https://x.io", "https://a.io", "https://b.io/O'Reilly", "https://public.example'john@private.example/path"] {
            assert_eq!(count(key), 2, "{key}");
        }
        for key in ["https://public.example", "https://data.example", "https://other.example"] {
            assert_eq!(count(key), 0, "{key}");
        }
    });
}

#[test]
fn chat_links_preserve_wildcards_and_separate_origins() {
    let line = "URL=https://a.test,https://b.test:8443,http://localhost:8080 https://search.test/q?q=* https://x.test/a,https://x.test/b \
            https://a.example,file:///tmp/report ASPNETCORE_URLS=https://localhost:5001;http://localhost:5000";
    exchange(line, line, |rt, _, _| {
        let elements = rt.elements();
        for key in ["https://a.test", "https://b.test:8443", "http://localhost:8080", "https://search.test/q?q=*", "https://x.test/a,https://x.test/b",
            "https://a.example", "https://localhost:5001", "http://localhost:5000"] {
            assert_eq!(elements.iter().filter(|e| e.key.as_deref() == Some(key)).count(), 2, "{key}");
        }
    });
}

#[test]
fn ordinary_link_click_dismisses_the_picker() {
    exchange("https://example.org", "[guide](https://docs.example)", |rt, _, _| {
        for url in ["https://example.org", "https://docs.example"] {
            open_model_picker(rt);
            rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
            settle(rt);
            rt.click(url);
            settle(rt);
            assert!(rt.find("picker-model").is_none());
        }
        assert!(rt.state.links.opened.is_empty());
    });
}

#[test]
fn streaming_a_different_host_under_a_held_click_cancels_it() {
    chat("See https://one.example", |rt, _, conv| {
        let (x, y) = rt.find("https://one.example").unwrap();
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods { ctrl: true, ..Default::default() }));
        rt.pointer_move(x, y);
        settle(rt);
        rt.pointer_down(x, y);
        settle(rt);
        let delta = json!({ "type": "chat/delta", "turnId": "t1", "partId": "p", "content": ".org/path" });
        conv.view.lock().unwrap().take(&action(6, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        assert!(rt.find("https://one.example.org/path").is_some());
        rt.pointer_up(x, y);
        settle(rt);
        assert!(rt.state.links.opened.is_empty());
    });
}

#[test]
fn ctrl_hover_shows_the_host_before_long_login_details() {
    let url = format!("https://docs.example:{}@other.example/path", "x".repeat(500));
    chat(&format!("[guide]({url})"), |rt, _, _| {
        let (x, y) = rt.find(&url).unwrap();
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods { ctrl: true, ..Default::default() }));
        rt.pointer_move(x, y);
        settle(rt);
        assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("https://other.example")));
    });
}

#[test]
fn link_preview_fits_a_narrow_pane() {
    if !crate::shard_tabs::isolated() { return; }
    let size = (320., 200.);
    let mut rt = Runtime::new(crate::init(), |s, _| {
        rune::el().w_full().h_full().child(crate::links::preview(s,
            "https://docs.example.account.login.support.example.net:8080/path?query#fragment"))
    }, size, rune::Env::new(true, 1.));
    settle(&mut rt);
    let elements = rt.elements();
    let origin = elements.iter().find(|e| e.text.as_deref().is_some_and(|t| t.ends_with("example.net:8080"))).unwrap();
    assert!(origin.rect[0] >= 8. && origin.rect[0] + origin.rect[2] <= size.0 - 8., "{:?}", origin.rect);
}

#[test]
fn browser_start_failure_is_visible() {
    chat("reply", |rt, _, _| {
        let message = "Could not start xdg-open: No such file or directory";
        crate::request(crate::Request::OpenFailed(message.into()));
        settle(rt);
        assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some(message)));
    });
}

#[test]
fn ordinary_link_click_focuses_the_chat_pane() {
    use rex_client::connection::{Connection, HostCommand, TerminalSender};
    exchange("http://user.example", "[docs](https://docs.example)", |rt, _, _| {
        let (send, recv) = flume::unbounded();
        let term = crate::rex::term::Term::new(Connection {
            model: Default::default(), commands: TerminalSender::new(send, "session".into(), "check".into()),
            wake: flume::unbounded().1,
        });
        rt.state.rex.terms.insert("check".into(), term);
        rt.state.rex.model.views.get_mut("session").unwrap().windows[0].focused_block_id = Some("other".into());
        for url in ["http://user.example", "https://docs.example"] {
            let (x, y) = rt.find(url).unwrap();
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(rt);
            assert!(recv.try_iter().any(|cmd| matches!(cmd, HostCommand::Request { method, .. } if method == "session.focus_block")));
        }
        assert!(rt.state.links.opened.is_empty());
    });
}

fn open_model_picker(rt: &mut Runtime<State>) {
    let mods = Mods { ctrl: true, ..Default::default() };
    rt.key_with(KeyEvent { key: Key::Command('l'), mods }, rune::PhysicalKeyCode::KeyL, Some('l'));
    settle(rt);
    assert!(rt.find("picker-model").is_some());
}

#[test]
fn copying_from_the_transcript_also_dismisses_the_model_picker() {
    chat("a reply", |rt, clip, _| {
        open_model_picker(rt);
        rt.click("copy:u:t1");
        settle(rt);
        assert_eq!(clip.text().unwrap().as_str(), "hi");
        assert!(rt.find("picker-model").is_none());
    });
}

#[test]
fn an_open_model_picker_tracks_pins_from_another_pane() {
    chat("reply", |rt, _, conv| {
        conv.view.lock().unwrap().take(&models_listed(6), &conv.client_id);
        open_model_picker(rt);
        let pinned = |rt: &Runtime<State>| rt.elements().iter().any(|e| e.help.as_deref().is_some_and(|s| s.starts_with("Clear default model")));
        assert!(!pinned(rt));
        let mut settings = crate::theme::Settings::read();
        settings.default_model = Some(("openai".into(), "mini".into()));
        settings.write().unwrap();
        crate::request(crate::Request::Apply);
        settle(rt);
        assert!(pinned(rt));
        rt.click("pin:model:openai/mini");
        settle(rt);
        assert!(crate::theme::Settings::read().default_model.is_none());
    });
}

#[test]
fn reused_turn_ids_do_not_reopen_a_previous_conversations_files() {
    chat("reply", |rt, _, conv| {
        let mut seq = 5;
        let mut send = |update| {
            seq += 1;
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        for pass in 0..2 {
            if pass == 1 {
                send(json!({"type":"drovx/conversationChanged","reason":"resume"}));
                send(started("t1", "another conversation"));
            }
            send(json!({"type":"chat/toolCallStart","turnId":"t1","toolCallId":"w","toolName":"write","displayName":"write"}));
            send(json!({"type":"chat/toolCallReady","turnId":"t1","toolCallId":"w","confirmed":"not-needed","invocationMessage":"write","toolInput":r#"{"path":"a"}"#}));
            send(json!({"type":"chat/toolCallComplete","turnId":"t1","toolCallId":"w","result":{"success":true,"pastTenseMessage":"write"}}));
            send(json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
            settle(rt);
            assert!(rt.find("diff:t1:a").is_none());
            rt.click("files:t1");
            settle(rt);
            assert!(rt.find("diff:t1:a").is_some());
            let open = |rt: &Runtime<State>| rt.elements().iter().any(|e| e.help.as_deref() == Some("Hide the diff"));
            assert!(!open(rt));
            rt.click("diff:t1:a");
            settle(rt);
            assert!(open(rt));
        }
    });
}

#[test]
fn tab_click_dismisses_the_model_picker() {
    chat("a reply", |rt, _, _| {
        rt.update(|s, _| {
            for name in ["tabs", "settings"] {
                let dir = crate::shard::dir(&s.root, name);
                s.builtins.push(crate::shard::Shard::open(name, &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit));
            }
            s.rex.toggle_settings();
            s.rex.show("session".into(), Some("one".into()));
        });
        settle(rt);
        rt.paste("  draft\nline 2  ");
        settle(rt);
        open_model_picker(rt);
        rt.paste("gem");
        settle(rt);
        assert!(rt.find("picker-model").is_some());
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:check").text, "gem");
        rt.click("drovx:settings");
        settle(rt);
        assert!(rt.state.rex.settings_active());
        assert!(rt.find("composer:check").is_none());
        rt.click("one");
        settle(rt);
        assert!(rt.find("composer:check").is_some());
        assert!(rt.find("picker-model").is_none());
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:check").text, "  draft\nline 2  ");
    });
}

fn has_copy_toast(rt: &Runtime<State>) -> bool {
    rt.elements().iter().any(|e| e.text.as_deref() == Some("Copied to clipboard"))
}

pub(super) fn settle(rt: &mut Runtime<State>) {
    for _ in 0..12 { rt.frame(0.05); }
}

#[test]
fn inspect_beside_chat_and_return_without_losing_the_draft_or_focus() {
    chat(&format!("See renders/front.png or `/tmp/side.webp`.\n\n{}", image_reply()), |rt, _, conv| {
        rt.paste("keep this");
        wait("embedded preview", || {
            settle(rt);
            rt.elements().iter().any(|e| e.label.as_deref() == Some("sample"))
        });
        let rect = |rt: &Runtime<State>, key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap().rect;
        let before = rect(rt, "transcript:check");
        let pic = rt.elements().into_iter().find(|e| e.label.as_deref() == Some("sample")).unwrap().rect;
        rt.pointer_down(pic[0] + 8., pic[1] + 8.);
        rt.pointer_up(pic[0] + 8., pic[1] + 8.);
        wait("inline modal", || { settle(rt); rt.find("image-modal:actual").is_some() });
        assert_eq!(rect(rt, "transcript:check"), before);
        assert!(rt.find("viewer:check").is_none());
        rt.click("image-modal:actual");
        settle(rt);
        assert_eq!(rect(rt, "image-modal:pixels").map(f32::round)[2..], [32., 32.]);
        rt.click("image-modal:beside");
        settle(rt);
        assert!(rt.find("image-modal").is_none());
        assert_eq!(rt.presented_focus_key(), Some("composer:check"));
        rt.paste(" draft");
        settle(rt);
        assert_ne!(rect(rt, "transcript:check"), before);
        assert!(rt.find("viewer:check:next").is_none());
        rt.click("viewer:check:actual");
        settle(rt);
        assert_eq!(rect(rt, "viewer:check:pixels")[2..], [32., 32.]);
        rt.click("viewer:check:in");
        settle(rt);
        assert!(rect(rt, "viewer:check:pixels")[2] > 32.);
        rt.click("viewer:check:fullscreen");
        settle(rt);
        assert!(conv.fullscreen());
        assert_eq!(rect(rt, "viewer:check")[2..], [780., 900.]);
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert!(!conv.fullscreen());
        rt.click("viewer:check:close");
        settle(rt);
        assert_eq!(rect(rt, "transcript:check"), before);
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:check").text, "keep this draft");
        let pictures = &conv.describe()["turns"][0]["parts"][0]["pictures"];
        let key = format!("inline-image:{}", pictures[0]["id"].as_str().unwrap());
        rt.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        settle(rt);
        assert_eq!(rt.presented_focus_key(), Some(key.as_str()));
        let reading = rect(rt, "t1");
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        wait("keyboard modal", || { settle(rt); rt.find("image-modal:stage").is_some() });
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert!(rt.find("image-modal").is_none());
        assert_eq!(rt.presented_focus_key(), Some(key.as_str()));
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        settle(rt);
        assert!(rt.find("image-modal:close").is_some());
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:check").text, "keep this draft");
        rt.click("image-modal:close");
        settle(rt);
        assert!(rt.find("image-modal").is_none() && rt.find("viewer:check").is_none());
        assert_eq!(rt.presented_focus_key(), Some(key.as_str()));
        assert_eq!(rect(rt, "t1"), reading);
        let path = pictures[1]["id"].as_str().unwrap().to_owned();
        rt.click(&path);
        wait("disconnected file", || { settle(rt); rt.find("viewer:check:retry").is_some() });
    });
}

fn image_reply() -> String {
    use base64::Engine;
    let png = include_bytes!("../../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png");
    format!("![sample](data:image/png;base64,{})", base64::engine::general_purpose::STANDARD.encode(png))
}

#[test]
fn inline_image_modal_is_reachable_past_a_transcript_link() {
    exchange("See https://example.org", &image_reply(), |rt, _, conv| {
        let key = format!("inline-image:{}", conv.describe()["turns"][0]["parts"][0]["pictures"][0]["id"].as_str().unwrap());
        wait("inline image", || { settle(rt); rt.find(&key).is_some() });
        assert_eq!(rt.presented_focus_key(), Some("composer:check"));
        for target in ["https://example.org", &key] {
            rt.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
            settle(rt);
            assert_eq!(rt.presented_focus_key(), Some(target));
        }
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        settle(rt);
        assert!(rt.find("image-modal").is_some());
    });
}

#[test]
fn inline_image_modal_is_reachable_past_another_chats_viewer() {
    chat(&image_reply(), |rt, _, conv| {
        let other = Conversation::recorded("other", &recording("show me", "`renders/side.png`")).unwrap();
        let path = other.describe()["turns"][0]["parts"][0]["pictures"][0]["id"].as_str().unwrap().to_owned();
        rt.update(|s, _| {
            let dir = crate::shard::dir(&s.root, "chat");
            let shard = crate::shard::Shard::open_for("chat", Some("other"), &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit);
            s.agents.insert("other".into(), crate::AgentPane {
                target: String::new(), block: "other".into(), conversation: other, shard,
            });
            s.rex.model.views.get_mut("session").unwrap().windows[0].layers[0] = serde_json::from_value(json!({
                "kind":"tiled", "layout":{"split":{"direction":"horizontal", "ratio":0.5,
                    "before":{"block_id":"check"}, "after":{"block_id":"other"}}},
                "blocks":[{"block_id":"check"},{"block_id":"other"}]
            })).unwrap();
        });
        let key = format!("inline-image:{}", conv.describe()["turns"][0]["parts"][0]["pictures"][0]["id"].as_str().unwrap());
        wait("both replies", || { settle(rt); rt.find(&key).is_some() && rt.find(&path).is_some() });
        rt.click("composer:other");
        rt.paste("right draft");
        settle(rt);
        rt.click(&path);
        wait("other side viewer", || { settle(rt); rt.find("viewer:other:retry").is_some() });
        let viewer = rt.presented("viewer:other").unwrap().0;
        rt.click("composer:check");
        settle(rt);
        assert_eq!(rt.presented_focus_key(), Some("composer:check"));
        let press = |rt: &mut Runtime<State>, key| { rt.key(KeyEvent { key, mods: Mods::default() }); settle(rt); };
        for target in ["composer:other", "viewer:other", &key] {
            press(rt, Key::Tab);
            assert_eq!(rt.presented_focus_key(), Some(target));
            assert_eq!(rt.state.rex.focused().as_deref(), Some("check"));
        }
        press(rt, Key::Enter);
        wait("left original", || { settle(rt); rt.find("image-modal:stage").is_some() });
        assert_eq!(rt.presented("viewer:other").unwrap().0, viewer);
        press(rt, Key::Escape);
        assert_eq!(rt.presented_focus_key(), Some(key.as_str()));
        assert_eq!(rt.state.rex.focused().as_deref(), Some("check"));
        assert_eq!(rt.presented("viewer:other").unwrap().0, viewer);
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:check").text, "");
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:other").text, "right draft");
        rt.update(|_, tx| tx.blur());
        settle(rt);
        assert_eq!(rt.presented_focus_key(), Some("composer:check"));

        // A directional shortcut changes Rex focus without a pointer press or blur.
        let select = |rt: &mut Runtime<State>, block: &str| {
            rt.update(|s, _| s.rex.model.views.get_mut("session").unwrap().windows[0].focused_block_id = Some(block.into()));
            settle(rt);
        };
        rt.click("viewer:other");
        settle(rt);
        select(rt, "other");
        assert_eq!(rt.presented_focus_key(), Some("viewer:other"));
        select(rt, "check");
        assert_eq!(rt.state.rex.focused().as_deref(), Some("check"));
        assert_eq!(rt.presented_focus_key(), Some("composer:check"));
        for ch in "hello".chars() {
            press(rt, Key::Text(ch.to_string()));
        }
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:check").text, "hello");
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:other").text, "right draft");
    });
}

#[test]
fn inline_image_modal_blocks_terminal_keys_and_tab_shortcuts() {
    use rex_client::connection::{Connection, TerminalSender};
    chat(&image_reply(), |rt, _, conv| {
        let (send, recv) = flume::unbounded();
        rt.update(|s, tx| {
            s.rex.terms.insert("shell".into(), crate::rex::term::Term::new(Connection {
                model: Default::default(), commands: TerminalSender::new(send, "session".into(), "shell".into()),
                wake: flume::unbounded().1,
            }));
            let window = &mut s.rex.model.views.get_mut("session").unwrap().windows[0];
            window.focused_block_id = Some("shell".into());
            window.layers[0] = serde_json::from_value(json!({
                "kind":"tiled", "layout":{"split":{"direction":"horizontal", "ratio":0.5,
                    "before":{"block_id":"check"}, "after":{"block_id":"shell"}}},
                "blocks":[{"block_id":"check"},{"block_id":"shell"}]
            })).unwrap();
            s.rex.toggle_settings();
            s.rex.show("session".into(), Some("one".into()));
            tx.blur();
        });
        let key = format!("inline-image:{}", conv.describe()["turns"][0]["parts"][0]["pictures"][0]["id"].as_str().unwrap());
        wait("inline image", || { settle(rt); rt.find(&key).is_some() });
        rt.click(&key);
        settle(rt);
        assert_eq!(rt.state.rex.focused().as_deref(), Some("shell"));
        assert!(rt.find("image-modal").is_some());
        assert!(recv.is_empty());
        let letter = KeyEvent { key: Key::Text("x".into()), mods: Mods::default() };
        let shortcut = KeyEvent { key: Key::Command('2'), mods: Mods { ctrl: true, ..Default::default() } };
        rt.key(letter.clone());
        rt.paste("ignored");
        rt.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        settle(rt);
        assert_eq!(rt.presented_focus_key(), Some("image-modal:close"));
        rt.key(shortcut.clone());
        settle(rt);
        assert_eq!((recv.len(), rt.state.rex.current_tab()), (0, Some("one")));
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        rt.key(letter);
        settle(rt);
        assert_eq!(recv.len(), 1);
        rt.key(shortcut);
        settle(rt);
        assert!(rt.state.rex.settings_active());
    });
}

#[test]
fn inline_image_modal_is_workspace_sized_and_isolates_the_chat() {
    use base64::Engine;
    // Alternating one-pixel stripes cannot survive a round trip through the 2048 px preview.
    let stripes = image::GrayImage::from_fn(3072, 1536, |x, _| image::Luma([(x % 2) as u8 * 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    stripes.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(bytes.into_inner());
    let reply = format!("{}![stripes](data:image/png;base64,{data})\n\nBelow", "Above\n\n".repeat(40));
    chat(&reply, |rt, _, conv| {
        rt.update(|s, _| {
            s.rex.model.views.get_mut("session").unwrap().windows[0].layers[0] = serde_json::from_value(json!({
                "kind":"tiled", "layout":{"split":{"direction":"horizontal", "ratio":0.45,
                    "before":{"block_id":"check"}, "after":{"block_id":"other"}}},
                "blocks":[{"block_id":"check"},{"block_id":"other"}]
            })).unwrap();
        });
        rt.paste("unsent");
        let id = conv.describe()["turns"][0]["parts"][0]["pictures"][0]["id"].as_str().unwrap().to_string();
        let key = format!("inline-image:{id}");
        wait("visible stripes", || { settle(rt); rt.find(&key).is_some() });
        let (x, y) = rt.find("transcript:check").unwrap();
        rt.wheel(x, y, 100.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        assert!(conv.preview(&id).unwrap().size().unwrap()[0] < 3072);
        let rect = |rt: &Runtime<State>, key| rt.presented(key).unwrap().0.map(f32::round);
        let layout = |rt: &Runtime<State>| (rect(rt, "transcript:check"), rect(rt, "t1"), rect(rt, "composer:check"));
        let before = layout(rt);
        assert!(before.0[2] < 380. && before.1[1] < 0.);
        let press = |rt: &mut Runtime<State>, key| { rt.key(KeyEvent { key, mods: Mods::default() }); settle(rt); };
        // Runtime::click calls settle_all, which itself re-pins a scrolled-up transcript.
        let click = |rt: &mut Runtime<State>, key: &str| {
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(rt);
        };
        click(rt, &key);
        wait("modal", || { settle(rt); rt.find("image-modal:fit").is_some() });
        let fit = rect(rt, "image-modal:pixels");
        assert!(fit[2] > 720. && (fit[2] - fit[3] * 2.).abs() < 1.);
        assert_eq!(layout(rt), before);
        rt.wheel(x, y, -360.);
        rt.paste("ignored");
        press(rt, Key::Text("x".into()));
        press(rt, Key::PageDown);
        assert_eq!(layout(rt), before);
        assert_eq!(crate::nodes::edit(&mut rt.state, "composer:check").text, "unsent");
        click(rt, "image-modal:actual");
        let actual = rect(rt, "image-modal:pixels");
        assert_eq!(actual[2..], [3072., 1536.]);
        let pixels = rt.capture_subtree_pixels("image-modal:stage").unwrap();
        let row = pixels.rgba();
        assert!(row[0].abs_diff(row[4]) > 250);
        let (x, y) = rt.find("image-modal:stage").unwrap();
        rt.pointer_down(x, y);
        settle(rt);
        rt.pointer_move(x + 50., y - 30.);
        rt.pointer_up(x + 50., y - 30.);
        settle(rt);
        let moved = rect(rt, "image-modal:pixels");
        assert_eq!([moved[0] - actual[0], moved[1] - actual[1]], [50., -30.]);
        click(rt, "image-modal:in");
        assert!(rect(rt, "image-modal:pixels")[2] > actual[2]);
        click(rt, "image-modal:out");
        assert_eq!(rect(rt, "image-modal:pixels"), moved);
        click(rt, "image-modal:fit");
        assert_eq!(rect(rt, "image-modal:pixels"), fit);
        press(rt, Key::Escape);
        assert!(rt.find("image-modal").is_none() && rt.find("viewer:check").is_none());
        assert_eq!(rt.presented_focus_key(), Some("composer:check"));
        assert_eq!(layout(rt), before);
    });
}

#[test]
fn inline_image_modal_hands_the_ssh_original_to_the_side_viewer() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("ssh-forward.sock");
    let requests = fake_host(&socket);
    let file = dir.path().join("front.png");
    image::GrayImage::new(12, 9).save(&file).unwrap();
    exchange_at("hi", &format!("![remote]({})", file.display()), Some(socket), |rt, _, conv| {
        let id = conv.describe()["turns"][0]["parts"][0]["pictures"][0]["id"].as_str().unwrap().to_string();
        let key = format!("inline-image:{id}");
        let reply = || {
            let (msg, mut stream) = requests.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(msg["params"]["path"], json!(file));
            assert_eq!(msg["params"]["instance"], "remote");
            let result = match msg["method"].as_str().unwrap() {
                "drovx/listImages" => json!(["front.png", "side.png"]),
                "drovx/readImage" => json!(base64::engine::general_purpose::STANDARD.encode(
                    include_bytes!("../../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png"))),
                other => panic!("unexpected {other}"),
            };
            writeln!(stream, "{}", json!({"id":1, "result":result})).unwrap();
        };
        reply();
        wait("remote thumbnail", || { settle(rt); rt.find(&key).is_some() });
        rt.click(&key);
        settle(rt);
        reply();
        reply();
        wait("remote original and siblings", || { settle(rt); rt.find("image-modal:next").is_some() && rt.find("image-modal:actual").is_some() });
        rt.click("image-modal:actual");
        settle(rt);
        assert_eq!(rt.presented("image-modal:pixels").unwrap().0.map(f32::round)[2..], [32., 32.]);
        rt.click("image-modal:beside");
        settle(rt);
        assert!(rt.find("image-modal").is_none());
        let selected = rt.presented("viewer:check:pixels").unwrap().0;
        assert_eq!(selected.map(f32::round)[2..], [32., 32.]);
        assert!(rt.find("viewer:check:next").is_some() && requests.try_recv().is_err());
        // Peeking again and dismissing must leave the existing split and selection alone.
        let before = rt.presented("transcript:check").unwrap().0;
        rt.click(&key);
        settle(rt);
        assert!(rt.find("image-modal:close").is_some());
        rt.click("image-modal:close");
        settle(rt);
        assert_eq!(rt.presented("transcript:check").unwrap().0, before);
        assert_eq!(rt.presented("viewer:check:pixels").unwrap().0, selected);
    });
}

#[test]
fn viewer_steps_only_on_the_host_and_only_with_focus() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent.sock");
    let requests = fake_host(&socket);
    let file = dir.path().join("front.png");
    std::fs::write(&file, b"not the host image").unwrap();
    std::fs::write(dir.path().join("desktop.png"), []).unwrap();
    exchange_at("hi", &format!("`{}`", file.display()), Some(socket), |rt, _, conv| {
        let id = conv.describe()["turns"][0]["parts"][0]["pictures"][0]["id"].as_str().unwrap().to_string();
        let remote = base64::engine::general_purpose::STANDARD.encode(include_bytes!("../../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png"));
        let request = |name: &str| {
            let (msg, stream) = requests.recv_timeout(Duration::from_secs(3)).unwrap_or_else(|_| panic!("no request for {name}"));
            assert_eq!(msg["params"]["path"], json!(dir.path().join(name)));
            assert_eq!(msg["params"]["instance"], "remote");
            (msg["method"].as_str().unwrap().to_owned(), stream)
        };
        let reply = |mut stream: std::os::unix::net::UnixStream, result: Value| writeln!(stream, "{}", json!({"id":1, "result":result})).unwrap();
        let read = |name| {
            let (method, stream) = request(name);
            assert_eq!(method, "drovx/readImage");
            stream
        };
        let key = |rt: &mut Runtime<State>, key| { rt.key(KeyEvent { key, mods: Mods::default() }); settle(rt); };
        let shows = |rt: &Runtime<State>, text| rt.elements().iter().any(|e| e.text.as_deref() == Some(text));
        let open = |rt: &mut Runtime<State>, files: Value| {
            rt.click(&id);
            settle(rt);
            for _ in 0..2 {
                let (method, stream) = request("front.png");
                match method.as_str() {
                    "drovx/listImages" => reply(stream, files.clone()),
                    "drovx/readImage" => reply(stream, json!(remote)),
                    _ => panic!("unexpected {method}"),
                }
            }
            wait("preview", || { settle(rt); rt.find("viewer:check:stage").is_some() });
        };
        open(rt, json!(["back.jpg", "front.png", "side.webp"]));
        wait("position", || { settle(rt); shows(rt, "2 / 3") });
        rt.click("composer:check");
        settle(rt);
        key(rt, Key::Left);
        assert!(shows(rt, "2 / 3"));
        rt.click("viewer:check:stage");
        settle(rt);
        // Rex can move to a terminal before Rune releases the viewer's focus.
        rt.state.rex.model.views.get_mut("session").unwrap().windows[0].focused_block_id = Some("shell".into());
        key(rt, Key::Left);
        assert!(shows(rt, "2 / 3"));
        rt.state.rex.model.views.get_mut("session").unwrap().windows[0].focused_block_id = Some("check".into());
        rt.click("viewer:check:stage");
        settle(rt);
        key(rt, Key::Left);
        assert!(shows(rt, "1 / 3") && shows(rt, "back.jpg"));
        reply(read("back.jpg"), json!({"reason":"missing"}));
        wait("missing", || { settle(rt); rt.find("viewer:check:retry").is_some() });
        key(rt, Key::Left);
        rt.click("viewer:check:previous");
        settle(rt);
        assert!(shows(rt, "1 / 3"));
        rt.click("viewer:check:retry");
        settle(rt);
        reply(read("back.jpg"), json!({"reason":"format"}));
        wait("damaged", || { settle(rt); rt.find("viewer:check:retry").is_some() });
        rt.click("viewer:check:next");
        settle(rt);
        let mut slow = read("front.png");
        key(rt, Key::Right);
        reply(read("side.webp"), json!(remote));
        wait("last selection", || { settle(rt); rt.find("viewer:check:stage").is_some() });
        assert!(writeln!(slow, "late").is_err());
        assert!(shows(rt, "3 / 3") && shows(rt, "side.webp"));
        rt.set_viewport((320., 780.), 1.);
        settle(rt);
        assert!(rt.find("viewer:check:previous").is_some() && shows(rt, "3 / 3"));
        rt.click("viewer:check:previous");
        settle(rt);
        assert!(shows(rt, "2 / 3"));
        let mut pending = read("front.png");
        key(rt, Key::Right);
        reply(read("side.webp"), json!(remote));
        wait("narrow viewer", || { settle(rt); rt.find("viewer:check:stage").is_some() });
        assert!(writeln!(pending, "late").is_err());
        rt.set_viewport((780., 900.), 1.);
        settle(rt);
        rt.click("viewer:check:stage");
        settle(rt);
        key(rt, Key::Right);
        assert!(requests.try_recv().is_err());
        rt.click("viewer:check:fullscreen");
        settle(rt);
        key(rt, Key::Left);
        assert!(shows(rt, "2 / 3"));
        let mut pending = read("front.png");
        rt.click("viewer:check:close");
        settle(rt);
        assert!(writeln!(pending, "late").is_err());
        open(rt, json!(["front.png"]));
        wait("single image", || { settle(rt); shows(rt, "1 / 1") });
        assert!(rt.find("viewer:check:next").is_none());
        rt.click("viewer:check:close");
        settle(rt);
        open(rt, Value::Null);
        assert!(rt.find("viewer:check:next").is_none() && !shows(rt, "1 / 1"));
        rt.click("viewer:check:close");
        settle(rt);
        rt.click(&id);
        settle(rt);
        let mut pending = [request("front.png"), request("front.png")];
        rt.click("viewer:check:close");
        settle(rt);
        for (method, stream) in &mut pending {
            assert!(writeln!(stream, "late").is_err(), "{method} still open");
        }
    });
}

fn open_image_picker(rt: &mut Runtime<State>) {
    let mods = Mods { ctrl: true, shift: true, ..Default::default() };
    rt.key_with(KeyEvent { key: Key::Command('m'), mods }, rune::PhysicalKeyCode::KeyM, Some('m'));
    settle(rt);
    rt.paste("image");
    settle(rt);
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    settle(rt);
}

#[test]
fn image_picker_scrolls_to_the_keyboard_selection_and_wraps() {
    let source = (0..12).map(|i| format!("sprites/f{i:04}.png ")).collect::<String>() + "one.jpg two.jpg";
    chat(&source, |rt, _, conv| {
        let files = &conv.describe()["turns"][0]["parts"][0]["pictures"];
        open_image_picker(rt);
        for (key, i) in [(Some(Key::Up), 13), (Some(Key::Down), 0), (Some(Key::Up), 13), (None, 0)] {
            if let Some(key) = key {
                rt.key(KeyEvent { key, mods: Mods::default() });
            } else {
                rt.paste("sprites");
            }
            settle(rt);
            let row = format!("pick:{}", files[i]["id"].as_str().unwrap());
            let list = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("picker-images")).unwrap().rect;
            let (_, y) = rt.find(&row).unwrap();
            assert!((list[1]..list[1] + list[3]).contains(&y), "{row} at {y} outside {list:?}");
        }
    });
}

#[test]
fn viewer_keeps_the_reading_position_in_a_long_answer() {
    let source = format!("renders/front.png\n\n{}", "Words that wrap across the reading column. ".repeat(100));
    chat(&source, |rt, _, _| {
        rt.update(|_, tx| tx.scroll_to_instant("transcript:check", 0., 150.));
        settle(rt);
        let top = |rt: &Runtime<State>| rt.elements().into_iter().find(|e| e.key.as_deref() == Some("t1")).unwrap().rect[1];
        let before = top(rt);
        assert!(before < 0.);
        open_image_picker(rt);
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        wait("viewer", || { settle(rt); rt.find("viewer:check:close").is_some() });
        let during = top(rt);
        rt.click("viewer:check:close");
        settle(rt);
        let after = top(rt);
        assert!((after - before).abs() < 1., "before {before}, split {during}, after {after}");
    });
}

#[test]
fn inline_size_errors_show_the_limit_and_keep_the_alt_text() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent.sock");
    let requests = fake_host(&socket);
    exchange_at("hi", "![Screen](new.png)\n\n![Map](old.png)", Some(socket), |rt, _, _| {
        for _ in 0..2 {
            let (msg, mut stream) = requests.recv_timeout(Duration::from_secs(2)).unwrap();
            let mut result = json!({"reason":"large"});
            if msg["params"]["path"] == "new.png" { result["maxBytes"] = json!(20 << 20); }
            writeln!(stream, "{}", json!({"id":1,"result":result})).unwrap();
        }
        wait("inline size errors", || {
            settle(rt);
            [("Screen", "20 MiB"), ("Map", "5 MiB")].iter().all(|(alt, limit)| {
                rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|s| s.contains(alt) && s.contains(limit)))
            })
        });
    });
}

#[test]
fn an_image_split_across_deltas_renders_and_copies_the_original_markdown() {
    use base64::Engine;
    let png = include_bytes!("../../../../rex-client/resources/icons/32x32/apps/dev.shuv.rex-rune.png");
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let start = format!("Before ![sample](data:image/png;base64,{}", &data[..100]);
    let end = format!("{} \"See [details](doc)\") After\n\n`![literal](photo.png)`\n\n![](https://example.org/p.png) ![bad](data:image/png;base64,bad)", &data[100..]);
    chat(&start, |rt, clip, conv| {
        assert!(!rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|s| s.contains("base64"))));
        for (seq, update) in [
            (6, json!({ "type": "chat/delta", "turnId": "t1", "partId": "p", "content": end })),
            (7, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 })),
        ] {
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
            wait("inline preview", || {
                settle(rt);
                rt.elements().iter().any(|e| e.label.as_deref() == Some("sample") && e.rect[2..] == [32., 32.])
            });
            for expected in ["![literal](photo.png)", "Image unavailable", "Image unavailable: bad"] {
                assert!(rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(expected))), "{expected}");
            }
            rt.click("copy:a:t1");
            settle(rt);
            assert_eq!(clip.text().unwrap().as_str(), format!("{start}{end}"));
        }
    });
}

#[test]
fn copy_a_reply_larger_than_one_js_string() {
    let picture = format!("![screenshot](data:image/png;base64,{})", "A".repeat(4_200_000));
    let source = [picture.as_str(); 4].join("\n\n");
    chat(&source, |rt, clip, _| {
        rt.click("copy:a:t1");
        settle(rt);
        assert!(clip.text().is_some_and(|s| s.as_str() == source));
    });
}

#[test]
fn copy_each_block_as_the_answer_streams() {
    let first = "    const café = 1;\n\n\tconsole.log('雪');";
    let source = format!("A `word`.\n\n```js\n{first}\n```\n\nThen:\n\n```\nafter-");
    chat(&source, |rt, clip, conv| {
        let check = |rt: &mut Runtime<State>, key: &str, expected: &str| {
            clip.set_text("before");
            rt.click(key);
            settle(rt);
            assert_eq!(clip.text().unwrap().as_str(), expected);
            assert!(has_copy_toast(rt));
            let copied: Vec<_> = rt.elements().into_iter().filter(|e| e.help.as_deref() == Some("Copied")).filter_map(|e| e.key).collect();
            assert_eq!(copied, [key]);
        };
        check(rt, "copy:code:0", first);
        check(rt, "copy:code:1", "after-");
        let tail = format!("2\n  {}\n```", "long ".repeat(24));
        for (seq, update) in [
            (6, json!({ "type": "chat/delta", "turnId": "t1", "partId": "p", "content": tail })),
            (7, json!({ "type": "chat/turnComplete", "turnId": "t1", "duration": 5 })),
        ] {
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
            settle(rt);
            assert_eq!(rt.elements().iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("copy:code:"))).count(), 2);
            if seq == 6 {
                assert!(!rt.elements().iter().any(|e| e.help.as_deref() == Some("Copied")), "the block has grown");
            }
            check(rt, "copy:code:1", &format!("after-2\n  {}", "long ".repeat(24)));
        }
        check(rt, "copy:code:0", first);
        check(rt, "copy:a:t1", &format!("{source}{tail}"));
    });
}

#[test]
fn diff_and_diagram_fences_copy_their_source() {
    chat("```diff\n-old\n+new\n```\n\n```mermaid\nflowchart LR\n  A --> B\n```", |rt, clip, _| {
        for (key, expected) in [("copy:diff:0", "-old\n+new"), ("copy:diagram:0", "flowchart LR\n  A --> B")] {
            rt.click(key);
            settle(rt);
            assert_eq!(clip.text().unwrap().as_str(), expected);
        }
    });
}

#[test]
fn rejected_copy_keeps_the_clipboard_and_reports_failure() {
    chat("after", |rt, clip, _| {
        clip.set_text("before");
        clip.fail_writes(Some("clipboard busy"));
        rt.click("copy:a:t1");
        settle(rt);
        assert_eq!(clip.text().unwrap().as_str(), "before");
        assert!(!has_copy_toast(rt));
        assert!(!rt.elements().iter().any(|e| e.help.as_deref() == Some("Copied")));
        assert!(rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|s| s.contains("clipboard busy"))));
    });
}

#[test]
fn drag_in_reply_copies_only_the_selected_range() {
    chat("word word\n\n**more more**\n\n```js\nfirst\nsecond\nthird\n```", |rt, clip, _| {
        let point = |text: &str, fraction: f32| {
            let e = rt.elements().into_iter().find(|e| e.text.as_deref() == Some(text)).unwrap();
            (e.rect[0] + fraction * e.text_size.unwrap()[0], e.rect[1] + e.rect[3] / 2.)
        };
        // Repeated words put the first word's end just left of the line's midpoint.
        let start = point("word word", 0.);
        let mid = point("word word", 0.47);
        let end = point("more more", 0.47);
        let code = point("first\nsecond\nthird", 0.);
        let copy = |rt: &mut Runtime<State>, shift| {
            let mods = Mods { ctrl: true, shift, ..Default::default() };
            rt.key_with(KeyEvent { key: Key::Command('c'), mods }, rune::PhysicalKeyCode::KeyC, Some('c'));
            settle(rt);
        };
        for ((x, y), (to_x, to_y), shift, expected) in [
            (start, mid, false, "word"),
            (mid, end, false, " word\n\nmore"),
            (code, (code.0 + 100., code.1), true, "second"),
        ] {
            clip.set_text("before");
            rt.pointer_down(x, y);
            rt.frame(0.05); // Let the composer react before the selection has any length.
            rt.pointer_move(to_x, to_y);
            rt.pointer_up(to_x, to_y);
            settle(rt);
            assert_eq!(rt.selected_text().as_deref(), Some(expected));
            copy(rt, shift);
            assert_eq!(clip.text().unwrap().as_str(), expected);
            assert!(has_copy_toast(rt));
            for _ in 0..3 { settle(rt); }
            assert!(!has_copy_toast(rt), "the toast should disappear");
        }
        clip.set_text("before");
        clip.fail_writes(Some("clipboard busy"));
        copy(rt, false);
        assert_eq!(clip.text().unwrap().as_str(), "before");
        assert!(!has_copy_toast(rt));
        assert!(rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|s| s.contains("clipboard busy"))));
    });
}
