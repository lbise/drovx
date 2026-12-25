# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Leo, a firmware developer (Sonova, Andromeda codebase), is the first and for now only user. drovx is his main workspace for the day: full screen, where he tracks work and drives his coding agents. He works keyboard-first and spends the rest of his day in terminals and Pi.

Long term drovx is meant to be shared with other developers. Until then it is tuned to Leo's workflow, but nothing in it should depend on knowledge only Leo has: a developer installing it later must be able to understand and use it.

## Product Purpose

drovx is a desktop window whose UI the user's agent writes. Leo asks Pi for any panel ("show my open pull requests") and it appears in the window within seconds, then changes live as he asks for changes. It replaces fixed dashboards and the custom mods he wrote by hand for Herdr.

Success: Leo asks for a panel and gets one that looks finished and consistent with every other panel the first time, without telling the agent how it should look; and the window stays fast and smooth (no freezing, no flashes) while panels load data and reload code.

## Positioning

The interface is not shipped; it is grown. Each panel (a *shard*) is a small sandboxed JavaScript module the agent writes and the window hot-reloads in about a millisecond, keeping its state. The app supplies the sandbox, the data access, the theme and a shared component kit, so whatever an agent builds already belongs to the same app.

## Operating Context

- Panels cover work tracking (Gitea pull requests, Redmine tickets, review requests), builds and tests (buildbot, sanity runs), agents (Pi conversations, their status and chat), machines (WSL and remote hosts), and one-off panels for whatever Leo needs that day.
- Data comes from helper scripts beside each panel (Python or shell) that call services with Leo's own credentials (a Vault agent token at work).
- Leo uses it at work in WSL (Ubuntu 24.04, WSLg, software rendering) and at home on Arch (GPU). drovx is a Rex client: workspaces (Rex sessions), tabs and terminal panes, built on rex-rune's library, aiming at what rex-rune does. drovx also starts agents: Leader A (Ctrl+Space, then A) opens an **agent pane** in a new tab (Leader Shift+V / Shift+S in a split instead), in the focused pane's folder, whose Rex block runs drovx's agent host; the host runs Pi headless (`pi --mode rpc`, with Leo's own Pi setup) and serves the conversation over AHP, and drovx shows it as the **chat** (ADR 0004). Agents keep working while drovx is closed or away; when it comes back, every agent pane in every workspace reattaches and its chat is whole, a reply still streaming included. Other Rex clients see the host's status log and the agent's status (Rex program status: idle, working, done, error). After a Rex server restart an agent pane comes back on its conversation when Rex trusts the agent host (one line in Rex's `init.lua`, ADR 0005, which the chat offers to add once, showing the line; it is added only on yes, and a no is remembered), else it says the agent ended. drovx carries the agent host and installs it on the machine (`~/.local/share/drovx/drovx-agent-host`) when the copy there is missing or another version; agent panes run that copy. When something is wrong the agent pane says what and what to do: Pi not installed, Pi older than the host supports, the agent exited or crashed (with its last words), the host gone, or a host from a drovx this one cannot speak with; Start again starts the agent again on the same conversation (a host that is gone is replaced by a new agent pane in its place). A host that could not start at all leaves what it said in the pane's terminal, under a line saying so. Nothing else is started for him.
- The agent's own loop: write the shard, run `drovx check` (headless render plus log), look at the PNG, fix, repeat.

## Capabilities and Constraints

- Native Linux desktop app, Rust on the Rune UI framework, custom-drawn: no OS-native widgets, its own design language. Runs on Arch and in WSL; no Windows or macOS build, no mobile.
- Under WSLg the window is borderless and drovx draws its own title bar, window buttons and resize edges.
- Shards are PsychoScript (JavaScript) with a 250 ms budget per call and 64 MB heap, no file system or network; they reach the world only through `@drovx/host` (allowed commands, opening URLs).
- Shards use theme colour names, never hard-coded colours, and build from `@drovx/kit` (`~/.config/drovx/kit/kit.js`), which every panel shares and which an agent may extend.
- Settings: dark, light or system mode, a dark and a light theme, interface and code fonts, base text size.
- Shards can draw Markdown (`ui.markdown`: code, diffs, Mermaid, tables), pictures (`ui.image`), line, bar and sparkline charts (`ui.chart`) and take text (`ui.input`, multi-line).
- The chat is decided (ADR 0004): drovx's own view of an agent pane, a built-in shard over the agent host's AHP conversation. Each turn is two boxes: Leo's message (time, copy, fork) and the agent's reply. The reply opens with a strip: the model that answered, its provider and thinking level, the tokens the turn used and what it cost (as Pi prices it; live while the agent works), copy; while the agent works it shows a live timeline of its steps (what each did to what: a file and its lines, a command line and its exit code, a pattern, an edit's +/− lines; the running step's last lines of output or thinking), which folds when the turn ends into one work line of counts that opens to every step (thinking, tool calls with their input, output, diffs and pictures, each with a copy button; failures and stops marked); then the streamed Markdown answer (drag to select text and press Ctrl+C to copy it, or use the copy buttons for one code block or the whole answer as Markdown) and the files the turn changed, each opening to its diff. Alt+Up/Alt+Down move between Leo's messages; a Latest button (Ctrl+End) brings back the end while he reads further up. The composer: Enter sends, and while the agent works steers it (after its current step), Alt+Enter queues a follow-up (when it finishes), both shown as pending until the agent takes them; Esc stops the agent; `/` fuzzy-matches Pi's commands, skills (including by name without `skill:`) and prompt templates; Up in an empty composer brings back the last message; the draft outlives drovx. The header shows the agent's status (Idle, Working, Needs you, Error), the conversation's cost, its turns and how long the agent worked. Drag the grip at the top of the composer to resize it, or click it to restore automatic height. The composer's toolbar shows model, provider, thinking level and a context meter (used of the most, warning from 80 %; hover for exact tokens, click to compact). Ctrl+P (`chat.cycle_model`) cycles starred models, or all available models if none are starred. Ctrl+L (`chat.model`), `/model` or clicking the model opens the full picker: type to filter, click a star or press Shift+Enter to toggle it, Enter to pick. `/model NAME` picks one at once; Shift+Tab (`chat.thinking`) goes to the next thinking level. Ctrl+Shift+M (`chat.conversations`, or the header's button) opens the conversation menu: a new conversation; resume one of the folder's conversations (newest first, with title, last activity and message count); fork a new conversation from one of Leo's messages (also from the message itself), its text back in the composer; compact the conversation with optional instructions; go back in its tree (Pi's /tree) to one of Leo's messages on any branch, its text back in the composer and the branch left kept (no summary, a summary, or one keeping what Leo says; the answer can be remembered, Settings changes it). `/new`, `/resume`, `/fork`, `/compact [instructions]` and `/tree` do the same and never reach the agent; `/reload` has the agent reload its extensions, skills, prompt templates and settings (Pi's /reload) in the same conversation, a line over the composer saying it reloaded or why not. A compaction shows in the conversation while it runs, then the tokens it saved (opening to the summary) or why it failed; while the agent works these actions are refused with why. The agent's questions (`ask_user`, and Pi's select, confirm, input and editor dialogs) come as a card over the composer while the agent status is Needs you: each question's context as Markdown, its options with what they mean, the recommended one marked, several choices where allowed, and the field for Leo's own words; number keys pick, Enter sends, Esc dismisses. In the conversation an answered ask reads as the agent's questions then Leo's answer, a dismissed one as "You dismissed the questions." Handoff to the TUI comes next.
- Keyboard-first: everything Leo does often must be reachable without the mouse. Shortcuts are named actions on a leader key (Ctrl+Space, then a key, as in tmux and Herdr), rebindable in `settings.json` and the settings sheet; keyboard navigation of shards is undecided.
- User shards have **one arrangement across workspaces**. A shard is a full-size **shard tab** (not a Rex window), **pinned** in one right sidebar beside the panes, or **closed** but still installed. A new shard opens in a background tab unless it requests a pin. A new pin leaves the selected pin and a hidden sidebar alone. A tab-only shard never goes in the sidebar.
- Leader O lists all installed shards. Pick one to select its tab, show its pin beside the panes, or reopen it as a tab. Leader I pins the current shard tab; Leader W switches pins; Leader B hides or shows the sidebar; Leader T moves the visible pin back to a tab. Leader Shift+X closes the current shard. Moving or hiding keeps the same live view, including filters and scroll position.
- Shard tabs, Settings and Usage get the whole work area. Returning to a Rex tab restores the sidebar. Placement, the selected pin and sidebar visibility live in `settings.json`, so even a closed shard stays closed after a restart.

## Brand Commitments

- Name: drovx (lowercase).
- Leo's requirement: the UI must be slick. Nothing freezes, nothing flashes, changes land smoothly.
- drovx ships its own copies of Leo's Herdr themes; graphite-jade and graphite-jade-light are the defaults. Fonts chosen by Leo: Mona Sans (interface) and JetBrains Mono (code), as in Herdr. Herdr's `DESIGN.md` (`leo_dotfiles/dot/.config/herdr-app/DESIGN.md`) is a reference, not an authority: drovx is a new app.

## Evidence on Hand

- One real shard: `~/.config/drovx/shards/gitea-prs/` (Leo's open Gitea PRs and review requests), written by Pi.
- Herdr's themes and mods (tickets, machines, pi-chat) in `~/gitrepo/leo_dotfiles/dot/.config/herdr-app/`, as references for what panels will show.
- No logo, no other users, no screenshots or published material yet. Do not invent any.

## Product Principles

1. **The agent builds, the app guarantees.** Every quality that must hold across panels (theme, type, spacing, states, motion) lives in the app or the kit, not in each agent's judgement.
2. **Never block, never flash.** Slow work happens off the UI thread; reloads and theme changes keep state and land in place.
3. **One app, not a collage.** Any two panels, written by different agents on different days, must look like they were designed together.
4. **Keyboard first, glance second.** It is a workspace for long sessions: dense enough to work in, calm enough to live in.
5. **Understandable to a stranger.** Personal today, shared tomorrow: no behaviour that only makes sense to Leo.
