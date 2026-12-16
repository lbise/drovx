## Commits and releases

Commit messages are [Conventional Commits](https://www.conventionalcommits.org): `type(scope): summary`, with type `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci` or `chore`, and the area as scope (`chat`, `rex`, `agent-host`, `kit`, `settings`, ...), e.g. `feat(chat): conversation menu (new, resume, fork, compact)`. A breaking change gets a `!` (`feat(agent-host)!: ...`) or a `BREAKING CHANGE:` footer. `CHANGELOG.md` and the version come from them (`cliff.toml`); do not edit either by hand.

- `scripts/install.sh`: release build into `~/.local/opt/drovx/<git describe>/`, `~/.local/bin/drovx` pointed at it. Leo runs this drovx day to day.
- `run.sh`: the development build, with its own config and state (`DROVX_HOME=~/.local/state/drovx-dev`); it shares the Rex server and agent sockets with the installed one.
- `scripts/release.sh [version]`: bumps the workspace version (`[workspace.package]`), regenerates `CHANGELOG.md`, commits `chore(release): vX.Y.Z` and tags it. Only Leo pushes.
- drovx and the agent host from different builds can meet on one Rex server: a change to what they say to each other must keep working with the other side's last release, or change the protocol version they agree on.

## Agent skills

### Issue tracker

GitHub Issues on lbise/drovx, through the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

The five default labels: needs-triage, needs-info, ready-for-agent, ready-for-human, wontfix. See `docs/agents/triage-labels.md`.

### Batch planning

Factory commands are operator-only. Do not invoke them automatically. `/skill:plan-batch` proposes work without dispatching it. See `docs/agents/workflow.md` for priorities, capacity and verification. Workers stay on their assigned ticket: no dispatch, merge, push or release.

### Domain docs

Single-context: `CONTEXT.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.
