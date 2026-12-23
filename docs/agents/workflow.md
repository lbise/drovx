# Factory in drovx

- `/skill:factory` starts **one batch: 3 Pilot slots, 3 ticket starts total**, highest priority first, respecting each ticket's merge policy. Use `ctl init 3 3 'highest priority first' ticket` for a new default run. Start fewer if fewer are eligible. No replacements or automatic next batch.
- Repeating the command during a run continues that run, not a new batch. If interrupted, confirm recovery with `/skill:factory resume`. For read-only use `/skill:factory status` (local state) or `/skill:plan-batch` (proposed assignments).
- `/skill:factory run 2 slots, P1 only` authorizes one batch of two. `/skill:factory run 2 slots, 5 tickets total, P1 only` allows Flight Control to refill one slot after each accepted merge, up to five starts. Include ticket IDs to restrict scope.
- `/skill:factory resume` reconciles a saved run. Use one saved Pi session in the main checkout. Keep it open: switching sessions, reloading or exiting interrupts background tasks. State is local, not a daemon.
- Use a capable model for Control. The Pi delegate extension loads `.pi/agents/` in trusted projects and asks before first use. Profiles inherit the parent model unless configured in Pi settings, e.g. `delegate.agents.pilot-standard.model` = an approved `provider/model`. Check `/agents` for effective mappings. Worktrees aren't a sandbox; only run trusted code and agents.

## Merge policy

Default runs respect the ticket's [merge label](triage-labels.md). `/skill:factory run 2 slots, manual merges only` requires Leo's approval for all changes. `/skill:factory run 2 slots, auto-merge eligible tickets only` filters the queue; an escalation still waits for Leo and holds its slot.

Automatic integration needs an explicit `merge:auto` label at reservation and through integration, an independent review pass, all acceptance criteria verified automatically, no outstanding manual checks and no scope expansion. Changes to UX, architecture, trust or authentication, persistent formats, protocols, hardware-dependent behavior, or factory and release rules always require Leo. Report a downgrade and its reason, never promote a running ticket. A new commit invalidates a review or approval.

The repo supplies an executable `scripts/factory-integration` to Control. From the main checkout, `policy ID [BASE TIP]` prints `auto` only for an eligible issue; missing or conflicting permission means manual. With a diff it also requires manual approval for changes under `.pi/`, `.github/`, `docs/agents/`, `scripts/` or to `AGENTS.md`. `verify ABSOLUTE_CANDIDATE` must exit zero on the exact combined checkout before **either** path can land. The hook runs workspace tests and Clippy under the shared build lock. Other projects can replace these two operations without changing the skill.

## Required preflight — before the queue

Run `bash scripts/check-dev-env.sh` **as inherited**, even for a single ticket. A nonzero exit blocks the entire plan: all changes must pass workspace checks. Don't rely on an old build or an interactive shell's setup.

On failure, diagnose without installing anything:

- For Rust, inspect `rustup toolchain list` and the installed components. If a suitable toolchain exists, suggest `export RUSTUP_TOOLCHAIN=<installed-version>` in the environment that launches the agents. Otherwise suggest installing a supported toolchain with Clippy.
- For Zig (ADR 0003), check `command -v zig` and `ls -l "$HOME"/.local/share/zig/*/zig`. Verify a discovered binary with its absolute path and `version`. If compatible, give an exact `export PATH="<its-directory>:$PATH"` rather than recommending a reinstall. If none is found, report where you looked.
- For `desktop-file-install` (rex-client's installer tests), check `command -v desktop-file-install desktop-file-validate`. If they're missing, suggest installing `desktop-file-utils` (`sudo apt install desktop-file-utils` or `sudo pacman -S desktop-file-utils`).
- Ask the operator to rerun the script, restart agents with the corrected environment and retry `/skill:plan-batch`. An export in a child shell won't update a running agent.

After the baseline passes, check extra build targets only for selected work. For a musl build, check `rustup target list --installed` for `x86_64-unknown-linux-musl`; if absent, recommend `rustup target add x86_64-unknown-linux-musl` for the active toolchain before dispatch. Desktop, GPU and WSLg measurements can be separate verification steps.

## Queue

Use [the issue tracker](issue-tracker.md) and [triage labels](triage-labels.md). Read all pages; the issues endpoint also returns pull requests.

```sh
gh api --paginate 'repos/lbise/drovx/issues?state=open&per_page=100' --jq '.[] | select(.pull_request == null) | [.number, .title, [.labels[].name], [.assignees[].login], .issue_dependencies_summary.blocked_by]'
gh api --paginate 'repos/lbise/drovx/pulls?state=open&per_page=100' --jq '.[] | [.number, .title, .head.ref, .body]'
git status --short --branch
git worktree list --porcelain
python3 .pi/skills/factory/control.py status
```

- Require an open, unassigned `ready-for-agent` issue without a competing triage label, `spec`, active work or linked PR. Check native blockers and any explicit “Blocked by” text (including lists); resolve those references against live states. A parent reference alone isn't a dependency.
- Priority is separate from readiness: **P1** now, **P2** next, **P3** later. Report missing or conflicting priorities for triage; don't silently rank them. Within a tier prefer work that unblocks others. A lower tier can fill a slot for an implementation conflict, not to work around missing tools.
- Recommend **fast** for mechanical work, **standard** for bounded changes, **reasoning** for unclear architecture, trust, protocol or concurrency risks. Roles are recommendations, not provider selections.

## Capacity and verification

- Up to three occupied ticket slots, one worktree each. Implementation, review, corrections, blocked work and awaiting approval all consume the same slot until merged and verified or explicitly abandoned. One independent reviewer and one integration at a time; other Pilots continue.
- Start from clean local `main`. For an authorized run, claim via `gh issue edit <number> --add-assignee @me` after reserving a slot; verify sole assignment and recheck eligibility before launching (except this run's claim and reservation). Leave tracker closure, pushing and releases to Leo. Exclude locally merged work even if still open online.
- One heavy Cargo build at a time, including tests and Clippy. Control supplies every Pilot the same absolute lock path in the main checkout: run `flock "<main>/.factory/build.lock" cargo …` inside the assigned worktree. Use the same lock for integration checks. Other Pilots can continue editing and investigating. Worktrees don't isolate Rex, agent sockets or the installed host. Keep tests on disposable state; don't run the installer against the user's home.
- A shared source file or test suite isn't exclusive. Assign distinct functions and test cases. If changes converge on the same Rune behavior or protocol decision, agree on that change before both workers edit it.
- Map acceptance criteria to checks: e.g. `cargo test -p drovx --test check_chat` or `--test check_settings` for headless UI, `cargo test -p drovx-agent-host --test host` for fake Pi. Record any remaining real SSH, desktop, WSLg, GPU or other machine checks separately. A headless test does not prove desktop behavior.
- Integrate one reviewed change at a time into local `main` under the merge policy above. Report skipped checks and missing evidence; don't close on partial verification. Follow `AGENTS.md` for compatibility, commits and releases. Only Leo pushes.
