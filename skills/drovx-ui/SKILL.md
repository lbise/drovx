---
name: drovx-ui
description: Build or change panels ("shards") in the drovx desktop app, Leo's window of agent-written UI. Use when Leo asks for a UI, panel, dashboard, board or view "in drovx" or "in the app", or asks to change one that exists, or drovx's shared kit. Also when Leo wants a web page (an HTML report, a prototype, a local server) shown in drovx, or when you need to see what his drovx window shows right now.
---

# Building drovx shards

drovx is a native window (Rust, Rune) that shows **shards**: panels written in JavaScript that you create and edit. The window watches the files and swaps in your change within milliseconds, keeping the panel's state. You never build or restart the app. Write files, check your work, done.

Every panel must look like part of the same app, in every theme, dark and light. So: **build from `@drovx/kit`**, and **use colour names, never hex**. Leo picks the theme, dark or light, and the text size in drovx's settings; a shard that follows these two rules follows the settings with no work.

## Where things are

```
~/.config/drovx/
  shards/<name>/          one folder per panel; the folder name is the shard's name
    init.js               required: the module that draws the panel
    shard.json            optional: { "width": 480, "order": 10, "commands": [["python3", "fetch.py"]] }
    *.js                  more modules: require("./cards.js")
    *.py, *.sh            helper scripts that fetch data (run through @drovx/host)
  kit/kit.js              @drovx/kit: the shared components (edit with care: every panel uses it)
  lib/                    Python modules shared by every shard's helpers (on their PYTHONPATH)
  settings.json           Leo's settings (mode, themes, fonts, text size, and `keys`: his rebound
                          shortcuts, e.g. "keys": { "pane.zoom": "ctrl+alt+z" }): do not edit unless asked
  themes/<name>.json      extra themes (Leo's; the built-in ones ship with drovx)
~/.local/state/drovx/logs/<name>.log    a shard's live log: console.log, errors, reload failures
```

**Placement in `shard.json`** (both fields optional and independent):

- `"placements": ["tab", "sidebar"]` is the default. Use `"placements": ["tab"]` for a wide report that cannot fit beside the panes. Tab-only overrides even a saved pin. All shards support tabs.
- `"initialPlacement": "tab"` (default) opens a background tab on first discovery. Use `"initialPlacement": "sidebar"` to request a pin. It won't replace a selected pin or reopen a hidden sidebar. Write `shard.json` **before** creating `init.js`: later changes to the initial placement never override Leo's choice, including closed.
- `width` is the preferred sidebar width in points (default 480, capped at half the work area); tabs get the whole work area. `order` sorts shards, then by folder name. Neither implies a pin. Check both sizes for a shard that supports both.
- Leader O opens the shard picker, including closed shards. Leader I pins a tab; Leader W switches pins; Leader B toggles the sidebar; Leader T moves a pin to a tab. The same live view moves. The arrangement is shared across workspaces and saved in `settings.json`.

`commands`: what `run` may start, each entry the start of a command line. Use exact entries, `["python3", "fetch.py"]` (only that script); a bare `"python3"` would allow any Python code. Anything else is refused.

## The loop

1. Write or edit the files. A new folder with an `init.js` appears in the shard picker on its own (within a second).
2. Run `drovx check <name>`. It renders the shard headless, waits for its commands to finish (up to 30 s), writes a PNG (a new file each run: read the path it prints), and prints the shard's JavaScript time and its log. Exit code 1 means errors or warnings, including hard-coded colours and text sizes: fix them.
3. **Look at the PNG** (read it as an image) and judge it as a designer would: alignment, spacing, hierarchy, truncation, empty space, and any character drawn as an empty box. Fix and check again.
4. Check every state with `--mock` (below), and the light theme with `--mode light`, without editing the shard to provoke them.
5. Repeat until it is clean and looks good. Then tell Leo it is in the window.

```
drovx check <name> [--mock KEY=ANSWER]... [--mode dark|light] [--out file.png] [--size 520x800] [--wait 3]
```

- `--mock KEY=ANSWER`: a `run` whose arguments include `KEY` does not run; it answers instead. `exit:<code>:<stderr>` (a failure), `stdout:<text>` or `@<file>` (that output, exit 0), `hang` (never answers: the loading state). For example `--mock fetch.py=exit:1:boom`, `--mock 'fetch.py=stdout:{"items": []}'`, `--mock fetch.py=hang`.
- `--mode`: render in the dark or the light theme (default: Leo's current mode).
- `--wait`: seconds of the shard's own time, for timers and animations (commands are awaited for real regardless). The default size is the shard's `width` × 800. Images are at 2× scale.

A save that does not compile keeps the previous version running in the window; only the log and `check` tell you. Always check.

## A shard

```js
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const host = require("@drovx/host");

// Loads now, every 5 min, and on Refresh; a second Refresh while loading does nothing.
const prs = kit.resource(() => kit.runJSON(["python3", "fetch.py"]), { every: 5 * 60 * 1000 });

function prCard(pr) {
  return kit.card({ key: pr.url, help: pr.url, onPress: () => host.open(pr.url) }, [
    kit.body(pr.title, { weight: "medium", maxLines: 2, w: "full" }),
    ui.row({ w: "full", gap: 8, align: "center" }, [
      kit.meta(`${pr.repo} #${pr.number}`, { mono: true, truncate: true, grow: 1, minW: 0 }),
      pr.draft && kit.chip("draft", "warning"),
      kit.meta(kit.ago(Date.parse(pr.updated))),
    ]),
  ]);
}

module.exports = {
  render() {
    const d = prs.data;
    return kit.panel({ title: "Pull requests", count: d ? d.mine.length : null, resource: prs }, [
      kit.states(prs, (data) => kit.section("Mine", data.mine.length, data.mine.map(prCard), "No open pull requests."),
        { failed: "Could not load pull requests" }),
    ]);
  },
  // Hot reload (and a theme change) starts a fresh module: carry the data over so nothing flashes.
  saveHotState() { return { prs: prs.save() }; },
  loadHotState(s) { prs.restore(s && s.prs); },
};
```

Module-level variables are the state. **The panel redraws whenever any of its code runs**: a handler, a timer callback, a finished promise; nothing else redraws it. The kit runs a 30-second timer, so `kit.ago(...)` texts stay current.

## `@drovx/kit`

Data:

| Call | Gives |
| --- | --- |
| `kit.resource(load, { every })` | `{ data, error, loading, loadedAt, reload(), save(), restore(s) }`. `load` is async and returns the data; loads at once, then every `every` ms. |
| `kit.runJSON(argv, { timeout })` | Runs a command (as `host.run`) and parses its stdout as JSON; throws with its stderr if it fails. |
| `kit.ago(ms)` | "just now", "5 min ago", "3 h ago", "12 d ago". |
| `kit.status(resource)` | `{ text, tone }`: "updated 2 min ago", "loading…", "refresh failed: …". |

Layout and states:

| Call | Draws |
| --- | --- |
| `kit.panel({ title, count, resource, status, actions }, children)` | The whole panel: a one-row header (title, count, status line, actions; a hairline under it) over a scrolling body. With `resource` and no `actions`, a refresh icon button that spins while loading. Actions are usually `kit.iconButton`s. |
| `kit.header({ title, count, resource, status, actions })` | Just the header, for a panel laid out differently. |
| `kit.states(resource, render, { failed, empty, hint, isEmpty, rows })` | The failure card (with Retry), skeleton bars while loading, the empty state (an empty array by default, or `isEmpty(data)`), else `render(data)`. |
| `kit.section(label, count, children, emptyText)` | A labelled group of items. |
| `kit.card({ key, onPress, help, ...props }, children)` | A card. `onPress` makes it clickable (hover, press, pointer). |
| `kit.chip(text, tone)` | A status pill. Tones: `neutral`, `accent`, `success`, `warning`, `danger`, `info`. |
| `kit.button(label, onPress, { tone, busy, disabled, key })` | A button. Tones: `default`, `primary`, `danger`. `busy`: true or the label while busy. |
| `kit.skeleton(n, height)`, `kit.empty(title, hint)`, `kit.failure(title, message, onRetry)` | The states on their own. |
| `kit.icon(name, { size, color, weight, spin })` | A Phosphor icon by its name at https://phosphoricons.com (`"gear-six"`, `"git-pull-request"`, `"warning-circle"`). Weights: `regular` (default), `light`, `bold`, `fill` (for a picked or active state). Colour default `muted`. `spin`: seconds per turn; `kit.icon("circle-notch", { spin: 1 })` is a spinner. |
| `kit.iconButton(name, onPress, { help, active, busy, size, key })` | A square button holding an icon. Always give `help` (what it does, and its key). `busy`: the icon spins and presses do nothing. |
| `kit.item({ key, picked, onPress, help }, children)` | A full-width list row (`kit.ROW` high) that is picked or opened: hover, and a picked one is raised with an accent band on its left edge. Children sit in a row. |
| `kit.field(name, control)` | A setting: its name on the left, its control on the right. |
| `kit.segmented(choices, value, onChange)` | Picks one of a few: `choices` are strings or `{ value, label }`. |
| `kit.stepper(value, onChange, { min, max, step })` | − value +. |
| `kit.rule({ vertical })` | A hairline. |
| `kit.title(text, props)`, `kit.body(...)`, `kit.meta(...)`, `kit.label(...)` | Text at the theme's sizes: panel title, body, small muted metadata, small capitalised group label. |
| `kit.size` | The theme's text sizes `{ xs, sm, md, lg, xl }`, for text the helpers do not cover. |
| `kit.ROW`, `kit.CONTROL`, `kit.PAD` | A list row's and a control's height, and the side padding of panels and rows. |

**Use the kit first.** When a panel needs something the kit lacks, build it from `@rune/ui` in the shard. If it is generally useful (a second panel would want it too), add it to `~/.config/drovx/kit/kit.js` instead, with a doc comment like the others. Rules for the kit: colour names and `kit.size` only; never break an existing call's arguments; after editing it, `drovx check` every shard in `~/.config/drovx/shards/`, since every panel restyles with it. A kit that does not compile is not loaded (panels keep the previous one) and every shard's log says why.

## `@drovx/host`

| Call | Does |
| --- | --- |
| `await host.run(argv, { timeout })` | Runs `argv` (an array of strings, no shell) in the shard's folder, off the UI thread. Resolves `{ code, stdout, stderr }`; rejects if `argv` does not start with an entry of `shard.json`'s `commands`, cannot start, or passes `timeout` (seconds, default 60). |
| `await host.open(url)` | Opens an http(s) URL in the browser. |

That is all a shard can reach: no file system, no network, no `fetch`. Data comes from a helper script in the shard's folder that prints JSON on stdout: Python with the standard library only, or a shell script. Errors go to stderr with a non-zero exit, and the shard shows them.

**Shared code and credentials:** code more than one shard needs (logging in to a service, reading a token from the vault) goes in `~/.config/drovx/lib/` as a Python module, and helpers `import` it: that folder is on their `PYTHONPATH` (`$DROVX_LIB` names it). Look there before writing any, and move code there rather than copying it into a second shard. If nothing exists yet for a service, start from Leo's existing scripts (for example in `~/gitrepo/leo_dotfiles/dot/.config/herdr-app/mods/`). Never write a token into a file, and never print one to stdout or stderr.

## `@drovx/theme`

`require("@drovx/theme")`: `{ name, dark, fontSize, size: { xs, sm, md, lg, xl }, colors: [...names] }`. Rarely needed: colour names and the kit already follow the theme.

## Colours

Names only; `check` warns on any `"#…"` colour or `ui.hex(...)`. Each name resolves in the theme Leo picked, dark or light:

- **Grounds:** `canvas` (the panel), `card` (cards), `surface` (controls, wells), `raised` (on top of surface), `popover`, `chrome`.
- **States:** `hover`, `selected`, `border`, `input`.
- **Text:** `text`, `muted` (secondary), `dim` (tertiary).
- **Meaning:** `accent` (and `accent-text` on it), `success`, `warning`, `danger`, `info`; each with a tint `accent-bg`, `success-bg`, `warning-bg`, `danger-bg`, `info-bg` for chip and banner grounds.
- **Hues** (for charts and categories): `red`, `green`, `yellow`, `blue`, `violet`, `cyan`.

## `@rune/ui`, for what the kit does not cover

Nodes: `ui.col(props, children)`, `ui.row(props, children)`, `ui.box(props, children)` (a plain container, children side by side; use it for shapes, single-child wrappers and `cols` grids, and `col`/`row` for everything else), `ui.text(string, props)`, `ui.rich(items, props)`, `ui.spacer()`, `ui.virtualList({...})`, `ui.each(items, key, version, build)`. A string child is text; `null`, `undefined` and `false` children are skipped, so `cond && node` works.

**Layout** (flexbox): `w`, `h` (points, `"full"`, or `"40%"`), `minW` `maxW` `minH` `maxH`, `grow`, `shrink`, `pad`, `px` `py` `pt` `pr` `pb` `pl`, `m` `mx` `my` `mt` `mr` `mb` `ml`, `gap`, `align` (`start` `center` `end` `stretch`: cross axis), `justify` (`start` `center` `end` `between`), `center: true`, `wrap: true`, `cols: n` (equal-column grid on a box), `aspect`, `scrollY: true` / `scrollX: true` (give the scroller a bounded size: `grow: 1` and `minH: 0` inside a column that has a height), `stickBottom`.

**Paint**: `fill`, `border` + `borderWidth`, `radius`, `outline` + `outlineWidth`, `opacity`, `shadow` (exists, but drovx does not use shadows), `gradient` (2 to 16 colour names) with `angle` / `radial`, `clip: radius`.

**Text** (`ui.text` props): `size` (prefer `kit.size.*`), `weight` (`"regular"` `"medium"` `"semibold"` `"bold"` or a number), `color`, `mono`, `tabular` (aligned digits), `lineHeight`, `tracking`, `noWrap`, `truncate: true` (one line with an ellipsis; give it `w: "full"` or `grow: 1`), `maxLines`, `selectable`, `textAlign`. `ui.rich([...])` mixes runs in one line: strings or `{ text, color, bold, weight, italic, mono, size, underline, strike, href }`.

**Interaction**: `onPress(event)` (may be `async`), `onHover`, `hover: colour` (fill on hover), `press: colour`, `pressScale: 0.98`, `cursor: "pointer"`, `help: "tooltip text"`, `disabled`, `selected`, `revealOnHover`, `hoverGroup`.

**Motion**: `key` (stable identity: required on list items for any animation to make sense), `enter` / `exit` (`"fade"`, `"scale"`, `"blur"`, `"slide-up"` `"slide-down"` `"slide-left"` `"slide-right"`, combined with spaces: `"fade slide-up"`, optional `"spring:0.4:0.2"`), `layout: true` (animates position and size changes when the list reorders or grows), `matched: "id"` (shared-element flight between two places), `loop` (`"spin:<s>"`, `"blink:<s>:<low>"`; a box's `spin` does not turn an icon inside it: give the icon `spin`).

**Markdown**: `ui.markdown(source, { streaming, selectable })` draws Markdown in the theme and Leo's fonts and text size: headings, lists, tables, links, code fences with highlighting, ```` ```diff ```` fences, and ```` ```mermaid ```` diagrams. Text is selectable unless `selectable: false`. Pass `streaming: true` while the source is still arriving (an unfinished table row or fence draws as what it is about to become). Give it `key` in a list.

**Text input**: `ui.input({ key, value, placeholder, label, onChange, onSubmit, keys, onKey, disabled })` is a multi-line text field, controlled: it shows `value`; each edit calls `onChange(e)` with the text in `e.value` (keep it in your state, or the field snaps back); Enter calls `onSubmit(e)`, Shift+Enter breaks the line. To handle keys yourself while it has focus, list them in `keys`, spelled as `settings.json`'s `keys` spells chords (`"enter"`, `"alt+enter"`, `"escape"`, `"up"`, `"tab"`, `"ctrl+k"`): each calls `onKey(e)` with `e.chord` (as you listed it) and `e.value` instead of what the field would do. Compute `keys` in `render` to take a key only when it means something (Up only in an empty field, say). `newlineOnEnter: true` makes plain Enter break the line (Ctrl+Enter submits). `key` is required and must be unique in the window (prefix it with your shard's name). `label` names it for screen readers (default: the placeholder). It has no frame: wrap it in a `ui.box` with `fill: "surface"`, a `border` and padding. Keep the field's ancestors keyed when siblings above it come and go, or it loses the focus.

```js
let draft = "";
ui.box({ key: "field", w: "full", fill: "surface", border: "border", borderWidth: 1, radius: 6, px: 10, py: 8 }, [
  ui.input({ key: "notes:draft", value: draft, placeholder: "Add a note", onChange: (e) => { draft = e.value; }, onSubmit: (e) => { save(e.value); draft = ""; } }),
]);
```

**Charts**: `ui.chart({ kind, data, color, label, w, h })` draws one series in array order. Use `"line"` for a trend, `"bar"` for comparisons from zero (negative values go below it), or `"sparkline"` for a small trend without axes. `color` is a theme name (default `"blue"`), never hex. Give the chart a descriptive `label` for screen readers.

Pass finite numbers or `{ label, value }` points. Hover a column for its label (otherwise its position, starting at 1) and value. Up to eight labelled points also show their labels below the plot. An empty array shows “No data”. Aggregate longer series in the helper first (maximum 1024 points). The chart label and all point labels together may use up to 64 KiB of UTF-8 text; repeated labels count each time.

Width defaults to `"full"`, height to 144 points (32 for a sparkline); use the usual layout props to change them. Line and bar charts reserve a minimum height for two axis ticks and any printed labels.

```js
const ui = require("@rune/ui");
const kit = require("@drovx/kit");

const data = [
  { label: "Mon", value: 18 }, { label: "Tue", value: 11 },
  { label: "Wed", value: 15 }, { label: "Thu", value: 9 },
  { label: "Fri", value: 12 },
];

module.exports = {
  render() {
    return kit.panel({ title: "Build times (min)" }, [
      ui.chart({ kind: "line", data, label: "Build minutes by day" }),
      ui.chart({ kind: "bar", data, color: "violet", label: "Build minutes by day" }),
      ui.chart({ kind: "sparkline", data, w: 120, h: 28, label: "Build times" }),
    ]);
  },
};
```

**Images**: `ui.image({ src, label, maxW, maxH, radius, key })` draws a picture (PNG, JPEG, GIF, WebP, BMP, SVG). `src` is a `data:` URL (`data:image/png;base64,...`) or the absolute path of a file (a helper script can download one and print its path). It is as wide as its container allows, up to its own size in points or `maxW`, at its own aspect ratio, and no taller than `maxH` (default 480). `label` describes it for screen readers. A picture that cannot be read draws a short note saying why. Decoding happens once per picture; give it `key` in a list.

```js
ui.image({ key: "chart", src: `data:image/png;base64,${d.png}`, label: "Build times this week", maxW: 480, radius: 6 });
```

**Icons**: `ui.icon(name, { size, color, weight })` (or `kit.icon`) draws any Phosphor icon; an unknown name is an error that lists close names. Prefer an icon to a symbol character.

**Symbols**: there is no emoji font; emoji draw as empty boxes. Geometric and typographic symbols work: `▲ ▼ ◀ ▶ ● ○ ◆ ◇ ■ □ ✓ ✔ ✗ ✘ × ✕ ★ ☆ ⚠ ⚡ ↑ ↓ ← → ↻ ⟳ ↗ … · • – — ° ± ≈ ≠ ≤ ≥ ∞ ✦ ❯ › ‹ » « ⌘ ⏎ ⌫ ⇧ ☰ ⊕ ⊖ ⊘ ◉ ◎ ⬤ ⬆ ⬇`. Anything else: check that it renders.

**Long lists**: up to a few hundred rows, map over an array inside the panel. Beyond that, `ui.virtualList({ count, estimatedRowHeight, version, renderRow(i), rowKey(i) })`.

An unknown prop or a wrong value is an error naming the prop and line (`unknown prop \`padding\``): `check` reports it.

## Design

The kit carries most of the design; these are the rules it follows, for anything you build beside it:

- **Type:** two sizes, body (`kit.size.md`) and small (`kit.size.xs`); rank by weight (semibold for titles, medium for item titles), case (small capitals for group labels) and colour (`text`, `muted`, `dim`), not by bigger text. Sizes only from `kit.size` (they follow Leo's text size setting; `check` warns on numbers); fonts are Leo's choice, never the shard's. Numbers, IDs and times `tabular` (and `mono` for IDs).
- **Depth by ground tone, never shadow:** `canvas` (the panel) under `card` under `surface` under `raised`; edges are 1-point `border` hairlines; corners 6 (4 on small chips).
- **Dense:** rows `kit.ROW` high, controls `kit.CONTROL`; side padding `kit.PAD` (16); gaps 4, 6, 8, 12, 16. No big headers, no empty air.
- **Colour means something:** neutral grounds for structure; the accent only on what is picked (with an accent band, as `kit.item`) or the one main action; state colours (`success`, `warning`, `danger`, `info`) only for state, as chips on the matching `-bg` tint.
- **Icons, not words, for small actions:** `kit.iconButton` with a `help` tooltip (Phosphor names).
- **Every state is designed:** loading, empty, error with Retry; and when the data was loaded, with a way to refresh.
- **Motion is quiet:** list items keyed, fading in, lists animate their layout; nothing bounces or scales when pressed; nothing loops except a loading indicator.
- **Long text never breaks the layout:** `truncate` or `maxLines`; the flexible part of a row `grow: 1` with `minW: 0`.
- **Clicks go somewhere:** an item that has a web page opens it with `host.open(url)`.

## A web page, not a panel

When what Leo wants to see is a web page (an HTML report or plan you wrote, a prototype, a local dev server), do not port it to a shard: open it in a pane beside the conversation with terminal-browser (its own skill has the commands), `terminal-browser open ./report.html --split right`, and drive it with `terminal-browser action`. It is a real browser drawn in a drovx terminal pane: no kit, no theme, gone when the pane closes. A shard is for what Leo keeps and comes back to.

After opening one, look at it in the window (below) before telling Leo it works.

In drovx it draws only when it sends its frames inline (`terminal-browser config get render.transport` says `inline`; set it if not): by shared memory, the default, the pane stays blank. Animated pages cost CPU while they move.

## Seeing Leo's window

You can see what drovx shows right now, terminal panes and the browser included:

```
drovx snap [--wait 5] [--size 1600x1000] [--out x.png]
```

then read the PNG whose path it prints. It starts a second drovx, offscreen, on the same Rex server, so it draws Leo's live sessions and panes (not his window's size or focus); `--wait` is how long it gets to connect and draw. Use it to check something you opened or changed outside a shard; for a shard, `drovx check` is the tool.

## Limits

- `render` and handlers have a 250 ms budget and the shard 64 MB; heavy work belongs in the helper script.
- One shard is one panel. Several related panels are several shards.

## Done means

- `drovx check <name>` exits 0 (no hard-coded colours or sizes, no unknown props, no errors), and you looked at the PNG.
- One check per state, each looked at: the real data, `--mock …=hang` (loading), an empty answer, `--mock …=exit:1:…` (error); and one with `--mode light`.
- Nothing secret in the files, the log or the output.
- You tell Leo what the panel shows, where its data comes from, and how it refreshes.
