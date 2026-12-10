# drovx

A window of **shards**: panels an agent writes in JavaScript (PsychoScript, on Rune) and the window hot-reloads in place. How to write one is the agent's skill, [`skills/drovx-ui/SKILL.md`](../skills/drovx-ui/SKILL.md).

```sh
cargo build -p drovx
ln -sf "$PWD/target/debug/drovx" ~/.local/bin/drovx                          # the agent runs `drovx check`
ln -sfn "$PWD/skills/drovx-ui" ~/.agents/skills/drovx-ui                     # the skill (or: drovx --skill)
drovx                                                                        # the window
drovx check <shard>                                                          # headless PNG + log
drovx --skill                                                                # print the agent skill
drovx dev --snap x.png --size 1280x800 --at 2                                # Rune's developer tools
```

`drovx --help` lists the commands. `drovx --skill` prints the skill built into the binary, for an
agent on a machine without this repository: `drovx --skill > ~/.agents/skills/drovx-ui/SKILL.md`.
`drovx dev` hands its arguments to Rune's tooling: `--snap` (headless PNG of the whole window;
`DROVX_OPEN_SETTINGS=1` opens the settings sheet first), `--script clicks.json` (replays clicks and
keys), `--realtime`, `--tree`, and more (`drovx dev --help`).

- Rex: drovx is a Rex client (`src/rex/`). It connects to the local Rex server (started by `rex` when needed) and creates and starts nothing itself. The left column lists your workspaces (Rex sessions); the one on screen shows its tab (a strip appears with two tabs or more) as panes (terminal blocks), each with the server's default shell. Shortcuts are rex-rune's defaults: Ctrl+Shift+N new workspace, Ctrl+Shift+T new tab, Ctrl+Shift+D split right, Ctrl+Alt+D split down, Ctrl+Alt+arrows focus a neighbour, Ctrl+Shift+Enter zoom, Ctrl+Shift+W close the pane (Enter confirms, Esc keeps), Ctrl+Tab / Ctrl+PageUp/PageDown change tab, Ctrl+Shift+C / V copy and paste, Shift+PageUp/PageDown scroll. Other keys go to the focused pane. The workspace list and the tab strip are built-in shards (`app/shards/workspaces/`, `app/shards/tabs/`): they read the client through `@drovx/app` (`rex()`, `showWorkspace`, `newTab`, ...) and redraw only when a workspace or tab changes. If one fails to load or its `render` throws, a plain list stands in for it, so you can still switch; the panes and shortcuts stay in Rust. Drag selects; a divider drags to resize; the wheel scrolls or goes to the program. Terminals follow the theme, the code font and the text size; Nerd Font icons come from the bundled Symbols Nerd Font (`app/fonts/`, MIT). The terminal pane (`src/rex/term.rs`, with sprites and keys) is copied from rex-rune (MIT, `src/rex/LICENSE`).
- Look: `~/.config/drovx/settings.json` (mode dark/light/system, `theme_dark`, `theme_light`, `ui_font`, `mono_font`, `font_size`), edited from the settings sheet (the gear in the top bar, or Ctrl+,). The sheet is the built-in shard `app/shards/settings/` (it gets `@drovx/app`; a debug build runs it from the repo, so editing it hot-reloads). Icons are Phosphor's (`app/icons/`, `ui.icon`). Themes ship in `app/themes/` (Leo's Herdr themes, graphite-jade and graphite-jade-light by default); more in `~/.config/drovx/themes/`. Shards use colour names (`theme.rs` `TOKENS`); `drovx check` warns on hex colours and numeric text sizes. Every change applies at once, with no reload: from the sheet, or by hand (`settings.json`, a theme file added or edited, the kit), seen within a quarter of a second; a `settings.json` that does not parse is ignored until it does. Fonts installed while drovx runs show up in the pickers within 2 s and can be used right away.
- Kit: `@drovx/kit` (`app/kit/kit.js`, copied to `~/.config/drovx/kit/kit.js` on first start and loaded from there): the shared components every shard builds from. Editing it restyles every panel.
- Fonts: Mona Sans and JetBrains Mono when installed (else the bundled Inter and the system monospace).
- Shards: `~/.config/drovx/shards/<name>/init.js` (`DROVX_SHARDS` overrides). New folders appear within a second; edits reload in about a millisecond, and a broken save keeps the running version.
- `shard.json`: `width`, `order`, `commands` (what `@drovx/host`'s `run` may start).
- `@drovx/host`: `run(argv)` runs a command in the shard's folder off the UI thread; `open(url)` opens the browser.
- Logs: `~/.local/state/drovx/logs/<shard>.log`.
- `drovx check` waits, in real time, for the commands a shard starts (Rune's headless clock is simulated), then snapshots.
