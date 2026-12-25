# drovx · 25 December 2026

**Priority: restore the reading position in agent chats.** Four independent changes for maintainer review. Maintainer merges only. Last change: 17:02 UTC. Refresh this page for updates.

| Ticket | Work | Pull request · head | Independent review | Linux CI |
| --- | --- | --- | --- | --- |
| [#45 · Agent reading position](https://github.com/lbise/drovx/issues/45) | Hold · restart identity | [#89](https://github.com/lbise/drovx/pull/89) · [`7b9ad8b`](https://github.com/lbise/drovx/commit/7b9ad8bdf8deeee55cea3b45c42f8ea3f4052ffa) | Round 4 on current head | [In progress](https://github.com/lbise/drovx/actions/runs/51818259678/job/160198965009) |
| [#42 · SSH host nicknames](https://github.com/lbise/drovx/issues/42) | Merged | [#87](https://github.com/lbise/drovx/pull/87) · [`f096864`](https://github.com/lbise/drovx/commit/f0968648cf0d49de20e87072e93aa045ade9f7cc) | Round 1 · no findings | [Success](https://github.com/lbise/drovx/actions/runs/51781267982/job/160086830075) |
| [#24 · @file completion in chat](https://github.com/lbise/drovx/issues/24) | Hold · round 2 fixes | [#90](https://github.com/lbise/drovx/pull/90) · [`852cbda`](https://github.com/lbise/drovx/commit/852cbda209a79c7b6d4f065c1390d310b4ba721b) | Round 2 on current head | [Success](https://github.com/lbise/drovx/actions/runs/51815464897/job/160189993185) |
| [#19 · Themed shard charts](https://github.com/lbise/drovx/issues/19) | Merged | [#88](https://github.com/lbise/drovx/pull/88) · [`dedba69`](https://github.com/lbise/drovx/commit/dedba69aed8e5b81d9d82e31dfbd59793955143a) | Read-only review underway | [Success](https://github.com/lbise/drovx/actions/runs/51786108912/job/160096494536) |

## What to check

- **#45** — Keep your place on return, even with new messages below. Preserve bottom-following, Latest and Ctrl+End. New, focused chat-only change; [#64](https://github.com/lbise/drovx/pull/64) stays available for comparison. Nested views and other scroll surfaces remain separate.
- **#42** — Add, edit and clear display names without changing an SSH destination or disconnecting panes. Confirm old settings and duplicate names still route correctly.
- **#24** — Complete paths on the pane’s own machine, respect ignore rules and keep typing responsive. Check both the composer and host behavior.
- **#19** — Render line, bar and sparkline charts with hover details, light and dark themes, and a documented example.

## Local verification

- **#45:** Reproduced the jump in a failing headless test. Five focused transcript tests now pass, including a reconnect and conversation-replacement regression. The model-picker regression also passed on retry. A Rex search test timed out, then passed on its own. After rebasing onto the merged image viewer, a long-answer viewer regression surfaced. All six focused scroll and viewer checks pass with the correction. Full workspace tests and strict Clippy passed on the rebased initial PR. `a49617e` addresses all five first-round findings (delayed saves, branch changes, restyling hidden chats, interrupting Latest and widening a pane). Full workspace tests and strict Clippy passed again. Round 2 found three additional cases at first save, a forked snapshot, and partial replay. Fixed in `79ea14b`; workspace tests passed. Round 3 confirmed those cases and flagged one remaining edge case: before the first save, a restart can target the parent’s saved conversation. No live external SSH or native desktop test.
- **#42:** Workspace tests and strict Clippy passed using the canonical build path. Checked editing and clearing, duplicate-name routing, and simulated connected clients. No external SSH session.
- **#24:** Reconciled composer edits with the newly merged image viewer. Separate package tests and strict Clippy passed for the app and agent host. The combined workspace build hit local memory limits, so CI runs that check. Tested a 12,000-file tree and a simulated SSH connection, not a live SSH machine. `852cbda` addresses ignore-file safety, repository boundaries, and undo after completion. Package tests passed again. Round 2 found two more cases: nested Git exclusions and the caret position after redo. A space is still needed before @ after some punctuation.
- **#19:** Both chart rendering checks, workspace tests, and strict Clippy passed on the initial PR. Includes scripted hover checks and light and dark renders. Merged by the maintainer before review finished; checking it read-only.

## Activity · UTC

- 17:02 · #45: Round 4 on current head
- 16:58 · #45: [#89](https://github.com/lbise/drovx/pull/89) · [`7b9ad8b`](https://github.com/lbise/drovx/commit/7b9ad8bdf8deeee55cea3b45c42f8ea3f4052ffa) · Round 3 on earlier head · [In progress](https://github.com/lbise/drovx/actions/runs/51818259678/job/160198965009)
- 16:48 · #24: [Success](https://github.com/lbise/drovx/actions/runs/51815464897/job/160189993185)
- 16:41 · #24: Hold · round 2 fixes · Round 2 on current head
- 16:36 · #24: Hold · verifying fixes · [#90](https://github.com/lbise/drovx/pull/90) · [`852cbda`](https://github.com/lbise/drovx/commit/852cbda209a79c7b6d4f065c1390d310b4ba721b) · Round 1 on earlier head · [In progress](https://github.com/lbise/drovx/actions/runs/51815464897/job/160189993185)
- 16:25 · #45: [Success](https://github.com/lbise/drovx/actions/runs/51812846718/job/160181651085)
- 16:23 · #45: Hold · restart identity
- 16:19 · #45: Round 3 on current head
- 16:17 · #45: Hold · verifying round 2 fixes
- 16:15 · #45: [#89](https://github.com/lbise/drovx/pull/89) · [`79ea14b`](https://github.com/lbise/drovx/commit/79ea14ba19da48f05baf1567ddfc4823c088b1fc) · Round 2 on earlier head · [In progress](https://github.com/lbise/drovx/actions/runs/51812846718/job/160181651085)
- 15:51 · #45: [Success](https://github.com/lbise/drovx/actions/runs/51808453165/job/160167658091)
- 15:46 · #45: Hold · round 2 fixes
- 15:43 · #45: Round 2 on current head
- 15:40 · #45: Hold · verifying fixes
- 15:39 · #24: [Success](https://github.com/lbise/drovx/actions/runs/51805918752/job/160159575867)
- 15:39 · #45: [#89](https://github.com/lbise/drovx/pull/89) · [`a49617e`](https://github.com/lbise/drovx/commit/a49617ec1f220e1d827fd1a2bddcec557d8b9222) · Round 1 on earlier head · [In progress](https://github.com/lbise/drovx/actions/runs/51808453165/job/160167658091)
- 15:27 · #24: Hold · addressing review
- 15:24 · #24: Round 1 on current head
- 15:18 · #24: PR open · [#90](https://github.com/lbise/drovx/pull/90) · [`d731da0`](https://github.com/lbise/drovx/commit/d731da08122be0efe09f32e491ef824d6d6a8ca6) · Awaiting first review · [In progress](https://github.com/lbise/drovx/actions/runs/51805918752/job/160159575867)
- 15:12 · #45: [Success](https://github.com/lbise/drovx/actions/runs/51803375041/job/160151525336)
- 15:06 · #45: Hold · addressing review
- 15:02 · #45: Round 1 on current head
- 14:59 · #45: PR open · [#89](https://github.com/lbise/drovx/pull/89) · [`f600b12`](https://github.com/lbise/drovx/commit/f600b1287c115a7323849513e9cb07e5c1a22bc8) · Awaiting first review · [In progress](https://github.com/lbise/drovx/actions/runs/51803375041/job/160151525336)
- 14:17 · #24: Rebased · validating locally
- 14:17 · #45: Rebased · validating locally
- 13:48 · #19: Read-only review underway
- 13:48 · #24: Committed locally
- 13:48 · #42: Merged
- 13:48 · #45: Committed locally
- 13:48 · #24: Restarted for the updated base
- 13:48 · #45: Restarted for the updated base
- 13:42 · #19: Merged
- 12:53 · #24: Workspace checks requested
- 12:49 · #19: [Success](https://github.com/lbise/drovx/actions/runs/51786108912/job/160096494536)
- 12:37 · #19: PR open · [#88](https://github.com/lbise/drovx/pull/88) · [`dedba69`](https://github.com/lbise/drovx/commit/dedba69aed8e5b81d9d82e31dfbd59793955143a) · Awaiting first review · [In progress](https://github.com/lbise/drovx/actions/runs/51786108912/job/160096494536)
- 12:27 · #24: Focused tests requested
- 12:25 · #24: Implementation · build requested
- 12:25 · #42: Ready to merge
- 12:25 · #42: [Success](https://github.com/lbise/drovx/actions/runs/51781267982/job/160086830075)
- 12:23 · #45: Workspace checks requested
- 12:12 · #42: [In progress](https://github.com/lbise/drovx/actions/runs/51781267982/job/160086830075)
- 12:02 · #42: Round 1 · no findings
- 11:59 · #19: Workspace checks requested
- 11:58 · #42: PR open · [#87](https://github.com/lbise/drovx/pull/87) · [`f096864`](https://github.com/lbise/drovx/commit/f0968648cf0d49de20e87072e93aa045ade9f7cc) · Awaiting first review · [In progress](https://github.com/lbise/drovx/actions/runs/51781267982/job/160081047073)
- 11:56 · #19: Focused tests requested
- 11:09 · #42: Workspace checks requested
- 11:05 · #45: Focused tests requested
- 11:03 · #42: Focused tests requested
- 11:03 · #45: Confirmed scope for the replacement and restarted the session
- 11:03 · #19: Paused · build capacity
- 11:03 · #24: Paused · build capacity
- 11:02 · Prioritized #45 and started a fresh agent-transcript fix. Resumed #42 with a single compiler job. Paused #24 and #19 for build capacity.
- 10:52 · #19: Focused tests requested
- 10:51 · #19: Implementation · build requested
- 10:51 · #24: Implementation · build requested
- 10:51 · #42: Implementation · build requested
- 10:47 · Started #42, #24 and #19 in separate worktrees from [381d30f](https://github.com/lbise/drovx/commit/381d30f90730aaaad062c2972755a66418630382).
- 10:46 · Checked the open issues, current PRs, dependencies and local work. Development preflight passed.
