# drovx

A window of **shards**: panels an agent writes in JavaScript (PsychoScript, on Rune) and the window hot-reloads in place. How to write one is the agent's skill, [`skills/drovx-ui/SKILL.md`](../skills/drovx-ui/SKILL.md).

```sh
cargo build -p drovx
ln -sf "$PWD/target/debug/drovx" ~/.local/bin/drovx                          # the agent runs `drovx check`
ln -sfn "$PWD/skills/drovx-ui" ~/.agents/skills/drovx-ui                     # the skill
drovx                                                                        # the window
drovx check <shard>                                                          # headless PNG + log
```

- Look: `~/.config/drovx/settings.json` (mode dark/light/system, `theme_dark`, `theme_light`, `ui_font`, `mono_font`, `font_size`), edited from the settings sheet (the gear in the top bar, or Ctrl+,). The sheet is the built-in shard `app/shards/settings/` (it gets `@drovx/app`; a debug build runs it from the repo, so editing it hot-reloads). Icons are Phosphor's (`app/icons/`, `ui.icon`). Themes ship in `app/themes/` (Leo's Herdr themes, graphite-jade and graphite-jade-light by default); more in `~/.config/drovx/themes/`. Shards use colour names (`theme.rs` `TOKENS`); `drovx check` warns on hex colours and numeric text sizes. Every change applies at once, with no reload: from the sheet, or by hand (`settings.json`, a theme file added or edited, the kit), seen within a quarter of a second; a `settings.json` that does not parse is ignored until it does. Fonts installed while drovx runs show up in the pickers within 2 s and can be used right away.
- Kit: `@drovx/kit` (`app/kit/kit.js`, copied to `~/.config/drovx/kit/kit.js` on first start and loaded from there): the shared components every shard builds from. Editing it restyles every panel.
- Fonts: Mona Sans and JetBrains Mono when installed (else the bundled Inter and the system monospace).
- Shards: `~/.config/drovx/shards/<name>/init.js` (`DROVX_SHARDS` overrides). New folders appear within a second; edits reload in about a millisecond, and a broken save keeps the running version.
- `shard.json`: `width`, `order`, `commands` (what `@drovx/host`'s `run` may start).
- `@drovx/host`: `run(argv)` runs a command in the shard's folder off the UI thread; `open(url)` opens the browser.
- Logs: `~/.local/state/drovx/logs/<shard>.log`.
- `drovx check` waits, in real time, for the commands a shard starts (Rune's headless clock is simulated), then snapshots.
