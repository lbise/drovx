// The chat: what an agent pane shows instead of its terminal. A built-in shard, one per agent
// pane: its conversation (the agent host's, over AHP) comes from @drovx/chat, which the app keeps
// connected and redraws this shard from as the answer streams in. The composer sends a prompt;
// the answer draws as Markdown. User messages and answers only, for now.
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const chat = require("@drovx/chat");

let draft = "";
// Why the last send did not go (the host's own refusals come in `notice`).
let refused = null;

function send(text) {
  const why = chat.send(text);
  if (why === null) {
    draft = "";
    refused = null;
  } else {
    refused = why;
  }
}

// The agent's state, when it is not simply there: starting, gone or failed.
function agentLine(st) {
  const a = st.agent || {};
  if (!st.connected) return { tone: "warning", text: st.status || "Connecting to the agent host…" };
  if (a.state === "failed" || a.state === "exited") return { tone: "danger", text: a.message || `The agent ${a.state}` };
  if (a.state === "starting") return { tone: "neutral", text: "Starting the agent…" };
  return null;
}

function header(st) {
  return ui.col({ key: "header", w: "full" }, [
    ui.row({ w: "full", h: kit.ROW, px: kit.PAD, gap: 8, align: "center" }, [
      kit.icon("robot", { color: "muted" }),
      kit.body(st.title || "Agent", { weight: "semibold", truncate: true, grow: 1, minW: 0 }),
      st.working && kit.chip("working", "accent"),
      st.working && kit.iconButton("stop", () => { refused = chat.cancel(); }, { key: "stop", help: "Stop the agent" }),
    ]),
    kit.rule(),
  ]);
}

function userMessage(t) {
  return ui.row({ w: "full", justify: "end" }, [
    ui.box({ shrink: true, minW: 0, ml: 48, fill: "surface", radius: 6, px: 12, py: 8 }, [
      ui.text(t.user, { size: kit.size.md, color: "text", selectable: true }),
    ]),
  ]);
}

function answer(t) {
  const running = t.state === "running";
  const parts = t.parts.map((p, i) => {
    if (p.kind === "error") {
      return ui.box({ key: `e${i}`, w: "full", fill: "danger-bg", radius: 6, px: 12, py: 8 }, [
        ui.text(p.text, { size: kit.size.md, color: "danger", selectable: true }),
      ]);
    }
    return ui.markdown(p.text, { key: p.id, streaming: running && i === t.parts.length - 1 });
  });
  if (t.state === "sending" || (running && t.parts.length === 0)) {
    parts.push(kit.meta(t.state === "sending" ? "Sending…" : "Thinking…", { key: "wait", color: "dim" }));
  }
  if (t.state === "cancelled") parts.push(kit.meta("Stopped", { key: "stopped", color: "dim" }));
  return ui.col({ w: "full", gap: 8 }, parts);
}

function transcript(st) {
  if (!st.loaded) return ui.col({ key: "loading", grow: 1, minH: 0, w: "full", center: true }, []);
  if (st.turns.length === 0) {
    return ui.col({ key: "empty", grow: 1, minH: 0, w: "full", center: true }, [
      kit.empty(`Ask ${st.title ? "about " + st.title : "the agent"}`, "Enter sends · Shift+Enter starts a new line"),
    ]);
  }
  return ui.col({ key: "transcript", grow: 1, minH: 0, w: "full", scrollY: true, stickBottom: true }, [
    ui.col({ w: "full", px: kit.PAD, py: 12, gap: 16 },
      st.turns.map((t) => ui.col({ key: t.id, w: "full", gap: 10, enter: "fade" }, [userMessage(t), answer(t)]))),
  ]);
}

function composer(st) {
  const line = agentLine(st);
  const notice = refused || st.notice;
  // Keyed, so the field keeps its place (and the focus) as the lines above it come and go.
  return ui.col({ key: "composer", w: "full", px: kit.PAD, pt: 8, pb: 12, gap: 6 }, [
    line && ui.row({ key: "agent", w: "full", gap: 6, align: "center" }, [kit.chip(line.text, line.tone)]),
    notice && ui.box({ key: "notice", w: "full" }, [kit.meta(notice, { color: "warning", noWrap: false })]),
    ui.box({ key: "field", w: "full", fill: "surface", border: "border", borderWidth: 1, radius: 6, px: 10, py: 8, maxH: 240, scrollY: true }, [
      ui.input({
        key: `composer:${st.id}`,
        value: draft,
        label: "Message to the agent",
        placeholder: st.working ? "The agent is working…" : "Ask the agent",
        onChange: (e) => { draft = e.value; },
        onSubmit: (e) => send(e.value),
      }),
    ]),
  ]);
}

module.exports = {
  render() {
    const st = chat.state();
    return ui.col({ w: "full", h: "full", fill: "canvas" }, [header(st), transcript(st), kit.rule(), composer(st)]);
  },
  saveHotState() {
    return { draft };
  },
  loadHotState(s) {
    if (s && typeof s.draft === "string") draft = s.draft;
  },
};
