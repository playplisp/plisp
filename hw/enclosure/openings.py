"""Every connector a person or a cradle reaches from outside has its opening in the shell (the maintainer, 2026-11-29: the right Qwiic
port had none, and "no bottom pins check"). The gate runs this file.

    uv run --frozen --project hw python hw/enclosure/openings.py

Each connector's place comes from the KiCad board (calc-board.kicad_pcb, by reference). For each, the plug that mates with it
(its body, with room round it) is swept from the connector's mouth out past the shell; the shell (both halves, both units) must
not touch it. A connector on an edge that is not in PLUGS fails too, so a new one cannot be forgotten.
"""

import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "tools" / "hw"))
from gate import find_tool  # noqa: E402

PCB = HERE.parent / "calc-board" / "calc-board.kicad_pcb"
EDGE = 6.0     # mm: a part this close to the board's outline is an edge connector
ROOM = 0.5     # mm round a plug's body, each side

# reference: (what, plug across, plug through the thickness, centre through the thickness (calc.scad), direction out[, room])
# Sizes: a Qwiic (JST SH 4-pin) plug is 6.0 x 3.0 with the wires straight out; a USB-C cable's overmould is calc.scad's
# plug_w x plug_h; the cradle's five pins at 2.54 mm, 1.5 across each, need 12.0 x 1.5.
PLUGS = {
    "J8": ("Qwiic, left", 6.0, 3.0, "z_bb - qwiic_h / 2", "-x"),
    "J9": ("Qwiic, right", 6.0, 3.0, "z_bb - qwiic_h / 2", "+x"),
    "J1": ("USB-C metal", 8.25, 2.4, "usb_z", "+y", 0.0),     # the plug's metal shell (USB-C spec), through the wall's hole
    # The USB-C overmould stops at the shell's face (a 0.5 mm seat, m_usb_relief): the metal reaches 2.0 mm in to the port.
    "J11": ("cradle pins", 12.0, 1.5, "(z_bb + z_bt) / 2", "-y"),
    # The docking contacts on the board's edge (J12, CADR-0218): the dock's guide boss round the five pins goes into the window
    # (dock.scad: boss, 0.15 a side through the thickness), so the check sweeps the boss, with 0.1 of room, not the bare pins.
    "J12": ("dock guide boss", 14.6, 3.7, "(z_bb + z_bt) / 2", "-y", 0.1),
}
# Near an edge, no opening on purpose, each with its reason (printed every run, so a waiver is never silent).
WAIVED = {"J7": "the SAO header, on the back, not fitted: no opening in the back until the maintainer asks (2026-11-29)",
          "J6": "the IO row (revision 3: up the left edge), not fitted: holes only, no opening, as for J7 (board lane, 2026-12-05)"}


def footprints():
    text = PCB.read_text(encoding="utf-8")
    out = {}
    for m in re.finditer(r'\(footprint "([^"]+)"', text):
        blk = text[m.start():m.start() + 3000]
        ref = re.search(r'\(property "Reference" "([^"]+)"', blk).group(1)
        x, y = (float(v) for v in re.search(r"\(at ([\d.\-]+) ([\d.\-]+)", blk).groups())
        out[ref] = (m.group(1), x, y)
    return out


def main() -> int:
    fps = footprints()
    board_h = json.loads((HERE / "board3d.json").read_text(encoding="utf-8"))["board"]["h"]   # KiCad y 0 is the board's top
    problems = []
    for ref, (fp, x, ky) in fps.items():
        y = board_h - ky   # calc.scad's frame: y up from the bottom
        near = x < EDGE or x > 80 - EDGE or y < EDGE or y > board_h - EDGE
        if near and ref in WAIVED:
            print(f"openings: {ref} waived: {WAIVED[ref]}")
        elif near and ref not in PLUGS and re.match(r"(J|CN|P)\d", ref):
            problems.append(f"{ref} ({fp}) is at an edge and has no plug in openings.py")
    sweeps = []
    for ref, (what, w, h, zc, out, *room) in PLUGS.items():
        rm = room[0] if room else ROOM
        if ref.strip() not in fps:
            problems.append(f"{ref} ({what}) is not on the board")
            continue
        _, x, ky = fps[ref.strip()]
        y = f"board_h - ({ky})"
        if out in ("-x", "+x"):
            s = -1 if out == "-x" else 1
            start = "0" if s < 0 else "board_w"
            sweeps.append(f'// {ref} {what}\ntranslate([{start} + {s} * 0.5 + ({s} < 0 ? -20 : 0), {y} - ({w}) / 2 - {rm}, ({zc}) - ({h}) / 2 - {rm}]) cube([20, ({w}) + 2 * {rm}, ({h}) + 2 * {rm}]);')
        else:
            s = -1 if out.startswith("-y") else 1
            if out.endswith("relief"):
                start = "y_top - relief_d"
            elif s > 0:
                start = "board_h + usb_over"
            else:   # the board's lowest point at this x: its foot
                start = "y_flat - arc + wall + clr - 0.5"
            sweeps.append(f'// {ref} {what}\ntranslate([{x} - ({w}) / 2 - {rm}, {start} + ({s} < 0 ? -20 : 0), ({zc}) - ({h}) / 2 - {rm}]) cube([({w}) + 2 * {rm}, 20, ({h}) + 2 * {rm}]);')
    scad = find_tool("openscad")
    with tempfile.TemporaryDirectory() as tmp:
        for unit in ("SH", "CS"):
            for i, sweep in enumerate(sweeps):
                src = Path(tmp) / f"o{unit}{i}.scad"
                src.write_text(f'include <{(HERE / "calc.scad").as_posix()}>\npart = "none";\nunit = "{unit}";\nROOM = {ROOM};\n'
                               f"intersection() {{ union() {{ bottom(); top_shell(); }} {sweep.splitlines()[1]} }}\n", encoding="utf-8")
                out = Path(tmp) / f"o{unit}{i}.stl"
                r = subprocess.run([str(scad), "--backend=Manifold", "--hardwarnings", "--export-format", "asciistl", "-o", str(out), str(src)], capture_output=True, text=True)
                name = sweep.splitlines()[0][3:]
                if "top level object is empty" in r.stderr + r.stdout:
                    print(f"openings: {unit} {name}: clear")
                elif r.returncode:
                    problems.append(f"{unit} {name}: OpenSCAD failed: {(r.stderr + r.stdout).strip()[-300:]}")
                else:
                    v = [tuple(map(float, m.split())) for m in re.findall(r"vertex\s+(\S+ \S+ \S+)", out.read_text())]
                    lo = [round(min(p[k] for p in v), 2) for k in range(3)]
                    hi = [round(max(p[k] for p in v), 2) for k in range(3)]
                    problems.append(f"{unit} {name}: the shell is in the plug's way, from {lo} to {hi}")
    for p in problems:
        print(f"openings: {p}")
    print(f"openings: {'every edge connector not waived has its opening' if not problems else 'NOT clear'}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
