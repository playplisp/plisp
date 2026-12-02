"""The printed shell, keypad and key fit coupon need no support on a 0.4 mm printer (the maintainer, 2026-11-25). The gate runs this file.

    uv run --frozen --project hw python hw/enclosure/print_check.py

As each part lies on the bed, no face hangs out more than MAX_LEAN degrees from upright, but for: the round edge at the bed (the first
EDGE mm), and the roof of each screw head's recess, which is bridges of one layer. PrusaSlicer's own answer is not in the gate.
"""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np

import pull

MAX_LEAN, EDGE, MAX_AREA = 45.5, 1.0, 0.2   # degrees, mm, mm2 (specks)
BRIDGE_Z, BRIDGE_AREA = (1.6, 1.8, 2.0), 10.5   # a screw head's recess: where its bridges are, and mm2 of them at most


def main() -> int:
    holes = json.loads((pull.HERE / "board3d.json").read_text(encoding="utf-8"))["board"]["holes"]
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        # the Library's printed front (fdm_fit 0.05), the one-piece keypad and the key fit coupon, as they print too (2026-11-30)
        jobs = [(part, "calc.scad", ["-D", f'part="{part}"']) for part in ("top", "bottom", "nut_test")]
        jobs += [(f"top {u} fdm_fit 0.05", "calc.scad", ["-D", f'unit="{u}"', "-D", 'part="top"', "-D", "fdm_fit=0.05"]) for u in ("CS", "SH")]
        # the Library's printed back and front, with the seam's reveal and the bed chamfers (fdm_edges, 2026-12-02)
        jobs += [(f"{p} {u} fdm_edges", "calc.scad", ["-D", f'unit="{u}"', "-D", f'part="{p}"', "-D", "fdm_fit=0.05", "-D", "fdm_edges=true"]) for u in ("CS", "SH") for p in ("top", "bottom")]
        jobs += [("key jig nest", "key-jig.scad", ["-D", 'part_jig="nest"']), ("key jig tamp", "key-jig.scad", ["-D", 'part_jig="tamp"'])]
        jobs += [("keypad", "keypad-web.scad", ["-D", "fdm_fit=0.05"]),
                 ("coupon plate", "fit-coupon.scad", ["-D", 'view="plate"']), ("coupon tabs", "fit-coupon.scad", ["-D", 'view="tabs"'])]
        for part, src, defs in jobs:
            out = Path(tmp) / f"{part.replace(' ', '-')}.stl"
            subprocess.run([str(pull.find_tool("openscad")), "--backend=Manifold", "--hardwarnings", "-D", 'unit="CS"', *defs, "--export-format", "binstl", "-o", str(out), str(pull.HERE / src)], check=True, capture_output=True)
            t = pull.load(out)
            n = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])
            size = np.linalg.norm(n, axis=1)
            c, z0 = t.mean(axis=1), t[:, :, 2].min()
            bad = (size > 1e-9) & (n[:, 2] < -size * np.sin(np.radians(MAX_LEAN))) & (c[:, 2] > z0 + (EDGE if part == "bottom" else 0.35))
            if part.startswith("bottom"):
                for x, y, _ in holes:
                    roof = bad & (np.hypot(c[:, 0] - x, c[:, 1] - y) < 2.2) & np.any([np.abs(c[:, 2] - z) < 0.03 for z in BRIDGE_Z], axis=0)
                    if size[roof].sum() / 2 <= BRIDGE_AREA:
                        bad &= ~roof
            area = float(size[bad].sum() / 2)
            print(f"{part}: {len(t)} triangles, {area:.2f} mm2 hang out more than {MAX_LEAN} degrees")
            for s, p in sorted(zip(size[bad], c[bad]), key=lambda q: -q[0])[:8] if area > MAX_AREA else []:
                print(f"  {s / 2:.2f} mm2 at x {p[0]:.1f} y {p[1]:.1f} z {p[2] - z0:.2f}")
            ok &= len(t) > 100 and area <= MAX_AREA
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
