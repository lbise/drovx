#!/usr/bin/env bash
# Real rsync, with a local stand-in for the SSH connection. No server or Rust needed.
set -euo pipefail
preview=$(realpath "$(dirname "$0")/drovx-dev")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp" PATH="$tmp:$PATH" DROVX_DEV_HOST=test-server
cd "$tmp"
repo=gitrepo/drovx
cache=$HOME/.cache/drovx-preview
mkdir -p "$repo"/{app,target,.git}
printf '%s\n' '#!/bin/bash' 'while [[ $1 == -o ]]; do shift 2; done' \
    '[[ $1 == test-server ]] || exit 1' 'shift; exec "$@"' >ssh
printf '%s\n' '#!/bin/bash' 'echo "$DROVX_HOME $XDG_DATA_HOME $CARGO_TARGET_DIR $*" >ran' >"$repo/run.sh"
chmod +x ssh "$repo/run.sh"
echo old >"$repo/app/example"
touch "$repo/app/.env" "$repo/app/deleted"
"$preview" --sync
[[ ! -e ran && ! -e $cache/src/.git && ! -e $cache/src/target && ! -e $cache/src/app/.env ]]
mkdir "$cache/target"
touch "$cache/target/keep"
rm "$repo/app/deleted"
echo new >"$repo/app/example"
touch -r "$cache/src/app/example" "$repo/app/example"
"$preview" --version
cmp "$repo/app/example" "$cache/src/app/example"
[[ ! -e $cache/src/app/deleted && -e $cache/target/keep ]]
state=$HOME/.local/state/drovx-preview
[[ $(<ran) == "$state $state/data $cache/target --version" ]]
rm ran
if DROVX_DEV_HOST=offline "$preview" 2>/dev/null; then exit 1; fi
[[ ! -e ran ]]
touch "$cache/src/.git"
if "$preview" --sync 2>/dev/null; then exit 1; fi
rm "$cache/src/.git"
mv "$cache/src" "$cache/original"
ln -s "$cache/original" "$cache/src"
if "$preview" --sync 2>/dev/null; then exit 1; fi
echo 'Preview checks passed.'
