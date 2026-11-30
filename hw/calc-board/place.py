"""Seed the calc board's KiCad file from calc.scad's numbers and the golden netlist (CADR-0133).

    "<KiCad>/bin/python.exe" hw/calc-board/place.py <out.kicad_pcb>

The outline, holes, keys, wheels, USB-C and front ink come from hw/enclosure/board3d.json and
board3d-silk.json and are locked; CHIPS is the place of each large part on the back; each small part goes to the nearest free
place to the pins it joins (settle). Four copper layers (CADR-0134). It has no tracks. When the routing starts, the seed is
committed one time and KiCad owns the board. Frame: mm, origin at the board's top left, y down.
"""

import json
import math
import re
import sys
from pathlib import Path

import pcbnew

HERE = Path(__file__).resolve().parent
DATA = json.loads((HERE.parent / "enclosure" / "board3d.json").read_text(encoding="utf-8"))
TURNED = json.loads((HERE.parent / "enclosure" / "ink" / "rotated-keys.json").read_text(encoding="utf-8"))   # room for the symbol beside the switch
SILK = json.loads((HERE.parent / "enclosure" / "board3d-silk.json").read_text(encoding="utf-8"))
PAR = json.loads((HERE.parent / "enclosure" / "board-params.json").read_text(encoding="utf-8"))
B = DATA["board"]
W, H = B["w"], B["h"]
LIBS = Path(sys.executable).resolve().parents[1] / "share" / "kicad" / "footprints"


def mm(x, y):
    return pcbnew.VECTOR2I(pcbnew.FromMM(x), pcbnew.FromMM(y))


def up(y):
    """calc.scad's y (up from the board's lower left) -> KiCad's."""
    return H - y


def flip(p):
    return p[0], up(p[1])


def outline():
    """The board's edge, from the right of the USB-C cutout round to its left; the cutout's sides are in J1's footprint."""
    r, fr, fy, arc = B["r"], B["foot_r"], B["foot_y"], B["foot_arc"]
    usb, mid = PAR["usb_cut_w"] / 2, DATA["usb"]["x"]
    pts = [(mid + usb, H), (W - r, H)]
    pts += [(W - r + r * math.sin(t * math.pi / 24), H - r + r * math.cos(t * math.pi / 24)) for t in range(1, 13)]
    pts += [(W, fy + fr)]
    pts += [(W - fr + fr * math.cos(t * math.pi / 24), fy + fr - fr * math.sin(t * math.pi / 24)) for t in range(1, 12)]
    span = W - 2 * fr
    pts += [(fr + span * t / 48, fy - arc * 4 * (t / 48) * (1 - t / 48)) for t in range(48, -1, -1)]
    pts += [(fr - fr * math.sin(t * math.pi / 24), fy + fr - fr * math.cos(t * math.pi / 24)) for t in range(1, 13)]
    pts += [(0, H - r)]
    pts += [(r - r * math.cos(t * math.pi / 24), H - r + r * math.sin(t * math.pi / 24)) for t in range(1, 13)]
    return [(x, up(y)) for x, y in pts + [(mid - usb, H)]]


# The large parts on the back: x, y (up) and turn. USB and its switches by the port, the chip in the middle, the radio-like buck
# and boost at the right, the amp by the speaker, the cell's plug by the cell.
CHIPS = {"U1": (39, 78.5, 0), "U2": (26, 85.5, 90), "U3": (26, 76, 90), "Y1": (39, 70.9, 0), "L1": (47.5, 82, 90),
         "U9": (40, 92.6, 180), "U13": (35.5, 89, 0), "U6": (32.5, 96, 0), "Q1": (48.6, 99.5, 0), "D6": (53.2, 99.5, 0),
         "U10": (54.5, 94.3, 0), "U14": (52.2, 86.2, 0), "L3": (55.6, 85.4, 90), "U7": (54, 77, 0), "L2": (57.5, 77, 90), "U8": (48.5, 91, 0),
         "J10": DATA["plugs"]["cell"]["at"], "Q4": (66.6, 71.5, 0), "J3": DATA["plugs"]["speaker"]["at"], "U4": (68.5, 9.5, 0),
         "U5": (25, 93.3, 0), "Y2": (20.8, 96.4, 0), "SW27": (21, 69, 0), "J2": (28.5, 101.2, 90), "U15": (27.5, -0.6, 0)}


def positions():
    """ref -> (x, y, rotation, back, locked)."""
    pos = {f"SW{n}": (k["x"], up(k["y"]), 90 if k["cap"] in TURNED else 0, False, True) for n, k in enumerate(DATA["keys"], 1)}
    wh = DATA["wheels"]
    right, left = sorted(wh["x"], reverse=True)
    pos["ENC1"] = (right, up(wh["y"]), 0, True, True)
    pos["ENC2"] = (left, up(wh["y"]), 180, True, True)
    pos["J1"] = (DATA["usb"]["x"], 0, 0, True, True)
    pos["H1"] = (B["ring"][0], up(B["ring"][1]), 0, False, True)
    for ref, (x, y, rot) in CHIPS.items():   # calc.scad's frame, as seen from the front
        pos[ref] = (x, up(y), rot, True, ref in ("J3", "J10"))
    for n, x in enumerate((26.89, 29.43, 31.97, 34.51, 37.05, 42.95, 45.49, 48.03, 50.57, 53.11, 55.65), 1):
        pos[f"TP{n}"] = (x, up(27.6), 0, True, True)   # the factory's row, between the speaker and the cell
    # The fixture's pads of revision 2 (docs/design/factory-test.md section 3) that go on with the same row, 2.54 mm
    # apart, as far as the case's two key posts let it. The speaker's two and CLKOUT settle near their parts.
    for n, x in ((13, 58.19), (14, 24.35), (18, 21.81)):
        pos[f"TP{n}"] = (x, up(27.6), 0, True, True)
    pos["TP19"] = (14.27, up(32.6), 0, True, True)   # PWR_KEY: left of the cell, on its track (the row's next place is under the art)
    pos["TP12"] = (66.2, up(36.3), 0, True, True)   # VSYS: over its strip of the power layer, between the cell and the side lanes
    pos["J11"] = (40, up(-2.2), 0, True, True)
    pos["J12"] = (40, 115.45, 0, False, True)   # the docking half-holes on the bottom edge (our layout notes has the same place)
    # Pins for owners, in the free strip between the keys and the screen, the free top corner, and beside the cell.
    pos["J6"] = (*flip(PAR["row"]["pins"][0]), 270, True, True)
    pos["J7"] = (*flip(PAR["sao"]["pins"][0]), 0, True, True)
    for ref, at, rot in zip(("J8", "J9"), PAR["qwiic"]["at"], (90, 270)):
        pos[ref] = (*flip(at), rot, True, True)
    return pos


def polygons(d):
    """The closed rings of one ink path (M, L and Z only, as OpenSCAD writes it)."""
    rings, at = [], None
    for cmd, xs in re.findall(r"([MLZz])([^MLZz]*)", d):
        if cmd == "M":
            rings.append([])
        if cmd in "ML":
            n = [float(v) for v in re.findall(r"-?[\d.]+", xs)]
            rings[-1] += list(zip(n[::2], n[1::2]))
    return [r for r in rings if len(r) > 2]


def inside(pt, ring):
    x, y = pt
    hit = False
    for (x1, y1), (x2, y2) in zip(ring, ring[1:] + ring[:1]):
        if (y1 > y) != (y2 > y) and x < (x2 - x1) * (y - y1) / (y2 - y1) + x1:
            hit = not hit
    return hit


def add_ink(board, side, layers):
    """Even-odd: a ring inside an odd number of others is a hole of the smallest one round it."""
    for ink in SILK[side]:
        rings = polygons(ink["d"])
        area = [abs(sum(x1 * y2 - x2 * y1 for (x1, y1), (x2, y2) in zip(r, r[1:] + r[:1]))) for r in rings]
        around = [[j for j, q in enumerate(rings) if j != i and area[j] > area[i] and inside(r[0], q)] for i, r in enumerate(rings)]
        for i, r in enumerate(rings):
            if len(around[i]) % 2:
                continue
            poly = pcbnew.SHAPE_POLY_SET()
            for k in [i] + [j for j in range(len(rings)) if len(around[j]) % 2 and min(around[j], key=lambda q: area[q]) == i]:
                chain = pcbnew.SHAPE_LINE_CHAIN()
                for x, y in rings[k]:
                    chain.Append(mm(x, H + y))   # y in the data is minus the height
                chain.SetClosed(True)
                poly.AddOutline(chain) if k == i else poly.AddHole(chain, 0)
            poly.Fracture()
            shape = pcbnew.PCB_SHAPE(board, pcbnew.SHAPE_T_POLY)
            shape.SetPolyShape(poly)
            shape.SetFilled(True)
            shape.SetWidth(0)
            shape.SetLayer(layers[ink["ink"]])
            shape.SetLocked(True)
            board.Add(shape)


# A capacitor between two rails: the pins it belongs at, in turn.
OWNERS = {("4.7uF", "VSYS"): [("U14", "4")], ("10uF", "VSYS"): [("U4", "7"), ("U7", "3"), ("U10", "10")], ("100nF", "VSYS"): [("U4", "8")],
          ("22uF", "+3V3"): [("L3", "2")], ("4.7uF", "+3V3"): [("U1", "64")], ("4.7uF", "+1V1"): [("L1", "2")], ("10uF", "+3V3"): [("U1", "41")],
          ("4.7uF", "VBAT"): [("U10", "2")], ("4.7uF 25V", "V5IN"): [("U10", "13")], ("4.7uF 25V", "VBUS"): [("J1", "A9")],
          ("100uF", "HOST_5V"): [("U7", "6")], ("100nF", "HOST_5V"): [("U8", "6")], ("100nF", "+1V1"): [("U1", p) for p in ("10", "32", "51")],
          ("100nF", "+3V3"): [("U1", p) for p in ("5", "15", "24", "29", "41", "50", "60", "76", "68", "59")] + [("U2", "8"), ("U3", "8"), ("U6", "12"), ("U13", "1")]}


def box(fp):
    """Its courtyard, else its pads, as x0, y0, x1, y1."""
    c = fp.GetCourtyard(pcbnew.B_CrtYd if fp.IsFlipped() else pcbnew.F_CrtYd)
    b = c.BBox() if c.OutlineCount() else fp.GetBoundingBox(False)
    return tuple(pcbnew.ToMM(v) for v in (b.GetLeft(), b.GetTop(), b.GetRight(), b.GetBottom()))


def settle(fps, rest):
    """Each small part on the back, at the free place nearest to the pads it joins. A capacitor between two rails goes to the
    rail's pin that has the fewest so far; else the rails do not pull."""
    rails = {"GND", "+3V3", "VSYS", "VBUS", "+1V1", "VBAT", "V3_IO", "RTC_VDD", "V5IN", "HOST_5V", ""}
    taken = [box(f) for r, f in fps.items() if r not in rest and (f.IsFlipped() or any(p.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH) for p in f.Pads()))]
    for n, (x0, y0, x1, y1) in PAR["keepouts"].items():
        taken.append((x0, up(y1), x1, up(y0)))
    k = DATA["feet"]["d"][0] / 2 + 0.5   # the bare board's feet (3M Bumpon SJ5303, 11.18 across), 0.5 clear
    taken += [(x - k, up(y) - k, x + k, up(y) + k) for x, y in DATA["feet"]["at"]]
    taken += [(x - d / 2 - 1, up(y) - d / 2 - 1, x + d / 2 + 1, up(y) + d / 2 + 1) for x, y, d in B["holes"]]
    wh = DATA["wheels"]
    taken += [(x - wh["d"] / 2 - 0.5, up(wh["y"]) - wh["d"] / 2 - 0.5, x + wh["d"] / 2 + 0.5, up(wh["y"]) + wh["d"] / 2 + 0.5) for x in wh["x"]]
    for ink in SILK["back"]:   # no part over a letter
        for r in polygons(ink["d"]):
            xs, ys = [x for x, _ in r], [H + y for _, y in r]
            taken.append((min(xs) - 0.1, min(ys) - 0.1, max(xs) + 0.1, max(ys) + 0.1))
    used, done, edge = {}, set(fps) - set(rest), outline()
    turn = {k: iter(v) for k, v in OWNERS.items()}

    def pads(ref):
        return [(p.GetNetname(), tuple(pcbnew.ToMM(v) for v in p.GetPosition())) for p in fps[ref].Pads() if p.GetNetname()]

    def target(ref):
        mine = [n for n, _ in pads(ref)]
        near = [(n, at, r) for r in done for n, at in pads(r) if n in mine and n not in rails]
        own = [x for x in near if x[2][0] not in "RCD"] or near
        if own:
            return sum(a[0] for _, a, _ in own) / len(own) if len(own) < 5 else own[0][1][0], sum(a[1] for _, a, _ in own) / len(own) if len(own) < 5 else own[0][1][1]
        hot = [n for n in mine if n != "GND"]
        own = next(turn.get((fps[ref].GetValue(), hot[0]), iter(())), None) if len(hot) == 1 and ref[0] == "C" else None
        if own:
            return next(tuple(pcbnew.ToMM(v) for v in p.GetPosition()) for p in fps[own[0]].Pads() if p.GetNumber() == own[1])
        pins = [(used.get((r, at), 0), r, at) for r in sorted(done) if r[0] == "U" for n, at in pads(r) if n in hot]
        if not pins:
            return None
        k, r, at = min(pins, key=lambda v: (v[0], v[1] != "U1", v[1], v[2]))
        used[(r, at)] = k + 1
        return at

    def free(b):
        return (all(inside(q, edge) for q in ((b[0], b[1]), (b[2], b[1]), (b[0], b[3]), (b[2], b[3]))) and b[0] > 0.6 and b[2] < W - 0.6 and b[1] > 0.6 and b[3] < H + 2 and
                not any(b[0] < t[2] + 0.1 and t[0] < b[2] + 0.1 and b[1] < t[3] + 0.1 and t[1] < b[3] + 0.1 for t in taken))

    size = {r: (lambda b: (b[2] - b[0]) * (b[3] - b[1]))(box(fps[r])) for r in rest}
    todo = sorted(rest, key=lambda r: (-size[r] if size[r] > 6 else 0, r[0] != "C", len(r), r))
    while todo:
        ref = next((r for r in todo if any(n not in rails and any(n == m for d in done for m, _ in pads(d)) for n, _ in pads(r))), todo[0])
        todo.remove(ref)
        at = target(ref) or (40, 30)
        fp, best = fps[ref], None
        for ring in range(0, 240):
            if best and ring * 0.25 > best[0] + 0.5:
                break
            for k in range(max(1, ring * 6)):
                a = 2 * math.pi * k / max(1, ring * 6)
                x, y = at[0] + ring * 0.25 * math.cos(a), at[1] + ring * 0.25 * math.sin(a)
                for rot in (0, 90):
                    fp.SetOrientationDegrees(rot)
                    fp.SetPosition(mm(x, y))
                    b = box(fp)
                    if not free(b):
                        continue
                    mine = pads(ref)
                    d = math.dist((x, y), at)
                    if best is None or d < best[0]:
                        best = (d, x, y, rot)
                if best and best[0] <= ring * 0.25:
                    break
        if best is None:
            raise SystemExit(f"{ref}: no place")
        fp.SetOrientationDegrees(best[3])
        fp.SetPosition(mm(best[1], best[2]))
        taken.append(box(fp))
        done.add(ref)


def main(out):
    text = (HERE / "calc-board.net").read_text(encoding="utf-8")
    comps = re.findall(r'\(comp\s+\(ref "([^"]+)"\)\s+\(value "([^"]*)"\)(.*?)(?=\(comp\s|\(nets|\Z)', text, re.S)
    board = pcbnew.BOARD()
    board.GetTitleBlock().SetComment(0, "status: draft")
    board.SetCopperLayerCount(4)   # CADR-0134
    board.GetDesignSettings().SetBoardThickness(pcbnew.FromMM(B["t"]))
    edge = outline()
    for a, b in zip(edge, edge[1:]):
        s = pcbnew.PCB_SHAPE(board, pcbnew.SHAPE_T_SEGMENT)
        s.SetStart(mm(*a))
        s.SetEnd(mm(*b))
        s.SetLayer(pcbnew.Edge_Cuts)
        s.SetWidth(pcbnew.FromMM(0.1))
        board.Add(s)
    for x, y, d in B["holes"]:
        if [x, y] == B["ring"][:2]:
            continue   # H1: plated
        s = pcbnew.PCB_SHAPE(board, pcbnew.SHAPE_T_CIRCLE)
        s.SetCenter(mm(x, up(y)))
        s.SetEnd(mm(x + d / 2, up(y)))
        s.SetLayer(pcbnew.Edge_Cuts)
        s.SetWidth(pcbnew.FromMM(0.1))
        s.SetLocked(True)
        board.Add(s)
    add_ink(board, "front", {"white": pcbnew.F_SilkS})
    add_ink(board, "back", {"white": pcbnew.B_SilkS})
    pos, fps = positions(), {}
    for ref, value, body in comps:
        lib, name = re.search(r'\(footprint "([^":]+):([^"]+)"', body).groups()
        path = HERE / "plisp.pretty" if lib == "plisp" else LIBS / f"{lib}.pretty"
        fp = pcbnew.FootprintLoad(str(path), name)
        if fp is None:
            raise SystemExit(f"no footprint {lib}:{name}")
        fp.SetReference(ref)
        # the board has one status, in its title block: a footprint's own "status: draft." is its library file's
        fp.SetLibDescription(fp.GetLibDescription().replace("status: draft. ", "").replace("status: draft.", ""))
        fp.SetValue(value)
        x, y, rot, back, locked = pos.get(ref, (-30, -30, 0, True, False))   # the small ones: settle() places them
        board.Add(fp)
        fp.SetPosition(mm(x, y))
        if back:
            fp.Flip(mm(x, y), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
        fp.SetOrientationDegrees(rot)
        fp.SetLocked(locked)
        fp.Reference().SetVisible(False)   # the ink of both sides is the design's: no part names or outlines
        for g in fp.GraphicalItems():
            if g.GetLayer() in (pcbnew.F_SilkS, pcbnew.B_SilkS):
                g.SetLayer(pcbnew.B_Fab if back else pcbnew.F_Fab)
        fps[ref] = fp
    wired = 0
    for m in re.finditer(r'\(net\s+\(code "?\d+"?\)\s+\(name "([^"]*)"\)(.*?)(?=\(net\s+\(code|\Z)', text, re.S):
        net = pcbnew.NETINFO_ITEM(board, m[1])
        board.Add(net)
        for ref, pin in re.findall(r'\(node\s+\(ref "([^"]+)"\)\s+\(pin "([^"]+)"\)', m[2]):
            pads = [p for p in fps[ref].Pads() if p.GetNumber() == pin]
            if not pads:
                raise SystemExit(f"{ref}: the footprint has no pad {pin}")
            for p in pads:
                p.SetNet(net)
                wired += 1
    settle(fps, [r for r in fps if r not in pos])
    pcbnew.SaveBoard(out, board)
    # A common fab's normal limits, for KiCad's check; the order's fab has the last word. J1 and the two Qwiic sit at the edge on purpose.
    rules = {"min_clearance": 0.1, "min_track_width": 0.127, "min_copper_edge_clearance": 0.25, "min_through_hole_diameter": 0.2,
             "min_via_diameter": 0.45, "min_via_annular_width": 0.1}
    Path(out).with_suffix(".kicad_pro").write_text(json.dumps({
        "board": {"design_settings": {"rules": rules}},
        "net_settings": {"classes": [{"name": "Default", "clearance": 0.127, "track_width": 0.2, "via_diameter": 0.6, "via_drill": 0.3}]}}, indent=1) + chr(10), encoding="utf-8")
    print(f"{len(fps)} parts, {wired} pads joined to {board.GetNetCount() - 1} nets")


if __name__ == "__main__":   # our layout notes uses add_ink()
    main(sys.argv[1])
