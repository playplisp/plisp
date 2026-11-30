# enclosure/ - perfboard handheld case (HWD1-T3, HW-4)

`perfboard-calc.scad` is a parametric case for the 80 x 120 mm perfboard unit in
`docs/workstreams/WS-HW/parts/perfboard-calc.md`: top shell, bottom shell and 26 printed key caps.
Outer size (board 80 x 120 + 2 x 0.5 clearance + 2 x 2.0 wall; the height follows from the derived
back cavity and the key stack): **85 x 125 x 20.6 mm with the LiPo SHIM (`shim = true`, the
default and the planned unit), 85 x 125 x 18.7 mm without it (`-D shim=false`)**. The lanyard tab
(`tab_l` = 9 mm) sticks out past the bottom edge, so add 9 mm in Y: 85 x 134 mm. Every number is a named variable at the top of the file, with its source in a
comment. `check()` holds `assert()` calls for the fit, the key stack, the display and the Pico
stack; a violated assert fails the render.

## Parameters that matter

`board_*`, `clr`, `wall`, `back_min` (8 mm; the real back cavity `back_cavity` is derived), `shim`,
`plate`, the display block
(PB1-02 geometry, parts file section 7, `panel_standoff` 2.3), the key block (`key_pitch` 12.7,
`sw_body` 3.5, `sw_total` 4.3, `key_gap` 6), the cap block (`cap_*`), the Pico stack
(`pico_standoff`, `pico_pcb`, `usb_conn_h`, `usb_conn_w`, `shim_h`), `cell_*`, `wheel_*`,
`speaker`, `tab_l`.

## Key caps, and why

A 6 x 6 x 4.3 mm switch under a plate leaves the plunger below the outer face, so a finger cannot
press it. Each key therefore has a printed cap: an 8.0 x 8.0 x 1.0 mm flange and a 5.0 mm stem that
passes through a 5.4 mm hole in the plate. A blind 3.7 mm x 0.3 mm socket in the flange underside
centres the cap on the 3.5 mm plunger, so the seated flange underside is the plunger tip minus
0.3. The flange is wider than the hole, so the shell holds the caps in.

Stack, from the board front face (mm): switch body top +3.5; plunger tip +4.3; flange underside,
seated, +4.0 (0.5 above the body: 0.3 travel + 0.15 spare is asserted); flange top +5.0; plate
inner face +5.5 (travel 0.3 + margin 0.2); outer face +7.1 (plate 1.6); stem top +8.6 key up (1.5
above the face), +8.3 pressed (1.2 above). Stem 3.6 long, cap 4.6 tall. Flanges are 4.7 mm apart.
Part `keycaps` prints all 26 on the 12.7 mm grid, flange down, no support. No legends yet: label
with tape or paint.

## Display

The PB1-02 panel (56 x 39 x 2.0) sits `panel_standoff` = 2.3 mm above the board: back face +2.3,
glass front +4.3. **The builder puts a foam or tape pad 2.3 mm thick under the glass** (the case
has nothing under it). It is held in the plane by three ribs on the inside of the plate (left,
right, top of the outline, 0.3 mm clear of it) that reach from the inner face (+5.5) down to +3.1,
that is 1.2 mm below the glass front (asserted > 1.0), so they overlap the panel edge in z. Four
small z-stop pads inside the outline corners (outside the window) end at +4.5, 0.2 mm above the
glass front, so the plate cannot press on the glass. The bottom edge (pin ledge, where wires
solder) has no rib. The window is the 50 x 25 viewing area, chamfered outward.

## Render and print

- Gate (from the repo root): `uv run --frozen --project hw python tools/hw/gate.py`. Rows
  `perfboard-calc-top`, `-bottom` and `-keycaps` are in `hw/gate.toml`.
- By hand: `openscad -D 'part="top"' -o top.stl perfboard-calc.scad` (also `"bottom"`, `"keycaps"`,
  `"assembly"`). `assembly` shows both shells and ghosts (board, display, switches, seated caps,
  Pico, header plastic rows, SHIM and its USB socket, cell, capacitor strip).
- Preview-only parts (no gate row, never printed): `assembly_section` cuts through the centre of key
  column 2 (`-D section_x=<x>` moves the cut across X, keeping x < section_x; `-D section_y=95.5`
  cuts across Y through the Pico centre line and shows the +X wall USB opening, the Pico, SHIM and
  header rows; the capacitor strip is included); `assembly_back` is the top shell and the ghosts
  without the bottom shell (use the camera rotation [180, 0, 180], X is then mirrored, so the USB
  end is on the left). Do not commit STL or PNG files. `back_force` (> 0) overrides the derived cavity; it exists only to prove
  that the asserts can fail.
- `top` is exported flipped: outer face on the bed. `bottom` prints back face down. 0.2 mm layers,
  3 perimeters, no support. M2.5 self-tapping screws go in from the back.

## Assembly notes

- **Pico on the back, partly behind the display glass: trim the Pico header pin tails flush on the
  FRONT of the board where the Pico is behind the glass (x 28 to 68, y 85 to 106; the glass is
  x 12 to 68, y 78 to 117), or they touch the display, which sits 2.3 mm above the board.** The
  rest of the Pico (x 68 to 79) is outside the panel.
- **Pico stack on the back (components face the floor).** The Pimoroni LiPo SHIM solders to the
  back (parts-free side) of the Pico, so it sits between the Pico and the perfboard and adds to the
  standoff. From the board back face, going toward the floor:
  - With the SHIM (`shim = true`): `pico_standoff` 2.5 (header plastic) + `shim_h` 2.5 (assumed:
    SHIM PCB, parts and JST socket) + `pico_pcb` 1.0 + micro-USB socket `usb_conn_h` 2.8 = 8.8 mm.
    The cavity is derived as `max(8, stack + 0.7, USB relief bottom wall)`: 9.9 mm here, set by the
    11 x 7 plug relief needing 1.0 mm of wall below it (stack + 0.7 would give 9.5). Clear below the
    socket 1.1 mm. USB socket centre 7.4 mm below the board back face (4.5 mm above the case back: 11.9 - 7.4).
  - Without the SHIM (`shim = false`): 2.5 + 1.0 + 2.8 = 6.3 mm in the 8 mm minimum cavity (1.7 mm
    clear). USB centre 4.9 mm below the board back face (5.1 mm above the case back).
  The USB height differs by `shim_h` between the two builds: print the build that matches the unit.
  **Mount assumed by these numbers:** the Pico on pin headers with their plastic spacer
  (`pico_standoff` 2.5), and the SHIM between the Pico and the board (`shim_h` 2.5). If the builder
  mounts differently (for example the SHIM flush with no spacer), change those two variables before
  printing, or the USB opening is off by up to 2.5 mm.
  Asserts check the full additive stack (+ 0.5 mm), 1.0 mm of wall below and above the relief, and
  that the relief stays clear of the top shell lip seat. **The SHIM's power button has no opening
  yet** (later item). The SHIM ghost length (`shim_l`) is assumed and only drawn in `assembly`.
- **Not modelled:** the 10 capacitors themselves (only their strip, below), the MAX98357A amp, the
  speaker and the thumbwheel. Free height on the front of the board: 5.5 mm under the plate (board
  front to plate inner face); 2.3 mm under the display (board front to panel back face).

## Pico across the board, USB at the right (HWD1-T5)

The display's 30 pins are bent to the back and pass through a slot in the board. So the Pico lies
ACROSS the board, mostly under the display (x 28 to 68 of its x 28 to 79), and the area behind the
slot stays free for rework.

**Frame for every number below:** board lower-left corner = (0, 0), seen from the FRONT of the case,
X to the right, Y up, mm. Z (height) is measured from the back face of the case. "Right" is the +X
side wall. **The back view is mirrored in X: when you turn the case over, that wall is on your
LEFT.** The USB opening is in the +X wall of the **bottom shell**.

| Item | x0 .. x1 | y0 .. y1 | z (above the case back) |
|---|---|---|---|
| Display pin slot in the board (source: assembly guide, from the Newhaven datasheet page 3) | 20.5 .. 59.5 | 73 .. 75.5 | through the board |
| Capacitor strip, on the back of the board (10 capacitors, 5 mm tall) | 20.5 .. 59.5 | 76 .. 84 | from the board back face down 5 mm (z 6.9 .. 11.9 with the SHIM; 5.0 .. 10.0 without) |
| Pico PCB (`pico_l` 51 x `pico_w` 21, long axis along X, `pico_yc` 95.5) | 28 .. 79 | 85 .. 106 | PCB 5.0 .. 6.0 below the board back face with the SHIM, 2.5 .. 3.5 without |
| Micro-USB socket (centre y = 95.5, 7.5 wide) | 75 .. 80.3 (overhangs the PCB by 1.3) | 91.75 .. 99.25 | centre 4.5 with the SHIM, 5.1 without |
| SHIM (`shim_x0` .. `pico_x1`, at the USB end; `shim_l` 20 assumed) | 59 .. 79 | 85 .. 106 | between the board and the Pico, 2.5 thick |
| LiPo cell (36 x 29 x 5, on the floor) | 22 .. 58 | 44.5 .. 73.5 | 2 .. 7 |
| Cell pocket ribs | 20.4 .. 59.6 | 42.9 .. 75.1 | 2 .. 4.5 |
| Row-0 switch leg zone (legs 6.5 x 4.5 apart, `key_leg_*`) | 5.0 .. 75.0 | 66.75 .. 71.25 | at the board back face |
| USB inner cut 9 x 4.5, in the +X wall (bottom shell) | wall | 91 .. 100 | 2.25 .. 6.75 (with the SHIM); 2.85 .. 7.35 (without) |
| USB plug relief 11 x 7, outer half of the +X wall (bottom shell) | wall | 90 .. 101 | 1.0 .. 8.0 (with the SHIM); 1.6 .. 8.6 (without) |
| Thumbwheel slot 14 x 4 in the +X wall (top shell; placeholder) | wall | 35 .. 49 | 14.5 .. 18.5 with the SHIM; 12.6 .. 16.6 without |
| Header plastic rows (2 x `header_w` 2.54 wide, full Pico length, `pico_standoff` 2.5 tall, directly under the board) | 28 .. 79 | 85 .. 87.54 and 103.46 .. 106 | board back face down 2.5 |
| Board ledge notch (bottom shell; removes the ledge for the header plastic and SHIM) | 76 .. 80.5 (`pico_x1 - 3`) | 84 .. 107 (`pico_y0 - 1` .. `pico_y1 + 1`) | ledge z 10.4 .. 11.9 (with the SHIM; 8.5 .. 10.0 without) |

Wall height. With the SHIM: the bottom shell wall is z 0 .. 13.5 (the inner half stops at 12.5 for
the lip seat) and the top shell wall z 13.5 .. 20.6. Without the SHIM: bottom 0 .. 11.6 (inner half
to 10.6), top 11.6 .. 18.7. The relief has 1.0 mm of wall below it and 4.5 mm above it to the lip
seat (2.0 mm without the SHIM). The wheel slot has 1.0 mm below it (to the split line) and 2.1 mm
above it, in both builds. The two
openings are in different shells and 41 mm apart in Y (5 mm is asserted). `wheel_z_above_board`
changed from 2.5 to 3.0 so that the slot keeps 1.0 mm of wall below it. The outer size is
unchanged: 85 x 125 x 20.6 mm with the SHIM, 85 x 125 x 18.7 mm without.

The ledge notch exists because the Pico header plastic (and the SHIM) runs to within about 0.1 to
0.4 mm of the PCB end, directly under the board back face, where the board ledge (x 78 .. 80.5)
would otherwise be. The board stays supported by the ledge on both sides of the notch and by the
four posts. Do not close the notch by moving the Pico away from the wall (`pico_end_inset`): the
USB socket front must stay within 0.5 mm of the inner wall face (asserted).

The Pico lower edge (y 85) is 9.5 mm above the slot top (8 mm asserted, `pico_slot_gap`), 1.0 mm
above the capacitor strip, 13.75 mm above the row-0 leg zone and 9.9 mm above the cell pocket ribs.
The cell moved up to sit just below the capacitor strip (`cell_gap_y` 2.5 from the strip). The
cell pocket ribs lie under the pin slot in XY but on the floor: the cell top is 4.9 mm below the
board back face with the SHIM (3.0 mm without). Keep the bent display pins and wires short enough
to clear it.

## Placeholders: measure on the real parts

- Thumbwheel slot (14 x 4, 30 mm below the key field top, 3.0 mm above the board): a placeholder
  until the real wheel sample is measured (encoder memo section 2).
- The display pin slot, the capacitor strip (10 capacitors, 5 mm tall) and the switch leg length
  and spacing (`key_leg_dx`, `key_leg_dy`).
- `pico_standoff`, `pico_pcb`, `usb_conn_h`, `usb_conn_w`, `shim_h` (and whether the SHIM really
  adds its full height between Pico and board), the Pico position (`pico_yc`, `pico_end_inset`) and
  the connector overhang (`pico_usb_over`).
- Screw hole positions (4 mm from the board corners), board thickness 1.6, switch plunger height
  and travel (0.3 assumed), switch leg clearance, the cell size.
- The Pico no longer overlaps the back of key row 0 (the old 4 mm overlap is gone). Check the switch
  legs on the real board.

## Later items (out of scope here)

Snap fits, key legends, charger cut-outs, a button opening for the LiPo SHIM.
