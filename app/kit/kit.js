// @drovx/kit: drovx's shared components and data helpers. Every shard can `require("@drovx/kit")`;
// a change to this file restyles every panel at once (each keeps its state).
//
// It may use only colour names (the theme decides the colours) and @drovx/theme's sizes, so that
// every panel built from it looks like the same app in every theme, dark or light.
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

const title = (words, props) => ui.text(words, Object.assign({ size: S.lg, weight: "semibold", color: "text" }, props));
const body = (words, props) => ui.text(words, Object.assign({ size: S.md, color: "text" }, props));
const meta = (words, props) => ui.text(words, Object.assign({ size: S.xs, color: "muted", tabular: true, noWrap: true }, props));
/** A small capitalised label above a group: "MINE", "REVIEW REQUESTED". */
const label = (words, props) =>
  ui.text(String(words).toUpperCase(), Object.assign({ size: S.xs, weight: "semibold", color: "muted", tracking: 0.5 }, props));

// ---- Controls --------------------------------------------------------------------------------

const TONES = ["neutral", "accent", "success", "warning", "danger", "info"];

/** A small status pill. tone: neutral, accent, success, warning, danger, info. */
function chip(words, tone, props) {
  const t = TONES.includes(tone) ? tone : "neutral";
  const fill = t === "neutral" ? "raised" : `${t}-bg`;
  const ink = t === "neutral" ? "muted" : t;
  return ui.box(Object.assign({ fill, radius: 6, px: 7, py: 2 }, props), [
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
    px: 10,
    py: 5,
    radius: 6,
    fill: primary ? "accent" : "surface",
    border: primary ? "accent" : "border",
    borderWidth: 1,
    hover: primary ? "accent" : "raised",
    press: primary ? "accent" : "selected",
    pressScale: 0.97,
    cursor: "pointer",
    disabled: busy || !!o.disabled,
    opacity: busy || o.disabled ? 0.6 : 1,
    onPress,
  };
  const shown = busy ? (typeof o.busy === "string" ? o.busy : `${words}…`) : words;
  return ui.box(props, [
    ui.text(shown, { size: S.sm, weight: "medium", color: primary ? "accent-text" : danger ? "danger" : "text", noWrap: true }),
  ]);
}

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
    gap: 6,
    pad: 12,
    fill: "card",
    border: "border",
    borderWidth: 1,
    radius: 10,
    shadow: "sm",
    enter: "fade slide-up",
    layout: true,
  };
  if (clickable) Object.assign(base, { hover: "hover", press: "selected", pressScale: 0.99, cursor: "pointer" });
  return ui.col(Object.assign(base, p), children);
}

/** A labelled group: label, count, then its children, or `emptyText` when there are none. */
function section(name, count, children, emptyText) {
  const none = !children || children.length === 0;
  return ui.col({ w: "full", gap: 8 }, [
    ui.row({ gap: 8, align: "center" }, [label(name), count != null && meta(String(count))]),
    none ? body(emptyText || "Nothing here.", { size: S.sm, color: "muted" }) : ui.col({ w: "full", gap: 8 }, children),
  ]);
}

/** Placeholder bars while loading. */
function skeleton(count, height) {
  const n = count || 3;
  return ui.col({ w: "full", gap: 8 }, Array.from({ length: n }, (_, i) =>
    ui.box({ key: `skeleton-${i}`, w: "full", h: height || 58, radius: 10, fill: "surface", loop: "blink:1.2:0.45" }, [])));
}

/** Nothing to show: a title and a quiet hint. */
function empty(words, hint) {
  return ui.col({ w: "full", gap: 4, py: 24, align: "center" }, [
    body(words, { weight: "medium", color: "muted" }),
    hint && body(hint, { size: S.sm, color: "dim", textAlign: "center" }),
  ]);
}

/** A failure: what failed, the message, and Retry (when onRetry is given). */
function failure(words, message, onRetry, busy) {
  return card({ gap: 10, shadow: null, enter: "fade" }, [
    body(words, { weight: "semibold", color: "danger" }),
    message && body(message, { size: S.sm, color: "muted", selectable: true, maxLines: 6, w: "full" }),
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

/** A panel's header: title, a count chip, a status line, and actions on the right. */
function header(o) {
  const line = o.status || (o.resource && status(o.resource));
  return ui.row({ w: "full", justify: "between", align: "center", gap: 12, px: 16, pt: 16, pb: 12 }, [
    ui.col({ gap: 2, grow: 1, minW: 0 }, [
      ui.row({ gap: 8, align: "center" }, [title(o.title), o.count != null && chip(o.count, "accent")]),
      line && meta(line.text, { color: line.tone || "muted", truncate: true, noWrap: false, w: "full" }),
    ]),
    o.actions && ui.row({ gap: 6, align: "center" }, o.actions),
  ]);
}

/**
 * A whole panel: header (as `header`) over a scrolling body.
 *   kit.panel({ title: "Pull requests", count: 7, resource: prs, actions: [kit.button(...)] }, [ ...body ])
 * With `resource` and no `actions`, a Refresh button is added.
 */
function panel(o, children) {
  const actions = o.actions || (o.resource ? [button("Refresh", () => o.resource.reload(), { busy: o.resource.loading && (o.resource.loadedAt ? "Refreshing…" : "Loading…") })] : null);
  return ui.col({ grow: 1, fill: "canvas" }, [
    header(Object.assign({}, o, { actions })),
    ui.col({ grow: 1, minH: 0, scrollY: true, px: 16, pb: 16, gap: 20 }, children),
  ]);
}

module.exports = {
  ago, runJSON, resource, status,
  title, body, meta, label,
  chip, button,
  card, section, skeleton, empty, failure, states, header, panel,
  size: S,
};
