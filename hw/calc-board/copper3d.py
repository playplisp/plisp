# status: draft
"""The board's tracks and vias as data for the site's 3D board (the maintainer, 2026-11-27: "I want the PCB traces and vias
exported into the 3d models so they appear in the website").

    uv run --frozen --project hw python hw/calc-board/copper3d.py            # write board3d-copper.json
    uv run --frozen --project hw python hw/calc-board/copper3d.py --check    # the gate: is it current?
    ... copper3d.py --show BOARD.kicad_pcb                                    # counts of another board; writes nothing

One source: the KiCad board, hw/calc-board/calc-board.kicad_pcb (KiCad owns it, CADR-0133). This reads it as text, with no
KiCad, so the gate and CI can run it. It writes hw/enclosure/board3d-copper.json and the site's copy
(web/public/board3d-copper.json), beside board3d.json and board3d-silk.json; nobody edits them by hand.

The frame is board3d.json's: mm, x to the right, y UP from the lower left corner of the board's straight sides (KiCad's
y is down from the top: y = board.h - KiCad's y), seen from the front. The foot's arc is below y = 0, to board.foot_y -
board.foot_arc. A track of the back layer has the same x and y: the site mirrors the back
when it draws that face, as it does for the ink.

    {"schema": 1, "source": ..., "board": "calc-board.kicad_pcb", "routed": true or false,
     "front": [[x1, y1, x2, y2, w], ...],      tracks of F.Cu: two ends and the width
     "back":  [[x1, y1, x2, y2, w], ...],      tracks of B.Cu
     "vias":  [[x, y, d, hole], ...]}          through vias: the pad's diameter and the hole's

Only the two outer layers: the inner ones do not show. No pads and no filled areas: tracks and vias were asked for.
A board with no track (revision 2 until it is routed, CADR-0193) gives empty lists and "routed": false; the site then
draws no copper. The numbers are rounded to 0.01 mm.
"""

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from sync import child, children, nums, sexpr  # noqa: E402

BOARD = HERE / "calc-board.kicad_pcb"
OUT = [HERE.parent / "enclosure" / "board3d-copper.json", HERE.parents[1] / "web" / "public" / "board3d-copper.json"]
SCHEMA = 1
FACE = {"F.Cu": "front", "B.Cu": "back"}


def copper(board_path, height):
    pcb = sexpr(Path(board_path).read_text(encoding="utf-8"))
    r = lambda v: round(v, 2) + 0.0   # noqa: E731  (+ 0.0: no "-0.0")
    out = {"front": [], "back": []}
    if any(child(a, "net") for a in children(pcb, "arc")):   # an arc with a net is a track; a drawn arc has none
        raise SystemExit("copper3d: the board has a track that is an arc: this script knows straight tracks only")
    for seg in children(pcb, "segment"):
        face = FACE.get(child(seg, "layer")[1])
        if face is None:
            continue
        (x1, y1), (x2, y2) = nums(child(seg, "start")), nums(child(seg, "end"))
        out[face].append([r(x1), r(height - y1), r(x2), r(height - y2), r(float(child(seg, "width")[1]))])
    vias = []
    for via in children(pcb, "via"):
        if child(via, "layers")[1:] != ["F.Cu", "B.Cu"]:
            raise SystemExit(f"copper3d: a via that does not go through the board ({child(via, 'layers')[1:]}): this script knows through vias only")
        x, y = nums(child(via, "at"))
        vias.append([r(x), r(height - y), r(float(child(via, "size")[1])), r(float(child(via, "drill")[1]))])
    for k in out:
        out[k].sort()
    vias.sort()
    return out["front"], out["back"], vias


def data(board_path=BOARD):
    height = json.loads((HERE.parent / "enclosure" / "board3d.json").read_text(encoding="utf-8"))["board"]["h"]
    front, back, vias = copper(board_path, height)
    return {"schema": SCHEMA, "source": "hw/calc-board/calc-board.kicad_pcb by copper3d.py; do not edit",
            "board": Path(board_path).name, "routed": bool(front or back), "front": front, "back": back, "vias": vias}


def text(d):
    rows = lambda v: "[" + ",\n  ".join(json.dumps(x, separators=(",", ":")) for x in v) + "]" if v else "[]"   # noqa: E731
    head = ", ".join(f"{json.dumps(k)}: {json.dumps(d[k])}" for k in ("schema", "source", "board", "routed"))
    return "{" + head + ",\n \"front\": " + rows(d["front"]) + ",\n \"back\": " + rows(d["back"]) + ",\n \"vias\": " + rows(d["vias"]) + "}\n"


def main():
    if "--show" in sys.argv:
        d = data(sys.argv[sys.argv.index("--show") + 1])
        print(f"{d['board']}: {len(d['front'])} front tracks, {len(d['back'])} back tracks, {len(d['vias'])} vias")
        return 0
    d = data()
    want = text(d)
    outs = [p for p in OUT if p.parent.exists()]
    if "--check" in sys.argv:
        stale = [p for p in OUT if not p.exists() or p.read_text(encoding="utf-8") != want]   # a folder that is gone is red too
        for p in stale:
            print(f"{p} is not what calc-board.kicad_pcb gives: run hw/calc-board/copper3d.py")
        print(f"copper3d: {len(d['front'])} front tracks, {len(d['back'])} back tracks, {len(d['vias'])} vias; routed: {d['routed']}")
        return 1 if stale else 0
    for p in outs:
        p.write_text(want, encoding="utf-8", newline="\n")
        print("wrote", p)
    return 0


if __name__ == "__main__":
    sys.exit(main())
