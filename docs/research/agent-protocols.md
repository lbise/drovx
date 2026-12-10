# Agent protocols for drovx's chat view

> **Status (2026-12-10):** research record, facts only, no decisions. Every source below was fetched today. GitHub links are pinned to the commit read today. Doc sites cannot be pinned; they are marked "(doc, 2026-12-10)". Anything not checked is marked **unverified**. This replaces the agent part of [rex-agent-workspace-app.md](rex-agent-workspace-app.md#agents-sdk-embedding-versus-a-protocol) (2026-11-30). See [What changed since 2026-11-30](#what-changed-since-2026-11-30) for the corrections.

Pinned commits used below:

| Repo | Commit |
| --- | --- |
| microsoft/agent-host-protocol | `481cfdd` ([tree](https://github.com/microsoft/agent-host-protocol/tree/481cfddce066f70e9e7f204798ad0ca0cc1572ec)) |
| agentclientprotocol/agent-client-protocol | `e77d2c9` ([tree](https://github.com/agentclientprotocol/agent-client-protocol/tree/e77d2c924254338fc80940396a8151d361fba1c1)) |
| svkozak/pi-acp | `0f7cafc` (v0.0.36) |
| agentclientprotocol/claude-agent-acp | `3c7a142` (v0.116.0, Agent SDK 0.3.337) |
| earendil-works/pi | `fc0d458` (docs identical to the installed 1.9.0) |
| anthropics/claude-agent-sdk-python | `8411d8e` |
| microsoft/vscode | `491971f` |

## 1. "Agent Host Protocol" (AHP)

**It exists.** It is Microsoft's protocol, made for VS Code's Agents window and published separately. MIT licence, 510 stars, repo created 2026-03-12.

| Question | Finding |
| --- | --- |
| Publisher, spec | Microsoft. Repo [microsoft/agent-host-protocol](https://github.com/microsoft/agent-host-protocol/tree/481cfddce066f70e9e7f204798ad0ca0cc1572ec), spec site [microsoft.github.io/agent-host-protocol](https://microsoft.github.io/agent-host-protocol/) (doc, 2026-12-10). |
| What it is | "A synchronized, multi-client state protocol for AI agent sessions." A *host* process owns sessions. Many clients subscribe to URI channels (`ahp-root://`, `ahp-session:/…`, `ahp-chat:/…`, `ahp-terminal:/…`). Each gets a snapshot, then ordered action envelopes that run through pure reducers on both sides. Clients apply their own actions optimistically and reconcile when the server echoes them ([README](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/README.md#L9-L11), [what-is-ahp.md](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/docs/guide/what-is-ahp.md)). |
| Reconnect and replay | Built in. `reconnect` with `lastSeenServerSeq` returns the missed actions, or fresh snapshots when the gap is larger than the replay buffer ([lifecycle.md L100-L165](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/docs/specification/lifecycle.md#L100-L165)). |
| Status | Spec 1.0.0 (2026-10-02) and 1.1.0 (2026-11-12); 1.2.0 unreleased ([CHANGELOG L30, L142](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/CHANGELOG.md#L30)). Each channel has its own stability level. Root, Session, Chat, Terminal, Telemetry and Resource-watch are **Stable**. MCP and Changeset are release candidates. Canvas, TCP, Search and Automations are experimental ([versioning.md L35-L55](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/docs/specification/versioning.md#L35-L55)). Client libraries: Rust (`ahp`, `ahp-types`, `ahp-ws` on crates.io), TS, Go, Kotlin, Swift, .NET. |
| Transport | Not prescribed. Any reliable, ordered, two-way stream works. WebSocket text frames are the usual choice and what VS Code uses ([transport.md L1-L27](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/docs/specification/transport.md#L1-L27)). VS Code uses a message port locally and WebSocket for remote hosts ([VS Code Agent Host doc](https://code.visualstudio.com/docs/agents/concepts/agent-host), doc, 2026-12-10). |
| What it covers | Session list and creation. Chats per session, with forks (`ChatOriginKind.Fork` at a turn) and side chats. Turns, streamed markdown (`chat/delta`), reasoning (`chat/reasoning`), and tool-call lifecycle with confirmation (`chat/toolCallConfirmed`, first answer wins). Tool results can be text, resource, `fileEdit`, `terminal` or `subagent` content. Input requests (elicitation, questions). Steering and queued messages (`chat/pendingMessageSet` with `kind: steering`). Per-message model selection (`ModelSelection { id, config }`), session and chat config, customizations (skills and commands), `/` completions, terminals, file resources, usage. Sources: [types/channels-chat/state.ts L368, L1167, L1785](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/types/channels-chat/state.ts#L1785-L1792), [chat-channel.md L483-L515](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/docs/specification/chat-channel.md#L483-L515), [root state L292](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/types/channels-root/state.ts#L292-L301). It has **no compaction concept**: there is no compaction action or state type, only generic system notifications. |
| Relation to ACP | Complementary, in its own words: "AHP is a coordination layer. ACP is a communication layer." "AHP is a mutex over ACP." The host speaks AHP up to N clients and ACP (or an agent's own API) down to the agent ([ahp-and-acp.md L7, L60](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/docs/guide/ahp-and-acp.md#L7)). |
| Servers (hosts) | **VS Code Agent Host**, the reference. It runs the Copilot, Claude and Codex harnesses: `claude/` uses the Claude Agent SDK (`claudeAgentSdkService.ts`) and `codex/` uses Codex app-server (`codexAppServerClient.ts`). It reaches remote hosts over SSH, tunnels and WSL ([src/vs/platform/agentHost/node](https://github.com/microsoft/vscode/tree/491971fe8a1149d64ab4602fb20bc19e746e077f/src/vs/platform/agentHost/node)). `code agent host` runs a standalone host. **pi-ahp** ([Qusic, `6d116ca`](https://github.com/Qusic/pi-ahp/blob/6d116ca4a90b157b31293df90d88bda7d68d7344/README.md)) embeds the Pi SDK. **pi-agent-host-protocol** ([toumorokoshi, `d0891e7`](https://github.com/toumorokoshi/pi-agent-host-protocol/blob/d0891e7577c50fa140aa6b602eea0327cd4b4afd/README.md)) runs Pi RPC or the SDK, **plus a Pi extension that shares live TUI sessions**. Also ahpd (Claude SDK, Pi SDK, and ACP agents), hydra-ahp, AHP-ACP Gateway (any ACP agent) and AgentConnect ([README L32-L39](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/README.md#L32-L39)). |
| Clients | VS Code (Agents window, and a browser variant over dev tunnels), AHPX (CLI), ahpc (TUI), ahpw (web), Agent Console (iOS, paid), Hostline (Android and iOS), WeChat AHP ([README L24-L30](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/README.md#L24-L30), [implementations.md](https://github.com/microsoft/agent-host-protocol/blob/481cfddce066f70e9e7f204798ad0ca0cc1572ec/docs/guide/implementations.md)). |

Pi through AHP today:

| Pi feature | pi-ahp (Qusic) | pi-agent-host-protocol (toumorokoshi) |
| --- | --- | --- |
| Model and thinking level | Yes | Yes, chosen per message |
| Steering, queue, abort | Yes | Yes |
| Fork | Not a separate chat | Yes, `createChat` fork through `createBranchedSession` |
| Truncate (edit and rerun, like `/tree`) | Yes | Yes |
| List and resume existing Pi sessions | Yes | Yes (pi session files) |
| Reconnect with replay | Yes; work is lost if the host restarts | Yes |
| Live TUI session shared with the GUI | No | **Yes**, through a Pi extension over a Unix socket, using Pi's RPC protocol. "A session is written by only one pi at a time." |
| Extension dialogs (`ctx.ui.*`) | No ("pi's extension dialogs are its own app UI") | No (they resolve to defaults) |
| Compaction display | Not listed | Not shown |
| Tool approval | No (Pi has no permission system) | No |

## 2. ACP (Agent Client Protocol) today

| Question | Finding |
| --- | --- |
| v1 vs v2 | v1 is the stable protocol (schema 1.37.0, 2026-12-09). **v2 moved from Draft to Preview on 2026-11-20**: "ready to build on, and … not frozen". Implementers should support v1 and v2 side by side ([updates.mdx L37](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/updates.mdx#L37), [migration.mdx L7-L22](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/protocol/v2/migration.mdx#L7-L22)). v2 changes: `session/prompt` only acknowledges, and turns end through `state_update`. Updates are upserts. Client `fs/*`, `terminal/*` and session modes are removed. `session/load` is replaced by `session/resume` with `replayFrom` ([migration.mdx L44-L52](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/protocol/v2/migration.mdx#L44-L52)). |
| Transports | **stdio is the only defined transport.** Streamable HTTP plus WebSocket is a **Draft** RFD. Custom transports are allowed ([v2 transports.mdx L8-L12](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/protocol/v2/transports.mdx#L8-L12), [RFD](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/rfds/streamable-http-websocket-transport.mdx)). |
| Multi-client | Not addressed. ACP is one client to one agent (see AHP's comparison above). |

Feature coverage. "Stable" means it is in `schema/v1/schema.json` and the v2 baseline. "Unstable" means it is only in `schema.unstable.json` or its RFD is Draft. RFD states come from [docs.json](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/docs.json).

| Feature | ACP surface | Status |
| --- | --- | --- |
| Session list | `session/list` | Stable (v1 optional, v2 required) |
| Resume, load | v1 `session/load` (replay) and `session/resume`; v2 `session/resume` + `replayFrom` | Stable |
| Close, delete, set title | `session/close`, `session/delete`, `session/set_title` | Stable (titles stabilized 2026-12-09) |
| **Fork** | `session/fork` | **Unstable** (Draft RFD [session-fork](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/rfds/session-fork.mdx)). Session cursors are also Draft. |
| Model, thinking or effort | Session config options with categories `mode`, `model`, `model_config`, `speed`, `thought_level` ([session-config-options.mdx L189-L210](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/protocol/v2/session-config-options.mdx#L189-L210)). v1 also keeps `session/set_mode`; v2 drops it. | Stable |
| Thinking stream | `agent_thought_chunk`; v2 adds whole-message `agent_thought` | Stable |
| Tool calls | `tool_call` and `tool_call_update` with `rawInput`, `rawOutput`, `locations`, and content of type `content`, `diff` or `terminal` ([v2 tool-calls.mdx L93-L120, L488](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/protocol/v2/tool-calls.mdx#L93-L120)). v1 terminals are client-run; v2 terminals are agent-owned and display-only (`terminal_update`, `terminal_output_chunk`). | Stable |
| Permission requests | `session/request_permission` with options | Stable |
| Questions and forms | `elicitation/create` (form and URL modes) | Stable since 2026-07-22 |
| Slash commands | `available_commands_update`, with optional text input. Skills are a Draft RFD (`agent-skills`). | Commands stable; skills unstable |
| Plans | v1 `plan`; plan operations (`plan_update` / `plan_removed`) | Stable (stabilized 2026-11-20) |
| Subagents | `subagent_update` and child sessions | Stable (2026-11-20) |
| Compaction | `compaction_update`, `compaction_summary_chunk` | Stable (2026-10-09) |
| Usage, notices | `usage_update`, `notice` | Stable |
| Steering while running | v1 has none. Some adapters use a pre-standard `_session/steering` extension ([PR #1261](https://github.com/agentclientprotocol/agent-client-protocol/pull/1261)). In v2, a client "MAY send `session/prompt` in any state", and the agent decides how to insert it ([prompt-lifecycle.mdx L415-L424](https://github.com/agentclientprotocol/agent-client-protocol/blob/e77d2c924254338fc80940396a8151d361fba1c1/docs/protocol/v2/prompt-lifecycle.mdx#L415-L424)). | v1: no; v2: Preview |
| Archive, status, options, prompt suggestions | `session/archive`, `session/status`, `session/options`, `prompt_suggestions_update` | Unstable |

## 3. pi-acp (svkozak/pi-acp) today

Version 0.0.36 (MIT, 812 stars, pushed 2026-12-09). It spawns `pi --mode rpc`. **Only ACP v1** is served ("We currently only support ACP protocol version 1", [agent.ts L287](https://github.com/svkozak/pi-acp/blob/0f7cafcf761949d6b9a5d2d8e9a4d90a279066f1/src/acp/agent.ts#L286-L320)).

| Pi feature | pi-acp | Source |
| --- | --- | --- |
| Model | Config option `category: model`, also `unstable_setSessionModel` | [agent.ts L1360-L1397](https://github.com/svkozak/pi-acp/blob/0f7cafcf761949d6b9a5d2d8e9a4d90a279066f1/src/acp/agent.ts#L1360-L1397) |
| Thinking level | Config option `category: thought_level`, also exposed as a v1 mode | same |
| Thought stream | **Yes**: `thinking_delta` becomes `agent_thought_chunk`. The README's "no separate thought stream" limitation is stale. | [session.ts L1033-L1041](https://github.com/svkozak/pi-acp/blob/0f7cafcf761949d6b9a5d2d8e9a4d90a279066f1/src/acp/session.ts#L1033-L1041) |
| List, load | `session/list` and `session/load` (through `~/.pi/pi-acp/session-map.json`), plus close and delete. **No `session/resume`.** | agent.ts L305-L318 |
| Fork, tree | **No** ACP fork. Extension-driven `ctx.fork`, `ctx.navigateTree` and `ctx.switchSession` follow pi, but a reload shows the original thread. | [README L199](https://github.com/svkozak/pi-acp/blob/0f7cafcf761949d6b9a5d2d8e9a4d90a279066f1/README.md#L199) |
| Compaction | `/compact` and `/autocompact` built-in commands; progress shown as **chat text**, not `compaction_update` | [agent.ts L568, session.ts L1350-L1380](https://github.com/svkozak/pi-acp/blob/0f7cafcf761949d6b9a5d2d8e9a4d90a279066f1/src/acp/session.ts#L1350-L1380) |
| Steering | Pre-standard `_session/steering`, forwarded to Pi's `steer` | [README L176](https://github.com/svkozak/pi-acp/blob/0f7cafcf761949d6b9a5d2d8e9a4d90a279066f1/README.md#L176-L183) |
| Slash commands, skills, prompt templates | Yes (`available_commands_update`, passed through to pi) | README |
| Extension dialogs | `select` and `confirm` become permission prompts. **`input` and `editor` are cancelled. `ctx.ui.custom` is impossible.** Status, widgets and footer are ignored. | [README L196-L198](https://github.com/svkozak/pi-acp/blob/0f7cafcf761949d6b9a5d2d8e9a4d90a279066f1/README.md#L196-L198) |
| Diffs | Structured `diff` for `edit`, from a snapshot taken before the edit | README |
| fs/terminal delegation, MCP | No | [README L229-L235](https://github.com/svkozak/pi-acp/blob/0f7cafcf761949d6b9a5d2d8e9a4d90a279066f1/README.md#L229-L235) |
| Login | Terminal auth (`pi-acp --terminal-login`) | README |

**Native ACP in Pi: no.** The `packages/` folder at `fc0d458` has `agent, ai, chord, codemode, coding-agent, durable, env, evals, mcp, schema, telemetry, tui`, and no ACP package. The maintainer said "I currently have no need for ACP support" ([#175](https://github.com/earendil-works/pi/issues/175#issuecomment-3649822978)). On ACP for Pi Durable he said "no, that is something you can build yourself on top of it" ([#10389](https://github.com/earendil-works/pi/issues/10389#issuecomment-6057353466), 2026-10-08). Note: `@earendil-works/pi-durable` is a new, **experimental** durable harness SDK. It commits everything to storage before showing it and resumes after a crash. It is a library, not the `pi` CLI's session format ([README](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/durable/README.md)).

## 4. claude-agent-acp (agentclientprotocol/claude-agent-acp)

Version 0.116.0, Apache-2.0. It runs Claude Code through the Agent SDK. **It serves ACP v1 and v2** (`CLAUDE_AGENT_ACP_PROTOCOL=auto|v1|v2`) over stdio only ([README L62-L100](https://github.com/agentclientprotocol/claude-agent-acp/blob/3c7a142793731741f773868fdc7f7dfa11501a0f/README.md#L62-L100), [serve.ts](https://github.com/agentclientprotocol/claude-agent-acp/blob/3c7a142793731741f773868fdc7f7dfa11501a0f/src/serve.ts)).

| Feature | Support |
| --- | --- |
| Model | Config option `model` ([session-model.ts L350](https://github.com/agentclientprotocol/claude-agent-acp/blob/3c7a142793731741f773868fdc7f7dfa11501a0f/src/session-model.ts#L350)) |
| Effort, thinking | Config option `thought_level` (effort) ([session-effort.ts L175](https://github.com/agentclientprotocol/claude-agent-acp/blob/3c7a142793731741f773868fdc7f7dfa11501a0f/src/session-effort.ts#L175)). Also `speed` (fast mode) and `model_config` (Ultracode). |
| Permission modes | Config option `mode`: default, acceptEdits, plan, dontAsk, auto, bypassPermissions (the last only when allowed) ([session-mode.ts](https://github.com/agentclientprotocol/claude-agent-acp/blob/3c7a142793731741f773868fdc7f7dfa11501a0f/src/session-mode.ts)) |
| List, resume, load, fork | v1 capabilities: `loadSession`, `list`, `resume`, **`fork`**, `close`, `delete`, `options`, `status`, `title`, `additionalDirectories` ([v1/acp-agent.ts L2010-L2059](https://github.com/agentclientprotocol/claude-agent-acp/blob/3c7a142793731741f773868fdc7f7dfa11501a0f/src/v1/acp-agent.ts#L2010-L2059)). Forks at session cursors. |
| Thinking blocks | `agent_thought_chunk` (v1) and `agent_thought` (v2) |
| Slash commands | Claude Code's commands; the adapter runs `/mcp` and `/plugin` itself because Claude Code refuses them in SDK mode |
| Questions | `AskUserQuestion` becomes an ACP elicitation form (v2) ([v2/elicitation.ts](https://github.com/agentclientprotocol/claude-agent-acp/blob/3c7a142793731741f773868fdc7f7dfa11501a0f/src/v2/elicitation.ts)) |
| Other | Subagent child sessions, plans, compaction, display terminals, `idempotencyKey`, prompt suggestions (unstable). Steering is v1 only. **`_session/read`** polls a transcript that a terminal `claude` is still writing ([docs/session-read.md](https://github.com/agentclientprotocol/claude-agent-acp/blob/3c7a142793731741f773868fdc7f7dfa11501a0f/docs/session-read.md)). |

## 5. Claude Code headless, without ACP

**Agent SDK** (TS `@anthropic-ai/claude-agent-sdk` 0.3.337, licence "SEE LICENSE IN README", which means Anthropic Commercial Terms; Python SDK is MIT). It runs the Claude Code binary. Reference: [TypeScript `Query` object](https://code.claude.com/docs/en/agent-sdk/typescript#query-object) (doc, 2026-12-10).

| Need | SDK API |
| --- | --- |
| Streaming input (a chat) | `streamInput()`, or an async-iterable prompt. Messages pushed during a response can carry a `priority` ([streaming input](https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode), doc). |
| Abort | `interrupt()` (streaming input mode only) |
| Model | `setModel()`; `supportedModels()` |
| Permission mode | `setPermissionMode()`: `default`, `acceptEdits`, `bypassPermissions`, `plan`, `dontAsk`, `auto` |
| Thinking, effort | Options `thinking` and `effort` (`low`…`max`). At runtime, `applyFlagSettings({ effortLevel })`. `setMaxThinkingTokens()` is deprecated. |
| Sessions | `listSessions()`, `getSessionMessages()`, `getSessionInfo()`, `renameSession()`, `forkSession(id, { upToMessageId })`, option `resume` |
| Approvals, questions | `canUseTool` callback; hooks; `AskUserQuestion` |
| Slash commands | `supportedCommands()`. Commands that need a terminal (`/theme`, `/terminal-setup`) are excluded ([SDK slash commands](https://code.claude.com/docs/en/agent-sdk/slash-commands), doc). |
| Reattach after a transport gap | `reinitialize()`, and `pending_permission_requests` on the initialize response, re-deliver open permission requests. **The Claude process must still be alive.** |

**CLI stream-json:** `claude -p --input-format stream-json --output-format stream-json --verbose [--include-partial-messages] [--replay-user-messages]` ([CLI reference](https://code.claude.com/docs/en/cli-reference), doc). The control channel is `control_request`/`control_response` envelopes on stdin and stdout. The docs describe it only in passing ([TS reference "control_request"](https://code.claude.com/docs/en/agent-sdk/typescript#sdkcontrolinitializeresponse)). The SDKs are the documented interface. Subtypes seen in the MIT Python SDK: `initialize`, `interrupt`, `set_permission_mode`, `set_model`, `rewind_files`, `mcp_status`, `mcp_reconnect`, `mcp_toggle`, `stop_task`, `get_context_usage`; from CLI to host: `can_use_tool`, `hook_callback`, `mcp_message` ([query.py L644-L930](https://github.com/anthropics/claude-agent-sdk-python/blob/8411d8eae17fd9531805be343123692d11f23b56/src/claude_agent_sdk/_internal/query.py#L644-L930)). **Unverified:** whether the wire format is promised to stay stable.

**Transcripts and TUI interop** ([Manage sessions](https://code.claude.com/docs/en/sessions), doc):

- Transcripts are stored in `~/.claude/projects/<cwd with non-alphanumerics replaced by ->/<session-id>.jsonl`. "The entry format is internal to Claude Code and changes between versions." The default retention is 30 days.
- Sessions made with `-p` or the SDK are **left out of the `/resume` picker and `--continue`**, but `claude --resume <session-id>` resumes them. SDK `resume` takes any session ID from the same store. TUI to SDK is therefore the same mechanism (**unverified by a live test**).
- Two processes on one session: "both write to one transcript … messages from one of them can be missing". Use `--fork-session`. Background sessions refuse to open a conversation another process holds ("already open in another running Claude session", [agent view troubleshooting](https://code.claude.com/docs/en/agent-view#opening-a-session-says-the-conversation-is-already-open)).
- **New since the last research:** Claude Code has its own **supervisor daemon** for background sessions. Commands: `claude --bg`, `claude agents [--json]`, `claude attach <id>`, `claude daemon status`. State lives in `~/.claude/daemon/`, `~/.claude/jobs/<id>/`. Sessions survive closing the terminal, and `claude --resume <id>` of a running background session attaches to it ([agent view, "How background sessions are hosted"](https://code.claude.com/docs/en/agent-view#how-background-sessions-are-hosted), doc). `claude agents --json` is "the supported way to read session state from outside Claude Code". There is also *Remote Control*, which drives a local session from claude.ai or the mobile app. That is Anthropic-only.
- TUI-side extension points: hooks get `transcript_path`. **Claude Code mods** have events `turn.start`, `turn.step`, `turn.complete` and `tool.check` (hold or approve a tool call). The mods API has `$.http`, `$.process` and `$.session.messages()` ([mods events](https://code.claude.com/docs/en/plugins/mods/events), [mods API](https://code.claude.com/docs/en/plugins/mods/api), doc). No token-level streaming event was found in the mods events (**unverified** whether one exists).

**Terms** ([Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance), [Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview#license-and-terms), doc, 2026-12-10). These are quotes, not legal advice:

- The SDK is "governed by Anthropic's Commercial Terms of Service".
- "Unless previously approved, Anthropic does not allow third party developers to offer claude.ai login or rate limits for their products, including agents built on the Claude Agent SDK."
- OAuth (subscription) login "is designed to support ordinary use of Claude Code and other native Anthropic applications". Developers "may not collect, store, or intermediate Claude.ai credentials or session tokens".
- The rules do not prevent "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription". Plan limits "assume ordinary, individual usage of Claude Code and the Agent SDK".
- **Open:** whether a personal, unshared tool that drives Leo's own unmodified `claude` binary (TUI, `-p`, or the SDK, which spawns that binary) under his own login counts as "ordinary individual use". The docs do not address that case directly.

## 6. Pi: RPC coverage, sharing a session file, multi-client

**RPC commands** in 1.9.0 (`rpc-mode.js` switch, [rpc-commands.md](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/docs/rpc-commands.md)): `prompt`, `steer`, `follow_up`, `abort`, `clear_queue`, `new_session`, `get_state`, `get_messages`, `set_model`, `cycle_model`, `get_available_models`, `set_thinking_level`, `cycle_thinking_level`, `get_available_thinking_levels`, `set_steering_mode`, `set_follow_up_mode`, `compact`, `set_auto_compaction`, `set_auto_retry`, `abort_retry`, `bash`, `abort_bash`, `get_session_stats`, `export_html`, `switch_session`, `fork`, `clone`, `get_fork_messages`, `get_entries` (with a `since` cursor), `get_tree`, `get_last_assistant_text`, `set_session_name`, `get_commands`. Events: the full [JSON stream](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/docs/json.md), covering text, thinking and toolcall deltas, `tool_execution_*`, queue, compaction, retry, `agent_settled`. Extension dialogs `select`, `confirm`, `input` and `editor` are supported.

**TUI features that RPC cannot reach:**

| TUI feature | Over RPC |
| --- | --- |
| `/tree`: move the leaf in place, with an optional branch summary | No command. `get_tree` only reads. Only an extension can call `ctx.navigateTree` inside an RPC process ([extensions.md](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/docs/extensions.md)). `fork` and `clone` create new files. |
| `/resume` picker, i.e. session listing | No list command. Read the session folder, or use the SDK `SessionManager.list` / `listAll`. `switch_session` takes a path. |
| `/login`, `/logout`, `/settings`, `/scoped-models`, `/hotkeys`, `/trust`, `/mcp`, `/reload`, `/import`, `/share`, `/copy`, `/llama` | Not available. "Built-in TUI commands … are handled only in interactive mode and would not execute if sent via `prompt`" ([rpc-commands.md L834](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/docs/rpc-commands.md#L834)). |
| Extension custom UI | `ctx.ui.custom()` returns `undefined`. Footer, header, editor component, working indicator and autocomplete are no-ops. `notify`, `setStatus`, `setWidget`, `setTitle` and `set_editor_text` are fire-and-forget records ([rpc-extension-ui.md L12-L25](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/docs/rpc-extension-ui.md#L12-L25)). |
| Reconnect, multiple clients | One stdio client per process, and no replay. `get_entries since=<id>` is a durable cursor for catching up on finalized entries, not on in-flight deltas. |

**TUI and RPC on the same session file at the same time: not safe.** No locking is documented in [sessions.md](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/docs/sessions.md) or [session-format.md](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/docs/session-format.md). The `SessionManager` holds the tree and leaf in memory and appends with `appendFileSync`. It never re-reads entries that another process appended. In some cases (migration, empty file, branched session) it rewrites the whole file with `_rewriteFile()` ([session-manager.ts L1144, L1216](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/src/core/session-manager.ts#L1144-L1156)). The only lock in the package is on `auth-storage` (proper-lockfile). Two writers would diverge silently. The rewrite path could also clobber the other process's entries; this is inferred from the code and **not tested**. pi-agent-host-protocol avoids it by handing a session over, so only one pi writes at a time.

**One AgentSession serving several clients:** the SDK has no server. One process can call `session.subscribe()` several times and fan the events out. After `AgentSessionRuntime.newSession()`, `switchSession()` or `fork()`, the subscriptions belong to the old session and must be rebound ([sdk.md L58-L62](https://github.com/earendil-works/pi/blob/fc0d458cf5b28d4701014901ce25bad05ba6270e/packages/coding-agent/docs/sdk.md#L58-L62)). pi-ahp and pi-agent-host-protocol (embedded mode) do exactly this.

## 7. Prior art: persistent agent hosts with reconnecting GUIs

| Project | Host | Wire to GUI | Replay on reconnect | Agents |
| --- | --- | --- | --- | --- |
| VS Code Agent Host | Local utility process, or `code agent host` on SSH, tunnel or WSL hosts | AHP over WebSocket | Yes (`reconnect`) | Copilot, Claude (SDK), Codex (app-server) |
| pi-ahp, pi-agent-host-protocol, ahpd, AHP-ACP Gateway, hydra-ahp | Node daemon | AHP over WebSocket (token) | Yes | Pi; Pi, Claude SDK and ACP agents; any ACP agent |
| [hydra-acp](https://github.com/smagnuso/hydra-acp/blob/628f80fddb589133e8bd99cbafe48ce1f849c67e/README.md) | Daemon that owns ACP agent children; "close your terminal and the session keeps running" | ACP to many clients (TUI, editor, web, Slack); permission requests race, first answer wins | Yes (per README) | Any ACP agent |
| Claude Code supervisor | `claude daemon`, one process per background session | `claude attach` (terminal); `claude agents --json` | Attach to a running session | Claude only |
| [Codex app-server](https://developers.openai.com/codex/app-server) and its [daemon](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/app-server-daemon/README.md) | `codex app-server daemon start` (experimental, "for Codex instances launched over SSH") | JSON-RPC over stdio, Unix-socket WebSocket, or experimental `ws://`; `codex --remote` | `thread/resume`; the thread unloads after the last subscriber leaves and a grace period | Codex only |
| [OpenCode server](https://github.com/anomalyco/opencode/blob/b01939d01bdc3af5a0909f6fa315a748898fc1c6/services/site/src/docs/content/cli/web.mdx) | Shared background service (`opencode service`) or `opencode serve` | HTTP plus an event stream; TUI, web and app clients use `--server <url>`; SSH `-L` documented | Per-session event stream (details **unverified**) | OpenCode; `opencode acp` for ACP |
| [Zed remote](https://github.com/zed-industries/zed/blob/1ca4abb38f24eff690db1e896ed4df6d9ffd041d/docs/src/remote-development.md#L256-L258) | Headless Zed server over SSH, "proxy mode" daemon that reconnects | Zed's own RPC | The daemon is reused after a dropped connection | ACP agents in remote projects. **Unverified** whether a running agent turn survives a disconnect. |

## Capability gaps by route (for Leo's "full control" list)

| Route | Main gaps |
| --- | --- |
| **ACP through adapters** | stdio only, one client, and no persistence of its own: a host must keep the adapter alive and replay. Fork is unstable. **pi-acp:** v1 only; no resume or fork; no in-place tree navigation; compaction shown as text; `input` and `editor` dialogs cancelled; no custom extension UI; steering is non-standard. **claude-agent-acp:** close to full (v1 and v2, fork, effort, modes, elicitation, subagents). Gaps are mostly TUI-only commands and v2-only features. |
| **AHP through a host** | Adds multi-client, reconnect and replay, and fork as a chat. There is a Rust client crate. Pi hosts exist, but none passes through Pi extension dialogs, and AHP has no compaction concept. Pi has no tool approvals, so nothing to show there. It is a second protocol beside Rex, and young (1.0 is two months old). |
| **Pi RPC directly** | Everything except `/tree` in place (extension only), session listing, login, built-in TUI commands, and `ctx.ui.custom`. One client per process with no replay, and the process dies with its stdio unless something hosts it. It cannot share a session file with a TUI. |
| **Claude SDK / stream-json** | Richest Claude control surface. The process must stay alive to reattach (`reinitialize()`). Terminal-only commands are excluded. The transcript format is internal. Subscription-login terms for SDK use by a third-party tool are restrictive (above). |
| **TUI + side channel** (ADR 0001) | The human keeps the full TUI. The app sees only what the extension or hook API exposes. **Pi:** the extension API reaches more than RPC (for example `ctx.navigateTree`), but the dialogs belong to the TUI, so the app must mirror them. pi-agent-host-protocol already does live TUI sharing this way. **Claude:** no extension with token streaming is known. Options are hooks, mods (`turn.*`, `tool.check`), polling the transcript (`_session/read` in claude-agent-acp), or `claude agents --json` for state. |

## What changed since 2026-11-30

- pi-acp now emits `agent_thought_chunk` and thinking and model config options. The old "no separate thought stream" row was wrong for today's code.
- ACP v2 moved from Draft to **Preview** on 2026-11-20. Subagents, plan operations, compaction and elicitation are now stable. Fork is still Draft.
- The "Agent Host Protocol" exists. It is Microsoft's multi-client layer above ACP, and it already has two Pi hosts.
- Claude Code now ships a background-session supervisor (`claude agents`, `attach`, `daemon`).
