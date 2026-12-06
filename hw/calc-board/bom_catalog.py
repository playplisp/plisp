# status: draft
"""Writes bom-catalog.json: the rows of the JLCPCB / LCSC parts catalog for the part numbers of the calc board's BOM.

    python hw/calc-board/bom_catalog.py            # needs the jlcparts database on this machine

Why: a part number must come from the catalog, not from memory (the maintainer, 2026-11-27). bom_check.py checks every BOM
line against bom-catalog.json, which is small and in git, so the check runs on any machine and in CI. Only this script
writes that file, and it copies rows from the real database: for a number that the database does not have it writes
nothing and exits 1. Do not edit bom-catalog.json by hand.

The database: the open jlcparts catalog (https://yaqwsx.github.io/jlcparts/, file cache.sqlite3; how to download it:
docs/workstreams/WS-HW/README.md). Path: the variable JLCPARTS_DB, or the place below. It is read only.
"""

import json
import os
import re
import sqlite3
import sys
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
DB = Path(os.environ.get("JLCPARTS_DB", Path.home() / "AppData/Local/plisp-tools/jlcparts/db/cache.sqlite3"))
OUT = HERE / "bom-catalog.json"


# Numbers that the jlcparts database does not have (JLCPCB's assembly catalog does not list the part), read from the
# part's own page at lcsc.com on the date given. JLCPCB fits such a part when it is ordered into the JLCPCB parts
# library first (its "pre-order" / global sourcing), or when it is consigned. A row goes here only from the page
# itself, never from memory. C5333729 on 2026-11-29: LCSC's page says "Not available now". findchips.com on the same day:
# Mouser (878-APS6404L-3SQR-SN) has 106372 at $2.25 to $2.90. The price here is Mouser's highest, for every quantity.
LCSC_PAGES = {
    5333729: {"mpn": "APS6404L-3SQR-SN", "maker": "AP Memory", "package": "SOP-8", "category": "Memory / PSRAM",
              "description": "64Mbit SOP-8 Memory RoHS; SPI;QPI; 2.7V~3.3V", "stock": None, "library": "consign", "preferred": False,
              "price": "1-:2.9", "page": "https://www.lcsc.com/product-detail/C5333729.html", "read": "2026-11-29"},
}


def main():
    if not DB.exists():
        raise SystemExit(f"no parts database at {DB}: set JLCPARTS_DB (docs/workstreams/WS-HW/README.md)")
    text = (HERE / "calc-board.net").read_text(encoding="utf-8")
    wanted = sorted({int(n) for n in re.findall(r'\(name "LCSC"\)\s+"C(\d+)"', text)})
    db = sqlite3.connect(f"file:{DB.as_posix()}?mode=ro", uri=True)
    rows = db.execute("select lcsc, mfr, manufacturer, package, category, subcategory, description, stock, library_type, preferred, price, fetched_at "
                      f"from jlc_components where lcsc in ({','.join(map(str, wanted))})").fetchall()
    found = {r[0] for r in rows} | set(LCSC_PAGES)
    missing = [f"C{n}" for n in wanted if n not in found]
    if missing:
        raise SystemExit(f"not in the catalog ({DB.name}): {', '.join(missing)}. Nothing written.")
    newest = max(r[11] for r in rows if r[11])
    out = {
        "what": "Rows of the jlcparts catalog for the calc board's BOM. Written by bom_catalog.py; do not edit by hand.",
        "source": "https://yaqwsx.github.io/jlcparts/ (cache.sqlite3)",
        "database file date": datetime.fromtimestamp(DB.stat().st_mtime, timezone.utc).strftime("%Y-%m-%d"),
        "newest row fetched": datetime.fromtimestamp(newest, timezone.utc).strftime("%Y-%m-%d") if isinstance(newest, (int, float)) else str(newest),
        "parts": {f"C{r[0]}": {"mpn": r[1], "maker": r[2] or "", "package": r[3], "category": f"{r[4]} / {r[5]}", "description": r[6],
                               "stock": r[7], "library": {"base": "basic", "expand": "extended"}.get(r[8], r[8]), "preferred": bool(r[9]),
                               "price": r[10]} for r in sorted(rows)},
    }
    out["parts"].update({f"C{n}": row for n, row in LCSC_PAGES.items() if n in wanted and f"C{n}" not in out["parts"]})   # the database's row wins
    OUT.write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"wrote {OUT.name}: {len(rows)} parts from the catalog of {out['database file date']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
