// The workspace's tabs, in the window's top bar beside the settings button: a built-in shard.
// Tabs are the workspace's Rex windows and, when open, local tabs; the app reads them for us (@drovx/app's
// rex()) and redraws this shard when they change. The tab on screen fills the window; Ctrl+1 to
// 9 go to the tab of that number, and a tab's × closes it with every pane in it. Each tab is
// marked with the most urgent agent status in it (t.status: needs, error, working, done, idle).
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const app = require("@drovx/app");

/** A tooltip with the action's key as the keymap has it now: "New tab (Leader C)". */
function withKey(words, action) {
  const a = app.keys().actions.find((x) => x.name === action);
  return a && a.keys.length > 0 ? `${words} (${a.keys[0]})` : words;
}

function tab(t, i) {
  const look = t.picked ? { fill: "canvas" } : { hover: "hover" };
  return ui.row(Object.assign({ key: t.id, h: "full", maxW: 240, minW: 72, shrink: true, pl: 8, pr: 2, gap: 4, align: "center",
    cursor: "pointer", help: withKey(t.title || t.label, `tab.go_${i + 1}`), onPress: () => app.showTab(t.id) }, look), [
    i < 9 && kit.meta(String(i + 1), { color: "dim" }),
    kit.icon(t.icon || "terminal", { key: "app", color: t.picked ? "text" : "muted" }),
    ui.text(t.label, { size: kit.size.md, weight: t.picked ? "semibold" : "regular", color: t.picked ? "text" : "muted", truncate: true, grow: 1, minW: 0 }),
    kit.agentMark(t.status, (word) => `${word}: the most urgent agent in this tab`),
    kit.iconButton("x", () => app.closeTab(t.id), { key: "close", size: kit.CONTROL - 6, help: t.local ? "Close " + t.label : "Close the tab and every pane in it" }),
    // The accent band along the picked tab's bottom edge.
    ui.box(Object.assign({ key: "band", pin: { left: 8, right: 8, bottom: 0 }, h: 2, radius: 1 }, t.picked && { fill: "accent" }), []),
  ]);
}

module.exports = {
  render() {
    const rex = app.rex();
    const workspace = rex.workspaces.some((w) => w.picked);
    return ui.row({ grow: 1, minW: 0, h: "full", gap: 1, align: "center" }, [
      ...rex.tabs.map(tab),
      workspace && kit.iconButton("plus", () => app.newTab(), { key: "new", help: withKey("New tab", "tab.new") }),
      ui.box({ grow: 1 }, []),
      kit.iconButton("gauge", () => app.showTab("drovx:usage"), { key: "usage", help: withKey("Usage", "app.usage"), active: rex.tabs.some(t => t.id === "drovx:usage" && t.picked) }),
    ]);
  },
};
