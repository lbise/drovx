# Rune spike

Throwaway. One window answering whether [Rune](https://github.com/anomalyco/rune) can carry the app before committing to it (GPUI with gpui-shell is the fallback; see `docs/research/rex-agent-workspace-app.md`).

- **Left:** a sidebar *shard*, `shards/sidebar/init.js`: JavaScript run by PsychoScript, hot reloaded. It sees Pi only through `setPi`, which the host calls.
- **Middle:** a live Rex terminal through rex-rune's library (`HostConnection`, frames of cells), drawn by `src/term.rs` (a simplified grid; the real app would copy rex-rune's `src/app/term.rs`). Keys go through `src/keys.rs`, copied from rex-rune.
- **Right:** the transcript of the Pi in that block, from `prototypes/pi-stream/reader.mjs`, drawn with rune-kit's Markdown, with a reply box.

```sh
cargo build -p rune-spike
DROVX_SESSION=<rex session label or id> ./target/debug/rune-spike                       # window
DROVX_SESSION=… ./target/debug/rune-spike --snap out.png --size 1440x860 --at 4          # headless PNG
DROVX_SESSION=… ./target/debug/rune-spike --tree tree.json --at 4                        # element tree
```

Settings are environment variables because Rune's tooling owns the command line: `REX_SERVER`, `DROVX_SESSION`, `DROVX_BLOCK`, `DROVX_PI_BLOCK`.

## Pins

The spike and app share the [workspace's](../../Cargo.toml) direct upstream Rune pins and registry patches. See [ADR 0003](../../docs/adr/0003-rune-for-the-ui-with-javascript-shards.md#updating-rune) for upgrades. The original spike used rex-rune `59d37c34` (0.16.5) without its `ui` feature and its patched Rune at `80b1b01f`. `Cargo.lock` started from rex-rune's, plus `idna_adapter` 1.1.0 for PsychoScript. Toolchain: Rust 1.99.1, Zig 0.17.1 (Ghostty's VT library).

## Results (2026-12-08, WSL Ubuntu 24.04 under WSLg, CPU rendering through lavapipe)

| Criterion | Result |
| --- | --- |
| Live Rex terminal pane | **Pass.** Pi's TUI, in colour, from a Rex 1.0.2 server; typing reaches it. Nerd Font icons show as boxes (font fallback not set up). |
| Transcript: Markdown, code, diff, Mermaid | **Pass.** Syntax-highlighted code, tinted `diff` fence, native Mermaid flowchart, tables; streaming text while Pi writes. All built into rune-kit (`markdown`, `mermaid` features). |
| Shard hot reload | **Pass.** Reload in about 1 ms; a broken save keeps the running shard; state survives reloads (`saveHotState` / `loadHotState`). |
| Shard sandbox | **Pass.** Endless loop stopped at 250 ms, 64 MB heap cap, `require("fs")` not found, `require` outside the shard folder refused. A shard that fails to start falls back to the Rust "safe mode" sidebar; one that fails while drawing shows PsychoScript's error card with Reload. |
| Headless render and tree | **Pass.** `--snap` PNG and `--tree` JSON (223 elements with role, rect, colours, text) with no display. |
| Runs under WSLg | **Pass, borderless only.** With Rune's default window frame, WSLg's compositor drops the Wayland connection right after the window maps ("Broken pipe"); X11 works. A borderless window works, so the spike is borderless under WSLg only (`/mnt/wslg` exists) and keeps the system's frame elsewhere. Idle CPU 0 %; Leo found scrolling and typing smooth enough. |
| Runs on Arch | **Pass** (Leo, 2026-12-08). Builds; native Wayland window on the RTX 3080 through Vulkan; Pi's TUI live in the terminal pane. The chat pane stayed at "not running", most likely setup: that Rex predates `--submit` (and maybe `REX_BLOCK`), or `leo_dotfiles` was not pulled. Not checked further: the chat path is Node and files, the same as on Ubuntu. |
| Over SSH | **Not tested** (no sshd in WSL). |

## Findings

- **Luau is gone.** Rune replaced `rune-luau` with `rune-psychoscript` (pure-Rust JavaScript) on 2026-12-02 (`7e6567fd`). Same properties (sandbox, limits, hot reload that keeps the running VM), and shards are JavaScript like Herdr's mods.
- **Build cost.** Cold build about 15 minutes, almost all of it Ghostty under Zig; then 4 s for spike changes, 3 minutes after a Rune feature change.
- **Control of the block.** The spike takes control of its terminal block and resizes it to its pane, which changes the size for every other client of that block. The real app should only take control on focus, as rex-rune does.
- **`--settle` races** the app's own asynchronous start (the Pi reader); use `--at <seconds>` for snapshots.
- **To report upstream:** Rune's default (client-side decorated) window under WSLg.
