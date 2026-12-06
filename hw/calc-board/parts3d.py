# status: draft
"""The board's small parts as data for the site's 3D board (the maintainer, 2026-11-28: "populate the back of the 3d model
with the smaller components we're missing ... the resistors and capacitors"; "script it and automate it").

    uv run --frozen --project hw python hw/calc-board/parts3d.py            # write board3d-parts.json
    uv run --frozen --project hw python hw/calc-board/parts3d.py --check    # the gate: is it current?
    ... parts3d.py --show BOARD.kicad_pcb                                    # counts of another board; writes nothing

One source: the KiCad board, hw/calc-board/calc-board.kicad_pcb (KiCad owns it, CADR-0133). This reads it as text, with
no KiCad, so the gate and CI can run it. It writes hw/enclosure/board3d-parts.json and the site's copy
(web/public/board3d-parts.json), beside board3d-copper.json; nobody edits them by hand. tools/hw/regen.sh runs it.

The frame is board3d.json's: mm, x to the right, y UP from the lower left corner of the board's straight sides, seen
from the front. A part of the back has the same x and y: the site mirrors the back when it draws that face.

    {"schema": 1, "source": ..., "board": "calc-board.kicad_pcb",
     "cols": ["ref", "kind", "x", "y", "w", "l", "h", "turn"],
     "front": [[...], ...], "back": [[...], ...]}

  ref   the part's reference (R12)
  kind  what to draw: "r" resistor, "c" capacitor, "l" coil, "d" diode, "q" transistor, "u" chip, "y" crystal,
        "j" connector, "sw" push button, "pad" copper only (a test pad, a row of pads with no part, a jumper, a fiducial)
  x, y  the middle of the part's body
  w, l  the body's size along x and along y, as it lies on the board (the turn is in them already)
  h     the body's height above the board, from HEIGHT below: an estimate by package, not a measurement; 0 for "pad"
  turn  the footprint's angle in degrees, for a mark of pin 1 (all parts lie at a multiple of 90)

The body is the footprint's drawing on the fabrication layer (its outline of the part); with none, its pads' extent.
Left out: what board3d.json has already and the site draws from there (the keys' switches and their diodes, the
wheels, the USB-C port, the two plugs, the keyring's hole).
"""

import json
import math
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from sync import child, children, nums, sexpr  # noqa: E402

BOARD = HERE / "calc-board.kicad_pcb"
OUT = [HERE.parent / "enclosure" / "board3d-parts.json", HERE.parents[1] / "web" / "public" / "board3d-parts.json"]
SCHEMA = 1
COLS = ["ref", "kind", "x", "y", "w", "l", "h", "turn"]
KIND = {"R": "r", "C": "c", "L": "l", "D": "d", "Q": "q", "U": "u", "Y": "y", "J": "j", "SW": "sw", "TP": "pad", "JP": "pad", "FID": "pad"}
# board3d.json has these, from calc.scad: the site draws them already.
ELSEWHERE = re.compile(r"^(SW(?!27$)\d+|ENC\d+|J1|J3|J10|H\d+)$")
# The body's height by the start of the footprint's name (mm). Estimates by package: no datasheet was read for them, but for the B3U key and the JST GH and SH
# sockets (hw/mech/parts.toml has their sheets).
HEIGHT = [("R_0402", 0.35), ("C_0402", 0.5), ("R_0603", 0.45), ("C_0603", 0.8), ("C_0805", 1.25), ("R_0805", 0.5),
          ("C_1206", 1.6), ("Fuse_0805", 0.6), ("L_0805", 0.9), ("L_1008", 1.2), ("L_", 1.2), ("D_SOD-323", 1.0),
          ("LED_", 0.6), ("SOT-23", 1.1), ("SOT-363", 1.0), ("SOT-5", 0.6), ("QFN", 0.9), ("VQFN", 0.9), ("WQFN", 0.75),
          ("TQFN", 0.75), ("DFN", 0.75), ("WSON", 0.75), ("X2QFN", 0.4), ("SOIC", 1.75), ("MSOP", 1.1), ("VSSOP", 0.9),
          ("TSSOP", 1.1), ("Crystal", 0.8), ("SW_SPST_B3U", 1.6), ("SW_", 1.5), ("JST_GH", 4.35), ("JST_SH", 2.95), ("JST_", 2.9), ("FH34", 1.0), ("USB", 3.2)]
DEFAULT_H = 0.8


def height_of(name, kind):
    if kind == "pad":
        return 0.0
    return next((h for start, h in HEIGHT if name.startswith(start)), DEFAULT_H)


def width(g):
    return float(child(child(g, "stroke"), "width")[1])


def local_box(fp, side):
    """The footprint's body in its own frame: (x0, y0, x1, y1), from the fabrication layer, else from the pads."""
    fab = ("F.Fab", "B.Fab")
    shapes = []   # (stroke width, points)
    for kind in ("fp_rect", "fp_line"):
        for g in children(fp, kind):
            if child(g, "layer")[1] in fab:
                shapes.append((width(g), [nums(child(g, "start")), nums(child(g, "end"))]))
    for g in children(fp, "fp_poly"):
        if child(g, "layer")[1] in fab and child(g, "fill")[1] in ("no", "none"):
            shapes.append((width(g), [nums(p) for p in children(child(g, "pts"), "xy")]))
    for g in children(fp, "fp_circle"):
        if child(g, "layer")[1] in fab and child(g, "fill")[1] in ("no", "none"):
            (cx, cy), (ex, ey) = nums(child(g, "center")), nums(child(g, "end"))
            r = math.hypot(ex - cx, ey - cy)
            shapes.append((width(g), [(cx - r, cy - r), (cx + r, cy + r)]))
    # place.py moves a footprint's ink to the fabrication layer (the board's ink is the art's): those lines are 0.12 mm
    # and wider and go round the pads. The part's own outline is KiCad's 0.1 mm line: take it where there is one.
    thin = [pts for w, pts in shapes if w <= 0.1001]
    pts = [p for pts in (thin or [pts for _, pts in shapes]) for p in pts]
    if not pts:
        for pad in children(fp, "pad"):
            (x, y), (w, h) = nums(child(pad, "at")), nums(child(pad, "size"))
            turn = float(child(pad, "at")[3]) if len(child(pad, "at")) > 3 else 0.0
            # a pad's own angle is the board's angle: with the footprint's turn taken out, its size is in the local frame
            fturn = float(child(fp, "at")[3]) if len(child(fp, "at")) > 3 else 0.0
            if round(turn - fturn) % 180:
                w, h = h, w
            pts += [(x - w / 2, y - h / 2), (x + w / 2, y + h / 2)]
    if not pts:
        return None
    xs, ys = [p[0] for p in pts], [p[1] for p in pts]
    return min(xs), min(ys), max(xs), max(ys)


def parts(board_path, height):
    pcb = sexpr(Path(board_path).read_text(encoding="utf-8"))
    r = lambda v: round(v, 2) + 0.0   # noqa: E731  (+ 0.0: no "-0.0")
    out = {"front": [], "back": []}
    for fp in children(pcb, "footprint"):
        ref = next(p[2] for p in children(fp, "property") if p[1] == "Reference")
        if ELSEWHERE.match(ref):
            continue
        prefix = re.match(r"[A-Z]+", ref)[0]
        value = next(p[2] for p in children(fp, "property") if p[1] == "Value")
        name = fp[1].split(":")[-1]
        kind = "pad" if "NOT FITTED" in value or name.startswith(("TestPoint", "CRADLE", "SolderJumper")) else KIND.get(prefix)
        if kind is None:
            raise SystemExit(f"parts3d: {ref}: no kind for the reference letters {prefix}: add them to KIND")
        at = child(fp, "at")
        x, y = nums(at)
        turn = float(at[3]) if len(at) > 3 else 0.0
        if round(turn, 3) % 90:
            raise SystemExit(f"parts3d: {ref} lies at {turn} degrees: this script knows multiples of 90 only")
        side = "back" if child(fp, "layer")[1] == "B.Cu" else "front"
        box = local_box(fp, side)
        if box is None:
            raise SystemExit(f"parts3d: {ref} has no drawing on the fabrication layer and no pad")
        # KiCad: a footprint's own point (px, py) is on the board at (x, y) + R(-turn) (px, py), y down.
        a = math.radians(turn)
        corners = [(x + px * math.cos(a) + py * math.sin(a), y - px * math.sin(a) + py * math.cos(a))
                   for px in (box[0], box[2]) for py in (box[1], box[3])]
        xs, ys = [c[0] for c in corners], [c[1] for c in corners]
        out[side].append([ref, kind, r((min(xs) + max(xs)) / 2), r(height - (min(ys) + max(ys)) / 2), r(max(xs) - min(xs)), r(max(ys) - min(ys)),
                          height_of(name, kind), int(round(turn)) % 360])
    key = lambda p: (re.match(r"[A-Z]+", p[0])[0], int(re.search(r"\d+", p[0])[0]))   # noqa: E731
    for k in out:
        out[k].sort(key=key)
    return out["front"], out["back"]


def data(board_path=BOARD):
    height = json.loads((HERE.parent / "enclosure" / "board3d.json").read_text(encoding="utf-8"))["board"]["h"]
    front, back = parts(board_path, height)
    return {"schema": SCHEMA, "source": "hw/calc-board/calc-board.kicad_pcb by parts3d.py; do not edit",
            "board": Path(board_path).name, "cols": COLS, "front": front, "back": back}


def text(d):
    rows = lambda v: "[" + ",\n  ".join(json.dumps(x, separators=(",", ":")) for x in v) + "]" if v else "[]"   # noqa: E731
    head = ", ".join(f"{json.dumps(k)}: {json.dumps(d[k])}" for k in ("schema", "source", "board", "cols"))
    return "{" + head + ",\n \"front\": " + rows(d["front"]) + ",\n \"back\": " + rows(d["back"]) + "}\n"


def main():
    if "--show" in sys.argv:
        d = data(sys.argv[sys.argv.index("--show") + 1])
        print(f"{d['board']}: {len(d['front'])} front parts, {len(d['back'])} back parts")
        return 0
    d = data()
    want = text(d)
    if "--check" in sys.argv:
        stale = [p for p in OUT if not p.exists() or p.read_text(encoding="utf-8") != want]   # a folder that is gone is red too
        for p in stale:
            print(f"{p} is not what calc-board.kicad_pcb gives: run hw/calc-board/parts3d.py")
        print(f"parts3d: {len(d['front'])} front parts, {len(d['back'])} back parts")
        return 1 if stale else 0
    for p in [p for p in OUT if p.parent.exists()]:
        p.write_text(want, encoding="utf-8", newline="\n")
        print("wrote", p)
    return 0


if __name__ == "__main__":
    sys.exit(main())
