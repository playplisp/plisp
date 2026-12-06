"""KiCad and OpenSCAD agree on the calc board. The gate runs this file (CADR-0133).

    uv run --frozen --project hw python hw/calc-board/sync.py [board.kicad_pcb]

The numbers are calc.scad's: board3d.json and board-params.json (board3d.py --check proves that they are current).
The board is calc-board.kicad_pcb when the layout has started; until then it is the seed that place.py makes
now. This file reads the board as text, with none of place.py's code, so a wrong place in either shows.

It fails when one of these differs by more than 0.01 mm: the outline, the slot, a hole, a key, a wheel, the USB-C, the row, the
SAO port, a Qwiic port, the thickness, the count of copper layers; or when a place is on the wrong side. On a real
layout it also fails when a part on the back (its centre or a pad, not its body) is over the cell, the speaker, a post or the cradle's pads.
"""

import json
import math
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "tools" / "hw"))
from gate import find_tool  # noqa: E402

LAYOUT = HERE / "calc-board.kicad_pcb"
TOL = 0.01


def sexpr(text):
    """A .kicad_pcb as nested lists of strings."""
    stack = [[]]
    for tok in re.findall(r'"(?:[^"\\]|\\.)*"|[()]|[^\s()"]+', text):
        if tok == "(":
            stack.append([])
        elif tok == ")":
            done = stack.pop()
            stack[-1].append(done)
        else:
            stack[-1].append(tok[1:-1] if tok.startswith('"') else tok)
    return stack[0][0]


def child(node, name):
    return next((x for x in node if isinstance(x, list) and x and x[0] == name), None)


def children(node, name):
    return [x for x in node if isinstance(x, list) and x and x[0] == name]


def nums(node, n=2):
    return tuple(float(v) for v in node[1:1 + n])


def main() -> int:
    data = json.loads((HERE.parent / "enclosure" / "board3d.json").read_text(encoding="utf-8"))
    par = json.loads((HERE.parent / "enclosure" / "board-params.json").read_text(encoding="utf-8"))
    given = Path(sys.argv[1]) if sys.argv[1:] else LAYOUT if LAYOUT.exists() else None
    with tempfile.TemporaryDirectory() as tmp:
        path = given or Path(tmp) / "seed.kicad_pcb"
        if not given:
            python = find_tool("kicad-cli").with_name("python.exe" if sys.platform == "win32" else "python3")
            subprocess.run([str(python), str(HERE / "place.py"), str(path)], check=True, capture_output=True)
        pcb = sexpr(path.read_text(encoding="utf-8"))
    problems = []
    board = data["board"]

    def same(what, got, want):
        if got is None or any(abs(a - b) > TOL for a, b in zip(got, want)):
            problems.append(f"{what}: KiCad {got and tuple(round(v, 3) for v in got)}, OpenSCAD {tuple(round(v, 3) for v in want)}")

    def up(y):
        return board["h"] - y

    # The parts
    parts = {}
    for fp in children(pcb, "footprint"):
        ref = next((p[2] for p in children(fp, "property") if p[1] == "Reference"), None)
        pads, every = {}, []
        ax, ay = nums(child(fp, "at"))
        rot = float(child(fp, "at")[3]) if len(child(fp, "at")) > 3 else 0.0
        c, s = math.cos(math.radians(rot)), math.sin(math.radians(rot))
        for pad in children(fp, "pad"):
            x, y = nums(child(pad, "at"))
            at = (ax + x * c + y * s, ay - x * s + y * c)
            pads.setdefault(pad[1], at)
            every.append(at)
        parts[ref] = {"at": (ax, ay), "back": child(fp, "layer")[1] == "B.Cu", "pads": pads, "every": every}

    want = {f"SW{n}": (k["x"], up(k["y"]), False) for n, k in enumerate(data["keys"], 1)}
    right, left = max(data["wheels"]["x"]), min(data["wheels"]["x"])
    want["ENC1"] = (right, up(data["wheels"]["y"]), True)
    want["ENC2"] = (left, up(data["wheels"]["y"]), True)
    want["H1"] = (board["ring"][0], up(board["ring"][1]), False)
    for ref, plug in (("J10", "cell"), ("J3", "speaker")):
        x, y, _ = data["plugs"][plug]["at"]
        want[ref] = (x, up(y), True)
    want["J1"] = (data["usb"]["x"], 0, True)
    for ref, (x, y) in zip(("J8", "J9"), par["qwiic"]["at"]):
        want[ref] = (x, up(y), True)
    for ref, (x, y, back) in want.items():
        p = parts.get(ref)
        same(ref, p and p["at"], (x, y))
        if p and p["back"] != back:
            problems.append(f"{ref}: on the {'back' if p['back'] else 'front'} of the board")
    for ref, key in (("J6", "row"), ("J7", "sao")):
        for pin, (x, y) in enumerate(par[key]["pins"], 1):
            same(f"{ref} pin {pin}", parts.get(ref) and parts[ref]["pads"].get(str(pin)), (x, up(y)))
    io = json.loads((HERE / "board-io.json").read_text(encoding="utf-8"))   # what the site shows (WS-HW-5)
    if [c["id"] for c in io["connectors"]] != ["row", "sao", "qwiic-left", "qwiic-right"]:
        problems.append("board-io.json does not have the four connectors, in order")
    for ref, con in zip(("J6", "J7", "J8", "J9"), io["connectors"]):
        if parts.get(ref) and len([n for n in parts[ref]["pads"] if n.isdigit()]) != len(con["pins"]):
            problems.append(f"{ref}: KiCad and board-io.json have different counts of pins")
        for pin, at in enumerate(con["pins"], 1):
            same(f"board-io {con['id']} pin {pin}", parts.get(ref) and parts[ref]["pads"].get(str(pin)), (at["x"], up(at["y"])))
    for ref, inward in (("J8", 1), ("J9", -1)):   # the plug side faces the board's edge: the signal pads are inward
        p = parts.get(ref)
        if p and (p["pads"]["2"][0] - p["pads"]["MP"][0]) * inward <= 0:
            problems.append(f"{ref}: its plug does not face the edge")

    # The edge
    edges, circles = [], []
    for s in children(pcb, "gr_line"):
        if child(s, "layer")[1] == "Edge.Cuts":
            edges += [nums(child(s, "start")), nums(child(s, "end"))]
    slot = board.get("slot")   # revision 3: the routed slot for the screen's tail, (x0, y0, x1, y1, corner radius) in calc.scad's frame
    if slot:
        x0, x1, y0, y1 = slot[0], slot[2], up(slot[3]), up(slot[1])
        inside = [q for q in edges if x0 - TOL <= q[0] <= x1 + TOL and y0 - TOL <= q[1] <= y1 + TOL]
        edges = [q for q in edges if q not in inside]
        if not inside:
            problems.append("the slot for the screen's tail is not on the board")
        else:
            same("the slot", (min(q[0] for q in inside), min(q[1] for q in inside), max(q[0] for q in inside), max(q[1] for q in inside)),
                 (x0, y0, x1, y1))
    for s in children(pcb, "gr_circle"):
        if child(s, "layer")[1] == "Edge.Cuts":
            c = nums(child(s, "center"))
            circles.append((*c, 2 * math.dist(c, nums(child(s, "end")))))
    for fp in children(pcb, "footprint"):   # the keyring hole is plated: a pad with a drill, and a ring of calc.scad's size
        if next((p[2] for p in children(fp, "property") if p[1] == "Reference"), None) == "H1":
            at, pad = nums(child(fp, "at")), child(fp, "pad")
            circles.append((*at, nums(child(pad, "drill"), 1)[0]))
            if pad[2] != "thru_hole" or "*.Cu" not in child(pad, "layers"):
                problems.append("the keyring hole is not plated with copper on both faces")
            same("the keyring ring", (*at, nums(child(pad, "size"), 1)[0]), (board["ring"][0], up(board["ring"][1]), board["ring"][2]))
    holes = [(x, up(y), d) for x, y, d in board["holes"]]
    if len(holes) != len(circles):
        problems.append(f"holes: KiCad {len(circles)}, OpenSCAD {len(holes)}")
    for got, w in zip(sorted(circles), sorted(holes)):
        same("hole", got, w)
    w, h, r, fr, fy, arc = (board[k] for k in ("w", "h", "r", "foot_r", "foot_y", "foot_arc"))
    if not edges:
        problems.append("no outline")
    else:
        xs, ys = [p[0] for p in edges], [p[1] for p in edges]
        same("outline", (min(xs), max(xs), min(ys), max(ys)), (0, w, 0, up(fy - arc)))
    for x, y in edges:   # every point of the outline is on calc.scad's edge, and the widest gap is the USB-C's
        z = up(y)
        span = w - 2 * fr
        off = [9.0]
        if fy + fr - TOL <= z <= h - r + TOL:
            off += [abs(x), abs(x - w)]
        if r - TOL <= x <= w - r + TOL:
            off.append(abs(z - h))
        for cx, outside in ((r, x <= r + TOL), (w - r, x >= w - r - TOL)):
            if outside and z >= h - r - TOL:
                off.append(abs(math.hypot(x - cx, z - (h - r)) - r))
        for cx, outside in ((fr, x <= fr + TOL), (w - fr, x >= w - fr - TOL)):
            if outside and z <= fy + fr + TOL:
                off.append(abs(math.hypot(x - cx, z - (fy + fr)) - fr))
        t = (x - fr) / span
        if -0.001 <= t <= 1.001:
            off.append(abs(z - (fy - arc * 4 * t * (1 - t))))
        if min(off) > TOL:
            problems.append(f"outline point ({x:.2f}, {y:.2f}) is {min(off):.2f} mm off calc.scad's edge")
    ends = [p for p in edges if sum(math.dist(p, q) < 0.001 for q in edges) != 2]   # the rest joins up; J1 closes the gap
    if len(ends) != 2:
        problems.append(f"the outline is not one line with one gap at the USB-C: {len(ends)} open ends")
    else:
        x, half = data["usb"]["x"], par["usb_cut_w"] / 2
        same("the USB-C gap", (*min(ends), *max(ends)), (x - half, 0, x + half, 0))
    layers = [x for x in child(pcb, "layers")[1:] if x[1].endswith(".Cu")]
    if len(layers) != 4:
        problems.append(f"{len(layers)} copper layers, not 4 (CADR-0134)")
    same("thickness", nums(child(child(pcb, "general"), "thickness"), 1), (board["t"],))

    # The back's keep-outs, by each part's centre and pads (not its body). The seed only parks most parts, so there it is
    # the placed ones.
    if par["keepouts"]:
        boxes = [(n, b) for n, b in par["keepouts"].items()]
        for ref, p in parts.items():
            if not p["back"] or not (given or ref in want or ref in ("J6", "J7")):
                continue
            for name, b in boxes:
                if (ref, name) == ("J11", "cradle pads"):
                    continue
                for x, y in [p["at"], *p["every"]]:
                    if b[0] < x < b[2] and b[1] < up(y) < b[3]:
                        problems.append(f"{ref} is over {name}")
                        break
    for p in problems:
        print(f"sync: {p}")
    print(f"KiCad and OpenSCAD: {len(want) + 2} placed parts, {len(circles)} holes, {len(edges) // 2} edge lines, {len(problems)} differences"
          f" ({'the layout' if given else 'the seed'})")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
