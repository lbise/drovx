// The settings sheet: a built-in shard, made from @drovx/kit like any panel. It reads and saves
// the app's settings through @drovx/app, which only built-in shards get.
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const app = require("@drovx/app");

const S = kit.size;

// The page shown: the settings, or a font picker ("ui" or "mono").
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
    const title = page === "ui" ? "Interface font" : page === "mono" ? "Code font" : "Settings";
    return ui.col({ grow: 1, h: "full" }, [
      ui.row({ w: "full", h: kit.ROW + 12, pl: page ? kit.PAD - 6 : kit.PAD, pr: kit.PAD - 6, gap: 4, align: "center" }, [
        page && kit.iconButton("caret-left", () => { page = null; }, { help: "Back to settings", key: "back" }),
        ui.text(title, { key: "title", size: S.md, weight: "semibold", grow: 1 }),
        kit.iconButton("x", () => app.close(), { help: "Close (Esc)", key: "close" }),
      ]),
      kit.rule(),
      ui.col({ key: page || "settings", w: "full", grow: 1, minH: 0, scrollY: true, pb: 20 }, page ? fontPage(s, page) : settingsPage(s)),
    ]);
  },
};
