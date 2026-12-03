"""Will the test cradle tip over when the operator uses it? (the maintainer, 2026-11-30: "it looks like it'll topple over when someone
tries to use it.")

It renders the base, the arm (shut), the nest and the unit from test-cradle.scad, weighs each (printed PLA: 3 walls and 20 %
infill), and finds the whole rig's centre of mass, twice: with the ballast pocket empty and with it full of steel BBs. Then,
for a push at the top of the arm's handle in each horizontal direction, the force that would lift the rig off its far feet.
A rig screwed to the bench (the default, the maintainer 2026-12-03) cannot tip, so the pushes are printed for information: a
free-standing rig, even with the pocket full, tips below PUSH_MIN newtons (a firm push on the handle with one hand), and
the operator's other hand on the thumb rest holds it. The check fails only if the rig, empty or full, cannot stand on its
feet under its own weight, or a press on the arm's tail lands outside the feet.

    python hw/factory/test-cradle/tip_check.py            # the check
"""
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
import trimesh

HERE = Path(__file__).resolve().parent
PLA = 1.24e-3             # g/mm3 (every rig part prints in PLA)
BBS = 7.85e-3 * 0.60      # g/mm3: 4.5 mm steel BBs poured loose fill about 60 % of a box
WALL = 1.35               # mm: 3 perimeters of 0.45
INFILL = 0.20
UNIT_G = 95.0             # the bare unit with its cell [E]: weighed on the first build
PUSH_MIN = 10.0           # N, in every horizontal direction, at the top of the handle
G = 9.81
HINGE_UZ = (120.469, -24.2)   # the shoulder J1 = (head_u + 4, pivot_z) for the bare form (the openscad echo); the arm is one part for both forms


def stl(defines: dict, out: Path) -> trimesh.Trimesh:
    args = ["openscad", "-q", "-o", str(out)]
    for k, v in defines.items():
        args += ["-D", f"{k}={v}"]
    subprocess.run(args + [str(HERE / "test-cradle.scad")], check=True)
    return trimesh.load(out)


def printed(m: trimesh.Trimesh) -> tuple:
    shell = min(m.volume, m.area * WALL)
    return (shell + INFILL * (m.volume - shell)) * PLA, m.center_mass


def scad_value(name: str) -> list:
    import re
    t = (HERE / "test-cradle.scad").read_text()
    return [float(x) for x in re.findall(r"[-\d.]+", re.search(rf"^{name} = \[?([^;\]]+)", t, re.M).group(1))]


def main() -> int:
    form = "bare"
    with tempfile.TemporaryDirectory() as d:
        d = Path(d)
        f = f'"{form}"'
        parts = {
            "base": printed(stl({"form": f, "view": '"base"'}, d / "b.stl")),
            "arm": printed(stl({"view": '"arm_at"', "arm_a": 0}, d / "a.stl")),
            "nest": printed(stl({"form": f, "view": '"piece"', "piece": '"nest"'}, d / "n.stl")),
        }
        ghost = stl({"form": f, "view": '"ghost"'}, d / "g.stl")
        arm = trimesh.load(d / "a.stl")
    parts["unit"] = (UNIT_G, ghost.center_mass)
    plinth, y0 = scad_value("plinth"), scad_value("plinth_y0")[0]
    bal, bal_y0, bal_floor = scad_value("bal"), scad_value("bal_y0")[0], scad_value("bal_floor")[0]
    lid_t, r = scad_value("lid_t")[0], scad_value("bal_r")[0]
    fill = ((bal[0] * bal[1] - (4 - np.pi) * r * r) * (plinth[2] - lid_t - bal_floor))
    bbs = (fill * BBS, np.array([0, bal_y0 + bal[1] / 2, (bal_floor + plinth[2] - lid_t) / 2]))
    for name, (m, c) in parts.items():
        print(f"  {name:8s} {m:6.0f} g at {np.round(c, 1)}")
    print(f"  ballast  {bbs[0]:6.0f} g of steel BBs when full ({fill / 1000:.0f} cm3)")
    fx = plinth[0] / 2 - 14
    yf, yr = y0 + 14, y0 + plinth[1] - 8     # the feet: 14 mm in from the sides and the front, 8 from the back
    ok = True
    for label, ps in [("empty", parts), ("full", {**parts, "ballast": bbs})]:
        mass = sum(m for m, _ in ps.values())
        com = sum(m * np.asarray(c) for m, c in ps.values()) / mass
        print(f"tip_check.py: pocket {label}: {mass:.0f} g, centre of mass {np.round(com, 1)}; feet x ±{fx:.0f}, y {yf:.0f} to {yr:.0f}")
        ok &= report(label, mass, com, arm, yf, yr, fx)
    print("  screwed to the bench (the default): cannot tip")
    print(f"tip_check.py: {'ok' if ok else 'FAIL'}")
    return 0 if ok else 1


def report(label, mass, com, arm, yf, yr, fx) -> bool:
    w = mass / 1000 * G
    def tips_at(p, d):
        """The force (N) along unit vector d, applied at p, that lifts the rig off its front or back feet; inf if never."""
        out = []
        tf = (p[1] - yf) * d[2] - p[2] * d[1]          # about the front feet: positive turns the rig forward
        if tf > 0:
            out.append(w * (com[1] - yf) / tf)
        tb = (p[1] - yr) * d[2] - p[2] * d[1]          # about the back feet: negative turns it backward
        if tb < 0:
            out.append(w * (yr - com[1]) / -tb)
        return min(out) if out else float("inf")

    hinge = np.array([0.0, *scad_hinge()])
    handle = np.array([0.0, arm.bounds[0][1] + 8, arm.bounds[1][2]])   # the handle's top, at the front of the arm
    r = handle - hinge
    close = np.array([0.0, -r[2], r[1]]) / np.linalg.norm(r[1:])
    close = close if close[2] < 0 else -close                         # closing: forward and down
    tail = np.array([0.0, arm.bounds[1][1] - 5, 0.0])
    ok = True
    f = tips_at(handle, close)
    print(f"  closing: a push on the handle, forward and down, tips at {f:5.1f} N (a firm push is {PUSH_MIN:.0f}: "
          f"{'free-standing is fine' if f >= PUSH_MIN else 'screw it down or hold the thumb rest'})")
    inside = yf < tail[1] < yr
    print(f"  opening: a press down on the tail at y = {tail[1]:.0f} mm: {'inside the feet, cannot tip' if inside else 'OUTSIDE THE FEET'}")
    ok &= inside
    stands = yf < com[1] < yr and abs(com[0]) < fx
    print(f"  standing: centre of mass {'inside' if stands else 'OUTSIDE'} the feet")
    ok &= stands
    for lab, d in [("toward the operator", (0, -1, 0)), ("away", (0, 1, 0))]:
        print(f"  a bump at the handle's top, {lab:19s}: tips at {tips_at(handle, np.array(d, float)):5.1f} N (for information)")
    side = w * fx / handle[2]
    print(f"  a bump at the handle's top, sideways           : tips at {side:5.1f} N (for information)")
    return ok


def scad_hinge() -> tuple:
    """The hinge in the desk frame: to_desk() is translate([0, 0, u0]) rotate([90 - lean, 0, 0])."""
    import math
    t = (HERE / "test-cradle.scad").read_text()
    import re
    lean = float(re.search(r"^lean = ([\d.]+)", t, re.M).group(1))
    u0 = float(re.search(r"^u0 = ([\d.]+)", t, re.M).group(1))
    a = math.radians(90 - lean)
    u, z = HINGE_UZ
    return (u * math.cos(a) - z * math.sin(a), u0 + u * math.sin(a) + z * math.cos(a))


if __name__ == "__main__":
    sys.exit(main())
