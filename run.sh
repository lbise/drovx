#!/usr/bin/env bash
# The development build, beside the installed drovx (scripts/install.sh): its own settings, kit,
# logs and drafts in $DROVX_HOME, so it does not touch the installed one's. It installs its agent
# host over the installed one's (one copy per machine: ~/.local/share/drovx), so its build name
# carries a hash of the host's sources: a changed host is installed again.
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export DROVX_HOME="${DROVX_HOME:-$HOME/.local/state/drovx-dev}"
export DROVX_BUILD="dev-$(cat agent-host/Cargo.toml agent-host/src/*.rs agent-host/src/*.js | sha256sum | cut -c1-12)"
cargo build -p drovx-agent-host && cargo run -p drovx -- "$@"
