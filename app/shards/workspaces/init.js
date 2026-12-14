// The workspace list: a built-in shard beside the panes. Workspaces are Rex sessions; the app
// reads them for us (@drovx/app's rex()) and redraws this shard when they change. Each one is
// marked with the most urgent agent status in it (w.status: needs, error, working, done, idle).
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const app = require("@drovx/app");

/** A tooltip with the action's key as the keymap has it now: "New tab (Leader C)". */
function withKey(words, action) {
  const a = app.keys().actions.find((x) => x.name === action);
  return a && a.keys.length > 0 ? `${words} (${a.keys[0]})` : words;
}

function row(w) {
  return kit.item({ key: w.id, picked: w.picked, onPress: () => app.showWorkspace(w.id) }, [
    ui.text(w.label, { size: kit.size.md, weight: w.picked ? "semibold" : "regular", color: w.picked ? "text" : "muted", grow: 1, minW: 0, truncate: true }),
    kit.agentMark(w.status, (word) => `${word}: the most urgent agent here`),
    w.picked && kit.iconButton("x", () => app.closeWorkspace(w.id), { key: "close", size: kit.CONTROL - 4, help: "Close workspace" }),
  ]);
}

module.exports = {
  render() {
    const rex = app.rex();
    return ui.col({ grow: 1, h: "full" }, [
      ui.row({ w: "full", h: kit.ROW + 12, pl: kit.PAD, pr: kit.PAD - 10, align: "center" }, [
        kit.label("Workspaces", { grow: 1 }),
        kit.iconButton("plus", () => app.newWorkspace(), { key: "new", help: withKey("New workspace", "workspace.new") }),
      ]),
      ui.col({ key: "list", w: "full", grow: 1, minH: 0, scrollY: true }, rex.workspaces.map(row)),
      rex.status && ui.box({ key: "status", w: "full", px: kit.PAD, py: 10 }, [kit.meta(rex.status, { color: "warning", noWrap: false })]),
    ]);
  },
};
