# drovx

A desktop window whose UI the user's agents write, and a client of Rex terminal servers. This glossary names what Leo and the code talk about.

## Language

### Rex

**Workspace**:
A Rex session as drovx shows it: a named group of tabs on one Rex server.
_Avoid_: Session (it means a conversation too)

**Tab**:
A Rex window inside a workspace, holding a layout of panes.

**Pane**:
One block shown in a tab's layout: a terminal, or an agent pane.
_Avoid_: Block (Rex's word, fine in code talking to Rex)

### Agents

**Agent**:
A coding agent program, such as Pi or Claude Code. Not tied to Pi.
_Avoid_: Pi (when any agent is meant), assistant

**Agent pane**:
A pane whose block runs an agent host; drovx shows it as a chat, other Rex clients as a status log.

**Agent host**:
drovx's process in an agent pane that runs one agent headless and serves its conversation to drovx.
_Avoid_: Daemon, server, launcher

**Conversation**:
An agent's saved, resumable history: what Pi and Claude Code call a session.
_Avoid_: Session (Rex's word for a workspace), thread, chat

**Step**:
One piece of an agent's work in a turn: a thinking block, a tool call, or text it wrote before a later step.
_Avoid_: Action (AHP's word for a state change), tool use

**Timeline**:
The agent's steps in a turn as the chat shows them in the reply while the agent works: one node per step, what it did to what, the step running now with its last lines of output.
_Avoid_: Activity, trace, log

**Work line**:
The one line a finished turn's timeline folds into, at the top of the reply: the steps counted by kind, the lines edited, failures and the time taken; it opens to the steps.
_Avoid_: Activity, trace

**Steering message**:
A message Leo sends while the agent works, delivered after its current step; it then starts the next turn.
_Avoid_: Interrupt

**Follow-up**:
A message Leo queues while the agent works, delivered when it finishes; it then starts its own turn. Steering messages and follow-ups are **pending** until the agent takes them.
_Avoid_: Queued prompt (AHP calls it a queued message, fine in code)

**Fork**:
A new conversation made from an earlier one up to one of Leo's messages, which comes back to the composer to edit and send again; the earlier conversation stays as it was.
_Avoid_: Branch (Pi's tree of one conversation), clone

**Tree jump**:
Going back to one of Leo's messages on any branch of a conversation, in the same conversation (Pi's /tree): the message comes back to the composer, and the branch left stays, summarized if Leo asks.
_Avoid_: Rewind, undo, fork (a fork makes a new conversation)

**Compaction**:
The agent summarizing a conversation's older turns to free its context, asked for or on its own when the context fills up; the chat shows where it happened and the tokens it saved.
_Avoid_: Summary (the text it makes), truncation

**Draft**:
What Leo has typed in the chat's composer and not sent; kept per agent pane across drovx restarts.

**Agent status**:
What an agent is doing, as its pane reports it to Rex: **Idle**, **Working**, **Needs you** (waiting on a question, permission or login), **Done** (finished a turn you have not seen yet), or **Error**.
_Avoid_: Busy (say Working), blocked (Rex's word for Needs you, fine in code)

**Handoff**:
Moving a conversation between its agent host and the agent's own TUI; only one of them works on it at a time.

**Chat**:
drovx's view of an agent pane: the conversation as messages, with the agent's work inspectable, and a box to write to it.
_Avoid_: Chat pane, transcript (the transcript is what the chat shows)

### UI

**Shard**:
A panel of the window written in JavaScript and hot-reloaded in place, usually by an agent.
_Avoid_: Mod, plugin, widget

**Built-in shard**:
A shard that ships with drovx (settings, workspace list, tab bar, the chat) and may use the app's own modules.

**Shard tab**:
A full-size view of a shard in drovx, distinct from a workspace's Rex tabs.

**Pinned shard**:
A user shard kept in the right sidebar instead of a shard tab. The sidebar is shared across workspaces and shows one pinned shard at a time.

**Leader**:
The key that starts a key sequence, as tmux's prefix: the leader, then one key, does a window action (Leader X closes the pane). Most window actions are on it.
_Avoid_: Prefix (tmux's and Herdr's word)

**Kit**:
The shared components every shard builds from, so panels by different agents look like one app.
