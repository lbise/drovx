#!/usr/bin/env python3
"""Builds phosphor-<weight>.txt (one `name<TAB>svg body` line per icon:
<path> elements, viewBox 0 0 256 256, filled in the current colour) from @phosphor-icons/core.

    curl -sL https://registry.npmjs.org/@phosphor-icons/core/-/core-2.1.1.tgz | tar xz -C /tmp
    python3 app/icons/gen.py /tmp/package
"""
import pathlib, re, sys

src = pathlib.Path(sys.argv[1]) / "assets"
out = pathlib.Path(__file__).parent
for weight in ["regular", "light", "bold", "fill"]:
    lines = []
    for svg in sorted((src / weight).glob("*.svg")):
        name = svg.stem if weight == "regular" else svg.stem.removesuffix(f"-{weight}")
        inner = re.fullmatch(r'<svg [^>]*>(.*)</svg>\s*', svg.read_text(), re.S).group(1)
        assert re.fullmatch(r'(<path d="[^"]+"/>)+', inner), svg
        lines.append(f"{name}\t{inner}")
    (out / f"phosphor-{weight}.txt").write_text("\n".join(lines) + "\n")
    print(weight, len(lines))
