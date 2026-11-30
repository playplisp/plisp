"""Write art.scad, the printed ink of the calc board's two sides, from silk-art.json (the approved art, 2026-11-25).

    uv run --frozen --project hw python hw/enclosure/ink/make.py           # write it, then run ../board3d.py
    uv run --frozen --project hw python hw/enclosure/ink/make.py --check   # the gate: is it current, and is it true?

calc.scad includes art.scad, so board3d.py, the site and KiCad get the ink from calc.scad, as everything else. The check also
fails when a label in the art is not calc.scad's legend (board3d.json), or when place.py turns other switches than the art's.
The back's chip labels wait until the chips are placed (silk-art.json, back.chips).
"""

import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
SIDES = {"front": ["ink"], "back": ["parts", "spec", "boxes", "under_cell"]}


def rings(d: str) -> list[list[tuple[float, float]]]:
    """Each closed ring, to 0.01 mm, with y up (the art has y = minus the height)."""
    out = []
    for body in re.findall(r"M([^Mz]*)z", d):
        pts = []
        for pair in body.split("L"):
            x, y = (float(v) for v in pair.split(","))
            p = (round(x, 2), round(0.0 - y, 2))
            if not pts or p != pts[-1]:
                pts.append(p)
        if pts[0] == pts[-1]:
            pts.pop()
        if len(pts) > 2:
            out.append(pts)
    return out


def module(name: str, groups: list[str]) -> str:
    polys = []
    for d in groups:
        rs = rings(d)
        pts = ",".join(f"[{x:g},{y:g}]" for r in rs for x, y in r)
        at, idx = 0, []
        for r in rs:
            idx.append("[" + ",".join(str(i) for i in range(at, at + len(r))) + "]")
            at += len(r)
        polys.append(f"    polygon([{pts}],\n      [{','.join(idx)}]);\n")
    return f"module {name}() {{\n{''.join(polys)}}}\n"


def make() -> str:
    art = json.loads((HERE / "silk-art.json").read_text(encoding="utf-8"))
    return ("// status: draft\n// The ink of the calc board, made from silk-art.json by make.py; do not edit.\n" +
            "".join(module(f"ink_{side}", [art[side][g] for g in groups]) for side, groups in SIDES.items()))


def faults() -> list[str]:
    out = []
    labels = json.loads((HERE / "labels.json").read_text(encoding="utf-8"))
    keys = json.loads((HERE.parent / "board3d.json").read_text(encoding="utf-8"))["keys"]
    want = {k["cap"]: [k["cap"], k["shift"]] for k in keys}
    for cap in sorted(want.keys() | labels.keys()):
        if want.get(cap) != labels.get(cap):
            out.append(f"key {cap}: calc.scad says {want.get(cap)}, the ink says {labels.get(cap)}")
    turned = json.loads((HERE / "rotated-keys.json").read_text(encoding="utf-8"))
    place = (HERE.parents[1] / "calc-board" / "place.py").read_text(encoding="utf-8")
    if "rotated-keys.json" not in place:
        out.append("place.py does not read rotated-keys.json")
    if len(turned) != len(set(turned)) or not set(turned) <= want.keys():
        out.append("rotated-keys.json names a key that is not on the board")
    return out


def main() -> int:
    text, f = make(), HERE / "art.scad"
    if "--check" not in sys.argv[1:]:
        f.write_text(text, encoding="utf-8", newline="\n")
        print(f"wrote {f}")
        return 0
    bad = faults()
    if not f.exists() or f.read_text(encoding="utf-8") != text:
        bad.append("art.scad is not what silk-art.json gives: run hw/enclosure/ink/make.py")
    for b in bad:
        print(f"ink: {b}")
    print(f"ink: {len(bad)} faults")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
