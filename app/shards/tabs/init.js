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

function shardButton(action, icon, label, active) {
  return kit.iconButton(icon, () => app.shard(action), { key: action, help: withKey(label, action), active });
}

module.exports = {
  render() {
    const rex = app.rex();
    const workspace = rex.workspaces.some((w) => w.picked);
    return ui.row({ grow: 1, minW: 0, h: "full", gap: 1, align: "center" }, [
      ui.row({ key: "strip", grow: 1, minW: 0, h: "full", align: "center", scrollX: true, gap: 1 }, [
        ...rex.tabs.map(tab),
        workspace && kit.iconButton("plus", () => app.newTab(), { key: "new", help: withKey("New tab", "tab.new") }),
      ]),
      rex.preview && kit.meta(`Preview: ${rex.preview}`, { truncate: true, maxW: 144, minW: 0, shrink: true }),
      (rex.preview || rex.tabs.some(t => t.picked && t.pinnable)) && shardButton("shard.pin", "push-pin", "Pin to sidebar"),
      rex.preview ? shardButton("shard.move_to_tab", "x", "End preview and keep the tab")
        : rex.sidebarVisible && shardButton("shard.move_to_tab", "push-pin-slash", "Move to tab"),
      !rex.preview && rex.sidebar && ui.row({ key: "shard.switch", maxW: 144, h: kit.CONTROL, radius: 6, px: 6, gap: 4, align: "center",
        cursor: "pointer", hover: "raised", help: withKey("Switch pinned shard: " + rex.sidebar, "shard.switch"),
        onPress: () => app.shard("shard.switch") }, [
        kit.body(rex.sidebar, { color: rex.sidebarVisible ? "text" : "muted", truncate: true, minW: 0, shrink: true }),
        kit.icon("caret-down"),
      ]),
      !rex.preview && rex.sidebar && shardButton("shard.sidebar", "sidebar-simple", rex.sidebarVisible ? "Hide sidebar" : "Show sidebar", rex.sidebarVisible),
      rex.hasShards === false
        ? ui.row({ key: "shard.new", h: kit.CONTROL, radius: 6, px: 8, gap: 4, align: "center", cursor: "pointer", hover: "raised",
            help: withKey("Ask an agent to build your first panel", "shard.new"), onPress: () => app.shard("shard.new") }, [
            kit.icon("plus-square"), kit.body("New panel"),
          ])
        : shardButton("shard.new", "plus-square", "New panel"),
      shardButton("shard.pick", "squares-four", "Open shard picker"),
      kit.iconButton("gauge", () => app.showTab("drovx:usage"), { key: "usage", help: withKey("Usage", "app.usage"), active: rex.tabs.some(t => t.id === "drovx:usage" && t.picked) }),
    ]);
  },
};
