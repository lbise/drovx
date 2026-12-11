# Changelog

What changed in each drovx release, from the commits (`scripts/release.sh`).

## 0.2.0 (2026-12-11)

### Features

- **chat**: The agent's questions as ask cards
- **rex**: Tabs in the top bar; agents in a new tab or a split

### Maintenance

- **install**: Name install folders by git describe alone
## 0.1.0 (2026-12-11)

### Documentation

- Add Rex agent workspace research and plan
- Record decisions: Pi extension, WSL on Windows, Rune
- Add PRODUCT.md (impeccable init)
- Docs

### Maintenance

- Release workflow: install.sh, release.sh, git-cliff changelog, drovx --version, DROVX_HOME for dev builds

### Changes

- prototypes: Add pi-stream, Pi's state over one connection
- spike: Add Rune spike with Rex terminal, Pi transcript and a JS shard
- spike: Record the Arch result
- spike: Borderless only under WSLg
- app: Add drovx, a window of hot-reloaded shards, and its drovx-ui skill
- app: Own title bar and resize edges under WSLg; open links through Windows
- drovx check: --mock, fresh PNG names, shard-only output; shared lib folder; exact command entries; skill updates
- app: Themes (Herdr's, plus graphite-jade-light), settings sheet, dark/light, fonts; check warns on hard-coded colours
- app: @drovx/kit, shared components that follow the theme; skill rewritten around the kit and colour names
- Add impeccable for pi
- Settings sheet redesign: dense rows, tonal depth, accent bands; set the base look
- Settings as a built-in shard; Phosphor icons (ui.icon); kit controls
- Pick fonts at runtime; check warns on hard-coded text sizes
- Apply manual config edits and new fonts live
- Tidy the watcher loop
- Tidy the watcher loop
- Command line: drovx --help, --skill; Rune's tools under drovx dev
- Kit follows the settings sheet's look
- Add run.sh
- The agent runs inside drovx: Pi in a Rex terminal block
- drovx is a Rex client: workspaces, tabs and panes
- Fix real-keyboard shortcuts and terminal typing lag
- Workspace list and tab bar as built-in shards
- Agent skills setup: GitHub issues, default triage labels, single-context domain docs
- Shortcuts as named actions, rebindable from settings.json and the settings sheet
- Agent panes: Ctrl+Shift+A runs Pi behind an AHP agent host, shown as the chat
- Chat: the agent's work in each turn, as a work line that opens to its steps
- Agents survive disconnects: reattach with replay, status out to Rex
- Chat composer: steer, follow-up, abort, / completion, recall, saved draft
- Chat keys in the keymap: send, follow-up, stop, recall
- Implement close pane, add keymaps
- Chat: model picker and thinking cycle
- Chat: conversation menu (new, resume, fork, compact)
- Resume and fork lists: a skill call reads as its prompt; the picked row shows more

