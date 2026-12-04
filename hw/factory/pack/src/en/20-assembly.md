---
title: Hand assembly
---

::: {.text #order}
## The order

The machines fit every surface-mount part, the wheels included. S1 tests the bare board. Then the hands do four
steps, S2 tests the unit and writes its firmware, and the label and the box come last. (A shelled run adds the shell,
the screws and S3 before the label.)

| Step | What | Time |
|---|---|---|
| H2 | Screen | about 40 s |
| H3 | Speaker | about 20 s |
| H4 | Cell check | about 10 s |
| H5 | Cell | about 25 s |
| S2 | Station test | on the station's screen |
| H8 | Label and box | about 30 s |

There is no H1, H6 or H7 on the first run: the fab places the wheels, and there is no shell and no screws. The
numbers do not move, so that the shelled run's sheets match.
:::

::: {.step #h2 scene=h2-screen}
## H2 · Screen

1. Gloves or finger cots on. Hold the panel by the glass edges only. Never touch the film or the cable's bonded ledge.
2. Test it at the parts tester first: its cable tail in the clamp, contacts down, the clamp fully shut. The tester
   draws white, black and a checker. Any line or dot stuck dark or light: red tag, red tote.
3. Open the latch of the screen's FPC connector (J2, on the front, under the screen).
4. Put the cable in, **contacts down**, fully home, and close the latch.
5. Bend the cable only between 0.8 mm and 6.0 mm from the glass, and never toward the front.
6. Peel the adhesive frame's liner and lay the panel on the white outline on the board. Press the frame, not the glass.

**Check:** the panel sits square in its outline, with no gap over 0.3 mm at any edge. The latch is closed, and the
peel-off protector, if there is one, is still on.
:::

::: {.step #h3-plug scene=h3-plug}
## H3 · Speaker, 1 of 2: plug first

1. Test the speaker at the parts tester first: plug it into the tester's SH socket and listen for the short tone. No
   tone, or a rattle: red tag, red tote. Unplug it.
2. Turn the board face down on the grounded ESD mat.
3. Hold the speaker on its edge beside its marks, cone away from you, liner still on.
4. Push the lead's plug into its SH socket (circled) until it clicks. Do this **before** the speaker goes down: once it
   is down there is no room for a finger at the plug.

**Check:** the plug is fully home, with no gap.
:::

::: {.step #h3 scene=h3-lay}
## H3 · Speaker, 2 of 2: lay it down

1. Peel the liner off the speaker's foam adhesive ring (fitted by the maker, BOM line CS-11).
2. Swing the speaker down on its lead end into the white bracket marks below "speaker :sound".
3. Press around the ring for 3 s. Never press the cone.
4. The lead lies flat along its path, with no loop over a part.

**Check:** the speaker sits inside its marks. No lead crosses a foot, a test pad or a hole.
:::

::: {.step #h3-done scene=h3-speaker-done}
## H3 · Done right

The speaker sits square in its marks and its two leads run short and flat to the socket.
:::

::: {.step #h4 scene=overview-back}
## H4 · Cell check

1. Plug the cell into the parts tester's GH socket. Its plug fits one way only.
2. Read the tester's light. Green: go to H5. Red: put the cell in the sand bucket at once and call the line lead. **Never** the general waste or a plastic bin.
3. Look at the cell: no swelling, dent, cut or bent tab. Any of those goes into the sand bucket, even if the light is green.

**Check:** only cells with a green light and a flat, clean pouch reach H5.
:::

::: {.step #h5-plug scene=h5-plug}
## H5 · Cell, 1 of 2: plug first

1. Stick the two stretch-release strips (BOM line CS-13c) on the cell's flat face, inside its edges, with their pull tabs out at the
   end away from the leads. Liners stay on.
2. Hold the cell on its edge beside its marks.
3. Push the lead's plug into its GH socket (circled) until it clicks. Do this **before** the cell goes down: once it
   is down there is no room for a finger at the plug.

**Check:** the plug is fully home, with no gap. The pull tabs stick out where the next person can find them.
:::

::: {.step #h5 scene=h5-lay}
## H5 · Cell, 2 of 2: lay it down

1. Peel the strips' liners.
2. Swing the cell down on its lead end into the white corner marks by "cell :battery".
3. Press the pouch flat with the palm for 3 s. Never press with a fingertip or a tool.
4. The leads lie flat in their path to the plug.

**Check:** the cell sits inside its corner marks. No adhesive shows past the cell's edge, except the pull tabs.
:::

::: {.step #h5-done scene=h5-cell-done}
## H5 · Done right

The cell sits square in its marks. The leads leave the cell's sealed end and run in a short, flat curve to the plug.
:::

::: {.text #h8-prep}
## Before H8: fold the boxes

The boxes and their inserts arrive flat. Fold a tray of them before the shift, at a clean table away
from the line, so that H8 only packs.

{{box fold}}

Then fold a stack of each insert that H8 step 3 lists, and
pack each sleeve: from the bottom, the safety card, the keycap sheet, the two stickers, the thank-you card face up on top.
Do steps 1 to 6 only: the lid stays open until H8. Stack folded boxes no more than 5 high, so the walls do not crush.

**Check:** the walls stand square, no crease is torn, and the insert sits flat with no gap at its edges.
:::

::: {.step #h8 scene=h8-label}
## H8 · Label and box

1. S2 prints the unit's label. Put it in the white "serial" box on the back, square to the box's edges (no more than
   2° off). The name box stays empty for the owner.
2. Scan the label. The station checks that it matches the unit's chip ID.
3. Pack the unit in the box, in this order:

   {{box pack}}

4. S2 also prints the **box label**: the warehouse barcode and the same serial. Stick it in the label box on the
   bottom of the shipping box, square to its edges.
5. Scan the box label. The station checks that its serial matches the unit's label. A box with no box label, or one
   that does not match, never leaves the bench.

**Check:** both labels are straight and in their boxes, and both scans beeped green.
:::
