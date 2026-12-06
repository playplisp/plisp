# status: draft
"""The back's art for board revision 3: the same art, the labels where revision 3 has the parts (board lane, 2026-12-05).

    uv run --frozen --project hw python hw/enclosure/ink/rev3.py     # silk-art.json revision 2 -> 3, once

It moves whole labels and changes no outline: the IO row's seven pin names go to the left of J6's holes (the row is up
the left edge now; the second G is gone with the eighth hole), "usb-c" goes beside the port, the two "qwiic" labels
and "speaker :sound" and the board's facts move clear of U21 and of the cover's holes, and "rev 2" becomes "rev 3"
with the 3 of "3.7 V". On the front, "p'lisp calc" at the lower edge goes left of U15,
and the legend UNDO goes 1.4 mm left, off the slot. Then: make.py, ../board3d.py, and the board's ink (route2/ink.py, route2/rev3_inkclip.py).
"""
import json
import re
from pathlib import Path

ART = Path(__file__).resolve().parent / "silk-art.json"
TOP = 109.3            # KiCad y = TOP + the art's y
J6 = (4.0, 28.0, 2.54)  # pin 1 and the pitch, down the board (calc-board.kicad_pcb)
ROW_X = 1.75           # the middle of a pin name, between the board's edge and the holes


def rings(d):
    return [[tuple(float(v) for v in p.split(",")) for p in body.split("L")] for body in re.findall(r"M([^Mz]*)z", d)]


def path(rs):
    return "".join("M" + "L".join(f"{round(x, 3):g},{round(y, 3):g}" for x, y in r) + "z" for r in rs)


def box(rs):
    xs = [x for r in rs for x, _ in r]
    ys = [y for r in rs for _, y in r]
    return min(xs), min(ys), max(xs), max(ys)


def inside(r, x0, y0, x1, y1):   # in KiCad's frame
    b = box([r])
    return b[0] >= x0 and b[2] <= x1 and TOP + b[1] >= y0 and TOP + b[3] <= y1


def move(rs, dx, dy):
    return [[(x + dx, y + dy) for x, y in r] for r in rs]


def main():
    art = json.loads(ART.read_text(encoding="utf-8"))
    if art["revision"] != 2:
        raise SystemExit(f"rev3.py: silk-art.json is revision {art['revision']}, not 2: nothing done")
    back = art["back"]
    parts, spec = rings(back["parts"]), rings(back["spec"])

    def take(x0, y0, x1, y1):
        got = [r for r in parts if inside(r, x0, y0, x1, y1)]
        for r in got:
            parts.remove(r)
        return got

    # The IO row's names: eight groups along the old row, G 3V TX RX 35 42 43 G by rising x. Seven go to J6.
    row = sorted(take(30, 43.5, 50, 45.6), key=lambda r: box([r])[0])
    names = []
    for r in row:
        if names and box([r])[0] - box(names[-1])[2] < 0.4:
            names[-1].append(r)
        else:
            names.append([r])
    if [len(n) for n in names] != [1, 2, 2, 3, 2, 3, 3, 1]:
        raise SystemExit(f"rev3.py: the row's names are not the eight expected: {[len(n) for n in names]}")
    for k, n in enumerate(names[:7]):
        b = box(n)
        parts += move(n, ROW_X - (b[0] + b[2]) / 2, (J6[1] + k * J6[2] - TOP) - (b[1] + b[3]) / 2)
    parts += move(take(36, 8.3, 44, 10.3), 10.35, -5.3)       # usb-c: right of the port, off U9
    parts += move(take(67, 67.2, 79, 72.4), 0, 2.0)           # qwiic, U21's side: below U21
    parts += move(take(1, 67.2, 12.5, 72.4), 0, 2.0)          # the other qwiic: the same, for the pair
    parts += move(take(7.5, 80.3, 18.7, 85.2), -5.5, 2.8)     # speaker :sound: off the cover's hole
    spec = move(spec, 0, 3.2)                                  # the board's facts: off the cover's hole

    # "rev 2" -> "rev 3": lines by y; the 2 is line 2's last glyph (least x: the back is read mirrored), the 3 is
    # the first glyph of "3.7 V" (most x). The font is monospaced: the 3 goes where the 2 was, on its base line.
    sb = box(spec)
    rows = [[] for _ in range(5)]      # five lines of one height; the first row is the top line (the art's y is minus the height)
    for r in spec:
        b = box([r])
        rows[min(4, int(((b[1] + b[3]) / 2 - sb[1]) / (sb[3] - sb[1]) * 5))].append(r)
    if len(rows[1]) != 5:              # r, e (two rings), v, 2
        raise SystemExit(f"rev3.py: line 2 of the facts is not 'rev 2': {len(rows[1])} rings")
    two = min(rows[1], key=lambda r: box([r])[0])
    three = max(rows[3], key=lambda r: box([r])[2])
    b2, b3 = box([two]), box([three])
    spec.remove(two)
    spec += move([three], (b2[0] + b2[2]) / 2 - (b3[0] + b3[2]) / 2, b2[3] - b3[3])

    # The front: "p'lisp calc" at the lower edge goes left of U15, the cradle's USB protection (CADR-0285).
    front = rings(art["front"]["ink"])
    name = [r for r in front if inside(r, 34.5, 110.9, 45.4, 113.2)]
    if len(name) != 14:
        raise SystemExit(f"rev3.py: the front's name is not the 14 rings expected: {len(name)}")
    for r in name:
        front.remove(r)
    undo = [r for r in front if inside(r, 30.4, 44.1, 36.1, 45.6)]   # the legend UNDO: its O was in the screen's slot
    if len(undo) != 6:
        raise SystemExit(f"rev3.py: the legend UNDO is not the 6 rings expected: {len(undo)}")
    for r in undo:
        front.remove(r)
    art["front"]["ink"] = path(front + move(name, -8.1, 0) + move(undo, -1.4, 0))

    whole = back["ink"] == back["parts"] + back["spec"] + back["boxes"] + back["under_cell"]
    back["parts"], back["spec"] = path(parts), path(spec)
    if whole:
        back["ink"] = back["parts"] + back["spec"] + back["boxes"] + back["under_cell"]
    else:
        print("rev3.py: back.ink is not the four parts joined: left as it was (make.py does not read it)")
    art["revision"] = 3
    ART.write_text(json.dumps(art, indent=0) + "\n", encoding="utf-8", newline="\n")
    print("rev3.py: silk-art.json is revision 3")


if __name__ == "__main__":
    main()
