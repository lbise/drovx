#!/usr/bin/env bash
# Builds drovx for release and installs it beside the earlier installs:
#   ~/.local/opt/drovx/<build>/{drovx,drovx-agent-host}  (<build>: git describe, e.g. v0.1.0-3-gabc1234)
#   ~/.local/bin/drovx -> that folder's drovx
# Each build gets its own folder, so a running drovx keeps its files, and going back is
# re-pointing the link: ln -sfn ~/.local/opt/drovx/<older>/drovx ~/.local/bin/drovx
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

build=$(git describe --tags --always --dirty)
export DROVX_BUILD="$build"
native=$(rustc --print host-tuple)
host_target=x86_64-unknown-linux-musl
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target}

cargo build --release -p drovx-agent-host --target "$host_target"
cargo build --release -p drovx --target "$native"

dest="$HOME/.local/opt/drovx/$build"
mkdir -p "$dest" "$HOME/.local/bin"
for src in "$CARGO_TARGET_DIR/$host_target/release/drovx-agent-host" "$CARGO_TARGET_DIR/$native/release/drovx"; do
    bin=${src##*/}
    # Copy then rename: a rebuild of the same build must not write into a running binary.
    cp "$src" "$dest/.$bin.new"
    mv -f "$dest/.$bin.new" "$dest/$bin"
done
ln -sfn "$dest/drovx" "$HOME/.local/bin/drovx"

# An app launcher entry (walker, wofi, ...), on the link so it follows the current build.
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$apps"
cat > "$apps/drovx.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=drovx
Comment=Agent-written UI
Exec=$HOME/.local/bin/drovx
Icon=applications-development
Terminal=false
Categories=Development;
EOF

echo "installed $("$HOME/.local/bin/drovx" --version) in $dest"
