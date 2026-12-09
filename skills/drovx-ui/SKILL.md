---
name: drovx-ui
description: Build or change panels ("shards") in the drovx desktop app, Leo's window of agent-written UI. Use when Leo asks for a UI, panel, dashboard, board or view "in drovx" or "in the app", or asks to change one that exists.
---

# Building drovx shards

drovx is a native window (Rust, Rune) that shows **shards**: panels written in JavaScript that you create and edit. The window watches the files and swaps in your change within milliseconds, keeping the panel's state. You never build or restart the app. Write files, check your work, done.

## Where things are

```
~/.config/drovx/shards/          ($DROVX_SHARDS overrides)
  <name>/                        one folder per panel; the folder name is the shard's name
    init.js                      required: the module that draws the panel
    shard.json                   optional: { "width": 480, "order": 10, "commands": ["python3"] }
    *.js                         more modules: require("./cards.js")
    *.py, *.sh                   helper scripts that fetch data (run through @drovx/host)
~/.config/drovx/lib/             Python modules shared by every shard's helpers (on their PYTHONPATH)
~/.local/state/drovx/logs/<name>.log    the shard's live log: console.log, errors, reload failures
```

`shard.json`: `width` in points (without it, panels share the free width), `order` (panels sort by it, then by name), `commands`: what `run` may start, each entry the start of a command line. Prefer exact entries, `["python3", "fetch.py"]` (only that script); a bare `"python3"` allows any Python code. Anything else is refused.

## The loop

1. Write or edit the files. A new folder with an `init.js` appears in the window on its own (within a second).
2. Run `drovx check <name>`. It renders the shard headless, waits for its commands to finish (up to 30 s), writes a PNG (a new file each run: read the path it prints), and prints the shard's JavaScript time and its log. Exit code 1 means errors or warnings: fix them.
3. **Look at the PNG** (read it as an image) and judge it as a designer would: alignment, spacing, hierarchy, truncation, empty space, and any character drawn as an empty box. Fix and check again.
4. Check every state with `--mock` (below), without editing the shard to provoke them.
5. Repeat until it is clean and looks good. Then tell Leo it is in the window.

```
drovx check <name> [--mock KEY=ANSWER]... [--out file.png] [--size 520x800] [--wait 3]
```

- `--mock KEY=ANSWER`: a `run` whose arguments include `KEY` does not run; it answers instead. `exit:<code>:<stderr>` (a failure), `stdout:<text>` or `@<file>` (that output, exit 0), `hang` (never answers: the loading state). For example `--mock fetch.py=exit:1:boom`, `--mock 'fetch.py=stdout:{"items": []}'`, `--mock fetch.py=hang`.
- `--wait`: seconds of the shard's own time, for timers and animations (commands are awaited for real regardless). The default size is the shard's `width` × 800. Images are at 2× scale.

A save that does not compile keeps the previous version running in the window; only the log and `check` tell you. Always check.

## A shard

```js
const ui = require("@rune/ui");
const host = require("@drovx/host");

// Module-level variables are the state. Anything that changes them (a handler, a timer, a
// finished promise) redraws the panel: there is no setState.
let items = null;      // null: loading
let error = null;
let loadedAt = 0;
let loading = false;

async function load() {
  if (loading) return;  // a second Refresh press while fetching starts nothing
  loading = true;
  try {
    const r = await host.run(["python3", "fetch.py"]);
    if (r.code !== 0) throw new Error(r.stderr.trim() || `fetch.py exited ${r.code}`);
    items = JSON.parse(r.stdout);
    error = null;
    loadedAt = Date.now();
  } catch (e) {
    error = String(e.message || e);
  } finally {
    loading = false;
  }
}

load();
setInterval(load, 5 * 60 * 1000);
setInterval(() => {}, 30 * 1000);   // redraw every 30 s so "updated 2 min ago" stays true

module.exports = {
  render(view) {
    // Must be fast and pure: no awaits, no commands. Build nodes from state only.
    return ui.col({ grow: 1, fill: "bg" }, [header(), body()]);
  },
  // Hot reload starts a fresh module: carry the data over so the panel does not flash "loading".
  saveHotState() { return { items, loadedAt }; },
  loadHotState(s) { if (s) { items = s.items; loadedAt = s.loadedAt; } },
};
```

Module code reruns on every reload, so `load()` above refetches in the background while the carried-over data stays on screen.

**When the panel redraws:** whenever any of its code runs: a handler, a timer callback, a finished promise. Nothing else redraws it, so text that depends on the clock needs a timer, even an empty one, as above.

## `@drovx/host`

| Call | Does |
| --- | --- |
| `await host.run(argv, { timeout })` | Runs `argv` (an array of strings, no shell) in the shard's folder, off the UI thread. Resolves `{ code, stdout, stderr }`; rejects if `argv[0]` is not in `shard.json`'s `commands`, cannot start, or passes `timeout` (seconds, default 60). |
| `await host.open(url)` | Opens an http(s) URL in the browser. |

That is all a shard can reach: no file system, no network, no `fetch`. Data comes from a helper script in the shard's folder that prints JSON on stdout: Python with the standard library only, or a shell script. Errors go to stderr with a non-zero exit, and the shard shows them.

**Shared code and credentials:** code more than one shard needs (logging in to a service, reading a token from the vault) goes in `~/.config/drovx/lib/` as a Python module, and helpers `import` it: that folder is on their `PYTHONPATH` (`$DROVX_LIB` names it). Look there before writing any, and move code there rather than copying it into a second shard. If nothing exists yet for a service, start from Leo's existing scripts (for example in `~/gitrepo/leo_dotfiles/dot/.config/herdr-app/mods/`). Never write a token into a file, and never print one to stdout or stderr.

## `@rune/ui`

Nodes: `ui.col(props, children)`, `ui.row(props, children)`, `ui.box(props, children)` (a plain container, children side by side; use it for shapes, single-child wrappers and `cols` grids, and `col`/`row` for everything else), `ui.text(string, props)`, `ui.rich(items, props)`, `ui.spacer()`, `ui.virtualList({...})`, `ui.each(items, key, version, build)`, `ui.hex("#rrggbb")`. A string child is text; `null`, `undefined` and `false` children are skipped, so `cond && node` works.

There are no ready-made widgets (no button, chip or card). Compose them from these nodes; that is the point: any design is possible.

**Layout** (flexbox): `w`, `h` (points, `"full"`, or `"40%"`), `minW` `maxW` `minH` `maxH`, `grow`, `shrink`, `pad`, `px` `py` `pt` `pr` `pb` `pl`, `m` `mx` `my` `mt` `mr` `mb` `ml`, `gap`, `align` (`start` `center` `end` `stretch`: cross axis), `justify` (`start` `center` `end` `between`), `center: true`, `wrap: true`, `cols: n` (equal-column grid on a box), `aspect`, `scrollY: true` / `scrollX: true` (give the scroller a bounded size: `grow: 1` inside a column that has a height), `stickBottom`.

**Paint**: `fill`, `border` + `borderWidth`, `radius`, `outline` + `outlineWidth`, `opacity`, `shadow` (`"sm"`, `"md"`, `"lg"`), `gradient` (2 to 16 colours) with `angle` / `radial`, `clip: radius`.

**Text** (`ui.text` props): `size`, `weight` (`"regular"` `"medium"` `"semibold"` `"bold"` or a number), `color`, `mono`, `tabular` (aligned digits), `lineHeight`, `tracking`, `noWrap`, `truncate: true` (one line with an ellipsis; give it `w: "full"` or `grow: 1`), `maxLines`, `selectable`, `textAlign`. `ui.rich([...])` mixes runs in one line: strings or `{ text, color, bold, weight, italic, mono, size, underline, strike, href }`.

**Interaction**: `onPress(event)` (may be `async`), `onHover`, `hover: colour` (fill on hover), `press: colour`, `pressScale: 0.98`, `cursor: "pointer"`, `help: "tooltip text"`, `disabled`, `selected`, `revealOnHover`, `hoverGroup`.

**Motion**: `key` (stable identity: required on list items for any animation to make sense), `enter` / `exit` (`"fade"`, `"scale"`, `"blur"`, `"slide-up"` `"slide-down"` `"slide-left"` `"slide-right"`, combined with spaces: `"fade slide-up"`, optional `"spring:0.4:0.2"`), `layout: true` (animates position and size changes when the list reorders or grows), `matched: "id"` (shared-element flight between two places), `loop` (`"spin:<s>"`, `"blink:<s>:<low>"`) for loading indicators (a spinning shape must be asymmetric to look like it spins, such as a ring with one coloured side; `"blink:1.2:0.4"` on skeleton bars is simpler).

**Symbols**: there is no emoji font; emoji draw as empty boxes. Geometric and typographic symbols work: `▲ ▼ ◀ ▶ ● ○ ◆ ◇ ■ □ ✓ ✔ ✗ ✘ × ✕ ★ ☆ ⚠ ⚡ ↑ ↓ ← → ↻ ⟳ ↗ … · • – — ° ± ≈ ≠ ≤ ≥ ∞ ✦ ❯ › ‹ » « ⌘ ⏎ ⌫ ⇧ ☰ ⊕ ⊖ ⊘ ◉ ◎ ⬤ ⬆ ⬇`. Anything else: check that it renders.

**Colours**: palette names that follow the dark or light theme: `bg`, `card`, `card-border`, `text`, `text-secondary`, `separator`, `hover`, `press`, `control-off`, `control-track`, `indicator`; or hex strings `"#rrggbb"` / `"#rrggbbaa"`.

**Long lists**: up to a few hundred rows, map over an array inside a `scrollY` column. Beyond that, `ui.virtualList({ count, estimatedRowHeight, version, renderRow(i), rowKey(i) })`.

An unknown prop or a wrong value is an error naming the prop and line (`unknown prop \`padding\``): `check` reports it.

## Design so it looks crafted, not default

- **Space:** a 4-point scale (4, 8, 12, 16, 24, 32). Panel padding 16 to 20; gaps between cards 8 to 12; inside a card 12 to 16.
- **Type:** titles 15 to 18 semibold, body 13 to 14, metadata 11 to 12 in `text-secondary`. Numbers, IDs and times `tabular` (and `mono` for IDs). At most three sizes per panel.
- **Surfaces:** cards `fill: "card"`, `border: "card-border"`, `borderWidth: 1`, `radius: 10`; `shadow: "sm"` at rest, a hover fill for clickable ones. Use separators (`h: 1, fill: "separator"`) rather than boxes inside boxes.
- **Colour means something:** neutral palette for structure; colour only for status (green success, amber waiting, red failure, blue information or links) as tinted chips: a background at about 15 % alpha (`"#22c55e26"`) with a bright text of the same hue (`"#4ade80"`), `radius: 6`, `px: 8`, `py: 3`, size 11 medium.
- **Every state is designed:** loading (a muted line or skeleton bars, not a blank panel), empty ("No open pull requests" with a quiet explanation), error (what failed plus a Retry). Show when the data was loaded ("updated 2 min ago") and offer a refresh.
- **A header** on every panel: title, a count, and actions on the right (`justify: "between"`).
- **Motion is quiet:** new list items `enter: "fade slide-up"` with a `key`, lists `layout: true`, clickable things `pressScale: 0.98` and a hover fill. Nothing loops except a loading indicator.
- **Long text never breaks the layout:** titles `truncate` or `maxLines: 2`; rows `w: "full"` with the flexible part `grow: 1` and `minW: 0`.
- **Clicks go somewhere:** an item that has a web page opens it with `host.open(url)`.

## Limits

- `render` and handlers have a 250 ms budget and the shard 64 MB; heavy work belongs in the helper script.
- Not available to shards yet: **text input, images, Markdown or code views, charts**. If a request needs one, say so and propose the closest thing possible today, rather than faking it (no drawn "text fields").
- One shard is one panel. Several related panels are several shards.

## Done means

- `drovx check <name>` exits 0, and you looked at the PNG.
- One check per state, each looked at: the real data, `--mock …=hang` (loading), an empty answer, and `--mock …=exit:1:…` (error).
- Nothing secret in the files, the log or the output.
- You tell Leo what the panel shows, where its data comes from, and how it refreshes.
