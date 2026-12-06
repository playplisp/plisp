# status: draft
"""The board as a 1:1 paper print, front and back, for laying the real parts on it (line 3 of the gate before an order).

    uv run --no-project --with pymupdf python hw/calc-board/print1to1.py OUT.pdf [BOARD.kicad_pcb]

Two Letter pages (they also fit A4): the front, then the back as seen from the back. Each has the lands, the parts'
outlines and the board's edge at scale 1, and a 50 mm bar to measure after printing at 100 %. Needs kicad-cli (KICAD_CLI,
or KiCad 10's default place on Windows).
"""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import pymupdf

HERE = Path(__file__).resolve().parent
CLI = os.environ.get("KICAD_CLI", str(Path.home() / "AppData/Local/Programs/KiCad/10.0/bin/kicad-cli.exe"))
PT = 72 / 25.4
PAGE = (612, 792)


def main():
    out = Path(sys.argv[1])
    board = Path(sys.argv[2]) if len(sys.argv) > 2 else HERE / "calc-board.kicad_pcb"
    doc = pymupdf.open()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        for side, layers, more in (("Front", "F.Mask,F.Fab,Edge.Cuts", []), ("Back, seen from the back", "B.Mask,B.Fab,Edge.Cuts", ["--mirror"])):
            pdf = Path(tmp) / f"{side[:4]}.pdf"
            r = subprocess.run([CLI, "pcb", "export", "pdf", "--layers", layers, "--mode-single", "--black-and-white", "--ev",
                                *more, "-o", str(pdf), str(board)], capture_output=True, text=True)
            if r.returncode != 0 or not pdf.exists():
                raise SystemExit(f"print1to1: kicad-cli failed: {r.stdout}{r.stderr}")
            src = pymupdf.open(str(pdf))
            clip = pymupdf.Rect()
            for d in src[0].get_drawings():       # the sheet is larger than the board: keep what is drawn
                clip |= d["rect"]
            clip = (clip + (-3, -3, 3, 3)) & src[0].rect
            w, h = clip.width, clip.height
            page = doc.new_page(width=PAGE[0], height=PAGE[1])
            x0, y0 = (PAGE[0] - w) / 2, 60 + (PAGE[1] - 60 - 40 - h) / 2
            page.show_pdf_page(pymupdf.Rect(x0, y0, x0 + w, y0 + h), src, 0, clip=clip)
            page.insert_text((36, 30), f"Calc board revision 3, {side}. Print at 100 % (no fit to page).", fontsize=11)
            page.insert_text((36, 46), "The board is 80 mm wide. The bar below must measure 50 mm.", fontsize=9)
            by = PAGE[1] - 24
            page.draw_line((36, by), (36 + 50 * PT, by), width=1)
            for k in range(0, 51, 10):
                page.draw_line((36 + k * PT, by - 5), (36 + k * PT, by + 5), width=0.7)
            page.insert_text((36 + 50 * PT + 8, by + 3), "50 mm", fontsize=9)
            src.close()
        doc.save(str(out))
    print(f"print1to1: wrote {out}")


main()
