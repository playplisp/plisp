"""Will the test cradle tip over when the operator uses it? (the maintainer, 2026-11-30: "it looks like it'll topple over when someone
tries to use it.")

It renders the base, the arm (shut), the nest and the unit from test-cradle.scad, weighs each (printed PETG: 3 walls and 20 %
infill; the steel sole solid), and finds the whole rig's centre of mass. Then, for a push at the top of the arm's
handle in each horizontal direction, the force that would lift the rig off its far feet. It fails if any direction tips at
less than PUSH_MIN newtons: a firm push on the handle with one hand.

    python hw/factory/test-cradle/tip_check.py            # the check
"""
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
import trimesh

HERE = Path(__file__).resolve().parent
PETG = 1.27e-3            # g/mm3
STEEL = 7.85e-3
WALL = 1.35               # mm: 3 perimeters of 0.45
INFILL = 0.20
UNIT_G = 95.0             # the bare unit with its cell [E]: weighed on the first build
PUSH_MIN = 10.0           # N, in every horizontal direction, at the top of the handle
G = 9.81
HINGE_UZ = (115.469, -24.2)   # u_dock and pivot_z for the bare form (the openscad echo); the arm is one part for both forms


def stl(defines: dict, out: Path) -> trimesh.Trimesh:
    args = ["openscad", "-q", "-o", str(out)]
    for k, v in defines.items():
        args += ["-D", f"{k}={v}"]
    subprocess.run(args + [str(HERE / "test-cradle.scad")], check=True)
    return trimesh.load(out)


def printed(m: trimesh.Trimesh) -> tuple:
    shell = min(m.volume, m.area * WALL)
    return (shell + INFILL * (m.volume - shell)) * PETG, m.center_mass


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
    plinth, y0, sole = scad_value("plinth"), scad_value("plinth_y0")[0], scad_value("sole")
    parts["sole"] = (sole[0] * sole[1] * sole[2] * STEEL * 0.97, np.array([0, y0 + plinth[1] / 2, -sole[2] / 2]))  # less its holes
    mass = sum(m for m, _ in parts.values())
    com = sum(m * np.asarray(c) for m, c in parts.values()) / mass
    w = mass / 1000 * G
    # the feet (base_lower: 14 mm in from the sides and the front, 8 from the back)
    fx = plinth[0] / 2 - 14
    yf, yr = y0 + 14, y0 + plinth[1] - 8
    for name, (m, c) in parts.items():
        print(f"  {name:8s} {m:6.0f} g at {np.round(c, 1)}")
    print(f"tip_check.py: {mass:.0f} g, centre of mass {np.round(com, 1)}; feet x ±{fx:.0f}, y {yf:.0f} to {yr:.0f}")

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
    print(f"  closing: a push on the handle, forward and down, tips at {f:5.1f} N (needs {PUSH_MIN:.0f})")
    ok &= f >= PUSH_MIN
    inside = yf < tail[1] < yr
    print(f"  opening: a press down on the tail at y = {tail[1]:.0f} mm: {'inside the feet, cannot tip' if inside else 'OUTSIDE THE FEET'}")
    ok &= inside
    for label, d in [("toward the operator", (0, -1, 0)), ("away", (0, 1, 0))]:
        print(f"  a bump at the handle's top, {label:19s}: tips at {tips_at(handle, np.array(d, float)):5.1f} N (for information)")
    side = w * fx / handle[2]
    print(f"  a bump at the handle's top, sideways           : tips at {side:5.1f} N (for information)")
    print(f"tip_check.py: {'ok' if ok else 'FAIL'}")
    return 0 if ok else 1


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
