//! `@drovx/host`: what a shard may do outside its sandbox. Everything runs off the UI thread and
//! settles a Promise, so a slow command never freezes the window.
//!
//! - `run(argv, { timeout? })` → `{ code, stdout, stderr }`: runs a command in the shard's folder.
//!   Its start must be listed in the shard's `shard.json` `commands` (read at each call). Python
//!   helpers find shared modules in the lib folder (`~/.config/drovx/lib`, on `PYTHONPATH`).
//! - `open(url)`: opens an http(s) URL in the browser (Windows' browser under WSL).
//!
//! `@drovx/app`, for built-in shards only (the Settings tab): the app's own settings.
//! - `settings()` → `{ mode, themeDark, themeLight, fontSize, zoom, uiFont, monoFont, confirmClose, modelCycle: [id], treeSummary, fontsFound: { ui, mono }, path }`
//!   (`treeSummary`: what `/tree` does with the branch it leaves: `ask`, `none`, `summarize` or
//!   `instructions` (summarize, asking what to keep))
//! - `themes()` → `[{ name, dark, colors: { canvas, border, accent, success, warning, danger, info } }]`
//!   (colours as `#rrggbb`, to preview a theme other than the current one)
//! - `fonts()` → `{ interface: [family], code: [family] }`: the installed families
//! - `set({ mode?, themeDark?, themeLight?, fontSize?, zoom?, uiFont?, monoFont?, confirmClose?, modelCycle?, treeSummary? })`: saves the
//!   settings and applies them
//! - `ui.fontText(text, { family, size, color, weight })`: text in a named family (a font sample)
//! - `keys()` → `{ actions: [{ name, label, group, keys: ["Ctrl+Shift+T", "Leader X"], defaults, custom, problem }],
//!   problems: [message], recording: name|null, afterLeader, note: string|null, leader: "Ctrl+Space"|null, path }`:
//!   the keymap (`keymap.rs`); `afterLeader`: the leader was pressed while recording
//! - `recordKey(name)`: the next key pressed becomes the action's key, or the leader then a key
//!   (Escape stops; `recordKey(null)` too); `unbindKey(name)`, `resetKey(name)` (back to its defaults): each saved
//!   to `settings.json`'s `keys` and applied
//! - `close()`: closes the Settings tab
//! - `skills(target, op, approval?)` → Promise of `{ home, items: [{ skill, path, state, note }],
//!   approval: { endpoint, changes: [words], entries }, failed: [words], dryRun }`. Target `""` is this
//!   machine, else a connected SSH host. Op `status`, `preview` (dry run) or `setup` with the full approval unchanged.
//! - `usage()`: local subscription snapshot ({ providers }, null while starting); `refreshUsage(id?)`
//!   asks for a fresh reading from one provider or all of them
//! - `rex()` → `{ connected, status, workspaces: [{ id, label, picked, status }], tabs: [{ id, label, icon, title?, picked, status }] }`:
//!   the Rex client's workspaces and the tabs of the one on screen (a tab's label is its name, else
//!   its focused pane's program or Agent; title is the agent's conversation title); each one's
//!   `status` is its most urgent agent status (`needs`, `error`, `working`, `done`, `idle`); the
//!   shard redraws when it changes. `drovx check --rex snapshot.json` shows a snapshot of its own
//! - `shard(action)`: a named shard action from the keymap (e.g. `shard.pin`)
//! - `showWorkspace(id)`, `showTab(id)`, `newWorkspace()`, `newTab()`, `renameWorkspace(id)` (opens the name field), `closeWorkspace(id)`
//!   (asks first), `closeTab(id)` (every pane in it; asks first when the settings say so)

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

fn install_app(host: &mut Host<'_>) -> JsResult<()> {
    use crate::theme::Settings;
    let json = |ctx: &mut HostCtx<'_>, value: serde_json::Value| ctx.parse_json(&value.to_string());
    // Resolve only once the client's clipboard backend accepts the write.
    let copy = host.async_function("copy", |ctx, args, done| {
        match args.first().and_then(|v| ctx.as_str(*v)) {
            Some(text) => crate::request(crate::Request::Copy(text, done)),
            None => done.reject("copy(text) takes a string"),
        }
        Ok(())
    })?;
    let skills = host.async_function("skills", |ctx, args, done| {
        use crate::skills::Op;
        let Some(target) = args.first().and_then(|v| ctx.as_str(*v)) else {
            done.reject("skills needs a machine");
            return Ok(());
        };
        let op = match args.get(1).and_then(|v| ctx.as_str(*v)).as_deref() {
            Some("status") => Op::Status,
            Some("preview") => Op::Preview,
            Some("setup") => {
                let preview = args.get(2).map(|v| json_of(&Data::from_val(ctx, *v)));
                let Some(approved) = preview.and_then(|v| serde_json::from_value(v).ok()) else {
                    done.reject("Confirm the skill preview first.");
                    return Ok(());
                };
                Op::Setup(approved)
            }
            _ => {
                done.reject("Expected status, preview or setup");
                return Ok(());
            }
        };
        PENDING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        crate::request(crate::Request::Skills(target, op, done));
        Ok(())
    })?;
    let ctx = host.ctx();
    let settings = ctx.new_local_fn("settings", move |ctx, _| {
        let s = Settings::read();
        let (ui, mono) = (crate::font_installed(&s.ui_font), crate::font_installed(&s.mono_font));
        json(ctx, serde_json::json!({
            "mode": s.mode, "themeDark": s.theme_dark, "themeLight": s.theme_light, "fontSize": s.font_size, "zoom": s.zoom,
            "uiFont": s.ui_font, "monoFont": s.mono_font, "confirmClose": s.confirm_close, "fontsFound": { "ui": ui, "mono": mono },
            "hosts": s.hosts, "hostError": s.invalid_hosts.map(|(why, _)| why),
            "modelCycle": s.model_cycle, "defaultModel": s.default_model, "treeSummary": s.tree_summary, "path": Settings::path().display().to_string(),
        }))
    });
    let themes = ctx.new_local_fn("themes", move |ctx, _| {
        let list: Vec<serde_json::Value> = crate::theme::all()
            .values()
            .map(|t| {
                let colors: serde_json::Map<String, serde_json::Value> =
                    ["canvas", "border", "accent", "success", "warning", "danger", "info"].iter().map(|k| (k.to_string(), t.hex(k).into())).collect();
                serde_json::json!({ "name": t.name, "dark": t.dark, "colors": colors })
            })
            .collect();
        json(ctx, serde_json::Value::Array(list))
    });
    let set = ctx.new_local_fn("set", move |ctx, args| {
        let Data::Map(patch) = Data::from_val(ctx, args.get(0)) else {
            return Err(ctx.error("set({ mode?, themeDark?, themeLight?, fontSize?, zoom? }) takes an object"));
        };
        let mut s = Settings::read();
        for (key, value) in patch {
            match (key.as_str(), value) {
                ("mode", Data::String(m)) if ["dark", "light", "system"].contains(&m.as_str()) => s.mode = m,
                ("themeDark", Data::String(t)) => s.theme_dark = t,
                ("themeLight", Data::String(t)) => s.theme_light = t,
                ("fontSize", Data::Integer(n)) => s.font_size = (n as f32).clamp(10., 20.),
                ("fontSize", Data::Number(n)) => s.font_size = (n as f32).clamp(10., 20.),
                ("zoom", Data::Integer(n)) => s.zoom = n.clamp(75, 200) as u16,
                ("zoom", Data::Number(n)) if n.is_finite() => s.zoom = n.round().clamp(75., 200.) as u16,
                ("uiFont", Data::String(f)) if !f.trim().is_empty() => s.ui_font = f,
                ("monoFont", Data::String(f)) if !f.trim().is_empty() => s.mono_font = f,
                ("confirmClose", Data::Bool(b)) => s.confirm_close = b,
                ("treeSummary", Data::String(t)) if crate::theme::TREE_SUMMARY.contains(&t.as_str()) => s.tree_summary = t,
                ("hosts", value) => {
                    if let Some((why, _)) = s.invalid_hosts {
                        return Err(ctx.error(why));
                    }
                    s.hosts = crate::ssh::hosts(&json_of(&value)).map_err(|e| ctx.error(e))?;
                }
                ("defaultModel", value) => {
                    s.default_model = serde_json::from_value(json_of(&value)).map_err(|_| ctx.error("defaultModel takes [provider, model ID] or null"))?;
                }
                ("modelCycle", value) => {
                    s.model_cycle = serde_json::from_value(json_of(&value)).map_err(|_| ctx.error("modelCycle takes a list of model IDs"))?;
                }
                (_, value) => return Err(ctx.error(&format!("set: bad {key}: {value:?} (mode: dark|light|system, themeDark, themeLight, uiFont, monoFont: names, fontSize: 10..20, zoom: 75..200, confirmClose: true|false, treeSummary: ask|none|summarize|instructions)"))),
            }
        }
        if let Err(e) = s.write() {
            return Err(ctx.error(&format!("cannot save {}: {e}", Settings::path().display())));
        }
        crate::request(crate::Request::Apply);
        Ok(Val::UNDEFINED)
    });
    let keys = ctx.new_local_fn("keys", move |ctx, _| {
        let mut d = crate::keymap::Keymap::build(&Settings::read().keys).describe();
        d["path"] = Settings::path().display().to_string().into();
        json(ctx, d)
    });
    let action = |ctx: &mut HostCtx<'_>, arg: Val, name: &str| {
        let given = ctx.as_str(arg).unwrap_or_default();
        crate::keymap::Action::named(&given).ok_or_else(|| ctx.error(&format!("{name}(action): no action {given:?}")))
    };
    let record_key = ctx.new_local_fn("recordKey", move |ctx, args| {
        let arg = args.get(0);
        let which = if arg.is_null() || arg.is_undefined() { None } else { Some(action(ctx, arg, "recordKey")?) };
        crate::keymap::record(which);
        Ok(Val::UNDEFINED)
    });
    // Saves one action's keys (`None`: its defaults) and applies them.
    let save_keys = |ctx: &mut HostCtx<'_>, which: crate::keymap::Action, chords: Option<Vec<String>>| {
        let mut s = Settings::read();
        crate::keymap::set_override(&mut s.keys, which, chords);
        if let Err(e) = s.write() {
            return Err(ctx.error(&format!("cannot save {}: {e}", Settings::path().display())));
        }
        crate::keymap::record(None);
        crate::request(crate::Request::Apply);
        Ok(Val::UNDEFINED)
    };
    let unbind_key = ctx.new_local_fn("unbindKey", move |ctx, args| {
        let which = action(ctx, args.get(0), "unbindKey")?;
        save_keys(ctx, which, Some(vec![]))
    });
    let reset_key = ctx.new_local_fn("resetKey", move |ctx, args| {
        let which = action(ctx, args.get(0), "resetKey")?;
        save_keys(ctx, which, None)
    });
    let fonts = ctx.new_local_fn("fonts", move |ctx, _| {
        let f = crate::fonts();
        json(ctx, serde_json::json!({ "interface": f.interface, "code": f.code }))
    });
    let close = ctx.new_local_fn("close", move |_, _| {
        crate::request(crate::Request::Close);
        Ok(Val::UNDEFINED)
    });
    // `scrollToBottom(key)`: glides the scroller keyed `key` to its end (a stickBottom one follows
    // the end again); `scrollCenter(key)`: brings the element keyed `key` to the middle of its
    // scroller.
    let scroll_to_bottom = ctx.new_local_fn("scrollToBottom", move |ctx, args| {
        let key = ctx.as_str(args.get(0)).ok_or_else(|| ctx.error("scrollToBottom(key) takes a key"))?;
        crate::request(crate::Request::ScrollToBottom(key));
        Ok(Val::UNDEFINED)
    });
    let scroll_center = ctx.new_local_fn("scrollCenter", move |ctx, args| {
        let key = ctx.as_str(args.get(0)).ok_or_else(|| ctx.error("scrollCenter(key) takes a key"))?;
        crate::request(crate::Request::ScrollCenter(key));
        Ok(Val::UNDEFINED)
    });
    use crate::rex::client::Action;
    let rex = ctx.new_local_fn("rex", move |ctx, _| {
        let snapshot = crate::rex::client::SNAPSHOT.lock().unwrap().clone();
        let snapshot = if snapshot.is_empty() { r#"{"connected":false,"status":"","workspaces":[],"tabs":[]}"#.to_owned() } else { snapshot };
        ctx.parse_json(&snapshot)
    });
    let ask = |action: Action| {
        crate::request(crate::Request::Rex(action));
        Ok(Val::UNDEFINED)
    };
    let id = |ctx: &mut HostCtx<'_>, arg: Val, name: &str| ctx.as_str(arg).ok_or_else(|| ctx.error(&format!("{name}(id) takes an id string")));
    let connection = ctx.new_local_fn("connection", move |ctx, args| {
        let target = id(ctx, args.get(0), "connection")?;
        let Data::Bool(connect) = Data::from_val(ctx, args.get(1)) else { return Err(ctx.error("connection(target, connect) takes a boolean")) };
        crate::request(crate::Request::Connection(target, connect));
        Ok(Val::UNDEFINED)
    });
    let accept_host_key = ctx.new_local_fn("acceptHostKey", move |ctx, args| {
        let target = id(ctx, args.get(0), "acceptHostKey")?;
        let offer = id(ctx, args.get(1), "acceptHostKey")?;
        crate::request(crate::Request::AcceptHostKey(target, offer));
        Ok(Val::UNDEFINED)
    });
    let workspace = move |target: Option<String>, action: Action| {
        match target {
            Some(t) => crate::request(crate::Request::Workspace(t, action)),
            None => crate::request(crate::Request::Rex(action)),
        }
        Ok(Val::UNDEFINED)
    };
    let show_workspace = ctx.new_local_fn("showWorkspace", move |ctx, args| workspace(ctx.as_str(args.get(1)), Action::ShowWorkspace(id(ctx, args.get(0), "showWorkspace")?)));
    let show_agent = ctx.new_local_fn("showAgent", move |ctx, args| {
        let session = id(ctx, args.get(0), "showAgent")?;
        let window = id(ctx, args.get(1), "showAgent")?;
        let block = id(ctx, args.get(2), "showAgent")?;
        let target = id(ctx, args.get(3), "showAgent")?;
        workspace(Some(target), Action::ShowAgent { session, window, block })
    });
    let host_error = ctx.new_local_fn("hostError", move |ctx, args| {
        let target = id(ctx, args.get(0), "hostError")?;
        let message = id(ctx, args.get(1), "hostError")?;
        ask(Action::HostError { target, message })
    });
    let show_tab = ctx.new_local_fn("showTab", move |ctx, args| ask(Action::ShowTab(id(ctx, args.get(0), "showTab")?)));
    let rename_workspace = ctx.new_local_fn("renameWorkspace", move |ctx, args| ask(Action::RenameWorkspace(id(ctx, args.get(0), "renameWorkspace")?)));
    let close_workspace = ctx.new_local_fn("closeWorkspace", move |ctx, args| ask(Action::CloseWorkspace(id(ctx, args.get(0), "closeWorkspace")?)));
    let new_workspace = ctx.new_local_fn("newWorkspace", move |ctx, args| workspace(ctx.as_str(args.get(0)), Action::NewWorkspace));
    let new_tab = ctx.new_local_fn("newTab", move |_, _| ask(Action::NewTab));
    let shard = ctx.new_local_fn("shard", move |ctx, args| {
        let name = id(ctx, args.get(0), "shard")?;
        let Some(crate::keymap::Action::Shard(action)) = crate::keymap::Action::named(&name) else {
            return Err(ctx.error("shard(action) takes a shard action"));
        };
        ask(Action::Shard(action))
    });
    let close_tab = ctx.new_local_fn("closeTab", move |ctx, args| ask(Action::CloseTab(id(ctx, args.get(0), "closeTab")?)));
    let usage = ctx.new_local_fn("usage", move |ctx, _| json(ctx, crate::usage::SNAPSHOT.lock().unwrap().clone()));
    let refresh_usage = ctx.new_local_fn("refreshUsage", |ctx, args| {
        crate::usage::refresh(ctx.as_str(args.get(0)));
        Ok(Val::UNDEFINED)
    });
    let module = ctx.new_object(24);
    for (name, f) in [
        ("settings", settings), ("skills", skills), ("themes", themes), ("fonts", fonts), ("set", set), ("close", close), ("copy", copy), ("scrollToBottom", scroll_to_bottom), ("scrollCenter", scroll_center), ("rex", rex),
        ("keys", keys), ("recordKey", record_key), ("unbindKey", unbind_key), ("resetKey", reset_key),
        ("showAgent", show_agent), ("hostError", host_error),
        ("connection", connection), ("acceptHostKey", accept_host_key), ("showWorkspace", show_workspace), ("showTab", show_tab), ("newWorkspace", new_workspace), ("newTab", new_tab), ("renameWorkspace", rename_workspace), ("closeWorkspace", close_workspace),
        ("closeTab", close_tab), ("shard", shard), ("usage", usage), ("refreshUsage", refresh_usage),
    ] {
        ctx.obj_set_str(module, name, f);
    }
    host.register_module("@drovx/app", module);
    Ok(())
}

/// `ui.fontText(text, { family, size, color, weight })`, for built-in shards: text in a named font
/// family (a font picker's samples). Other shards draw in the settings' fonts only.
pub fn font_text_node(default_size: f32) -> rune_psychoscript::HostNode {
    rune_psychoscript::HostNode::new("fontText", move |a| {
        // Rune takes `&'static str` family names: each distinct one is kept once.
        static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
        let family = a.string("family").unwrap_or("").to_owned();
        let family: &'static str = {
            let mut names = NAMES.lock().unwrap();
            match names.iter().find(|n| **n == family) {
                Some(n) => n,
                None => {
                    let leaked: &'static str = Box::leak(family.into_boxed_str());
                    names.push(leaked);
                    leaked
                }
            }
        };
        let weight = match a.string("weight") {
            Some("medium") => 500.,
            Some("semibold") => 600.,
            Some("bold") => 700.,
            _ => a.number("weight").map(|w| w as f32).unwrap_or(400.),
        };
        let size = a.number("size").map(|s| s as f32).unwrap_or(default_size);
        let style = rune::TextStyle::new(size, weight).family(rune::Family::Named(family));
        let color = a.color("color").or_else(|| a.palette("text")).unwrap_or(rune::Color::WHITE);
        Ok(rune::text(a.content().unwrap_or("").to_owned()).font(style).color(color).truncate())
    })
    .props(|p| matches!(p, "family" | "size" | "color" | "weight" | "key"))
}

/// A shard's value as JSON.
/// Settles a `skills(...)` Promise with the report, or why there is none.
pub fn settle_skills(done: Completer, r: Result<crate::skills::Report, String>) {
    match r.and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())) {
        Ok(v) => done.complete(data_of(&v)),
        Err(e) => done.reject(e),
    }
    PENDING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
}

fn data_of(v: &serde_json::Value) -> Data {
    use serde_json::Value as J;
    match v {
        J::Null => Data::Nil,
        J::Bool(b) => Data::Bool(*b),
        J::Number(n) => n.as_i64().map_or_else(|| Data::Number(n.as_f64().unwrap_or(0.)), Data::Integer),
        J::String(s) => Data::String(s.clone()),
        J::Array(items) => Data::List(items.iter().map(data_of).collect()),
        J::Object(fields) => Data::Map(fields.iter().map(|(k, v)| (k.clone(), data_of(v))).collect()),
    }
}

fn json_of(d: &Data) -> serde_json::Value {
    use serde_json::Value as J;
    match d {
        Data::Nil => J::Null,
        Data::Bool(b) => J::Bool(*b),
        Data::Integer(i) => J::from(*i),
        Data::Number(n) => serde_json::Number::from_f64(*n).map_or(J::Null, J::Number),
        Data::String(s) => J::String(s.clone()),
        Data::Bytes(b) => J::Array(b.iter().map(|&x| J::from(x)).collect()),
        Data::List(items) => J::Array(items.iter().map(json_of).collect()),
        Data::Map(fields) => J::Object(fields.iter().map(|(k, v)| (k.clone(), json_of(v))).collect()),
    }
}

/// `@drovx/chat`, for the chat shard of an agent pane: its conversation (`agent.rs`).
/// - `state()` → `{ id, title, connected, ended, status, loaded, agent: { state, message }, notice, working,
///   turns: [{ id, user, state, work, parts: [{ kind: "markdown" | "error", id, text }] }] }`; turn
///   states: `sending`, `running`, `complete`, `cancelled`, `error`. Also `pending`,
///   `completions` and `draft` (below). `parts` is the answer;
///   `work` (null when the turn has no steps) is `{ summary, current, failed, cancelled, duration,
///   startedAt, steps: [{ id, kind: "tool" | "thinking" | "text", tool, group, label, state }] }`
///   (`work.rs`): step states `preparing`, `running`, `waiting`, `done`, `failed`, `cancelled`
/// - `step(turnId, stepId)` → the step opened: its fields and `input`, `output`, `diff`, `images`
///   (data: URLs), `text`, `error`, `exitCode`, `durationMs`; null when there is none
/// - `send(text)` → null, or why it was not sent; `cancel()` → null, or why not
/// - `steer(text)`, `followUp(text)` → null, or why not: a message for the agent while it works,
///   delivered after its current step (steering) or when it finishes (queued); `state()`'s
///   `pending: [{ id, kind: "steering" | "queued", text }]` lists them until the agent takes them
/// - `complete(text)`: asks for completions of a `/` command or `@` file token (anything else
///   clears them): `state()`'s `completions` becomes
///   `{ text, items: [{ insert, label, description, source, start, end }] }` (insert `insert`
///   over `[start, end)`) once the agent host answers
/// - `setDraft(text)`: keeps the composer's unsent text, across drovx restarts (`state()`'s `draft`)
/// - `state()`'s `contextTokens` (current estimate, not cumulative) and `contextWindow` (maximum);
///   either can be null, e.g. after compaction or with an older host
/// - `state()`'s `model` (`{ id, name, provider }` or null), `thinking` (the level, or null),
///   `thinkingLevels` (the current model's) and `agentStatus` (`idle`, `working`, `needs` (a
///   question waits for Leo), `error`)
/// - `state()`'s `ask`: the agent's question open now, or null: `{ id, questions: [{ id, kind:
///   "single" | "multi" | "text", title, message (Markdown), options: [{ id, label, description,
///   recommended }], freeform (words of Leo's own allowed), defaultValue }] }`; each turn's `asks`
///   are its questions since, with `state` (`answered`, `dismissed`, `withdrawn`) and `answers`
///   (`[{ selected: [label], text }]`, one per question) (`ask.rs`)
/// - `answer(requestId, [{ selected: [optionId], text }])` (one per question), `dismiss(requestId)`
///   → null, or why not
/// - `models()` → `[{ id, name, provider, current }]`: the models the agent can use
/// - `setModel(id)`, `setThinking(level)`, `cycleThinking()` (the next level, after the last the
///   first) → null, or why not; the host applies them once the agent has, or refuses with why
///   (`state()`'s `notice`)
/// - `listConversations()`: asks for the folder's conversations: `state()`'s `conversations`
///   becomes `{ loading, error, items: [{ id, title, modifiedAt (ms), messages, current, skill, prompt }] }`
///   (newest first) once the agent host answers; `skill`: the skill the first message called (or
///   null), `prompt`: that message without the skill's text, longer than the title
/// - `newConversation()`, `resume(id)`, `fork(turnId)` (a new conversation of the turns before
///   that turn's message), `compact(instructions)` (instructions may be empty) → null, or why not
///   (the agent works); the host refuses with why (`notice`) what the agent cannot do. A new,
///   resumed or forked conversation replaces `state()`'s turns; `state()`'s `compactions`
///   (`[{ id, turns, state: "running" | "done" | "failed" | "stopped", reason, tokensBefore,
///   tokensAfter, summary, error, kind }]`) lists the conversation's compactions, each after its
///   `turns` first turns; `kind: "branch"`: the summary of a branch `/tree` left
/// - `listTree()`: asks for Leo's messages on every branch of the conversation: `state()`'s `tree`
///   becomes `{ loading, error, items: [{ entryId, text, depth, onPath, here, label, at (ms) }] }`
///   once the agent host answers: in reading order, the branch the conversation is on last,
///   indented (`depth`) where the conversation branches; `onPath`: on the branch it is on,
///   `here`: the last message there
/// - `goTo(entryId, summarize, instructions)` → null, or why not (the agent works): goes back to
///   just before that message, in the same conversation, `summarize`: with a summary of the
///   branch left (`instructions` may be empty); `state()`'s `moving` (`{ summarizing }` or null)
///   says it is on its way. The host then replaces the turns as for a fork, or refuses with why
/// - `reload()` → null, or why not (the agent works): the agent reloads its extensions, skills,
///   prompt templates and settings in the same conversation (Pi's /reload); `state()`'s `reload`
///   is `"running"`, then `"done"` once it has (until the chat sends something else), or null and
///   the host's refusal in `notice`
/// - `state()`'s `startAgain`: the agent can start again (it exited or could not start, or its
///   host is gone or speaks another protocol); `startAgain()` → null, or why not: the host starts
///   its agent again, else a new agent pane takes this one's place, on the same conversation
/// - `state()`'s `setup` (absent in `drovx check`): `{ trust: { line, file } | null, problem }`:
///   the offer to add Rex's trust rule for the agent host to `file` (Rex then brings agent panes
///   back after a restart), and why drovx could not install its agent host;
///   `trustRule(yes)` → null, or why it could not be added: yes adds `line` and has Rex read its
///   configuration again, no is remembered. `setup.skills`: `{ changes: [words], busy, problem }`
///   or null, the offer to set up this machine's agent skills (`skills.rs`); `skillsSetup(yes)`:
///   yes runs setup (`busy` until done), no is remembered for these changes
/// - `state().subagents` lists delegated runs by tool call ID. `subagent(id)` reads only that run's messages and steps.
/// - `keys()` → `{ send, followUp, stop, recall, model, cycleModel, thinking, conversations, subagents }`, each `{ keys: [chord], label: "Alt+Enter" | null }`:
///   the composer's keys as the keymap has them (`chat.*` in `settings.json`'s `keys`)
fn install_chat(host: &mut Host<'_>, id: &str) -> JsResult<()> {
    let pane = id.to_owned();
    let copy_answer = host.async_function("copyAnswer", move |ctx, args, done| {
        let turn = args.first().and_then(|v| ctx.as_str(*v)).unwrap_or_default();
        let history = args.get(1).and_then(|v| ctx.as_str(*v)).unwrap_or_default();
        match crate::agent::get(&pane).and_then(|c| c.answer_markdown(&turn, &history)) {
            Some(text) => crate::request(crate::Request::Copy(text, done)),
            None => done.reject("The reply changed"),
        }
        Ok(())
    })?;
    let ctx = host.ctx();
    let (a, b, c, d) = (id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned());
    let (e, f, g, h) = (id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned());
    let missing = |id: &str| format!("no conversation {id}");
    let state = ctx.new_local_fn("state", move |ctx, _| {
        let value = crate::agent::get(&a).map(|c| c.describe()).unwrap_or_else(|| serde_json::json!({ "id": a, "loaded": false, "connected": false, "status": missing(&a), "turns": [] }));
        ctx.parse_json(&value.to_string())
    });
    let parent = id.to_owned();
    let subagent = ctx.new_local_fn("subagent", move |ctx, args| {
        let id = ctx.as_str(args.get(0)).unwrap_or_default();
        let value = crate::agent::get(&parent).map(|c| c.subagent(&id)).unwrap_or(serde_json::Value::Null);
        ctx.parse_json(&value.to_string())
    });
    let step = ctx.new_local_fn("step", move |ctx, args| {
        let (turn, step) = (ctx.as_str(args.get(0)).unwrap_or_default(), ctx.as_str(args.get(1)).unwrap_or_default());
        let value = crate::agent::get(&d).map(|c| c.step(&turn, &step)).unwrap_or(serde_json::Value::Null);
        ctx.parse_json(&value.to_string())
    });
    let answer = |ctx: &mut HostCtx<'_>, r: Result<(), String>| match r {
        Ok(()) => Ok(Val::NULL),
        Err(why) => Ok(ctx.new_str(&why)),
    };
    let send = ctx.new_local_fn("send", move |ctx, args| {
        let text = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&b).ok_or_else(|| missing(&b)).and_then(|c| c.send(&text));
        answer(ctx, r)
    });
    let cancel = ctx.new_local_fn("cancel", move |ctx, _| {
        let r = crate::agent::get(&c).ok_or_else(|| missing(&c)).and_then(|c| c.cancel());
        answer(ctx, r)
    });
    let steer = ctx.new_local_fn("steer", move |ctx, args| {
        let text = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&e).ok_or_else(|| missing(&e)).and_then(|c| c.steer(&text));
        answer(ctx, r)
    });
    let follow_up = ctx.new_local_fn("followUp", move |ctx, args| {
        let text = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&f).ok_or_else(|| missing(&f)).and_then(|c| c.follow_up(&text));
        answer(ctx, r)
    });
    let complete = ctx.new_local_fn("complete", move |ctx, args| {
        let text = ctx.as_str(args.get(0)).unwrap_or_default();
        if let Some(c) = crate::agent::get(&g) {
            c.complete(&text);
        }
        Ok(Val::UNDEFINED)
    });
    let set_draft = ctx.new_local_fn("setDraft", move |ctx, args| {
        let text = ctx.as_str(args.get(0)).unwrap_or_default();
        if let Some(c) = crate::agent::get(&h) {
            c.set_draft(&text);
        }
        Ok(Val::UNDEFINED)
    });
    let keys = ctx.new_local_fn("keys", move |ctx, _| {
        let keys = crate::keymap::CHAT_KEYS.lock().unwrap().clone().unwrap_or_else(|| crate::keymap::Keymap::build(&serde_json::Value::Null).chat_keys());
        ctx.parse_json(&keys.to_string())
    });
    let (i, j, k, l) = (id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned());
    let models = ctx.new_local_fn("models", move |ctx, _| {
        let value = crate::agent::get(&i).map(|c| c.models()).unwrap_or_else(|| serde_json::json!([]));
        ctx.parse_json(&value.to_string())
    });
    let set_model = ctx.new_local_fn("setModel", move |ctx, args| {
        let model = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&j).ok_or_else(|| missing(&j)).and_then(|c| c.set_model(&model));
        answer(ctx, r)
    });
    let set_thinking = ctx.new_local_fn("setThinking", move |ctx, args| {
        let level = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&k).ok_or_else(|| missing(&k)).and_then(|c| c.set_thinking(&level));
        answer(ctx, r)
    });
    let cycle_thinking = ctx.new_local_fn("cycleThinking", move |ctx, _| {
        let r = crate::agent::get(&l).ok_or_else(|| missing(&l)).and_then(|c| c.cycle_thinking());
        answer(ctx, r)
    });
    let (m, n, o, p, q) = (id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned());
    let list_conversations = ctx.new_local_fn("listConversations", move |_, _| {
        if let Some(c) = crate::agent::get(&m) {
            c.list_conversations();
        }
        Ok(Val::UNDEFINED)
    });
    let new_conversation = ctx.new_local_fn("newConversation", move |ctx, _| {
        let r = crate::agent::get(&n).ok_or_else(|| missing(&n)).and_then(|c| c.new_conversation());
        answer(ctx, r)
    });
    let resume = ctx.new_local_fn("resume", move |ctx, args| {
        let conversation = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&o).ok_or_else(|| missing(&o)).and_then(|c| c.resume(&conversation));
        answer(ctx, r)
    });
    let fork = ctx.new_local_fn("fork", move |ctx, args| {
        let turn = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&p).ok_or_else(|| missing(&p)).and_then(|c| c.fork(&turn));
        answer(ctx, r)
    });
    let compact = ctx.new_local_fn("compact", move |ctx, args| {
        let instructions = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&q).ok_or_else(|| missing(&q)).and_then(|c| c.compact(&instructions));
        answer(ctx, r)
    });
    let rl = id.to_owned();
    let reload = ctx.new_local_fn("reload", move |ctx, _| {
        let r = crate::agent::get(&rl).ok_or_else(|| missing(&rl)).and_then(|c| c.reload());
        answer(ctx, r)
    });
    let (r, t) = (id.to_owned(), id.to_owned());
    let answer_ask = ctx.new_local_fn("answer", move |ctx, args| {
        let request = ctx.as_str(args.get(0)).unwrap_or_default();
        let replies = json_of(&Data::from_val(ctx, args.get(1)));
        let r = crate::agent::get(&r).ok_or_else(|| missing(&r)).and_then(|c| c.answer(&request, &replies));
        answer(ctx, r)
    });
    let dismiss = ctx.new_local_fn("dismiss", move |ctx, args| {
        let request = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&t).ok_or_else(|| missing(&t)).and_then(|c| c.dismiss(&request));
        answer(ctx, r)
    });
    let (u, v, w) = (id.to_owned(), id.to_owned(), id.to_owned());
    let list_tree = ctx.new_local_fn("listTree", move |_, _| {
        if let Some(c) = crate::agent::get(&v) {
            c.list_tree();
        }
        Ok(Val::UNDEFINED)
    });
    let go_to = ctx.new_local_fn("goTo", move |ctx, args| {
        let entry = ctx.as_str(args.get(0)).unwrap_or_default();
        let summarize = matches!(Data::from_val(ctx, args.get(1)), Data::Bool(true));
        let instructions = ctx.as_str(args.get(2)).unwrap_or_default();
        let r = crate::agent::get(&w).ok_or_else(|| missing(&w)).and_then(|c| c.go_to(&entry, summarize, &instructions));
        answer(ctx, r)
    });
    let start_again = ctx.new_local_fn("startAgain", move |ctx, _| {
        let r = crate::agent::get(&u).ok_or_else(|| missing(&u)).and_then(|c| c.start_again());
        answer(ctx, r)
    });
    let skills_setup = ctx.new_local_fn("skillsSetup", move |ctx, args| {
        crate::skills::answer(matches!(Data::from_val(ctx, args.get(0)), Data::Bool(true)));
        crate::agent::touch_all();
        Ok(Val::UNDEFINED)
    });
    let trust_rule = ctx.new_local_fn("trustRule", move |ctx, args| {
        let yes = matches!(Data::from_val(ctx, args.get(0)), Data::Bool(true));
        let r = crate::install::answer(yes);
        crate::agent::touch_all();
        answer(ctx, r)
    });
    let (picker, remove, copy) = (id.to_owned(), id.to_owned(), id.to_owned());
    let pick_images = ctx.new_local_fn("pickImages", move |_, _| {
        crate::request(crate::Request::PickImages(picker.clone()));
        Ok(Val::UNDEFINED)
    });
    let remove_image = ctx.new_local_fn("removeImage", move |ctx, args| {
        if let Some(c) = crate::agent::get(&remove) {
            c.remove_image(&ctx.as_str(args.get(0)).unwrap_or_default());
        }
        Ok(Val::UNDEFINED)
    });
    let copy_image = ctx.new_local_fn("copyImage", move |ctx, args| {
        let src = ctx.as_str(args.get(0)).unwrap_or_default();
        if src.starts_with("chat-image:") || src.starts_with("data:image/") {
            crate::request(crate::Request::CopyImage(copy.clone(), src.to_owned()));
        }
        Ok(Val::UNDEFINED)
    });
    let reuse = id.to_owned();
    let pane = id.to_owned();
    let inspect = ctx.new_local_fn("inspect", move |ctx, args| {
        if let Some(chat) = crate::agent::get(&pane) && let Some(id) = ctx.as_str(args.get(0)) {
            let reading_y = args.get(1).as_f64().filter(|y| y.is_finite() && *y >= 0.).map(|y| y as f32);
            chat.inspect(&id, reading_y);
        }
        Ok(Val::NULL)
    });
    let reuse_images = ctx.new_local_fn("reuseImages", move |ctx, args| {
        let turn = ctx.as_str(args.get(0)).unwrap_or_default();
        let r = crate::agent::get(&reuse).ok_or_else(|| missing(&reuse)).and_then(|c| c.reuse_images(&turn));
        answer(ctx, r)
    });
    let module = ctx.new_object(30);
    for (name, f) in [
        ("subagent", subagent), ("copyAnswer", copy_answer),
        ("startAgain", start_again), ("trustRule", trust_rule), ("skillsSetup", skills_setup),
        ("pickImages", pick_images), ("removeImage", remove_image), ("copyImage", copy_image), ("reuseImages", reuse_images), ("inspect", inspect),
        ("state", state), ("step", step), ("send", send), ("cancel", cancel),
        ("steer", steer), ("followUp", follow_up), ("complete", complete), ("setDraft", set_draft), ("keys", keys),
        ("models", models), ("setModel", set_model), ("setThinking", set_thinking), ("cycleThinking", cycle_thinking),
        ("listConversations", list_conversations), ("newConversation", new_conversation), ("resume", resume), ("fork", fork), ("compact", compact),
        ("listTree", list_tree), ("goTo", go_to), ("reload", reload),
        ("answer", answer_ask), ("dismiss", dismiss),
    ] {
        ctx.obj_set_str(module, name, f);
    }
    host.register_module("@drovx/chat", module);
    Ok(())
}

/// `app`: the shard is built in and gets `@drovx/app`; `chat`: it shows that conversation
/// (`@drovx/chat`).
pub fn install(host: &mut Host<'_>, dir: &Path, theme: &ThemeInfo, app: bool, chat: Option<&str>) -> JsResult<()> {
    if app {
        install_app(host)?;
    }
    if let Some(id) = chat {
        install_chat(host, id)?;
    }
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
            Some(url) if crate::links::web_url(&url) => {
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

pub(crate) fn open_url(url: &str) -> std::io::Result<()> {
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
