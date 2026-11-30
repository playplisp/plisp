"""The bare edition to hold (founder-feel.scad), with each key switch where the KiCad board puts it.

    uv run --frozen --project hw python hw/enclosure/founder_feel.py out.stl [whole]

With no argument (the hw gate): it checks that the board has the 26 switches, each at the centre of a key of calc.scad.

Reads the TS-1187A footprints of calc-board.kicad_pcb (KiCad: y down, the board's top edge at y 0) and passes them to
founder-feel.scad in calc.scad's frame (y up, the board's bottom at y 0).
"""

import json
import re
import subprocess
import sys

import pull

PCB = pull.HERE.parent / "calc-board" / "calc-board.kicad_pcb"
FOOTPRINT = "SW_Push_1P1T_XKB_TS-1187A"


def switches():
    board_h = json.loads((pull.HERE / "board3d.json").read_text(encoding="utf-8"))["board"]["h"]
    text = PCB.read_text(encoding="utf-8")
    out = []
    for m in re.finditer(rf'\(footprint "{FOOTPRINT}"', text):
        x, y, turn = re.search(r"\(at ([\d.\-]+) ([\d.\-]+)(?: ([\d.\-]+))?\)", text[m.start():m.start() + 400]).groups()
        out.append([float(x), round(board_h - float(y), 4), float(turn or 0)])
    if len(out) != 26:
        raise SystemExit(f"founder_feel: {len(out)} switches on the board, not 26")
    return out


def check() -> int:
    keys = [(k["x"], k["y"]) for k in json.loads((pull.HERE / "board3d.json").read_text(encoding="utf-8"))["keys"]]
    off = [s for s in switches() if min(abs(s[0] - x) + abs(s[1] - y) for x, y in keys) > 0.01]
    for s in off:
        print(f"founder_feel: the switch at ({s[0]}, {s[1]}) is on no key's centre")
    print(f"founder_feel: {26 - len(off)} of 26 switches on their keys")
    return 1 if off else 0


def main() -> int:
    if len(sys.argv) == 1:
        return check()
    if len(sys.argv) not in (2, 3) or sys.argv[2:] not in ([], ["whole"]):
        raise SystemExit(__doc__)
    sw = json.dumps(switches())
    whole = ["-D", "whole=true"] if sys.argv[2:] == ["whole"] else []
    subprocess.run([str(pull.find_tool("openscad")), "--backend=Manifold", "--hardwarnings", "-D", f"sw={sw}", *whole, "--export-format", "binstl",
                    "-o", sys.argv[1], str(pull.HERE / "founder-feel.scad")], check=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
