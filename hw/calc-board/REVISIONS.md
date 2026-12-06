# Calc board: how it grew

Three revisions of the board are in this folder. Each one is kept as it was, so a reader can open them side by side
in KiCad. Only the newest one is in work. Do not order from an old one.

| Revision | Date | File | Board | Parts | Tracks | Vias | State |
|---|---|---|---|---|---|---|---|
| 1 | 2026-11-26 | `rev1/calc-board-rev1.kicad_pcb` | 80.0 x 111.4 mm, 4 layers | 188 | 3116 | 606 | draft, never made |
| 2 | 2026-11-30 | `rev2/calc-board-rev2.kicad_pcb` | 80.0 x 115.5 mm, 4 layers | 234 | 4148 | 717 | signed (`RELEASE-rev2.md`), never made |
| 3 | 2026-12 | `calc-board.kicad_pcb` | 80.0 x 116.2 mm, 4 layers | 284 | 4971 | 856 | in review (`RELEASE-rev3.md`) |

The sizes are the box around the outline, with the tab at the bottom end. The numbers come from the board files.

## Revision 1: the first routed board

The first board with every track in. Its purpose was a first price from a board house.

- The screen was not chosen: J2 is a 7-pin row of holes.
- The two wheels (ENC1, ENC2) have a footprint that was not yet compared with the part's drawing.
- No contacts for a cradle, no fiducials, 11 test points.

## Revision 2: the screen, the cradle and a safe off state

46 more parts. No part of revision 1 went away. Signed two times: the second sign-off has the mended cell switch.

- **Screen:** J2 is the 10-way FPC connector for the Sharp memory LCD. U16 (TPS61222) makes the panel's 5 V from the
  cell. U18, a flip-flop, holds the panel's on/off bit while the processor is off.
- **Screen power:** U17 (TPS3839) watches the cell's voltage, and Q11 to Q14 switch the panel's supply, so the panel
  goes off in the correct order when the cell is low. JP1 is a link between the 3.3 V converter and its rail.
- **Cell switch:** Q15 and Q16 (with R101 to R103) hold the switch off for a reversed cell.
- **Charger:** R13 is an NTC near the cell, so the charger stops when the cell is too hot or too cold.
- **Cradle:** J12, five contacts on the bottom end face, for USB and 5 V from a dock.
- **Add-on ports:** a 200 mA resettable fuse (R56), 100 ohm in each signal, pull-ups for the Qwiic bus.
- **Factory:** three fiducials, nine more test points (TP12 to TP20), the wheels' footprint from the part's drawing.
- The board is 4.1 mm longer.

## Revision 3: protection and "everything in"

50 more parts. No part of revision 2 went away.

- **Static protection:** an ESD diode on each signal of the pin row and the SAO port (D33 to D41), an ESD array at
  each Qwiic port (U20, U21), and places for 12 more diodes (D20 to D31, not fitted).
- **Keys and wheels:** 1 k between each key line or wheel line and the processor (R110 to R127).
- **USB input:** a surge diode (D32, SMF24A). The USB-C connector changed to HC-TYPE-C-16P-CB0.8.
- **Processor:** one 100 nF at each supply pin (C102 to C106) and a second 4.7 uF on the 1.1 V net (C101).
- **Cell switch:** JP2, an open link across the switch, for rescue.
- **Small things:** the pin row has 7 pins (8 before), the Schottky diodes have smaller pads, L1's footprint has a
  dot for its marked end, the case screws are M3.
- The board is 0.75 mm longer.
- The schematic is now drawn with real wires, one sheet for each block, in `sch/` (`sch/calc-board.pdf`).
