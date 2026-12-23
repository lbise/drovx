//! Rune spike: one window with a sidebar shard (PsychoScript), a live Rex terminal (rex-rune's
//! library) and the transcript of the Pi running in it (prototypes/pi-stream). Throwaway code; see
//! spike/rune/README.md for what it is meant to answer.
//!
//! Settings come from the environment, because Rune's tooling owns the command line (`--snap`,
//! `--tree`, ...): `REX_SERVER` (default: the local server; `ssh://user@host` reaches a remote one,
//! and then Pi's transcript is read over SSH too), `DROVX_SESSION` (a session ID or label),
//! `DROVX_BLOCK` (the terminal block; default the session's first), `DROVX_PI_BLOCK` (the block
//! whose Pi the transcript shows; default `DROVX_BLOCK`).

mod chat;
mod keys;
mod term;

use rune::{AppSpec, Cx, El, KeyEvent, Tx, Waker, col, el, row, text};
use rune_kit::{Kit, TextInput};
use rune_psychoscript::{Data, Script, ScriptOptions, Sources};

struct State {
    kit: Kit,
    sidebar: Script,
    /// What the sidebar shard was last told about Pi.
    told_pi: String,
    term: term::Pane,
    chat: Option<chat::Chat>,
    waker: Option<Waker>,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn init() -> State {
    let dir = format!("{}/shards/sidebar", env!("CARGO_MANIFEST_DIR"));
    let options = ScriptOptions::new().on_log(|level, line| eprintln!("shard sidebar {level:?}: {line}"));
    let sources = Sources::from_dir(&dir).unwrap_or_else(|_| Sources::new());
    let sidebar = Script::with_options("sidebar", sources, options);
    if let Err(e) = sidebar.watch(&dir) {
        eprintln!("not watching {dir}: {e}");
    }
    let endpoint = env("REX_SERVER").unwrap_or_else(rex_client::transport::local_endpoint);
    let term = term::Pane::connect(endpoint, env("DROVX_SESSION"), env("DROVX_BLOCK"));
    State { kit: Kit::neutral(true), sidebar, told_pi: String::new(), term, chat: None, waker: None }
}

/// The factory sidebar, drawn in Rust: what "safe mode" falls back to when the shard is broken.
fn safe_sidebar(s: &State, error: String) -> El {
    col()
        .w_full()
        .h_full()
        .padding(12.)
        .gap(8.)
        .fill(s.kit.c.layer_01)
        .child(text("drovx (safe mode)").font(s.kit.ty.caption()))
        .child(text(format!("The sidebar shard failed:\n{error}")).color(s.kit.c.danger.fg))
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let sidebar = match s.sidebar.error() {
        Some(error) => safe_sidebar(s, error.to_string()),
        None => s.sidebar.view(cx),
    };
    let terminal = s.term.view().key("terminal").on_layout(|s: &mut State, rect| s.term.rect = rect).on_press_tx(|_: &mut State, tx: &mut Tx| tx.blur());
    let transcript = match &s.chat {
        None => col().w_full().h_full().padding(12.).child(text("No Pi block yet").color(s.kit.c.text_muted)),
        Some(chat) => col()
            .w_full()
            .h_full()
            .min_h(0.)
            .child(col().w_full().grow(1.).min_h(0.).child(chat.view(&s.kit)))
            .child(
                el().w_full().padding(8.).child(
                    TextInput::new(&chat.draft)
                        .placeholder("Message Pi")
                        .width(None)
                        .on_edit(|s: &mut State| &mut s.chat.as_mut().expect("chat").draft)
                        .on_submit(|s: &mut State, _: &mut Tx| {
                            if let Some(chat) = &mut s.chat {
                                chat.send();
                            }
                        })
                        .build(&s.kit)
                        .key("composer"),
                ),
            ),
    };
    row()
        .w_full()
        .h_full()
        .fill(s.kit.c.page)
        .child(col().w(220.).h_full().child(sidebar))
        .child(col().grow(1.).min_w(0.).h_full().child(terminal))
        .child(col().w(480.).h_full().min_h(0.).fill(s.kit.c.layer_01).child(transcript))
}

fn setup(s: &mut State, waker: Waker) {
    s.sidebar.set_waker(waker.clone());
    s.term.wake_on_changes(waker.clone());
    s.waker = Some(waker);
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = s.sidebar.poll(now, tx);
    changed |= s.term.poll();
    // The transcript follows the terminal's block unless another one is named.
    let pi_block = env("DROVX_PI_BLOCK").or_else(|| s.term.block.clone());
    if s.chat.is_none()
        && let (Some(block), Some(waker)) = (pi_block, s.waker.clone())
    {
        // Pi runs where the Rex server runs: over SSH when the server is reached that way.
        let ssh = env("REX_SERVER").and_then(|e| e.strip_prefix("ssh://").map(|h| h.trim_end_matches('/').to_owned()));
        s.chat = Some(chat::Chat::open(&block, ssh.as_deref(), waker));
        changed = true;
    }
    if let Some(chat) = &mut s.chat {
        let (version, status) = {
            let m = chat.model.lock().unwrap();
            let status = if m.alive { m.state["status"].as_str().unwrap_or("?").to_owned() } else { "not running".into() };
            (m.version, status)
        };
        if version != chat.seen {
            chat.seen = version;
            changed = true;
        }
        // The shard sees Pi only through what the host hands it.
        if status != s.told_pi {
            let _ = s.sidebar.query("setPi", [Data::from(status.as_str())]);
            s.told_pi = status;
            changed = true;
        }
    }
    changed
}

/// Keys nothing else took go to the terminal.
fn on_key(s: &mut State, ev: &KeyEvent, _: &mut Tx) -> bool {
    s.term.key(ev)
}

fn main() {
    let spec = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("drovx spike", (1440., 860.), init, view)
    };
    // Under WSLg, Rune's default frame loses the Wayland connection right after the window maps
    // ("Broken pipe"); a borderless window does not. Elsewhere, the system's frame.
    let wslg = std::path::Path::new("/mnt/wslg").exists();
    rune::App::new(spec).window_options(rune::WindowOptions { borderless: wslg, ..Default::default() }).run();
}
