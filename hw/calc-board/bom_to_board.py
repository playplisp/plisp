# status: draft
"""Copies each part's BOM fields from the netlist to its footprint on the board, so that the BOM from KiCad has them.

    "<KiCad>/bin/python.exe" hw/calc-board/bom_to_board.py [--check] [BOARD.kicad_pcb]

calc_board.py is the one source of the value and of the fields (Source, LCSC, MPN, Note, DNP); the golden netlist carries them. KiCad's
BOM and tools/hw/bom_export.py (the JLCPCB and PCBWay files) read the board's footprints, so the fields go there too:
LCSC, MPN, Source, and Manufacturer (the maker's name from bom-catalog.json, that is, from the parts catalog). A part
with DNP = yes is marked "do not populate" and "exclude from BOM" on the board; a part with Source = board (copper
only) is marked "exclude from BOM" and "exclude from position files".
--check changes nothing and exits 1 if the board is not as the netlist says. The gate does not need it: bom_check.py
compares the same fields and marks with no KiCad.
"""

import json
import sys
from pathlib import Path

import pcbnew

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bom_check  # noqa: E402

BOARD = HERE / "calc-board.kicad_pcb"
FIELDS = ("Source", "LCSC", "MPN", "Manufacturer", "Note")


def main():
    check = "--check" in sys.argv
    catalog = json.loads(bom_check.CATALOG.read_text(encoding="utf-8"))["parts"]
    want = {}
    for ref, value, fp, fields in bom_check.parts(bom_check.NET.read_text(encoding="utf-8")):
        f = {k: fields.get(k, "") for k in FIELDS}
        f["Manufacturer"] = bom_check.maker(f["LCSC"], catalog)
        want[ref] = (f, fields.get("DNP", "").lower() in ("yes", "true", "1"), fields.get("Source") == "board", value)
    path = next((a for a in sys.argv[1:] if not a.startswith("--")), str(BOARD))   # another board file: for a trial copy
    board = pcbnew.LoadBoard(path)
    diff = []
    for fp in board.GetFootprints():
        ref = fp.GetReference()
        if ref not in want:
            diff.append(f"{ref}: on the board, not in the netlist")
            continue
        f, dnp, copper, value = want[ref]
        if fp.GetValue() != value:               # a chosen part changes the value's text: the board must say the same
            diff.append(f"{ref}.Value: board {fp.GetValue()!r}, netlist {value!r}")
            if not check:
                fp.SetValue(value)
        for k, v in f.items():
            has = fp.GetFieldText(k) if fp.HasField(k) else ""
            if has != v:
                diff.append(f"{ref}.{k}: board {has!r}, netlist {v!r}")
                if not check:
                    fp.SetField(k, v)
                    fp.GetField(k).SetVisible(False)
        flags = (fp.IsDNP(), fp.IsExcludedFromBOM(), fp.IsExcludedFromPosFiles())
        wanted = (dnp, dnp or copper, dnp or copper)
        if flags != wanted:
            diff.append(f"{ref}: DNP / not in BOM / not in position files are {flags}, must be {wanted}")
            if not check:
                fp.SetDNP(wanted[0])
                fp.SetExcludedFromBOM(wanted[1])
                fp.SetExcludedFromPosFiles(wanted[2])
    if check:
        for d in diff[:20]:
            print(d)
        print(f"board against netlist, BOM fields: {len(diff)} differences")
        return 1 if diff else 0
    pcbnew.SaveBoard(path, board)
    print(f"{len(diff)} fields and marks set on the board")
    return 0


if __name__ == "__main__":
    sys.exit(main())
