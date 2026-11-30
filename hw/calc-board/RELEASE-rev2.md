# Calc board revision 2: the release checklist

the maintainer, 2026-11-29: "how do we make sure we can say 'final for real this time' when handing work back to the board
design agent".

**Final** means three things, all true:

1. `python hw/calc-board/release_gate.py` shows every item green.
2. `python hw/calc-board/release_gate.py --sign` wrote `RELEASE-rev2.lock`, and that file is on `main`.
3. The commit that brought that lock to `main` has the sign-off's tag. A tag is never moved: each sign-off of changed
   hardware gets the next one, and the lock names it (`"sign"`, `"tag"`).

| Sign-off | Tag | Merge commit on `main` | What |
|---|---|---|---|
| 1 | `calc-board-rev2-final` | 2ea69fe2 (PR 797) | the first sign-off |
| 2 | `calc-board-rev2-final-2` | 7624bc22 (PR 809) | the cell's reverse-polarity drive and the charger's thermistor (CADR-0219) |

The quote pack and an order are made from the newest sign-off's commit.

After that, a change to one of the locked files (the board, its rules, the netlist, the circuit's source, the BOM
files, the footprint list, our own footprints, the rigs' probe map, the gate itself) makes the hardware gate's row "calc-board release" red. The release is open again until
the gate is run and signed again. Before the first sign-off the row only prints that the board is in work.

| # | Item | Green when | Owner |
|---|---|---|---|
| 1 | BOM | `bom_check.py` with no option passes (every line a real part of the catalog, none open); `tools/hw/bom_export.py --check` passes (the JLCPCB and PCBWay files are current) | WS-HW |
| 2 | Footprints | No footprint has PLACEHOLDER in its name. Every footprint has a row in `footprint-sources.json` with the drawing it was compared with and the date | WS-HW |
| 3 | ERC and DRC | The circuit's check passes. KiCad's check shows 0 faults and 0 open connections with the project's rules, and again with JLCPCB's limits (`jlc-rules.kicad_dru`, from jlcpcb.com/capabilities/pcb-capabilities, read 2026-11-29) | WS-HW |
| 4 | Open items of revision 2 | The screen plug J2 is at (40.0, 35.6); both wheels have the footprint SIQ-02FVS3; the PSRAM has a catalog number; the case's model has the 1.5 mm switch; 3 fiducials are on the board; the two holes the fixture's pins use are there: the keyring's hole H1 at (4.6, 2.8) and the outline's lower right cut-out at (62.0, 111.9) | WS-HW, case lane |
| 5 | Shells | The hardware gate's rows pass: connector openings, mould pull, two-part mould, shells alike, case fit, KiCad and OpenSCAD sync | case lane |
| 6 | Factory test pads | `hw/factory/rigs/probe-map.json` (the places where the S1 to S3 rigs' pins touch) agrees with the board's test pads to 0.05 mm | WS-FK |
| 7 | Docking contacts | The circuit has J12, the five contacts on the bottom end face (CADR-0173; how: ASK-0156), on CRADLE_DP, CRADLE_5V and CRADLE_DM, at the bottom edge on the centre line (x 40.0). The back pads J11 stay for the rigs. Found 2026-11-29 on the maintainer's question: rev 2 as routed had only J11 | WS-HW, case lane |

The lock cannot guard against its own removal. A PR that deletes it shows that in its diff, and the row is red when
the tag is there and the lock is not. The case's model is not locked (the case lane works on); items 4 and 5 judge
it at every run. A row of `footprint-sources.json` says that the lands were compared with the maker's drawing, not
that a real part was tried on a board: that is the first boards' job.

What the gate does not judge: the notes that `bom_check.py` prints (a weak part choice, low stock), the ink's
least line width (JLCPCB asks for 0.15 mm; KiCad has no check for a drawn shape), and a look at the first boards.
