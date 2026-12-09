//! `@drovx/host`: what a shard may do outside its sandbox. Everything runs off the UI thread and
//! settles a Promise, so a slow command never freezes the window.
//!
//! - `run(argv, { timeout? })` → `{ code, stdout, stderr }`: runs a command in the shard's folder.
//!   `argv[0]` must be listed in the shard's `shard.json` `commands` (read at each call).
//! - `open(url)`: opens an http(s) URL in the browser (Windows' browser under WSL).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rune_psychoscript::{Completer, Data, Host, HostCtx, JsResult, Val, spawn_blocking};

const DEFAULT_TIMEOUT: f64 = 60.;

/// Commands started and not finished, across shards: `drovx check` waits for them before its snapshot.
pub static PENDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn install(host: &mut Host<'_>, dir: &Path) -> JsResult<()> {
    let run_dir = dir.to_path_buf();
    let run = host.async_function("run", move |ctx, args, done| {
        match parse_run(ctx, &args) {
            Err(message) => done.reject(message),
            Ok((argv, timeout)) => match allowed(&run_dir, &argv[0]) {
                Err(message) => done.reject(message),
                Ok(()) => {
                    let dir = run_dir.clone();
                    PENDING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    spawn_blocking(move || {
                        run_command(&dir, argv, timeout, done);
                        PENDING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    });
                }
            },
        }
        Ok(())
    })?;
    let open = host.async_function("open", |ctx, args, done| {
        match args.first().and_then(|v| ctx.as_str(*v)) {
            Some(url) if url.starts_with("https://") || url.starts_with("http://") => {
                spawn_blocking(move || match open_url(&url) {
                    Ok(()) => done.complete(Data::Nil),
                    Err(e) => done.reject(format!("cannot open {url}: {e}")),
                });
            }
            _ => done.reject("open(url) takes an http(s) URL"),
        }
        Ok(())
    })?;
    let module = host.ctx().new_object(2);
    host.ctx().obj_set_str(module, "run", run);
    host.ctx().obj_set_str(module, "open", open);
    host.register_module("@drovx/host", module);
    Ok(())
}

fn parse_run(ctx: &mut HostCtx<'_>, args: &[Val]) -> Result<(Vec<String>, f64), String> {
    let usage = "run(argv, { timeout }) takes an array of strings, such as [\"python3\", \"prs.py\"]";
    let list = *args.first().ok_or(usage)?;
    let len = ctx.array_len(list).filter(|n| *n > 0).ok_or(usage)?;
    let argv = (0..len)
        .map(|i| ctx.array_get(list, i).and_then(|v| ctx.as_str(v)).ok_or(usage))
        .collect::<Result<Vec<_>, _>>()?;
    let key = ctx.key("timeout");
    let timeout = args
        .get(1)
        .filter(|o| ctx.is_object(**o))
        .and_then(|o| ctx.obj_get_f64(*o, key))
        .unwrap_or(DEFAULT_TIMEOUT);
    Ok((argv, timeout))
}

/// `program` is in `shard.json`'s `commands`.
fn allowed(dir: &Path, program: &str) -> Result<(), String> {
    let manifest = crate::shard::Manifest::read(dir);
    if manifest.commands.iter().any(|c| c == program) {
        Ok(())
    } else {
        Err(format!("`{program}` is not in shard.json's \"commands\" ({:?})", manifest.commands))
    }
}

fn run_command(dir: &PathBuf, argv: Vec<String>, timeout: f64, done: Completer) {
    let child = Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return done.reject(format!("cannot start `{}`: {e}", argv[0])),
    };
    // Read both pipes on their own threads so a chatty command cannot block on a full pipe.
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.1));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return done.reject(format!("`{}` failed: {e}", argv[0])),
        }
    };
    let (stdout, stderr) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    match status {
        None => done.reject(format!("`{}` timed out after {timeout} s", argv.join(" "))),
        Some(status) => {
            let mut result = BTreeMap::new();
            result.insert("code".to_owned(), Data::Integer(status.code().unwrap_or(-1).into()));
            result.insert("stdout".to_owned(), Data::String(stdout));
            result.insert("stderr".to_owned(), Data::String(stderr));
            done.complete(Data::Map(result));
        }
    }
}

fn open_url(url: &str) -> std::io::Result<()> {
    let mut command = if crate::wsl() {
        // Windows' browser. explorer.exe is not on PATH in every WSL shell (appendWindowsPath).
        let explorer = ["explorer.exe", "/mnt/c/Windows/explorer.exe", "/mnt/c/WINDOWS/explorer.exe"]
            .into_iter()
            .find(|p| !p.starts_with('/') && which(p) || Path::new(p).exists())
            .unwrap_or("explorer.exe");
        let mut c = Command::new(explorer);
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    // explorer.exe exits 1 even when it opened the page; only a failure to start counts.
    let mut child = command.stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn which(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}
