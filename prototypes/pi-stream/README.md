# pi-stream: Pi in a Rex block, seen from outside

Throwaway prototype for [ADR 0001](../../docs/adr/0001-pi-in-its-tui-with-an-extension-side-channel.md). Pi runs in its TUI in a Rex block; the herdr-chat extension (`leo_dotfiles: dot/.pi/agent/extensions/herdr-chat`, protocol in `docs/herdr-chat.md`) publishes its state to `~/.local/state/herdr-chat/block-<uuid>/`. This prototype reads that state over one long-lived connection, as the app will.

- `reader.mjs` runs on Pi's machine: it watches the state folder, prints state changes and new session entries as JSON lines, and turns JSON lines on stdin into inbox commands. No dependencies; Node is there because Pi needs it.
- `client.mjs` is a terminal client: `node client.mjs [--ssh host] <block-id>`. Over SSH it sends the reader inline (`node -e`, base64), so nothing is installed on the host.

```sh
rex new probe && rex send --block <block-id> --submit pi   # block id: rex block ls
node prototypes/pi-stream/client.mjs <block-id>
```

## Results (2026-12-07, Rex 1.0.2-preview.1, Pi 1.8.0, WSL)

| Check | Result |
| --- | --- |
| Extension activates in a Rex block (`REX_BLOCK`) | Yes |
| App to TUI: a draft shows in Pi's input box; TUI typing shows in `state.draft` | Yes, within a second |
| Prompt from the client, tool step, streamed reply, session entries | Yes; reply text streams as Pi writes it |
| A client that connects later replays the whole session | Yes (reads the session file from offset 0) |
| `restart` command: Pi quits and `rex send` types it back into the block's shell | Yes |
| Reader exits quietly when its output goes away (SSH dropped) | Yes |
| SSH mode | Command line checked through `sh -c`; not over a real SSH connection (no sshd in WSL) |
| Pi survives a Rex server restart | **Yes.** Rex restores the session, block and screen, then runs `pi --session <uuid>` in the block's shell (built-in `pi` resume rule) within about 2 s. Same block, same state folder: the client sees the new pid on the same session |
| Rex shows Pi's status (working, blocked, done) | Yes: Pi reports OSC 7501 itself (`rex block call --block <id> program_status`) |

## Open

- **Resume needs nothing from us:** Pi 1.8 reports OSC 7577 and OSC 7501 itself, and Rex trusts `pi --session <uuid>` by default. A Pi started with flags (`-t`, `--no-extensions`, …) needs its own `resume.trust.pi_*` rule in Rex's `init.lua` (Pi's `docs/terminal-setup.md`, "Program resume"), else it comes back as a plain shell. A new session is resumable only once it has its first message.
- **`node` on the SSH PATH:** a non-interactive SSH shell may not see Pi's Node (here `~/.local/share/pi-node/current/bin`). Find it from `command -v pi` or ask the user once.
- **Finding Pi blocks:** the app needs to know which blocks run Pi. Candidates: state folders whose `pid` is alive, matched to `rex block ls`; or a block label set by the extension.
