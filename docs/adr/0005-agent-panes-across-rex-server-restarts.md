---
status: accepted
---

# Agent panes come back after a Rex server restart through Rex's own resume, else say the agent ended

A Rex server restart ends every block's program, the agent host and its agent with it, then restores the sessions, blocks (same IDs) and screens. Rex brings a program back only when the program reported a resume command (OSC 7577) and a trust rule in the user's `init.lua` names it. The agent host does what Pi's TUI does: once its conversation is saved (after the first turn, and on resume), it reports `<host> --session <conversation-id>` with the pane's folder, signed with the token Rex gave it (`OSC7577_TOKEN`, kept from the agent). Rex runs it in the same block, so the new host serves the same socket; it starts the agent on that conversation (`pi --mode rpc --session <id>`) and loads the conversation's turns into the chat. drovx reconnects as after any drop; the new host is another run (`_meta["drovx/instance"]`), so drovx gets a fresh snapshot instead of a replay.

Without a trust rule, the block comes back as a shell and the host's socket stays behind with nobody listening. drovx reads that as **the agent ended** and says so in the pane, with Start again (a new agent pane takes its place, on the conversation it was on); the socket is removed once the pane is gone. drovx never writes the user's Rex configuration on its own: once it has installed the host (#11), the chat offers the line, shown as it is, with what it does, and adds it to the `init.lua` Rex names (`rex config check`) only on yes, then has Rex read it again (`rex config reload`); a no is remembered for that install path. One line does it, with the host's absolute path (Rex resolves a bare program name on its own `PATH`, and `~` is not expanded in a rule's command):

```lua
rex.set("resume.trust.drovx_agent", { command = { "/home/you/.local/share/drovx/drovx-agent-host", "--session", rex.match.uuid } })
```

Checked with a private Rex server (Rex 1.0.2-preview.1): with the rule the record is trusted and the restarted server ran the host in the same block within a few seconds; without it the record is `no_rule`.

## Considered options

- **drovx adds the trust rule itself**: agent panes would come back for everyone, but drovx would edit a file it does not own, and the rule runs a command at every Rex start. Settled with #11: drovx offers it as a reviewed one-time setup, as rex-rune does for its skill.
- **drovx restarts the agent itself** after Rex comes back (it knows the block and could run the host in it): a second resume mechanism beside Rex's, which Rex's own clients would not know, and it needs drovx running.
- **Resume Pi directly** (Rex trusts `pi --session <uuid>` by default): Pi would come back as its TUI, not behind the host, and the pane would stop being an agent pane.

## Consequences

- A conversation is resumable only once Pi has saved it (its first message); before that a restart ends the agent with nothing lost.
- A conversation that is gone (deleted, or saved elsewhere) brings the host back with the agent failed, saying why (Pi's own words); the pane shows it.
- A pane's dead socket is its record that it was an agent pane: hosts never remove another pane's socket, and drovx removes a dead one only when every workspace's layout is known and no block has its name.
