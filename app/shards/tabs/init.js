// The tab bar over the panes: a built-in shard. Tabs are the Rex windows of the workspace on
// screen; the app reads them for us (@drovx/app's rex()) and redraws this shard when they change.
// With one tab (or none) it draws nothing: the panes get the room.
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const app = require("@drovx/app");

/** A tooltip with the action's key as the keymap has it now: "New tab (Leader C)". */
function withKey(words, action) {
  const a = app.keys().actions.find((x) => x.name === action);
  return a && a.keys.length > 0 ? `${words} (${a.keys[0]})` : words;
}

function tab(t, i) {
  const words = t.label || `Tab ${i + 1}`;
  return ui.row({ key: t.id, h: "full", px: 12, align: "center", hover: "hover", cursor: "pointer", onPress: () => app.showTab(t.id) }, [
    ui.text(words, { size: kit.size.md, weight: t.picked ? "semibold" : "regular", color: t.picked ? "text" : "muted", noWrap: true }),
    // The accent band, under the picked tab as the workspace list's is beside its pick.
    ui.box(Object.assign({ key: "band", pin: { left: 8, right: 8, bottom: 0 }, h: 2, radius: 1 }, t.picked && { fill: "accent" }), []),
  ]);
}

module.exports = {
  render() {
    const tabs = app.rex().tabs;
    if (tabs.length < 2) return ui.box({ w: "full", h: 0 }, []);
    return ui.col({ w: "full" }, [
      ui.row({ w: "full", h: kit.ROW + 12, pl: 8, pr: 8, gap: 2, align: "center", fill: "chrome" }, [
        ...tabs.map(tab),
        ui.box({ grow: 1 }, []),
        kit.iconButton("plus", () => app.newTab(), { key: "new", help: withKey("New tab", "tab.new") }),
      ]),
      kit.rule(),
    ]);
  },
};
