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

const states = {
  needs: ["Needs you", "danger"], error: ["Error", "danger"], working: ["Working", "warning"],
  done: ["Done", "success"], idle: ["Idle", "muted"],
};

function agent(a, workspace, target) {
  const [word, color] = states[a.status] || ["No status", "muted"];
  const help = `${a.label} · ${word}`;
  return ui.row({ key: `agent:${target}:${a.id}`, w: "full", h: kit.CONTROL, pl: kit.PAD * 2, pr: kit.PAD, gap: 8, align: "center",
    hover: "hover", cursor: "pointer", role: "button", focusable: true, label: help, help,
    onPress: () => app.showAgent(workspace, a.tab, a.id, target) }, [
    kit.meta(a.label, { grow: 1, minW: 0, truncate: true, color: a.picked ? "text" : "muted", weight: a.picked ? "semibold" : "regular" }),
    kit.meta(word, { key: `state:${a.status}`, color, weight: "medium" }),
  ]);
}

function rows(list, target = "") {
  return list.flatMap(w => [row(w, target), ...(w.agents || []).map(a => agent(a, w.id, target))]);
}

function row(w, target) {
  return kit.item({ key: w.id, picked: w.picked, help: w.label, onPress: () => app.showWorkspace(w.id, target) }, [
    ui.text(w.label, { size: kit.size.md, weight: w.picked ? "semibold" : "regular", color: w.picked ? "text" : "muted", grow: 1, minW: 0, truncate: true }),
    kit.agentMark(w.status, (word) => `${word}: the most urgent agent here`),
    w.picked && ui.row({ align: "center" }, [
      kit.iconButton("pencil-simple", () => app.renameWorkspace(w.id), { key: "rename", size: kit.CONTROL - 4, help: withKey("Rename workspace", "workspace.rename") }),
      kit.iconButton("x", () => app.closeWorkspace(w.id), { key: "close", size: kit.CONTROL - 4, help: "Close workspace" }),
    ]),
  ]);
}

function group(host) {
  const target = host.target;
  const destination = target || "Local";
  const nickname = target && host.nickname;
  const warning = `Connection to ${destination} failed. Show details`;
  return ui.col({ w: "full", key: "host-" + target, pb: 8 }, [
    ui.row({ w: "full", h: kit.ROW, pl: kit.PAD, pr: kit.PAD - 10, gap: 6, align: "center" }, [
      kit.icon(target ? "hard-drive" : "desktop", { color: host.connected ? "muted" : "dim" }),
      kit.body(nickname || destination, { weight: "medium", grow: 1, minW: 0, truncate: true, help: destination }),
      host.error ? ui.box({ key: "warning:" + target, w: kit.CONTROL, h: kit.CONTROL, center: true, radius: 6,
        role: "button", label: warning, focusable: true, help: warning, hover: "warning-bg", cursor: "pointer",
        onPress: () => app.hostError(target, host.error) }, [kit.icon("warning", { color: "warning", weight: "fill", size: kit.size.lg })])
        : host.connected ? kit.iconButton("plus", () => app.newWorkspace(target), { key: "new-" + target, help: "New workspace on " + destination })
        : kit.meta(host.status || "Disconnected", { maxW: 96, truncate: true, help: host.status || "Disconnected" }),
    ]),
    !!nickname && kit.meta(target, { w: "full", px: kit.PAD, pb: 4, truncate: true, help: target }),
    ...rows(host.workspaces, target),
    !host.error && host.connected && !!host.status && kit.meta(host.status, { w: "full", px: kit.PAD, color: "warning", truncate: true, help: host.status }),
  ]);
}

// Keep the limits outside the scrolling workspace list. A missing reading isn't zero.
function usage() {
  const data = app.usage();
  if (!data || (!data.providers.length && !data.error)) return null;
  const open = () => app.showTab("drovx:usage");
  const large = kit.size.xs >= 14;
  const line = large ? ui.col : ui.row;
  return ui.col({ key: "usage", w: "full", maxH: large ? 330 : 220, shrink: true, minH: 0 }, [
    kit.rule(),
    ui.row({ w: "full", h: kit.ROW, px: kit.PAD, align: "center", hover: "hover", cursor: "pointer", onPress: open, help: withKey("Open usage", "app.usage") }, [
      kit.label("Usage", { grow: 1 }), kit.icon("caret-right", { size: kit.size.xs }),
    ]),
    ui.col({ w: "full", minH: 0, shrink: true, scrollY: true, pb: 8 }, [
      data.error && kit.meta("Cannot read Pi logins", { px: kit.PAD, color: "warning", help: data.error }),
      ...data.providers.map(p => {
        const windows = p.windows.filter(w => w.percent != null);
        const info = p.error || p.note || (p.loading ? "Loading…" : "No limits");
        return line({ key: p.id, w: "full", gap: 6, px: kit.PAD, py: 4, hover: "hover", cursor: "pointer", onPress: open, help: p.error || "Open usage" }, [
          kit.meta(p.name, { color: p.error ? "warning" : "text", w: large ? "full" : kit.size.xs * 5.2, truncate: true, weight: "medium" }),
          windows.length ? ui.col(large ? { w: "full", gap: 4 } : { grow: 1, minW: 0, gap: 4 }, windows.map(w => {
            const label = { "5 hours": "5h", Weekly: "7d", Monthly: "1mo", "Local cap": "Cap" }[w.label] || w.label;
            const pct = w.percent;
            const tone = p.error ? "muted" : pct >= 95 ? "danger" : pct >= 80 ? "warning" : "blue";
            const help = (p.error ? "Last known · " : "") + w.label + " · " + Number(pct.toFixed(2)) + "% used" + (w.reset ? " · Resets " + new Date(w.reset).toString() : "");
            return ui.row({ w: "full", key: w.label, gap: 4, align: "center", help }, [
              kit.meta(label, { w: kit.size.xs * 2.6, truncate: true }),
              ui.box({ grow: 1, minW: 0, h: 4, fill: "border", radius: 2 }, [
                pct > 0 && ui.box({ w: Math.min(pct, 100) + "%", h: "full", fill: tone, radius: 2 }, []),
              ]),
              kit.meta((p.error ? "~" : "") + Math.round(pct) + "%", { w: kit.size.xs * 3.2, textAlign: "end", truncate: true, help, color: pct >= 80 ? tone : "text" }),
            ]);
          })) : kit.meta(info, { grow: 1, minW: 0, truncate: true, help: info }),
        ]);
      }),
    ]),
  ]);
}

module.exports = {
  render() {
    const rex = app.rex();
    const grouped = rex.hosts && rex.hosts.length > 1;
    return ui.col({ grow: 1, h: "full" }, [
      ui.row({ w: "full", h: kit.ROW + 12, pl: kit.PAD, pr: kit.PAD - 10, align: "center" }, [
        kit.label("Workspaces", { grow: 1 }),
        !grouped && kit.iconButton("plus", () => app.newWorkspace(), { key: "new", help: withKey("New workspace", "workspace.new") }),
      ]),
      ui.col({ key: "list", w: "full", grow: 1, minH: 0, scrollY: true }, grouped ? rex.hosts.map(group) : rows(rex.workspaces, rex.target)),
      !grouped && rex.status && ui.box({ key: "status", w: "full", px: kit.PAD, py: 10 }, [kit.meta(rex.status, { color: "warning", noWrap: false })]),
      usage(),
    ]);
  },
};
