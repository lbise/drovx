// The chat: what an agent pane shows instead of its terminal. A built-in shard, one per agent
// pane: its conversation (the agent host's, over AHP) comes from @drovx/chat, which the app keeps
// connected and redraws this shard from as the answer streams in.
//
// The composer (its keys are the keymap's `chat.*` actions; these are the defaults): Enter sends
// (while the agent works, it steers: delivered after the current step), Alt+Enter queues a
// follow-up while it works (delivered when it finishes), Shift+Enter breaks the line, Esc stops
// the agent (its pending messages come back to the composer). Both kinds show above the composer
// until the agent takes them. `/` completes commands, skills and prompts; `@` files in the pane
// (Up, Down, Tab or Enter to pick, Esc to close). Up in an empty composer brings back the last
// message sent. The draft outlives drovx (@drovx/chat keeps it).
//
// Ctrl+P (`chat.cycle_model`) cycles starred models, or all models if none are starred.
// Ctrl+L (`chat.model`, or `/model`) opens the full picker. Type to filter, Shift+Enter to
// star, Alt+Enter to pin the default for new panes, Enter or Tab to pick, Esc to close.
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
// `/reload` has the agent reload its extensions, skills, prompt templates and settings, as Pi's
// own /reload does, in the same conversation (its model and thinking level stay). A line over the
// composer says it is reloading, then that it reloaded (until the next message), else why not.
// While the agent works it is refused, with why.
//
// Two messages per turn. Three recent steps stream live; at rest the trace opens to the
// selected step or a filterable, paged history. A reply owns its model, provider, effort,
// cost and token counts. Images can be pasted, dropped or picked in the composer, removed
// before sending, enlarged or copied. Rust keeps the payload with the conversation.
// The header shows status and time. Context usage and session cost follow the composer.
// Alt+Up and Alt+Down (`chat.previous_message`, `chat.next_message`) go from one of Leo's
// messages to the next; Ctrl+End (`chat.latest`) or the "Latest" button, shown while he reads
// further up, goes back to the end, which the chat then follows again.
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
let viewportHeight = 0;
let editorWidth = kit.size.md * 32;
let dragStart = 0;
// The last message sent (Up in an empty composer brings it back).
let lastSent = null;
// The completion picked, the active file token, and the caret after inserting a path.
let picked = 0;
let mention = null;
let insertCaret;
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
let openReports = {};
// The open traces (filter and page, or a selected station),
// the steps open (`turn/step`), and the changed files open to their diff (`turn:path`).
let openWork = {};
let openSteps = {};
let fileHistory;
let openFileLists = {};
let openFiles = {};
// The agent's question open now, as the card has it: its ID, the question the keys go to, and
// for each question the options chosen and Leo's words. Null when none is open.
let asking = null;
// While the agent works, a tick each second keeps the work line's time running: the timer's
// callback redraws the chat, and the redraw sets the next one while the agent still works.
let ticking = false;

function tick() {
  ticking = false;
}

function seconds(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${s % 60} s`;
  return `${Math.floor(s / 3600)} h ${Math.floor(s / 60) % 60} min`;
}

// Pi starts @ at a token boundary (not in an email), including inside prose wrappers.
// Send only the token before the caret, never the surrounding draft.
function setDraft(text, caret) {
  draft = text;
  chat.setDraft(text);
  insertCaret = undefined;
  const token = caret != null && /(?:^|[\s，。：；！？、])[([{<\x60]*(@"[^"\n]*|@[^\s"，。：；！？、]*)$/.exec(text.slice(0, caret))?.[1];
  mention = token ? { token, end: caret } : null;
  // Ask even prefix-only hosts for the whole command list once; rank it here.
  chat.complete(token || (/^\/\S*$/.test(text) ? "/" : ""));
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
      o.description && o.description.includes("![")
        ? ui.markdown(o.description, { key: "description", agentImages: true, selectable: false })
        : o.description ? ui.text(o.description, { key: "description", size: kit.size.xs, color: "muted", w: "full", wrap: true }) : null,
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
    q.message ? ui.markdown(q.message, { key: "context", agentImages: true }) : null,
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

// An ask in the conversation, inside the reply: the agent's questions, then Leo's answer (or
// that he dismissed them).
function askLine(a) {
  const many = a.questions.length > 1;
  const said = (r) => [r.selected.join(", "), r.text].filter(Boolean).join(" — ") || "None of the options";
  const answered = a.state === "answered";
  return ui.col({ key: `ask:${a.id}`, w: "full", px: 14, py: 10, gap: 6, enter: "fade" }, [
    ui.row({ key: "asked", w: "full", gap: 8, align: "start" }, [
      kit.icon("question", { size: kit.size.md, color: "accent" }),
      ui.col({ key: "questions", grow: 1, minW: 0, gap: 2 }, a.questions.map((q, i) =>
        ui.message(`${many ? `${i + 1}. ` : ""}${q.title}`, { key: q.id }))),
    ]),
    ui.row({ key: "outcome", w: "full", gap: 8, align: "start", pl: kit.size.md + 8 }, [
      answered && kit.meta("You", { key: "you", color: "accent", weight: "semibold" }),
      answered
        ? ui.col({ key: "answer", grow: 1, minW: 0 }, [ui.message(a.answers.map((r, i) => `${many ? `${i + 1}. ` : ""}${said(r)}`).join("\n"), { size: kit.size.sm })])
        : kit.meta(a.state === "dismissed" ? "You dismissed the questions." : "The agent stopped waiting for an answer.", { key: "outcome", w: "full", noWrap: false, wrap: true }),
    ]),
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
}

// Whether `said` has every word of `filter`.
function matches(said, filter) {
  const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
  const text = said.toLowerCase();
  return words.every((w) => text.includes(w));
}

// The models whose name, ID or provider has every word of `filter`.
function modelsMatching(filter, stars = []) {
  const models = chat.models();
  const legacy = new Map();
  for (const m of models) {
    // Older hosts join the raw provider and ID. New ones escape the provider.
    const slash = m.provider && m.id.startsWith(`${m.provider}/`) ? m.provider.length : m.id.indexOf("/");
    m.pair = m.provider && slash > 0 ? [m.provider, m.id.slice(slash + 1)] : null;
    m.raw = m.pair ? m.pair.join("/") : m.id;
    // Legacy keys always contain a slash. Use a slash-free pair for ambiguous names,
    // independent of the host's wire ID or which other models happen to be available.
    m.starId = m.pair?.some((s) => s.includes("/")) ? JSON.stringify(m.pair).replace(/\//g, "\\u002f") : m.raw;
    if (m.starId !== m.raw && stars.includes(m.raw)) legacy.set(m.raw, legacy.has(m.raw) ? null : m);
  }
  // A pre-upgrade star may identify only one of the available models. Never guess between two.
  for (const m of legacy.values()) if (m) m.starred = true;
  return models.filter((m) => {
    m.starred ||= stars.includes(m.starId);
    return !filter || matches(`${m.name} ${m.raw}`, filter);
  });
}

function chooseModel(m) {
  picker = null;
  if (!m.current) refused = chat.setModel(m.id);
}

function cycleModel() {
  const stars = app.settings().modelCycle;
  const models = modelsMatching("", stars).filter((m) => !stars.length || m.starred);
  if (!models.length) {
    openPicker("model");
    if (stars.length) refused = "No starred models are available. Star a model below to cycle to it.";
    return;
  }
  const at = models.findIndex((m) => m.current);
  chooseModel(models[(at + 1) % models.length]);
}

function saveModelPreference(patch) {
  try {
    app.set(patch);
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

function reload() {
  picker = null;
  refused = chat.reload();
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
  { key: "menu:images", icon: "image", label: "Open image…", detail: "Inspect an image from an agent reply", run: () => openPicker("images") },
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
    const { modelCycle, defaultModel } = app.settings();
    picker.hasStars = modelCycle.length > 0;
    return modelsMatching(f, modelCycle).map((m) => {
      const pair = m.pair;
      const pinned = pair && defaultModel?.[0] === pair[0] && defaultModel[1] === pair[1];
      const key = m.provider?.includes("/") ? `model-pair:${JSON.stringify(pair)}` : `model:${m.id}`;
      return {
        key, label: m.name, aside: m.provider, current: m.current, run: () => chooseModel(m),
        starred: m.starred, toggle: () => {
          const other = app.settings().modelCycle.filter((id) => id !== m.starId && id !== m.raw);
          saveModelPreference({ modelCycle: m.starred ? other : [...other, m.starId] });
        },
        pinned, pin: pair && (() => saveModelPreference({ defaultModel: pinned ? null : pair })),
      };
    });
  }
  if (picker.kind === "images") {
    return st.turns.slice().reverse().flatMap((t) => t.parts.flatMap((p) => (p.pictures || [])
      .filter((img) => matches(img.name, f))
      .map((img) => ({ key: `pick:${img.id}`, label: img.name, icon: "image", detail: t.user && oneLine(t.user).slice(0, 160),
        run: () => { picker = null; inspectImage(img.id); } }))));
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
  if (picker.kind === "images") return f ? `No image matches "${f}"` : "No images in agent replies yet";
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
  images: "Filter images in agent replies", model: "Filter the models", menu: "Filter the conversation menu", resume: "Filter the conversations", fork: "Filter your messages",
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
  reload: () => reload(),
  // `/model`: the picker; `/model NAME`: the one model NAME is (or matches), else the picker on it.
  model(arg) {
    if (!arg) return openPicker("model");
    const q = arg.toLowerCase();
    const found = modelsMatching(arg);
    const exact = found.filter((m) => m.raw.toLowerCase() === q || m.name.toLowerCase() === q);
    if (exact.length === 1) chooseModel(exact[0]);
    else if (found.length === 1) chooseModel(found[0]);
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
function send(st, text, how) {
  if (!text.trim() && !st.images.length) return;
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
  if (!c) return [];
  if (mention) return c.text === mention.token ? c.items.map((it) => ({ ...it, mention })) : [];
  if (c.text !== "/" || !/^\/\S*$/.test(draft) || dismissed === draft) return [];
  const query = draft.slice(1).toLowerCase();
  if (!query) return c.items;
  return c.items.map((it) => ({ it, rank: commandRank(it.label || "", query) }))
    .filter((m) => m.rank >= 0).sort((a, b) => a.rank - b.rank).map((m) => m.it);
}

function pick(it) {
  if (it.mention) {
    if (it.mention !== mention) return;
    const { token, end } = mention;
    const before = draft.slice(0, end - token.length) + it.insert;
    const close = token.startsWith('@"') && draft[end] === '"';
    setDraft(before + draft.slice(close ? end + 1 : end));
    insertCaret = before.length;
    return;
  }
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

// The completion menu's own keys, which come before the composer's while it is open.
const MENU_KEYS = ["up", "down", "tab", "enter", "escape"];
const MODEL_PREF_KEYS = ["shift+enter", "alt+enter"];

// The keys the composer handles itself, now (`K`: the keymap's, from chat.keys()).
function composerKeys(st, items, K) {
  if (picker) {
    const own = picker.kind === "model" ? [...MODEL_PREF_KEYS, ...K.cycleModel.keys] : picker.kind === "tree" ? ["shift+enter"] : [];
    return [...MENU_KEYS, ...K.model.keys, ...K.conversations.keys, ...own];
  }
  const keys = [...K.send.keys, ...K.followUp.keys, ...K.model.keys, ...K.cycleModel.keys, ...K.thinking.keys, ...K.conversations.keys,
    ...K.previous.keys, ...K.next.keys, ...K.latest.keys];
  if (items.length) keys.push(...MENU_KEYS);
  else if (mention && !st.completions) keys.push("escape");
  if (st.working) keys.push(...K.stop.keys);
  if (draft === "") keys.push(...K.recall.keys);
  return keys;
}

function movePicker(st, at, rows) {
  picker.at = at;
  if (picker.kind === "images") {
    const row = (rows || pickerRows(st))[at];
    if (row) app.scrollCenter(row.key);
  }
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
  if (e.chord === "up" || e.chord === "down") {
    movePicker(st, (at + (e.chord === "up" ? rows.length - 1 : 1)) % rows.length, rows);
  } else if (e.chord === "shift+enter") rows[at].ask();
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
  if (K.previous.keys.includes(e.chord)) return goToMessage(st, -1);
  if (K.next.keys.includes(e.chord)) return goToMessage(st, 1);
  if (K.latest.keys.includes(e.chord)) return jumpToLatest(st);
  if (mention && e.chord === "escape" && (items.length || !st.completions)) {
    mention = null;
    chat.complete("");
    return;
  }
  if (items.length && MENU_KEYS.includes(e.chord)) {
    if (e.value !== draft) return;
    if (e.chord === "up" || e.chord === "down") picked = (picked + (e.chord === "up" ? items.length - 1 : 1)) % items.length;
    else if (e.chord === "escape") dismissed = draft;
    else pick(items[Math.min(picked, items.length - 1)]);
    return;
  }
  if (K.send.keys.includes(e.chord)) send(st, e.value, st.working ? "steer" : "send");
  else if (K.followUp.keys.includes(e.chord)) send(st, e.value, st.working ? "followUp" : "send");
  else if (K.stop.keys.includes(e.chord) && st.working) stop(st);
  else if (K.recall.keys.includes(e.chord) && e.value === "") recall(st);
}

// The composer's toolbar: image picker, model and thinking level, what the keys do now,
// Stop while the agent works, and Send (Steer while it works).
function composerTools(st, K) {
  const ready = !!draft.trim() || st.images.length > 0;
  const action = st.working ? "Steer the agent" : "Send message";
  const hint = st.working
    ? [K.send.label && `${K.send.label} steers`, K.followUp.label && `${K.followUp.label} queues`, K.stop.label && `${K.stop.label} stops`]
    : ["/ for commands", `${K.send.keys.includes("enter") ? "Shift+Enter" : "Enter"}: new line`];
  // Keep send and stop accessible when the model name is long.
  return ui.row({ key: "tools", w: "full", minH: kit.CONTROL + 8, pl: 6, pr: 6, pb: 6, gap: 2, align: "center" }, [
    kit.iconButton("paperclip", () => chat.pickImages(), { key: "attach", help: "Attach images · Paste or drop on the message field" }),
    modelChips(st, K),
    kit.meta(hint.filter(Boolean).join(" · "), { key: "hint", color: "dim", truncate: true, grow: 1, minW: 0, w: 0, pl: 6 }),
    st.working && ui.box({
      key: "stop", w: kit.CONTROL, h: kit.CONTROL, center: true, radius: 6, fill: "surface", border: "border", borderWidth: 1, hover: "raised", press: "selected",
      cursor: "pointer", help: withKey("Stop the agent", K.stop), onPress: () => stop(st), enter: "fade scale",
    }, [kit.icon("stop", { color: "text", weight: "fill", size: kit.size.sm })]),
    ui.box({
      key: "send", w: kit.CONTROL, h: kit.CONTROL, center: true, radius: 6, ml: 4,
      fill: ready ? "accent" : "raised", disabled: !ready, cursor: ready ? "pointer" : "default",
      help: K.send.label ? `${action} (${K.send.label})` : action, onPress: () => send(st, draft, st.working ? "steer" : "send"),
    }, [kit.icon("arrow-up", { color: ready ? "accent-text" : "dim", weight: "bold", size: kit.size.sm })]),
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
  if (st.connected && st.agent?.login) {
    const provider = st.agent.login.provider;
    const message = st.agent.message || "Log in to Pi.";
    return ui.row({ key: "agent", w: "full", gap: 8, align: "center", fill: "warning-bg", radius: 6, pl: 12, pr: 8, py: 8 }, [
      kit.body(provider ? `${provider}: ${message}` : message, { color: "text", wrap: true, grow: 1, minW: 0 }),
      kit.button("Log in", () => { refused = chat.login(); }, { key: "pi-login", tone: "primary" }),
    ]);
  }
  const line = agentLine(st);
  if (!line) return null;
  if (!st.startAgain && line.tone !== "danger") return ui.row({ key: "agent", w: "full", gap: 6, align: "center" }, [kit.chip(line.text, line.tone)]);
  return ui.col({ key: "agent", w: "full", gap: 6, fill: "danger-bg", radius: 6, pl: 12, pr: 8, py: 8 }, [
    errorMessage("agent", line.text, "text"),
    st.startAgain && kit.button("Start again", () => { refused = chat.startAgain(); }, { key: "start-again", tone: "primary" }),
  ]);
}

// What drovx sets up on the machine: the offer of Rex's trust rule for the agent host (asked
// once: yes adds the line, no is remembered), why the host could not be installed, and the
// offer to set up the agent skills (no is remembered for those changes).
function setupCard(st) {
  const s = st.setup || {};
  const trust = s.trust;
  const skills = s.skills;
  if (!trust && !s.problem && !skills) return null;
  return ui.col({ key: "setup", w: "full", gap: 6 }, [
    s.problem && errorMessage("problem", s.problem, "warning"),
    skills && kit.card({ key: "skills", fill: "popover", gap: 8 }, [
      ui.row({ key: "head", w: "full", gap: 6, align: "center" }, [
        kit.icon("puzzle-piece", { size: kit.size.sm, color: "accent" }),
        ui.text("Set up the agent skills on this machine?", { size: kit.size.md, weight: "semibold", color: "text", grow: 1, minW: 0, wrap: true }),
      ]),
      ui.text("Agents here learn to build drovx panels, show web pages and drive Rex from skills in ~/.agents/skills. drovx would:",
        { key: "what", size: kit.size.sm, color: "muted", w: "full", wrap: true }),
      ui.col({ key: "changes", w: "full", gap: 2 }, skills.changes.map((c, i) =>
        ui.text("• " + c, { key: `c${i}`, size: kit.size.sm, color: "text", w: "full", wrap: true, selectable: true }))),
      skills.problem && errorMessage("skills-problem", skills.problem, "warning"),
      ui.text("Settings → Skills shows them for each machine.", { key: "where", size: kit.size.xs, color: "dim", w: "full" }),
      ui.row({ key: "actions", w: "full", gap: 8, justify: "end" }, [
        kit.button("No, thanks", () => chat.skillsSetup(false), { key: "skills-no", disabled: skills.busy }),
        kit.button("Set up", () => chat.skillsSetup(true), { key: "skills-yes", tone: "primary", busy: skills.busy && "Setting up…" }),
      ]),
    ]),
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

// Numbers as the chat says them: 1,234 in full, 12.4k short.
const count = (n) => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
function tokens(n) {
  if (n >= 100000) return `${Math.round(n / 1000)}k`;
  if (n >= 1000) return `${(n / 1000).toFixed(1).replace(/\.0$/, "")}k`;
  return `${n}`;
}

// Dollars as the chat says them: $0.084, $1.27.
function dollars(c) {
  if (c >= 1) return `$${c.toFixed(2)}`;
  if (c > 0 && c < 0.001) return "<$0.001";
  return `$${c.toFixed(3)}`;
}

// The time of day of `ms` (14:02); the date too when it is not today.
function clock(ms) {
  if (ms == null) return null;
  const d = new Date(ms);
  const hm = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  return new Date().toDateString() === d.toDateString() ? hm : `${d.toDateString().slice(4, 10)}, ${hm}`;
}

// ---- Copy -------------------------------------------------------------------------------------------

// The copy button pressed last shows a check for a moment.
let copied = null;
let copyError = null;
let copyAttempt = 0;

async function copy(key, text) {
  const attempt = ++copyAttempt;
  copied = copyError = null;
  try {
    const result = text.turn ? chat.copyAnswer(text.turn, String(text.history)) : app.copy(typeof text === "function" ? text() : text);
    if (!await result || attempt !== copyAttempt) return;
    copied = key;
  } catch (e) {
    if (attempt !== copyAttempt) return;
    copyError = `Could not copy: ${e.message}. Try copying again.`;
  }
  setTimeout(() => {
    if (attempt === copyAttempt) copied = copyError = null;
  }, copyError ? 5000 : 1500);
}

function copyFailure() {
  return copyError && kit.body(copyError, { key: "copy-error", color: "danger", wrap: true, w: "full" });
}

// A string, a function giving it, or a turn whose original Markdown stays in Rust.
function copyButton(key, help, text) {
  const done = copied === key;
  return ui.box({
    key: `copy:${key}`, w: kit.size.md + 10, h: kit.size.md + 10, center: true, radius: 4, hover: "raised", press: "selected", cursor: "pointer",
    help: done ? "Copied" : help, onPress: () => copy(key, text),
  }, [kit.icon(done ? "check" : "copy", { key: done ? "done" : "copy", size: kit.size.sm, color: done ? "accent" : "muted", weight: done ? "bold" : "regular" })]);
}

// ---- The header -------------------------------------------------------------------------------------

// How long the agent worked in the conversation, in ms (the turn running counted so far).
function worked(st) {
  return st.turns.reduce((sum, t) => {
    const w = t.work;
    const ms = t.duration != null ? t.duration : w && w.duration != null ? w.duration : t.state === "running" && t.at != null ? Date.now() - t.at : 0;
    return sum + (ms || 0);
  }, 0);
}

// A child is a read-only layer over this chat, never a conversation change.
// Keep the parent's scroller and focused field mounted, but take its keys.
let viewing = null;
let choosing = null;
const activeChild = (t) => t.status === "running" || t.status === "queued";
const childModel = (t) => [t.model, t.thinking].filter(Boolean).join(" · ");

function viewChild(id) {
  choosing = null;
  viewing = id;
}

function showChildren(st) {
  const live = st.subagents.filter(activeChild);
  const rows = live.length ? live : st.subagents;
  if (rows.length === 1) return viewChild(rows[0].id);
  // Don't move the selection when a sibling finishes.
  choosing = { ids: rows.map((t) => t.id), at: 0 };
}

function childKey(e, st, K) {
  if (e.chord === "escape") return viewChild(null);
  if (K.subagents.keys.includes(e.chord)) {
    if (choosing || viewing) return viewChild(null);
    return showChildren(st);
  }
  if (!choosing) return;
  const { ids, at } = choosing;
  if (e.chord === "enter" || e.chord === "tab") return viewChild(ids[at]);
  if (e.chord === "up" || e.chord === "down") {
    choosing.at = (at + (e.chord === "up" ? ids.length - 1 : 1)) % ids.length;
    app.scrollCenter(`child:${st.id}:${ids[choosing.at]}`);
  }
}

function childTitle(t) {
  return `${t.number}. ${t.title || "Subagent"}`;
}

function childActivity(s, key) {
  const live = s.state === "running";
  return ui.row({ key, w: "full", minH: kit.CONTROL, gap: 8, align: "center" }, [
    kit.icon(ICONS[s.group] || "wrench", { size: kit.size.sm }),
    kit.meta(verb(s), { color: live ? "accent" : "muted" }),
    s.label !== s.tool && stepTarget(s),
    ...stepFacts(s),
  ]);
}

function childBar(st, K) {
  const live = st.subagents.filter(activeChild);
  if (!live.length && !choosing) return null;
  const label = live.length ? `${live.length} subagent${live.length === 1 ? "" : "s"} running` : "Subagents";
  return ui.col({ key: "subagents", w: "full" }, [
    ui.row({ key: "show-children", w: "full", px: kit.PAD, gap: 8, h: kit.ROW, align: "center", hover: "hover", cursor: "pointer",
      help: withKey("View subagents", K.subagents), onPress: () => choosing ? viewChild(null) : showChildren(st) }, [
      kit.icon("tree-structure", { size: kit.size.md, color: "accent" }),
      kit.meta(label, { color: "text", weight: "medium" }),
      kit.meta(live.length === 1 ? live[0].title : "", { grow: 1, minW: 0, truncate: true }),
      kit.meta(choosing ? "Esc" : K.subagents.label || ""),
      kit.icon(choosing ? "caret-up" : live.length === 1 ? "caret-right" : "caret-down", { size: kit.size.sm }),
    ]),
    choosing && ui.col({ key: "children", w: "full", maxH: 240, scrollY: true }, choosing.ids.map((id, i) => {
      const t = st.children.get(id);
      const model = childModel(t);
      return ui.col({ key: `child:${st.id}:${id}`, w: "full", px: kit.PAD, py: 6, gap: 4, fill: choosing.at === i ? "selected" : null,
        hover: "hover", cursor: "pointer", onPress: () => viewChild(id) }, [
        ui.row({ w: "full", gap: 8, align: "center" }, [
          kit.body(childTitle(t), { weight: "medium", truncate: true, grow: 1, minW: 0, help: t.title }),
          childStatus(t),
          choosing.at === i && kit.icon("caret-right", { size: kit.size.sm, color: "accent" }),
        ]),
        model && kit.meta(model, { w: "full", truncate: true, help: model }),
        t.activity && childActivity(t.activity, "activity"),
      ]);
    })),
    kit.rule(),
  ]);
}

const childStates = {
  queued: ["Queued", "muted", "clock"],
  running: ["Running", "accent", "circle-notch"],
  completed: ["Completed", "success", "check-circle"],
  failed: ["Failed", "danger", "x-circle"],
  aborted: ["Stopped", "warning", "stop-circle"],
  interrupted: ["Interrupted", "warning", "warning-circle"],
  disconnected: ["Disconnected", "muted", "plug"],
};

function childStatus(t) {
  const [label, color, icon] = childStates[t.status] || [t.status, "muted", "circle"];
  return ui.row({ key: "outcome", gap: 5, align: "center" }, [
    t.status === "running" ? spinner(kit.size.sm, color) : kit.icon(icon, { size: kit.size.sm, color }),
    kit.meta(label, { color, weight: "medium" }),
  ]);
}

// A delegation has its own lifetime. Keep it outside the tool rail even after
// the parent folds its work, and keep its outcome next to the original task.
function delegation(turn, t) {
  const model = childModel(t);
  const time = t.endedAt != null ? clock(t.endedAt) : null;
  return ui.row({ key: `step:${turn.id}/${t.id}`, w: "full", px: 16, py: 12, gap: 10, align: "center",
    fill: "canvas", hover: "hover", cursor: "pointer", help: `Open subagent: ${t.title}`, onPress: () => viewChild(t.id) }, [
    kit.icon("tree-structure", { size: kit.size.lg, color: "violet" }),
    ui.col({ grow: 1, minW: 0, gap: 4 }, [
      kit.body(t.title || "Subagent", { w: "full", maxLines: 2, weight: "semibold" }),
      ui.row({ w: "full", gap: 8, align: "center" }, [
        kit.meta(`Subagent ${t.number}`, { color: "violet", weight: "medium" }),
        model && kit.meta(model, { truncate: true, grow: 1, minW: 0, help: model }),
      ]),
      t.activity && childActivity(t.activity, "activity"),
    ]),
    ui.col({ align: "end", gap: 4 }, [
      childStatus(t),
      time && kit.meta(time, { help: new Date(t.endedAt).toString() }),
    ]),
    kit.icon("caret-right", { size: kit.size.sm }),
  ]);
}

function completionLine(t) {
  const { text, report, status } = t.notification;
  const [, color, icon] = childStates[status] || ["", "muted", "tree-structure"];
  const key = `${t.id}:${t.at}`;
  const open = report && openReports[key];
  const narrow = editorWidth < kit.size.md * 31;
  const action = open ? "Hide report" : "Show report";
  return ui.col({ key: "completion", w: "full", gap: 8 }, [
    ui.row({ key: `report:${t.id}`, w: "full", gap: 8, px: 6, py: 4, radius: 6, align: "center",
      ...(report && { hover: "hover", cursor: "pointer", help: action, onPress: () => { openReports[key] = !open; } }) }, [
      kit.icon(icon, { size: kit.size.md, color }),
      (narrow ? ui.col : ui.row)({ grow: 1, minW: 0, gap: 6, align: narrow ? "start" : "center" }, [
        kit.body(text, { weight: "medium", ...(narrow ? { w: "full" } : { grow: 1, minW: 0 }), maxLines: 2, help: text }),
        ui.row({ gap: 8, align: "center" }, [
          t.at != null && kit.meta(clock(t.at)),
          report && kit.meta(action, { color: "accent" }),
          report && kit.icon(open ? "caret-up" : "caret-down", { size: kit.size.sm, color: "accent" }),
        ]),
      ]),
    ]),
    open && ui.col({ key: "report", w: "full", px: 16, py: 12, radius: 8, fill: "surface" }, [
      ui.markdown(report),
      ui.row({ w: "full", justify: "end" }, [copyButton(`report:${t.id}`, "Copy report", report)]),
    ]),
  ]);
}

// Reconstruct the same turn shape as the parent: prose before a tool is a
// text step; prose after the last tool is the answer. No parent step lookups.
function childTurns(task) {
  const turns = [];
  const [provider, ...path] = (task.model || "").split("/");
  const model = { name: path.join("/") || provider || "Subagent", provider: path.length ? provider : null };
  let turn;
  function start(user) {
    turn = { id: `child:${task.id}:${turns.length}`, child: task, model, state: "complete", user, parts: [], work: { steps: [] } };
    turns.push(turn);
  }
  function tool(s) {
    for (const p of turn.parts) {
      turn.work.steps.push({ ...p, kind: "text", group: "text", label: oneLine(p.text), state: "done" });
    }
    turn.parts = [];
    turn.work.steps.push(s);
  }
  for (const [i, m] of (chat.subagent(task.id) || []).entries()) {
    if (m.role === "user") start(m.text);
    else {
      if (!turn) start(null);
      if (m.kind === "tool") tool(m);
      else if (m.text) turn.parts.push({ kind: "markdown", id: `text:${i}`, text: m.text });
    }
  }
  if (!turn) start(null);
  if (activeChild(task)) {
    turn.state = "running";
    if (task.activity && !turn.work.steps.some((s) => s.state === "running" && s.tool === task.currentTool)) {
      tool({ ...task.activity, id: "current" });
    }
  }
  return turns;
}

function childChat(st, t) {
  const turns = childTurns(t);
  const live = activeChild(t);
  return ui.col({ key: "child-chat", pin: { top: 0, left: 0, right: 0, bottom: 0 }, w: "full", h: "full", fill: "canvas", onPress: () => {} }, [
    ui.col({ key: "child-header", w: "full", fill: "chrome", px: kit.PAD, py: 8, gap: 6 }, [
      ui.row({ w: "full", gap: 8, align: "center" }, [
        ui.row({ key: "back-parent", gap: 6, align: "center", h: kit.CONTROL, px: 6, radius: 6, hover: "hover", cursor: "pointer",
          help: "Back to parent (Esc)", onPress: () => viewChild(null) }, [
          kit.icon("arrow-left", { size: kit.size.sm, color: "accent" }),
          kit.meta("Back to parent", { color: "accent", weight: "medium" }),
        ]),
        kit.meta(st.title || "Agent", { truncate: true, grow: 1, minW: 0 }),
        kit.meta("Esc"),
      ]),
      ui.row({ w: "full", gap: 8, align: "center" }, [
        kit.body(`Subagent ${t.number} · ${t.title}`, { weight: "semibold", grow: 1, minW: 0, truncate: true, help: t.title }),
        childStatus(t),
        t.endedAt != null && kit.meta(clock(t.endedAt)),
      ]),
      copyFailure(),
    ]),
    kit.rule(),
    ui.col({ key: `child-log:${t.id}`, grow: 1, minH: 0, w: "full", scrollY: true, stickBottom: true, align: "center" }, [
      ui.col({ w: "full", maxW: COLUMN, pad: kit.PAD, gap: 20 }, turns.map((turn) =>
        ui.col({ key: turn.id, w: "full", gap: 14 }, [
          turn.user && userBox(st, turn),
          replyBox(st, turn),
          !turn.parts.length && !turn.work.steps.length && kit.meta(live ? "Waiting for the first message…" : "No messages were saved."),
        ]))),
    ]),
    kit.rule(),
    kit.meta("Read-only · Pi can’t steer a running subagent.", { w: "full", px: kit.PAD, py: 12 }),
  ]);
}

function header(st) {
  const K = chat.keys();
  const status = STATUS[st.agentStatus] || STATUS.idle;
  const turns = st.turns.filter((t) => t.state !== "sending").length;
  const ms = worked(st);
  return ui.col({ key: "header", w: "full", fill: "chrome" }, [
    ui.row({ w: "full", minH: kit.ROW + 4, py: 4, pl: kit.PAD, pr: kit.PAD - 6, gap: 10, align: "center" }, [
      kit.icon("robot", { size: kit.size.lg, color: "accent", weight: "fill" }),
      kit.body(st.title || "Agent", { weight: "semibold", truncate: true, grow: 1, minW: 0, help: st.title || "Agent" }),
      st.loaded && ui.row({ key: "status", align: "center", gap: 6 }, [
        st.agentStatus === "working" ? spinner(kit.size.sm, status[1]) : ui.box({ key: "dot", w: 6, h: 6, radius: 3, fill: status[1] }, []),
        kit.meta(status[0], { color: status[1], weight: "medium" }),
      ]),
      turns > 0 && ui.box({ key: "bar", w: 1, h: kit.size.md, fill: "border" }, []),
      turns > 0 && ui.row({ key: "totals", gap: 8, align: "center", help: "Conversation length and time spent working" }, [
        kit.meta(`${turns} turn${turns === 1 ? "" : "s"}`),
        ms > 0 && editorWidth > kit.size.md * 25 && kit.meta(seconds(ms), { key: "worked" }),
      ]),
      kit.iconButton("chats", () => openPicker("menu"), { key: "conversations", help: withKey("New, resume, fork, compact or go back in the conversation", K.conversations) }),
    ]),
    kit.rule(),
    childBar(st, K),
  ]);
}

// ---- The composer's chips and context meter ---------------------------------------------------------

function chipControl(key, iconName, words, aside, onPress, help) {
  return ui.row(Object.assign({ key, h: kit.CONTROL, px: 6, gap: 6, align: "center", radius: 6, help, shrink: true, minW: 0 },
    onPress && { hover: "raised", press: "selected", cursor: "pointer", onPress }), [
    editorWidth >= kit.size.md * 25 && kit.icon(iconName, { size: kit.size.sm, color: "muted" }),
    (editorWidth < kit.size.md * 27 ? ui.col : ui.row)({ key: "choice", gap: editorWidth < kit.size.md * 27 ? 0 : 6, shrink: true, minW: 0 }, [
      kit.meta(words, { color: "text", truncate: true, shrink: true, minW: 0 }),
      aside && kit.meta(aside, { key: "aside", truncate: true, shrink: true, minW: 0 }),
    ]),
    onPress && kit.icon("caret-down", { key: "more", size: kit.size.xs }),
  ]);
}

function modelChips(st, K) {
  const m = st.model;
  const canThink = st.thinkingLevels && st.thinkingLevels.length > 1;
  return ui.row({ key: "models", shrink: true, minW: 0, gap: 2, align: "center" }, [
    m && chipControl("model", "cpu", m.name, m.provider, () => openPicker("model"),
      withKey(`${[m.name, m.provider].filter(Boolean).join(" · ")}: pick a model`, K.model) + (K.cycleModel.label ? ` · Next model (${K.cycleModel.label})` : "")),
    st.thinking && chipControl("thinking", "brain", st.thinking, null, canThink ? () => { refused = chat.cycleThinking(); } : null,
      canThink ? withKey(`Thinking: ${st.thinking}; next level`, K.thinking) : "This model does not think"),
  ]);
}

// The context the conversation fills: a bar, the share used, used of the most. Warning colour
// from 80 %. A click opens Compact.
function contextMeter(st) {
  const max = st.contextWindow;
  const used = st.contextTokens;
  if (!(max > 0)) return null;
  const share = used == null ? null : Math.min(1, used / max);
  const tone = share != null && share >= 0.8 ? "warning" : "accent";
  const W = kit.size.md * (editorWidth < kit.size.md * 27 ? 2.5 : 5);
  const help = used == null
    ? `Context window: ${count(max)} tokens. The agent has not said how much it uses yet.`
    : `Context: ${count(used)} of ${count(max)} tokens used (${Math.round(100 * share)} %). ${count(Math.max(0, max - used))} tokens remaining.\nClick to compact the conversation and free some.`;
  return ui.row({ key: "context", h: kit.CONTROL, px: 4, gap: 6, align: "center", radius: 6, hover: "raised", cursor: "pointer", help, onPress: () => openPicker("compact") }, [
    ui.box({ key: "track", w: W, h: 4, radius: 2, fill: "raised" }, [
      share != null && ui.box({ key: "used", w: Math.max(2, Math.round(W * share)), h: 4, radius: 2, fill: tone, layout: true }, []),
    ]),
    editorWidth >= kit.size.md * 25 && kit.meta("Context", { key: "label" }),
    share != null && kit.meta(`${Math.round(100 * share)} %`, { key: "share", color: share >= 0.8 ? "warning" : "text" }),
    kit.meta(used == null ? `${tokens(max)} max` : `${tokens(used)} / ${tokens(max)}`, { key: "tokens" }),
  ]);
}

function statusLine(st) {
  const priced = st.turns.filter((t) => t.usage && t.usage.cost != null);
  if (!st.contextWindow && !priced.length) return null;
  const total = priced.reduce((sum, t) => sum + t.usage.cost, 0);
  return ui.row({ key: "status", w: "full", align: "center", gap: 4, wrap: true }, [
    contextMeter(st),
    ui.spacer(),
    priced.length > 0 && ui.row({ key: "session", align: "center", gap: 6, help: `Reported cost for ${priced.length} of ${st.turns.length} turns` }, [
      editorWidth >= kit.size.md * 25 && kit.meta("Session"),
      kit.meta(dollars(total), { color: "text", weight: "medium", mono: true }),
    ]),
  ]);
}

// ---- Leo's message ----------------------------------------------------------------------------------

// The message Alt+Up and Alt+Down went to, briefly outlined.
let focusTurn = null;

// Image handles point at the Rust conversation. No image payload crosses the JS heap.
let enlarged = null;
function pictures(images, composing) {
  if (!images || !images.length) return null;
  return ui.row({ key: "images", w: "full", gap: 8, wrap: true, align: "center" }, images.map((pic) => {
    const large = enlarged === pic.src;
    const width = Math.min(editorWidth, large ? COLUMN : composing ? 88 : 192);
    return ui.col({ key: pic.src, w: width, shrink: true, gap: 2, enter: "fade", layout: true }, [
      ui.box({ key: "picture", w: "full", cursor: "pointer", help: large ? "Shrink image" : "Enlarge image",
        onPress: () => { enlarged = large ? null : pic.src; } }, [
        ui.image({ src: pic.src, label: pic.label, maxW: width, maxH: large ? (composing ? 160 : 620) : composing ? 60 : 132, radius: 6 }),
      ]),
      ui.row({ key: "actions", w: "full", gap: 2, align: "center" }, [
        !composing && kit.meta(pic.label, { key: "label", grow: 1, minW: 0, truncate: true, help: pic.label }),
        kit.iconButton("copy", () => chat.copyImage(pic.src), { key: "copy", help: "Copy image" }),
        composing && kit.iconButton("x", () => { refused = null; chat.removeImage(pic.src); }, { key: `remove:${pic.src}`, help: "Remove image" }),
      ]),
    ]);
  }));
}

function reuse(st, t) {
  refused = t.images.length ? chat.reuseImages(t.id) : null;
  if (refused) return;
  picker = null;
  setDraft([draft, t.user].filter(Boolean).join("\n\n"));
  jumpToLatest(st);
}

function userBox(st, t) {
  const fork = !t.child && t.state !== "sending" && t.state !== "running";
  const call = skillCall(t.user);
  const focused = focusTurn === t.id;
  return ui.col({
    key: `u:${st.id}:${t.id}`, w: "full", fill: "surface", radius: 12, px: 16, pt: 10, pb: 16, gap: 8,
    border: focused ? "accent" : "border", borderWidth: 1, enter: "fade slide-up",
  }, [
    ui.row({ key: "head", w: "full", h: kit.size.md + 12, gap: 8, align: "center" }, [
      kit.icon(t.child ? "robot" : "user", { size: kit.size.md, color: "accent" }),
      kit.body(t.child ? "Parent" : "You", { color: "accent", weight: "semibold" }),
      t.at != null && kit.meta(clock(t.at), { key: "at", color: "dim", truncate: true, shrink: true, minW: 0, help: new Date(t.at).toString() }),
      call.skill && kit.chip(`skill:${call.skill}`, "neutral", { key: "skill" }),
      t.state === "sending" && kit.meta("sending…", { key: "sending", color: "dim" }),
      ui.spacer(),
      ui.row({ key: "actions", gap: 4 }, [
        t.user && copyButton(`u:${t.id}`, t.child ? "Copy the task" : "Copy your message", t.user),
        !t.child && !st.ask && t.state !== "sending" && kit.iconButton("arrow-bend-up-left", () => reuse(st, t), { key: `reuse:${t.id}`, size: kit.size.md + 10, help: "Add this message to the draft" }),
        fork && kit.iconButton("git-fork", () => forkFrom(t), { key: `fork:${t.id}`, size: kit.size.md + 10, help: "Fork: a new conversation from this message, its text back in the composer" }),
      ]),
    ]),
    t.user && ui.col({ key: "text", w: "full" }, [ui.message(call.skill && call.text.trim() ? call.text : t.user)]),
    pictures(t.images, false),
  ]);
}

// ---- The agent's work: the timeline -----------------------------------------------------------------

// A step's icon, by what it does.
const ICONS = { read: "file-text", edit: "pencil-simple", command: "terminal", search: "magnifying-glass", other: "wrench", thinking: "brain", text: "chat-text" };

// What a step did (or does, while it runs), as the word before its target.
const VERBS = {
  read: ["Reading", "Read"], edit: ["Editing", "Edited"], command: ["Running", "Ran"], search: ["Searching", "Searched"],
  thinking: ["Thinking", "Thought"], text: ["Writing", "Wrote"],
};

function verb(s) {
  const now = s.state === "running" || s.state === "preparing";
  const v = VERBS[s.group];
  if (v) return v[now ? 0 : 1];
  return s.tool || "Tool";
}

// The per-tool display of what a step works on: a command line, a file, a pattern; an edit's
// lines. Without a target the chat knows, the host's label.
function stepTarget(s) {
  if (s.kind !== "tool") return ui.text(s.label, { key: "target", size: kit.size.xs, color: "dim", truncate: true, grow: 1, minW: 0 });
  // The host's label starts with the tool's name, which the verb already says.
  if (!s.target) {
    const said = s.tool && s.label.startsWith(`${s.tool} `) ? s.label.slice(s.tool.length + 1) : s.label;
    return ui.text(said, { key: "target", size: kit.size.xs, mono: true, color: "text", truncate: true, grow: 1, minW: 0, help: s.label });
  }
  const runs = [];
  if (s.group === "command") runs.push({ text: "$ ", color: "dim" }, { text: s.target, color: "text" });
  else if (s.group === "search") runs.push({ text: s.target, color: "text" });
  else runs.push({ text: s.target, color: "text" });
  if (s.added != null) runs.push({ text: `  +${s.added}`, color: "success" }, { text: ` −${s.removed || 0}`, color: "danger" });
  return ui.rich(runs.map((r) => Object.assign({ size: kit.size.xs, mono: true }, r)), { key: "target", truncate: true, grow: 1, minW: 0, help: s.target });
}

// What a step says after its target: its lines or folder, an exit code, its state when news.
function stepFacts(s) {
  const failed = s.state === "failed";
  const exit = s.exitCode != null ? `exit ${s.exitCode}` : null;
  return [
    s.detail && kit.meta(s.detail, { key: "detail", color: "dim" }),
    exit && kit.meta(exit, { key: "exit", color: s.exitCode === 0 ? "dim" : "danger" }),
    failed && !exit && kit.chip("failed", "danger", { key: "mark" }),
    s.state === "cancelled" && kit.chip("stopped", "warning", { key: "mark" }),
    s.state === "waiting" && kit.chip("waiting", "info", { key: "mark" }),
    s.durationMs >= 1000 && kit.meta(seconds(s.durationMs), { key: "ms", color: "dim" }),
  ];
}

// Long output is cut, so a huge log does not slow the chat: the first lines, and how many more.
const MAX_LINES = 400;
function cut(text) {
  const lines = text.split("\n");
  if (lines.length <= MAX_LINES) return text;
  return lines.slice(0, MAX_LINES).join("\n") + `\n… ${lines.length - MAX_LINES} more lines`;
}

// A block of monospaced text (a step's input or output), selectable, scrolling when long, with
// its copy button.
function codeBlock(key, text, color, copyKey, copyHelp, source) {
  return ui.box({ key, w: "full", fill: "surface", radius: 6, hoverGroup: true }, [
    ui.box({ key: "scroll", w: "full", px: 10, py: 6, maxH: 320, scrollY: true }, [
      ui.message(cut(text), { size: kit.size.xs, mono: true, color: color || "text" }),
    ]),
    ui.box({ key: "copy", pin: { top: 4, right: 4 }, fill: "surface", radius: 4, revealOnHover: true }, [copyButton(copyKey, copyHelp || "Copy", source || text)]),
  ]);
}

// What an open step shows: thinking or text as Markdown; a tool call's input, its pictures, its
// diff (an edit) and its output.
function stepBody(t, s, indent) {
  const d = t.child ? s : chat.step(t.id, s.id);
  if (!d) return null;
  const k = `${t.id}/${s.id}`;
  const parts = [];
  if (d.kind === "thinking") {
    // Thinking reads quieter than the answer.
    parts.push(ui.message(d.text || "", { key: "text", size: kit.size.sm, color: "muted" }));
  } else if (d.kind === "text") {
    parts.push(ui.markdown(d.text || "", { key: "text" }));
  } else {
    // A command shows as its command line, an edit as its diff; other tools as their input.
    if (d.input && s.group !== "command" && !(s.group === "edit" && d.diff)) parts.push(kit.label("Input", { key: "input-label" }), codeBlock("input", d.input, null, `${k}:in`, "Copy the input"));
    if (s.group === "command" && d.input) parts.push(codeBlock("command", `$ ${d.input}`, null, `${k}:cmd`, "Copy the command", d.input));
    (d.images || []).forEach((src, i) => parts.push(ui.col({ key: `image-${i}`, w: "full" }, [
      ui.image({ src, label: `Picture the agent read (${s.label})`, maxW: 480, maxH: 360, radius: 6 }),
      kit.iconButton("copy", () => chat.copyImage(src), { key: "copy", help: "Copy image" }),
    ])));
    if (d.diff) parts.push(ui.row({ key: "diff-label", w: "full", align: "center" }, [
      kit.label("Diff", { grow: 1 }), copyButton(`${k}:diff`, "Copy diff", d.diff),
    ]), ui.markdown("```diff\n" + d.diff.replace(/\n$/, "") + "\n```", { key: "diff" }));
    if (d.output) parts.push(kit.label("Output", { key: "output-label" }), codeBlock("output", d.output, d.state === "failed" ? "danger" : "text", `${k}:out`, "Copy the output"));
    if (d.error) parts.push(codeBlock("error", d.error, "danger", `${k}:err`, "Copy the error"));
  }
  return ui.col({ key: "body", w: "full", pl: indent, pr: 4, pt: 2, pb: 8, gap: 6, enter: "fade" }, parts);
}

// The running step's last lines: a command's output, the thinking as it comes.
function liveTail(t, s, indent) {
  if (s.kind === "tool" && !s.hasOutput) return null;
  const d = chat.step(t.id, s.id);
  const text = d && (d.kind === "thinking" ? d.text : d.output);
  if (!text || !text.trim()) return null;
  const lines = text.replace(/\s+$/, "").split("\n").slice(d.kind === "thinking" ? -2 : -3);
  const thinking = d.kind === "thinking";
  return ui.col({ key: "tail", w: "full", pl: indent, pr: 4, pb: 4, enter: "fade" }, [
    ui.col({ w: "full", fill: thinking ? null : "surface", radius: 6, px: thinking ? 0 : 10, py: thinking ? 0 : 6, gap: 1 }, lines.map((line, i) =>
      ui.text(line || " ", { key: `l${i}`, size: kit.size.xs, mono: !thinking, color: i === lines.length - 1 && !thinking ? "text" : "dim", truncate: true, w: "full" }))),
  ]);
}

// One step on the timeline: a node on the line (its icon, a spinner while it runs), what it did
// and to what, its facts. It opens to its body.
function step(t, s, first, last) {
  const key = `${t.id}/${s.id}`;
  const open = !!openSteps[key];
  const failed = failedStep(s);
  const live = s.state === "running" || s.state === "preparing";
  const indent = 30;
  const node = live ? spinner(kit.size.sm, "accent")
    : kit.icon(failed ? "x-circle" : ICONS[s.group] || "wrench", { key: "icon", size: kit.size.sm, color: failed ? "danger" : s.group === "thinking" ? "violet" : "muted", weight: failed ? "fill" : "regular" });
  return ui.col({ key: s.id, w: "full", enter: "fade slide-up", exit: "fade" }, [
    ui.row({
      key: `step:${key}`, w: "full", minH: kit.CONTROL, pr: 6, gap: 8, align: "center", radius: 6, hover: "hover", cursor: "pointer",
      help: open ? "Close the step" : "Open the step", onPress: () => { openSteps[key] = !open; },
    }, [
      ui.col({ key: "node", w: 22, h: kit.CONTROL, align: "center" }, [
        ui.box({ key: "up", w: 1, grow: 1, fill: first ? null : "border" }, []),
        ui.box({ key: "dot", w: 22, h: 22, radius: 11, center: true, fill: live ? "accent-bg" : "surface" }, [node]),
        ui.box({ key: "down", w: 1, grow: 1, fill: last && !open ? null : "border" }, []),
      ]),
      ui.text(verb(s), { key: "verb", size: kit.size.xs, color: failed ? "danger" : live ? "accent" : "muted", noWrap: true }),
      stepTarget(s),
      ...stepFacts(s),
    ]),
    live && !t.child ? liveTail(t, s, indent) : null,
    open && stepBody(t, s, indent),
  ]);
}

// Keep every operation addressable, but only build the tail or one page of rows.
// Live and finished turns share the same log. Looking back never chases the live tail.
const PAGE = 8;
const failedStep = (s) => s.state === "failed" || (s.exitCode != null && s.exitCode !== 0);
const filters = [["all", "All"], ["read", "Read"], ["search", "Search"], ["edit", "Edit"], ["command", "Run"], ["other", "Other"], ["thinking", "Thinking"], ["text", "Text"], ["failed", "Failed"]];

function logControl(key, words, active, run, tone) {
  return ui.row({ key, h: kit.CONTROL, px: 6, center: true, radius: 5, fill: active ? "raised" : null, hover: "surface", cursor: "pointer", onPress: run }, [
    kit.meta(words, { color: tone || (active ? "accent" : "muted"), weight: active ? "medium" : "regular" }),
  ]);
}

function stepLog(t, steps, state) {
  const counts = { all: steps.length, failed: 0 };
  for (const s of steps) {
    counts[s.group] = (counts[s.group] || 0) + 1;
    if (failedStep(s)) counts.failed++;
  }
  const filter = counts[state.filter] ? state.filter : "all";
  const rows = filter === "all" ? steps : steps.filter((s) => filter === "failed" ? failedStep(s) : s.group === filter);
  const last = Math.floor((rows.length - 1) / PAGE);
  const page = Math.min(state.page || 0, last);
  const start = page * PAGE;
  const go = (to) => { openWork[t.id] = { filter, page: to }; };
  const nav = (icon, label, to) => ui.box({
    key: `log:${t.id}:${icon}`, w: kit.CONTROL, h: kit.CONTROL, center: true, radius: 4, hover: "surface", cursor: "pointer",
    help: label, disabled: to === page || to < 0 || to > last, onPress: () => go(to),
  }, [kit.icon(icon, { size: kit.size.sm })]);
  return ui.col({ key: "log", w: "full", px: 10, pb: 8, gap: 4, enter: "fade" }, [
    ui.row({ key: "filters", w: "full", gap: 2, wrap: true, align: "center" }, [
      ...filters.filter(([f]) => counts[f]).map(([f, label]) => logControl(`filter:${t.id}:${f}`, `${label} ${counts[f]}`, filter === f,
        () => { openWork[t.id] = { filter: f, page: 0 }; }, f === "failed" ? "warning" : null)),
      ui.spacer(),
      last > 0 && ui.row({ key: "pages", gap: 2, align: "center" }, [
        kit.meta(`${start + 1}–${Math.min(start + PAGE, rows.length)} of ${rows.length}`),
        nav("caret-double-left", "First page", 0), nav("caret-left", "Previous page", page - 1),
        nav("caret-right", "Next page", page + 1), nav("caret-double-right", "Last page", last),
      ]),
    ]),
    ...rows.slice(start, start + PAGE).map((s, i) => step(t, s, i === 0, i === PAGE - 1 || i + start + 1 === rows.length)),
  ]);
}

// A test command can be named as such; an arbitrary shell command is never a passing test.
function stationLabel(s) {
  if (s.state === "cancelled") return "Stopped";
  const test = s.group === "command" && /^(?:(?:cargo|go|make|npm|pnpm|yarn|bun) test|(?:python3? -m )?pytest|ctest|vitest|jest)(?:\s|$)/.test(s.target || "");
  if (failedStep(s)) return test ? "Test failed" : "Failed";
  if (test && s.exitCode === 0) return "Passed";
  return ({ read: "Read", edit: "Edit", search: "Search", command: "Run", thinking: "Thought", text: "Wrote" })[s.group] || s.tool || "Tool";
}

function workTrace(t, steps) {
  const live = t.state === "running";
  const state = openWork[t.id];
  const expanded = state && !state.detail;
  const narrow = editorWidth < kit.size.md * 38;
  const limit = live || steps.length > 5 || editorWidth < kit.size.md * 22 ? 3 : 5;
  const shown = steps.slice(-limit);
  const hidden = steps.length - shown.length;
  const failures = steps.filter(failedStep).length;
  const title = `${steps.length} step${steps.length === 1 ? "" : "s"}${failures ? ` · ${failures} failed` : ""}`;
  const toggle = () => { openWork[t.id] = expanded ? null : { filter: "all", page: 0 }; };
  const history = ui.row({
    key: `work:${t.id}`, minH: kit.CONTROL, align: "center", gap: 4, px: 4, radius: 5, hover: "surface", cursor: "pointer",
    help: `${expanded ? "Hide" : "Show"} all ${title}`, onPress: toggle,
  }, [
    kit.icon(expanded ? "caret-down" : "caret-right", { size: kit.size.sm, color: failures > shown.filter(failedStep).length ? "warning" : "muted" }),
    (hidden > 0 || expanded) && kit.meta(expanded ? `${steps.length} steps` : `${hidden} earlier`, { color: "text" }),
  ]);
  if (live) return ui.col({ key: "live", w: "full", px: 8, py: 6, fill: "canvas", layout: true }, [
    (hidden > 0 || expanded) && history,
    expanded ? stepLog(t, steps, state) : shown.map((s, i) => step(t, s, i === 0, i === shown.length - 1)),
  ]);

  const detail = state && steps.find((s) => s.id === state.detail);
  const rail = [history];
  for (const s of shown) {
    const failed = failedStep(s);
    const selected = detail === s;
    const tone = failed || s.state === "cancelled" ? "warning" : "accent";
    if (rail.length > 1 || hidden) rail.push(ui.box({ key: `link:${s.id}`, grow: 1, minW: 0, h: 1, fill: tone, opacity: 0.4 }, []));
    const layout = narrow ? ui.col : ui.row;
    rail.push(layout({
      key: `trace:${t.id}/${s.id}`, gap: narrow ? 3 : 6, align: "center", px: 3, py: 4, radius: 6, minW: 0, shrink: true,
      fill: selected ? "raised" : null, hover: "surface", cursor: "pointer", help: s.target || s.label,
      onPress: () => { openWork[t.id] = selected ? null : { detail: s.id }; },
    }, [
      ui.box({ w: 22, h: 22, radius: 11, center: true, fill: `${tone}-bg` }, [
        kit.icon(failed ? "x" : s.state === "cancelled" ? "stop" : ICONS[s.group] || "wrench", { size: kit.size.sm, color: tone }),
      ]),
      kit.meta(stationLabel(s), { weight: "medium", color: failed ? "warning" : "text", truncate: true, minW: 0, shrink: true }),
    ]));
  }
  if (t.work.duration != null && editorWidth >= kit.size.md * 29) {
    rail.push(ui.box({ key: "bar", w: 1, h: kit.size.md, fill: "input", mx: 5 }, []), kit.meta(seconds(t.work.duration), { key: "duration" }));
  }
  return ui.col({ key: "trace", w: "full", fill: "canvas", enter: "fade", layout: true }, [
    ui.row({ key: "rail", w: "full", px: narrow ? 6 : 14, py: 7, gap: narrow ? 2 : 6, align: "center" }, rail),
    expanded && stepLog(t, steps, state),
    detail && stepBody(t, detail, 12),
  ]);
}

function lineCounts(added, removed, total) {
  const runs = [{ text: `+${added}`, color: "success" }];
  if (total || removed > 0) runs.push({ text: `  −${removed}`, color: "danger" });
  return ui.rich(runs.map((r) => Object.assign({ size: kit.size.xs, mono: true }, r)), { key: "lines" });
}

// The files the turn changed; each opens to its diffs.
function filesChanged(t) {
  const files = (t.work && t.work.files) || [];
  if (!files.length) return null;
  const expanded = !!openFileLists[t.id];
  let added = 0, removed = 0, written = 0, counted = false;
  for (const f of files) {
    if (f.written) written++;
    if (f.added == null) continue;
    counted = true;
    added += f.added;
    removed += f.removed;
  }
  const onlyWrites = !counted && written === files.length;
  const title = `${files.length} file${files.length === 1 ? "" : "s"} ${onlyWrites ? "written" : "modified"}`;
  const diffs = (path) => t.work.steps.filter((s) => s.group === "edit" && s.target === path && s.state === "done")
    .map((s) => chat.step(t.id, s.id)).filter((d) => d && d.diff).map((d) => d.diff.replace(/\n$/, ""));
  return ui.col({ key: "files", w: "full", px: 8, pt: 8, pb: 8, gap: 0 }, [
    ui.row({
      key: `files:${t.id}`, w: "full", minH: kit.CONTROL, px: 6, gap: 8, align: "center", radius: 6, hover: "hover", cursor: "pointer",
      help: expanded ? "Hide changed files" : "Show changed files", onPress: () => { openFileLists[t.id] = !expanded; },
    }, [
      kit.icon(expanded ? "caret-down" : "caret-right", { size: kit.size.xs }),
      kit.meta(written && !onlyWrites ? `${title} · ${written} written` : title, { grow: 1, minW: 0, noWrap: false, wrap: true, color: "text" }),
      counted && lineCounts(added, removed, true),
    ]),
    expanded && files.map((f) => {
      const k = `${t.id}:${f.path}`;
      const open = !!openFiles[k];
      const diff = open ? diffs(f.path).join("\n") : "";
      return ui.col({ key: `file:${f.path}`, w: "full" }, [
        ui.row({
          key: `diff:${k}`, w: "full", h: kit.CONTROL, px: 6, gap: 8, align: "center", radius: 6, hover: "hover", cursor: "pointer",
          help: open ? "Hide the diff" : `Show the diff of ${f.path}`, onPress: () => { openFiles[k] = !open; },
        }, [
          kit.icon(open ? "caret-down" : "caret-right", { key: "toggle", size: kit.size.xs }),
          kit.icon("file-code", { key: "icon", size: kit.size.sm, color: "info" }),
          ui.text(f.path, { key: "path", size: kit.size.xs, mono: true, color: "text", truncate: true, grow: 1, minW: 0 }),
          copyButton(`path:${k}`, "Copy the path", f.path),
          f.added == null
            ? kit.meta("written", { key: "lines", color: "dim", help: "Written whole: no lines counted" })
            : lineCounts(f.added, f.removed),
        ]),
        open && ui.col({ key: "diff", w: "full", pl: 6, pb: 6, enter: "fade" }, [
          diff ? ui.row({ w: "full", align: "center" }, [kit.meta("Diff", { grow: 1 }), copyButton(`diff:${k}`, "Copy diff", diff)]) : kit.meta("No diff reported for this file."),
          diff && ui.markdown("```diff\n" + diff + "\n```", { key: "md" }),
        ]),
      ]);
    }),
  ]);
}

// Pi owns sign-in. Only a rejected refresh token calls for login, not a transient network error.
const openErrors = {};

function errorMessage(key, text, tone) {
  const expired = text.startsWith("OAuth refresh failed for anthropic:") && text.includes("Refresh token expired");
  const color = tone || "danger";
  const size = tone ? kit.size.sm : kit.size.md;
  const details = !!openErrors[key];
  return ui.row({ key, w: "full", minW: 0, gap: 6, align: "start" }, [
    ui.col({ grow: 1, minW: 0, gap: 6, ...(tone && { maxH: 160, scrollY: true }) }, [
      expired && ui.message("Your Anthropic login expired. Run pi auth login anthropic in a terminal on the agent’s machine, then resend your message.", { key: "login", color: "text", size }),
      expired && kit.button(details ? "Hide details" : "Show details", () => { openErrors[key] = !details; }, { key: `details:${key}` }),
      (!expired || details) && ui.message(text, { key: `error-text:${key}`, color, size }),
    ]),
    copyButton(`error:${key}`, "Copy error", text),
  ]);
}

// The answer: Markdown as it streams, errors in their colour.
function answerParts(t) {
  const running = t.state === "running";
  return t.parts.flatMap((p, i) => {
    if (p.kind === "error") {
      return ui.box({ key: `e${i}`, w: "full", fill: "danger-bg", radius: 6, px: 12, py: 8 }, [errorMessage(`${t.id}:${i}`, p.text)]);
    }
    const prefix = `block:${t.id}:${p.id}:`;
    const md = ui.markdown(p.text, {
      key: p.id, agentImages: true, streaming: running && i === t.parts.length - 1,
      onInspect: (e) => chat.inspect(e.id, readingY, "modal"),
      onCopyCode: (e) => copy(prefix + e.block, e.text),
      copiedCode: copied?.startsWith(prefix) ? copied.slice(prefix.length) : null,
    });
    if (!p.pictures?.length) return md;
    return [md, ...p.pictures.map((img) => ui.row({
      key: img.id, w: "full", minH: kit.CONTROL, gap: 6, px: 6, align: "center", radius: 4,
      hover: "hover", cursor: "pointer", help: withKey("Open image · Conversation menu", chat.keys().conversations),
      onPress: () => inspectImage(img.id),
    }, [
      kit.icon("image", { size: kit.size.md, color: "accent" }),
      kit.meta(img.name, { grow: 1, minW: 0, truncate: true, color: "text" }),
      kit.meta("Open", { color: "accent" }),
    ]))];
  });
}

// The answer as Markdown, for its copy button.
function answerText(st, t) {
  const parts = t.parts.filter((p) => p.kind !== "error");
  if (!parts.some((p) => p.text)) return null;
  return t.child ? parts.map((p) => p.text).join("\n\n") : { turn: t.id, history: st.historyRevision };
}

// Use only the turn's recorded identity for history. Changing the composer must not relabel old replies.
function replyStrip(st, t, o) {
  const u = t.usage;
  const now = t.model || u || (o.live && st.model) || {};
  const thinking = t.child ? t.child.thinking : u ? u.thinking : o.live ? st.thinking : null;
  const state = t.state === "sending" ? ["sending", "neutral"] : t.state === "cancelled" ? ["stopped", "warning"] : o.failed ? ["failed", "danger"] : null;
  const small = editorWidth < kit.size.md * 32;
  const meta = ui.row({ key: "identity", gap: 7, minW: 0, shrink: true, align: "center" }, [
    now.provider && kit.meta(now.provider, { key: "provider", truncate: true, shrink: true, minW: 0, help: now.provider }),
    thinking && kit.icon("brain", { key: "effort", size: kit.size.sm }),
    thinking && kit.meta(thinking, { key: "thinking", help: "Thinking level" }),
    state && kit.chip(state[0], state[1], { key: "state" }),
  ]);
  return ui.col({ key: "strip", w: "full", pl: 16, pr: 12, py: 10, gap: 3 }, [
    ui.row({ key: "speaker", w: "full", gap: 8, align: "center", minH: kit.CONTROL }, [
      o.live ? spinner(kit.size.md, "accent") : kit.icon("stack", { key: "mark", size: kit.size.lg, color: "accent", weight: "fill" }),
      kit.body(now.name || "Agent", { key: "name", weight: "semibold", truncate: true, shrink: true, minW: 0, help: u && u.model ? u.model : now.name }),
      !small && meta,
      ui.spacer(),
      o.ms != null && o.ms >= 1000 && (o.live || !t.work || editorWidth < kit.size.md * 29) && kit.meta(seconds(o.ms), { key: "took" }),
      o.answer && copyButton(`a:${t.id}`, "Copy the answer (Markdown)", o.answer),
    ]),
    small && (now.provider || thinking || state) && meta,
  ]);
}

// What the turn used and cost. `spaced` after a filled section (the work trace), which it must not touch.
function usageLine(t, live, spaced) {
  const u = t.usage;
  if (!u) return null;
  const cached = (u.cacheRead || 0) + (u.cacheWrite || 0);
  const help = [`${count(u.input || 0)} input tokens`, u.cacheRead ? `${count(u.cacheRead)} read from the cache` : null,
    u.cacheWrite ? `${count(u.cacheWrite)} written to it` : null, `${count(u.output || 0)} output`].filter(Boolean).join(", ");
  return ui.row({ key: "usage", w: "full", px: 16, pt: spaced ? 10 : 0, pb: 12, gap: 8, align: "center", wrap: true, help }, [
    kit.icon("chart-bar", { size: kit.size.sm }),
    kit.meta([`${tokens(u.input || 0)} in`, `${tokens(u.output || 0)} out`, cached > 0 && `${tokens(cached)} cached`].filter(Boolean).join(" · ")),
    u.cost != null && kit.meta(dollars(u.cost), { key: "cost", color: "text", help: live ? "Turn cost so far" : "Turn cost" }),
    ui.spacer(),
    t.at != null && t.duration != null && kit.meta(clock(t.at + t.duration), { key: "finished" }),
  ]);
}

function replyBox(st, t) {
  const running = t.state === "running";
  const w = t.work;
  const parts = answerParts(t);
  const live = running || t.state === "sending";
  const ms = w && w.duration != null ? w.duration : t.duration != null ? t.duration : live && t.at != null ? Date.now() - t.at : null;
  const failed = t.state === "error" || t.parts.some((p) => p.kind === "error");
  const answer = answerText(st, t);
  const sections = [];
  const children = [];
  const steps = (w?.steps || []).filter((s) => {
    const child = !t.child && s.tool === "delegate" && st.children.get(s.id);
    if (child) children.push(child);
    return !child;
  });
  const trace = steps.length ? workTrace(t, steps) : null;
  if (trace) sections.push(trace);
  for (const a of t.asks || []) sections.push(askLine(a));
  if (parts.length) sections.push(ui.col({ key: "answer", w: "full", px: 16, py: 14, gap: 10, enter: "fade" }, parts));
  if (!running) sections.push(filesChanged(t));
  for (const child of children) sections.push(delegation(t, child));
  const body = sections.filter(Boolean);
  // Inset by the border width: a filled section (the work trace) would paint over the border.
  return ui.col({ key: `r:${st.id}:${t.id}`, w: "full", px: 1, py: 1, fill: "card", border: "border", borderWidth: 1, radius: 12, clip: 12, layout: true, enter: "fade slide-up" }, [
    replyStrip(st, t, { live, ms, failed, answer }),
    // A hairline between each part of the box.
    ...body.flatMap((b, i) => [ui.box({ key: `rule-${i}`, w: "full", h: 1, fill: "border" }, []), b]),
    usageLine(t, live, children.length > 0 || (trace != null && body[body.length - 1] === trace)),
  ]);
}
// A compaction where it happened in the conversation: a quiet divider saying it runs, what it
// saved (it opens to the summary), or why it failed.
function compactionLine(c) {
  if (c.state === "failed") {
    return ui.col({ key: `compaction-${c.id}`, w: "full", gap: 4 }, [
      kit.meta("Compaction failed", { color: "danger", weight: "semibold" }),
      c.error && errorMessage(`compaction:${c.id}`, c.error, "danger"),
    ]);
  }
  const open = !!openCompactions[c.id];
  const auto = c.reason === "threshold" || c.reason === "overflow" ? " (automatic)" : "";
  const branch = c.kind === "branch";
  const said = branch ? [{ text: "Summary of the branch you left", color: "muted" }]
    : c.state === "running" ? [{ text: `Compacting the conversation${auto}…`, color: "muted" }]
    : c.state === "done" ? [{ text: `Compacted${auto}`, color: "muted" }, c.tokensBefore != null && { text: ` · ${tokens(c.tokensBefore)}${c.tokensAfter != null ? ` → ${tokens(c.tokensAfter)}` : ""} tokens`, color: "dim" }]
    : [{ text: "Compaction stopped", color: "warning" }];
  const icon = c.state === "running" ? spinner(kit.size.sm, "accent")
    : kit.icon(branch ? "git-branch" : "arrows-in-simple", { key: "icon", size: kit.size.sm, color: "dim" });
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
const COLUMN = kit.size.md * 66;

// Whether the transcript shows its end (it follows the answer then); else "Jump to latest" shows.
let atBottom = true;
let readingY = null;
function inspectImage(id) { chat.inspect(id, readingY); }
let latest = 0;
let transcriptId;

const scrollerKey = (st) => `transcript:${st.id}`;

function jumpToLatest(st) {
  focusTurn = null;
  latest++;
  app.scrollToBottom(scrollerKey(st));
}

// Alt+Up and Alt+Down: Leo's messages, one after the other; past the last one, the end.
function goToMessage(st, by) {
  const ids = st.turns.filter((t) => !t.notification).map((t) => t.id);
  if (!ids.length) return;
  const at = focusTurn == null ? ids.length : ids.indexOf(focusTurn);
  const next = Math.max(0, Math.min(ids.length, (at < 0 ? ids.length : at) + by));
  if (next === ids.length) return jumpToLatest(st);
  latest = 0; // This message jump supersedes even an unfinished glide to Latest.
  focusTurn = ids[next];
  app.scrollCenter(`turns:${st.id}/${focusTurn}/u:${st.id}:${focusTurn}`);
}

function transcript(st) {
  if (st.transcript !== transcriptId) {
    transcriptId = st.transcript;
    readingY = null;
    atBottom = true;
    focusTurn = null;
  }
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
  const K = chat.keys();
  const last = st.turns.at(-1);
  const rows = st.turns.map((turn) => ({ id: turn.id, turn }));
  for (const c of compactions.slice().reverse()) {
    rows.splice(Math.min(c.turns || 0, st.turns.length), 0, { id: `compaction-${c.id}`, compaction: c });
  }
  return ui.box({ key: "transcript-frame", w: "full", grow: 1, minH: 0 }, [
    // The host tracks mounted rows and restores the reading position before paint.
    ui.transcript({
      history: st.transcript, revision: st.historyRevision, latest, ids: rows.map((r) => r.id),
      replay: last?.id.startsWith("past-") ? last.id : null, working: last?.state === "running",
    }, [
      ui.col({
        key: scrollerKey(st), w: "full", h: "full", align: "center", scrollY: true, stickBottom: true,
        onScroll: (e) => {
          readingY = e.maxY - e.y < 1 ? null : e.y;
          atBottom = e.maxY - e.y < 48;
          if (atBottom) focusTurn = null;
        },
      }, []),
      ui.virtualList({
        key: `turns:${st.id}`, scrollY: false, w: "full", maxW: COLUMN, px: kit.PAD, py: 16, gap: 20,
        count: rows.length, estimatedRowHeight: 400, rowKey: (i) => rows[i].id,
        renderRow: (i) => {
          const { turn: t, compaction } = rows[i];
          const row = compaction ? compactionLine(compaction) : ui.col({ key: t.id, w: "full", gap: 14, layout: true }, [
            t.notification ? completionLine(t) : userBox(st, t),
            (!t.notification || t.state === "running" || t.parts.length || t.work) && replyBox(st, t),
          ]);
          return ui.transcript({ row: i }, [row]);
        },
      }),
    ]),
    !atBottom && ui.row({ key: "jump", pin: { bottom: 12, left: 0, right: 0 }, w: "full", justify: "center" }, [
      ui.row({
        key: "pill", h: kit.CONTROL, px: 12, gap: 6, radius: kit.CONTROL / 2, align: "center", fill: "raised", border: "input", borderWidth: 1,
        hover: "input", cursor: "pointer", enter: "fade slide-up", exit: "fade", help: withKey("Jump to the latest", K.latest), onPress: () => jumpToLatest(st),
      }, [
        kit.icon("arrow-down", { size: kit.size.sm, color: "text" }),
        kit.meta(st.working ? "Latest · the agent works" : "Latest", { color: "text", weight: "medium" }),
        st.working && ui.box({ key: "dot", w: 6, h: 6, radius: 3, fill: "accent", loop: "blink:1.2:0.3" }, []),
      ]),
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
      p.images.length > 0 && kit.meta(`${p.images.length} image${p.images.length === 1 ? "" : "s"}`, { key: "images" }),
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
      r.pin && kit.iconButton("push-pin", r.pin, { key: `pin:${r.key}`, active: r.pinned,
        help: `${r.pinned ? "Clear" : "Set as"} default model for new panes (Alt+Enter)` }),
      kit.iconButton("star", r.toggle, { key: `star:${r.key}`, active: r.starred,
        help: `${r.starred ? "Remove from" : "Add to"} model cycle (Shift+Enter)` }),
    ]);
  }));
}

// File paths get the whole row. Commands, skills and prompt templates include a description.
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
        ui.text(it.label, { size: kit.size.sm, mono: true, color: "text", truncate: true, help: it.label,
          ...(it.mention ? { grow: 1, minW: 0 } : { maxW: kit.size.md * 15 }) }),
        !it.mention && ui.text(it.description || "", { size: kit.size.sm, color: "muted", truncate: true, grow: 1, minW: 0 }),
        !it.mention && it.source && kit.chip(it.source, "neutral", { key: "source" }),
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
    const cycle = picker.hasStars ? "starred models" : "all models";
    const label = MODEL_PREF_KEYS.includes(K.cycleModel.keys[0]) ? null : K.cycleModel.label;
    return `Enter picks · Shift+Enter stars · Alt+Enter pins default · Esc closes${label ? `\n${label} cycles ${cycle}` : ""}`;
  }
  return "Enter picks · Esc closes";
}

function resizeEditor(e) {
  if (e.cancelled) return;
  if (e.phase === "down") {
    dragStart = viewportHeight;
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
  const model = !ask && picker?.kind === "model" ? picker : null;
  const modelRegion = (child) => model ? ui.pickerRegion({}, [child]) : child;
  const popup = ask ? askCard(ask) : picker ? pickerView(st) : items.length > 0 && commandMenu(items);
  const browsing = viewing || choosing;
  const shortcuts = st.subagents.length ? K.subagents.keys : [];
  const keys = browsing ? MENU_KEYS : ask ? askKeys(ask) : composerKeys(st, items, K);
  const height = resizable && editorHeight ? { h: editorHeight + 8 } : { maxH: 240 };
  // Keyed, so the field keeps its place (and the focus) as the lines above it come and go.
  const body = ui.col({ key: "composer", w: "full", h: model?.heldHeight, maxW: COLUMN, minH: 0, shrink: true, px: kit.PAD, pt: 8, pb: 12, gap: 6 }, [
    setupCard(st),
    agentState(st),
    st.moving && ui.row({ key: "moving", w: "full", gap: 6, align: "center" }, [
      spinner(kit.size.sm, "accent"),
      kit.meta(st.moving.summarizing ? "Summarizing the branch you leave, then going back…" : "Going back…"),
    ]),
    st.reload === "running" && ui.row({ key: "reload", w: "full", gap: 6, align: "center" }, [
      spinner(kit.size.sm, "accent"),
      kit.meta("Reloading extensions, skills and prompt templates…"),
    ]),
    st.reload === "done" && !notice && ui.row({ key: "reload", w: "full", gap: 6, align: "center" }, [
      kit.icon("check-circle", { size: kit.size.sm, color: "success" }),
      kit.meta("Reloaded extensions, skills and prompt templates"),
    ]),
    notice && errorMessage("notice", notice, "warning"),
    !viewing && copyFailure(),
    pendingList(st),
    modelRegion(popup),
    // While the picker is open, the field filters it (the draft waits).
    ui.col({ key: "field", w: "full", minH: 0, shrink: true, fill: "card", border: "input", borderWidth: 1, radius: 12 }, [
      resizable && ui.box({
        key: "resize-editor", w: "full", h: 12, center: true, cursor: "row-resize", onDrag: resizeEditor,
        help: "Drag to resize · Click to fit the draft",
      }, [ui.box({ w: 36, h: 3, radius: 2, fill: "input" }, [])]),
      resizable && st.images.length > 0 && ui.col({ key: "attachments", w: "full", px: 12, pb: 6, maxH: 192, scrollY: true }, [pictures(st.images, true)]),
      modelRegion(ui.box({ key: "editor", w: "full", px: 12, pt: resizable ? 0 : 10, pb: 8, minH: kit.CONTROL, shrink: true, ...height }, [
        ui.input({
          key: `composer:${st.id}`,
          acceptImages: resizable && !browsing,
          onHeight: (e) => { viewportHeight = e.height; editorWidth = e.width; },
          value: ask ? asking.replies[asking.at].words : picker ? picker.filter : draft,
          caret: resizable ? insertCaret : undefined,
          onSelection: resizable && mention ? (e) => {
            if (mention && e.caret !== mention.end) {
              mention = null;
              chat.complete("");
            }
          } : undefined,
          label: ask ? "Your answer to the agent's question" : picker ? LABELS[picker.kind] : "Message to the agent",
          placeholder: ask ? askPlaceholder(ask) : picker ? LABELS[picker.kind] : st.working ? "Steer or queue a follow-up" : "Ask the agent",
          keys: [...keys, ...shortcuts],
          onKey: (e) => {
            // While picking a model these shortcuts take precedence over rebound chat keys.
            if (model && !browsing && MODEL_PREF_KEYS.includes(e.chord)) {
              const rows = pickerRows(st);
              if (!rows.length) return;
              const row = rows[pickedAt(rows)];
              return e.chord === "alt+enter" ? row.pin?.() : row.toggle();
            }
            if (browsing || shortcuts.includes(e.chord)) return childKey(e, st, K);
            return ask ? onAskKey(e, ask) : onKey(e, st, items, K);
          },
          onChange: (e) => {
            if (browsing) return;
            // A question without words of Leo's own keeps the field empty.
            if (ask) {
              if (ask.questions[asking.at].freeform) asking.replies[asking.at].words = e.value;
            } else if (picker) {
              picker.filter = e.value;
              movePicker(st, 0);
            } else setDraft(e.value, e.caret);
          },
          newlineOnEnter: !ask && !picker && !enterSends,
        }),
      ])),
      !ask && (picker || items.length
        ? kit.meta(pickerHint(K), { px: 12, pb: 8, w: "full", noWrap: false, wrap: true })
        : composerTools(st, K)),
    ]),
    !ask && !picker && statusLine(st),
  ]);
  insertCaret = undefined; // Only the file pick is an undoable replacement, not restoring a draft after a picker.
  return model ? ui.pickerRegion({ onOutside: (e) => {
    if (picker !== model) return;
    if (e.cancelled || e.heldHeight != null) model.heldHeight = e.heldHeight;
    else picker = null;
  } }, [body]) : body;
}

// Keep the completed prefix in this VM. The active turn and pending prompt always come fresh.
let finished = [];
let turnsRevision;
module.exports = {
  render() {
    const st = chat.state(turnsRevision, finished.length);
    if (st.turnsStart) st.turns = finished.concat(st.turns);
    finished = st.turns.slice(0, st.finished || 0);
    turnsRevision = st.turnsRevision;
    // Resumed histories reuse turn IDs, even for different conversations.
    if (fileHistory !== st.historyRevision) {
      fileHistory = st.historyRevision;
      openFileLists = {};
      openFiles = {};
    }
    st.subagents ||= [];
    if (!st.connected) {
      for (const t of st.subagents.filter(activeChild)) {
        t.status = st.ended ? "interrupted" : "disconnected";
        t.activity = null;
      }
    }
    st.children = new Map(st.subagents.map((t, i) => [t.id, { ...t, number: i + 1 }]));
    if ((viewing && !st.children.has(viewing)) || choosing?.ids.some((id) => !st.children.has(id))) viewChild(null);
    if (draft === null) draft = st.draft || "";
    if (st.working && !ticking) {
      ticking = true;
      setTimeout(tick, 1000);
    }
    const pane = ui.col({ w: "full", h: "full", align: "center", fill: "canvas" }, [header(st), transcript(st), composer(st), viewing && childChat(st, st.children.get(viewing))]);
    return picker?.kind === "model" && !st.ask ? ui.pickerRegion({ pane: true }, [pane]) : pane;
  },
  saveHotState() {
    return { draft, lastSent, editorHeight, viewing, choosing, openWork, openSteps, openCompactions, openReports, fileHistory, openFileLists, openFiles, atBottom, transcriptId, latest };
  },
  loadHotState(s) {
    if (!s) return;
    if (typeof s.draft === "string") draft = s.draft;
    if (typeof s.lastSent === "string") lastSent = s.lastSent;
    if (typeof s.editorHeight === "number") editorHeight = s.editorHeight;
    viewing = s.viewing || null;
    choosing = s.choosing || null;
    if (s.openWork) openWork = s.openWork;
    if (s.openSteps) openSteps = s.openSteps;
    if (s.openCompactions) openCompactions = s.openCompactions;
    if (s.openReports) openReports = s.openReports;
    fileHistory = s.fileHistory;
    if (s.openFileLists) openFileLists = s.openFileLists;
    if (s.openFiles) openFiles = s.openFiles;
    if (typeof s.atBottom === "boolean") atBottom = s.atBottom;
    transcriptId = s.transcriptId;
    latest = s.latest || 0;
  },
};
