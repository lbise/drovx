---
status: accepted
supersedes: ADR-0001
---

# Agents run headless behind an AHP agent host in their pane

drovx's chat is a view of an agent pane, and must give full control of the agent (prompt, steer, abort, model and thinking level, new, resume, fork, tree) for more than one kind of agent (Pi first, Claude Code later). So an agent no longer runs as its TUI with a side channel (ADR 0001). The pane's Rex block runs a drovx **agent host**: a Rust program that runs the agent as its child through the agent's own headless interface (`pi --mode rpc` for Pi) and serves Microsoft's Agent Host Protocol (AHP) on a Unix socket. drovx is an AHP client, reaching the socket through the SSH connection it uses for Rex. Rex keeps the host alive while drovx is away; AHP's reconnect replays what drovx missed.

The host is a static x86_64 Linux binary (musl) from this repository that drovx copies to the machine when its version differs: work machines block npm, so nothing may need installing beyond the agent itself. It shares the `ahp` crate with drovx, so both sides run the same state rules, and other agents plug in as adapters (ACP agents, Claude Code's stream-json). There is no daemon per machine: one host per agent pane, and closing the pane ends the agent.

## Considered options

- **ADR 0001, TUI plus an extension side channel**: keeps the TUI live, but needs a custom side channel per agent, reaches only what Pi's extension API exposes (session control through command-handler workarounds), and Claude Code would be typed into its PTY.
- **ACP to the agents**: one client per agent and no replay, so a host was needed anyway; pi-acp lacks fork, resume, tree and extension dialogs.
- **Our own protocol**: fits the chat exactly, but we would design replay and multi-client sync ourselves and get no other clients.
- **One host per machine** (ahpd, VS Code's Agent Host): agents would no longer match panes.
- **A JavaScript host embedding Pi's SDK**, run with Pi's own Node: one process instead of two and all of Pi (in-place tree jumps), but a second AHP implementation, coupling to Pi's internal API, and a poor base for other agents. pi-agent-host-protocol cannot be reused as is: it needs Node 24 and native npm modules.
- **`ssh host pi --mode rpc` from drovx, or RPC through the block's terminal**: the first dies with the connection; the second is VT bytes with echo, and Rex reconnects with a screen snapshot, not the missed bytes.

## Consequences

- Handoff, not sharing: the TUI is no longer live beside the chat. "Open in terminal" ends the hosted run and resumes the conversation in the agent's TUI; one writer per conversation at a time (Pi's session file has no locking).
- Other Rex clients see the agent pane as a terminal showing a short status log, with Rex program status (working, blocked, done).
- drovx starts agents itself (New agent), contrary to "nothing is started for him" in PRODUCT.md.
- AHP has no compaction and no Pi extension dialogs or tree navigation as such: the host maps what it can (dialogs to input requests) and carries the rest as drovx extensions to AHP.
- Pi's RPC mode has no in-place tree jump and no conversation listing: the host lists Pi's session folder itself, and a tree jump would need a small bridge extension passed with `pi -e`.
- Claude Code is out of v1; the chat's model stays agent-neutral, checked against claude-agent-acp's features. Its route (Agent SDK in the host) waits on Anthropic's terms for subscription login.
- Research: `docs/research/agent-protocols.md`.
