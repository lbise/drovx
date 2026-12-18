//! The skills CLI must target exactly the saved host and never bootstrap a Rex server.
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

#[test]
fn status_preview_and_confirmation_use_the_selected_ssh_host() {
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path();
    let remote = local.join("dev's machine");
    let bin = local.join("bin");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(local.join("config")).unwrap();
    fs::write(
        local.join("config/settings.json"),
        r#"{"hosts":[{"target":"user@lab","port":"2200"}]}"#,
    )
    .unwrap();
    for tool in [
        "sh", "cat", "cmp", "head", "mkdir", "mktemp", "mv", "rm", "touch", "rmdir", "stat",
    ] {
        std::os::unix::fs::symlink(std::path::Path::new("/usr/bin").join(tool), bin.join(tool))
            .unwrap();
    }
    // Stand in for OpenSSH's master and its clients; the command still passes through sh.
    let ssh = bin.join("ssh");
    fs::write(
        &ssh,
        r#"#!/bin/sh
        case " $* " in
            *" -M "*)
                case " $* " in *" -p 2200 -- user@lab "*) ;; *) exit 2;; esac
                while [ "$1" != -S ]; do shift; done
                touch "$2"
                read line ;;
            *)
                for command do :; done
                HOME="$REMOTE" exec sh -c "$command" ;;
        esac"#,
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();

    let run = |args: &[&str], yes: bool| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_drovx"))
            .env_clear()
            .env("DROVX_HOME", local)
            .env("HOME", local)
            .env("PATH", &bin)
            .env("REMOTE", &remote)
            .arg("skills")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if yes {
            child.stdin.take().unwrap().write_all(b"yes\n").unwrap();
        }
        child.wait_with_output().unwrap()
    };
    assert!(!run(&["setup", "--host", "unknown"], false).status.success());
    let status = run(&["status", "--host", "user@lab"], false);
    assert!(status.status.success(), "{status:?}");
    assert!(String::from_utf8_lossy(&status.stdout).contains("missing"));
    let dry = run(&["setup", "--dry-run", "--host", "user@lab"], false);
    assert!(dry.status.success(), "{dry:?}");
    assert!(String::from_utf8_lossy(&dry.stdout).contains("dev's machine"));
    assert!(!remote.exists());
    let result = run(&["setup", "--host", "user@lab"], true);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read_to_string(remote.join(".agents/skills/drovx-ui/SKILL.md")).unwrap(),
        include_str!("../../skills/drovx-ui/SKILL.md")
    );
    assert!(!local.join(".agents").exists());
}
