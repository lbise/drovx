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
// The header shows status. Under the composer: model, provider and thinking level.
// Ctrl+P (`chat.cycle_model`) cycles starred models, or all models if none are starred.
// Ctrl+L (`chat.model`, or `/model`) opens the full picker. Type to filter, Shift+Enter to
// star, Enter or Tab to pick, Esc to close. The draft comes back after.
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
// Tree (the menu's, or `/tree [TEXT]`): Leo's messages on every branch of this conversation, as
// Pi's /tree has them: in reading order, indented where the conversation branches, the branch it
// is on last (its last message checked and picked at first; other branches dimmed), Pi's labels
// as chips. Picking one goes back to just before it, in the same conversation; its text comes
// back to the composer, and the branch left stays in the tree. First Leo says what to do with
// that branch: no summary, a summary, or a summary keeping what he says; "Remember my choice"
// skips the question next time (Settings, Chat, changes it; Shift+Enter on a message asks
// anyway). While the agent goes back (and summarizes), a line over the composer says so. A
// branch's summary shows where it was made, as a compaction does.
//
// Each turn reads as Leo's message, one work line for the agent's work (its steps counted by
// kind, the step running now while it works, how long it took), then the answer as Markdown.
// The work line opens to the steps in order, thinking included; a step opens to its input and
// output, an edit's diff, the picture a tool read. Failed and stopped steps are marked.
//
// The agent's questions (`ask_user`, and Pi's select, confirm, input and editor dialogs) come as a
// card over the composer while the agent waits (its status: Needs you): each question with its
// context as Markdown, its options with what they mean, the recommended one marked. Number keys
// (in an empty field, else Alt+number) pick in the question the keys go to (a single choice then
// moves on to the next; one question of one choice is answered by the pick); Up, Down or Tab
// move between the questions; the field takes Leo's own words for the question (an answer of its
// own, or a comment on his choice); Enter sends the answers, Esc dismisses the questions. In the
// conversation an answered ask reads as the agent's questions, then Leo's answer; a dismissed one
// as "You dismissed the questions."
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const chat = require("@drovx/chat");
const app = require("@drovx/app");

// The composer's text; null until read from the conversation, which keeps it across restarts.
let draft = null;
// The composer grows with the draft until dragged. A click on the grip restores automatic height.
let editorHeight = null;
let textHeight = 0;
let dragStart = 0;
// The last message sent (Up in an empty composer brings it back).
let lastSent = null;
// The completion picked in the `/` menu, and the text the menu was closed on (Esc).
let picked = 0;
let dismissed = null;
// Why the last send did not go (the host's own refusals come in `notice`).
let refused = null;
// The picker over the composer, while open: which (`model`, `menu`, `resume`, `fork`,
// `compact`, `tree`, `summary`: what to do with the branch /tree leaves, `treeInstructions`: what
// its summary keeps), what is typed in its field (a filter, or instructions), and the row Enter
// takes (null: the tree's last message on its branch). `summary` and `treeInstructions` carry the
// tree's row picked (`target`); `summary` whether to remember the choice.
let picker = null;
// The compactions opened to their summary.
let openCompactions = {};
// The turns whose work line is open, and the steps open (`turn/step`).
let openWork = {};
let openSteps = {};
// The agent's question open now, as the card has it: its ID, the question the keys go to, and
// for each question the options chosen and Leo's words. Null when none is open.
let asking = null;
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
  // Ask even prefix-only hosts for the whole list once; rank it here as the name changes.
  chat.complete(/^\/\S*$/.test(text) ? "/" : "");
  picked = 0;
}

// ---- The agent's questions -------------------------------------------------------------------------

// The card's state for `ask` (state()'s), new when the question is.
function askState(ask) {
  if (!ask) {
    asking = null;
  } else if (!asking || asking.id !== ask.id) {
    asking = { id: ask.id, at: 0, replies: ask.questions.map((q) => ({ chosen: [], words: q.defaultValue || "" })) };
  }
  return asking;
}

// One question of one choice: a pick answers it.
function quick(ask) {
  return ask.questions.length === 1 && ask.questions[0].kind === "single" && ask.questions[0].options.length > 0;
}

// Why question `i` cannot be sent as it is, or null.
function unanswered(ask, i) {
  const q = ask.questions[i];
  const r = asking.replies[i];
  if (q.kind === "single" && r.chosen.length === 0 && !(q.freeform && r.words.trim())) {
    return q.freeform ? `Answer "${q.title}" first: pick an option or write your own words` : `Answer "${q.title}" first`;
  }
  return null;
}

function sendAnswers(ask) {
  for (let i = 0; i < ask.questions.length; i++) {
    const why = unanswered(ask, i);
    if (why) {
      refused = why;
      asking.at = i;
      return;
    }
  }
  refused = chat.answer(ask.id, asking.replies.map((r) => ({ selected: r.chosen, text: r.words })));
}

function dismissAsk(ask) {
  refused = chat.dismiss(ask.id);
}

// Picks (or, in a multiple choice, unpicks) option `j` of question `i`.
function pickOption(ask, i, j) {
  const q = ask.questions[i];
  const o = q && q.options[j];
  if (!o) return;
  const r = asking.replies[i];
  if (r.chosen.includes(o.id)) r.chosen = r.chosen.filter((c) => c !== o.id);
  else r.chosen = q.kind === "multi" ? [...r.chosen, o.id] : [o.id];
  asking.at = i;
  refused = null;
  if (quick(ask) && r.chosen.length) return sendAnswers(ask);
  if (q.kind !== "multi" && r.chosen.length && i + 1 < ask.questions.length) asking.at = i + 1;
}

// The keys the field takes while the card is open.
function askKeys(ask) {
  const q = ask.questions[asking.at];
  const keys = ["enter", "escape"];
  if (ask.questions.length > 1) keys.push("up", "down", "tab", "shift+tab");
  const n = Math.min(9, q.options.length);
  for (let j = 1; j <= n; j++) {
    keys.push(`alt+${j}`);
    if (asking.replies[asking.at].words === "") keys.push(String(j));
  }
  return keys;
}

function onAskKey(e, ask) {
  const n = ask.questions.length;
  const digit = /^(?:alt\+)?([1-9])$/.exec(e.chord);
  if (digit) return pickOption(ask, asking.at, Number(digit[1]) - 1);
  if (e.chord === "up" || e.chord === "shift+tab") asking.at = (asking.at + n - 1) % n;
  else if (e.chord === "down" || e.chord === "tab") asking.at = (asking.at + 1) % n;
  else if (e.chord === "enter") sendAnswers(ask);
  else if (e.chord === "escape") dismissAsk(ask);
}

function askPlaceholder(ask) {
  const q = ask.questions[asking.at];
  if (q.kind === "text") return "Your answer";
  const n = Math.min(9, q.options.length);
  const keys = n > 1 ? `1–${n}` : "1";
  return q.freeform ? `Pick ${keys} or type a reply` : `Pick ${keys} to answer`;
}

// One option: its number (in the question the keys go to) or a check, its label, whether the
// agent recommends it, and what it means.
function askOption(ask, q, i, o, j, active) {
  const on = asking.replies[i].chosen.includes(o.id);
  return ui.row(Object.assign({
    key: `option:${q.id}:${o.id}`, w: "full", px: 8, py: 6, gap: 10, align: "start", radius: 6, border: on ? "accent" : "border", borderWidth: 1,
    cursor: "pointer", hover: "hover", help: `Pick ${o.label}${active && j < 9 ? ` (${j + 1})` : ""}`, onPress: () => pickOption(ask, i, j),
  }, on && { fill: "accent-bg" }), [
    ui.box({ key: "mark", w: kit.size.lg + 4, h: kit.size.lg + 4, radius: 4, center: true, fill: on ? "accent" : "card" }, [
      on ? kit.icon("check", { size: kit.size.xs, color: "accent-text", weight: "bold" })
        : ui.text(active && j < 9 ? String(j + 1) : "", { size: kit.size.xs, mono: true, color: "muted" }),
    ]),
    ui.col({ key: "words", grow: 1, minW: 0, gap: 2 }, [
      ui.row({ key: "label", w: "full", gap: 6, align: "center", wrap: true }, [
        ui.text(o.label, { size: kit.size.sm, color: "text", wrap: true, shrink: true, minW: 0 }),
        o.recommended && kit.chip("Recommended", "accent", { key: "recommended" }),
      ]),
      o.description ? ui.text(o.description, { key: "description", size: kit.size.xs, color: "muted", w: "full", wrap: true }) : null,
    ]),
  ]);
}

// One question: its title, its context, its options; Leo's words when the keys are elsewhere.
function askQuestion(ask, q, i) {
  const active = i === asking.at;
  const many = ask.questions.length > 1;
  const words = asking.replies[i].words.trim();
  return ui.col({ key: q.id, w: "full", gap: 6 }, [
    ui.row({ key: "title", w: "full", gap: 8, align: "start" }, [
      many && kit.meta(`${i + 1}/${ask.questions.length}`, { key: "n", color: active ? "accent" : "muted", weight: "semibold" }),
      ui.text(q.title, { size: kit.size.md, weight: "semibold", color: "text", grow: 1, minW: 0, wrap: true, selectable: true }),
      q.kind === "multi" && kit.meta("Pick any", { key: "multi", color: "muted" }),
    ]),
    q.message ? ui.markdown(q.message, { key: "context" }) : null,
    ...q.options.map((o, j) => askOption(ask, q, i, o, j, active)),
    !active && words ? kit.meta(`Your words: ${words}`, { key: "words", color: "muted", truncate: true }) : null,
  ]);
}

// The card over the composer: the questions, then Dismiss and Answer.
function askCard(ask) {
  const ready = ask.questions.every((_, i) => !unanswered(ask, i));
  const hint = ask.questions.length > 1 ? "Tab switches questions" : quick(ask) ? "A pick answers" : "Enter sends";
  return ui.col({ key: `ask-${ask.id}`, w: "full", minH: 0, shrink: true, fill: "popover", border: "border", borderWidth: 1, radius: 6, enter: "fade" }, [
    ui.row({ key: "head", w: "full", px: 12, pt: 8, gap: 6, align: "center" }, [
      kit.icon("question", { size: kit.size.sm, color: "accent" }),
      kit.meta(ask.questions.length > 1 ? `The agent asks ${ask.questions.length} questions` : "The agent asks", { color: "muted", grow: 1 }),
    ]),
    ui.col({ key: "questions", w: "full", maxH: 420, minH: 0, shrink: true, scrollY: true, px: 12, pt: 8, pb: 4, gap: 16 }, ask.questions.map((q, i) => askQuestion(ask, q, i))),
    kit.rule(),
    ui.row({ key: "actions", w: "full", px: 12, py: 8, gap: 8, align: "center", wrap: true, justify: "end" }, [
      kit.meta(hint, { key: "hint", grow: 1, minW: kit.CONTROL * 3, noWrap: false, wrap: true }),
      kit.button("Dismiss", () => dismissAsk(ask), { key: "dismiss" }),
      !quick(ask) && kit.button("Answer", () => sendAnswers(ask), { key: "answer", tone: "primary", disabled: !ready }),
    ]),
  ]);
}

// An ask in the conversation: the agent's questions, then Leo's answer (or that he dismissed them).
function askLine(a) {
  const many = a.questions.length > 1;
  const said = (r) => [r.selected.join(", "), r.text].filter(Boolean).join(" — ") || "None of the options";
  return ui.col({ key: `ask:${a.id}`, w: "full", gap: 8, enter: "fade" }, [
    ui.row({ key: "asked", w: "full", gap: 8, align: "start" }, [
      kit.icon("question", { size: kit.size.md, color: "muted" }),
      ui.col({ key: "questions", grow: 1, minW: 0, gap: 2 }, a.questions.map((q, i) =>
        ui.message(`${many ? `${i + 1}. ` : ""}${q.title}`, { key: q.id }))),
    ]),
    a.state === "answered"
      ? userMessage(a.answers.map((r, i) => `${many ? `${i + 1}. ` : ""}${said(r)}`).join("\n"))
      : kit.meta(a.state === "dismissed" ? "You dismissed the questions." : "The agent stopped waiting for an answer.", { key: "outcome", w: "full", noWrap: false, wrap: true }),
  ]);
}

// ---- The model picker and drovx's own commands -------------------------------------------------

function openPicker(kind, filter) {
  picker = { kind, filter: filter || "", at: 0 };
  refused = null;
  if (kind === "resume") chat.listConversations();
  if (kind === "tree") {
    chat.listTree();
    picker.at = null;
  }
  if (kind === "model") picker.stars = app.settings().modelCycle;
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

function cycleModel() {
  const stars = app.settings().modelCycle;
  const models = chat.models().filter((m) => !stars.length || stars.includes(m.id));
  if (!models.length) {
    openPicker("model");
    if (stars.length) refused = "No starred models are available. Star a model below to cycle to it.";
    return;
  }
  const at = models.findIndex((m) => m.current);
  chooseModel(models[(at + 1) % models.length]);
}

function toggleStar(id) {
  const stars = app.settings().modelCycle;
  try {
    const modelCycle = stars.includes(id) ? stars.filter((s) => s !== id) : [...stars, id];
    app.set({ modelCycle });
    picker.stars = modelCycle;
    refused = null;
  } catch (e) {
    refused = String(e);
  }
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

// ---- The tree ----------------------------------------------------------------------------------

// Goes back to tree row `t` (`{ entryId, text }`): asks what to do with the branch it leaves,
// unless the answer is remembered; `ask`: asks anyway.
function pickTree(t, ask) {
  const how = app.settings().treeSummary || "ask";
  refused = null;
  if (ask || how === "ask") picker = { kind: "summary", filter: "", at: 0, target: t, remember: false };
  else chooseSummary(how, t);
}

// What to do with the branch left (`none`, `summarize`, `instructions`: ask what the summary keeps).
function chooseSummary(how, t) {
  if (how === "instructions") {
    picker = { kind: "treeInstructions", filter: "", at: 0, target: t };
    return;
  }
  goTo(t, how === "summarize", "");
}

function goTo(t, summarize, instructions) {
  picker = null;
  refused = chat.goTo(t.entryId, summarize, instructions || "");
  if (refused === null && !draft) setDraft(t.text);
}

// The question after a pick: what to do with the branch left, and whether to remember it.
function summaryRows() {
  const choose = (how) => () => {
    const { target, remember } = picker;
    if (remember) {
      try {
        app.set({ treeSummary: how });
      } catch (e) {
        refused = String(e);
      }
    }
    chooseSummary(how, target);
  };
  return [
    { key: "summary:none", icon: "arrow-u-up-left", label: "No summary", detail: "Go back at once; the branch you leave stays in the tree", run: choose("none") },
    { key: "summary:summarize", icon: "git-branch", label: "Summarize the branch you leave", detail: "The agent keeps what was done there; it takes a moment", run: choose("summarize") },
    { key: "summary:instructions", icon: "pencil-simple", label: "Summarize it, saying what to keep…", run: choose("instructions") },
    { key: "summary:remember", icon: picker.remember ? "check-square" : "square", label: "Remember my choice", detail: "Settings, Chat, changes it; Shift+Enter on a message asks again",
      run: () => { picker.remember = !picker.remember; } },
  ];
}

// The tree's rows: Leo's messages, indented where the conversation branches (not while filtered).
function treeRows(st) {
  const f = picker.filter;
  const items = (st.tree && st.tree.items) || [];
  return items.map((i) => Object.assign({ i }, skillCall(i.text))).filter((m) => matches(`${m.skill || ""} ${m.text} ${m.i.label || ""}`, f)).map((m) => ({
    key: `treerow:${m.i.entryId}`, label: oneLine(m.text) || `/skill:${m.skill}`,
    chip: m.i.label || (m.skill && m.text.trim() ? `skill:${m.skill}` : null),
    full: oneLine(m.text), indent: f ? 0 : m.i.depth, dim: !m.i.onPath, current: m.i.here, here: m.i.here,
    run: () => pickTree(m.i), ask: () => pickTree(m.i, true),
  }));
}

// The conversation menu's rows.
const MENU = [
  { key: "menu:new", icon: "plus", label: "New conversation", detail: "Start again, empty", run: () => newConversation() },
  { key: "menu:resume", icon: "clock-counter-clockwise", label: "Resume…", detail: "One of this folder's conversations", run: () => openPicker("resume") },
  { key: "menu:fork", icon: "git-fork", label: "Fork…", detail: "A new conversation from one of your messages", run: () => openPicker("fork") },
  { key: "menu:compact", icon: "arrows-in-simple", label: "Compact…", detail: "Summarize the conversation to free the context", run: () => openPicker("compact") },
  { key: "menu:tree", icon: "tree-view", label: "Tree…", detail: "Go back to one of your messages, on any branch", run: () => openPicker("tree") },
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
    return modelsMatching(f).map((m) => ({
      key: `model:${m.id}`, label: m.name, aside: m.provider, current: m.current, run: () => chooseModel(m),
      starred: picker.stars.includes(m.id), toggle: () => toggleStar(m.id),
    }));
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
  if (picker.kind === "tree") return treeRows(st);
  if (picker.kind === "summary") return summaryRows();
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
  if (picker.kind === "tree") {
    const t = st.tree;
    if (t && t.error) return t.error;
    if (!t || (t.loading && t.items.length === 0)) return "Reading the conversation…";
    return t.items.length === 0 ? "No message to go back to yet" : `No message matches "${f}"`;
  }
  return `Nothing matches "${f}"`;
}

// The row Enter takes: the one picked, at first the tree's last message on its branch.
function pickedAt(rows) {
  const at = picker.at == null ? Math.max(0, rows.findIndex((r) => r.here)) : picker.at;
  return Math.min(at, rows.length - 1);
}

const LABELS = {
  model: "Filter the models", menu: "Filter the conversation menu", resume: "Filter the conversations", fork: "Filter your messages",
  compact: "What the summary should keep", tree: "Filter your messages", summary: "What to do with the branch you leave", treeInstructions: "What the summary of the branch should keep",
};

// drovx's own `/` commands (the host lists them with source `drovx`): run here, never sent.
const BUILTINS = {
  new: () => newConversation(),
  // `/resume`: the folder's conversations; `/resume NAME`: those NAME matches.
  resume: (arg) => openPicker("resume", arg),
  fork: (arg) => openPicker("fork", arg),
  // The rest of the line says what the summary should keep.
  compact: (arg) => compact(arg),
  // `/tree`: Leo's messages on every branch; `/tree TEXT`: those TEXT matches.
  tree: (arg) => openPicker("tree", arg),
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

// Prefer an exact command, then an exact skill name, prefixes, substrings and finally
// letters in order. Ties keep the host's order (including drovx's own commands first).
function commandRank(label, query) {
  const name = label.slice(1).toLowerCase();
  const short = name.replace(/^skill:/, "");
  if (name === query) return 0;
  if (short === query) return 1;
  if (name.startsWith(query) || short.startsWith(query)) return 2;
  if (name.includes(query)) return 3;
  let at = 0;
  for (const ch of query) {
    at = name.indexOf(ch, at);
    if (at < 0) return -1;
    at++;
  }
  return 4;
}

function menuItems(st) {
  const c = st.completions;
  if (!c || !/^\/\S*$/.test(draft) || dismissed === draft) return [];
  const query = draft.slice(1).toLowerCase();
  if (!query) return c.items;
  return c.items.map((it) => ({ it, rank: commandRank(it.label || "", query) }))
    .filter((m) => m.rank >= 0).sort((a, b) => a.rank - b.rank).map((m) => m.it);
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
  // The host completed "/" but the entire typed name is the replacement range.
  setDraft(it.insert);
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
  if (picker) {
    const own = picker.kind === "model" ? ["shift+enter", ...K.cycleModel.keys] : picker.kind === "tree" ? ["shift+enter"] : [];
    return [...MENU_KEYS, ...K.model.keys, ...K.conversations.keys, ...own];
  }
  const keys = [...K.send.keys, ...K.followUp.keys, ...K.model.keys, ...K.cycleModel.keys, ...K.thinking.keys, ...K.conversations.keys];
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
  if (picker.kind === "treeInstructions") {
    if (e.chord === "enter" || e.chord === "tab") goTo(picker.target, true, picker.filter);
    return;
  }
  const rows = pickerRows(st);
  if (rows.length === 0) return;
  const at = pickedAt(rows);
  if (e.chord === "up" || e.chord === "down") picker.at = (at + (e.chord === "up" ? rows.length - 1 : 1)) % rows.length;
  else if (model && e.chord === "shift+enter") rows[at].toggle();
  else if (e.chord === "shift+enter") rows[at].ask();
  else rows[at].run();
}

function onKey(e, st, items, K) {
  if (K.cycleModel.keys.includes(e.chord)) return cycleModel();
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

// Keep shortcuts outside the field: they stay visible while typing and can wrap in a split.
function composerActions(st, K) {
  const hint = (key, words) => key && ui.row({ key: words, gap: 4, align: "center" }, [
    ui.box({ px: 5, py: 2, radius: 4, fill: "surface" }, [kit.meta(key, { weight: "medium" })]),
    kit.meta(words),
  ]);
  const hints = st.working
    ? [hint(K.send.label, "Steer"), hint(K.followUp.label, "Queue"), hint(K.stop.label, "Stop")]
    : [hint("/", "Commands"), hint(K.send.keys.includes("enter") ? "Shift+Enter" : "Enter", "New line")];
  const ready = !!draft.trim();
  const action = st.working ? "Steer the agent" : "Send message";
  return ui.row({ key: "actions", w: "full", align: "center", gap: 8, pl: 12, pr: 8, pb: 8 }, [
    ui.row({ grow: 1, minW: 0, wrap: true, gap: 8, align: "center" }, hints.filter(Boolean)),
    st.working && ui.box({
      key: "stop", w: kit.CONTROL, h: kit.CONTROL, center: true, radius: 6, fill: "surface", hover: "raised", press: "selected",
      cursor: "pointer", help: withKey("Stop the agent", K.stop), onPress: () => stop(st),
    }, [kit.icon("stop", { color: "text", weight: "fill" })]),
    ui.box({
      key: "send", w: kit.CONTROL, h: kit.CONTROL, center: true, radius: 6,
      fill: ready ? "accent" : "surface", disabled: !ready, cursor: ready ? "pointer" : "default",
      help: K.send.label ? `${action} (${K.send.label})` : action, onPress: () => send(draft, st.working ? "steer" : "send"),
    }, [kit.icon("arrow-up", { color: ready ? "accent-text" : "muted", weight: "bold" })]),
  ]);
}

// The agent's state, when it is not simply there: starting, gone or failed. A pane whose host
// is gone (`ended`) says so; one reconnecting says it is on its way back.
function agentLine(st) {
  const a = st.agent || {};
  const sentence = (t) => t.charAt(0).toUpperCase() + t.slice(1);
  if (!st.connected) return { tone: st.ended || st.startAgain ? "danger" : "warning", text: st.status || "Connecting to the agent host…" };
  if (a.state === "failed" || a.state === "exited") return { tone: "danger", text: sentence(a.message || `The agent ${a.state}`) };
  if (a.state === "starting") return { tone: "neutral", text: "Starting the agent…" };
  return null;
}

// The agent's state over the composer: a chip while it starts or reconnects; when it is down
// (it exited, crashed or could not start, or its host is gone), why, in words Leo can copy, and
// Start again.
function agentState(st) {
  const line = agentLine(st);
  if (!line) return null;
  if (!st.startAgain && line.tone !== "danger") return ui.row({ key: "agent", w: "full", gap: 6, align: "center" }, [kit.chip(line.text, line.tone)]);
  return ui.row({ key: "agent", w: "full", gap: 10, align: "center", fill: "danger-bg", radius: 6, pl: 12, pr: 8, py: 8 }, [
    kit.icon("warning-circle", { key: "icon", color: "danger" }),
    ui.text(line.text, { key: "why", size: kit.size.sm, color: "text", grow: 1, minW: 0, maxLines: 8, selectable: true }),
    st.startAgain && kit.button("Start again", () => { refused = chat.startAgain(); }, { key: "start-again", tone: "primary" }),
  ]);
}

// What drovx sets up on the machine: the offer of Rex's trust rule for the agent host (asked
// once: yes adds the line, no is remembered), and why the host could not be installed.
function setupCard(st) {
  const s = st.setup || {};
  const trust = s.trust;
  if (!trust && !s.problem) return null;
  return ui.col({ key: "setup", w: "full", gap: 6 }, [
    s.problem && ui.box({ key: "problem", w: "full" }, [kit.meta(s.problem, { color: "warning", noWrap: false, maxLines: 6, selectable: true })]),
    trust && kit.card({ key: "trust", fill: "popover", gap: 8 }, [
      ui.row({ key: "head", w: "full", gap: 6, align: "center" }, [
        kit.icon("arrow-clockwise", { size: kit.size.sm, color: "accent" }),
        ui.text("Bring agent panes back after a Rex restart?", { size: kit.size.md, weight: "semibold", color: "text", grow: 1, minW: 0, wrap: true }),
      ]),
      ui.text(`When Rex restarts, it starts a pane's program again only if its configuration trusts it. This line, added to ${trust.file}, lets Rex start drovx's agent host again in each agent pane, on its conversation. drovx asks once.`,
        { key: "what", size: kit.size.sm, color: "muted", w: "full", maxLines: 6 }),
      ui.markdown("```lua\n" + trust.line + "\n```", { key: "line" }),
      ui.row({ key: "actions", w: "full", gap: 8, justify: "end" }, [
        kit.button("No, thanks", () => { refused = chat.trustRule(false); }, { key: "trust-no" }),
        kit.button("Add the line", () => { refused = chat.trustRule(true); }, { key: "trust-yes", tone: "primary" }),
      ]),
    ]),
  ]);
}

// The agent status as the pane header shows it, in the theme's working, blocked, done and danger colours.
const STATUS = { idle: ["Idle", "muted"], working: ["Working", "warning"], needs: ["Needs you", "danger"], done: ["Done", "success"], error: ["Error", "danger"] };

const withKey = (words, k) => (k.label ? `${words} (${k.label})` : words);

// A turning circle-notch: the loop is on the icon, which is what Rune turns.
const spinner = (size, color) => kit.icon("circle-notch", { key: "spin", size, color: color || "muted", spin: 1 });

function modelControl(key, iconName, words, onPress, help, provider) {
  return ui.row(Object.assign({ key, h: kit.CONTROL, px: 6, gap: 4, align: "center", radius: 4, help, shrink: true, minW: 0 },
    onPress && { hover: "raised", press: "selected", cursor: "pointer", onPress }), [
    kit.icon(iconName, { size: kit.size.sm, color: "muted" }),
    kit.meta(words, { truncate: true, shrink: true, minW: 0 }),
    provider && ui.box({ maxW: kit.size.xs * 12 }, [kit.meta(`· ${provider}`, { truncate: true })]),
  ]);
}

function contextUsage(st) {
  const max = st.contextWindow;
  const used = st.contextTokens;
  if (!(max > 0)) return null;
  const percent = used == null ? null : Math.round(100 * used / max);
  const count = (n) => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const help = used == null ? `Context window: ${count(max)} tokens. Usage unavailable.`
    : `Context window: ${count(used)} of ${count(max)} tokens used`;
  return ui.row({ key: "context", h: kit.CONTROL, px: 6, grow: 1, justify: "end", align: "center" }, [
    kit.meta(percent == null ? `${tokens(max)} max` : `Context ${percent}%`, { help, color: percent >= 90 ? "warning" : "muted" }),
  ]);
}

function modelControls(st, K) {
  const m = st.model;
  const name = m && [m.name, m.provider].filter(Boolean).join(" · ");
  const canThink = st.thinkingLevels && st.thinkingLevels.length > 1;
  return ui.row({ key: "models", w: "full", wrap: true, align: "center" }, [
    m && modelControl("model", "cpu", m.name, () => openPicker("model"),
      withKey(`${name}: pick a model`, K.model) + (K.cycleModel.label ? ` · Next model (${K.cycleModel.label})` : ""), m.provider),
    st.thinking && modelControl("thinking", "brain", st.thinking, canThink ? () => { refused = chat.cycleThinking(); } : null,
      canThink ? withKey(`Thinking: ${st.thinking}; next level`, K.thinking) : "This model does not think"),
    contextUsage(st),
  ]);
}

function header(st) {
  const K = chat.keys();
  const status = STATUS[st.agentStatus] || STATUS.idle;
  return ui.col({ key: "header", w: "full", fill: "chrome" }, [
    ui.row({ w: "full", minH: kit.ROW + 8, py: 6, pl: kit.PAD, pr: kit.PAD - 6, gap: 6, align: "center" }, [
      kit.icon("robot", { size: kit.size.lg, color: "accent", weight: "fill" }),
      kit.body(st.title || "Agent", { weight: "semibold", truncate: true, grow: 1, minW: 0, help: st.title || "Agent" }),
      st.loaded && ui.row({ key: "status", align: "center", gap: 6, px: 4 }, [
        st.agentStatus === "working" ? spinner(kit.size.sm, status[1]) : ui.box({ key: "dot", w: 6, h: 6, radius: 3, fill: status[1] }, []),
        kit.meta(status[0], { color: status[1], weight: "medium" }),
      ]),
      kit.iconButton("chats", () => openPicker("menu"), { key: "conversations", help: withKey("New, resume, fork, compact or go back in the conversation", K.conversations) }),
    ]),
    kit.rule(),
  ]);
}

function userMessage(text, turn) {
  const fork = turn && turn.state !== "sending" && turn.state !== "running";
  return ui.row({ key: "prompt", w: "full", fill: "accent-bg", radius: 6, pl: 10, pr: 8, py: 8, gap: 8, align: "start" }, [
    ui.box({ h: kit.CONTROL, center: true }, [kit.icon("caret-right", { color: "accent", weight: "bold" })]),
    ui.col({ grow: 1, minW: 0, py: 3 }, [ui.message(text)]),
    fork && kit.iconButton("git-fork", () => forkFrom(turn), { key: `fork:${turn.id}`, help: "Fork: a new conversation from this message" }),
  ]);
}

// A block of monospaced text (a step's input or output), selectable, scrolling when long.
function codeBlock(key, text, color) {
  return ui.box({ key, w: "full", fill: "surface", radius: 4, px: 10, py: 6, maxH: 320, scrollY: true }, [
    ui.message(cut(text), { size: kit.size.xs, mono: true, color: color || "text" }),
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
    parts.push(ui.message(d.text || "", { key: "text", size: kit.size.sm, color: "muted" }));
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
  const marker = s.state === "running" ? spinner(kit.size.xs)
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
  if (w.failed) words.push({ text: ` · ${w.failed} failed`, color: "danger" });
  if (t.state === "cancelled") words.push({ text: " · stopped", color: "warning" });
  const head = ui.row({
    key: `work:${t.id}`, w: "full", minH: kit.CONTROL, px: 4, gap: 8, align: "center", radius: 4, hover: "hover", cursor: "pointer",
    help: open ? "Hide the steps" : "Show every step", onPress: () => { openWork[t.id] = !open; },
  }, [
    running ? spinner(kit.size.md, "accent")
      : kit.icon(open ? "caret-down" : "caret-right", { key: "caret", size: kit.size.md, color: "dim" }),
    ui.col({ grow: 1, minW: 0, gap: 2 }, [
      words.length > 0 && ui.rich(words.map((r) => Object.assign({ size: kit.size.xs }, r)), { w: "full", wrap: true }),
      running && w.current && kit.meta(w.current, { w: "full", mono: true, color: "text", truncate: true, help: w.current }),
    ]),
    ms != null && kit.meta(seconds(ms)),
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
        ui.message(p.text, { color: "danger" }),
      ]);
    }
    return ui.markdown(p.text, { key: p.id, streaming: running && i === t.parts.length - 1 });
  });
  if (t.state === "sending" || (running && t.parts.length === 0 && !t.work)) {
    parts.push(kit.meta(t.state === "sending" ? "Sending…" : "Thinking…", { key: "wait", color: "dim" }));
  }
  if (t.state === "cancelled" && !t.work) parts.push(kit.meta("Stopped", { key: "stopped", color: "warning" }));
  if (!parts.length) return null;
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
  const branch = c.kind === "branch";
  const said = branch ? [{ text: "Summary of the branch you left", color: "muted" }]
    : c.state === "running" ? [{ text: `Compacting the conversation${auto}…`, color: "muted" }]
    : c.state === "done" ? [{ text: `Compacted${auto}`, color: "muted" }, c.tokensBefore != null && { text: ` · ${tokens(c.tokensBefore)}${c.tokensAfter != null ? ` → ${tokens(c.tokensAfter)}` : ""} tokens`, color: "dim" }]
    : c.state === "failed" ? [{ text: "Compaction failed", color: "danger" }, c.error && { text: `: ${c.error}`, color: "danger" }]
    : [{ text: "Compaction stopped", color: "warning" }];
  const icon = c.state === "running" ? spinner(kit.size.sm, "accent")
    : kit.icon(c.state === "failed" ? "warning" : branch ? "git-branch" : "arrows-in-simple", { key: "icon", size: kit.size.sm, color: c.state === "failed" ? "danger" : "dim" });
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

// Cap the reading measure when a chat is zoomed to fill the workspace.
const COLUMN = kit.size.md * 60;

function transcript(st) {
  if (!st.loaded) return ui.col({ key: "loading", grow: 1, minH: 0, w: "full", center: true }, []);
  const compactions = st.compactions || [];
  if (st.turns.length === 0 && compactions.length === 0) {
    return ui.col({ key: "empty", grow: 1, minH: 0, w: "full", px: kit.PAD, gap: 8, center: true }, [
      kit.icon("terminal-window", { size: kit.ROW, color: "accent" }),
      kit.body(st.title ? `Ask about ${st.title}` : "Ask the agent", { weight: "semibold", textAlign: "center", maxLines: 2, w: "full" }),
      ui.row({ key: "resume", align: "center", h: kit.CONTROL, px: 8, gap: 6, radius: 4, hover: "hover", cursor: "pointer", onPress: () => openPicker("resume") }, [
        kit.icon("clock-counter-clockwise", { size: kit.size.sm }),
        kit.meta("Resume a conversation"),
      ]),
    ]);
  }
  return ui.col({ key: "transcript", grow: 1, minH: 0, w: "full", align: "center", scrollY: true, stickBottom: true }, [
    ui.col({ w: "full", maxW: COLUMN, px: kit.PAD, py: 16, gap: 24 }, [
      ...compactions.filter((c) => !c.turns).map(compactionLine),
      ...st.turns.flatMap((t, i) => [
        ui.col({ key: t.id, w: "full", gap: 10, enter: "fade" }, [userMessage(t.user, t), t.work && workLine(t), ...(t.asks || []).map(askLine), answer(t)]),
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
  return ui.col({ key: "pending", w: "full", gap: 4, maxH: 120, scrollY: true }, st.pending.map((p) => {
    const steering = p.kind === "steering";
    return ui.row({ key: p.id, w: "full", gap: 8, align: "center", px: 10, py: 4, radius: 6, fill: "surface", enter: "fade" }, [
      kit.icon(steering ? "arrow-bend-down-right" : "clock", { size: kit.size.sm, color: "dim" }),
      ui.col({ grow: 1, minW: 0 }, [ui.message(p.text, { size: kit.size.sm, color: "muted" })]),
      kit.chip(steering ? "after this step" : "when done", steering ? "accent" : "neutral"),
    ]);
  }));
}

// The picker over the composer: its rows (each with what it is, and the current one checked),
// the one Enter takes raised; compact's says what Enter does instead.
function pickerView(st) {
  // The tree opens at its end: the branch the conversation is on.
  const box = (children) => ui.col({ key: `picker-${picker.kind}`, w: "full", fill: "popover", border: "border", borderWidth: 1, radius: 6, py: 4, maxH: 280, shrink: true, minH: 0, scrollY: true, stickBottom: picker.kind === "tree" }, children);
  const note = (key, icon, words) => box([ui.row({ key, w: "full", px: 10, py: 6, gap: 8, align: "center" }, [
    kit.icon(icon, { size: kit.size.sm, color: "muted" }),
    kit.meta(words, { grow: 1, minW: 0, noWrap: false, wrap: true }),
  ])]);
  if (picker.kind === "compact") {
    return note("compact", "arrows-in-simple", "Compact the conversation: the agent summarizes it to free its context. Say what the summary should keep, or just press Enter.");
  }
  if (picker.kind === "treeInstructions") {
    return note("tree-instructions", "git-branch", `Back to "${oneLine(picker.target.text)}": the agent summarizes the branch you leave. Say what the summary should keep, or just press Enter.`);
  }
  const rows = pickerRows(st);
  const at = pickedAt(rows);
  if (rows.length === 0) return box([ui.box({ key: "none", w: "full", px: 10, py: 6 }, [kit.meta(pickerEmpty(st), { w: "full", noWrap: false, wrap: true })])]);
  return box(rows.map((r, i) => {
    // The picked row shows more of itself: the whole text, or its note, over a few lines.
    const more = i === at && (r.full || r.note);
    const label = more && r.full
      ? ui.text(r.full, { key: "label", size: kit.size.sm, color: "text", maxLines: 6, grow: 1, minW: 0 })
      : ui.text(r.label, { key: "label", size: kit.size.sm, color: r.dim ? "muted" : "text", truncate: true, grow: 1, minW: 0 });
    const row = ui.row(Object.assign({
      key: r.key, minH: kit.CONTROL, align: "center", cursor: "pointer", hover: "raised", onPress: r.run,
      help: r.full || r.note || undefined,
    }, r.toggle ? { grow: 1, minW: 0 } : { w: "full" }, i === at && { fill: "raised" }), [
      ui.box(Object.assign({ key: "band", w: 3, h: "full" }, i === at && { fill: "accent" }), []),
      ui.col({ key: "words", grow: 1, minW: 0, pl: 9 + 16 * (r.indent || 0), pr: 12, py: more || r.detail ? 6 : 0, gap: 2 }, [
        ui.row({ key: "line", w: "full", gap: 10, align: more && r.full ? "start" : "center" }, [
          r.icon && kit.icon(r.icon, { key: "icon", size: kit.size.sm, color: "muted" }),
          r.chip && kit.chip(r.chip, "neutral", { key: "chip" }),
          label,
          r.aside && ui.text(r.aside, { key: "aside", size: kit.size.xs, color: "muted", noWrap: true }),
          r.current ? kit.icon("check", { key: "current", size: kit.size.sm, color: "accent" }) : ui.box({ key: "current", w: kit.size.sm }, []),
        ]),
        r.detail && kit.meta(r.detail, { key: "detail", pl: r.icon ? kit.size.sm + 10 : 0, w: "full", noWrap: false, wrap: true }),
        more && r.note && ui.text(r.note, { key: "note", size: kit.size.xs, color: "muted", maxLines: 4, w: "full" }),
      ]),
    ]);
    if (!r.toggle) return row;
    return ui.row({ key: `row:${r.key}`, w: "full", align: "center", pr: 4 }, [
      row,
      kit.iconButton("star", r.toggle, { key: `star:${r.key}`, active: r.starred,
        help: `${r.starred ? "Remove from" : "Add to"} model cycle (Shift+Enter)` }),
    ]);
  }));
}

// The `/` menu: each command, skill or prompt template with what it does.
function commandMenu(items) {
  const at = Math.min(picked, items.length - 1);
  return ui.col({ key: "commands", w: "full", fill: "popover", border: "border", borderWidth: 1, radius: 6, py: 4, maxH: 240, scrollY: true },
    // The one Tab or Enter takes is raised, with the accent band of a picked row.
    items.map((it, i) => ui.row(Object.assign({
      key: `cmd:${it.label}`, w: "full", minH: kit.CONTROL, align: "center", cursor: "pointer", hover: "raised",
      onPress: () => pick(it),
    }, i === at && { fill: "raised" }), [
      ui.box(Object.assign({ key: "band", w: 3, h: "full" }, i === at && { fill: "accent" }), []),
      ui.row({ key: "words", grow: 1, minW: 0, pl: 7, pr: 10, gap: 10, align: "center" }, [
        ui.text(it.label, { size: kit.size.sm, mono: true, color: "text", truncate: true, maxW: kit.size.md * 15, help: it.label }),
        ui.text(it.description || "", { size: kit.size.sm, color: "muted", truncate: true, grow: 1, minW: 0 }),
        it.source && kit.chip(it.source, "neutral", { key: "source" }),
      ]),
    ])));
}

// What /tree does with the branch it leaves, when remembered.
const TREE_SUMMARY = { none: "no summary", summarize: "summarized", instructions: "summarized, saying what to keep" };

function pickerHint(K) {
  if (picker && picker.kind === "compact") return "Enter compacts · Esc closes";
  if (picker && picker.kind === "treeInstructions") return "Enter goes back · Esc closes";
  if (picker && picker.kind === "tree") {
    const how = TREE_SUMMARY[app.settings().treeSummary];
    return how ? `Enter goes back (the branch you leave: ${how}) · Shift+Enter asks · Esc closes` : "Enter picks · Esc closes";
  }
  if (picker && picker.kind === "model") {
    const cycle = picker.stars.length ? "starred models" : "all models";
    return `Enter picks · Shift+Enter toggles a star · Esc closes${K.cycleModel.label ? `\n${K.cycleModel.label} cycles ${cycle}` : ""}`;
  }
  return "Enter picks · Esc closes";
}

function resizeEditor(e) {
  if (e.cancelled) return;
  if (e.phase === "down") {
    dragStart = editorHeight ? Math.min(editorHeight, textHeight) : Math.min(230, textHeight);
  } else if (Math.abs(e.dy) >= 3) {
    editorHeight = Math.max(Math.round(kit.size.md * 1.45), Math.round(dragStart - e.dy));
  } else if (e.phase === "up") {
    editorHeight = null;
  }
}

function composer(st) {
  const notice = refused || st.notice;
  const items = menuItems(st);
  const K = chat.keys();
  // While the agent asks, the card is over the field, which takes Leo's words for the question.
  const ask = askState(st.ask) ? st.ask : null;
  // Plain Enter sends when it is the send key; else it breaks the line.
  const enterSends = K.send.keys.includes("enter");
  const resizable = !ask && !picker;
  const height = resizable && editorHeight ? { h: editorHeight + 10 } : { maxH: 240 };
  // Keyed, so the field keeps its place (and the focus) as the lines above it come and go.
  return ui.col({ key: "composer", w: "full", maxW: COLUMN, minH: 0, shrink: true, px: kit.PAD, pt: 8, pb: 12, gap: 6 }, [
    setupCard(st),
    agentState(st),
    st.moving && ui.row({ key: "moving", w: "full", gap: 6, align: "center" }, [
      spinner(kit.size.sm, "accent"),
      kit.meta(st.moving.summarizing ? "Summarizing the branch you leave, then going back…" : "Going back…"),
    ]),
    notice && ui.message(notice, { key: "notice", color: "warning", size: kit.size.sm }),
    pendingList(st),
    ask ? askCard(ask) : picker ? pickerView(st) : items.length > 0 && commandMenu(items),
    // While the picker is open, the field filters it (the draft waits).
    ui.col({ key: "field", w: "full", minH: 0, shrink: true, fill: "card", border: "input", borderWidth: 1, radius: 6 }, [
      resizable && ui.box({
        key: "resize-editor", w: "full", h: 14, center: true, cursor: "row-resize", onDrag: resizeEditor,
        help: "Drag to resize · Click to fit the draft",
      }, [ui.box({ w: 36, h: 3, radius: 2, fill: "input" }, [])]),
      ui.box({ key: "editor", w: "full", px: 12, pt: resizable ? 0 : 10, pb: 10, minH: kit.CONTROL, shrink: true, scrollY: true, ...height }, [
        ui.input({
          key: `composer:${st.id}`,
          onHeight: (e) => { textHeight = e.height; },
          value: ask ? asking.replies[asking.at].words : picker ? picker.filter : draft,
          label: ask ? "Your answer to the agent's question" : picker ? LABELS[picker.kind] : "Message to the agent",
          placeholder: ask ? askPlaceholder(ask) : picker ? LABELS[picker.kind] : st.working ? "Steer or queue a follow-up" : "Ask the agent",
          keys: ask ? askKeys(ask) : composerKeys(st, items, K),
          onKey: (e) => (ask ? onAskKey(e, ask) : onKey(e, st, items, K)),
          onChange: (e) => {
            // A question without words of Leo's own keeps the field empty.
            if (ask) {
              if (ask.questions[asking.at].freeform) asking.replies[asking.at].words = e.value;
            } else if (picker) picker = { ...picker, filter: e.value, at: 0 };
            else setDraft(e.value);
          },
          newlineOnEnter: !ask && !picker && !enterSends,
        }),
      ]),
      !ask && (picker || items.length
        ? kit.meta(pickerHint(K), { px: 12, pb: 8, w: "full", noWrap: false, wrap: true })
        : composerActions(st, K)),
    ]),
    (st.model || st.thinking || st.contextWindow) && modelControls(st, K),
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
    return ui.col({ w: "full", h: "full", align: "center", fill: "canvas" }, [header(st), transcript(st), composer(st)]);
  },
  saveHotState() {
    return { draft, lastSent, editorHeight, openWork, openSteps, openCompactions };
  },
  loadHotState(s) {
    if (!s) return;
    if (typeof s.draft === "string") draft = s.draft;
    if (typeof s.lastSent === "string") lastSent = s.lastSent;
    if (typeof s.editorHeight === "number") editorHeight = s.editorHeight;
    if (s.openWork) openWork = s.openWork;
    if (s.openSteps) openSteps = s.openSteps;
    if (s.openCompactions) openCompactions = s.openCompactions;
  },
};
