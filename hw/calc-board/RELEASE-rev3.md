# Calc board revision 3: the release checklist

> **Revision 3, in review.** This board is public for review (CADR-0302). Its release gate is not green, and no
> board has been made from these files. Do not order from them until this line is gone. How the board grew from
> revisions 1 and 2: `REVISIONS.md`.

Revision 3 is "everything in" (the maintainer, 2026-11-30; `docs/workstreams/WS-HW/rev3-plan.md`). No board is ordered before
revision 3 is signed. Revision 2 stays as it is at its tag `calc-board-rev2-final-2` (`RELEASE-rev2.md`).

**Final** means three things, all true:

1. `python hw/calc-board/release_gate.py` shows every item green.
2. `python hw/calc-board/release_gate.py --sign` wrote `RELEASE-rev3.lock`, and that file is on `main`.
3. The commit that brought that lock to `main` has the sign-off's tag. A tag is never moved: each sign-off of changed
   hardware gets the next one, and the lock names it (`"sign"`, `"tag"`).

| Sign-off | Tag | Merge commit on `main` | What |
|---|---|---|---|
| none yet | `calc-board-rev3-final` | | |

After a sign-off, a change to one of the locked files (the board, its rules, the netlist, the circuit's source, the BOM
files, the footprint list, our own footprints, the rigs' probe map, `rev3-signoff.json`, the gate itself) makes the
hardware gate's row "calc-board release" red until the gate is run and signed again. Before the first sign-off the row
only prints that the board is in work.

| # | Item | Green when | Owner |
|---|---|---|---|
| 1 | BOM | `bom_check.py` with no option passes; `tools/hw/bom_export.py --check` passes (the JLCPCB and PCBWay files are current) | WS-HW |
| 2 | Footprints | No footprint has PLACEHOLDER in its name. Every footprint has a row in `footprint-sources.json` with the drawing it was compared with and the date | WS-HW |
| 3 | ERC and DRC | The circuit's check passes. KiCad's check shows 0 faults and 0 open connections with the project's rules, and again with JLCPCB's limits (`jlc-rules.kicad_dru`) | WS-HW |
| 4 | Revision 3's changes | The screen plug J2 is on the back at (40.0, 38.6) and the slot for its tail is in the outline (plan row 1); 17 or more 1 k resistors, 12 or more ESD diode places, two four-line ESD arrays (row 2); L1 has the footprint with the dot (row 4); the four cover holes (row 8); the surge diode (row 9); the IO row has 7 pins; the SAO header and both Qwiic ports are complete (CADR-0284). Still true from revision 2: the wheels' footprint, the PSRAM's catalog number, the 1.5 mm switch in the case's model, 3 fiducials, the two tooling holes | WS-HW |
| 5 | Shells | The hardware gate's rows pass: connector openings, mould pull, two-part mould, shells alike, case fit, KiCad and OpenSCAD sync | case lane |
| 6 | Factory test pads | `hw/factory/rigs/probe-map.json` agrees with the board's test pads to 0.05 mm | WS-FK |
| 7 | Docking contacts | J12, the five contacts on the bottom end face (CADR-0173, CADR-0218), on its nets and at the bottom edge on the centre line | WS-HW |
| 8 | Board checker | The layout checker (class C2, JLC rules) gives this very board 85 or more overall, 100 % connected, no hard rule failed (CADR-0281). `rev3-signoff.json` holds the score and the board's hash | WS-HW |
| 9 | The gate before an order | Each of the six lines of `rev3-plan.md` section 5 is done or waived by the maintainer, with its evidence in `rev3-signoff.json`; the fit audit is green | the maintainer, WS-HW |

What the gate's files cannot show, and so a person checks before the sign-off (plan rows 3, 5, 6, 10): the ring of bare
ground copper at the edge; a 100 nF capacitor at each supply pin of the processor; the cell's and the speaker's sockets
open away from their parts; the thermistor's place.

Open points on 2026-12-05 (first full run: items 1, 3, 4, 5, 6, 7 and 8 green; 2 and 9 red):

- Item 2: `R_0805_2012Metric` (R132, the 0 ohm link at the port) has no row in `footprint-sources.json`: compare its
  lands with the part's sheet.
- Slow signals have short pieces on the ground layer (about 155 mm in 16 nets). CADR-0134 wants that layer whole
  (CADR-0283, consequences): lay them elsewhere, or ask the maintainer.
- `calc-board.kicad_pro` has every net class at 0.1 mm clearance, the board's least. Give the classes their own
  values again where the routed board allows it.
- Hand placement changes: U15 to the front (CADR-0285); R33 (the 10 k pull-up of USB_ALERT) to the
  front at (29.9, 4.8).
- The back's silkscreen art had a revision 3 pass on 2026-12-05 (`hw/enclosure/ink/rev3.py`): the same art, the
  labels where revision 3 has the parts, "rev 3". the maintainer has not yet seen it on a picture he approved.
- M3 screws and a board 0.75 mm longer at the bottom (CADR-0292, the plastics card; `route2/hand/m3.py`, 2026-12-05):
  the board has it; `calc.scad` does not yet, so `sync.py` shows the outline and the three holes as differences until
  the plastics change is merged into this branch. `s2_prep.py`'s front nut and front foot numbers are still the old
  ones (they come from `board-params.json` after that merge). The 1:1 print must be the one made after this change.
- From the schematic review (`REVIEW-rp2350-rev3.md`): check the regulator corner's layout against the RP2350
  datasheet section 6.3.8.1; show L1's dot on the assembly drawing; confirm at order time which silicon the bought
  RP2350B is (erratum E9).
- The fit audit's report (`hw/mech/REPORT.md`) lists the drawing numbers not yet read (line 4 of the gate before an
  order wants none undecided).
