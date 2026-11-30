"""The moulded shell and the printed one are one shape but for their screw posts (CADR-0161). The gate runs this file.

    uv run --frozen --project hw python hw/enclosure/shells.py

It fails when the shells differ anywhere outside the post zones of shell.scad (m_post_zone), when a post zone is bigger than
MAX_ZONE, or when the source asks which unit it is anywhere but at post_type.
"""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np

import pull

MAX_DIFFER = 0.05   # mm3: rounding
MAX_ZONE = 4 * 18 * 18 * 5.6   # mm3: four zones as tall as the front of revision 2 (5.1 mm) and 0.5 more


def scad(*args):
    subprocess.run([str(pull.find_tool("openscad")), "--backend=Manifold", "--hardwarnings", *args], check=True, capture_output=True)


def volume(t):
    return abs(float(np.einsum("ij,ij->i", t[:, 0], np.cross(t[:, 1], t[:, 2])).sum() / 6))


def main() -> int:
    problems = []
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        for unit, part in (("SH", "shells"), ("CS", "shells"), ("SH", "zone")):
            scad("-D", f'unit="{unit}"', "-D", f'part="{part}"', "--export-format", "binstl", "-o", str(d / f"{unit}-{part}.stl"), str(pull.HERE / "calc.scad"))
        # a block of 0.001 mm3 that is always there, so that an empty difference is still a file
        (d / "xor.scad").write_text('''cube(0.1); translate([200, 0, 0]) difference() {
    union() { difference() { import("SH-shells.stl"); import("CS-shells.stl"); } difference() { import("CS-shells.stl"); import("SH-shells.stl"); } }
    import("SH-zone.stl");
}''')
        scad("--export-format", "binstl", "-o", str(d / "xor.stl"), str(d / "xor.scad"))
        t, sh = pull.load(d / "xor.stl"), pull.load(d / "SH-shells.stl")
        if volume(sh) < 10000:
            problems.append("the shell is empty")
        if volume(t) > MAX_DIFFER:
            problems.append(f"the shells differ by {volume(t):.2f} mm3 outside the screw posts")
            problems += [f"  near x {x - 200:.0f} y {y:.0f} z {z:.0f}" for x, y, z in sorted({tuple(np.round(q / 5) * 5) for q in t.mean(axis=1)})[:8]]
        zone = volume(pull.load(d / "SH-zone.stl"))
        if zone > MAX_ZONE:
            problems.append(f"the post zones are {zone:.0f} mm3, more than {MAX_ZONE:.0f}")
    for name in ("calc.scad", "shell.scad"):
        text = re.sub(r"//[^\n]*", "", (pull.HERE / name).read_text(encoding="utf-8"))
        for n, line in enumerate(text.split("\n"), 1):
            if re.search(r"\b(cs|unit)\b", line) and not re.search(r"^\s*(unit =|assert\((cs|unit)|cs =|post_type =|\["  r"|    assert\(cs)", line):
                problems.append(f"{name}: line {n} asks which unit it is: {line.strip()[:80]}")
    for p in problems:
        print(f"shells: {p}")
    print(f"shells: {'alike but for the posts' if not problems else 'NOT alike'} ({volume(t):.3f} mm3 outside them; post zones {zone:.0f} mm3)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
