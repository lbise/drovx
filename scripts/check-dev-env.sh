#!/usr/bin/env bash
# Probe the worker's inherited environment. Never fetch a missing toolchain.
set -u
export RUSTUP_AUTO_INSTALL=0
status=0

check() {
    local tool=$1 expected=$2 pattern=$3 actual
    shift 3
    if ! actual=$("$tool" "$@" 2>&1) || ! [[ $actual =~ $pattern ]]; then
        printf 'FAIL %s: need %s; got %s\n' "$tool" "$expected" "$actual" >&2
        status=1
    else
        printf '%s: %s\n' "$tool" "$actual"
    fi
}

check rustc '1.99+' '^rustc 1\.(99|[1-9][0-9]{2,})\.' --version
check cargo '1.99+' '^cargo 1\.(99|[1-9][0-9]{2,})\.' --version
check cargo 'Clippy' '^clippy ' clippy --version
check zig '0.17.x' '^0\.17\.' version
# rex-client's installer tests (rex-client/UPSTREAM.md).
check desktop-file-install 'desktop-file-utils' '^desktop-file-install ' --version
exit "$status"
