# Viewing Pi subagents

Click the running count under the chat header or press **Alt+S** (`chat.subagents`). With several children, use ↑/↓ and Enter. **Esc** or **Back to parent** returns to the draft. Each task has its own row below the parent’s reply, separate from the tool timeline. It shows the outcome and finish time when known. Click it to open that run, even after it finishes. The child uses the regular reply and timeline views, including the expandable step log. With no children running, Alt+S opens the earlier runs.

A background completion starts a new turn in the parent chat, including when the parent was idle. **Show report** reveals the child’s report above the parent’s response. This notification isn’t a user prompt: it doesn’t consume a queued message or appear in recall or fork choices.

The child chat is a read-only view. Pi’s delegate extension cannot address input to an exact live run. Neither `/tasks` (which switches sessions) nor `delegate(task_id)` (which continues a finished task) is steering. The viewer does not send either command.

## Agent machine

The host loads `agent-host/src/bridge.js` into Pi RPC. The optional delegate extension publishes `delegate:tasks` on Pi’s event bus, independently of parent turns. Each row’s `id` is the originating tool call, not the reusable child `taskId`. The bridge pairs the snapshot with the current parent session ID. The host sends a `drovx/subagent` action per changed run; a fresh chat snapshot contains the accumulated runs under `_meta["drovx/subagents"]`. Older clients ignore these actions. There is no client file request or separate SSH connection.

Install the delegate extension on the machine running Pi. For effort, `publishTasks` must include `thinking: progress.thinking ?? null` alongside `model` (dotfiles `81e1c1a`). Older snapshots work without effort. No extension or no bridge means no live indicator.

On each progress report the host reads newly saved messages from the child’s JSONL file. It checks the session directory, child ID, parent session file and `pi-delegate` marker. Chat shows text and tool steps as Pi saves them, not partial tokens, private reasoning or raw tool results. The last status and messages stay in the parent chat after a child ends. When loading saved parent history, the host uses structured delegate tool results and `delegate-completion` messages, not formatted output, to recover runs. A saved start without a completion is not evidence that a child is still running.

Without a verifiable file (including ephemeral sessions), only status and current tool are available. Streaming unsaved text would require the extension to publish child message events keyed by the parent and tool call ID.

## Smoke test

With `pi` on PATH and `~/.pi/agent/extensions/delegate/index.ts` installed:

```sh
cargo test -p drovx-agent-host --test host real_pi_subagents -- --ignored
```

This starts real Pi RPC with a temporary agent directory and Pi’s offline faux provider. It runs two background calls and one foreground call with the same title, checks their file reads, checks the parent’s reply after the slow child finishes, and reconnects to verify the three saved transcripts.
