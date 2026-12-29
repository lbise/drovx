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

struct Pending {
    id: String,
    offer: install::Offer,
    reload_error: Option<String>,
}

impl Pending {
    fn new(offer: install::Offer, reload_error: Option<String>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed).to_string(),
            offer,
            reload_error,
        }
    }
}

pub(super) struct Restart<'a> {
    machine: &'a dyn Machine,
    address: String,
    socket: &'a str,
    declined: std::path::PathBuf,
    pending: Option<Pending>,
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
        let trust = match install::trust(self.machine, host) {
            Ok(trust) => trust,
            Err(e) => {
                self.pending = self
                    .pending
                    .take()
                    .filter(|p| p.offer.host == host && p.reload_error.is_some());
                return self.preview(Some(e));
            }
        };
        // A check reads disk, not the running server. Another pane must not clear a
        // failed reload, or turn its Retry button back into permission to write.
        if self.pending.as_ref().is_some_and(|p| {
            p.offer.host == host
                && p.offer.file == trust.file
                && p.reload_error.is_some() == trust.trusted
        }) {
            return self.preview(None);
        }
        self.pending = install::offer(&trust, host, &self.declined).map(|o| Pending::new(o, None));
        self.preview(None)
    }

    fn preview(&self, problem: Option<String>) -> Value {
        let address = &self.address;
        let problem = problem.or_else(|| self.pending.as_ref()?.reload_error.clone());
        let trust = self.pending.as_ref().map(|p| {
            json!({
                "id": p.id, "machine": address, "file": p.offer.file, "line": p.offer.line,
                "busy": false, "retry": p.reload_error.is_some()
            })
        });
        json!({ "trust": trust, "problem": problem.map(|e| format!("Rex restart on {address}: {e}")) })
    }

    pub fn answer(&mut self, id: &str, yes: bool) -> Option<Value> {
        let p = self.pending.as_ref().filter(|p| p.id == id)?;
        if !yes {
            if let Err(e) = install::decline(&p.offer.host, &self.declined) {
                return Some(self.preview(Some(e)));
            }
            self.pending = None;
        } else if let Err(e) =
            install::prepare_reload(self.machine, &p.offer, p.reload_error.is_some())
        {
            self.check(&p.offer.host.clone());
            return Some(self.preview(Some(e)));
        } else {
            self.pending = install::reload(self.machine, Some(self.socket))
                .err()
                .map(|e| Pending::new(p.offer.clone(), Some(e)));
        }
        Some(self.preview(None))
    }
}

#[test]
fn remote_restart_offer_follows_the_installed_host_and_the_reviewed_file() {
    use super::{Host, Tunnel, Update, fake_remote};
    use crate::agent::Conversation;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration};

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
            'config check --json')
                cat "$HOME/check.json"
                if [ -f "$HOME/swap" ]; then
                    rm "$HOME/swap"
                    ln -sf "$HOME/unrelated" "$HOME/other/init.lua"
                fi ;;
            'config check '*)
                [ -s "$3" ] || exit 2
                read -r first < "$3"
                if [ "$first" = 'return;' ]; then echo 'syntax error' >&2; exit 1; fi
                if [ -f "$HOME/edit" ]; then echo '-- changed' > "$HOME/other/init.lua"; fi
                if [ -f "$HOME/move" ]; then
                    mv "$HOME/other" "$HOME/backup"
                    mkdir "$HOME/other"
                    echo '-- replacement' > "$HOME/other/init.lua"
                fi
                rules=$(cat "$HOME/rules.json")
                if [ "$first" = 'do return end' ]; then rules='[]'; fi
                printf '{"path":"%s","resume_rules":%s}\n' "$PWD/${3#./}" "$rules" ;;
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
    let trusted = json!([{"rule":{"command":[host,"--session",{"match":"uuid"}]}}]);
    fs::write(home.join("rules.json"), trusted.to_string()).unwrap();
    check(&changed, trusted.clone());
    second
        .setup
        .answer(offer["trust"]["id"].as_str().unwrap(), true)
        .unwrap();
    assert!(
        update(&second)["problem"]
            .as_str()
            .unwrap()
            .contains("path changed")
    );
    assert!(!home.join("reloads").exists());
    check(&file, json!([]));
    let offer = install(&second);
    check(&changed, json!([]));
    second
        .setup
        .answer(offer["trust"]["id"].as_str().unwrap(), true)
        .unwrap();
    let refreshed = update(&second);
    assert_eq!(refreshed["trust"]["file"], changed.to_str().unwrap());
    assert!(!file.exists() && !changed.exists() && !home.join("reloads").exists());
    fs::create_dir_all(changed.parent().unwrap()).unwrap();
    let id = refreshed["trust"]["id"].as_str().unwrap();
    fs::write(home.join("unrelated"), "untouched").unwrap();
    fs::write(home.join("swap"), "").unwrap();
    second.setup.answer(id, true).unwrap();
    assert!(update(&second)["problem"].is_string());
    assert_eq!(
        fs::read_to_string(home.join("unrelated")).unwrap(),
        "untouched"
    );
    assert!(changed.is_symlink());
    fs::remove_file(&changed).unwrap();
    fs::write(&changed, "return;\n").unwrap();
    second.setup.answer(id, true).unwrap();
    assert!(
        update(&second)["problem"]
            .as_str()
            .unwrap()
            .contains("syntax error")
    );
    assert_eq!(fs::read_to_string(&changed).unwrap(), "return;\n");
    fs::write(home.join("move"), "").unwrap();
    for exists in [true, false] {
        if !exists {
            fs::remove_file(&changed).unwrap();
        } else {
            fs::write(&changed, "-- original").unwrap();
        }
        second.setup.answer(id, true).unwrap();
        assert!(
            update(&second)["problem"]
                .as_str()
                .unwrap()
                .contains("changed")
        );
        assert_eq!(fs::read_to_string(&changed).unwrap(), "-- replacement\n");
        let backup = home.join("backup/init.lua");
        if exists {
            assert_eq!(fs::read_to_string(&backup).unwrap(), "-- original");
        } else {
            assert!(!backup.exists());
        }
        assert!(!home.join("reloads").exists());
        fs::remove_dir_all(home.join("other")).unwrap();
        fs::rename(home.join("backup"), home.join("other")).unwrap();
    }
    fs::remove_file(home.join("move")).unwrap();
    fs::write(&changed, "do return end\n").unwrap();
    second.setup.answer(id, true).unwrap();
    assert!(
        update(&second)["problem"]
            .as_str()
            .unwrap()
            .contains("does not enable")
    );
    assert_eq!(fs::read_to_string(&changed).unwrap(), "do return end\n");
    fs::write(&changed, "-- keep this").unwrap();
    fs::write(home.join("edit"), "").unwrap();
    second.setup.answer(id, true).unwrap();
    assert!(update(&second)["problem"].is_string());
    assert_eq!(fs::read_to_string(&changed).unwrap(), "-- changed\n");
    fs::remove_file(home.join("edit")).unwrap();
    assert!(!home.join("reloads").exists());
    fs::write(&changed, "-- keep this").unwrap();
    fs::set_permissions(&changed, fs::Permissions::from_mode(0o640)).unwrap();
    fs::write(home.join("fail"), "").unwrap();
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
    assert_eq!(
        fs::metadata(&changed).unwrap().permissions().mode() & 0o777,
        0o640
    );
    check(&changed, trusted);
    assert_eq!(failed["trust"]["retry"], true);
    assert_eq!(
        install(&second),
        failed,
        "a new pane retains the error and retry"
    );
    let retry = failed["trust"]["id"].as_str().unwrap();
    assert_ne!(retry, id);
    fs::remove_file(home.join("fail")).unwrap();
    second.setup.answer(retry, true).unwrap();
    assert!(update(&second)["trust"].is_null());
    assert!(install(&second)["trust"].is_null(), "already effective");
    assert_eq!(fs::read_to_string(&changed).unwrap(), written);
    assert_eq!(
        fs::read_to_string(home.join("reloads")).unwrap(),
        "reload\nreload\n"
    );
    assert!(!file.exists());
}
