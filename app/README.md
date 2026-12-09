# drovx

A window of **shards**: panels an agent writes in JavaScript (PsychoScript, on Rune) and the window hot-reloads in place. How to write one is the agent's skill, [`skills/drovx-ui/SKILL.md`](../skills/drovx-ui/SKILL.md).

```sh
cargo build -p drovx
ln -sf "$PWD/target/debug/drovx" ~/.local/bin/drovx                          # the agent runs `drovx check`
ln -sfn "$PWD/skills/drovx-ui" ~/.agents/skills/drovx-ui                     # the skill
drovx                                                                        # the window
drovx check <shard>                                                          # headless PNG + log
```

- Shards: `~/.config/drovx/shards/<name>/init.js` (`DROVX_SHARDS` overrides). New folders appear within a second; edits reload in about a millisecond, and a broken save keeps the running version.
- `shard.json`: `width`, `order`, `commands` (what `@drovx/host`'s `run` may start).
- `@drovx/host`: `run(argv)` runs a command in the shard's folder off the UI thread; `open(url)` opens the browser.
- Logs: `~/.local/state/drovx/logs/<shard>.log`.
- `drovx check` waits, in real time, for the commands a shard starts (Rune's headless clock is simulated), then snapshots.
