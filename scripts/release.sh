#!/usr/bin/env bash
# Cuts a release from main: the next version from the Conventional Commits since the last tag
# (git-cliff; or the version given), the workspace version bumped, CHANGELOG.md regenerated,
# committed as `chore(release): vX.Y.Z` and tagged. Pushes when you say so.
#   scripts/release.sh            # version from the commits
#   scripts/release.sh 0.3.0      # this version
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

command -v git-cliff >/dev/null || { echo "needs git-cliff: cargo install git-cliff --locked" >&2; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo "the tree has changes; commit or stash them first" >&2; exit 1; }
[ "$(git branch --show-current)" = main ] || { echo "release from main" >&2; exit 1; }

version=${1:-$(git cliff --bumped-version)}
version=${version#v}
git rev-parse -q --verify "refs/tags/v$version" >/dev/null && { echo "v$version is already tagged" >&2; exit 1; }

# The one version, in the root Cargo.toml's [workspace.package].
python3 - "$version" <<'EOF'
import re, sys
p = "Cargo.toml"
s = open(p).read()
s, n = re.subn(r'(\[workspace\.package\]\n(?:#.*\n)*version = )"[^"]*"', rf'\1"{sys.argv[1]}"', s)
assert n == 1, "no version in [workspace.package]"
open(p, "w").write(s)
EOF
cargo update --workspace --offline -q   # Cargo.lock's own versions

git cliff --tag "v$version" -o CHANGELOG.md
git add Cargo.toml Cargo.lock CHANGELOG.md
git commit -q -m "chore(release): v$version"
git tag -a "v$version" -m "drovx v$version"
echo "tagged v$version:"
git cliff --latest --strip all

read -rp "push main and v$version to origin? [y/N] " yes
if [ "$yes" = y ]; then
    git push origin main "v$version"
else
    echo "not pushed: git push origin main v$version"
fi
