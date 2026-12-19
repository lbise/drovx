# Rune for the UI, with PsychoScript (JavaScript) shards

The app is a native Rust app on [Rune](https://github.com/anomalyco/rune), built on rex-rune's UI-free library for Rex, and its agent-editable parts (*shards*) are JavaScript run by Rune's PsychoScript: one sandboxed VM per shard, a 250 ms time budget per call, a 64 MB heap, `require` confined to the shard's folder plus modules the host registers, and hot reload that keeps the running VM when new code fails. The spike in `spike/rune/` passed every check it ran on WSL (live Rex terminal, transcript with code, diff and native Mermaid, shard hot reload and sandbox, safe mode, headless PNG and element tree).

## Considered options

- **GPUI with gpui-shell (QuickJS mods) and libghostty**, the stack of Leo's Herdr: proven by Herdr and would reuse the pi-chat mod more directly, but gpui-shell is a feasibility baseline, and rex-rune (sessions, splits, SSH, install, terminal) already exists on Rune.
- **Rune with Luau shards**, as the research doc planned: Rune dropped Luau for PsychoScript on 2026-12-02 (`7e6567fd`).

## Consequences

- Pin Rune directly from `anomalyco/rune`, independently of rex-rune. The spike originally copied rex-rune's patches, including its modified `rune` crate. We disable rex-rune's UI, so there is no need to wait for a Rex release to update Rune. Keep the separate Rex protocol, Ghostty and Linux fontconfig fixes.
- Under WSLg the window is borderless (Rune's default frame loses its Wayland connection there), so the app needs its own drag and resize handling for WSL; elsewhere it keeps the system's frame.
- Building needs Rust 1.99 and Zig 0.17 (Ghostty's VT library); a cold build takes about 15 minutes.
- Herdr's JavaScript mods are a design reference; their UI calls (gpui-kit) do not carry over, their logic largely can.

## Updating Rune

Every Monday the [upstream check](../../.github/workflows/rune-upstream.yml) compares our pin with Rune's `dev` branch. It opens one review issue, not an automatic upgrade. If an update is blocked, record why there and revisit it the next week.

1. Review upstream changes, especially breaking changes and toolchain requirements. Choose a full commit SHA. In the root `Cargo.toml`, replace every occurrence of the old Rune SHA (printed by `python3 scripts/rune-rev.py`). Compare upstream's `[patch.crates-io]` with ours and mirror any additions or removals.
2. Run `cargo check --workspace --all-targets` to refresh `Cargo.lock`. Review the diff and any unused patches. Run `python3 scripts/rune-rev.py`, `cargo test --workspace --locked` and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
3. Smoke-test the native window (drag, double-click and resize on WSLg), clipboard, terminal input and shard hot reload. Recheck [Linux session-bus loss (#59)](https://github.com/lbise/drovx/issues/59) with a private bus: the window can exit on disconnect without Rex’s GSettings guard. Land the manifest and lockfile together, separately from Rex upgrades.
