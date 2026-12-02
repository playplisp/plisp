# calc.scad: the case for the calc board

**Draft (`hw/STATUS.md` stage 2). Nothing is printed before the maintainer's yes.** Outside: 85 x 114 x
13.2 mm (116.4 at the middle of the bottom curve), plus 0.5 mm of wheel on each side and 1.5 mm of key. The perfboard case stays as it is,
because it holds a Pico 2 with micro-USB.

**One board, and one shell (`shell.scad`) in two variants (CADR-0158, CADR-0161), the `unit` variable:**

| | `unit = "CS"`: Crowd Supply (`U-CALC-CS`) | `unit = "SH"`: shelled (`U-CALC-SH`, for a larger run) |
|---|---|---|
| Sold as | A bare board that works as it is (`part = "bare"`). A backer may print this shell and these keys | In the moulded shell, with keys |
| Board, wheels, cell, USB-C | One board, 80 x 111.4: straight sides (a tab would catch a finger) and the shell's curve at the bottom, with two 2.4 mm screw holes there. Wheels on its back, 2.4 mm behind the middle of the side; the dial centre 4.25 mm inside the edge, so the part's outer lands (3.98 outward, Mitsumi's "Land Dimensions", partly read off the drawing) end 0.27 mm inside it. Bare, 3.0 mm of the wheel shows | The same |
| Shell | One shape, the same walls, lean and ribs. A 1.25 mm scoop at each wheel: 0.5 mm past the side, 1.75 mm past the scoop, 3.1 detents | The same |
| Screw posts of the front (`post_type`) | `nut`: a plain M2 nut, tapped into a pocket. Or `tap`: a screw that cuts its own thread | `insert`: brass, put in by the factory |
| Screws | Four M2 x 10 machine screws from the back | The same four |

**The bare board's ink (the maintainer, 2026-11-25):** white only, one art for each side, in `ink/` (its README). `label_white` and
`label_back` are the 2D parts. The two versions of 2026-11-24 (tan, white pills) are gone.

Both are 13.2 mm. The wall at the scoop and the flap over each wheel are about 1 mm: look at them on the first print. The board is 0.3 mm from the wall there. The 0.27 mm from a
land to the board's edge is for the fab to accept. The board's own edges are as the fab routes them: ask for smooth ones, and feel them on the first board. No
formed or moulded cover for the bare board's cell or screen (dropped 2026-11-24, for cost); a flat
stick-on sheet over the cell is proposed.

Parts: `top`, `bottom`, `bezel` (black), `keys` (26 tops), `keys_main` and `keys_shift` (the two
symbols as inlays), and the preview parts `assembly`,
`assembly_back`, `exploded`, `bare`. The gate renders the printed parts and `assembly`. `hw/calc-board/place.py` still has the old
board outline, key grid and wheel position.

| In it | How |
|---|---|
| Two wheels | Level with the middle of the screen and 2.4 mm behind the middle of the thickness; the stock dial. The bottom wall is open above the slot so that the board drops in, and a flap of the top shell closes it |
| Side ridges | Four grip bars on each side above the wheel, 2.1 apart, over the whole flat of the side: 0.8 mm proud at the split, about 0.55 at the ends, with pointed ends so they print face down and leave the mould (the maintainer, 2026-11-28: the fading 0.45 mm ridges were "insubstantial") |
| USB-C | Centre of the top wall, in width and in thickness, with a 0.5 mm recess for the plug. The port is modelled from the HCTL HC-TYPE-C-16P-CB0.8 (board rev 3; the GCT USB4505's shell, 0.8 into the board, not 1.0) |
| Speaker | Four corners (it is stuck down) and a grille, for a 30 x 20 x 3 mm placeholder |
| Key tops | The simulator's wide flat keys: 14.3 x 12.2 mm, and 11.6 x 9.1 mm in the top row. Two symbols on a key: the key's own, and its SHIFT meaning in gold above it, 0.6 mm inlays for a two-colour print; the moulded keys are pad-printed instead. A flange keeps them in. Drawn for a mould (2026-11-28): 1.1 degrees on every side, hollow from below (1.2 mm walls), a tube stem onto the plunger, a relief over the screen's cable on the top row's middle two keys |

Not from a part or a datasheet, so measure first: the board outline, the speaker (a placeholder), the panel outline and window (K1 is an
estimate), the plug, the cell (DG-9) and the switch height. The parts on the back of the board have
1.4 mm above the cell and 2.6 mm above the speaker; their heights are not checked. Every key moves the plunger 0.25 mm.

Four M2 x 10 machine screws from the back, at the places of `screws`: the keyring hole (4.6, 100.4), a 2.4 mm hole at (75.2, 103.1), and
(18, -2.6) and (62, -2.6). Two posts where four keys meet, 7 8 4 5 and ( ) x /, hold the board between the bottom and the front (0.05 mm of
air). Every large key's flange is cut back at its corners, so there are still two key shapes (the maintainer: easy for the factory). A one-piece
keypad, located by these two posts, is the next idea.

## The shell (`shell.scad`; CADR-0159, CADR-0161)

**Both halves slide straight out of a two-part mould, and every face leans at least 1 degree.** `pull.py` (in the gate) checks both on the
mesh: in every column along the pull a part is one solid run, and no face taller than 0.03 mm leans less. The shell before this one had
6,185 mm² of such faces; now 0. It does not check the keys' draft, the steel's own shape or wall thickness: `mould.py` checks the keys' draft
(2026-11-28). `shells.py` (in the gate) fails when
the moulded and the printed shell differ anywhere but at the front's screw posts, or when the source asks which unit it is anywhere but
at `post_type`. `fit.py` checks, for both, that the halves, the board, the parts and the keys (up and pressed) share no space.
A fit check is not a tolerance check.
`print_check.py` fails when a face of the printed shell hangs out more than 45 degrees, but for the back's round edge at the bed and the bridges in the screw heads' recesses.
The bezel is a black label on the face (CADR-0162): a recess for an inlay prints in the air.

| Feature | Moulded |
|---|---|
| Draft | Walls 2 degrees, in and out; posts, ribs and holes 1.1; side openings 3.1. A textured finish asks 3 degrees: one number, `m_wall_deg`. Not chosen |
| Lip | 1.5 mm high, 0.95 thick, 0.2 of air, inside the bottom's rim (1.05 left outside it). It stops at the wheels, USB-C, the two Qwiic slots and the cradle window. It is a lap, not a tongue in a two-sided groove: there is 0.3 mm between it and the board. The DFM review asks 2.5 mm of wall there (ABS 1.14), which needs a wider case. Fits PC's minimum (1.02), not ABS's |
| Openings | USB-C, a Qwiic slot at each side (J8, J9), and the cradle window in the bottom end (J11, CADR-0173). `openings.py` checks each against its plug. No opening for the IO row (J6) or the SAO header (J7): they are on the back and not fitted, and the first runs ship bare (2026-11-29). Revisit if either is fitted: J7 is a named waiver in `openings.py` |
| Screw posts, back | Tubes of 4.2 with a collar of 6.7 round the head's recess (0.1 mm of floor held it before), and ribs or gussets |
| Screw posts, front, `insert` | 5.0 boss with ribs. Hole 3.14 at the mouth, 3.5 deep, for an M2 tapered insert (SPIROL Series 14 short: 2.92 long, 3.58 over the knurl; its guide: hole 3.12 at the mouth, 3.00 at the end, insert length + 0.8 deep, so 3.72). 0.2 short of that depth: the front is 1.2 thick over it. 5.0 is the least boss in Albany County's chart; SPIROL's best is twice the insert, 7.2, and there is no room. Ask the maker |
| Screw posts, front, `nut` | A round post with a hexagonal pocket, 2.0 deep, open toward the board: the front prints face down, so it has no roof and no support (the maintainer, 2026-11-25; the first one, a slot from the side, could not print). The nut is tapped in and six sides grip it. `nut_w` comes from the test fixture, `part = "nut_test"`: two rows of nine pockets, 4.20 to 3.80 across by 0.05, on the same posts. Not measured. The lower posts are cut straight through beside the keys: the pocket is open there and grips five sides (the maintainer, 2026-11-25: "covering 4 sides of a hex nut is plenty if the fit is right"). The fixture has both kinds. The screw pulls the nut toward the board, so the press fit holds the front on; a drop of glue is the reserve |
| Screw posts, front, `tap` | 4.0 boss, 1.72 hole |
| The two where four keys meet | Plain posts on both sides of the board, no screw and no hole (the maintainer, 2026-11-25): an insert needs 5.0, a nut 4.6, and there is 3.2 |
| Posts under the keys | Crosses of 0.75 ribs; no solid lump is left |
| Board | Stands on 16 ribs, 0.75 at the top and 0.97 at the foot (60 % of the floor), and the posts. Six posts and two crosses hold it down: its side edges are free to lift a little |
| Wheel slot | A straight slot open to the split; a flap of the top closes it above the dial: 0.8 to 1.0 thick, the thinnest wall in the case. The recesses of the two top screws' heads reach up to 0.95 into the back's round edge: the rim is sharp there. The scoop is deepest at the split |
| Flange of a key | Cut back 5.8 mm round (was 3.7) at each corner of a large key, for the ribs |

Not done, from the DFM review (2026-11-25): one wall thickness (2.0, 1.6, 1.4), texture, key gap and tolerances, weld lines, gate, ejectors,
labels, static. The printed shell lost its hooks, clips, tabs and shelf: it is the same shape now.

## The wheel: the part's own 14.5 mm dial

Mitsumi's drawing (SIQ series, "DIMENSIONS", SIQ-02FVS3; read 2026-11-24): dial 14.5 mm, 2 mm thick,
its top 4.0 mm above the board, 15 detents, 18 ridges; body 10.3 mm wide, 3.85 mm outward of the dial
centre and 7.25 mm inward. **The part's own black dial with 18 ridges, no custom part** (the maintainer, 2026-11-24): it still clicks 15 times a turn, so ridges and clicks do not line up.

the maintainer, 2026-11-24: enough of it shows that one thumb swipe does several detents, and as little as
possible beyond that; no board or body shows. The exposed rim is a chord of 2 sqrt(out (D - out)) and
a detent is pi D / 15 of rim:

| Dial | Out | Exposed chord | Detents in the chord |
|---|---|---|---|
| 14.5 | 1.6 mm | 9.1 mm | 3.0 (the rule's limit) |
| **14.5** | **1.75 mm (past the scoop)** | **9.4 mm** | **3.1** |
| 14.5 | 2.0 mm | 10.0 mm | 3.3 |
| 14.5 | 2.5 mm | 11.0 mm | 3.6 (the most that keeps the body behind 0.7 mm of wall) |
| 18.6 | 4.65 mm | 16.1 mm | 4.1 |
| 28 | 9.35 mm | 26.4 mm | 4.5 |

The thumb's width adds to the swipe. How it feels, and how a thumb pushes it in for the click, are
not known before a part is in hand.



## Thin: 13.2 mm (the maintainer, 2026-11-24)

| Layer, from the back | mm | Was |
|---|---|---|
| Back wall | 1.6 | 2.0 |
| Behind the board: 500 mAh cell 423040 (4.2) and 1.4 to spare | 5.6 | 8.0 |
| Board | 1.2 | 1.6 |
| Above the board: the Sharp module on its 1.3 mm frame (1.64) and 0.46 of air; the switch (XKB TS-1187A-B-A-B, 1.5, cover 0.9) and a key at full travel fit under it with 0.85 mm to spare, so the keys reach down that 0.85 mm (2026-11-28) | 3.4 | 5.5 |
| Front | 1.4 | 1.6 |

USB-C is 0.2 mm behind the middle (rev 3's port sits 0.8 into the board) until the rev 3 shell sets the stack again. The switch: 1.5 tall, cover 0.9 (XKB's drawing); assumed: travel (0.25), the panel
(the Sharp module, 1.64 thick on a 1.3 mm frame, so 0.46 under the front plate), the speaker (3.0). **The cell:** 500 mAh (the maintainer, 2026-11-24). Type 423040, 40 x 30 x 4.2 mm, 530 mAh typical, 500
minimum (a maker's listing, AS-423040; not a chosen part), is modelled. The 503035 (35 x 30 x 5.0)
would leave 0.6 to spare.
No part may stand on
the back of the board over the cell. A cell swells with age: ask its maker how much room it needs. An
80 x 111.4 x 1.2 mm board bends more than a 1.6 mm one under the keys: 11 posts hold it from the floor
(the maintainer, 2026-11-24), round the cell and the speaker. Over the cell (40 x 30 mm) there is none.

**The board:** straight sides and a curved bottom, the keyring hole, three 2.4 mm screw holes, two 1.6 mm peg
holes per wheel, no part on the back under a dial or a body. It is `hw/calc-board/`, checked by `sync.py`.

## How it is held (the maintainer, 2026-11-24)

One hand holds it and its thumb works a wheel while the other hand presses keys. It can also be held
so that an index finger rolls the wheel. The stage 3 grip test, left and right hand: thumb reach and
roll; index finger roll; a press from each; and whether the fingers of the holding hand touch the
other wheel by accident (CADR-0106, "Revisit when").

## The simulator's face

the maintainer, 2026-11-24: the case matches the simulator. From `calc-sim/src/app.rs` and the theme
"midnight": the outline (6.1 mm corners, a bottom that drops 2.4 mm in the middle), the purple, the
black bezel, the key grid, colours and legends, at 85 mm for the 504 pt body. The differences:

| Simulator | Case | Why |
|---|---|---|
| Screen fills the bezel (68 mm) | 61 x 31 mm window in the same bezel | The K1 panel's estimated viewing area |
| 1.2 mm between keys, 2.0 mm rim | 1.8 mm and 3.1 mm | Plastic between the keys, and room for the flanges |
| No edge shown | Outer edge fillets: 3 mm at the back, 1 mm at the front (the maintainer, 2026-11-24) | So that it does not cut into hands. The wheel slot and USB edges have none yet. The bottom shell prints back down, so the first layers of the 3 mm fillet overhang |
| "hold 2 s: OFF" on C | Absent | Too small to print |
| Gray wheel, about 22 mm, a third out | 14.5 mm. Black | the maintainer, 2026-11-24 (the wheel section) |

A wide key on one small switch may tilt when it is pressed at its edge: look at it in the test print.
The board becomes 80 x 111.4 with the new key positions: stage 4.

## Opening it: the board is the reveal (the maintainer, 2026-12-01)

"For Adafruit and SparkFun there's ideally the magic of unscrewing the case and pulling out the beautiful board." The
moulded shell, like the printed one, opens with ordinary screws (the four M2 x 10 from the back): no glue, no one-way
snaps, no welded or heat-staked joint. With the screws out, the halves part and the board lifts out whole, with nothing
to cut or pry. A change that makes the shell harder to open, or the board harder to lift out, needs his yes.

## The printed case's seam and bed edges (the maintainer, 2026-12-02)

the maintainer: "I remember the 3d printing guides saying to purposefully leave a little gap where two shells meet". The Library's
printed back and front (`fdm_edges`) have a reveal round the seam, a 45 degree groove 0.4 mm deep on the front's edge and 0.25 mm on the back's (whose rim is
thinner), so
halves that do not line up perfectly read as a shadow line. Each half's bed edge is a 45 degree chamfer up to where its round
edge turns past 45 degrees, so the first layers' squash (elephant's foot) does not show and the round no longer hangs out over
the bed. The moulded shape keeps the flat back and its rounds (`fdm_edges` false, the default); its polish comes from the
edge radius and the texture.
