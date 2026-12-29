# rex-client: rex-rune's library, copied

This crate is the UI-free library of [rex-rune](https://github.com/shuv1337/rex-rune): its protocol, connection and terminal code. It was copied at `59d37c34ede864c5adce9afb396779a99c30e5fa` (0.16.5), the revision drovx used through `default-features = false` (#68, part of #67). drovx owns it from here on, so the pane worker can change in this repo. Upstream fixes no longer arrive by themselves and have to be ported by hand.

Licence: MIT, © 2026 shuv. `LICENSE` is upstream's, unchanged.

## What was copied

- `src/` and `tests/`: everything except the `ui` feature's code (`src/main.rs`, `src/app/`) and the probe binaries (`src/bin/`). `tests/private/`, which holds the UI's session-bus scripts, was also left out.
- Files that the code and tests read: `packaging/keys/release*.pub`, `resources/dev.shuv.rex-rune.desktop`, `resources/icons/*/apps/dev.shuv.rex-rune.png` and `scripts/install-desktop.sh`.
- `Cargo.toml`: upstream's non-optional dependencies, minus `unicode-segmentation` (only the UI used it). The version stays at **0.16.5**, because the library reports `CARGO_PKG_VERSION` to the Rex server as its client version and compares it in `update`.

Not copied: `build.rs` (only the probes read its variables), `vendor/`, examples, packaging and docs. Upstream's `rexrs`, `ghostty-vt` and `fontique` patches stay pinned in the workspace root `Cargo.toml`, at the same revision.

## Changes from upstream

`diff -r` against upstream's `src/` and `tests/` shows only these:

- `tests/*.rs`: `rex_rune::` became `rex_client::`.
- `src/connection.rs`: `Options` sets `name = "rex-rune"`, since clap's default is the package name. `--version` stays `rex-rune X.Y.Z`.
- `src/connection.rs`, `src/connection/clipboard.rs`, `src/connection/tests.rs`, `src/transport.rs`: record the latest received event sequence to invalidate buffered, queued and in-flight clipboard writes when the terminal loses focus or is hidden.
- #23: `src/connection.rs`, `src/connection/activity.rs` and `src/connection/report_seq.rs` track live state transitions per program record so a quick turn between UI polls or across a status read is distinguishable from a repeat. No wire change.
- #34: `src/ssh.rs` exposes SSH failure classification to the app. `src/ssh/hostkey.rs` checks the negotiated fingerprint against the scan and rechecks it before appending.
- #75: `src/connection.rs` passes optional environment overrides to the first terminal of a new session, like a tab or split. Covered in `src/connection/tests.rs`.
- #69: `src/connection.rs` and `src/terminal/search.rs` use caller-assigned query ids and report scan completeness. The pane worker keeps Find steps through copy-mode refreshes and snapshot restores and applies them after the first complete scan. Ghostty sometimes lists hits from a restored terminal’s active pages in reverse page order (including the two hits after a completed miss). The worker checks the order of the active pages using a fresh Ghostty feed without ticking through scrollback. It caches that order until the output or query changes. `TerminalStream::feed` in `src/terminal.rs` reports any grid size change in a batch: reflow requires a new complete scan, ordinary output does not. No wire change. Coverage: `src/connection/{tests,search_tests}.rs`, the terminal search and copy-mode unit tests, and the updated command in `tests/prompt_contract.rs`.
- `src/connection/download_tests.rs`: the request's argument keys are compared sorted. In this workspace, PsychoScript turns on serde_json's `preserve_order`, so keys keep their insertion order. Object order doesn't matter to the server, and the app already ran with that feature before the copy.

Log targets now start with `rex_client::` instead of `rex_rune::`.

The installer tests need `desktop-file-install` and `desktop-file-validate`: `desktop-file-utils` on Debian and Ubuntu, and on Arch.

## Porting an upstream fix

1. In a rex-rune checkout, look at what changed from the recorded revision: `git diff --binary 59d37c34ede864c5adce9afb396779a99c30e5fa <new> -- LICENSE src tests packaging/keys/release.pub packaging/keys/release-backup.pub resources/dev.shuv.rex-rune.desktop resources/icons scripts/install-desktop.sh ':!src/app' ':!src/main.rs' ':!src/bin' ':!tests/private' ':!resources/icons/README.md'`. That covers every path copied here. Also check `Cargo.toml` for dependency changes.
2. Apply the parts drovx wants here (`git apply --directory=rex-client`, or by hand), keeping the changes listed above. Rename `rex_rune::` to `rex_client::` in any new integration tests.
3. If you take a whole upstream revision, update the revision and version above, `version` in `Cargo.toml`, and the root `Cargo.toml` patches together. After a partial port, list the commits you ported here.
4. Run `cargo test --workspace --locked` and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
