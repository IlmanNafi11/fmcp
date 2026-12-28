#!/usr/bin/env python3
"""U19 evidence diff: compare two capture directories made by
u19-capture.mjs (PNG screenshots + boxes.json).

    python3 .verify/helpers/u19-diff.py BEFORE_DIR AFTER_DIR

Prints, for the shared screenshots, the changed-pixel count and bounding
box, and for the shared box states the geometry/text differences and the
className token-set differences (token order is not a change). Exit status
is 0 always: the report is evidence, the expected-difference judgement
belongs to the trail row that cites it.
"""

import json
import sys
from pathlib import Path

from PIL import Image, ImageChops

FIELDS = ("x", "y", "w", "h", "tag", "text")


def pngs(directory: Path) -> dict[str, Path]:
    return {p.name: p for p in directory.glob("*.png")}


def tokens(value: object) -> frozenset[str]:
    return frozenset(str(value or "").split())


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    before, after = Path(sys.argv[1]), Path(sys.argv[2])
    a, b = pngs(before), pngs(after)
    shared = sorted(set(a) & set(b))
    total = 0
    print(f"pair: {before.name} -> {after.name}")
    print(
        f"pngs: shared {len(shared)}, only-before {len(set(a) - set(b))}, "
        f"only-after {len(set(b) - set(a))}"
    )
    for name in shared:
        diff = ImageChops.difference(
            Image.open(a[name]).convert("RGB"), Image.open(b[name]).convert("RGB")
        )
        changed = sum(1 for px in diff.getdata() if px != (0, 0, 0))
        total += changed
        bbox = diff.getbbox()
        if changed:
            print(f"  {name}: {changed} changed px, bbox {bbox}")
        else:
            print(f"  {name}: 0 changed px")
    print(f"png total: {total} changed px across {len(shared)} shared screenshots")

    boxes_a = json.loads((before / "boxes.json").read_text())
    boxes_b = json.loads((after / "boxes.json").read_text())
    states = sorted(set(boxes_a) & set(boxes_b))
    geometry: list[str] = []
    class_tokens: list[str] = []
    for state in states:
        for slot in sorted(set(boxes_a[state]) | set(boxes_b[state])):
            va, vb = boxes_a[state].get(slot), boxes_b[state].get(slot)
            if va == vb:
                continue
            if va is None or vb is None:
                geometry.append(f"{state}.{slot}: {va} -> {vb}")
                continue
            for field in FIELDS:
                if va.get(field) != vb.get(field):
                    geometry.append(
                        f"{state}.{slot}.{field}: {va.get(field)!r} -> {vb.get(field)!r}"
                    )
            if tokens(va.get("cls")) != tokens(vb.get("cls")):
                class_tokens.append(
                    f"{state}.{slot}: lost {sorted(tokens(va.get('cls')) - tokens(vb.get('cls')))} "
                    f"gained {sorted(tokens(vb.get('cls')) - tokens(va.get('cls')))}"
                )
    print(
        f"boxes: shared states {len(states)}, new states {sorted(set(boxes_b) - set(boxes_a))}, "
        f"geometry/text diffs {len(geometry)}, class-token-set diffs {len(class_tokens)}"
    )
    for line in geometry:
        print(f"  GEOM {line}")
    for line in class_tokens:
        print(f"  CLS {line}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
