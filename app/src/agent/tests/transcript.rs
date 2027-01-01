//! The real chat and Rex pane layout, with recorded host traffic and no server.
use super::*;
use super::clipboard::{chat, settle};
use crate::State;
use rune::Runtime;

fn another(s: &mut State, id: &str, turns: u64) {
    let conversation = Conversation::recorded(id, &snapshot().to_string()).unwrap();
    {
        let mut v = conversation.view.lock().unwrap();
        for i in 1..=turns {
            let turn = format!("t{i}");
            act(&mut v, 3 * i + 1, started(&turn, "Tell me about this file"));
            act(&mut v, 3 * i + 2, json!({"type":"chat/responsePart", "turnId":turn,
                "part":{"kind":"markdown","id":"p","content":"An answer with **some Markdown**.\n\nAnd a second paragraph."}}));
            act(&mut v, 3 * i + 3, json!({"type":"chat/turnComplete","turnId":turn,"duration":5}));
        }
    }
    let dir = crate::shard::dir(&s.root, "chat");
    let shard = crate::shard::Shard::open_for("chat", Some(id), &dir, &s.log_dir, &s.looks, &s.settings, s.dark, &s.kit);
    s.agents.insert(id.into(), crate::AgentPane { target: String::new(), block: id.into(), conversation, shard });
    s.rex.model.views.insert(id.into(), serde_json::from_value(json!({
        "revision":1, "windows":[{"window_id":id,"focused_block_id":id,
            "layers":[{"kind":"tiled","layout":{"block_id":id},"blocks":[{"block_id":id}]}]}]
    })).unwrap());
    s.rex.model.selected = Some(id.into());
}

fn show(rt: &mut Runtime<State>, session: &str) {
    rt.update(|s, _| s.rex.model.selected = Some(session.into()));
    rt.frame(0.016); // Inspect the first frame, not just the eventual position.
}

fn viewport(id: &str) -> String {
    format!("transcript:{id}")
}

fn top(rt: &Runtime<State>, id: &str) -> f32 {
    rt.presented(&format!("r:{id}:t1")).or_else(|| rt.presented(&format!("r:{id}:past-0"))).unwrap().0[1]
}

fn read(rt: &mut Runtime<State>, id: &str, distance: f32) -> f32 {
    let key = viewport(id);
    let (x, y) = rt.find(&key).unwrap();
    let end = top(rt, id);
    rt.wheel(x, y, distance);
    settle(rt);
    let at = top(rt, id);
    assert!(at > end + 100.);
    assert!(rt.find("pill").is_some());
    at
}

fn receive(c: &Conversation, msg: Value) {
    c.view.lock().unwrap().take(&msg, &c.client_id);
    c.news.store(true, Ordering::SeqCst);
}

fn append(c: &Conversation, seq: u64) {
    receive(c, action(seq, json!({"type":"chat/delta","turnId":"t1","partId":"p","content":"\n\nMore output.".repeat(24)}), None));
}

fn answer() -> String { "A line of the answer.\n\n".repeat(100) }

#[test]
fn the_shard_only_fetches_new_turns_until_history_changes() {
    let mut v = View::default();
    v.take(&snapshot(), "me");
    act(&mut v, 4, started("t1", "old"));
    act(&mut v, 5, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}));
    let initial = v.describe("check");
    let revision = initial["turnsRevision"].as_u64().unwrap();
    assert_eq!(initial["finished"], 1);
    act(&mut v, 6, started("t2", "new"));
    let delta = v.describe_since("check", revision, 1);
    assert_eq!(delta["turnsStart"], 1);
    assert_eq!(delta["turns"].as_array().unwrap().len(), 1);
    assert_eq!(delta["turns"][0]["user"], "new");
    assert_eq!(delta["finished"], 1);

    let mut replacement = snapshot();
    replacement["result"]["snapshot"]["state"] = json!(v.chat);
    replacement["result"]["snapshot"]["state"]["turns"][0]["message"]["text"] = json!("replacement");
    v.take(&replacement, "me");
    let full = v.describe_since("check", revision, 1);
    assert_eq!(full["turnsStart"], 0);
    assert_eq!(full["turns"][0]["user"], "replacement");
}

// The first row may not be mounted. Find the turn crossing the viewport's top edge.
fn reading(rt: &Runtime<State>, id: &str, turns: usize) -> (String, f32) {
    let top = rt.presented(&viewport(id)).unwrap().0[1];
    (1..=turns).find_map(|i| {
        let row = format!("t{i}");
        let [_, y, _, h] = rt.presented(&row)?.0;
        (y + h > top).then_some((row, y))
    }).unwrap()
}

#[test]
fn scrolling_and_streaming_only_mount_nearby_turns() {
    chat("first", |rt, _, _| {
        rt.update(|s, _| another(s, "long", 73));
        settle(rt);
        let c = get("long").unwrap();
        let key = viewport("long");
        assert_eq!(rt.scroll_pinned(&key), Some(true));
        assert!(rt.presented("r:long:t73").is_some());
        assert!(rt.presented("r:long:t1").is_none());
        let (x, y) = rt.find(&key).unwrap();
        for _ in 0..60 {
            rt.wheel(x, y, 60.);
            rt.frame(0.016);
        }
        settle(rt);
        let (row, before) = reading(rt, "long", 73);
        assert!(rt.find("pill").is_some());
        show(rt, "session");
        settle(rt);
        show(rt, "long");
        assert!((rt.presented(&row).unwrap().0[1] - before).abs() < 2.);
        receive(&c, action(223, started("next", "More?"), None));
        receive(&c, action(224, json!({"type":"chat/responsePart","turnId":"next","part":{"kind":"markdown","id":"p","content":answer()}}), None));
        settle(rt);
        assert!((rt.presented(&row).unwrap().0[1] - before).abs() < 2.);
        for _ in 0..60 {
            rt.wheel(x, y, -60.);
            rt.frame(0.016);
        }
        assert!(rt.presented(&row).is_none());
        // Jump to the prompt even when the bottom of its long answer is offscreen.
        rt.key(rune::KeyEvent { key: rune::Key::Up, mods: rune::Mods { alt: true, ..Default::default() } });
        settle(rt);
        assert!(rt.find("u:long:next").is_some());
        rt.click("pill");
        settle(rt);
        assert_eq!(rt.scroll_pinned(&key), Some(true));
        assert!(rt.presented("r:long:next").is_some());
    });
}

#[test]
fn independent_readers_return_before_paint_with_and_without_appends() {
    chat(&answer(), |rt, _, c| {
        let one = read(rt, "check", 470.);
        rt.window_focus(false);
        settle(rt);
        rt.window_focus(true);
        settle(rt);
        assert_eq!(top(rt, "check"), one);
        rt.update(|s, _| another(s, "two", 12));
        settle(rt);
        assert!(rt.find(&viewport("check")).is_none());
        let two = read(rt, "two", 730.);
        show(rt, "session");
        assert_eq!(top(rt, "check"), one);
        settle(rt);
        show(rt, "two");
        assert_eq!(top(rt, "two"), two);
        append(c, 6);
        rt.update(|s, _| crate::restyle_all(s));
        settle(rt);
        show(rt, "session");
        assert_eq!(top(rt, "check"), one, "streaming");
        settle(rt);
        assert_eq!(top(rt, "check"), one);
        show(rt, "two");
        receive(c, action(7, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}), None));
        receive(c, action(8, started("t2", "Another question"), None));
        settle(rt);
        show(rt, "session");
        assert_eq!(top(rt, "check"), one, "a new turn");
    });
}

#[test]
fn follows_output_including_after_latest_and_ctrl_end() {
    chat(&answer(), |rt, _, c| {
        for seq in 6..=8 {
            if seq != 6 {
                read(rt, "check", 570.);
                if seq == 7 {
                    rt.click("pill");
                } else {
                    rt.click("composer:check");
                    rt.key(rune::KeyEvent { key: rune::Key::End, mods: rune::Mods { ctrl: true, ..Default::default() } });
                }
                if seq == 7 {
                    settle(rt);
                    assert_eq!(rt.scroll_pinned(&viewport("check")), Some(true));
                } else {
                    rt.frame(0.016); // Navigate even if the glide is still running.
                }
            }
            let before = top(rt, "check");
            show(rt, "away");
            settle(rt);
            append(c, seq);
            show(rt, "session");
            assert_eq!(rt.scroll_pinned(&viewport("check")), Some(true), "seq {seq}");
            assert!(top(rt, "check") < before);
            settle(rt);
            assert!(rt.find("pill").is_none());
        }
    });
}

#[test]
fn a_message_jump_supersedes_latest() {
    chat(&answer(), |rt, _, _| {
        read(rt, "check", 1800.);
        let key = |rt: &mut Runtime<State>, key, mods| {
            rt.key(rune::KeyEvent { key, mods });
            rt.frame(0.016);
        };
        key(rt, rune::Key::End, rune::Mods { ctrl: true, ..Default::default() });
        key(rt, rune::Key::Up, rune::Mods { alt: true, ..Default::default() });
        settle(rt);
        let before = top(rt, "check");
        assert!(before > 0.);
        show(rt, "away");
        settle(rt);
        show(rt, "session");
        assert_eq!(top(rt, "check"), before);
    });
}

#[test]
fn widening_a_split_keeps_the_shortened_turn_on_screen() {
    chat(&"Words that wrap across the reading column. ".repeat(100), |rt, _, c| {
        receive(c, action(6, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}), None));
        receive(c, action(7, started("t2", "later"), None));
        receive(c, action(8, json!({"type":"chat/responsePart","turnId":"t2","part":{"kind":"markdown","id":"p","content":answer()}}), None));
        rt.set_viewport((360., 900.), 1.);
        settle(rt);
        let height = rt.presented("t1").unwrap().0[3];
        rt.update(|_, tx| tx.scroll_to_instant("transcript:check", 0., height - 100.));
        settle(rt);
        show(rt, "away");
        // On return the saved turn is outside the list's initial window.
        receive(c, action(9, json!({"type":"chat/turnComplete","turnId":"t2","duration":5}), None));
        for i in 3..=73 {
            let id = format!("t{i}");
            receive(c, action(2 * i + 4, started(&id, "later"), None));
            receive(c, action(2 * i + 5, json!({"type":"chat/turnComplete","turnId":id,"duration":5}), None));
        }
        rt.set_viewport((850., 900.), 1.);
        settle(rt);
        show(rt, "session");
        let [_, y, _, h] = rt.presented("t1").unwrap().0;
        assert!(h < height - 100. && y + h > rt.presented("transcript:check").unwrap().0[1]);
    });
}

#[test]
fn switching_tabs_reanchors_after_wrap_and_releases_a_closed_chat() {
    chat("first", |rt, _, _| {
        rt.update(|s, _| {
            another(s, "other", 16);
            let other = s.rex.model.views.remove("other").unwrap();
            let session = s.rex.model.views.get_mut("session").unwrap();
            session.windows.extend(other.windows);
            session.active_window_id = Some("other".into());
            s.rex.model.selected = Some("session".into());
        });
        settle(rt);
        let (x, y) = rt.find(&viewport("other")).unwrap();
        rt.wheel(x, y, 920.);
        settle(rt);
        assert!(rt.find("pill").is_some());
        let (row, before) = reading(rt, "other", 16);
        let switch = |rt: &mut Runtime<State>, tab: &str| {
            rt.update(|s, _| s.rex.model.views.get_mut("session").unwrap().active_window_id = Some(tab.into()));
            rt.frame(0.016);
        };
        switch(rt, "one");
        settle(rt);
        assert!(rt.find(&viewport("other")).is_none());
        rt.set_viewport((410., 900.), 1.);
        settle(rt);
        switch(rt, "other");
        assert!((rt.presented(&row).unwrap().0[1] - before).abs() < 2.);
        switch(rt, "one");
        rt.state.agents.remove("other").unwrap().conversation.close();
        settle(rt);
        rt.update(|s, _| another(s, "other", 16));
        settle(rt);
        assert_eq!(rt.scroll_pinned(&viewport("other")), Some(true));
    });
}

#[test]
fn metadata_and_branch_identity_do_not_depend_on_seeing_paired_actions() {
    let mut v = View::default();
    let mut initial = snapshot();
    initial["result"]["snapshot"]["state"]["_meta"]["drovx/conversation"] = json!({"id":"a","cwd":"/project"});
    v.take(&initial, "me");
    act(&mut v, 4, started("live", "new prompt"));
    initial["result"]["snapshot"]["state"] = json!(v.chat);
    // A late subscriber has only the old resumable ID during the first answer.
    let mut late = View::default();
    late.take(&initial, "me");
    let place = late.transcript;
    act(&mut late, 5, json!({"type":"drovx/conversation","id":"b","cwd":"/project"}));
    assert_eq!(late.transcript, place);

    let change = |reason| json!({"type":"drovx/conversationChanged","reason":reason});
    act(&mut v, 5, change("new"));
    act(&mut v, 6, change("resume")); // Same saved ID: the host needn't publish it again.
    act(&mut v, 7, started("past-0", "shared"));
    let a = v.transcript;
    act(&mut v, 8, change("restart"));
    assert_eq!(v.transcript, a);

    act(&mut v, 9, change("fork"));
    act(&mut v, 10, started("past-0", "shared"));
    act(&mut v, 11, json!({"type":"chat/turnComplete","turnId":"past-0","duration":5}));
    act(&mut v, 12, started("past-2", "fork"));
    let fork = v.transcript;
    let mut parent = snapshot();
    parent["result"]["snapshot"]["state"] = json!(v.chat);
    parent["result"]["snapshot"]["state"]["activeTurn"]["message"]["text"] = json!("parent");
    v.take(&parent, "me");
    assert_ne!(v.transcript, fork);
}

#[test]
fn a_missed_first_append_preserves_only_the_same_fork() {
    chat(&answer(), |rt, _, c| {
        receive(c, action(6, json!({"type":"drovx/conversation","id":"parent","cwd":"/project"}), None));
        receive(c, action(7, json!({"type":"drovx/conversationChanged","reason":"fork"}), None));
        receive(c, action(8, started("past-0", "shared"), None));
        receive(c, action(9, json!({"type":"chat/responsePart","turnId":"past-0","part":{"kind":"markdown","id":"p","content":answer()}}), None));
        receive(c, action(10, json!({"type":"chat/turnComplete","turnId":"past-0","duration":5}), None));
        settle(rt);
        let place = read(rt, "check", 470.);
        show(rt, "away");
        let mut host = View { chat: c.view.lock().unwrap().chat.clone(), chat_uri: "ahp-chat:/x".into(), ..Default::default() };
        act(&mut host, 11, started("live", "first prompt"));
        let mut snap = snapshot()["result"]["snapshot"].clone();
        snap["state"] = json!(host.chat);
        snap["fromSeq"] = json!(20);
        snap["state"]["_meta"]["drovx/history"] = json!({"generation":7,"unbound":true});
        let reconnect = |snap: &Value| receive(c, json!({"result":{"type":"snapshot","snapshots":[snap]}}));
        reconnect(&snap);
        show(rt, "session");
        assert_eq!(top(rt, "check"), place, "appending to this fork keeps its place");
        show(rt, "away");
        // Even the live turn can look identical. Only the switch sequence differs.
        snap["state"]["_meta"]["drovx/history"]["generation"] = json!(21);
        snap["fromSeq"] = json!(30);
        reconnect(&snap);
        show(rt, "session");
        assert_eq!(rt.scroll_pinned(&viewport("check")), Some(true));
        let mut v = c.view.lock().unwrap();
        let fork = v.transcript;
        act(&mut v, 31, json!({"type":"drovx/conversationChanged","reason":"restart"}));
        assert_ne!(v.transcript, fork, "a snapshot still naming the parent is not a save");
    });
}

#[test]
fn an_unsaved_history_can_be_saved_offline_or_restart_on_its_parent() {
    for reason in ["new", "fork"] {
        let mut v = View::default();
        v.take(&snapshot(), "me");
        act(&mut v, 4, json!({"type":"drovx/conversation","id":"parent","cwd":"/project"}));
        let change = |v: &mut View| {
            act(v, 5, json!({"type":"drovx/conversationChanged","reason":reason}));
            if reason == "fork" {
                act(v, 6, started("past-0", "shared"));
                act(v, 7, json!({"type":"chat/turnComplete","turnId":"past-0","duration":5}));
            }
        };
        change(&mut v);
        let unsaved = v.transcript;
        if reason == "fork" {
            let mut legacy = snapshot();
            legacy["result"]["snapshot"]["state"] = json!(v.chat);
            v.take(&legacy, "me");
            assert_ne!(v.transcript, unsaved, "a legacy snapshot with just past-0 could be a different fork");
            change(&mut v);
        }
        let unsaved = v.transcript;
        act(&mut v, 8, json!({"type":"drovx/conversationChanged","reason":"restart"}));
        assert_ne!(v.transcript, unsaved, "restart reloads the parent");

        change(&mut v);
        act(&mut v, 9, started("live", "new prompt"));
        let reading = v.transcript;
        let mut host = View { chat: v.chat.clone(), chat_uri: v.chat_uri.clone(), ..Default::default() };
        act(&mut host, 10, json!({"type":"chat/turnComplete","turnId":"live","duration":5}));
        let mut saved = snapshot()["result"]["snapshot"].clone();
        saved["state"] = json!(host.chat);
        // The first save was outside the replay buffer; only a snapshot arrives.
        saved["state"]["_meta"]["drovx/conversation"]["id"] = json!("child");
        v.take(&json!({"result":{"type":"snapshot","snapshots":[saved]}}), "me");
        assert_eq!(v.transcript, reading, "same live turn after first save");
        act(&mut v, 10, json!({"type":"drovx/conversationChanged","reason":"restart"}));
        assert_eq!(v.transcript, reading, "restart reloads the now saved child");

        // With host metadata the missed save need not share any live turns.
        change(&mut v);
        let reading = v.transcript;
        saved["state"]["_meta"]["drovx/conversation"]["id"] = json!("next-child");
        saved["state"]["_meta"]["drovx/history"] = json!({"generation":5,"unbound":false});
        v.take(&json!({"result":{"type":"snapshot","snapshots":[saved]}}), "me");
        assert_eq!(v.transcript, reading);
        act(&mut v, 12, json!({"type":"drovx/conversationChanged","reason":"restart"}));
        assert_eq!(v.transcript, reading);
    }
}

#[test]
fn reconnect_preserves_the_saved_history_but_replacements_start_at_the_end() {
    chat(&answer(), |rt, _, c| {
        receive(c, action(6, json!({"type":"drovx/conversation","id":"a","cwd":"/project"}), None));
        settle(rt);
        let one = read(rt, "check", 470.);
        let mut snap = snapshot()["result"]["snapshot"].clone();
        snap["state"] = json!(c.view.lock().unwrap().chat);
        let reconnect = |snap: &Value, run: &str| receive(c, json!({"result":{"type":"snapshot","snapshots":[snap],"_meta":{"drovx/instance":run}}}));
        show(rt, "away");
        reconnect(&snap, "run1");
        show(rt, "session");
        assert_eq!(top(rt, "check"), one);
        show(rt, "away");
        snap["state"]["_meta"]["drovx/history"] = json!({"generation":0,"unbound":false});
        let mut loading = snap.clone();
        loading["state"].as_object_mut().unwrap().remove("activeTurn");
        reconnect(&loading, "run2");
        show(rt, "session");
        settle(rt);
        assert!(rt.find(&viewport("check")).is_none());
        // A restarted host emits get_messages as actions, not one atomic snapshot.
        receive(c, action(7, started("past-0", "hi"), None));
        settle(rt);
        receive(c, action(8, json!({"type":"chat/responsePart","turnId":"past-0","part":{"kind":"markdown","id":"p","content":answer()}}), None));
        rt.frame(0.016);
        assert_eq!(rt.presented("r:check:past-0").unwrap().0[1], one);
        settle(rt);
        assert_eq!(rt.presented("r:check:past-0").unwrap().0[1], one);
        // On the next restart the key is reused. A tall prompt alone can scroll
        // but the saved inset is in the answer, which has not arrived yet.
        let prompt = "a line\n".repeat(65);
        snap["state"]["activeTurn"]["id"] = json!("past-0");
        snap["state"]["activeTurn"]["message"]["text"] = json!(prompt);
        reconnect(&snap, "run2");
        settle(rt);
        let inside = read(rt, "check", 470.);
        reconnect(&loading, "run3");
        settle(rt);
        receive(c, action(7, started("past-0", &prompt), None));
        settle(rt);
        receive(c, action(8, json!({"type":"chat/responsePart","turnId":"past-0","part":{"kind":"markdown","id":"p","content":answer()}}), None));
        rt.frame(0.016);
        assert_eq!(top(rt, "check"), inside);
        show(rt, "away");
        // The saved session failed to load. A retry opened a fresh chat on the same host.
        snap["state"]["_meta"]["drovx/history"]["generation"] = json!(12);
        snap["state"]["_meta"]["drovx/conversation"]["id"] = json!("fresh");
        reconnect(&snap, "run3");
        show(rt, "session");
        assert_eq!(rt.scroll_pinned(&viewport("check")), Some(true));
        settle(rt);
        read(rt, "check", 470.);
        show(rt, "away");
        // A legacy host outside the replay buffer sends a branch replacement only as a snapshot.
        snap["state"]["_meta"].as_object_mut().unwrap().remove("drovx/history");
        snap["state"]["activeTurn"]["message"]["text"] = json!("different branch");
        reconnect(&snap, "run3");
        show(rt, "session");
        assert_eq!(rt.scroll_pinned("transcript:check"), Some(true));
        settle(rt);
        read(rt, "check", 470.);
        show(rt, "away");
        snap["state"]["_meta"]["drovx/conversation"]["id"] = json!("b");
        reconnect(&snap, "run3");
        show(rt, "session");
        assert_eq!(rt.scroll_pinned(&viewport("check")), Some(true));
        settle(rt);
        read(rt, "check", 470.);
        // The change and the new history can arrive in a single frame, reusing turn IDs.
        receive(c, action(7, json!({"type":"drovx/conversationChanged","reason":"new"}), None));
        receive(c, action(8, started("t1", "new prompt"), None));
        receive(c, action(9, json!({"type":"chat/responsePart","turnId":"t1","part":{"kind":"markdown","id":"p","content":answer()}}), None));
        rt.frame(0.016);
        assert_eq!(rt.scroll_pinned(&viewport("check")), Some(true));
        settle(rt);
        assert!(rt.find("pill").is_none());
        let first = read(rt, "check", 470.);
        show(rt, "away");
        receive(c, action(10, json!({"type":"chat/turnComplete","turnId":"t1","duration":5}), None));
        receive(c, action(11, json!({"type":"drovx/conversation","id":"c","cwd":"/project"}), None));
        show(rt, "session");
        assert_eq!(top(rt, "check"), first, "the first save is not another replacement");
    });
}
