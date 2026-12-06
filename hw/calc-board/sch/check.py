# status: draft
"""Gate check for the drawn schematic: draws the whole set again in a scratch folder (book.py: every sheet against the
netlist, the whole set, KiCad's ERC), then says if a sheet in this folder is not what the layout files draw now."""
import sys
import tempfile
from pathlib import Path

import book

HERE = Path(__file__).parent


def main():
    with tempfile.TemporaryDirectory() as d:
        out = Path(d)
        ok = book.main(["book.py", str(out)])
        for new in sorted(out.glob("*.kicad_sch")):
            old = HERE / new.name
            if not old.is_file() or old.read_bytes() != new.read_bytes():
                print(f"{new.name} is stale: run `python book.py` in hw/calc-board/sch and commit the result")
                ok = False
    print("drawn schematic: " + ("ok" if ok else "FAULTS"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
