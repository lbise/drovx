// The Settings tab: a built-in shard, made from @drovx/kit like any panel. It reads and saves
// the app's settings through @drovx/app, which only built-in shards get.
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const app = require("@drovx/app");

const S = kit.size;
const WIDTH = S.md * 48;

// The two font pickers ("ui" and "mono") belong to Appearance.
let page = "appearance";

function menu(keys, pickingFont) {
  const active = pickingFont ? "appearance" : page;
  function entry(id, label, icon) {
    const picked = active === id;
    const warning = id === "keys" && keys.problems.length > 0;
    const select = () => {
      if (page === "keys") app.recordKey(null);
      page = id;
    };
    return ui.row({ key: `section-${id}`, h: kit.ROW, grow: 1, minW: 0, gap: 6, center: true, radius: 6,
      fill: picked ? "surface" : "canvas", hover: picked ? "surface" : "hover", cursor: "pointer", onPress: select }, [
      kit.icon(warning ? "warning" : icon, { color: warning ? "warning" : picked ? "accent" : "muted", weight: picked ? "fill" : "regular" }),
      kit.body(label, { weight: picked ? "semibold" : "regular", color: picked ? "text" : "muted", truncate: true, shrink: true }),
    ]);
  }
  // Wrap in pairs so a narrow pane gets two balanced rows.
  const pair = { w: "full", maxW: (WIDTH - 2 * kit.PAD - 4) / 2, gap: 4 };
  return ui.row({ w: "full", maxW: WIDTH, px: kit.PAD, py: 8, wrap: true, justify: "center", gap: 4 }, [
    ui.row(pair, [entry("appearance", "Appearance", "palette"), entry("chat", "Chat", "chat-circle")]),
    ui.row(pair, [entry("panes", "Panes", "columns"), entry("keys", "Keybindings", "keyboard")]),
  ]);
}

/** A titled block of rows. */
function block(name, rows) {
  return ui.col({ w: "full", pt: 20 }, [ui.box({ px: kit.PAD, pb: 8 }, [kit.label(name)]), ...rows]);
}

/** A chip of a theme's own ground, accent and state colours. */
function swatch(theme) {
  const c = theme.colors;
  const dot = (colour, key) => ui.box({ key, w: 6, h: 6, radius: 3, fill: colour }, []);
  return ui.row({ h: Math.round(kit.CONTROL * 0.75), px: 6, gap: 4, align: "center", radius: 4, fill: c.canvas, border: c.border, borderWidth: 1 }, [
    ui.box({ w: 14, h: 4, radius: 2, fill: c.accent }, []),
    dot(c.success, "s"), dot(c.warning, "w"), dot(c.danger, "d"), dot(c.info, "i"),
  ]);
}

function themeList(themes, dark, picked) {
  return themes.filter((t) => t.dark === dark).map((t) => {
    const on = t.name === picked;
    return kit.item({ key: t.name, picked: on, onPress: () => app.set(dark ? { themeDark: t.name } : { themeLight: t.name }) }, [
      swatch(t),
      ui.text(t.name, { size: S.md, weight: on ? "semibold" : "regular", color: on ? "text" : "muted", grow: 1, minW: 0, truncate: true }),
      on && kit.icon("check", { color: "accent", weight: "bold" }),
    ]);
  });
}

/** A font setting: its name, the family in its own face, and a way into the picker. */
function fontRow(name, family, found, which) {
  return kit.item({ key: which, onPress: () => { page = which; } }, [
    ui.text(name, { size: S.md, color: "muted", grow: 1, minW: 0 }),
    !found && ui.box({ w: 6, h: 6, radius: 3, fill: "warning", help: `${family} is not installed` }, []),
    ui.fontText(family, { family, size: S.md, color: found ? "text" : "warning" }),
    kit.icon("caret-right", { size: S.sm, color: "dim" }),
  ]);
}

/** The percentage doubles as a reset, so it stays in reach even at maximum zoom. */
function zoomControl(value) {
  const side = (icon, help, next) => value === next
    ? ui.box({ key: `zoom-${icon}`, w: kit.CONTROL, h: kit.CONTROL, center: true }, [kit.icon(icon, { color: "dim" })])
    : kit.iconButton(icon, () => app.set({ zoom: next }), { key: `zoom-${icon}`, help });
  return ui.row({ h: kit.CONTROL, align: "center", radius: 6, border: "border", borderWidth: 1 }, [
    side("minus", "Zoom out", Math.max(75, value - 5)),
    ui.box({ key: "zoom-reset", w: S.md * 4, h: "full", center: true, hover: "surface", cursor: "pointer",
      help: "Reset zoom to 100%", onPress: () => app.set({ zoom: 100 }) }, [
      kit.body(`${value}%`, { weight: "semibold", tabular: true }),
    ]),
    side("plus", "Zoom in", Math.min(200, value + 5)),
  ]);
}

function appearancePage(s) {
  const themes = app.themes();
  const notes = [];
  if (!s.fontsFound.ui) notes.push(`${s.uiFont} is not installed: Inter stands in.`);
  if (!s.fontsFound.mono) notes.push(`${s.monoFont} is not installed: the system monospace stands in.`);
  return [
    block("Display", [
      kit.field("Interface zoom", zoomControl(s.zoom)),
      kit.field("Text size", kit.stepper(s.fontSize, (fontSize) => app.set({ fontSize }), { min: 10, max: 20 })),
      kit.field("Mode", kit.segmented(
        [{ value: "dark", label: "Dark" }, { value: "light", label: "Light" }, { value: "system", label: "System" }],
        s.mode, (mode) => app.set({ mode }))),
    ]),
    block("Fonts", [
      fontRow("Interface", s.uiFont, s.fontsFound.ui, "ui"),
      fontRow("Code", s.monoFont, s.fontsFound.mono, "mono"),
      notes.length > 0 && ui.text(notes.join("\n"), { size: S.xs, color: "dim", w: "full", px: kit.PAD, pt: 6 }),
    ]),
    block("Dark theme", themeList(themes, true, s.themeDark)),
    block("Light theme", themeList(themes, false, s.themeLight)),
  ];
}

function choice(key, words, picked, onPress) {
  return kit.item({ key, picked, onPress, help: words }, [
    kit.body(words, { weight: picked ? "semibold" : "regular", color: picked ? "text" : "muted", grow: 1, minW: 0, truncate: true }),
    picked && kit.icon("check", { color: "accent", weight: "bold" }),
  ]);
}

function panesPage(s) {
  return [block("Closing a pane", [
    kit.body("Closing a pane ends the program running in it.", { color: "muted", w: "full", px: kit.PAD, pb: 8, wrap: true }),
    choice("ask", "Ask for confirmation", s.confirmClose, () => app.set({ confirmClose: true })),
    choice("now", "Close immediately", !s.confirmClose, () => app.set({ confirmClose: false })),
  ])];
}

function chatPage(s) {
  return [block("Conversation branches", [
    kit.body("When you switch branches with /tree, summarize the branch you leave?", { color: "muted", w: "full", px: kit.PAD, pb: 8, wrap: true }),
    ...TREE_SUMMARY.map(([value, words]) =>
      choice(`tree-${value}`, words, s.treeSummary === value, () => app.set({ treeSummary: value }))),
  ])];
}

/** What /tree does with the branch it leaves: ask each time, or the answer remembered. */
const TREE_SUMMARY = [
  ["ask", "Ask each time"],
  ["none", "No summary"],
  ["summarize", "Summarize it"],
  ["instructions", "Summarize it, saying what to keep"],
];

/** What in settings.json's keys cannot be used, as the keymap reports it. */
function problemList(problems) {
  return problems.length > 0 && ui.col({ w: "full", px: kit.PAD, pt: 6, gap: 4 },
    problems.map((p, i) => ui.text(p, { key: `p${i}`, size: S.xs, color: "warning", w: "full", wrap: true })));
}

/** A chord as small keycaps; "None" when the action has no key. */
function keycaps(keys) {
  if (keys.length === 0) return ui.text("None", { size: S.xs, color: "dim" });
  return ui.row({ gap: 4, align: "center" }, keys.map((k) => kit.chip(k, "neutral", { key: k })));
}

/** What the edit row under an action being recorded says. */
function recordHint(a, k) {
  if (k.note) return k.note;
  if (k.afterLeader) return "Now the key that follows the leader. Esc cancels";
  const leaderFirst = k.leader && a.name !== "leader" && !a.name.startsWith("chat.");
  return leaderFirst ? `Press ${k.leader} first for a leader key. Esc cancels` : "Esc cancels";
}

/** One action: its name and keys. Pressing it waits for a new key, with unbind and reset under it. */
function actionRow(a, k) {
  const on = k.recording === a.name;
  const waiting = k.afterLeader ? `${k.leader}, then a key…` : "Press a key…";
  const defaults = a.defaults.length > 0 ? a.defaults.join(", ") : "none";
  const row = kit.item({ key: a.name, picked: on, onPress: () => app.recordKey(on ? null : a.name), help: `${a.name} · default ${defaults}` }, [
    ui.text(a.label, { size: S.md, color: "text", grow: 1, minW: 0, truncate: true }),
    a.problem && ui.box({ w: 6, h: 6, radius: 3, fill: "warning", help: "See the problems above" }, []),
    a.custom && !on && kit.meta("changed", { color: "dim" }),
    on ? ui.text(waiting, { size: S.xs, weight: "medium", color: "accent" }) : keycaps(a.keys),
  ]);
  if (!on) return row;
  return ui.col({ key: a.name, w: "full", fill: "surface" }, [
    row,
    ui.row({ key: "edit", w: "full", pl: kit.PAD, pr: kit.PAD, pb: 8, gap: 6, align: "center" }, [
      ui.text(recordHint(a, k), { size: S.xs, color: k.note ? "warning" : "muted", grow: 1, minW: 0, wrap: true }),
      a.keys.length > 0 && kit.button("Unbind", () => app.unbindKey(a.name), { key: "unbind" }),
      a.custom && kit.button("Default", () => app.resetKey(a.name), { key: "reset" }),
    ]),
  ]);
}

/** Every shortcut by group; changes are saved to settings.json's "keys" and apply at once. */
function keysPage(k) {
  const changed = k.actions.filter((a) => a.custom).length;
  const groups = [];
  for (const a of k.actions) {
    let g = groups.find((x) => x.name === a.group);
    if (!g) groups.push(g = { name: a.group, actions: [] });
    g.actions.push(a);
  }
  return [
    problemList(k.problems),
    ui.col({ w: "full", px: kit.PAD, pt: 16, gap: 4, help: k.path }, [
      kit.body("Select an action, then press its new shortcut.", { w: "full", wrap: true }),
      kit.meta(`${changed ? `${changed} changed. ` : ""}Saved in settings.json under "keys".${k.leader ? ` For Leader X, press ${k.leader}, then X.` : ""}`, { w: "full", wrap: true, noWrap: false }),
    ]),
    ...groups.map((g) => block(g.name, g.actions.map((a) => actionRow(a, k)))),
  ];
}

/** A font picker: every installed family, each in its own face; picking applies at once. */
function fontPage(s, which) {
  const key = which === "ui" ? "uiFont" : "monoFont";
  const current = s[key];
  const families = app.fonts()[which === "ui" ? "interface" : "code"].slice();
  if (!families.includes(current)) families.unshift(current);
  return [
    ui.col({ w: "full", pt: 8 }, families.map((family) => {
      const on = family === current;
      return kit.item({ key: family, picked: on, onPress: () => app.set({ [key]: family }) }, [
        ui.row({ grow: 1, minW: 0 }, [
          ui.fontText(family, { family, size: S.md, weight: on ? "semibold" : "regular", color: on ? "text" : "muted" }),
        ]),
        on && kit.icon("check", { color: "accent", weight: "bold" }),
      ]);
    })),
  ];
}

module.exports = {
  // Everything else shown is read from the app.
  saveHotState() { return { page }; },
  loadHotState(saved) { page = (saved && saved.page) || "appearance"; },
  render() {
    const s = app.settings();
    const keys = app.keys();
    const pickingFont = page === "ui" || page === "mono";
    const rows = pickingFont ? fontPage(s, page)
      : page === "keys" ? keysPage(keys)
      : page === "chat" ? chatPage(s)
      : page === "panes" ? panesPage(s)
      : appearancePage(s);
    return ui.col({ w: "full", h: "full", align: "center" }, [
      menu(keys, pickingFont),
      kit.rule(),
      pickingFont && ui.row({ w: "full", maxW: WIDTH, h: kit.ROW + 12, px: kit.PAD - 6, gap: 4, align: "center" }, [
        kit.iconButton("caret-left", () => { page = "appearance"; }, { help: "Back to Appearance", key: "back" }),
        kit.title(page === "ui" ? "Interface font" : "Code font"),
      ]),
      ui.col({ key: page, w: "full", grow: 1, minH: 0, scrollY: true, align: "center", pb: 20 }, [
        ui.col({ w: "full", maxW: WIDTH }, rows),
      ]),
    ]);
  },
};
