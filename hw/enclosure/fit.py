"""Nothing in calc.scad's two shells shares space with another thing: the two halves, the board and its parts, the keys
up and pressed; and the printed one-piece keypad (keypad-web.scad) against the front shell, up and pressed, as the Library prints
them (fdm_fit 0.05) and at the mould's size (0). The gate runs this file.

    uv run --frozen --project hw python hw/enclosure/fit.py
"""

import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np

import pull

MAX = 0.02   # mm3: rounding where two faces touch


def volume(tris):
    return abs(float(np.einsum("ij,ij->i", tris[:, 0], np.cross(tris[:, 1], tris[:, 2])).sum() / 6))


def main() -> int:
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        for unit in ("SH", "CS"):
            jobs = [(part, "calc.scad", ["-D", f'part="{part}"']) for part in ("clash_halves", "clash_inside", "clash_keys")]
            # the keypad's web once stood on the middle posts' gussets (the maintainer's first print, 2026-11-30): never again
            jobs += [(f"keypad {o} fdm_fit {f}", "keypad-web.scad", ["-D", f'out="{o}"', "-D", f"fdm_fit={f}"]) for o in ("x_top", "x_press") for f in (0, 0.05)]
            jobs += [(f"key jig {o}", "key-jig.scad", ["-D", f'part_jig="{o}"']) for o in ("x_nest", "x_tamp")]   # the keypad press (2026-12-02)
            for part, src, defs in jobs:
                out = Path(tmp) / f"{unit}-{part.replace(' ', '-')}.stl"
                run = subprocess.run([str(pull.find_tool("openscad")), "--backend=Manifold", "--hardwarnings", "-D", f'unit="{unit}"', *defs, "-o", str(out), str(pull.HERE / src)], capture_output=True, text=True)
                empty = "Current top level object is empty" in run.stderr + run.stdout
                if not out.exists() and not empty:
                    print(f"{unit} {part}: OpenSCAD failed\n{run.stderr}")
                    ok = False
                    continue
                t = pull.load(out) if not empty else np.zeros((0, 3, 3))
                v = volume(t) if len(t) else 0.0
                print(f"{unit} {part}: {v:.3f} mm3 shared")
                if v > MAX:
                    ok = False
                    m = t.mean(axis=1)
                    for x, y, z in sorted({tuple(np.round(p / 3) * 3) for p in m})[:12]:
                        print(f"  near x {x:.0f} y {y:.0f} z {z:.0f}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
