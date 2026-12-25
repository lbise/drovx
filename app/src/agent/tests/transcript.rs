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
        read(rt, "other", 920.);
        let y = |rt: &Runtime<State>, i| rt.presented(&format!("t{i}")).unwrap().0[1];
        let at = (1..=16).rev().find(|i| y(rt, *i) <= rt.presented(&viewport("other")).unwrap().0[1]).unwrap();
        let before = y(rt, at);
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
        assert!((y(rt, at) - before).abs() < 2.);
        switch(rt, "one");
        rt.state.agents.remove("other").unwrap().conversation.close();
        settle(rt);
        rt.update(|s, _| another(s, "other", 16));
        settle(rt);
        assert_eq!(rt.scroll_pinned(&viewport("other")), Some(true));
    });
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
        show(rt, "away");
        // A client outside the replay buffer gets a branch replacement only as a snapshot.
        snap["state"]["activeTurn"]["id"] = json!("past-0");
        snap["state"]["activeTurn"]["message"]["text"] = json!("different branch");
        reconnect(&snap, "run2");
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
