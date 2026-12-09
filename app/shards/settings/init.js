// The settings sheet: a built-in shard, made from @drovx/kit like any panel. It reads and saves
// the app's settings through @drovx/app, which only built-in shards get.
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const app = require("@drovx/app");

const S = kit.size;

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

function font(family, found, mono) {
  return ui.row({ gap: 8, align: "center", minW: 0 }, [
    ui.box({ w: 6, h: 6, radius: 3, fill: found ? "success" : "warning" }, []),
    ui.text(family, { size: S.md, mono, color: found ? "text" : "warning", truncate: true }),
  ]);
}

module.exports = {
  // Nothing to keep over a restyle: everything shown is read from the app.
  saveHotState() { return null; },
  render() {
    const s = app.settings();
    const themes = app.themes();
    const notes = [];
    if (!s.fontsFound.ui) notes.push(`${s.uiFont} is not installed: Inter stands in.`);
    if (!s.fontsFound.mono) notes.push(`${s.monoFont} is not installed: the system monospace stands in.`);
    notes.push("Change fonts in settings.json; they apply on restart.");

    return ui.col({ grow: 1, h: "full" }, [
      ui.row({ w: "full", h: kit.ROW + 12, pl: kit.PAD, pr: kit.PAD - 6, gap: 8, align: "center" }, [
        ui.text("Settings", { size: S.md, weight: "semibold", grow: 1 }),
        kit.iconButton("x", () => app.close(), { help: "Close (Esc)" }),
      ]),
      kit.rule(),
      ui.col({ w: "full", grow: 1, minH: 0, scrollY: true, pb: 20 }, [
        block("Appearance", [
          kit.field("Mode", kit.segmented(
            [{ value: "dark", label: "Dark" }, { value: "light", label: "Light" }, { value: "system", label: "System" }],
            s.mode, (mode) => app.set({ mode }))),
          kit.field("Text size", kit.stepper(s.fontSize, (fontSize) => app.set({ fontSize }), { min: 10, max: 20 })),
        ]),
        block("Dark theme", themeList(themes, true, s.themeDark)),
        block("Light theme", themeList(themes, false, s.themeLight)),
        block("Fonts", [
          kit.field("Interface", font(s.uiFont, s.fontsFound.ui, false)),
          kit.field("Code", font(s.monoFont, s.fontsFound.mono, true)),
          ui.text(notes.join("\n"), { size: S.xs, color: "dim", w: "full", px: kit.PAD, pt: 6 }),
        ]),
      ]),
    ]);
  },
};
