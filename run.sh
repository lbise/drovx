#!/usr/bin/env bash
# The development build, beside the installed drovx (scripts/install.sh): its own settings, kit,
# logs and drafts in $DROVX_HOME, so it does not touch the installed one's. It installs its agent
# host over the installed one's (one copy per machine: ~/.local/share/drovx), so its build name
# carries a hash of the host's target and sources: a changed host is installed again.
set -eo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export DROVX_HOME="${DROVX_HOME:-$HOME/.local/state/drovx-dev}"
native=$(rustc --print host-tuple)
host_target=x86_64-unknown-linux-musl
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target}
hash=$({ echo "$host_target"; cat agent-host/Cargo.toml agent-host/src/*.rs agent-host/src/*.js; } | sha256sum | cut -c1-12)
export DROVX_BUILD="dev-$hash"
cargo build -p drovx-agent-host --target "$host_target"
cargo build -p drovx --target "$native"

# Cargo can replace debug/drovx-agent-host with a native test build while this app is open.
dev="$CARGO_TARGET_DIR/drovx-dev"
mkdir -p "$dev"
ln -f "$CARGO_TARGET_DIR/$host_target/debug/drovx-agent-host" "$CARGO_TARGET_DIR/$native/debug/drovx" "$dev/"
exec "$dev/drovx" "$@"
