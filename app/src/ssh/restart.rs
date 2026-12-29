//! One reviewed restart rule per SSH machine. The SSH session owns the offer; its chats
//! share a preview and can only answer the particular offer they displayed.
use super::{Request, Sender};
use crate::install::{self, Machine};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Setup {
    requests: Sender<Request>,
    preview: Mutex<Value>,
}

impl Setup {
    pub(super) fn new(requests: Sender<Request>) -> Self {
        Self {
            requests,
            preview: Mutex::new(Value::Null),
        }
    }

    pub fn describe(&self) -> Value {
        self.preview.lock().unwrap().clone()
    }

    pub fn update(&self, preview: Value) {
        *self.preview.lock().unwrap() = preview;
        crate::agent::touch_all();
    }

    pub fn answer(&self, id: &str, yes: bool) -> Result<(), String> {
        let mut preview = self.preview.lock().unwrap();
        if preview["trust"]["id"] != id || preview["trust"]["busy"] == true {
            return Ok(());
        }
        self.requests
            .send(Request::Restart(id.into(), yes))
            .map_err(|_| "SSH is not running.")?;
        preview["trust"]["busy"] = true.into();
        Ok(())
    }
}

pub(super) struct Restart<'a> {
    machine: &'a dyn Machine,
    address: String,
    socket: &'a str,
    declined: std::path::PathBuf,
    pending: Option<(String, install::Offer)>,
}

impl<'a> Restart<'a> {
    pub fn new(machine: &'a dyn Machine, address: String, socket: &'a str) -> Self {
        let declined = crate::state_dir().join(format!("rex-trust-declined-{address}"));
        Self {
            machine,
            address,
            socket,
            declined,
            pending: None,
        }
    }

    pub fn check(&mut self, host: &str) -> Value {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let result = install::trust(self.machine, host);
        let next = result
            .as_ref()
            .ok()
            .and_then(|t| install::offer(t, host, &self.declined));
        if self.pending.as_ref().map(|(_, o)| o) != next.as_ref() {
            self.pending =
                next.map(|offer| (NEXT.fetch_add(1, Ordering::Relaxed).to_string(), offer));
        }
        self.preview(result.err())
    }

    fn preview(&self, problem: Option<String>) -> Value {
        let address = &self.address;
        let trust = self.pending.as_ref().map(|(id, o)| {
            json!({
                "id": id, "machine": address, "file": o.file, "line": o.line, "busy": false
            })
        });
        json!({ "trust": trust, "problem": problem.map(|e| format!("Rex restart on {address}: {e}")) })
    }

    pub fn answer(&mut self, id: &str, yes: bool) -> Option<Value> {
        let (_, o) = self.pending.as_ref().filter(|(current, _)| current == id)?;
        let result = if yes {
            if let Err(e) = install::add_trust(self.machine, &o.file, &o.host) {
                // The effective file may have changed since review.
                self.check(&o.host.clone());
                return Some(self.preview(Some(e)));
            }
            install::reload(self.machine, Some(self.socket))
        } else {
            install::decline(&o.host, &self.declined)
        };
        if result.is_ok() {
            self.pending = None;
        }
        Some(self.preview(result.err()))
    }
}

#[test]
fn remote_restart_offer_follows_the_installed_host_and_the_reviewed_file() {
    use super::{Host, Tunnel, Update, fake_remote};
    use crate::agent::Conversation;
    use std::{fs, path::PathBuf, sync::Arc, time::Duration};

    let Some(home) = std::env::var_os("DROVX_TEST_FAKE_REMOTE") else {
        return fake_remote();
    };
    let home = PathBuf::from(home);
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let carried = home.join("carried");
    install::tests::write_program(&carried, "#!/bin/sh\necho 'drovx-agent-host fixture'\n");
    install::tests::write_program(
        &bin.join("rex"),
        r#"#!/bin/sh
        case "$*" in
            'config check --json') cat "$HOME/check.json" ;;
            'config reload --server unix:///run/fixture rex.sock')
                echo reload >> "$HOME/reloads"
                if [ -f "$HOME/fail" ]; then echo 'reload failed' >&2; exit 1; fi ;;
            *) exit 2 ;;
        esac"#,
    );
    let file = home.join("custom's config/init.lua");
    let host = home.join(".local/share/drovx/drovx-agent-host");
    let check = |path: &std::path::Path, rules: Value| {
        fs::write(
            home.join("check.json"),
            json!({"path":path, "resume_rules":rules}).to_string(),
        )
        .unwrap();
    };
    check(&file, json!([]));
    let next = |t: &Tunnel| t.updates.recv_timeout(Duration::from_secs(5)).unwrap();
    let open = |port: &str| {
        let h = Host {
            target: "user@lab".into(),
            port: port.into(),
            nickname: String::new(),
            socket: "/run/fixture rex.sock".into(),
            startup: false,
        };
        let t = Tunnel::open(h, Arc::new(|| {})).unwrap();
        assert!(matches!(next(&t), Update::Status(s, _) if s.is_empty()));
        t
    };
    let update = |t: &Tunnel| {
        let Update::Restart(preview) = next(t) else {
            panic!("expected restart setup")
        };
        t.setup.update(preview);
        t.setup.describe()
    };
    let install = |t: &Tunnel| {
        t.requests.send(Request::Install(carried.clone())).unwrap();
        let Update::Installed(result) = next(t) else {
            panic!("expected installation")
        };
        assert!(std::path::Path::new(&result.unwrap()).is_file());
        update(t)
    };
    let first = open("2200");
    assert!(first.setup.describe().is_null());
    let offer = install(&first);
    let chat = Conversation::connect(
        "ssh:user@lab:2200:block:a",
        home.join("unused"),
        Some(Arc::downgrade(&first.setup)),
        || {},
    );
    let trust = &chat.describe()["setup"]["trust"];
    assert_eq!(trust, &offer["trust"]);
    assert_eq!(trust["machine"], "user@lab:2200");
    assert_eq!(trust["file"], file.to_str().unwrap());
    assert_eq!(trust["line"], install::trust_line(host.to_str().unwrap()));
    let id = trust["id"].as_str().unwrap();
    chat.trust_rule(id, false).unwrap();
    assert_eq!(chat.describe()["setup"]["trust"]["busy"], true);
    chat.trust_rule(id, true).unwrap(); // Another click cannot override a refusal.
    assert!(update(&first)["trust"].is_null());
    chat.close();
    drop(first);
    let again = open("2200");
    assert!(
        install(&again)["trust"].is_null(),
        "remembered across connections"
    );
    fs::write(home.join("relocated"), "").unwrap();
    let moved = install(&again);
    assert!(
        moved["trust"]["line"]
            .as_str()
            .unwrap()
            .contains("/other data/drovx/drovx-agent-host")
    );
    again
        .setup
        .answer(moved["trust"]["id"].as_str().unwrap(), false)
        .unwrap();
    assert!(update(&again)["trust"].is_null());
    fs::remove_file(home.join("relocated")).unwrap();
    assert!(
        install(&again)["trust"].is_null(),
        "still declined at the original path"
    );
    let second = open("2201");
    let offer = install(&second);
    assert_eq!(offer["trust"]["machine"], "user@lab:2201");
    second.setup.answer(id, true).unwrap();
    assert_eq!(second.setup.describe(), offer, "stale answer ignored");
    let changed = home.join("other/init.lua");
    check(&changed, json!([]));
    second
        .setup
        .answer(offer["trust"]["id"].as_str().unwrap(), true)
        .unwrap();
    let refreshed = update(&second);
    assert_eq!(refreshed["trust"]["file"], changed.to_str().unwrap());
    assert!(!file.exists() && !changed.exists() && !home.join("reloads").exists());
    fs::create_dir_all(changed.parent().unwrap()).unwrap();
    fs::write(&changed, "-- keep this").unwrap();
    fs::write(home.join("fail"), "").unwrap();
    let id = refreshed["trust"]["id"].as_str().unwrap();
    second.setup.answer(id, true).unwrap();
    let failed = update(&second);
    assert!(
        failed["problem"]
            .as_str()
            .unwrap()
            .contains("reload failed")
    );
    let written = fs::read_to_string(&changed).unwrap();
    assert!(written.starts_with("-- keep this\n"));
    assert_eq!(written.lines().last(), trust["line"].as_str());
    check(
        &changed,
        json!([{"rule":{"command":[host,"--session",{"match":"uuid"}]}}]),
    );
    fs::remove_file(home.join("fail")).unwrap();
    second.setup.answer(id, true).unwrap();
    assert!(update(&second)["trust"].is_null());
    assert!(install(&second)["trust"].is_null(), "already effective");
    assert_eq!(fs::read_to_string(&changed).unwrap(), written);
    assert_eq!(
        fs::read_to_string(home.join("reloads")).unwrap(),
        "reload\nreload\n"
    );
    assert!(!file.exists());
}
