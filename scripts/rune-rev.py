"""Print the upstream Rune pin, failing if Cargo resolved a fork or mixed revisions."""
import re
import tomllib
from pathlib import Path

root = Path(__file__).resolve().parents[1]
manifest = tomllib.loads((root / "Cargo.toml").read_text())
packages = tomllib.loads((root / "Cargo.lock").read_text())["package"]
repo = "https://github.com/anomalyco/rune.git"
rev = manifest["workspace"]["dependencies"]["rune"]["rev"]
if not re.fullmatch("[0-9a-f]{40}", rev):
    raise SystemExit("Pin Rune to a full upstream commit SHA")

source = f"git+{repo}?rev={rev}#{rev}"
for package in packages:
    name = package["name"]
    actual = package.get("source", "")
    is_rune = name == "rune" or (name.startswith("rune-") and name != "rune-spike")
    if (is_rune or repo in actual) and actual != source:
        raise SystemExit(f"{name}: expected {source}, got {actual}")

locked = {p["name"] for p in packages if p.get("source") == source}
for name, patch in manifest["patch"]["crates-io"].items():
    if patch.get("git") == repo and name not in locked:
        raise SystemExit(f"{name}: unused Rune registry patch")

print(rev)
