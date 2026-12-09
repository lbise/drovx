//! `@drovx/host`: what a shard may do outside its sandbox. Everything runs off the UI thread and
//! settles a Promise, so a slow command never freezes the window.
//!
//! - `run(argv, { timeout? })` → `{ code, stdout, stderr }`: runs a command in the shard's folder.
//!   Its start must be listed in the shard's `shard.json` `commands` (read at each call). Python
//!   helpers find shared modules in the lib folder (`~/.config/drovx/lib`, on `PYTHONPATH`).
//! - `open(url)`: opens an http(s) URL in the browser (Windows' browser under WSL).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rune_psychoscript::{Completer, Data, Host, HostCtx, JsResult, Val, spawn_blocking};

const DEFAULT_TIMEOUT: f64 = 60.;

/// `drovx check --mock KEY=SPEC`: a command with an argument equal to `KEY` is not run; it answers
/// per `SPEC`: `exit:<code>:<stderr>`, `stdout:<text>`, `@<file>` (stdout from a file, exit 0) or
/// `hang` (never answers: the loading state).
pub static MOCKS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// Commands started and not finished, across shards: `drovx check` waits for them before its snapshot.
pub static PENDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `require("@drovx/theme")`: what a shard may want to know about the look, beyond colour names;
/// and the source of `@drovx/kit`, which each new VM loads.
pub struct ThemeInfo(String, std::rc::Rc<str>);

impl ThemeInfo {
    pub fn new(looks: &crate::theme::Looks, settings: &crate::theme::Settings, dark: bool, kit: std::rc::Rc<str>) -> ThemeInfo {
        let sizes: serde_json::Map<String, serde_json::Value> = settings.sizes().iter().map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect();
        ThemeInfo(
            serde_json::json!({
                "name": looks.for_dark(dark).name,
                "dark": dark,
                "fontSize": settings.font_size,
                "size": sizes,
                "colors": crate::theme::TOKENS,
            })
            .to_string(),
            kit,
        )
    }
}

/// Runs kit.js as a CommonJS module that may require only `@rune/ui`, `@drovx/theme` and
/// `@drovx/host`, and registers its exports as `@drovx/kit`.
fn install_kit(host: &mut Host<'_>, source: &str) -> JsResult<()> {
    use rune_psychoscript::JsError;
    let mut allowed = Vec::new();
    for name in ["@rune/ui", "@drovx/theme", "@drovx/host"] {
        if let Some(v) = host.get_module(name) {
            allowed.push((name, host.ctx().pin_val(v)));
        }
    }
    // Compiled as the module loader compiles a shard's files: a CommonJS factory.
    let bytes = rune_psychoscript::precompile_module("kit.js", source).map_err(|e| JsError::runtime(e.to_string()))?;
    let compiled = rune_psychoscript::psychoscript::CompiledModule::from_bytes(&bytes).map_err(|e| JsError::runtime(format!("kit.js: {e}")))?;
    let ctx = host.ctx();
    let factory = ctx.eval_compiled(&compiled).map_err(|e| JsError::runtime(format!("kit.js: {}", ctx.format_val(e))))?;
    let require = ctx.new_local_fn("require", move |ctx, args| {
        let spec = ctx.as_str(args.get(0)).unwrap_or_default();
        match allowed.iter().find(|(name, _)| *name == spec) {
            Some((_, handle)) => Ok(ctx.get_val(*handle)),
            None => Err(ctx.error(&format!("kit.js may require only @rune/ui, @drovx/theme and @drovx/host, not {spec:?}"))),
        }
    });
    let key = ctx.key("exports");
    let exports = ctx.new_object(24);
    let module = ctx.new_object_with(&[(key, exports)]);
    let returned = ctx
        .call_fn_val(factory, Val::UNDEFINED, &[require, module, exports])
        .map_err(|e| JsError::runtime(format!("kit.js: {}", ctx.format_val(e))))?;
    let kit = if returned.is_undefined() { ctx.obj_get(module, key).unwrap_or(exports) } else { returned };
    host.register_module("@drovx/kit", kit);
    Ok(())
}

pub fn install(host: &mut Host<'_>, dir: &Path, theme: &ThemeInfo) -> JsResult<()> {
    let info = host.ctx().parse_json(&theme.0).map_err(|_| rune_psychoscript::JsError::runtime("theme info"))?;
    host.register_module("@drovx/theme", info);
    let run_dir = dir.to_path_buf();
    let run = host.async_function("run", move |ctx, args, done| {
        match parse_run(ctx, &args) {
            Err(message) => done.reject(message),
            Ok((argv, timeout)) => match allowed(&run_dir, &argv) {
                Err(message) => done.reject(message),
                Ok(()) if mocked(&argv).is_some() => answer_mock(&mocked(&argv).unwrap_or_default(), done),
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
    install_kit(host, &theme.1)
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

/// `argv` starts with one of `shard.json`'s `commands`.
fn allowed(dir: &Path, argv: &[String]) -> Result<(), String> {
    let manifest = crate::shard::Manifest::read(dir);
    if manifest.commands.iter().any(|c| argv.starts_with(c)) {
        Ok(())
    } else {
        Err(format!("`{}` is not allowed by shard.json's \"commands\" ({:?})", argv.join(" "), manifest.commands))
    }
}

fn mocked(argv: &[String]) -> Option<String> {
    let mocks = MOCKS.lock().unwrap();
    mocks.iter().find(|(key, _)| argv.iter().any(|a| a == key)).map(|(_, spec)| spec.clone())
}

fn answer_mock(spec: &str, done: Completer) {
    let ok = |stdout: String, code: i64, stderr: String| {
        let mut result = BTreeMap::new();
        result.insert("code".to_owned(), Data::Integer(code));
        result.insert("stdout".to_owned(), Data::String(stdout));
        result.insert("stderr".to_owned(), Data::String(stderr));
        Data::Map(result)
    };
    if spec == "hang" {
        // Never settles: dropping a Completer would resolve the Promise with null.
        std::mem::forget(done);
    } else if let Some(text) = spec.strip_prefix("stdout:") {
        done.complete(ok(text.to_owned(), 0, String::new()));
    } else if let Some(file) = spec.strip_prefix('@') {
        match std::fs::read_to_string(file) {
            Ok(text) => done.complete(ok(text, 0, String::new())),
            Err(e) => done.reject(format!("--mock: cannot read {file}: {e}")),
        }
    } else if let Some(rest) = spec.strip_prefix("exit:") {
        let (code, stderr) = rest.split_once(':').unwrap_or((rest, ""));
        done.complete(ok(String::new(), code.parse().unwrap_or(1), stderr.to_owned()));
    } else {
        done.reject(format!("--mock: unknown answer {spec:?} (exit:<code>:<stderr>, stdout:<text>, @<file>, hang)"));
    }
}

fn run_command(dir: &PathBuf, argv: Vec<String>, timeout: f64, done: Completer) {
    let lib = crate::lib_dir();
    let python_path = match std::env::var_os("PYTHONPATH") {
        Some(p) if !p.is_empty() => std::env::join_paths(std::iter::once(lib.clone()).chain(std::env::split_paths(&p))).unwrap_or(lib.clone().into()),
        _ => lib.clone().into(),
    };
    let child = Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(dir)
        .env("PYTHONPATH", python_path)
        .env("DROVX_LIB", &lib)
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
