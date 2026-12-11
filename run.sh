#!/usr/bin/env bash
# The development build, beside the installed drovx (scripts/install.sh): its own settings, kit,
# logs and drafts in $DROVX_HOME, so it does not touch the installed one's.
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export DROVX_HOME="${DROVX_HOME:-$HOME/.local/state/drovx-dev}"
cargo build -p drovx-agent-host && cargo run -p drovx -- "$@"
