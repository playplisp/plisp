"""The cell's and the speaker's plugs and leads have room in both shells (the maintainer, 2026-11-29: "is there a way to ensure that the
back shell features that frame the battery and speaker won't interfere with the plugs and wires?"). The gate runs this file.

    uv run --frozen --project hw python hw/enclosure/leads.py

For both units (SH, CS), against calc.scad's lead_keepout(k), one at a time so a clash names what it hit:
- the J10 (GH) and J3 (SH) sockets on the board's back and the plugs in them, with lead_room round each plug;
- the leads along their drawn ways (cell_lead, spk_lead), with the part stuck to the board and lying on the floor;
- the bays where the leads' slack folds flat (cell_bay, spk_bay), from the floor to the board;
- the cell and the speaker themselves.
Each is swept up to the split, the way the board goes down into the back shell with all it carries (factory-test.md §17, H6); the
front shell is checked where it stands, which in practice is its lip at the walls.

Then the plug-in-then-lay-down order (factory-test.md §17): each lead must be long enough at its shortest (lead_l[0]) to reach its
part laid on its mark, with 2 mm to bend; and its slack at its longest (lead_l[1]) must fold into its bay as a flat two-wire ribbon.
The gap between each plug and its part laid down is printed: under 10 mm there is no finger room, so the plug goes in first.

Last, the bare board's six stick-on feet (feet_at, 3M Bumpon SJ5303): each stands 0.5 mm clear of every part on the
back (board3d-parts.json, from KiCad), 2.5 mm of every test pad (factory-test.md §5), and clear of the cell, the speaker, the two
sockets, their plugs and the lead bays.
"""

import json

import ast
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np

import pull

MAX = 0.02    # mm3: rounding where two faces touch (fit.py)
BEND = 2.0    # mm of lead to bend out of the plug and into the part
FINGER = 10.0  # mm round a hand-mated plug (factory-test.md §17, a rule of thumb)


def scad(args, out):
    run = subprocess.run([str(pull.find_tool("openscad")), "--backend=Manifold", "--hardwarnings", *args, "-o", str(out),
                          str(pull.HERE / "calc.scad")], capture_output=True, text=True)
    return run, "Current top level object is empty" in run.stderr + run.stdout


def volume(tris):
    return abs(float(np.einsum("ij,ij->i", tris[:, 0], np.cross(tris[:, 1], tris[:, 2])).sum() / 6))


def params(tmp):
    names = ["lead_keepout_names", "lead_l", "lead_d", "cell_bay", "spk_bay", "[for (k = [-1, 1]) cell_lead(k, true)]",
             "[for (k = [-1, 1]) spk_lead(k, true)]", "[cell_plug, gh_socket, gh_plug]", "[spk_plug, sh_socket, sh_plug]",
             "[cell_x, cell_y, cell_l, cell_w]", "[spk_x, spk_y, spk_l, spk_w]", "[feet_at, foot_d[0]]"]
    f = Path(tmp) / "p.scad"
    f.write_text(f'include <{(pull.HERE / "calc.scad").as_posix()}>\n' + "".join(f"echo(LEADS{i} = {n});\n" for i, n in enumerate(names)),
                 encoding="utf-8")
    run = subprocess.run([str(pull.find_tool("openscad")), "-D", 'part="none"', "-o", str(Path(tmp) / "p.echo"), str(f)],
                         capture_output=True, text=True)
    text = (Path(tmp) / "p.echo").read_text() + run.stderr
    vals = [ast.literal_eval(text.split(f"LEADS{i} = ")[1].split("\n")[0].replace("undef", "None")) for i in range(len(names))]
    return vals


def path_length(pts):
    p = np.array(pts, float)
    return float(np.linalg.norm(np.diff(p, axis=0), axis=1).sum())


def mouth_out(plug):
    """The plug's back (where its wires leave), in plan, and the direction out of the mouth."""
    (x, y, turn), sock, pl = plug
    d = np.array([-np.sin(np.radians(turn)), np.cos(np.radians(turn))])   # local +y turned by turn
    return np.array([x, y]) + d * (sock[1] + pl[1]), d


def gap_to_part(plug, part):
    """The least gap in plan between the plug (outside the mouth) and the part's envelope laid on its mark."""
    (x, y, turn), sock, pl = plug
    px, py, l, w = part
    back, d = mouth_out(plug)
    side = np.array([d[1], -d[0]])
    corners = [np.array([x, y]) + d * (sock[1] + a) + side * s * pl[0] / 2 for a in (0, pl[1]) for s in (-1, 1)]
    out = []
    for c in corners:
        dx = max(abs(c[0] - px) - l / 2, 0)
        dy = max(abs(c[1] - py) - w / 2, 0)
        out.append(np.hypot(dx, dy))
    return min(out)


def main() -> int:
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        names, lead_l, lead_d, cell_bay, spk_bay, cell_leads, spk_leads, cell_plug, spk_plug, cell, spk, (feet, foot_d) = params(tmp)
        for unit in ("SH", "CS"):
            for k, name in enumerate(names):
                out = Path(tmp) / f"{unit}-{k}.stl"
                run, empty = scad(["-D", f'unit="{unit}"', "-D", 'part="clash_leads"', "-D", f"keep={k}"], out)
                if not out.exists() and not empty:
                    print(f"{unit} {name}: OpenSCAD failed\n{run.stderr[-2000:]}")
                    ok = False
                    continue
                t = pull.load(out) if not empty else np.zeros((0, 3, 3))
                v = volume(t) if len(t) else 0.0
                bad = v > MAX
                ok &= not bad
                print(f"  {'FAIL' if bad else 'ok  '} {unit} shell vs {name}: {v:.3f} mm3 shared")
                if bad:
                    m = t.mean(axis=1)
                    for x, y, z in sorted({tuple(np.round(p / 2) * 2) for p in m})[:8]:
                        print(f"         near x {x:.0f} y {y:.0f} z {z:.0f}")
    print("plug first, then lay the part down (factory-test.md §17):")
    for what, leads, plug, bay, part in (("cell, J10", cell_leads, cell_plug, cell_bay, cell), ("speaker, J3", spk_leads, spk_plug, spk_bay, spk)):
        back, _ = mouth_out(plug)
        # the drawn way starts at the part and ends inside the socket: measure from the part to the plug's back
        # the drawn points that lie past the plug's back (inside the plug or the socket) are not lead
        _, d = mouth_out(plug)
        out = [[q for q in p if float(np.dot(np.array(q[:2]) - back, d)) > 0] for p in leads]
        run = max(path_length(q) + float(np.linalg.norm(np.array(q[-1][:2]) - back)) for q in out)
        need = run + BEND
        slack = lead_l[1] - run
        room = (bay[2] - bay[0]) * (bay[3] - bay[1]) / (2 * lead_d)   # mm of two-wire ribbon the bay holds, folded flat
        short = need > lead_l[0]
        full = slack > room
        ok &= not (short or full)
        print(f"  {'FAIL' if short else 'ok  '} {what}: the way is {run:.1f} mm, with {BEND:.0f} mm to bend {need:.1f}; the shortest lead is {lead_l[0]} mm")
        print(f"  {'FAIL' if full else 'ok  '} {what}: up to {slack:.1f} mm of slack; its bay holds {room:.0f} mm folded flat")
        g = gap_to_part(plug, part)
        print(f"  note {what}: the plug is {g:.1f} mm from the part laid down" + (f", under {FINGER:.0f} mm: plug it in first" if g < FINGER else ""))
    ok &= feet_clear(feet, foot_d, [("cell", *cell), ("speaker", *spk)],
                     [("cell lead bay", cell_bay), ("speaker lead bay", spk_bay)], [("J10", cell_plug), ("J3", spk_plug)])
    return 0 if ok else 1


def feet_clear(feet, d, parts, bays, plugs) -> bool:
    """Each foot's circle against boxes [what, x, y, w, l, room]."""
    back = json.loads((pull.HERE / "board3d-parts.json").read_text(encoding="utf-8"))["back"]
    # A fiducial (FID) is a copper mark that the assembler's camera reads before the feet go on: a foot may cover it.
    boxes = [(r[0], r[2], r[3], r[4], r[5], 2.5 if r[1] == "pad" else 0.5) for r in back if not r[0].startswith("FID")]
    boxes += [(w, x, y, l + 1.0, wd + 1.0, 0.0) for w, x, y, l, wd in parts]   # with the frames' clearance
    boxes += [(w, (b[0] + b[2]) / 2, (b[1] + b[3]) / 2, b[2] - b[0], b[3] - b[1], 0.0) for w, b in bays]
    for w, ((x, y, turn), sock, pl) in plugs:   # the socket and its plug, as one box along the mouth
        dx, dy = -np.sin(np.radians(turn)), np.cos(np.radians(turn))
        a, b = -sock[2], sock[1] + pl[1]
        cx, cy = x + dx * (a + b) / 2, y + dy * (a + b) / 2
        L, W = b - a, max(sock[0], pl[0])
        boxes.append((w, cx, cy, abs(dx) * L + abs(dy) * W, abs(dy) * L + abs(dx) * W, 0.3))
    ok = True
    for fx, fy in feet:
        gap, what = min((np.hypot(max(abs(fx - x) - bw / 2, 0), max(abs(fy - y) - bl / 2, 0)) - d / 2 - room, w) for w, x, y, bw, bl, room in boxes)
        bad = gap < 0
        ok &= not bad
        print(f"  {'FAIL' if bad else 'ok  '} foot at ({fx}, {fy}): {gap:+.2f} mm to its room round {what}")
    return ok


if __name__ == "__main__":
    sys.exit(main())
