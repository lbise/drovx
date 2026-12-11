// The chat: what an agent pane shows instead of its terminal. A built-in shard, one per agent
// pane: its conversation (the agent host's, over AHP) comes from @drovx/chat, which the app keeps
// connected and redraws this shard from as the answer streams in.
//
// The composer (its keys are the keymap's `chat.*` actions; these are the defaults): Enter sends
// (while the agent works, it steers: delivered after the current step), Alt+Enter queues a
// follow-up while it works (delivered when it finishes), Shift+Enter breaks the line, Esc stops
// the agent (its pending messages come back to the composer). Both kinds show above the composer
// until the agent takes them. `/` completes the agent's commands, skills and prompt templates
// (Up, Down, Tab or Enter to pick, Esc to close). Up in an empty composer brings back the last
// message sent. The draft outlives drovx (@drovx/chat keeps it).
//
// The header shows the agent's model, its thinking level and its status (Idle, Working, Error).
// Ctrl+P (`chat.model`, or `/model`) opens the model picker over the composer, whose field then
// filters it (Up, Down, Enter or Tab to pick, Esc to close; the draft comes back after);
// `/model NAME` picks the one model NAME matches, else opens the picker on what it matches.
// Shift+Tab (`chat.thinking`) goes to the model's next thinking level. drovx's own `/` commands
// (source `drovx`) run in the chat and never reach the agent.
//
// Ctrl+Shift+M (`chat.conversations`, or the header's button) opens the conversation menu over
// the composer: New conversation; Resume, the folder's conversations newest first (title, last
// activity, message count; a first message that called a skill reads as its prompt, the skill
// as a chip; the picked row shows the whole prompt, or a named one's under its name); Fork,
// Leo's messages newest first, skill calls read the same way (a new conversation of the turns
// before the one picked, its text back in the composer; each message also has its own fork
// button); Compact, whose field takes optional instructions. The field filters the lists; Up,
// Down, Enter or Tab, Esc as in the model picker. `/new`, `/resume [NAME]`, `/fork [TEXT]` and
// `/compact [INSTRUCTIONS]` do the same. While the agent works they are refused, with why. A
// compaction shows in the conversation where it happened: running, then the tokens it saved
// (it opens to the summary), or why it failed.
//
// Each turn reads as Leo's message, one work line for the agent's work (its steps counted by
// kind, the step running now while it works, how long it took), then the answer as Markdown.
// The work line opens to the steps in order, thinking included; a step opens to its input and
// output, an edit's diff, the picture a tool read. Failed and stopped steps are marked.
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const chat = require("@drovx/chat");

// The composer's text; null until read from the conversation, which keeps it across restarts.
let draft = null;
// The last message sent (Up in an empty composer brings it back).
let lastSent = null;
// The completion picked in the `/` menu, and the text the menu was closed on (Esc).
let picked = 0;
let dismissed = null;
// Why the last send did not go (the host's own refusals come in `notice`).
let refused = null;
// The picker over the composer, while open: which (`model`, `menu`, `resume`, `fork`,
// `compact`), what is typed in its field (a filter, or compact's instructions), and the row
// Enter takes.
let picker = null;
// The compactions opened to their summary.
let openCompactions = {};
// The turns whose work line is open, and the steps open (`turn/step`).
let openWork = {};
let openSteps = {};
// While the agent works, a tick each second keeps the work line's time running: the timer's
// callback redraws the chat, and the redraw sets the next one while the agent still works.
let ticking = false;

function tick() {
  ticking = false;
}

// A step's icon, by what it does.
const ICONS = { read: "file-text", edit: "pencil-simple", command: "terminal", search: "magnifying-glass", other: "wrench", thinking: "brain", text: "chat-text" };

function seconds(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${s % 60} s`;
  return `${Math.floor(s / 3600)} h ${Math.floor(s / 60) % 60} min`;
}

// Long output is cut, so a huge log does not slow the chat: the first lines, and how many more.
const MAX_LINES = 400;
function cut(text) {
  const lines = text.split("\n");
  if (lines.length <= MAX_LINES) return text;
  return lines.slice(0, MAX_LINES).join("\n") + `\n… ${lines.length - MAX_LINES} more lines`;
}

function setDraft(text) {
  draft = text;
  chat.setDraft(text);
  chat.complete(text);
  picked = 0;
}

// ---- The model picker and drovx's own commands -------------------------------------------------

function openPicker(kind, filter) {
  picker = { kind, filter: filter || "", at: 0 };
  refused = null;
  if (kind === "resume") chat.listConversations();
}

// Whether `said` has every word of `filter`.
function matches(said, filter) {
  const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
  const text = said.toLowerCase();
  return words.every((w) => text.includes(w));
}

// The models whose name, ID or provider has every word of `filter`.
function modelsMatching(filter) {
  return chat.models().filter((m) => matches(`${m.name} ${m.id} ${m.provider || ""}`, filter));
}

function chooseModel(m) {
  picker = null;
  if (!m.current) refused = chat.setModel(m.id);
}

// ---- Conversations -------------------------------------------------------------------------------

function newConversation() {
  picker = null;
  refused = chat.newConversation();
}

function resume(c) {
  picker = null;
  if (!c.current) refused = chat.resume(c.id);
}

// Forks from turn `t`'s message: its text comes back to the composer, unless a draft is there.
function forkFrom(t) {
  picker = null;
  refused = chat.fork(t.id);
  if (refused === null && !draft) setDraft(t.user);
}

function compact(instructions) {
  picker = null;
  refused = chat.compact(instructions || "");
}

// The conversation menu's rows.
const MENU = [
  { key: "menu:new", icon: "plus", label: "New conversation", detail: "Start again, empty", run: () => newConversation() },
  { key: "menu:resume", icon: "clock-counter-clockwise", label: "Resume…", detail: "One of this folder's conversations", run: () => openPicker("resume") },
  { key: "menu:fork", icon: "git-fork", label: "Fork…", detail: "A new conversation from one of your messages", run: () => openPicker("fork") },
  { key: "menu:compact", icon: "arrows-in-simple", label: "Compact…", detail: "Summarize the conversation to free the context", run: () => openPicker("compact") },
];

// A message that calls a skill (`/skill:NAME text`, which Pi keeps as the skill's text in a
// `<skill name="NAME" …>` block, then the text): `{ skill, text }`; else `{ skill: null, text }`.
function skillCall(said) {
  const m = /^\s*<skill name="([^"]+)"[^>]*>[\s\S]*?<\/skill>\s*/.exec(said);
  return m ? { skill: m[1], text: said.slice(m[0].length) } : { skill: null, text: said };
}

// Text on one line.
function oneLine(text) {
  return text.split(/\s+/).filter(Boolean).join(" ");
}

// Leo's messages to fork from, newest first.
function forkable(st) {
  return st.turns.filter((t) => t.user && t.state !== "sending" && t.state !== "running").reverse();
}

// The open picker's rows, its filter applied: { key, label, chip, detail, aside, current, run },
// and what the picked row shows of itself beyond its one line: `full` in place of the label, or
// a `note` under it (both wrap over a few lines).
function pickerRows(st) {
  const f = picker.filter;
  if (picker.kind === "model") {
    return modelsMatching(f).map((m) => ({ key: `model:${m.id}`, label: m.name, aside: m.provider, current: m.current, run: () => chooseModel(m) }));
  }
  if (picker.kind === "menu") return MENU.filter((m) => matches(m.label, f));
  if (picker.kind === "resume") {
    const list = (st.conversations && st.conversations.items) || [];
    return list.filter((c) => matches(`${c.title} ${c.skill || ""} ${c.prompt || ""}`, f)).map((c) => {
      // The title is the first message on one line, unless the conversation was named.
      const prompt = oneLine(c.prompt || "");
      const named = !prompt.startsWith(c.title.replace(/\u2026$/, ""));
      return {
      key: `conversation:${c.id}`, label: c.title, current: c.current, run: () => resume(c),
      chip: c.skill && !c.title.startsWith("/skill:") ? `skill:${c.skill}` : null,
      full: !named && prompt ? prompt : null, note: named && prompt ? prompt : null,
      detail: [c.modifiedAt != null && kit.ago(c.modifiedAt), `${c.messages} message${c.messages === 1 ? "" : "s"}`].filter(Boolean).join(" · "),
      };
    });
  }
  if (picker.kind === "fork") {
    return forkable(st).map((t) => Object.assign({ t }, skillCall(t.user))).filter((m) => matches(`${m.skill || ""} ${m.text}`, f)).map((m) => ({
      key: `forkrow:${m.t.id}`, label: oneLine(m.text) || `/skill:${m.skill}`, chip: m.skill && m.text.trim() ? `skill:${m.skill}` : null,
      full: oneLine(m.text), run: () => forkFrom(m.t),
    }));
  }
  return [];
}

// What the picker says when it has no rows.
function pickerEmpty(st) {
  const f = picker.filter;
  if (picker.kind === "model") return chat.models().length === 0 ? "The agent has not listed its models yet" : `No model matches "${f}"`;
  if (picker.kind === "resume") {
    const c = st.conversations;
    if (c && c.error) return c.error;
    if (!c || (c.loading && c.items.length === 0)) return "Reading the folder's conversations…";
    return c.items.length === 0 ? "No conversations in this folder yet" : `No conversation matches "${f}"`;
  }
  if (picker.kind === "fork") return forkable(st).length === 0 ? "No message to fork from yet" : `No message matches "${f}"`;
  return `Nothing matches "${f}"`;
}

const PLACEHOLDERS = {
  model: "Filter the models · Enter picks · Esc closes",
  menu: "Filter · Enter picks · Esc closes",
  resume: "Filter the conversations · Enter resumes · Esc closes",
  fork: "Filter your messages · Enter forks · Esc closes",
  compact: "What the summary should keep (optional) · Enter compacts · Esc closes",
};

const LABELS = { model: "Filter the models", menu: "Filter the conversation menu", resume: "Filter the conversations", fork: "Filter your messages", compact: "What the summary should keep" };

// drovx's own `/` commands (the host lists them with source `drovx`): run here, never sent.
const BUILTINS = {
  new: () => newConversation(),
  // `/resume`: the folder's conversations; `/resume NAME`: those NAME matches.
  resume: (arg) => openPicker("resume", arg),
  fork: (arg) => openPicker("fork", arg),
  // The rest of the line says what the summary should keep.
  compact: (arg) => compact(arg),
  // `/model`: the picker; `/model NAME`: the one model NAME is (or matches), else the picker on it.
  model(arg) {
    if (!arg) return openPicker("model");
    const q = arg.toLowerCase();
    const exact = chat.models().filter((m) => m.id.toLowerCase() === q || m.name.toLowerCase() === q);
    const found = exact.length === 1 ? exact : modelsMatching(arg);
    if (found.length === 1) chooseModel(found[0]);
    else openPicker("model", arg);
  },
};

// The built-in `text` runs, if it is one (`/name args`).
function builtin(text) {
  const m = /^\/(\S+)(?:\s+([\s\S]*))?$/.exec(text.trim());
  const run = m && Object.prototype.hasOwnProperty.call(BUILTINS, m[1]) && BUILTINS[m[1]];
  return run ? () => run((m[2] || "").trim()) : null;
}

// Sends `text`: `how` is send (a new turn), steer or followUp. A built-in runs instead.
function send(text, how) {
  if (!text.trim()) return;
  const run = builtin(text);
  if (run) {
    setDraft("");
    run();
    return;
  }
  const why = how === "steer" ? chat.steer(text) : how === "followUp" ? chat.followUp(text) : chat.send(text);
  if (why === null) {
    lastSent = text.trim();
    setDraft("");
    refused = null;
  } else {
    refused = why;
  }
}

// The `/` menu's items for the composer's text: the completions, narrowed to what is typed now
// (an answer may be for a shorter text), unless closed on it.
function menuItems(st) {
  const c = st.completions;
  if (!c || !/^\/\S*$/.test(draft) || dismissed === draft) return [];
  return c.items.filter((it) => (it.label || "").startsWith(draft));
}

function pick(it) {
  if (it.source === "drovx") {
    const run = builtin(it.label || "");
    if (run) {
      setDraft("");
      run();
      return;
    }
  }
  const start = it.start != null ? it.start : 0;
  const end = it.end != null ? it.end : draft.length;
  setDraft(draft.slice(0, start) + it.insert + draft.slice(end));
}

// The message sent last: this run's, else the newest pending or turn.
function recall(st) {
  const sent = [...st.turns.map((t) => t.user), ...(st.pending || []).map((p) => p.text)].filter(Boolean);
  const last = lastSent || sent[sent.length - 1];
  if (last) setDraft(last);
}

// Esc: stops the agent; what was pending comes back to the composer, above what is in it.
function stop(st) {
  const back = (st.pending || []).map((p) => p.text);
  if (back.length) setDraft([...back, draft].filter(Boolean).join("\n\n"));
  refused = chat.cancel();
}

// The `/` menu's own keys, which come before the composer's while it is open.
const MENU_KEYS = ["up", "down", "tab", "enter", "escape"];

// The keys the composer handles itself, now (`K`: the keymap's, from chat.keys()).
function composerKeys(st, items, K) {
  if (picker) return [...MENU_KEYS, ...K.model.keys, ...K.conversations.keys];
  const keys = [...K.send.keys, ...K.followUp.keys, ...K.model.keys, ...K.thinking.keys, ...K.conversations.keys];
  if (items.length) keys.push(...MENU_KEYS);
  if (st.working) keys.push(...K.stop.keys);
  if (draft === "") keys.push(...K.recall.keys);
  return keys;
}

// A key while the picker is open: its rows' keys (compact's Enter compacts); Esc or the
// picker's own key closes it, the other picker's key opens that one.
function onPickerKey(e, st, K) {
  const model = picker.kind === "model";
  if (e.chord === "escape" || (model ? K.model : K.conversations).keys.includes(e.chord)) {
    picker = null;
    return;
  }
  if (K.model.keys.includes(e.chord)) return openPicker("model");
  if (K.conversations.keys.includes(e.chord)) return openPicker("menu");
  if (picker.kind === "compact") {
    if (e.chord === "enter" || e.chord === "tab") compact(picker.filter);
    return;
  }
  const rows = pickerRows(st);
  if (rows.length === 0) return;
  const at = Math.min(picker.at, rows.length - 1);
  if (e.chord === "up" || e.chord === "down") picker.at = (at + (e.chord === "up" ? rows.length - 1 : 1)) % rows.length;
  else rows[at].run();
}

function onKey(e, st, items, K) {
  if (picker) return onPickerKey(e, st, K);
  if (K.model.keys.includes(e.chord)) return openPicker("model");
  if (K.conversations.keys.includes(e.chord)) return openPicker("menu");
  if (K.thinking.keys.includes(e.chord)) {
    refused = chat.cycleThinking();
    return;
  }
  if (items.length && MENU_KEYS.includes(e.chord)) {
    if (e.chord === "up" || e.chord === "down") picked = (picked + (e.chord === "up" ? items.length - 1 : 1)) % items.length;
    else if (e.chord === "escape") dismissed = draft;
    else pick(items[Math.min(picked, items.length - 1)]);
    return;
  }
  if (K.send.keys.includes(e.chord)) send(e.value, st.working ? "steer" : "send");
  else if (K.followUp.keys.includes(e.chord)) send(e.value, st.working ? "followUp" : "send");
  else if (K.stop.keys.includes(e.chord) && st.working) stop(st);
  else if (K.recall.keys.includes(e.chord) && e.value === "") recall(st);
}

// What the placeholder says, with the keys as bound (an unbound action is left out).
function hint(st, K) {
  const say = (k, words) => k.label && `${k.label} ${words}`;
  const parts = st.working
    ? [say(K.send, "steers"), say(K.followUp, "queues"), say(K.stop, "stops")]
    : ["Ask the agent", "/ for commands"];
  return parts.filter(Boolean).join(" · ");
}

// The agent's state, when it is not simply there: starting, gone or failed. A pane whose host
// is gone (`ended`) says so; one reconnecting says it is on its way back.
function agentLine(st) {
  const a = st.agent || {};
  if (!st.connected) return { tone: st.ended ? "danger" : "warning", text: st.status || "Connecting to the agent host…" };
  if (a.state === "failed" || a.state === "exited") return { tone: "danger", text: a.message || `The agent ${a.state}` };
  if (a.state === "starting") return { tone: "neutral", text: "Starting the agent…" };
  return null;
}

// The agent status as the header shows it: its word and tone (Working in the theme's working
// colour, Error in danger).
const STATUS = { idle: ["Idle", "neutral"], working: ["Working", "warning"], error: ["Error", "danger"] };

// A quiet control in the header: words (and an icon), pressable, with its key in the help.
function headerControl(key, iconName, words, onPress, help, props) {
  return ui.row(Object.assign({ key, h: kit.CONTROL, px: 6, gap: 4, align: "center", radius: 4, help },
    onPress && { hover: "raised", press: "selected", cursor: "pointer", onPress }, props), [
    kit.icon(iconName, { size: kit.size.sm, color: "dim" }),
    ui.text(words, { size: kit.size.xs, color: "muted", truncate: true, minW: 0 }),
  ]);
}

function header(st) {
  const K = chat.keys();
  const close = K.close;
  const withKey = (words, k) => (k && k.label ? `${words} (${k.label})` : words);
  const status = STATUS[st.agentStatus] || STATUS.idle;
  const levels = st.thinkingLevels || [];
  return ui.col({ key: "header", w: "full" }, [
    ui.row({ w: "full", h: kit.ROW, pl: kit.PAD, pr: kit.PAD - 6, gap: 6, align: "center" }, [
      kit.icon("robot", { color: "muted" }),
      kit.body(st.title || "Agent", { weight: "semibold", truncate: true, grow: 1, minW: 0 }),
      st.model && headerControl("model", "cpu", st.model.name, () => openPicker("model"), withKey(`${st.model.name} (${st.model.provider}): pick the model`, K.model), { shrink: true, minW: 0, maxW: 200 }),
      st.thinking && headerControl("thinking", "brain", st.thinking, levels.length > 1 ? () => { refused = chat.cycleThinking(); } : null,
        levels.length > 1 ? withKey(`Thinking: ${st.thinking}; next level`, K.thinking) : "This model does not think"),
      st.loaded && kit.chip(status[0], status[1], { key: "status" }),
      st.working && kit.iconButton("stop", () => stop(st), { key: "stop", help: "Stop the agent (Esc)" }),
      kit.iconButton("chats", () => openPicker("menu"), { key: "conversations", help: withKey("New, resume, fork or compact the conversation", K.conversations) }),
      kit.iconButton("x", () => chat.close(), { key: "close", help: close && close.label ? `Close the pane (${close.label})` : "Close the pane" }),
    ]),
    kit.rule(),
  ]);
}

function userMessage(t) {
  const done = t.state !== "sending" && t.state !== "running";
  return ui.row({ w: "full", pl: 48, justify: "end", align: "center", gap: 4 }, [
    done && kit.iconButton("git-fork", () => forkFrom(t), { key: `fork:${t.id}`, help: "Fork: a new conversation from this message" }),
    ui.box({ key: "bubble", shrink: true, minW: 0, fill: "surface", radius: 6, px: 12, py: 8 }, [
      ui.text(t.user, { size: kit.size.md, color: "text", selectable: true }),
    ]),
  ]);
}

// A block of monospaced text (a step's input or output), selectable, scrolling when long.
function codeBlock(key, text, color) {
  return ui.box({ key, w: "full", fill: "surface", radius: 4, px: 10, py: 6, maxH: 320, scrollY: true }, [
    ui.text(cut(text), { size: kit.size.xs, mono: true, color: color || "text", selectable: true }),
  ]);
}

// What an open step shows: thinking or text as Markdown; a tool call's input, its pictures, its
// diff (an edit) and its output.
function stepBody(t, s) {
  const d = chat.step(t.id, s.id);
  if (!d) return null;
  const parts = [];
  if (d.kind === "thinking") {
    // Thinking reads quieter than the answer.
    parts.push(ui.text(d.text || "", { key: "text", size: kit.size.xs, color: "muted", selectable: true, w: "full" }));
  } else if (d.kind === "text") {
    parts.push(ui.markdown(d.text || "", { key: "text" }));
  } else {
    const facts = [d.exitCode != null && `exit ${d.exitCode}`, d.durationMs != null && seconds(d.durationMs)].filter(Boolean);
    if (d.input) parts.push(kit.label("Input", { key: "input-label" }), codeBlock("input", d.input));
    (d.images || []).forEach((src, i) => parts.push(ui.col({ key: `image-${i}`, w: "full" }, [
      ui.image({ src, label: `Picture the agent read (${s.label})`, maxW: 480, maxH: 360, radius: 4 }),
    ])));
    if (d.diff) parts.push(kit.label("Diff", { key: "diff-label" }), ui.markdown("```diff\n" + d.diff.replace(/\n$/, "") + "\n```", { key: "diff" }));
    if (d.output) parts.push(kit.label("Output", { key: "output-label" }), codeBlock("output", d.output, d.state === "failed" ? "danger" : "text"));
    if (d.error) parts.push(codeBlock("error", d.error, "danger"));
    if (facts.length) parts.push(kit.meta(facts.join(" · "), { key: "facts", color: "dim" }));
  }
  return ui.col({ key: "body", w: "full", pl: 28, pr: 4, pt: 2, pb: 8, gap: 6 }, parts);
}

// One step of the work: its icon, its label, and its state when that is news.
function step(t, s) {
  const key = `${t.id}/${s.id}`;
  const open = !!openSteps[key];
  const failed = s.state === "failed";
  const marker = s.state === "running" ? ui.box({ key: "spin", center: true, loop: "spin:1" }, [kit.icon("circle-notch", { size: kit.size.xs })])
    : failed ? kit.chip("failed", "danger", { key: "mark" })
    : s.state === "cancelled" ? kit.chip("stopped", "warning", { key: "mark" })
    : s.state === "waiting" ? kit.chip("waiting", "info", { key: "mark" })
    : null;
  const mono = s.kind === "tool";
  return ui.col({ key: s.id, w: "full" }, [
    ui.row({
      key: `step:${key}`, w: "full", minH: kit.CONTROL, px: 4, gap: 8, align: "center", radius: 4, hover: "hover", cursor: "pointer",
      help: open ? "Close the step" : "Open the step", onPress: () => { openSteps[key] = !open; },
    }, [
      kit.icon(open ? "caret-down" : "caret-right", { size: kit.size.xs, color: "dim" }),
      kit.icon(ICONS[s.group] || "wrench", { size: kit.size.md, color: failed ? "danger" : "muted" }),
      ui.text(s.label, { size: kit.size.xs, mono, color: failed ? "danger" : s.kind === "tool" ? "text" : "muted", truncate: true, grow: 1, minW: 0 }),
      marker,
    ]),
    open && stepBody(t, s),
  ]);
}

// The work line: what the agent did this turn, counted by kind, how long it took; while it works,
// the step running now. It opens to the steps.
function workLine(t) {
  const w = t.work;
  const open = !!openWork[t.id];
  const running = t.state === "running";
  const ms = w.duration != null ? w.duration : w.startedAt != null ? Date.now() - w.startedAt : null;
  const words = [];
  if (w.summary) words.push({ text: w.summary, color: "muted" });
  if (running && w.current) words.push({ text: (words.length ? " · " : "") + w.current, color: "text", mono: true });
  if (w.failed) words.push({ text: ` · ${w.failed} failed`, color: "danger" });
  if (t.state === "cancelled") words.push({ text: " · stopped", color: "warning" });
  if (ms != null) words.push({ text: ` · ${seconds(ms)}`, color: "dim" });
  const head = ui.row({
    key: `work:${t.id}`, w: "full", minH: kit.CONTROL, px: 4, gap: 8, align: "center", radius: 4, hover: "hover", cursor: "pointer",
    help: open ? "Hide the steps" : "Show every step", onPress: () => { openWork[t.id] = !open; },
  }, [
    running ? ui.box({ key: "spin", center: true, loop: "spin:1" }, [kit.icon("circle-notch", { size: kit.size.md, color: "accent" })])
      : kit.icon(open ? "caret-down" : "caret-right", { key: "caret", size: kit.size.md, color: "dim" }),
    ui.rich(words.map((r) => Object.assign({ size: kit.size.xs }, r)), { truncate: true, grow: 1, minW: 0 }),
  ]);
  return ui.col({ key: "work", w: "full", gap: 2 }, [
    head,
    open && ui.col({ key: "steps", w: "full", pl: 8, gap: 0, enter: "fade" }, w.steps.map((s) => step(t, s))),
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
  if (t.state === "sending" || (running && t.parts.length === 0 && !t.work)) {
    parts.push(kit.meta(t.state === "sending" ? "Sending…" : "Thinking…", { key: "wait", color: "dim" }));
  }
  if (t.state === "cancelled") parts.push(kit.meta("Stopped", { key: "stopped", color: "dim" }));
  return ui.col({ key: "answer", w: "full", gap: 8 }, parts);
}

// Tokens as the line says them: 150k.
function tokens(n) {
  return n >= 1000 ? `${Math.round(n / 1000)}k` : `${n}`;
}

// A compaction where it happened in the conversation: a quiet divider saying it runs, what it
// saved (it opens to the summary), or why it failed.
function compactionLine(c) {
  const open = !!openCompactions[c.id];
  const auto = c.reason === "threshold" || c.reason === "overflow" ? " (automatic)" : "";
  const said = c.state === "running" ? [{ text: `Compacting the conversation${auto}…`, color: "muted" }]
    : c.state === "done" ? [{ text: `Compacted${auto}`, color: "muted" }, c.tokensBefore != null && { text: ` · ${tokens(c.tokensBefore)}${c.tokensAfter != null ? ` → ${tokens(c.tokensAfter)}` : ""} tokens`, color: "dim" }]
    : c.state === "failed" ? [{ text: "Compaction failed", color: "danger" }, c.error && { text: `: ${c.error}`, color: "danger" }]
    : [{ text: "Compaction stopped", color: "warning" }];
  const icon = c.state === "running" ? ui.box({ key: "spin", center: true, loop: "spin:1" }, [kit.icon("circle-notch", { size: kit.size.sm, color: "accent" })])
    : kit.icon(c.state === "failed" ? "warning" : "arrows-in-simple", { key: "icon", size: kit.size.sm, color: c.state === "failed" ? "danger" : "dim" });
  const line = (key) => ui.box({ key, h: 1, grow: 1, minW: 16, fill: "border" }, []);
  const summary = c.state === "done" && c.summary;
  return ui.col({ key: `compaction-${c.id}`, w: "full", gap: 6, enter: "fade" }, [
    ui.row({ w: "full", gap: 8, align: "center" }, [
      line("before"),
      ui.row(Object.assign({ key: `compaction:${c.id}`, shrink: true, minW: 0, gap: 6, px: 6, align: "center", radius: 4 },
        summary && { hover: "hover", cursor: "pointer", help: open ? "Hide the summary" : "Show the summary", onPress: () => { openCompactions[c.id] = !open; } }), [
        icon,
        ui.rich(said.filter(Boolean).map((r) => Object.assign({ size: kit.size.xs }, r)), { truncate: true, minW: 0 }),
      ]),
      line("after"),
    ]),
    open && summary && ui.box({ key: "summary", w: "full", fill: "surface", radius: 6, px: 12, py: 8 }, [ui.markdown(c.summary, { key: "text" })]),
  ]);
}

function transcript(st) {
  if (!st.loaded) return ui.col({ key: "loading", grow: 1, minH: 0, w: "full", center: true }, []);
  const compactions = st.compactions || [];
  if (st.turns.length === 0 && compactions.length === 0) {
    return ui.col({ key: "empty", grow: 1, minH: 0, w: "full", center: true }, [
      kit.empty(`Ask ${st.title ? "about " + st.title : "the agent"}`, "Enter sends · Shift+Enter starts a new line · / for commands"),
    ]);
  }
  return ui.col({ key: "transcript", grow: 1, minH: 0, w: "full", scrollY: true, stickBottom: true }, [
    ui.col({ w: "full", px: kit.PAD, py: 12, gap: 16 }, [
      ...compactions.filter((c) => !c.turns).map(compactionLine),
      ...st.turns.flatMap((t, i) => [
        ui.col({ key: t.id, w: "full", gap: 10, enter: "fade" }, [userMessage(t), t.work && workLine(t), answer(t)]),
        ...compactions.filter((c) => c.turns === i + 1).map(compactionLine),
      ]),
      // Any after the turns shown (a turn still on its way).
      ...compactions.filter((c) => c.turns > st.turns.length).map(compactionLine),
    ]),
  ]);
}

// The messages sent while the agent works, until it takes them: steering first.
function pendingList(st) {
  if (!st.pending || st.pending.length === 0) return null;
  return ui.col({ key: "pending", w: "full", gap: 4 }, st.pending.map((p) => {
    const steering = p.kind === "steering";
    return ui.row({ key: p.id, w: "full", gap: 8, align: "center", px: 10, py: 4, radius: 6, fill: "surface", enter: "fade" }, [
      kit.icon(steering ? "arrow-bend-down-right" : "clock", { size: kit.size.sm, color: "dim" }),
      ui.text(p.text, { size: kit.size.sm, color: "muted", truncate: true, grow: 1, minW: 0 }),
      kit.chip(steering ? "after this step" : "when done", steering ? "accent" : "neutral"),
    ]);
  }));
}

// The picker over the composer: its rows (each with what it is, and the current one checked),
// the one Enter takes raised; compact's says what Enter does instead.
function pickerView(st) {
  const box = (children) => ui.col({ key: `picker-${picker.kind}`, w: "full", fill: "popover", border: "border", borderWidth: 1, radius: 6, py: 4, maxH: 280, scrollY: true, shadow: "md" }, children);
  if (picker.kind === "compact") {
    return box([ui.row({ key: "compact", w: "full", px: 10, py: 6, gap: 8, align: "center" }, [
      kit.icon("arrows-in-simple", { size: kit.size.sm, color: "muted" }),
      kit.meta("Compact the conversation: the agent summarizes it to free its context. Say what the summary should keep, or just press Enter.", { color: "muted", noWrap: false }),
    ])]);
  }
  const rows = pickerRows(st);
  const at = Math.min(picker.at, rows.length - 1);
  if (rows.length === 0) return box([ui.box({ key: "none", w: "full", px: 10, py: 6 }, [kit.meta(pickerEmpty(st), { color: "dim" })])]);
  return box(rows.map((r, i) => {
    // The picked row shows more of itself: the whole text, or its note, over a few lines.
    const more = i === at && (r.full || r.note);
    const label = more && r.full
      ? ui.text(r.full, { key: "label", size: kit.size.sm, color: "text", maxLines: 6, grow: 1, minW: 0 })
      : ui.text(r.label, { key: "label", size: kit.size.sm, color: "text", truncate: true, grow: 1, minW: 0 });
    return ui.row(Object.assign({
      key: r.key, w: "full", minH: kit.CONTROL, align: "center", cursor: "pointer", hover: "raised", onPress: r.run,
      help: r.full || r.note || undefined,
    }, i === at && { fill: "raised" }), [
      ui.box(Object.assign({ key: "band", w: 3, h: "full" }, i === at && { fill: "accent" }), []),
      ui.col({ key: "words", grow: 1, minW: 0, pl: 7, pr: 10, py: more ? 6 : 0, gap: 2 }, [
        ui.row({ key: "line", w: "full", gap: 10, align: more && r.full ? "start" : "center" }, [
          r.icon && kit.icon(r.icon, { key: "icon", size: kit.size.sm, color: "muted" }),
          r.chip && kit.chip(r.chip, "neutral", { key: "chip" }),
          label,
          r.detail && ui.text(r.detail, { key: "detail", size: kit.size.xs, color: "muted", noWrap: true }),
          r.aside && ui.text(r.aside, { key: "aside", size: kit.size.xs, color: "muted", noWrap: true }),
          r.current ? kit.icon("check", { key: "current", size: kit.size.sm, color: "accent" }) : ui.box({ key: "current", w: kit.size.sm }, []),
        ]),
        more && r.note && ui.text(r.note, { key: "note", size: kit.size.xs, color: "muted", maxLines: 4, w: "full" }),
      ]),
    ]);
  }));
}

// The `/` menu: each command, skill or prompt template with what it does.
function commandMenu(items) {
  const at = Math.min(picked, items.length - 1);
  return ui.col({ key: "commands", w: "full", fill: "popover", border: "border", borderWidth: 1, radius: 6, py: 4, maxH: 240, scrollY: true, shadow: "md" },
    // The one Tab or Enter takes is raised, with the accent band of a picked row.
    items.map((it, i) => ui.row(Object.assign({
      key: `cmd:${it.label}`, w: "full", minH: kit.CONTROL, align: "center", cursor: "pointer", hover: "raised",
      onPress: () => pick(it),
    }, i === at && { fill: "raised" }), [
      ui.box(Object.assign({ key: "band", w: 3, h: "full" }, i === at && { fill: "accent" }), []),
      ui.row({ key: "words", grow: 1, minW: 0, pl: 7, pr: 10, gap: 10, align: "center" }, [
        ui.text(it.label, { size: kit.size.sm, mono: true, color: "text", noWrap: true }),
        ui.text(it.description || "", { size: kit.size.sm, color: "muted", truncate: true, grow: 1, minW: 0 }),
        it.source && kit.chip(it.source, "neutral", { key: "source" }),
      ]),
    ])));
}

function composer(st) {
  const line = agentLine(st);
  const notice = refused || st.notice;
  const items = menuItems(st);
  const K = chat.keys();
  // Plain Enter sends when it is the send key; else it breaks the line.
  const enterSends = K.send.keys.includes("enter");
  // Keyed, so the field keeps its place (and the focus) as the lines above it come and go.
  return ui.col({ key: "composer", w: "full", px: kit.PAD, pt: 8, pb: 12, gap: 6 }, [
    line && ui.row({ key: "agent", w: "full", gap: 6, align: "center" }, [kit.chip(line.text, line.tone)]),
    notice && ui.box({ key: "notice", w: "full" }, [kit.meta(notice, { color: "warning", noWrap: false })]),
    pendingList(st),
    picker ? pickerView(st) : items.length > 0 && commandMenu(items),
    // While the picker is open, the field filters it (the draft waits).
    ui.box({ key: "field", w: "full", fill: "surface", border: "border", borderWidth: 1, radius: 6, px: 10, py: 8, maxH: 240, scrollY: true }, [
      ui.input({
        key: `composer:${st.id}`,
        value: picker ? picker.filter : draft,
        label: picker ? LABELS[picker.kind] : "Message to the agent",
        placeholder: picker ? PLACEHOLDERS[picker.kind] : hint(st, K),
        keys: composerKeys(st, items, K),
        onKey: (e) => onKey(e, st, items, K),
        onChange: (e) => {
          if (picker) picker = { kind: picker.kind, filter: e.value, at: 0 };
          else setDraft(e.value);
        },
        newlineOnEnter: !picker && !enterSends,
      }),
    ]),
  ]);
}

module.exports = {
  render() {
    const st = chat.state();
    if (draft === null) draft = st.draft || "";
    if (st.working && !ticking) {
      ticking = true;
      setTimeout(tick, 1000);
    }
    return ui.col({ w: "full", h: "full", fill: "canvas" }, [header(st), transcript(st), kit.rule(), composer(st)]);
  },
  saveHotState() {
    return { draft, lastSent, openWork, openSteps, openCompactions };
  },
  loadHotState(s) {
    if (!s) return;
    if (typeof s.draft === "string") draft = s.draft;
    if (typeof s.lastSent === "string") lastSent = s.lastSent;
    if (s.openWork) openWork = s.openWork;
    if (s.openSteps) openSteps = s.openSteps;
    if (s.openCompactions) openCompactions = s.openCompactions;
  },
};
