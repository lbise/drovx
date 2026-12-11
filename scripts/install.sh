#!/usr/bin/env bash
# Builds drovx for release and installs it beside the earlier installs:
#   ~/.local/opt/drovx/<version>-<build>/{drovx,drovx-agent-host}
#   ~/.local/bin/drovx -> that folder's drovx
# Each build gets its own folder, so a running drovx keeps its files, and going back is
# re-pointing the link: ln -sfn ~/.local/opt/drovx/<older>/drovx ~/.local/bin/drovx
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

build=$(git describe --tags --always --dirty)
version=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "drovx"))')

DROVX_BUILD="$build" cargo build --release -p drovx -p drovx-agent-host

dest="$HOME/.local/opt/drovx/$version-$build"
mkdir -p "$dest" "$HOME/.local/bin"
for bin in drovx drovx-agent-host; do
    # Copy then rename: a rebuild of the same build must not write into a running binary.
    cp target/release/$bin "$dest/.$bin.new"
    mv -f "$dest/.$bin.new" "$dest/$bin"
done
ln -sfn "$dest/drovx" "$HOME/.local/bin/drovx"

echo "installed $("$HOME/.local/bin/drovx" --version) in $dest"
