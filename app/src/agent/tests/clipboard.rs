//! Real chat shard, pointer and key dispatch, and Rune's clipboard, without a display.
use super::*;
use crate::State;
use rune::{AppSpec, Key, KeyEvent, Mods, Runtime};

fn chat(source: &str, test: impl FnOnce(&mut Runtime<State>, &rune::clipboard::MemoryClipboard, &Conversation)) {
    exchange("hi", source, test);
}

fn exchange(user: &str, source: &str, test: impl FnOnce(&mut Runtime<State>, &rune::clipboard::MemoryClipboard, &Conversation)) {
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
    let lines = [
        snapshot(),
        action(4, started("t1", user), None),
        action(5, json!({ "type": "chat/responsePart", "turnId": "t1",
            "part": { "kind": "markdown", "id": "p", "content": source } }), None),
    ].map(|v| v.to_string()).join("\n");
    let conv = Conversation::recorded("check", &lines).unwrap();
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
    use rex_rune::connection::{Connection, HostCommand, TerminalSender};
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
fn chat_keeps_its_place_across_tabs() {
    chat(&"a long answer\n\n".repeat(60), |rt, _, conv| {
        let y = |rt: &Runtime<State>| rt.find("u:check:t1").unwrap().1.round();
        let bottom = y(rt);
        rt.wheel(400., 400., 360.);
        settle(rt);
        let reading = y(rt);
        assert!(reading > bottom && rt.find("pill").is_some());

        let visit = |rt: &mut Runtime<State>, seq: Option<u64>| {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            assert!(rt.find("composer:check").is_none());
            if let Some(seq) = seq {
                let delta = json!({"type":"chat/delta", "turnId":"t1", "partId":"p", "content":"streaming\n\n".repeat(10)});
                conv.view.lock().unwrap().take(&action(seq, delta, None), &conv.client_id);
                conv.news.store(true, Ordering::SeqCst);
                settle(rt);
            }
            rt.update(|s, _| s.rex.show("session".into(), Some("one".into())));
            rt.frame(0.016);
        };
        for seq in [None, Some(6)] {
            visit(rt, seq);
            assert_eq!(y(rt), reading, "first frame back");
            settle(rt);
            assert_eq!(y(rt), reading);
            assert!(rt.find("pill").is_some());
        }
        rt.click("pill");
        settle(rt);
        let latest = y(rt);
        assert!(latest < bottom && rt.find("pill").is_none());
        visit(rt, Some(7));
        settle(rt);
        let following = y(rt);
        assert!(following < latest && rt.find("pill").is_none());

        rt.wheel(400., 400., 360.);
        settle(rt);
        visit(rt, None);
        settle(rt);
        assert!(rt.find("pill").is_some());
        rt.key(KeyEvent { key: Key::End, mods: Mods { ctrl: true, ..Default::default() } });
        for _ in 0..4 { rt.frame(0.05); }
        visit(rt, Some(8));
        settle(rt);
        assert!(y(rt) < following, "leaving during Latest still follows new output");
        assert!(rt.find("pill").is_none());
    });
}

fn many_models(conv: &Conversation) {
    let mut models = models_listed(6);
    models["params"]["action"]["agents"][0]["models"] = (0..40)
        .map(|i| json!({"id":format!("openai/{i}"), "provider":"pi", "name":format!("Model {i}"), "vendor":"openai"}))
        .collect();
    conv.view.lock().unwrap().take(&models, &conv.client_id);
}

#[test]
fn latest_survives_a_tab_switch_in_the_same_frame() {
    chat(&"line\n\n".repeat(60), |rt, _, conv| {
        rt.wheel(400., 400., 360.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        let mods = Mods { ctrl: true, ..Default::default() };
        rt.key(KeyEvent { key: Key::End, mods });
        rt.key_up(KeyEvent { key: Key::End, mods });
        rt.key_with(KeyEvent { key: Key::Command(','), mods }, rune::PhysicalKeyCode::Comma, Some(','));
        settle(rt);
        assert!(rt.find("composer:check").is_none());
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"more\n\n".repeat(90)});
        conv.view.lock().unwrap().take(&action(6, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert!(rt.find("pill").is_none());
    });
}

#[test]
fn a_growing_thinking_step_keeps_the_same_reading_offset() {
    chat("working", |rt, _, conv| {
        let send = |seq, update| {
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        send(6, json!({"type":"chat/responsePart","turnId":"t1",
            "part":{"kind":"reasoning","id":"thought","startedAt":"2026-12-10T10:00:00Z","content":"line\n".repeat(100)}}));
        settle(rt);
        rt.click("step:t1/thought");
        settle(rt);
        rt.wheel(400., 400., 360.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        let y = |rt: &Runtime<State>| rt.presented("r:check:t1").unwrap().0[1];
        let reading = y(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((680., 900.), 1.);
        send(7, json!({"type":"chat/reasoning","turnId":"t1","partId":"thought","content":"more\n".repeat(150)}));
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(y(rt), reading);
    });
}

fn append(conv: &Conversation, seq: u64, update: Value) {
    conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
    conv.news.store(true, Ordering::SeqCst);
}

#[test]
fn finishing_a_turn_keeps_the_explicitly_opened_preview() {
    chat("working", |rt, _, conv| {
        append(conv, 6, json!({"type":"chat/responsePart","turnId":"t1",
            "part":{"kind":"reasoning","id":"thought","startedAt":"2026-12-10T10:00:00Z","content":"line\n".repeat(100)}}));
        settle(rt);
        rt.click("step:t1/thought");
        settle(rt);
        rt.wheel(400., 400., 360.);
        settle(rt);
        let y = |rt: &Runtime<State>| rt.presented("thought:r:check:t1:thought").unwrap().0[1];
        let reading = y(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        append(conv, 7, json!({"type":"chat/reasoning","turnId":"t1","partId":"thought","content":"","duration":2000}));
        append(conv, 8, json!({"type":"chat/responsePart","turnId":"t1","part":{"kind":"markdown","id":"answer","content":"more\n\n".repeat(100)}}));
        append(conv, 9, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert!((y(rt) - reading).abs() < 50., "thought at {}, was {reading}", y(rt));
    });
}

#[test]
fn a_wrapped_draft_keeps_its_relative_position_after_reflow() {
    chat("working", |rt, _, _| {
        rt.set_viewport((480., 900.), 1.);
        settle(rt);
        rt.paste("long wrapped text ".repeat(160));
        settle(rt);
        let (x, y) = rt.find("editor-viewport").unwrap();
        rt.wheel(x, y, 300.);
        settle(rt);
        let reading = editor_offset(rt);
        assert!(reading > 1000.);
        for width in [1300., 480.] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((width, 900.), 1.);
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            assert!(editor_offset(rt) > 0.);
        }
        assert!((editor_offset(rt) - reading).abs() < 3., "{} vs {reading}", editor_offset(rt));
    });
}

#[test]
fn pending_messages_keep_their_position_while_the_queue_fits() {
    chat("working", |rt, _, conv| {
        rt.set_viewport((480., 900.), 1.);
        append(conv, 6, pending_set("q1", "queued", &"wrapped words ".repeat(20)));
        settle(rt);
        let (x, y) = rt.find("pending:check").unwrap();
        rt.wheel(x, y, -80.);
        settle(rt);
        let offset = |rt: &Runtime<State>| rt.presented("pending:check").unwrap().0[1] - rt.presented("q1").unwrap().0[1];
        assert_eq!(offset(rt), 80.);
        for (width, expected) in [(1300., 0.), (480., 80.)] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((width, 900.), 1.);
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            assert_eq!(offset(rt), expected, "width {width}");
        }
    });
}

#[test]
fn removing_an_earlier_pending_message_keeps_the_visible_one() {
    chat("working", |rt, _, conv| {
        append(conv, 6, pending_set("q1", "queued", &"before\n".repeat(12)));
        append(conv, 7, pending_set("q2", "queued", &"reading\n".repeat(40)));
        settle(rt);
        let y = |rt: &Runtime<State>| rt.presented("q2").unwrap().0[1] - rt.presented("composer:check").unwrap().0[1];
        let (x, top) = rt.find("q1").unwrap();
        let offset = rt.presented("q2").unwrap().0[1] - rt.presented("q1").unwrap().0[1];
        rt.wheel(x, top - offset / 2. + 40., -offset - 60.);
        settle(rt);
        let reading = y(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        append(conv, 8, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        let mut next = started("t2", "before");
        next["queuedMessageId"] = json!("q1");
        append(conv, 9, next);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert!(rt.find("q1").is_none());
        assert_eq!(y(rt), reading);
    });
}

#[test]
fn narrowing_a_finished_thought_reflows_its_old_lines() {
    narrow_step(true);
}

#[test]
fn narrowing_a_text_step_reflows_its_old_lines() {
    narrow_step(false);
}

fn narrow_step(thought: bool) {
    let wrapped = "long wrapped text ".repeat(350);
    chat(if thought { "working" } else { &wrapped }, |rt, _, conv| {
        rt.set_viewport((1300., 900.), 1.);
        let mut seq = 5;
        let mut send = |update| {
            seq += 1;
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        if thought {
            send(json!({"type":"chat/responsePart","turnId":"t1",
                "part":{"kind":"reasoning","id":"thought","startedAt":"2026-12-10T10:00:00Z","content":wrapped}}));
            send(json!({"type":"chat/reasoning","turnId":"t1","partId":"thought","content":"","duration":2000}));
        }
        send(json!({"type":"chat/toolCallStart","turnId":"t1","toolCallId":"cmd","toolName":"bash","displayName":"bash"}));
        settle(rt);
        rt.click(if thought { "step:t1/thought" } else { "step:t1/p" });
        settle(rt);
        rt.wheel(600., 400., 100.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((480., 900.), 1.);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        let end = rt.presented("step:t1/cmd").unwrap().0[1];
        // The last 100 points of wrapped Markdown grow by more than 10x.
        let limit = if thought { 1800. } else { 2100. };
        assert!((400.0..limit).contains(&end), "next step at {end}");
    });
}

#[test]
fn widening_a_growing_thinking_step_keeps_the_old_text_in_view() {
    widen_thought(false);
}

#[test]
fn widening_a_finished_thinking_step_keeps_the_old_text_in_view() {
    widen_thought(true);
}

fn widen_thought(finished: bool) {
    chat("working", |rt, _, conv| {
        rt.set_viewport((480., 900.), 1.);
        let send = |seq, update| {
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        send(6, json!({"type":"chat/responsePart","turnId":"t1",
            "part":{"kind":"reasoning","id":"thought","startedAt":"2026-12-10T10:00:00Z","content":"long wrapped text ".repeat(350)}}));
        settle(rt);
        rt.click("step:t1/thought");
        settle(rt);
        rt.wheel(300., 400., 360.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((1300., 900.), 1.);
        send(7, json!({"type":"chat/reasoning","turnId":"t1","partId":"thought","content":"\nmore".repeat(200)}));
        if finished {
            send(8, json!({"type":"chat/reasoning","turnId":"t1","partId":"thought","content":"","duration":2000}));
        }
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        let text = rt.elements().into_iter().find(|e| e.text.as_deref().is_some_and(|s| s.ends_with("\nmore"))).unwrap();
        let end = text.rect[1] + text.rect[3] - 200. * text.text_style.unwrap().line_height;
        assert!(end > 600., "old end at {end}");
    });
}

fn ask_editor(conv: &Conversation, seq: u64, words: &str) {
    let request = json!({"type":"chat/inputRequested","request":{"id":"q","questions":[
        {"kind":"text","id":"answer","title":"Continue?","message":"","defaultValue":words}]}});
    conv.view.lock().unwrap().take(&action(seq, request, None), &conv.client_id);
    conv.news.store(true, Ordering::SeqCst);
}

fn editor_offset(rt: &Runtime<State>) -> f32 {
    rt.presented("editor-viewport").unwrap().0[1] - rt.presented("composer:check").unwrap().0[1]
}

#[test]
fn a_question_can_cover_the_open_slash_menu() {
    chat("working", |rt, _, conv| {
        conv.view.lock().unwrap().recorded_items = (0..40).map(|i| json!({
            "insertText":format!("/cmd{i} "), "attachment":{"type":"simple","label":format!("/cmd{i}")}
        })).collect();
        rt.paste("/");
        settle(rt);
        let (x, y) = rt.find("commands").unwrap();
        rt.wheel(x, y, -200.);
        settle(rt);
        let first = |rt: &Runtime<State>| rt.find("cmd:/cmd0").unwrap().1.round();
        let reading = first(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        ask_editor(conv, 6, "");
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert!(rt.find("commands").is_none());
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert_eq!(first(rt), reading);
    });
}

#[test]
fn a_question_list_keeps_its_offset_while_it_fits() {
    chat("working", |rt, _, conv| {
        rt.set_viewport((450., 900.), 1.);
        let options: Vec<_> = (0..4).map(|i| json!({"id":i.to_string(),"label":"Option","description":"words ".repeat(62)})).collect();
        let request = json!({"type":"chat/inputRequested","request":{"id":"q","questions":[
            {"kind":"single-select","id":"answer","title":"Pick","message":"","options":options}]}});
        conv.view.lock().unwrap().take(&action(6, request, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        let (x, y) = rt.find("questions").unwrap();
        rt.wheel(x, y, -80.);
        settle(rt);
        let offset = |rt: &Runtime<State>| rt.elements().into_iter().find(|e| e.path.ends_with("/option:answer:0")).unwrap().scrolled[1];
        let reading = offset(rt);
        assert!(reading > 0.);
        for (width, expected) in [(1300., 0.), (450., reading)] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((width, 900.), 1.);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            assert_eq!(offset(rt), expected, "width {width}");
        }
    });
}

#[test]
fn the_question_editor_has_its_own_scroll_position() {
    chat("working", |rt, _, conv| {
        ask_editor(conv, 6, &"answer\n".repeat(50));
        settle(rt);
        let (x, y) = rt.find("editor-viewport").unwrap();
        rt.wheel(x, y, -200.);
        settle(rt);
        let reading = editor_offset(rt);
        assert!(reading > 0.);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(editor_offset(rt), reading);
    });
}

#[test]
fn compact_instructions_keep_their_position_only_while_open() {
    chat("done", |rt, _, conv| {
        let done = json!({"type":"chat/turnComplete","turnId":"t1","duration":5});
        conv.view.lock().unwrap().take(&action(6, done, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        let compact = |rt: &mut Runtime<State>| {
            let mods = Mods { ctrl: true, shift: true, ..Default::default() };
            rt.key_with(KeyEvent { key: Key::Command('m'), mods }, rune::PhysicalKeyCode::KeyM, Some('m'));
            settle(rt);
            rt.click("menu:compact");
            settle(rt);
            assert!(rt.find("picker-compact").is_some());
        };
        compact(rt);
        rt.paste("instructions\n".repeat(50));
        settle(rt);
        let (x, y) = rt.find("editor-viewport").unwrap();
        rt.wheel(x, y, 200.);
        settle(rt);
        let reading = editor_offset(rt);
        assert!(reading > 0.);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(editor_offset(rt), reading);
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert!(rt.find("picker-compact").is_none());
        compact(rt);
        assert_eq!(editor_offset(rt), 0.);
        rt.paste("second\n".repeat(50));
        settle(rt);
        rt.wheel(x, y, 200.);
        settle(rt);
        open_model_picker(rt);
        compact(rt);
        rt.paste("different\n".repeat(80));
        settle(rt);
        assert!(editor_offset(rt) > 1200., "old position: {}", editor_offset(rt));
    });
}

#[test]
fn picking_a_model_in_an_empty_chat_restores_the_first_draft() {
    chat("done", |rt, _, conv| {
        let empty = json!({"type":"drovx/conversationChanged","reason":"new"});
        conv.view.lock().unwrap().take(&action(6, empty, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        assert!(rt.find("empty").is_some());
        rt.paste("draft\n".repeat(40));
        settle(rt);
        let (x, y) = rt.find("editor-viewport").unwrap();
        rt.wheel(x, y, 160.);
        settle(rt);
        let reading = editor_offset(rt);
        assert!(reading > 0.);
        open_model_picker(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        rt.click("composer:check");
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert_eq!(editor_offset(rt), reading);
    });
}

#[test]
fn a_question_hides_but_does_not_reset_the_draft_attachments() {
    chat("working", |rt, _, conv| {
        rt.set_viewport((650., 900.), 1.);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(300, 300).write_to(&mut png, image::ImageFormat::Png).unwrap();
        for _ in 0..4 { conv.paste_image(png.get_ref()); }
        settle(rt);
        rt.click("picture");
        settle(rt);
        let (x, y) = rt.find("attachments").unwrap();
        rt.wheel(x, y, -80.);
        settle(rt);
        let offset = |rt: &Runtime<State>| rt.elements().into_iter().find(|e| e.path.ends_with("/images")).unwrap().scrolled[1];
        let reading = offset(rt);
        assert!(reading > 0.);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        ask_editor(conv, 6, "");
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert!(rt.find("attachments").is_none());
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert_eq!(offset(rt), reading);
    });
}

#[test]
fn a_question_and_a_picker_leave_the_draft_offset_alone() {
    chat("working", |rt, _, conv| {
        rt.paste("draft\n".repeat(40));
        settle(rt);
        let (x, y) = rt.find("editor-viewport").unwrap();
        rt.wheel(x, y, 160.);
        settle(rt);
        let offset = |rt: &Runtime<State>| rt.presented("editor-viewport").unwrap().0[1] - rt.presented("composer:check").unwrap().0[1];
        let reading = offset(rt);
        assert!(reading > 0.);
        open_model_picker(rt);
        rt.paste("filter");
        settle(rt);
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert_eq!(offset(rt), reading);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        ask_editor(conv, 6, "");
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(offset(rt), 0.);
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert_eq!(offset(rt), reading);
    });
}

#[test]
fn returning_from_the_parent_reopens_the_same_child_at_its_reading_position() {
    chat("working", |rt, _, conv| {
        let child = json!({"type":"drovx/subagent","task":{"id":"run","title":"Inspect","status":"running","model":"sample/fast"},
            "append":[{"role":"assistant","text":"child line\n\n".repeat(80)}]});
        conv.view.lock().unwrap().take(&action(6, child, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        let open = |rt: &mut Runtime<State>| {
            rt.key_with(KeyEvent { key: Key::Command('s'), mods: Mods { alt: true, ..Default::default() } },
                rune::PhysicalKeyCode::KeyS, Some('s'));
            settle(rt);
            assert!(rt.find("back-parent").is_some());
        };
        open(rt);
        let y = |rt: &Runtime<State>| rt.presented("r:check:child:run:0").unwrap().0[1];
        let bottom = y(rt);
        rt.wheel(400., 400., 360.);
        settle(rt);
        let reading = y(rt);
        assert!(reading > bottom);
        rt.click("back-parent");
        settle(rt);
        assert!(rt.find("back-parent").is_none());
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        rt.click("composer:check");
        settle(rt);
        open(rt);
        assert!((y(rt) - reading).abs() < 0.5);
    });
}

#[test]
fn closing_a_tall_picker_does_not_resume_following() {
    chat(&"line\n\n".repeat(60), |rt, _, conv| {
        many_models(conv);
        open_model_picker(rt);
        rt.wheel(400., 200., 120.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert!(rt.find("picker-model").is_none());
        assert!(rt.find("pill").is_some());
        let y = |rt: &Runtime<State>| rt.presented("r:check:t1").unwrap().0[1].round();
        let reading = y(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"more\n\n".repeat(20)});
        conv.view.lock().unwrap().take(&action(7, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(y(rt), reading);
    });
}

#[test]
fn a_question_hides_the_picker_until_it_is_dismissed_and_a_new_picker_starts_fresh() {
    chat("reply", |rt, _, conv| {
        many_models(conv);
        open_model_picker(rt);
        let first = |rt: &Runtime<State>| rt.find("model:openai/0").unwrap().1.round();
        let start = first(rt);
        let (x, y) = rt.find("picker-model").unwrap();
        rt.wheel(x, y, -400.);
        settle(rt);
        let reading = first(rt);
        assert!(reading < start);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        ask_editor(conv, 7, "");
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert!(rt.find("picker-model").is_none());
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        assert_eq!(first(rt), reading);
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        settle(rt);
        open_model_picker(rt);
        assert_eq!(first(rt), start);
    });
}

#[test]
fn a_reconnect_snapshot_can_extend_the_same_history_while_away() {
    chat(&"line\n\n".repeat(60), |rt, _, conv| {
        let y = |rt: &Runtime<State>| rt.find("u:check:t1").unwrap().1.round();
        rt.wheel(400., 400., 360.);
        settle(rt);
        let reading = y(rt);
        // The first long answer may outgrow replay before Pi publishes a saved ID.
        for (seq, lines) in [(21000, 80), (42000, 100)] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            let mut view = conv.view.lock().unwrap();
            view.instance = "run".into();
            if seq == 42000 {
                view.take(&action(21001, json!({"type":"drovx/conversation", "id":"saved", "cwd":"/"}), None), &conv.client_id);
            }
            let mut state = serde_json::to_value(view.chat.as_ref().unwrap()).unwrap();
            state["activeTurn"]["responseParts"][0]["content"] = json!("line\n\n".repeat(lines));
            view.take(&json!({"type":"snapshot","_meta":{"drovx/instance":"run"},
                "snapshots":[{"resource":"ahp-chat:/x", "fromSeq":seq, "state":state}]}), &conv.client_id);
            assert_eq!(view.seq, seq);
            drop(view);
            conv.news.store(true, Ordering::SeqCst);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            assert_eq!(y(rt), reading);
            assert!(rt.find("pill").is_some());
        }

        // The same run may also have moved to another branch while disconnected.
        let mut view = conv.view.lock().unwrap();
        let mut state = serde_json::to_value(view.chat.as_ref().unwrap()).unwrap();
        state["activeTurn"]["message"]["text"] = json!("different question");
        view.take(&json!({"type":"snapshot","_meta":{"drovx/instance":"run"},
            "snapshots":[{"resource":"ahp-chat:/x", "fromSeq":63000, "state":state}]}), &conv.client_id);
        drop(view);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        assert!(y(rt) < reading && rt.find("pill").is_none());
    });
}

#[test]
fn returning_from_settings_restores_at_the_pinned_width() {
    chat(&"long wrapped text ".repeat(70), |rt, _, _| {
        let dir = crate::shards_root().join("pin");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("init.js"), "module.exports={render(){return require('@rune/ui').text('pin')}}").unwrap();
        std::fs::write(dir.join("shard.json"), r#"{"initialPlacement":"sidebar","width":400}"#).unwrap();
        rt.set_viewport((1150., 900.), 1.);
        rt.update(|s, _| {
            s.discover_shards(vec!["pin".into()]);
            s.rex.model.views.insert("session".into(), serde_json::from_value(json!({
                "revision": 2, "windows": [{"window_id":"one","focused_block_id":"check",
                    "layers":[{"kind":"tiled","layout":{"split":{"direction":"horizontal","ratio":0.5,
                        "before":{"block_id":"shell"},"after":{"block_id":"check"}}},
                        "blocks":[{"block_id":"shell"},{"block_id":"check"}]}]}]
            })).unwrap());
        });
        settle(rt);
        let y = |rt: &Runtime<State>| rt.find("u:check:t1").unwrap().1.round();
        let bottom = y(rt);
        let bounds = rt.presented("agent:check").unwrap().0;
        rt.wheel(600., 400., 180.);
        settle(rt);
        let reading = y(rt);
        assert!(reading > bottom);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        rt.frame(0.016);
        assert_eq!(rt.presented("agent:check").unwrap().0, bounds);
        assert_eq!(y(rt), reading);
        settle(rt);
        assert_eq!(y(rt), reading);
    });
}

#[test]
fn switching_hosts_keeps_the_draft_and_transcript_scrolled_independently() {
    chat(&"line\n\n".repeat(50), |rt, _, _| {
        rt.paste("draft\n".repeat(40));
        settle(rt);
        let positions = |rt: &Runtime<State>| {
            (rt.find("u:check:t1").unwrap().1.round(), rt.find("composer:check").unwrap().1.round())
        };
        let bottom = positions(rt);
        rt.wheel(400., 200., 300.);
        settle(rt);
        let (x, y) = rt.find("editor-viewport").unwrap();
        rt.wheel(x, y, 160.);
        settle(rt);
        let reading = positions(rt);
        assert!(reading.0 > bottom.0 && reading.1 > bottom.1);
        rt.update(|s, _| {
            let local = s.rex.switch_to(crate::rex::client::Client::new());
            s.background.insert(String::new(), local);
        });
        settle(rt);
        assert!(rt.find("composer:check").is_none());
        rt.update(|s, _| {
            let local = s.background.remove("").unwrap();
            s.rex.switch_to(local);
        });
        settle(rt);
        assert_eq!(positions(rt), reading);
    });
}

fn marker_y(rt: &Runtime<State>) -> f32 {
    rt.elements().iter().find(|e| e.text.as_deref() == Some("end marker")).unwrap().rect[1]
}

#[test]
fn fitting_temporarily_does_not_lose_the_reader_or_prevent_latest() {
    chat(&("long wrapped text ".repeat(116) + "\n\nend marker"), |rt, _, conv| {
        let resize = |rt: &mut Runtime<State>, width| {
            rt.set_viewport((width, 900.), 1.);
            settle(rt);
        };
        let y = |rt: &Runtime<State>| rt.presented("r:check:t1").unwrap().0[1].round();
        resize(rt, 450.);
        let bottom = y(rt);
        rt.wheel(300., 400., 1000.);
        settle(rt);
        let reading = y(rt);
        assert!(reading > bottom);
        resize(rt, 1300.);
        resize(rt, 450.);
        assert_eq!(y(rt), reading);
        assert!(rt.find("pill").is_some());
        resize(rt, 1300.);
        rt.key(KeyEvent { key: Key::End, mods: Mods { ctrl: true, ..Default::default() } });
        settle(rt);
        resize(rt, 450.);
        assert_eq!(y(rt), bottom);
        rt.wheel(300., 400., 1000.);
        settle(rt);
        resize(rt, 1300.);
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"more\n\n".repeat(10)});
        conv.view.lock().unwrap().take(&action(6, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        assert!(rt.find("pill").is_some(), "growth after a temporary fit must not rearm following");
        rt.key(KeyEvent { key: Key::End, mods: Mods { ctrl: true, ..Default::default() } });
        settle(rt);
        assert!(rt.find("pill").is_none());
    });
}

#[test]
fn a_diagram_is_the_end_of_the_old_reply_even_without_text() {
    let edges = (0..18).map(|i| format!("> A{i} --> A{}\n", i + 1)).collect::<String>();
    chat(&format!("```diff\n-old\n+new\n```\n\n> ```text\n> code\n> ```\n\n> ```Mermaid\n> flowchart TD\n{edges}> ```\n\n"), |rt, _, conv| {
        let y = |rt: &Runtime<State>| rt.presented("r:check:t1").unwrap().0[1].round();
        rt.wheel(400., 400., 240.);
        settle(rt);
        let reading = y(rt);
        assert!(rt.find("pill").is_some());
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((680., 900.), 1.);
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"more\n\n".repeat(51)});
        conv.view.lock().unwrap().take(&action(6, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(y(rt), reading);
    });
}

#[test]
fn resizing_text_reflows_only_the_old_reply() {
    chat(&("long wrapped text ".repeat(680) + "\n\nend marker\n\n"), |rt, _, conv| {
        rt.wheel(400., 400., 240.);
        settle(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.update(|s, tx| crate::change_settings(s, tx, |next| next.font_size = 11.));
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"more\n\n".repeat(51)});
        conv.view.lock().unwrap().take(&action(6, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        let y = marker_y(rt);
        assert!((800.0..1000.0).contains(&y), "old end at {y}");
    });
}

#[test]
fn widening_keeps_new_text_below_the_reader() {
    widen_stream(780., 680, "**end marker**", "", 800.0..950.0);
}

#[test]
fn widening_keeps_a_link_label_above_the_new_output() {
    widen_stream(780., 680, "[end marker](https://example.com/docs/some/long/page/path/on/a/website)", "", 800.0..950.0);
}

#[test]
fn widening_keeps_a_link_split_across_stream_updates() {
    widen_stream(780., 680, "[end marker](https://example.com/do", "cs)", 800.0..950.0);
}

#[test]
fn widening_keeps_a_shortened_answer_that_now_fits_above_new_output() {
    widen_stream(450., 116, "**end marker**", "", 500.0..740.0);
}

fn widen_stream(width: f32, repeats: usize, label: &str, next: &str, expected: std::ops::Range<f32>) {
    chat(&("long wrapped text ".repeat(repeats) + "\n\n" + label), |rt, _, conv| {
        rt.set_viewport((width, 900.), 1.);
        settle(rt);
        rt.wheel(400., 400., 240.);
        settle(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((1300., 900.), 1.);
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":next.to_owned() + "\n\n" + &"new paragraph\n\n".repeat(50)});
        conv.view.lock().unwrap().take(&action(6, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        rt.frame(0.016);
        let y = marker_y(rt);
        assert!(expected.contains(&y), "old end at {y}");
        settle(rt);
        assert_eq!(marker_y(rt), y);
    });
}

#[test]
fn a_first_reply_does_not_move_a_reader_in_the_prompt() {
    chat("hello", |rt, _, conv| {
        let send = |seq, update| {
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        send(6, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        send(7, started("t2", &"prompt line\n".repeat(90)));
        settle(rt);
        rt.wheel(400., 400., 360.);
        settle(rt);
        let y = |rt: &Runtime<State>| rt.presented("u:check:t2").unwrap().0[1].round();
        let reading = y(rt);
        assert!(reading < 0.);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((680., 900.), 1.);
        send(8, json!({"type":"chat/responsePart","turnId":"t2",
            "part":{"kind":"markdown","id":"p2","content":"answer"}}));
        send(9, json!({"type":"chat/delta","turnId":"t2","partId":"p2","content":"more\n\n".repeat(100)}));
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(y(rt), reading);
    });
}

#[test]
fn later_streaming_does_not_change_where_a_finished_turn_reflows() {
    chat(&("long wrapped text ".repeat(680) + "\n\nend marker"), |rt, _, conv| {
        let send = |seq, update| {
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        send(6, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        send(7, started("t2", "second question"));
        send(8, json!({"type":"chat/responsePart","turnId":"t2",
            "part":{"kind":"markdown","id":"p2","content":"line\n\n".repeat(10)}}));
        settle(rt);
        rt.wheel(400., 400., 550.);
        settle(rt);
        let mut positions = vec![];
        for append in [false, true] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((600., 900.), 1.);
            if append {
                send(9, json!({"type":"chat/delta","turnId":"t2","partId":"p2","content":"more\n\n".repeat(2)}));
            }
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            positions.push(marker_y(rt));
            rt.set_viewport((780., 900.), 1.);
            settle(rt);
        }
        assert!((positions[0] - positions[1]).abs() < 2., "{positions:?}");
    });
}

#[test]
fn narrowing_does_not_treat_new_paragraphs_as_wrapping() {
    chat(&"short\n\n".repeat(60), |rt, _, conv| {
        let y = |rt: &Runtime<State>| rt.find("u:check:t1").unwrap().1.round();
        rt.wheel(400., 400., 360.);
        settle(rt);
        let reading = y(rt);
        let more = "more\n\n".repeat(100);
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":more});
        let part = json!({"type":"chat/responsePart","turnId":"t1","part":{"kind":"markdown","id":"p2","content":more}});
        for (seq, update) in [(5, None), (6, Some(delta)), (7, Some(part))] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((680., 900.), 1.);
            if let Some(update) = update {
                conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
                conv.news.store(true, Ordering::SeqCst);
            }
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            assert_eq!(y(rt), reading);
            rt.set_viewport((780., 900.), 1.);
            settle(rt);
        }
    });
}

#[test]
fn a_last_turn_that_now_fits_does_not_resume_following() {
    chat(&"short\n\n".repeat(60), |rt, _, conv| {
        let send = |seq, update| {
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        send(6, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        send(7, started("t2", "second question"));
        send(8, json!({"type":"chat/responsePart","turnId":"t2",
            "part":{"kind":"markdown","id":"p2","content":"long wrapped text ".repeat(116)}}));
        settle(rt);
        rt.wheel(400., 400., 60.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((1300., 900.), 1.);
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        let y = |rt: &Runtime<State>| rt.find("u:check:t2").unwrap().1.round();
        let reading = y(rt);
        assert!(rt.find("pill").is_some());
        send(9, json!({"type":"chat/delta","turnId":"t2","partId":"p2","content":"more\n\n".repeat(10)}));
        settle(rt);
        assert_eq!(y(rt), reading);
    });
}

#[test]
fn widening_the_last_answer_does_not_resume_following() {
    chat(&"long wrapped text ".repeat(680), |rt, _, conv| {
        let append = |seq| {
            let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"more\n\n".repeat(10)});
            conv.view.lock().unwrap().take(&action(seq, delta, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        rt.wheel(400., 400., 240.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((1300., 900.), 1.);
        append(6);
        settle(rt);
        rt.update(|s, _| s.rex.close_settings());
        rt.frame(0.016);
        let y = |rt: &Runtime<State>| rt.find("u:check:t1").unwrap().1.round();
        let reading = y(rt);
        settle(rt);
        assert!(rt.find("pill").is_some());
        append(7);
        settle(rt);
        assert_eq!(y(rt), reading);
    });
}

#[test]
fn widening_a_visible_turn_keeps_it_on_screen() {
    widen_turn(false);
}

#[test]
fn widening_a_turn_while_away_keeps_it_on_screen() {
    widen_turn(true);
}

fn widen_turn(away: bool) {
    chat(&"long wrapped text ".repeat(680), |rt, _, conv| {
        let send = |seq, update| {
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        send(6, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        send(7, started("t2", "second question"));
        send(8, json!({"type":"chat/responsePart","turnId":"t2",
            "part":{"kind":"markdown","id":"p2","content":"line\n\n".repeat(20)}}));
        settle(rt);
        let y = |rt: &Runtime<State>| rt.find("u:check:t2").unwrap().1.round();
        rt.wheel(400., 400., if away { 1800. } else { 1200. });
        settle(rt);
        let before = y(rt);
        assert!(before > 900.);
        if away {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
        }
        rt.set_viewport((1300., 900.), 1.);
        if away {
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
        }
        rt.frame(0.016);
        let reading = y(rt);
        assert!(reading > 500., "second question at {reading}");
        if !away {
            rt.set_viewport((780., 900.), 1.);
            settle(rt);
            assert!((y(rt) - before).abs() < 2.);
            rt.set_viewport((1300., 900.), 1.);
            settle(rt);
        }
        send(9, json!({"type":"chat/delta","turnId":"t2","partId":"p2","content":"more\n\n".repeat(10)}));
        settle(rt);
        assert_eq!(y(rt), reading);
        assert!(rt.find("pill").is_some());
    });
}

fn command(turn: &str, id: &str, output: &str, mut send: impl FnMut(Value)) {
    send(json!({"type":"chat/toolCallStart","turnId":turn,"toolCallId":id,"toolName":"bash","displayName":"bash"}));
    send(json!({"type":"chat/toolCallReady","turnId":turn,"toolCallId":id,"confirmed":"not-needed","invocationMessage":"bash","toolInput":r#"{"command":"seq 80"}"#}));
    send(json!({"type":"chat/toolCallComplete","turnId":turn,"toolCallId":id,"result":{"success":true,"pastTenseMessage":"ran","content":[{"type":"text","text":output}]}}));
}

fn commands(turn: &str, mut send: impl FnMut(Value)) {
    for i in 0..4 {
        command(turn, &format!("cmd{i}"), &"output\n".repeat(80), &mut send);
    }
}

#[test]
fn a_first_answer_does_not_move_the_open_work_log() {
    read_open_log(false);
}

#[test]
fn a_later_tool_call_does_not_move_the_open_work_log() {
    read_open_log(true);
}

fn read_open_log(later_tool: bool) {
    chat("done", |rt, _, conv| {
        let mut seq = 5;
        let mut send = |update| {
            seq += 1;
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        send(json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        send(started("t2", "show me the logs"));
        commands("t2", &mut send);
        if later_tool {
            send(json!({"type":"chat/responsePart","turnId":"t2",
                "part":{"kind":"markdown","id":"intro","content":"I’ll check that."}}));
        }
        settle(rt);
        rt.click("work:t2");
        settle(rt);
        for i in 0..4 {
            rt.click(&format!("step:t2/cmd{i}"));
            settle(rt);
        }
        rt.wheel(235., 400., 120.);
        settle(rt);
        let y = |rt: &Runtime<State>| rt.presented("step:t2/cmd2").unwrap().0[1].round();
        let reading = y(rt);
        assert!((0.0..700.0).contains(&reading), "third command at {reading}");
        for append in [false, true] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((680., 900.), 1.);
            if append {
                if later_tool { command("t2", "next", "done", &mut send); }
                send(json!({"type":"chat/responsePart","turnId":"t2",
                    "part":{"kind":"markdown","id":"p2","content":"answer\n\n".repeat(90)}}));
            }
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            assert_eq!(y(rt), reading);
            rt.set_viewport((780., 900.), 1.);
            settle(rt);
        }
    });
}

#[test]
fn an_empty_streaming_part_marks_the_start_not_the_end_of_new_text() {
    chat(&"line\n\n".repeat(60), |rt, _, conv| {
        let part = json!({"type":"chat/responsePart","turnId":"t1","part":{"kind":"markdown","id":"empty","content":""}});
        conv.view.lock().unwrap().take(&action(6, part, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        settle(rt);
        rt.wheel(400., 400., 360.);
        settle(rt);
        let y = |rt: &Runtime<State>| rt.presented("r:check:t1").unwrap().0[1].round();
        let reading = y(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        rt.set_viewport((680., 900.), 1.);
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"empty","content":"more\n\n".repeat(90)});
        conv.view.lock().unwrap().take(&action(7, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(y(rt), reading);
    });
}

// Element offsets include the outer transcript, which can move independently.
fn tool_offset(rt: &Runtime<State>) -> f32 {
    let nodes = rt.elements();
    let text = nodes.iter().find(|e| e.path.contains("/output/scroll/") && e.text.as_deref().is_some_and(|s| s.starts_with("output"))).unwrap();
    let viewport = nodes.iter().find(|e| e.path.ends_with("/output/scroll")).unwrap();
    text.scrolled[1] - viewport.scrolled[1]
}

#[test]
fn a_tool_call_keeps_the_old_prefix_of_a_growing_answer() {
    move_answer(true, false);
}

#[test]
fn a_tool_call_keeps_the_earlier_part_of_a_multi_part_answer() {
    move_answer(false, false);
}

#[test]
fn a_tool_call_keeps_an_answer_starting_below_the_top_edge() {
    move_answer(false, true);
}

fn move_answer(growing: bool, beginning: bool) {
    chat(&"old paragraph\n\n".repeat(100), |rt, _, conv| {
        if !growing {
            append(conv, 6, json!({"type":"chat/responsePart","turnId":"t1",
                "part":{"kind":"markdown","id":"short","content":"next part"}}));
            settle(rt);
        }
        rt.wheel(400., 400., 360.);
        settle(rt);
        let y = |rt: &Runtime<State>| rt.elements().into_iter()
            .find(|e| e.text.as_deref() == Some("old paragraph") && !e.path.ends_with("/target")).unwrap().rect[1];
        if beginning {
            let top = rt.presented("transcript-frame").unwrap().0[1];
            rt.wheel(400., 400., top + 10. - y(rt));
            settle(rt);
            assert!((y(rt) - top - 10.).abs() < 1.);
        }
        let reading = y(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        if growing {
            append(conv, 6, json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"more\n\n".repeat(100)}));
        }
        let mut seq = 6;
        command("t1", "cmd", "ok", |update| {
            seq += 1;
            append(conv, seq, update);
        });
        append(conv, seq + 1, json!({"type":"chat/responsePart","turnId":"t1",
            "part":{"kind":"markdown","id":"next","content":"new paragraph\n\n".repeat(110)}}));
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        let new_text = rt.elements().into_iter().find(|e| e.text.as_deref() == Some("new paragraph")).unwrap();
        assert!(new_text.rect[1] > 700., "new text at {}", new_text.rect[1]);
        assert!((y(rt) - reading).abs() < 3., "old text at {}, was {reading}", y(rt));
    });
}

#[test]
fn a_hidden_child_does_not_supply_the_parent_answer_or_reopen_closed_steps() {
    chat(&"parent line\n\n".repeat(90), |rt, _, conv| {
        conv.view.lock().unwrap().connected = true;
        append(conv, 6, json!({"type":"drovx/subagent","task":{"id":"run","title":"Inspect","status":"running","model":"sample/fast"},
            "append":[{"role":"assistant","text":"child line\n\n".repeat(80)}]}));
        settle(rt);
        rt.key_with(KeyEvent { key: Key::Command('s'), mods: Mods { alt: true, ..Default::default() } },
            rune::PhysicalKeyCode::KeyS, Some('s'));
        settle(rt);
        assert!(rt.find("back-parent").is_some());
        rt.wheel(400., 400., 360.);
        settle(rt);
        rt.click("back-parent");
        settle(rt);
        let history = conv.describe()["historyRevision"].as_f64();
        assert_eq!(rt.state.agents["check"].shard.scrolls.reading_answer(history), None);
        rt.wheel(400., 400., 360.);
        settle(rt);
        assert_eq!(rt.state.agents["check"].shard.scrolls.reading_answer(history).as_deref(), Some("r:check:t1/answer/p"));
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        append(conv, 7, json!({"type":"chat/toolCallStart","turnId":"t1","toolCallId":"cmd","toolName":"bash","displayName":"bash"}));
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert!(rt.find("prose:r:check:t1:p").is_some());
        rt.update(|_, tx| tx.scroll_key_to("step:t1/p", 40.));
        settle(rt);
        rt.click("step:t1/p");
        settle(rt);
        assert!(rt.find("prose:r:check:t1:p").is_none());
        append(conv, 8, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        settle(rt);
        assert!(rt.find("prose:r:check:t1:p").is_none());
    });
}

#[test]
fn finishing_a_turn_preserves_multiple_open_previews_after_show_all_and_hide() {
    chat("working", |rt, _, conv| {
        let mut seq = 5;
        commands("t1", |update| {
            seq += 1;
            append(conv, seq, update);
        });
        rt.set_viewport((780., 1600.), 1.);
        settle(rt);
        for step in ["step:t1/cmd1", "step:t1/cmd2", "work:t1", "work:t1"] {
            rt.click(step);
            settle(rt);
        }
        let outputs = |rt: &Runtime<State>| rt.elements().iter().filter(|e| e.path.ends_with("/output/scroll")).count();
        assert_eq!(outputs(rt), 2);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        append(conv, seq + 1, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(outputs(rt), 2);
    });
}

#[test]
fn growing_a_tool_result_during_resize_keeps_the_original_lines() {
    live_output(false, false);
}

#[test]
fn completing_a_tool_result_restores_the_matching_preview_lines() {
    live_output(true, false);
}

#[test]
fn rolling_a_live_tool_preview_keeps_the_overlapping_lines() {
    live_output(true, true);
}

fn live_output(tail: bool, rolling: bool) {
    chat("working", |rt, _, conv| {
        rt.set_viewport((if tail { 1300. } else { 780. }, 900.), 1.);
        let lines = |from, to| (from..to).map(|i| format!("output {i:03} {}\n", "x".repeat(if tail { 52 } else { 3 }))).collect::<String>();
        let preview = if tail { lines(58, 121) } else { lines(1, 61) };
        append(conv, 6, json!({"type":"chat/toolCallStart","turnId":"t1","toolCallId":"cmd","toolName":"bash","displayName":"bash"}));
        append(conv, 7, json!({"type":"chat/toolCallReady","turnId":"t1","toolCallId":"cmd","confirmed":"not-needed","invocationMessage":"bash","toolInput":r#"{"command":"test"}"#}));
        append(conv, 8, json!({"type":"chat/toolCallContentChanged","turnId":"t1","toolCallId":"cmd","content":[{"type":"text","text":preview}]}));
        settle(rt);
        rt.click("step:t1/cmd");
        settle(rt);
        let (x, y) = rt.find("output/scroll").unwrap();
        let reading = if rolling { 510. } else { 340. };
        rt.wheel(x, y, -reading);
        settle(rt);
        assert_eq!(tool_offset(rt), reading);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        if rolling {
            append(conv, 9, json!({"type":"chat/toolCallContentChanged","turnId":"t1","toolCallId":"cmd","content":[{"type":"text","text":lines(78, 141)}]}));
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            assert_eq!(tool_offset(rt), 170.);
            return;
        }
        if !tail { rt.set_viewport((680., 900.), 1.); }
        let result = lines(1, if tail { 121 } else { 241 });
        append(conv, 9, json!({"type":"chat/toolCallComplete","turnId":"t1","toolCallId":"cmd","result":{"success":true,
            "pastTenseMessage":"ran","content":[{"type":"text","text":result}]}}));
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        let expected = 340. + if tail { 57. * 17. } else { 0. };
        assert!((tool_offset(rt) - expected).abs() < 2., "offset {}, expected {expected}", tool_offset(rt));
    });
}

#[test]
fn an_open_preview_survives_new_commands() {
    chat("working", |rt, _, conv| {
        let mut seq = 5;
        let mut add = |id| command("t1", id, &"output\n".repeat(80), |update| {
            seq += 1;
            append(conv, seq, update);
        });
        for id in ["a", "b", "c"] { add(id); }
        rt.set_viewport((780., 1300.), 1.);
        settle(rt);
        rt.click("step:t1/a");
        settle(rt);
        let (x, y) = rt.find("output/scroll").unwrap();
        rt.wheel(x, y, -180.);
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        add("d");
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
    });
}

#[test]
fn closing_a_sibling_does_not_close_the_selected_preview() {
    chat("working", |rt, _, conv| {
        let mut seq = 5;
        for id in ["a", "b"] {
            command("t1", id, &"output\n".repeat(80), |update| {
                seq += 1;
                append(conv, seq, update);
            });
        }
        rt.set_viewport((780., 1500.), 1.);
        settle(rt);
        for step in ["step:t1/a", "step:t1/b", "step:t1/a"] {
            rt.click(step);
            settle(rt);
        }
        let (x, y) = rt.find("output/scroll").unwrap();
        rt.wheel(x, y, -180.);
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        append(conv, seq + 1, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
    });
}

#[test]
fn widening_a_wrapped_tool_result_keeps_the_same_fraction() {
    chat("working", |rt, _, conv| {
        let mut seq = 5;
        command("t1", "cmd", &"output long wrapped text long wrapped text long wrapped text\n".repeat(100), |update| {
            seq += 1;
            append(conv, seq, update);
        });
        rt.set_viewport((520., 900.), 1.);
        settle(rt);
        rt.click("step:t1/cmd");
        settle(rt);
        let (x, y) = rt.find("output/scroll").unwrap();
        rt.wheel(x, y, -2000.);
        settle(rt);
        assert_eq!(tool_offset(rt), 2000.);
        for width in [1300., 520.] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((width, 900.), 1.);
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
            assert!(tool_offset(rt) > 0.);
        }
        assert!((tool_offset(rt) - 2000.).abs() < 2., "offset {}", tool_offset(rt));
    });
}

#[test]
fn showing_all_steps_keeps_the_same_tool_result() {
    chat("working", |rt, _, conv| {
        let mut seq = 5;
        commands("t1", |update| {
            seq += 1;
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
        });
        conv.news.store(true, Ordering::SeqCst);
        rt.set_viewport((780., 1300.), 1.);
        settle(rt);
        rt.click("step:t1/cmd3");
        settle(rt);
        let (x, y) = rt.find("output/scroll").unwrap();
        rt.wheel(x, y, -180.);
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
        rt.click("work:t1");
        settle(rt);
        assert!(rt.find("step:t1/cmd0").is_some());
        assert_eq!(tool_offset(rt), 180.);
        rt.click("work:t1");
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
    });
}

#[test]
fn paging_the_work_log_keeps_an_open_tool_result() {
    chat("working", |rt, _, conv| {
        let mut seq = 5;
        for i in 0..9 {
            command("t1", &format!("cmd{i}"), &"output\n".repeat(80), |update| {
                seq += 1;
                conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            });
        }
        conv.news.store(true, Ordering::SeqCst);
        rt.set_viewport((780., 1300.), 1.);
        settle(rt);
        rt.click("work:t1");
        settle(rt);
        rt.click("step:t1/cmd0");
        settle(rt);
        let (x, y) = rt.find("output/scroll").unwrap();
        rt.wheel(x, y, -180.);
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
        rt.click("log:t1:caret-right");
        settle(rt);
        assert!(rt.find("step:t1/cmd0").is_none());
        rt.click("log:t1:caret-left");
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
    });
}

#[test]
fn a_tool_result_keeps_its_offset_while_it_fits_but_not_after_closing() {
    chat("working", |rt, _, conv| {
        let mut seq = 5;
        command("t1", "cmd", &"output long wrapped text ".repeat(60), |update| {
            seq += 1;
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
        });
        conv.news.store(true, Ordering::SeqCst);
        rt.set_viewport((600., 900.), 1.);
        settle(rt);
        rt.click("step:t1/cmd");
        settle(rt);

        let visit = |rt: &mut Runtime<State>, width| {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((width, 900.), 1.);
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
        };
        let (x, y) = rt.find("output/scroll").unwrap();
        rt.wheel(x, y, -180.);
        settle(rt);
        assert_eq!(tool_offset(rt), 180.);
        visit(rt, 1300.);
        assert_eq!(tool_offset(rt), 0.);
        visit(rt, 600.);
        assert_eq!(tool_offset(rt), 180.);
        visit(rt, 1300.);
        for _ in 0..2 {
            rt.click("step:t1/cmd");
            settle(rt);
        }
        visit(rt, 600.);
        assert_eq!(tool_offset(rt), 0.);
    });
}

#[test]
fn a_draft_keeps_its_offset_while_it_temporarily_fits() {
    chat("answer", |rt, _, _| {
        rt.set_viewport((450., 900.), 1.);
        settle(rt);
        rt.paste("long wrapped text ".repeat(54));
        settle(rt);
        let (x, y) = rt.find("editor-viewport").unwrap();
        rt.wheel(x, y, 120.);
        settle(rt);
        let offset = |rt: &Runtime<State>| {
            rt.presented("editor-viewport").unwrap().0[1] - rt.presented("composer:check").unwrap().0[1]
        };
        let reading = offset(rt);
        assert!(reading > 0.);
        for width in [1300., 450.] {
            rt.update(|s, _| s.rex.toggle_settings());
            settle(rt);
            rt.set_viewport((width, 900.), 1.);
            settle(rt);
            rt.update(|s, _| s.rex.close_settings());
            settle(rt);
        }
        assert_eq!(offset(rt), reading);
    });
}

#[test]
fn changing_font_family_reflows_the_old_reply() {
    if !crate::font_installed("DejaVu Serif") || !crate::font_installed("FreeSerif") { return; }
    chat(&("long wrapped text ".repeat(680) + "\n\nend marker\n\n"), |rt, _, conv| {
        let font = |rt: &mut Runtime<State>, name: &str| {
            rt.update(|s, tx| crate::change_settings(s, tx, |next| next.ui_font = name.into()));
            settle(rt);
        };
        font(rt, "DejaVu Serif");
        rt.wheel(400., 400., 240.);
        settle(rt);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        font(rt, "FreeSerif");
        let delta = json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"more\n\n".repeat(51)});
        conv.view.lock().unwrap().take(&action(6, delta, None), &conv.client_id);
        conv.news.store(true, Ordering::SeqCst);
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        let y = marker_y(rt);
        assert!((800.0..1050.0).contains(&y), "old end at {y}");
    });
}

#[test]
fn open_tool_output_keeps_its_scroll_when_the_turn_finishes_while_away() {
    chat("working", |rt, _, conv| {
        let mut seq = 5;
        let mut send = |update| {
            seq += 1;
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        commands("t1", &mut send);
        settle(rt);
        rt.click("work:t1");
        settle(rt);
        rt.click("step:t1/cmd0");
        settle(rt);
        let (x, y) = rt.find("output/scroll").unwrap();
        let before = tool_offset(rt);
        rt.wheel(x, y, -180.);
        settle(rt);
        let reading = tool_offset(rt);
        assert_eq!(reading - before, 180.);
        rt.update(|s, _| s.rex.toggle_settings());
        settle(rt);
        send(json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        rt.update(|s, _| s.rex.close_settings());
        settle(rt);
        assert_eq!(tool_offset(rt), reading);
    });
}

#[test]
fn chat_restores_the_turn_after_reflow_but_not_in_a_different_history() {
    chat(&"long wrapped text ".repeat(240), |rt, _, conv| {
        let mut seq = 5;
        let mut send = |update| {
            seq += 1;
            conv.view.lock().unwrap().take(&action(seq, update, None), &conv.client_id);
            conv.news.store(true, Ordering::SeqCst);
        };
        let answer = json!({"type":"chat/responsePart", "turnId":"t2",
            "part":{"kind":"markdown","id":"p2","content":"second answer\n\n".repeat(45)}});
        send(json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
        send(started("t2", "second question"));
        send(answer.clone());
        settle(rt);
        let y = |rt: &Runtime<State>| rt.find("u:check:t2").unwrap().1.round();
        rt.wheel(400., 400., 380.);
        settle(rt);
        let reading = y(rt);
        assert!(reading < 0. && rt.find("pill").is_some());
        rt.update(|s, _| s.rex.model.selected = None);
        settle(rt);
        rt.set_viewport((1150., 900.), 1.);
        settle(rt);
        rt.update(|s, _| s.rex.model.selected = Some("session".into()));
        settle(rt);
        assert_eq!(y(rt), reading);

        send(json!({"type":"drovx/conversationChanged","reason":"resume"}));
        send(started("t2", "another conversation"));
        send(answer);
        settle(rt);
        assert!(y(rt) < reading && rt.find("pill").is_none());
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

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..12 { rt.frame(0.05); }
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
