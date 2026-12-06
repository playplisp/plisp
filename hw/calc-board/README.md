# calc-board: the p'lisp calc board (U-CALC-CS), first netlist

**A draft before the schematic freeze (IP-5). Do not order from it.** It is not a decision: the
decisions are the CADRs and gates it cites. The second wheel is CADR-0106 (the maintainer accepted it on 2026-11-24).

| File | What it is |
|---|---|
| `calc_board.py` | The circuit as SKiDL code; its sources are at the top |
| `calc-board.net` | The golden netlist |
| `check.py` | Gate check: the pin map against the netlist, KiCad's RP2350B symbol and `calc-device/src/pins.rs` |
| `place.py` | The seed of the board file: parts placed, no tracks. Run one time; `sync.py` also uses it when there is no board file |
| `calc-board.kicad_pcb`, `.kicad_pro` | **Revision 2** (CADR-0193): the parts placed by `place.py` on the taller outline, **not routed**, a draft. The sync, parity and BOM checks read it; it has no `[[pcb]]` row until it is routed |
| `rev1/calc-board-rev1.kicad_pcb`, `.kicad_pro` | **Revision 1**, routed, a draft (2026-11-26), kept as it was: in the gate as a `[[pcb]]` row only. Its outline, netlist and BOM are no longer compared with anything. Do not order from it without a new check |
| `rev2/calc-board-rev2.kicad_pcb`, `.kicad_pro` | **Revision 2** as it was signed (2026-11-30), kept as it was: in the gate as a `[[pcb]]` row only. Do not order from it |
| `REVISIONS.md` | What changed from revision 1 to 2 to 3, with the numbers of each board |
| `sch/` | The drawn schematic of revision 3: one layout file for each sheet, `book.py` draws and checks the set against the netlist, `calc-board.pdf` is the result |
| `routing/` | How revision 1's tracks were made, step by step, and what is weak in them: `routing/README.md` |
| `sync.py` | Gate check: KiCad's board and calc.scad agree |
| `parity.py` | Gate check: the board has the netlist's parts, footprints and pin-to-net joins |
| `plisp.pretty/` | A placeholder wheel footprint. Its pads are not from a datasheet |

## In it

RP2350B with its core regulator, crystal and decoupling; 16 MB flash and 8 MB PSRAM (chip select
GPIO 47); USB-C, dual-role (CADR-0151); a directly scanned 5 x 6 matrix with 26 keys and no diodes; two
wheels; a MAX98357A; debug pins. No radio and no accelerometer.

## Proposed here (each needs its owner's yes)

| Item | Proposal |
|---|---|
| Left wheel | A, B, switch on GPIO 23, 24, 25. The right wheel stays on 17, 18, 19 |
| USB-C part | GCT USB4505-03-0-A, mid mount, 1.0 mm offset: in the middle of the case's thickness to 0.02 mm. Its drawing recommends a 0.80 mm board. In the jlcparts database of 2026-11-19 as LCSC C6582300: 47 in stock, $1.28 for one; JLCPCB fits it (the BOM in `calc_board.py`) |
| USB present, charge status | GPIO 29 and 30 |
| Amp shutdown | A 100k pull-down on GPIO 27, so the amp is off at reset. **Conflict:** CONTRACTS §19.13 has GP27 not driven (the perfboard breakout is always on), so today's firmware is silent on this board. It must drive GP27 high first |
| Amp supply | VSYS, as on the perfboard unit |
| Battery sense | 1M / 1M and 100 nF on GPIO 41: provisional values |
| ADC_AVDD | One more 100 nF than parts line CS-21 counts: check against RP-008280 |

The RP2350A fallback (CADR-0062 decision 4) does not fit this map: it puts the right wheel's switch
on GPIO 23, the A has no GPIO above 29, and two wheels exceed its pins (CADR-0106, Hardware).
Sound stays on the fallback too (the maintainer, 2026-11-24): its pin plan keeps the amp and speaker
(the I2S three, shutdown and volume: five pins) and frees pins by another way, such as the key-scan chip.
L1's polarity mark (CS-20) is checked at layout, not here.

## Open, and how it is marked

| Input | Gate | Here |
|---|---|---|
| Battery, charger, 3.3 V regulator | DG-9 | Connector `PS1`, "POWER BLOCK OPEN" |
| Panel and its capacitors | CADR-0043 quote | Connector `J2`, logic pins only |
| USB host role, link | CADR-0151 | CC chip, 5 V boost, switch, ESD part; Q1 to Q3 cut the port's VBUS while HOST_N is low and USB_5V_EN is high |
| Key switch, layout | DG-2 | XKB TS-1187A, 5.1 mm, as the case models |
| Wheel footprint | A sample or Mitsumi drawing | `SIQ-02FVS3_PLACEHOLDER` |
| 32.768 kHz crystal, cradle pads | DG-10, CADR-0021 | Absent |

## Picture

```
"<KiCad>/bin/python.exe" hw/calc-board/place.py hw/build/calc.kicad_pcb
kicad-cli pcb render --side bottom -o hw/build/calc.png hw/build/calc.kicad_pcb
```

`place.py` seeds the board from calc.scad's numbers (CADR-0133): outline, holes, 26 keys, wheels, USB-C and
front ink, locked, on four copper layers (CADR-0134). The other parts are only parked: some are over the cell or the speaker.
No tracks. The seed was committed one time (2026-11-26) and KiCad owns the board from then: the command above, with
another output path, is for a picture of the seed only.

In GCT's drawing the USB4505's signal lands start at the edge of its board cutout. The footprint here stops them 0.2 mm
short of it (lands 0.9 mm long), so that copper is 0.2 mm from the edge as the board's rule wants. To settle with the fab
and the maker's drawing before an order (`routing/README.md`, "What is weak").
