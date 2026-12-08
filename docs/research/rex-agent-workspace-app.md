# An agent workspace app built on Rex

> **Status (2026-12-08):** research record; decisions since are in [`docs/adr/`](../adr/). Pi runs in its TUI with a Pi extension instead of ACP ([0001](../adr/0001-pi-in-its-tui-with-an-extension-side-channel.md)); on Windows the app runs in WSL ([0002](../adr/0002-on-windows-the-app-runs-in-wsl.md)); the UI is Rune, and shards are JavaScript (PsychoScript), because Rune replaced Luau ([0003](../adr/0003-rune-for-the-ui-with-javascript-shards.md)). Where this document says Luau, read PsychoScript.

## Recommendation

Build a native Rust client that treats Rex as its remote-machine and process layer, and use ACP as its only agent protocol. Do not build a terminal multiplexer, a sync service or an agent runtime of your own.

1. **Rex as the backend.** A third-party client can use Rex. Each Rex server publishes its own client protocol at `GET /llms.txt`. It is a JSON WebSocket at `/api/control` (subprotocol `rex.control.v1`), plus binary data WebSockets at `/api/data`. It has versioned API revisions that the server translates for older clients. I ran a `0.1.0-preview.25` server and drove it from a 40-line Python client. Reach a remote server over SSH: forward its Unix socket, and let the app install Rex there with the documented `install.sh --user` and `rex server install`. No sudo is needed.
2. **Agents run on the remote machine, next to the code.** *Superseded by [ADR 0001](../adr/0001-pi-in-its-tui-with-an-extension-side-channel.md): Pi runs in its TUI in a Rex terminal and a Pi extension feeds the app; no ACP and no agent host for now.* A small *agent host* process runs in a Rex terminal block, so Rex keeps it alive across GUI disconnects and restores it after restarts. The host launches ACP agents over stdio: `pi-acp` for Pi first, then `claude-agent-acp`, `codex-acp`, `gemini --acp`, OpenCode, goose and others. It serves one ACP JSON-RPC stream to the GUI over a forwarded socket. Do not push the structured stream through a Rex terminal's PTY. Move the host into a Rex *block plugin* once Superlogical documents that protocol. Today only the `--block-dir` flag exists, and the docs page is a placeholder.
3. **UI stack.** The "Rune" Leo found is almost certainly [anomalyco/rune](https://github.com/anomalyco/rune), a native GPU Rust UI framework from the OpenCode team. It matches this app more closely than anything else: sandboxed Luau scripts with CPU and heap limits and hot reload, native Mermaid, AccessKit, headless render and tree dumps so an agent can check its own UI, and a flagship app (OpenCode desktop on Rune) that is nearly this product, with a `libghostty-vt` terminal. It is also about five weeks old and has no releases. Run a one- to two-week spike first. The fallback is the stack Leo already uses through Herdr: GPUI with `gpui-shell` (QuickJS mods with capability grants) and `libghostty`. Electron and Tauri are excluded at Leo's request; both use a web view as the whole UI.
4. **Customization in layers.** Themes and layout are data. In-chat generative UI is a declarative catalog that the host validates. *Shards* are sandboxed Luau modules with capability grants and hot reload. The root window layout is itself a shard, with a factory "safe mode" layout to fall back to. Every shard the agent writes goes into a git repository and must pass a typecheck and a headless render before the app swaps it in.
5. **A full Rex terminal client too, built on rex-rune's library.** The app must open sessions, tabs, splits and shells like any Rex client, besides chat and shards. [shuv1337/rex-rune](https://github.com/shuv1337/rex-rune/tree/c3531c0bb2a544d38822a72c022df46ad3849c06) already does this on Rune, and its protocol and model library has no UI dependency. Depend on that library, copy its terminal and pane views, and write the app's own window so the tab bar, sidebar and root layout are shards from the start. See [Reusing rex-rune](#reusing-rex-rune).

## Rex: what it gives a third-party client

Sources checked on 2026-11-30: the public docs (also available as Markdown via [`llms.txt`](https://www.superlogical.com/rex/docs/llms.txt)), the public [preview release feed](https://blob.superlogical.com/api/releases/rex/preview) (`0.1.0-preview.25`, commit `b070aae`), and that release's Linux binary, run locally on a `/tmp` Unix socket. Rex is closed source, so no source commit can be pinned.

| Question | Finding |
| --- | --- |
| Platform status | macOS app and Linux, FreeBSD and Windows servers are open to all testers. The iOS and Windows apps are for testers who enroll. A Linux client exists but "isn't part of testing yet". [Installation](https://www.superlogical.com/rex/docs/installation). This app would fill the Linux client gap for Leo's home machines. |
| Is the API documented for non-Rex clients? | **Yes, for the control and terminal channels.** `rex api list/describe/call` exposes every method with JSON Schemas ([Server API](https://www.superlogical.com/rex/docs/automate/server-api)). The server says `GET /api/help` returns the same document with an `http` field, and that `/llms.txt` renders it as Markdown ([Server API Methods › help.all](https://www.superlogical.com/rex/docs/reference/api)). The served `/llms.txt` says outright that it documents "the API that every client uses, so that you can write your own client". It is served only by a running server; the public site does not have it. Verified locally. |
| Transport | HTTP on the server's address: a Unix socket by default, a named pipe on Windows, or optional TCP and Tailscale listeners. The control connection is a WebSocket at `/api/control` with subprotocol `rex.control.v1`. Each message is one JSON object: `hello`/`welcome`, then `request`/`response`, plus `event` messages with gap-free `seq` numbers. A reconnect token resumes the client. Data connections are WebSockets at `/api/data`, opened with a one-time ticket from `data.connect`. They use binary HELLO/RESUME/WELCOME frames and resume by byte count ([`data.connect`](https://www.superlogical.com/rex/docs/reference/api)). Framing details come from the served `/llms.txt`, verified by my raw-WebSocket probe (`welcome` with `api_revision: 24`, then `server.version` and `server.whoami`). |
| Terminal stream | `rex.data.terminal.v1` starts with a snapshot in **Ghostty's snapshot format**. Then come raw PTY bytes, with Rex messages (`resize`, `theme`, `child_exited`) in nonce-tagged APC sequences. Source: served `/llms.txt`, "The Terminal Stream". An embedded terminal therefore needs [`libghostty-vt`](https://github.com/ghostty-org/ghostty/blob/4344d66ff2b8c9d865bc648d5ae4f96abed3757a/README.md#L31-L37) (MIT). Herdr and OpenCode-on-Rune already embed it. |
| Auth | No auth layer of Rex's own. "Rex trusts a caller based only on how they connect today": Unix peer credentials, SSH login, or a Tailscale identity. Plain HTTP needs `--allow-anonymous` and then grants full access. A full authentication system is planned. [Remote Access](https://www.superlogical.com/rex/docs/linux/remote-access). |
| Methods | Sessions, windows, splits, floating layers, blocks, focus, labels, hosts, Tailscale, client actions, prompts and scripts. Block methods include terminal `write`, `format` (screen as text, HTML or VT), `process`, `ports`, `program_status`, upload and download. There are also `fs` and `tunnel` blocks. [Server API Methods](https://www.superlogical.com/rex/docs/reference/api). A client hello can declare `kind: app\|cli\|agent\|other` and `platform: … web …` (served `/llms.txt`). |
| API stability | Each change gets a new API revision. The server speaks revisions 0 to 24 and translates for older clients (served `/llms.txt`, "API Revisions"). Items tagged Snapshot are not in preview yet ([CLI Commands](https://www.superlogical.com/rex/docs/reference/cli)). This is a good sign for a third-party client, but there is no stable release yet: "Tagged releases (none right now)" ([Installing on Linux › Channels](https://www.superlogical.com/rex/docs/linux/installation)). |
| Server modes | Personal (your account), shared (`rex` account, `rex` group) and login server (root, then each person's account, through PAM and an accounts file). These three are Linux and FreeBSD only. Windows has the personal server only, on a named pipe. [Server Modes](https://www.superlogical.com/rex/docs/linux/server-modes), [Login Server](https://www.superlogical.com/rex/docs/linux/login-server), [Running on Windows](https://www.superlogical.com/rex/docs/windows/running). |
| Remote access | SSH is recommended. `ssh://user@host` finds or autostarts the personal server and needs `rex` on the SSH `PATH` or in `~/.local/bin`. Other options are built-in Tailscale, Tailscale Serve, a tailnet address, or plain HTTP behind your own VPN. `rex hosts` is CLI-only and does not sync to GUI clients yet. [Remote Access](https://www.superlogical.com/rex/docs/linux/remote-access). |
| Can the app install Rex on a remote host? | **Yes, with documented commands.** `install.sh --user` puts the binary in `~/.local/bin` without sudo and runs `rex server install` when systemd is running. `--tarball-file` installs an archive copied over for offline hosts ([install.sh L60-L86](https://pkgs.superlogical.com/rex/install.sh)). Release archives for Linux, macOS and Windows are listed with SHA-256 in the public feed and downloaded without login. I verified this, although the install page says the commands appear only after Discord login. On Linux, enable linger so sessions survive logout ([Remote Access › SSH](https://www.superlogical.com/rex/docs/linux/remote-access)). |
| SSH plumbing | The `rex` CLI runs your system `ssh`. The subcommand it runs on the remote end (`ssh-tunnel`, seen in the binary's strings) is **not documented**. A third-party client should forward the remote Unix socket itself (`ssh -L local.sock:<endpoint>`; `rex server status` prints the endpoint), or ask Superlogical to document a stdio bridge. |
| CLI, Lua and events | `rex do` runs Lua 5.1 scripts with the full API. `rex.on` handlers react to events. `rex events --json` streams events ([Lua Scripts](https://www.superlogical.com/rex/docs/automate/lua-scripts), [Lua API](https://www.superlogical.com/rex/docs/reference/lua), [Events](https://www.superlogical.com/rex/docs/reference/events)). `client.set_script` loads Lua per client ([API](https://www.superlogical.com/rex/docs/reference/api)). |
| Program Status (OSC 7501) and Resume (OSC 7577) | These are generic escape-sequence specifications. Status reports idle, working, blocked (with `kind=permission`), finished or failed, and Rex shows it in the session picker and tabs. Resume reports a command to re-run after a restart, with a token-hash trust model. [Program Status](https://www.superlogical.com/rex/docs/build/program-status), [Program Resume](https://www.superlogical.com/rex/docs/build/program-resume). The agent host should emit both. |
| Block plugins | **Not documented.** "Block Plugins" and "Resources and Limits" appear as greyed, unlinked items in the docs navigation ([docs](https://www.superlogical.com/rex/docs)). They are also missing from `llms.txt`. `rex server run --help` (preview.25) shows `--block-dir DIR` ("discover executable block plugins") and `--block-plugin-reload`. The plugin wire protocol could not be found. It may be behind the Discord login, which I could not check. |
| MCP | The only public MCP page is the read-only **Community MCP**: docs plus Discord history, with OAuth through Discord membership ([Community MCP](https://www.superlogical.com/rex/docs/beta/community-mcp)). I found no Rex-as-MCP-server feature. |
| Licence and terms | No licence, EULA or pricing appears in the public docs or the release archive. The privacy page says Rex has "no account or license checks" ([Privacy](https://www.superlogical.com/rex/docs/reference/privacy)). **Unverified:** whether a third-party client may bootstrap and redistribute Rex. |

### Overlap with Rex's own features

| Rex feature | What it covers | Risk to this app |
| --- | --- | --- |
| [Agents](https://www.superlogical.com/rex/docs/automate/agent-skill) | `rex skill setup` installs a skill and a session-start hook for Claude Code, Codex, OpenCode and Pi, so terminal agents can drive Rex: open panes, read screens, control apps. | Low. It is agent-drives-terminal, not a chat UI. Install it on remote hosts so agents can open panes Leo sees. |
| [Custom UI](https://www.superlogical.com/rex/docs/customize/custom-ui) and [Custom Actions](https://www.superlogical.com/rex/docs/customize/actions) | `rex.ui.input` and `rex.ui.pick` command-palette prompts from Lua actions. | Low. The app can render these as an `app` client by answering `client_prompt_requested` (served `/llms.txt` event reference). |
| Program Status in the app | Spinners and blocked markers per tab. Planned: "push notifying our mobile applications, a unified priority inbox view" ([Program Status › In Rex](https://www.superlogical.com/rex/docs/build/program-status)). | **Medium.** An agent inbox is part of Rex's roadmap. Keep the app's value in the structured transcript and in customization, not in status lists. |
| Web clients | `--websocket-origin-pattern` and a Mac setting for "browser origins allowed to open Rex WebSocket streams" ([Mac Settings](https://www.superlogical.com/rex/docs/reference/mac-settings)). | Medium. Superlogical may ship its own browser client. |

## Agents: SDK embedding versus a protocol

| Integration | How it works | Fit here |
| --- | --- | --- |
| Pi SDK | `@earendil-works/pi-coding-agent` embeds `AgentSession` in a Node or Bun process ([sdk.md](https://github.com/earendil-works/pi/blob/fb0fe823539f6d04850f6e34748c01f01f212e1f/packages/coding-agent/docs/sdk.md#L1-L5)). | Only inside a Node host on the remote machine. The GUI is Rust, so this would make Node a dependency of the agent host. |
| Pi RPC and JSON modes | `pi --mode rpc` is JSONL commands, responses and events on stdio, plus extension-UI dialogs (`select`, `confirm`, `input`, `editor`). `--mode json` is the one-shot event stream ([rpc.md L7-L31](https://github.com/earendil-works/pi/blob/fb0fe823539f6d04850f6e34748c01f01f212e1f/packages/coding-agent/docs/rpc.md#L7-L31), [rpc-extension-ui.md L7-L8](https://github.com/earendil-works/pi/blob/fb0fe823539f6d04850f6e34748c01f01f212e1f/packages/coding-agent/docs/rpc-extension-ui.md#L7-L8), [json.md](https://github.com/earendil-works/pi/blob/fb0fe823539f6d04850f6e34748c01f01f212e1f/packages/coding-agent/docs/json.md#L1-L9)). | The richest Pi surface (tree, fork, compaction, extension dialogs). It is Pi-only. |
| [pi-acp](https://github.com/svkozak/pi-acp) | ACP over stdio; spawns `pi --mode rpc`. Maps tools to `tool_call`, emits structured diffs for edits, reattaches sessions ([README L5-L29](https://github.com/svkozak/pi-acp/blob/41fb17a54f4599a0ca4723887cce0f40aaea325a/README.md#L5-L29)). Limitations: no `fs/*` or `terminal/*` delegation, no separate thought stream, ACP MCP servers not wired to Pi ([L199-L203](https://github.com/svkozak/pi-acp/blob/41fb17a54f4599a0ca4723887cce0f40aaea325a/README.md#L199-L203)). MIT, a single maintainer. | **Start here.** Extend it, or write a small adapter, if Pi's tree or extension dialogs turn out to matter. |
| Claude Agent SDK | A TypeScript or Python library that "runs the Claude Code binary". Use is governed by Anthropic's Commercial Terms ([overview](https://platform.claude.com/docs/en/agent-sdk/overview)). | Through [`claude-agent-acp`](https://github.com/agentclientprotocol/claude-agent-acp) (Apache-2.0); do not embed the SDK in the GUI. |
| Codex app-server | Its own JSON-RPC protocol over stdio, with experimental WebSocket and Unix-socket listeners, and `codex --remote` ([Codex App Server](https://developers.openai.com/codex/app-server)). A daemon for SSH-launched remote use is also experimental ([daemon README](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/app-server-daemon/README.md#L1-L12)). | Richer than ACP for Codex, but a second protocol. Use [`codex-acp`](https://github.com/agentclientprotocol/codex-acp). |
| **ACP** | JSON-RPC 2.0. Stdio is the one defined transport. Streamable HTTP and WebSocket is an RFD (draft). Custom transports are allowed if they keep message format and order ([transports.mdx L8-L12, L71-L73](https://github.com/agentclientprotocol/agent-client-protocol/blob/927e31867b31b1e3c961c7edee7e3680b90be718/docs/protocol/v2/transports.mdx#L8-L12), [RFD](https://github.com/agentclientprotocol/agent-client-protocol/blob/927e31867b31b1e3c961c7edee7e3680b90be718/docs/rfds/streamable-http-websocket-transport.mdx)). v2 is "in Preview … ready to build on, and … not frozen"; support v1 alongside it ([migration.mdx L20](https://github.com/agentclientprotocol/agent-client-protocol/blob/927e31867b31b1e3c961c7edee7e3680b90be718/docs/protocol/v2/migration.mdx#L20)). | **The "any agent" layer.** |

What ACP carries: text and Markdown, image, audio and embedded-resource content ([content.mdx](https://github.com/agentclientprotocol/agent-client-protocol/blob/927e31867b31b1e3c961c7edee7e3680b90be718/docs/protocol/v2/content.mdx#L14-L190)). Tool calls have status, streaming content, permission requests with options, cancellation, display-only terminals and diffs ([tool-calls.mdx](https://github.com/agentclientprotocol/agent-client-protocol/blob/927e31867b31b1e3c961c7edee7e3680b90be718/docs/protocol/v2/tool-calls.mdx#L209-L763)). Plans are item lists or Markdown ([agent-plan.mdx](https://github.com/agentclientprotocol/agent-client-protocol/blob/927e31867b31b1e3c961c7edee7e3680b90be718/docs/protocol/v2/agent-plan.mdx#L14-L100)). v2 also defines `session/list`, `session/resume` with replay, subagents and elicitation ([overview](https://agentclientprotocol.com/protocol/v2/overview.md)). Mermaid is not a content type; it arrives as a fenced block in Markdown.

Agents listed by ACP ([agents.mdx L14-L47](https://github.com/agentclientprotocol/agent-client-protocol/blob/927e31867b31b1e3c961c7edee7e3680b90be718/docs/get-started/agents.mdx#L14-L47)):

| Agent | ACP route |
| --- | --- |
| Claude Code | Adapter (`claude-agent-acp`) |
| Codex CLI | Adapter (`codex-acp`) |
| Pi | Adapter (`pi-acp`) |
| Gemini CLI | Native, `gemini --acp` ([acp-mode.md](https://github.com/google-gemini/gemini-cli/blob/60f8082b14ffa7f10b608270232f3f57b5abbec8/docs/cli/acp-mode.md#L1-L12)) |
| OpenCode, goose, Cursor, GitHub Copilot (preview), Kiro, Qwen Code, Mistral Vibe, … | Native, per the list |

Zed hosts all of these as "External Agents" ([Zed docs](https://github.com/zed-industries/zed/blob/008f850512daa8334231736c5230f27dbde3048b/docs/src/ai/external-agents.md#L3-L8)), so ACP has a real second client besides this app.

### Where the agent runs and how the GUI gets events

| Option | Verdict |
| --- | --- |
| A. **Agent host in a Rex terminal block** (recommended). A small process, started with `rex run` on the remote, spawns ACP agents over stdio, keeps an append-only event log per session, and serves ACP over a Unix socket. It emits OSC 7501 status and OSC 7577 resume, so Rex shows and restores it. The GUI reaches the socket over the same SSH connection it uses for Rex. With Tailscale and no SSH, it uses `rex forward new -L …` as a helper ([CLI Commands](https://www.superlogical.com/rex/docs/reference/cli)); the tunnel block's wire format is undocumented. | Rex gives persistence, visibility, `rex cp`, port forwards, and the same sessions on iOS. ACP stays clean JSON-RPC. |
| B. ACP through the terminal PTY (`terminal.write` in, data stream out) | No. The stream starts with a Ghostty snapshot, line discipline and echo get in the way, and the stream is VT bytes, not JSON (served `/llms.txt`, "The Terminal Stream"). |
| C. An `agent` **block plugin** (block methods for prompt and cancel, block events, a data stream with resume) | The natural long-term fit, but the protocol is undocumented today. |
| D. `ssh host agent-acp` straight from the GUI | Simplest, but the agent dies when the GUI disconnects. This is the gap Rex fills. |

## UI stack

### Which "Rune"

| Project | What it is | Relevance |
| --- | --- | --- |
| [anomalyco/rune](https://github.com/anomalyco/rune) (MIT, created 2026-10-22, ~8.9k stars) | "A native GPU-rendered Rust UI framework for macOS, Windows, Linux, iOS and the web". Every app can run headless so an agent can render to PNG and dump the element tree. "Rune is pre-release. Pin a rev of `dev`." ([README L3-L5, L66](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/README.md#L3-L66)) | **The UI framework. Evaluated below.** |
| [anomalyco/opencode-rune](https://github.com/anomalyco/opencode-rune) (MIT) | "OpenCode Desktop, rewritten from scratch in Rust on Rune". It has `libghostty-vt` terminal tabs, ```` ```ui ```` generative UI and vector diagrams, and Luau plugins that hot-reload ([README L14, L57-L60](https://github.com/anomalyco/opencode-rune/blob/55cee30d3d2b96d866b26da191918ea7bc7f1036/README.md#L14-L60)). | The closest existing product to this idea, and a live proof of the framework. |
| [rune-rs/rune](https://github.com/rune-rs/rune) (Apache-2.0) | "An embeddable dynamic programming language for Rust" with hot reloading ([README L27-L35](https://github.com/rune-rs/rune/blob/c1fc9bf9d389c8ea78b5f467f1ddfd539ce531b3/README.md#L27-L35)) and an execution budget ([`runtime/budget.rs`](https://github.com/rune-rs/rune/blob/c1fc9bf9d389c8ea78b5f467f1ddfd539ce531b3/crates/rune/src/runtime/budget.rs)). | A possible shard language. Luau ships inside the Rune UI framework already, so prefer Luau. |
| [unstablebuild/rune](https://github.com/unstablebuild/rune) (GPL-3.0, Go) | "A fast, GPU-accelerated, full-featured IDE and terminal multiplexer"; OpenGL and Metal ([README L25-L31](https://github.com/unstablebuild/rune/blob/78d08f7708d0f81d34e5ede5924b02d7d4ffc210/README.md#L25-L31)). | A competing app, not a framework. |

### Framework survey

"Terminal" means embedding `libghostty-vt` (a C ABI, [`include/ghostty/vt.h`](https://github.com/ghostty-org/ghostty/blob/4344d66ff2b8c9d865bc648d5ae4f96abed3757a/include/ghostty/vt.h)) and drawing its cells yourself. A stack with no shipped example is marked *unverified*.

| Stack | Maturity and platforms | Rendering, text, a11y | Rich transcript and terminal | Runtime-scripted UI (agent-authored) | Licence, notable apps |
| --- | --- | --- | --- | --- | --- |
| **Rune** | Pre-release, ~5 weeks public, git-rev pinned with patched winit, wgpu and accesskit forks ([README L49-L66](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/README.md#L49-L66)). macOS, Windows, Linux, iOS and web. | Own wgpu renderer, Taffy layout ([L17](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/crates/rune/README.md#L17)), [rich](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/crates/rune/README.md#L448) and [selectable](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/crates/rune/README.md#L2472) text. AccessKit for UIA, NSAccessibility and AT-SPI ([rune README L4041-L4050](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/crates/rune/README.md#L4041-L4050)). | Code and diff views ([README L58](https://github.com/anomalyco/opencode-rune/blob/55cee30d3d2b96d866b26da191918ea7bc7f1036/README.md#L58)) and a Ghostty terminal are proven in OpenCode-on-Rune ([terminal README](https://github.com/anomalyco/opencode-rune/blob/55cee30d3d2b96d866b26da191918ea7bc7f1036/crates/terminal/README.md#L1-L5)). Native Mermaid crate ([rune-mermaid](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/crates/rune-mermaid/Cargo.toml#L1-L6)). | **Best fit.** `rune-luau`: "one sandboxed Luau VM" per script, a 250 ms CPU watchdog, a 64 MB heap limit, and hot reload that keeps the running VM when new code fails ([README L3, L37, L44](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/crates/rune-luau/README.md#L3-L44)). | MIT. OpenCode desktop (dev builds). |
| **GPUI** + [gpui-shell](https://github.com/longbridge/gpui-kit) | GPUI is "pre-1.0 … breaking changes" ([README L8](https://github.com/zed-industries/zed/blob/008f850512daa8334231736c5230f27dbde3048b/crates/gpui/README.md#L8)). gpui-shell is "milestone M0: a feasibility baseline" ([L31](https://github.com/longbridge/gpui-kit/blob/c3c056fba579d4c388fb34f8baab8a954d82abb4/crates/shell/README.md#L31)). macOS (Metal), Windows (DirectWrite), Linux and FreeBSD (Wayland, X11). | Own GPU renderer. AccessKit ([`_accessibility.rs`](https://github.com/zed-industries/zed/blob/008f850512daa8334231736c5230f27dbde3048b/crates/gpui/src/_accessibility.rs#L15-L17)). | Proven by Leo's Herdr [`pi-chat`](leo_dotfiles: dot/.config/herdr-app/mods/pi-chat/) mod. Herdr links `ghostty-sys`, `gpui-pre` and gpui-kit, plus a QuickJS shell ([Cargo.toml L2-L23](https://github.com/herdrdev/herdr-app/blob/f1669660ad4449dd26d99846a347b5d03b118abd/Cargo.toml#L2-L23)). | Strong. QuickJS scripts, "System access is denied by default" with capability grants, and reload that keeps the previous view on error ([L195, L433, L565](https://github.com/longbridge/gpui-kit/blob/c3c056fba579d4c388fb34f8baab8a954d82abb4/crates/shell/README.md#L195-L565)). | Apache-2.0 ([gpui Cargo.toml L8](https://github.com/zed-industries/zed/blob/008f850512daa8334231736c5230f27dbde3048b/crates/gpui/Cargo.toml#L8)). Zed, Herdr. |
| Slint | 1.x. Desktop, Android, iOS, web and MCUs ([README L9-L11](https://github.com/slint-ui/slint/blob/2423e6132c1b077c844a199c2226d66682eb6280/README.md#L9-L11)). | femtovg, Skia or software renderer ([L137-L139](https://github.com/slint-ui/slint/blob/2423e6132c1b077c844a199c2226d66682eb6280/README.md#L137-L139)). | Rich text and Markdown *unverified*; terminal *unverified*. | Good: the interpreter loads `.slint` at runtime ([interpreter](https://github.com/slint-ui/slint/blob/2423e6132c1b077c844a199c2226d66682eb6280/internal/interpreter/lib.rs#L7-L10)). Declarative only; logic stays in the host. | GPLv3, royalty-free (not embedded) or commercial ([LICENSE.md L13-L21](https://github.com/slint-ui/slint/blob/2423e6132c1b077c844a199c2226d66682eb6280/LICENSE.md#L13-L21)). |
| Dioxus (Blitz native) | Dioxus 0.7. Blitz is "beta … early adopter" ([Blitz L18-L20](https://github.com/DioxusLabs/blitz/blob/c3b584e2f976271684da45fe20cebcae58ae0da3/README.md#L18-L20)). | HTML and CSS on Vello; AccessKit ([L51](https://github.com/DioxusLabs/blitz/blob/c3b584e2f976271684da45fe20cebcae58ae0da3/README.md#L51)). | HTML-like transcript is easy. Terminal *unverified*. | RSX hot reload and hot patching are dev-time ([README L91-L96](https://github.com/DioxusLabs/dioxus/blob/d1d883956cb9d762e1f14d1429b03e3ccb4234ac/README.md#L91-L96)). No sandboxed runtime UI. | Apache-2.0. |
| Iced | "Experimental software". Windows, macOS, Linux and web ([README L31-L44](https://github.com/iced-rs/iced/blob/98bd48fe011efc0ec5819fee0fa7673a7169ff11/README.md#L31-L44)). | wgpu or tiny-skia. | Transcript and terminal *unverified*. | None built in. | MIT. COSMIC via libcosmic ([README L3](https://github.com/pop-os/libcosmic/blob/009fb9d4138f25615122c4ccc42d025472da9cdd/README.md#L3)). |
| Xilem and Masonry | "Experimental" ([README L5-L32](https://github.com/linebender/xilem/blob/c7e7a4fe56f0aabd17b472700b2fcd860a71c415/README.md#L5-L32)). | Vello, Parley, AccessKit ([L30-L32](https://github.com/linebender/xilem/blob/c7e7a4fe56f0aabd17b472700b2fcd860a71c415/README.md#L30-L32)). | Early. | None. | Apache-2.0. |
| Makepad | Native, web and mobile ([README L8-L25](https://github.com/makepad/makepad/blob/506ec05105b9adb08d1d21f9879df181b5244ea7/README.md#L8-L25)). | Own renderer. | *Unverified*. | A "live-editable UI DSL and runtime script integration". | MIT. |
| Freya | 0.6 alpha. | Skia ([README L778](https://github.com/marc2332/freya/blob/8ef36b3fb0fe5f9cac682df34b5e86746512531c/README.md#L778)). | Can embed Blitz HTML ([L678](https://github.com/marc2332/freya/blob/8ef36b3fb0fe5f9cac682df34b5e86746512531c/README.md#L678)). | None. | MIT. |
| egui | Mature; immediate mode. Web, Linux, macOS, Windows and Android ([README L22-L28](https://github.com/emilk/egui/blob/5b95c34e9edf954070b7cbdfebfe41d74c266600/README.md#L22-L28)). | wgpu or glow; AccessKit ([L130](https://github.com/emilk/egui/blob/5b95c34e9edf954070b7cbdfebfe41d74c266600/README.md#L130)). | *Unverified*; an immediate-mode UI makes long selectable transcripts harder (my assessment). | None. | MIT or Apache-2.0. |
| Flutter | Stable desktop for Windows, macOS and Linux ([docs](https://docs.flutter.dev/platform-integration/desktop)). | Own engine. | Transcript and terminal *unverified*. | Hot reload is debug-only. `rfw` renders declarative UI fetched at runtime ([rfw README](https://github.com/flutter/packages/blob/8783af41acdbd89dd3acb44f76988c6e45363de6/packages/rfw/README.md#L1-L10)). | BSD-3. |
| Compose Multiplatform | Desktop on Windows, macOS and Linux; iOS; web in beta ([README L14-L21](https://github.com/JetBrains/compose-multiplatform/blob/8be11833c7bdca30577eb7894d8c0e4d44001602/README.md#L14-L21)). | — | *Unverified*. | Nothing found built in. | Apache-2.0. JetBrains tools. |
| Avalonia | "Mature and production ready". Windows, macOS, Linux, iOS, Android and WASM ([README L9](https://github.com/AvaloniaUI/Avalonia/blob/d9b74ee87416acc91230482f1d210b3d15700431/readme.md#L9)). | — | *Unverified*. | Loads XAML from a string at runtime ([`AvaloniaRuntimeXamlLoader`](https://github.com/AvaloniaUI/Avalonia/blob/d9b74ee87416acc91230482f1d210b3d15700431/src/Markup/Avalonia.Markup.Xaml.Loader/AvaloniaRuntimeXamlLoader.cs#L13-L26)). Not sandboxed. | MIT. Rider, Unity. |
| Qt and QML | Mature on every desktop and mobile OS. | Qt Quick. | *Unverified*. | QML is loaded and compiled at runtime ([QQmlComponent](https://doc.qt.io/qt-6/qqmlcomponent.html)). Quickshell is a live example (see [the Wayland bar note](leo_dotfiles: docs/research/wayland-bar-popup-frameworks.md)). JS in QML is not sandboxed. | LGPLv3 or commercial ([licensing](https://doc.qt.io/qt-6/licensing.html)). |
| .NET MAUI | Android, iOS, Windows and macOS; **no Linux** ([README L18](https://github.com/dotnet/maui/blob/62130d92cd20df7195efa051b0912679781c206b/README.md#L18)). | Native controls. | — | — | MIT. **Excluded** (no Linux). |
| Lynx | Mobile-first; desktop through a custom renderer; Windows and Linux "not yet verified" for development ([README L32-L47](https://github.com/lynx-family/lynx/blob/0761d8a319664540730e15ded515996a531902b4/README.md#L32-L47)). | — | — | JS and CSS. | Apache-2.0. Too mobile-centric. |
| React Native Windows and macOS | Windows ([README L23](https://github.com/microsoft/react-native-windows/blob/d1f9d2de93b602e899a643300f3f50f64a9ec22a/README.md#L23)) and macOS forks; **no Linux**. | Native controls. | — | — | MIT. **Excluded** (no Linux). |
| Godot | Desktop, mobile and web ([README L16-L17](https://github.com/godotengine/godot/blob/7c97c297793ce4711679491d34693a5719a79ebe/README.md#L16-L17)); AccessKit driver ([drivers/accesskit](https://github.com/godotengine/godot/tree/7c97c297793ce4711679491d34693a5719a79ebe/drivers/accesskit)). | Game engine renderer. | Poor fit for document-like transcripts (my assessment). | GDScript loads at runtime; not sandboxed. | MIT. |
| Electron, Tauri | — | — | — | — | Excluded at Leo's request. The whole UI is a web view. |

### Mermaid without a browser

| Approach | Coverage | Trade-off |
| --- | --- | --- |
| `rune-mermaid` (Rune) | Flowcharts, sequence and state diagrams, drawn natively ([Cargo.toml L5](https://github.com/anomalyco/rune/blob/f93467ec2b85322bff24caf0b2c71321538c8eca/crates/rune-mermaid/Cargo.toml#L5)) | Crisp, themable and selectable. Other diagram types need a fallback. |
| [beautiful-mermaid](https://github.com/lukilabs/beautiful-mermaid) in an embedded JS engine | Flowchart, state, sequence, class, ER and XY charts with no DOM ([README L40](https://github.com/lukilabs/beautiful-mermaid/blob/2ac8bbbb060ca0a65a6a21f3200bd99b1587b488/README.md#L40)) | What Leo's Herdr mod does today, at about 250 ms for the first diagram on the UI thread ([diagrams.js L1-L5](leo_dotfiles: dot/.config/herdr-app/mods/pi-chat/diagrams.js)). Run it off the UI thread. |
| Rust to SVG: [mermaid-rs-renderer](https://github.com/1jehuang/mermaid-rs-renderer) (MIT), [merman](https://github.com/Latias94/merman) (Apache-2.0, targets Mermaid 12.4 output; [README L9](https://github.com/Latias94/merman/blob/9aead368d16e8fb632fc3d7f9afc821e6e42c17f/README.md#L9)) | Broad | Rasterize the SVG with resvg and you get an image, not selectable text. Both are young single-maintainer projects. |
| Off-screen web view running mermaid.js | Full | Heavy, and it brings back a browser engine. Use only as a last resort. |

## Making the UI agent-editable

| Approach | Safety | Expressiveness | Use for |
| --- | --- | --- | --- |
| Data only: themes, layout JSON, keymaps | High | Low | The default layer |
| Declarative generative UI: OpenCode's ```` ```ui ```` outlines have a catalog, parser and validator ([rune-parts](https://github.com/anomalyco/opencode-rune/blob/55cee30d3d2b96d866b26da191918ea7bc7f1036/crates/rune-parts/README.md#L1-L5)). [A2UI](https://github.com/a2ui-project/a2ui/blob/ccb58b75697926a2dbbb61b5d861f7a4e4889434/README.md#L31-L37) "expresses UI using data, not code" against a component catalog. | High; the host validates | Medium | Rich cards inside transcripts |
| MCP Apps (`ui://` resources as `text/html;profile=mcp-app` in a sandboxed iframe, talking JSON-RPC to the host) ([spec L15, L46-L51](https://github.com/modelcontextprotocol/ext-apps/blob/87bcdc8cb626d214917f7485595169d1540db61d/specification/2026-01-26/apps.mdx#L15-L51)). `@mcp-ui/*` implements it ([README L32-L36](https://github.com/MCP-UI-Org/mcp-ui/blob/2b10490910943640deeb2d9012ad417d4c0e9025/README.md#L32-L36)). Codex records MCP App UI per tool call ([app-server README](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/app-server/README.md#L164-L176)). | High; iframe and CSP | High | Later, optional, in a web-view element. A native app needs a web view for this. |
| Sandboxed script shards: Luau in Rune, QuickJS in gpui-shell | Medium-high: CPU and heap limits plus capability grants | High | Panels, views and commands |
| The root layout as a shard ("everything is editable", in the spirit of [Emacs Lisp](https://www.gnu.org/software/emacs/manual/html_node/elisp/Introduction.html)) | Needs a safe mode | Total | Restructuring the whole UI |

Rules for agent-written shards: the agent edits files in a git repository of shards. The app typechecks them (Luau `--!strict` or `// @ts-check`), renders them headlessly (Rune `--snap` and `--tree`; [opencode-rune README L60](https://github.com/anomalyco/opencode-rune/blob/55cee30d3d2b96d866b26da191918ea7bc7f1036/README.md#L60)), and only then hot-swaps them. Any new capability grant needs one click from Leo. A failing root shard falls back to the factory layout. Herdr mods are side-panel JS. Porting them to Luau is a rewrite, while staying on GPUI and gpui-shell keeps them mostly reusable.

## Reusing rex-rune

[rex-rune](https://github.com/shuv1337/rex-rune/tree/c3531c0bb2a544d38822a72c022df46ad3849c06) is an unofficial MIT Rex client on Rune (created 2026-11-01, v0.15.0, one main author). Its guide marks `src/lib.rs` as the "Protocol and model library … no UI dependency" ([AGENTS.md L27](https://github.com/shuv1337/rex-rune/blob/c3531c0bb2a544d38822a72c022df46ad3849c06/AGENTS.md#L27)); its probe binaries build with `--no-default-features`.

| Piece | Where | Reuse |
| --- | --- | --- |
| Rex transport and connection | `src/transport.rs`, `src/wire.rs`, `src/connection.rs` | Depend. Unix-socket and HTTPS WebSockets, API revisions 0–27 with per-feature gates, reconnect, data tickets, snapshot framing. |
| Typed API (`rexrs`) | `vendor/rexrs` | Depend. Generated from the server's API description and patched to revision 27 ([REX-RUNE.md](https://github.com/shuv1337/rex-rune/blob/c3531c0bb2a544d38822a72c022df46ad3849c06/vendor/rexrs/REX-RUNE.md)). Upstream [a10y/rexrs](https://github.com/a10y/rexrs) is stale and ships no licence file. |
| SSH, remote setup and install | `src/ssh.rs`, `src/ssh/{setup,install,agent,hostkey}.rs` | Depend. Replaces this note's planned bootstrapper. |
| Hosts and tailnet discovery | `src/hosts.rs`, `src/tailnet.rs` | Depend. |
| Server layout to pane geometry | `src/layout.rs`, `src/layers.rs` | Depend. Split trees and floating layers, UI-free. |
| Terminal emulation | `src/terminal/*`, patched `vendor/ghostty-vt` | Depend. `libghostty-vt` supports Windows ([Ghostty README](https://github.com/ghostty-org/ghostty/blob/main/README.md)); rex-rune's Windows CI runs its VT tests ([building.md](https://github.com/shuv1337/rex-rune/blob/c3531c0bb2a544d38822a72c022df46ad3849c06/docs/building.md)). |
| Terminal pane and splits views | `src/app/term.rs`, `src/app/panes.rs`, `src/app/splits.rs` | Copy and adapt (MIT notice). Tied to the app's state; how tightly is *unverified*. |
| Protocol notes | `docs/server-api*.md`, `docs/parity-2026-11/` | Read. More detail than the public docs. |

Not covered: chat, Markdown, Mermaid, agents, ACP, and Rune's Luau scripting. Forking the whole app (about 94k lines in `src/app`, chrome hard-coded in Rust) is faster to a working client but works against shards owning the whole UI. Consuming the library is a pinned git dependency (`publish = false`) and needs Rust 1.96 and Zig 0.17.

### Where chat and shard panes live

Rex's server owns sessions, tabs, splits and floating layers, and rex-rune "never … invents server layout" ([README L113](https://github.com/shuv1337/rex-rune/blob/c3531c0bb2a544d38822a72c022df46ad3849c06/README.md#L113)). Blocks are server-defined kinds (terminal, `fs`, `tunnel`), so a chat or shard pane has no place in that layout.

| Option | Trade-off |
| --- | --- |
| **Agent pane = the agent-host's terminal block, drawn as chat** | Layout stays server-owned, survives disconnects, and other Rex clients see a terminal. How the app recognises the block (program status, a label) is *unverified*. **Use for agent chats.** |
| Client-side layout that holds Rex tabs plus chat and shard panes | Most flexible, but those panes do not sync or restore through Rex. **Use for window-level shards** (sidebar, dashboards). |
| Rex block plugins | The intended route for custom block kinds, but undocumented today. |

## Architecture sketch

```
 Leo's machine (Windows / Arch / macOS)            Remote host (Linux, FreeBSD, Windows)
 ┌──────────────────────────────────────┐          ┌───────────────────────────────────────┐
 │ App (Rust: Rune, or GPUI fallback)   │   ssh    │ rex server (personal, autostarted)    │
 │  ├ Rex client (rex.control.v1 WS)  ──┼─-L sock─▶│  ├ terminal blocks (shells, editors)  │
 │  ├ terminal view (libghostty-vt) ◀───┼─data WS──│  └ block: agent-host  (OSC 7501/7577) │
 │  ├ ACP client ◀──────────────────────┼─-L sock─▶│      ├ pi-acp → pi --mode rpc         │
 │  ├ transcript (md, code, img, mmd)   │          │      ├ claude-agent-acp / codex-acp   │
 │  ├ Luau shard runtime + safe mode    │          │      └ event log per session (resume) │
 │  └ bootstrap: ssh install.sh --user  │          └───────────────────────────────────────┘
 └──────────────────────────────────────┘
 On launch: a local chat (the same agent-host runs locally through a local rex server)
```

| Component | Runs where | Notes |
| --- | --- | --- |
| Rex client library | App | rex-rune's library and its vendored `rexrs`, pinned to a git revision. |
| Bootstrapper | App to SSH | rex-rune's `ssh::setup` and `ssh::install`: install with `--user`, `rex server install`, then `ssh -L`. |
| Terminal panes | App | Copied from rex-rune's `term.rs` and pane views; tabs and splits follow the server's layout. |
| Agent host | Remote, inside a Rex block | One per host. Owns the ACP child processes and the event log, and serves ACP on a Unix socket. |
| ACP adapters | Remote | Installed per host (`npx`, binaries). The agents' own credentials stay on the remote. |
| Projects and spaces sidebar | App | One project is a host plus a directory. Rex sessions are labelled per project. |

## Rex roadmap signals (beta Discord, 2026-12-03)

There is no public roadmap: `/rex/roadmap`, `/rex/blog` and `/rex/changelog` return 404. These come from the beta Discord through Superlogical's [Community MCP](https://www.superlogical.com/rex/docs/beta/community-mcp.md) (`pi mcp add superlogical --url https://www.superlogical.com/rex/community-mcp`). Discord links need beta membership.

| Topic | What was said | Source |
| --- | --- | --- |
| Planning horizon | Browser and file-browser block types: "Planned but not short term 🙂 (like, not in the next 2 weeks, which our back log tries to cover)" (mitchellh, 2026-10-23) | [thread](https://discord.com/channels/1546797889009881158/1563186888418787401) |
| Browser blocks | "Deferring until we get to browser blocks" (golden, 2026-10-27). New block types are coming as Superlogical's own, first. | [thread](https://discord.com/channels/1546797889009881158/1564727688587902977) |
| Herdr layout | "we can't use their layout. Our server owns layout." (mitchellh, 2026-10-23) | [thread](https://discord.com/channels/1546797889009881158/1563049295178113045) |
| Plugin API for status bar, sidebar or custom blocks | Deferred three minutes after posting, no comment (2026-11-27) | [thread](https://discord.com/channels/1546797889009881158/1575755924994265202) |
| "Scriptable UI or Plugins" | Closed, pointing at Lua `require` (2026-10-20) | [thread](https://discord.com/channels/1546797889009881158/1562521573263540255) |
| Is the `--block-dir` protocol going public; will clients render custom data? | Unanswered (2026-11-05) | [thread](https://discord.com/channels/1546797889009881158/1568044869002330112) |
| Streaming path and example for third-party clients | Unanswered (2026-10-28) | [thread](https://discord.com/channels/1546797889009881158/1565015547152826489) |
| Official client SDK or library | No mention in feedback or changelog. The API is self-describing (`/llms.txt`, `rex api list --json`), and since preview.16 (2026-10-19) has "forwards and backwards API compatibility"; client libraries are left to the community ([rexrs](https://github.com/a10y/rexrs), rex-rune). | changelog `mac/0.1.0-preview.16` |
| Windows and WSL onboarding | "we don't have onboarding yet" (nickav, 2026-11-26). Open WSL issues: Tailscale to a WSL server fails; `init.lua` not read over SSH; Lua `process` shows only `wsl.exe` for WSL tabs. | [thread](https://discord.com/channels/1546797889009881158/1575640428676645039) |
| Leo's Windows server error | `AssignProcessToJobObject: Access is denied` under BeyondTrust Privilege Management; one reply asking for the version, no fix (2026-12-02). A server inside WSL does not use Windows job objects. | [thread](https://discord.com/channels/1546797889009881158/1577676260811866153) |
| Release status | Mac and server reached `1.0.0-preview.1` on 2026-12-02 and `preview.2` on 2026-12-03 (polish and Lua fixes, nothing on plugins). Windows is at `0.1.1-preview.48`. | changelog |

Reading: a real extension route for the official clients (public block plugins rendering custom UI, or a sidebar/panel API) has no commitment and no date. A Herdr-level customizable UI on Rex means a separate client.

## Biggest risks

| Risk | Why it matters | Mitigation |
| --- | --- | --- |
| Rex beta, no stable release | The protocol and features move; API revisions help ([Channels](https://www.superlogical.com/rex/docs/linux/installation)) | Pin the revision and test against the preview channel. |
| Rex licence and terms unknown | Bootstrapping and possibly bundling Rex for others | Ask Superlogical before sharing the app. |
| Key client pieces undocumented | Block plugins, the tunnel data format and the SSH bridge | Use SSH socket forwarding; ask for the docs. |
| Rex auth is transport-only | Any connection "can do anything that server can" ([Remote Access](https://www.superlogical.com/rex/docs/linux/remote-access)) | SSH only; never `--allow-anonymous`. |
| Windows-specific gaps | Personal server only, on a named pipe. rex-rune on Windows refuses Unix-socket and SSH hosts and has no named-pipe support; it reaches servers only over HTTPS, untested ([README L124](https://github.com/shuv1337/rex-rune/blob/c3531c0bb2a544d38822a72c022df46ad3849c06/README.md#L124)). | Use Tailscale or HTTPS listeners from the Windows GUI, or add SSH forwarding upstream. WSL hosts are Linux. |
| rex-rune dependency | About four weeks old, one maintainer, pre-1.0 Rune and beta Rex | Pin a revision; upstream protocol fixes rather than carrying them. |
| Linux Rex client absent | Rex's own app is no help on Leo's home machines | This app is the Linux client. |
| Rex roadmap overlap | Agent inbox and mobile push are planned | Differentiate on transcript and customization. |
| Rune age | About five weeks old and git-pinned | Run a spike with exit criteria. GPUI is the fallback. |
| ACP v2 in preview; adapter quality | pi-acp and codex-acp are third-party | Support v1 and v2; keep a Pi RPC escape hatch. |
| Sandboxing agent-written UI | Shards run in-process | Luau VM limits, capability grants, a validation gate, git history and safe mode. |

## Open questions for Leo

1. ~~Is SSH to every host acceptable, or should Tailscale be the default transport?~~ SSH.
2. ~~Which Pi features beyond ACP matter?~~ Moot: Pi is reached through its own extension API, not ACP ([ADR 0001](../adr/0001-pi-in-its-tui-with-an-extension-side-channel.md)). On Windows the app runs in WSL ([ADR 0002](../adr/0002-on-windows-the-app-runs-in-wsl.md)).
3. ~~Will you take on a pre-release framework (Rune), or reuse Herdr's GPUI stack?~~ Rune, after the spike in `spike/rune/` ([ADR 0003](../adr/0003-rune-for-the-ui-with-javascript-shards.md)).
4. ~~Should the app show Rex terminals as first-class panes?~~ Yes: it is a full Rex client (sessions, tabs, splits, shells) as well as chat and shards.
5. Is this for you only, or something to share? That decides how urgent Rex's licence question is.
6. ~~Is mobile in scope?~~ No, desktop only for now.
7. Can you ask in the Rex Discord for the block-plugin and tunnel protocol docs and for the third-party client terms?
