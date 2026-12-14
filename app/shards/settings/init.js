// The settings sheet: a built-in shard, made from @drovx/kit like any panel. It reads and saves
// the app's settings through @drovx/app, which only built-in shards get.
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const app = require("@drovx/app");

const S = kit.size;

// The page shown: the settings, a font picker ("ui" or "mono"), or the shortcuts ("keys").
let page = null;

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

/** The settings page. */
function settingsPage(s) {
  const themes = app.themes();
  const notes = [];
  if (!s.fontsFound.ui) notes.push(`${s.uiFont} is not installed: Inter stands in.`);
  if (!s.fontsFound.mono) notes.push(`${s.monoFont} is not installed: the system monospace stands in.`);
  return [
    block("Appearance", [
      kit.field("Mode", kit.segmented(
        [{ value: "dark", label: "Dark" }, { value: "light", label: "Light" }, { value: "system", label: "System" }],
        s.mode, (mode) => app.set({ mode }))),
      kit.field("Text size", kit.stepper(s.fontSize, (fontSize) => app.set({ fontSize }), { min: 10, max: 20 })),
    ]),
    block("Dark theme", themeList(themes, true, s.themeDark)),
    block("Light theme", themeList(themes, false, s.themeLight)),
    block("Fonts", [
      fontRow("Interface", s.uiFont, s.fontsFound.ui, "ui"),
      fontRow("Code", s.monoFont, s.fontsFound.mono, "mono"),
      notes.length > 0 && ui.text(notes.join("\n"), { size: S.xs, color: "dim", w: "full", px: kit.PAD, pt: 6 }),
    ]),
    block("Panes", [
      kit.field("Closing a pane", kit.segmented(
        [{ value: "ask", label: "Asks first" }, { value: "now", label: "Closes at once" }],
        s.confirmClose ? "ask" : "now", (v) => app.set({ confirmClose: v === "ask" }))),
    ]),
    block("Chat", [
      ui.text("When /tree leaves a branch of the conversation", { size: S.md, color: "muted", w: "full", px: kit.PAD, pb: 4 }),
      ...TREE_SUMMARY.map(([value, words]) => {
        const on = (s.treeSummary || "ask") === value;
        return kit.item({ key: `tree-${value}`, picked: on, onPress: () => app.set({ treeSummary: value }) }, [
          ui.text(words, { size: S.md, weight: on ? "semibold" : "regular", color: on ? "text" : "muted", grow: 1, minW: 0, truncate: true }),
          on && kit.icon("check", { color: "accent", weight: "bold" }),
        ]);
      }),
    ]),
    block("Keys", [keysRow(app.keys())]),
  ];
}

/** What /tree does with the branch it leaves: ask each time, or the answer remembered. */
const TREE_SUMMARY = [
  ["ask", "Ask each time"],
  ["none", "No summary"],
  ["summarize", "Summarize it"],
  ["instructions", "Summarize it, saying what to keep"],
];

/** The way into the shortcuts page: how many are changed, and whether settings.json has problems. */
function keysRow(k) {
  const changed = k.actions.filter((a) => a.custom).length;
  return ui.col({ w: "full" }, [
    kit.item({ key: "keys", onPress: () => { page = "keys"; } }, [
      ui.text("Shortcuts", { size: S.md, color: "muted", grow: 1, minW: 0 }),
      k.problems.length > 0 && ui.box({ w: 6, h: 6, radius: 3, fill: "warning", help: "Some keys in settings.json cannot be used" }, []),
      changed > 0 && kit.meta(`${changed} changed`),
      kit.icon("caret-right", { size: S.sm, color: "dim" }),
    ]),
    problemList(k.problems),
  ]);
}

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
function keysPage() {
  const k = app.keys();
  const groups = [];
  for (const a of k.actions) {
    let g = groups.find((x) => x.name === a.group);
    if (!g) groups.push(g = { name: a.group, actions: [] });
    g.actions.push(a);
  }
  return [
    problemList(k.problems),
    ui.col({ w: "full", px: kit.PAD, pt: 10, help: k.path }, [
      ui.text(`Press a shortcut to give it a new key. "Leader X" means the leader${k.leader ? ` (${k.leader})` : ""}, then X.\nSaved in settings.json, under "keys".`, { size: S.xs, color: "dim", w: "full", wrap: true }),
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
  loadHotState(saved) { page = (saved && saved.page) || null; },
  render() {
    const s = app.settings();
    const title = page === "ui" ? "Interface font" : page === "mono" ? "Code font" : page === "keys" ? "Shortcuts" : "Settings";
    const back = () => { if (page === "keys") app.recordKey(null); page = null; };
    return ui.col({ grow: 1, h: "full" }, [
      ui.row({ w: "full", h: kit.ROW + 12, pl: page ? kit.PAD - 6 : kit.PAD, pr: kit.PAD - 6, gap: 4, align: "center" }, [
        page && kit.iconButton("caret-left", back, { help: "Back to settings", key: "back" }),
        ui.text(title, { key: "title", size: S.md, weight: "semibold", grow: 1 }),
        kit.iconButton("x", () => app.close(), { help: "Close (Esc)", key: "close" }),
      ]),
      kit.rule(),
      ui.col({ key: page || "settings", w: "full", grow: 1, minH: 0, scrollY: true, pb: 20 }, page === "keys" ? keysPage() : page ? fontPage(s, page) : settingsPage(s)),
    ]);
  },
};
