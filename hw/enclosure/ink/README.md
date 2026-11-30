# The calc board's ink

the maintainer approved the two sides on 2026-11-25 ("ok yes please propagate the view change and the silkscreen change throughout the project").

| File | What |
|---|---|
| `silk-art.json` | The art: filled shapes, even-odd, white only, mm, board3d.json's frame (both sides as seen from the front) |
| `labels.json` | Every key label that is in the art; the gate compares it with calc.scad's legends |
| `rotated-keys.json` | The 18 keys whose switch is turned 90 degrees, so that the symbol beside it has room |
| `make.py`, `art.scad` | The step into calc.scad. After new art: `make.py`, `../board3d.py`, the gate |
| `gen.py.txt`, `export.py.txt` | The silkscreen lane's design and export, kept for a revision (they run in a folder named `sketch` beside a checkout) |

Fonts: Fredoka, Atkinson Hyperlegible Mono, Pacifico, all SIL Open Font License 1.1 (as the lane says); only outlines are here.

Left out on purpose: FCC, CE, bin and "made in" (the compliance review); the labels of the chips, until they are placed.
"does not run doom (yet)" is on the list for a lawyer before any board is ordered.
