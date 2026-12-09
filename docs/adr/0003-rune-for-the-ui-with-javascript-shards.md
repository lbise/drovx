# Rune for the UI, with PsychoScript (JavaScript) shards

The app is a native Rust app on [Rune](https://github.com/anomalyco/rune), built on rex-rune's UI-free library for Rex, and its agent-editable parts (*shards*) are JavaScript run by Rune's PsychoScript: one sandboxed VM per shard, a 250 ms time budget per call, a 64 MB heap, `require` confined to the shard's folder plus modules the host registers, and hot reload that keeps the running VM when new code fails. The spike in `spike/rune/` passed every check it ran on WSL (live Rex terminal, transcript with code, diff and native Mermaid, shard hot reload and sandbox, safe mode, headless PNG and element tree).

## Considered options

- **GPUI with gpui-shell (QuickJS mods) and libghostty**, the stack of Leo's Herdr: proven by Herdr and would reuse the pi-chat mod more directly, but gpui-shell is a feasibility baseline, and rex-rune (sessions, splits, SSH, install, terminal) already exists on Rune.
- **Rune with Luau shards**, as the research doc planned: Rune dropped Luau for PsychoScript on 2026-12-02 (`7e6567fd`).

## Consequences

- Rune is pre-release and pinned by git revision; the app follows the revision rex-rune pins and repeats its `[patch]` table.
- Under WSLg the window is borderless (Rune's default frame loses its Wayland connection there), so the app needs its own drag and resize handling for WSL; elsewhere it keeps the system's frame.
- Building needs Rust 1.99 and Zig 0.17 (Ghostty's VT library); a cold build takes about 15 minutes.
- Herdr's JavaScript mods are a design reference; their UI calls (gpui-kit) do not carry over, their logic largely can.
