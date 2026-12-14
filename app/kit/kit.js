// @drovx/kit: drovx's shared components and data helpers. Every shard can `require("@drovx/kit")`;
// a change to this file restyles every panel at once (each keeps its state).
//
// It may use only colour names (the theme decides the colours) and @drovx/theme's sizes, so that
// every panel built from it looks like the same app in every theme, dark or light.
//
// The look (the settings sheet's): two text sizes, body (S.md) and small (S.xs), rank carried by
// weight, case and colour; depth by ground tone (canvas, card, surface, raised), never shadow;
// hairline borders and rules; dense rows; the accent only on what is picked or can be acted on;
// no bounce (nothing scales when pressed).
// Live copy: ~/.config/drovx/kit/kit.js (written from drovx's built-in one when missing).

const ui = require("@rune/ui");
const theme = require("@drovx/theme");
const host = require("@drovx/host");

const S = theme.size; // { xs, sm, md, lg, xl }: text sizes from the settings' base size

// Redraw every 30 s, so relative times ("2 min ago") stay true without any state changing.
setInterval(() => {}, 30 * 1000);

// ---- Time and data -------------------------------------------------------------------------

/** "just now", "5 min ago", "3 h ago", "12 d ago" for a time in ms since the epoch. */
function ago(ms) {
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

/** Runs a command (as host.run) and parses its stdout as JSON; throws with its stderr on failure. */
async function runJSON(argv, options) {
  const r = await host.run(argv, options);
  const what = argv.join(" ");
  if (r.code !== 0) throw new Error(r.stderr.trim() || `${what} exited ${r.code}`);
  try {
    return JSON.parse(r.stdout);
  } catch (e) {
    throw new Error(`${what} did not print JSON: ${e.message}`);
  }
}

/**
 * Data that loads, refreshes and can fail: { data, error, loading, loadedAt, reload(), save(), restore(s) }.
 * `load` is an async function returning the data. Loads at once, then every `every` ms if given.
 * A reload while one runs does nothing. Keep it over hot reloads:
 *   saveHotState() { return { prs: prs.save() }; }, loadHotState(s) { prs.restore(s && s.prs); }
 */
function resource(load, options) {
  const every = options && options.every;
  const r = {
    data: null,
    error: null,
    loading: false,
    loadedAt: 0,
    async reload() {
      if (r.loading) return;
      r.loading = true;
      try {
        r.data = await load();
        r.error = null;
        r.loadedAt = Date.now();
      } catch (e) {
        r.error = String((e && e.message) || e);
      } finally {
        r.loading = false;
      }
    },
    save() {
      return { data: r.data, loadedAt: r.loadedAt };
    },
    restore(saved) {
      if (saved && saved.data != null) {
        r.data = saved.data;
        r.loadedAt = saved.loadedAt || 0;
      }
    },
  };
  r.reload();
  if (every) setInterval(() => r.reload(), every);
  return r;
}

/** The line under a panel's title for a resource: "updated 2 min ago", "loading…", a failure. */
function status(r) {
  if (r.error && r.data != null) return { text: `refresh failed: ${r.error}`, tone: "danger" };
  if (r.loadedAt) return { text: r.loading ? "refreshing…" : `updated ${ago(r.loadedAt)}`, tone: "muted" };
  if (r.error) return { text: "not loaded", tone: "danger" };
  return { text: "loading…", tone: "muted" };
}

// ---- Text ------------------------------------------------------------------------------------

const title = (words, props) => ui.text(words, Object.assign({ size: S.md, weight: "semibold", color: "text", noWrap: true }, props));
const body = (words, props) => ui.text(words, Object.assign({ size: S.md, color: "text" }, props));
const meta = (words, props) => ui.text(words, Object.assign({ size: S.xs, color: "muted", tabular: true, noWrap: true }, props));
/** A small capitalised label above a group: "MINE", "REVIEW REQUESTED". */
const label = (words, props) =>
  ui.text(String(words).toUpperCase(), Object.assign({ size: S.xs, weight: "semibold", color: "muted", tracking: 0.5 }, props));

// ---- Controls --------------------------------------------------------------------------------

const TONES = ["neutral", "accent", "success", "warning", "danger", "info"];

const AGENT_MARKS = {
  needs: ["bell-ringing", "danger", "Needs you"],
  error: ["warning-circle", "danger", "Error"],
  working: ["circle", "warning", "Working"],
  done: ["check-circle", "success", "Done"],
};

/** A mark for a workspace or tab's most urgent agent status; Idle has no mark. */
function agentMark(status, help) {
  const mark = AGENT_MARKS[status];
  return mark && ui.box({ key: `status:${status}`, center: true, help: help(mark[2]) }, [
    icon(mark[0], { size: S.sm, color: mark[1], weight: "fill" }),
  ]);
}

/** A small status pill. tone: neutral, accent, success, warning, danger, info. */
function chip(words, tone, props) {
  const t = TONES.includes(tone) ? tone : "neutral";
  const fill = t === "neutral" ? "raised" : `${t}-bg`;
  const ink = t === "neutral" ? "muted" : t;
  return ui.box(Object.assign({ fill, radius: 4, px: 6, py: 1 }, props), [
    ui.text(String(words), { size: S.xs, weight: "medium", color: ink, noWrap: true, tabular: true }),
  ]);
}

/**
 * A button. options: { tone: "default" | "primary" | "danger", busy: label while busy (or true),
 * disabled, key }.
 */
function button(words, onPress, options) {
  const o = options || {};
  const busy = !!o.busy;
  const primary = o.tone === "primary";
  const danger = o.tone === "danger";
  const props = {
    key: o.key,
    h: CONTROL,
    px: 12,
    center: true,
    radius: 6,
    fill: primary ? "accent" : "surface",
    border: primary ? "accent" : "border",
    borderWidth: 1,
    hover: primary ? "accent" : "raised",
    press: primary ? "accent" : "selected",
    cursor: "pointer",
    disabled: busy || !!o.disabled,
    opacity: busy || o.disabled ? 0.6 : 1,
    onPress,
  };
  const shown = busy ? (typeof o.busy === "string" ? o.busy : `${words}…`) : words;
  return ui.box(props, [
    ui.text(shown, { size: S.md, weight: "medium", color: primary ? "accent-text" : danger ? "danger" : "text", noWrap: true }),
  ]);
}

/** Row and control heights, from the text size: a list row, a control (switch, stepper). */
const ROW = Math.round(S.md * 2.4);
const CONTROL = Math.round(S.md * 1.9);
/** The side padding of panels, rows and headers. */
const PAD = 16;

/**
 * A Phosphor icon (https://phosphoricons.com), by its name there: "gear-six", "git-pull-request".
 * props: size (default: body text), color (a colour name, default muted), weight: "regular"
 * (default), "light", "bold" or "fill" (fill marks a picked or active state), spin (seconds per
 * turn: kit.icon("circle-notch", { spin: 1 }) is a spinner; a box with loop: "spin" around an
 * icon does not turn it).
 */
const icon = (name, props) => ui.icon(name, Object.assign({ size: S.md, color: "muted" }, props));

/**
 * A square button holding an icon. options: { help (its tooltip: say what it does, and its key),
 * active (on: filled icon in text colour), busy (the icon spins, presses do nothing), size, key }.
 */
function iconButton(name, onPress, options) {
  const o = options || {};
  const side = o.size || CONTROL;
  const glyph = icon(name, Object.assign({ color: o.active ? "text" : "muted", weight: o.active ? "fill" : "regular" }, o.busy && { spin: 1 }));
  return ui.box(Object.assign({ key: o.key, w: side, h: side, center: true, radius: 6, help: o.help },
    !o.busy && { hover: "raised", press: "selected", cursor: "pointer", onPress }), [
    glyph,
  ]);
}

/**
 * Picks one of a few: an inset track, the picked one raised. choices: [{ value, label }] or
 * strings; onChange(value).
 */
function segmented(choices, value, onChange) {
  return ui.row({ h: CONTROL, gap: 2, pad: 2, radius: 6, fill: "canvas", border: "border", borderWidth: 1 },
    choices.map((c) => {
      const v = typeof c === "string" ? c : c.value;
      const words = typeof c === "string" ? c : c.label;
      const on = v === value;
      return ui.row(Object.assign({
        key: `seg-${v}`, h: "full", px: 12, center: true, radius: 4, cursor: "pointer",
        hover: on ? "raised" : "surface", onPress: () => onChange(v),
      }, on && { fill: "raised" }), [ui.text(words, { size: S.md, weight: on ? "semibold" : "regular", color: on ? "text" : "muted", noWrap: true })]);
    }));
}

/** − value +, one joined control. options: { min, max, step (default 1) }; onChange(next). */
function stepper(value, onChange, options) {
  const o = Object.assign({ min: -Infinity, max: Infinity, step: 1 }, options);
  const side = (name, next, enabled) => ui.box(Object.assign({ key: name, w: CONTROL, h: "full", center: true },
    enabled && { hover: "surface", cursor: "pointer", onPress: () => onChange(next) }), [icon(name, { color: enabled ? "text" : "dim" })]);
  const bar = (key) => ui.box({ key, w: 1, h: "full", fill: "border" }, []);
  return ui.row({ h: CONTROL, align: "center", radius: 6, clip: true, fill: "canvas", border: "border", borderWidth: 1 }, [
    side("minus", value - o.step, value - o.step >= o.min),
    bar("bar-a"),
    ui.box({ w: CONTROL + 8, center: true }, [ui.text(String(value), { size: S.md, weight: "semibold", tabular: true })]),
    bar("bar-b"),
    side("plus", value + o.step, value + o.step <= o.max),
  ]);
}

/** A setting: its name on the left, its control on the right. */
function field(name, control, props) {
  return ui.row(Object.assign({ w: "full", h: ROW, px: PAD, gap: 12, align: "center" }, props), [
    ui.text(name, { size: S.md, color: "muted", grow: 1, minW: 0, truncate: true }),
    control,
  ]);
}

/**
 * One row of a list you pick from or open: full width, ROW high, hover. A picked one is raised and
 * carries the accent band on its left edge. props: { picked, onPress, key, help }.
 */
function item(props, children) {
  const p = props || {};
  return ui.row(Object.assign(
    { key: p.key, w: "full", h: ROW, align: "center", help: p.help, hover: p.picked ? "surface" : "hover" },
    p.picked && { fill: "surface" },
    p.onPress && { cursor: "pointer", onPress: p.onPress },
  ), [
    ui.box(Object.assign({ w: 3, h: "full" }, p.picked && { fill: "accent" }), []),
    ui.row({ grow: 1, minW: 0, h: "full", pl: PAD - 3, pr: PAD, gap: 12, align: "center" }, children),
  ]);
}

/** A hairline across (or, with { vertical: true }, down) its container. */
const rule = (props) => ui.box(props && props.vertical ? { w: 1, h: "full", fill: "border" } : { w: "full", h: 1, fill: "border" }, []);

// ---- Surfaces ---------------------------------------------------------------------------------

/**
 * A card. props are any layout props plus: key (give one in lists), onPress (makes it clickable:
 * hover, press, pointer), help (tooltip).
 */
function card(props, children) {
  const p = Object.assign({}, props);
  const clickable = !!p.onPress;
  const base = {
    w: "full",
    gap: 4,
    px: 12,
    py: 10,
    fill: "card",
    border: "border",
    borderWidth: 1,
    radius: 6,
    enter: "fade",
    layout: true,
  };
  if (clickable) Object.assign(base, { hover: "hover", press: "selected", cursor: "pointer" });
  return ui.col(Object.assign(base, p), children);
}

/** A labelled group: label, count, then its children, or `emptyText` when there are none. */
function section(name, count, children, emptyText) {
  const none = !children || children.length === 0;
  return ui.col({ w: "full", gap: 8 }, [
    ui.row({ gap: 8, align: "center" }, [label(name), count != null && meta(String(count))]),
    none ? body(emptyText || "Nothing here.", { color: "dim" }) : ui.col({ w: "full", gap: 6 }, children),
  ]);
}

/** Placeholder bars while loading. */
function skeleton(count, height) {
  const n = count || 3;
  return ui.col({ w: "full", gap: 8 }, Array.from({ length: n }, (_, i) =>
    ui.box({ key: `skeleton-${i}`, w: "full", h: height || 58, radius: 6, fill: "card", loop: "blink:1.2:0.45" }, [])));
}

/** Nothing to show: a title and a quiet hint. */
function empty(words, hint) {
  return ui.col({ w: "full", gap: 4, py: 24, align: "center" }, [
    body(words, { weight: "medium", color: "muted" }),
    hint && meta(hint, { color: "dim", textAlign: "center", noWrap: false }),
  ]);
}

/** A failure: what failed, the message, and Retry (when onRetry is given). */
function failure(words, message, onRetry, busy) {
  return card({ gap: 8, enter: "fade" }, [
    body(words, { weight: "semibold", color: "danger" }),
    message && body(message, { color: "muted", selectable: true, maxLines: 6, w: "full" }),
    onRetry && ui.row({}, [button("Retry", onRetry, { busy })]),
  ]);
}

/**
 * The usual body for a resource: failure (and no data yet), loading, empty, or `render(data)`.
 * options: { failed: "Could not load …", empty: "Nothing …", hint, isEmpty(data), rows (skeleton count) }.
 */
function states(r, render, options) {
  const o = options || {};
  if (r.error && r.data == null) return failure(o.failed || "Could not load", r.error, () => r.reload(), r.loading);
  if (r.data == null) return skeleton(o.rows);
  const isEmpty = o.isEmpty || ((d) => Array.isArray(d) && d.length === 0);
  if (o.empty && isEmpty(r.data)) return empty(o.empty, o.hint);
  return render(r.data);
}

/**
 * A panel's header, one row as the settings sheet's: title, count, a status line ("updated 2 min
 * ago"; its full text in a tooltip when cut), actions on the right; a hairline under it.
 */
function header(o) {
  const line = o.status || (o.resource && status(o.resource));
  return ui.col({ w: "full" }, [
    ui.row({ w: "full", h: ROW + 12, pl: PAD, pr: PAD - 6, gap: 8, align: "center" }, [
      title(o.title),
      o.count != null && meta(String(o.count), { size: S.md, color: "dim" }),
      ui.row({ grow: 1, minW: 0, justify: "end", help: line && line.text }, [
        line && meta(line.text, { color: line.tone || "muted", truncate: true }),
      ]),
      o.actions && ui.row({ gap: 2, align: "center" }, o.actions),
    ]),
    rule(),
  ]);
}

/**
 * A whole panel: header (as `header`) over a scrolling body.
 *   kit.panel({ title: "Pull requests", count: 7, resource: prs, actions: [kit.iconButton(...)] }, [ ...body ])
 * With `resource` and no `actions`, a refresh button is added (it spins while loading).
 */
function panel(o, children) {
  const r = o.resource;
  const actions = o.actions || (r ? [iconButton("arrow-clockwise", () => r.reload(), { key: "refresh", busy: r.loading, help: "Refresh" })] : null);
  return ui.col({ grow: 1, fill: "canvas" }, [
    header(Object.assign({}, o, { actions })),
    ui.col({ grow: 1, minH: 0, scrollY: true, px: PAD, pt: 12, pb: PAD, gap: 16 }, children),
  ]);
}

module.exports = {
  ago, runJSON, resource, status,
  title, body, meta, label,
  chip, agentMark, button, icon, iconButton, segmented, stepper, field, item, rule,
  card, section, skeleton, empty, failure, states, header, panel,
  size: S, ROW, CONTROL, PAD,
};
