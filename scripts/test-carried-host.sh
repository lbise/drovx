#!/usr/bin/env bash
# Check what the real build scripts put beside drovx, without touching the installed app.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export HOME="$tmp" XDG_DATA_HOME="$tmp/data" DROVX_HOME="$tmp/dev"

check() {
    local host="$1/drovx-agent-host" elf version
    elf=$(LC_ALL=C readelf -l -d "$host")
    if [[ $elf == *INTERP* || $elf == *NEEDED* ]]; then
        echo "$host is dynamically linked" >&2
        exit 1
    fi
    version=$("$1/drovx" --version)
    [[ $("$host" --version) == "drovx-agent-host ${version#drovx }" ]]
}

export CARGO_BUILD_TARGET
CARGO_BUILD_TARGET=$(rustc --print host-tuple)
scripts/install.sh
installed=$(readlink -f "$HOME/.local/bin/drovx")
check "${installed%/*}"
./run.sh --version
# Native tests must not replace the host a running dev app will copy to a remote.
cargo test -p drovx-agent-host --test host --no-run
check "${CARGO_TARGET_DIR:-target}/drovx-dev"
