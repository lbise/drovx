---
status: superseded by ADR-0004
---

# Pi runs in its TUI in a Rex terminal; an extension feeds the app

Agents run as their normal TUI in a Rex terminal block, not behind ACP or an agent host of our own. Rex keeps them alive across disconnects and restarts, and every Rex client (and plain SSH) can still use the agent the old way. The app gets the structured view from a Pi extension running inside that same TUI process, which publishes Pi's live state and takes commands, while the conversation itself is Pi's session file. The starting point is the existing herdr-chat extension and its file protocol (`leo_dotfiles: docs/herdr-chat.md`), keyed by `REX_BLOCK` instead of herdr-core's `HC_TERMINAL_ID`.

Only Pi is supported at first.

## Considered options

- **ACP with an agent host per machine** (the research doc's first recommendation): any agent through one protocol, but a second process to keep alive, a second session store, and agents the user can no longer open in a terminal. ACP also carries less than Pi's own surface (session tree, fork, extension dialogs).
- **TUI only, no side channel:** no integration work, but the app would only see VT bytes: no rich transcript, no shards over the conversation.

## Consequences

- Other agents need their own side channel (hooks or session-file readers) before the app shows them as chat; until then they are plain terminals.
- Persistence comes from Rex and Pi, not from us: Pi reports its resume command (OSC 7577) and status (OSC 7501) itself, and Rex resumes `pi --session <uuid>` after a server restart in the same block, so the app finds it at the same state folder. Verified in `prototypes/pi-stream/`.
- The TUI and the app work on the same session at the same time; the extension must keep both in step (draft, questions answered in either place).
