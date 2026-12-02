---
title: Test stations · Repair
---

::: {.text #rr-how}
## Who repairs a station, and the rules

This book is for the line lead, or the technician the line lead names. The operators use the stations (the first
book); they never open one.

1. **Switch the station off first:** unplug the 20 W charger at the back. Wear the wrist strap on the grounded mat.
2. **One station at a time.** Put a sign on it: 维修中 Under repair. The line keeps running on the others.
3. **Every part is held by screws into brass inserts** (M3, and M2.5 for the circuit boards). No glue, no snaps that
   break. Turn a screw until it stops, then stop: the insert holds it. Too tight strips the plastic round the insert.
4. **The cradle arm snaps in by hand,** with no tools and no screws. Its braces are part of it: a worn arm is swapped
   whole for a spare.
5. **After every repair, prove the station** (the last section) before it tests another unit.
6. Write each repair on the repair sheet: the date, the station, what you changed, and the old part's label.
:::

::: {.text #rr-open}
## Opening and closing a station

The station is a base with a screen frame leaning on its front. The computer sits inside the base; the spares drawer
runs under it.

**To open the base:**

1. Pull the spares drawer out fully and set it aside.
2. Turn the station onto its back on a soft cloth.
3. Take out the four M3 screws in the bottom plate. Lift the plate straight up: the computer board and the drawer
   rails come out with it. The instrument board stays in the base, screwed under its top, parts facing down.

**To take off the screen frame:** with the base open, take out the two M3 screws inside the base's front wall. The
frame comes away forward. The back plate (four M3 screws) covers the screen. The two small boards for the lights (FL)
and the buttons (FR) sit on posts on the back plate's rear face; their cables go down into the base.

**To close:** the reverse. Check the screen's cable runs through its slot without a sharp bend before the frame goes
back. Slide the drawer in until it stops.
:::

::: {.text #rr-swap}
## Swapping a part

| Part | How | Then |
|---|---|---|
| A saver, the USB-C cable, a pin | The operator does this from the drawer (the first book, "Spares and savers") | Scan the new part's label |
| The cradle arm | Squeeze its two braces together and lift it out; squeeze the spare's braces, push it down between the frame's walls until both sides click | Prove the station |
| The screen | Open the frame, unplug its cable, lift it out of the frame, fit the spare | Prove the station |
| The instrument board | Open the base, unplug its cables, take out the four M2.5 screws under the base's top, fit the spare parts down | Prove the station |
| A light pipe or a button cap | Take off the frame and its back plate; the pipe or cap lifts out of its hole from behind | Prove the station |
| The computer | Open the base and swap the whole computer for the spare one we send, already loaded | Check the station's name on the screen; prove the station |
| The charger | Any 20 W USB-C charger that gives 9 V | — |

**The station's name (S1, S2 or the parts tester)** is read from a file named `role` on the USB stick in the front
port. After swapping the computer, check the screen shows the right name. If it shows **no role**, the stick is
missing its `role` file: put back that station's own stick.
:::

::: {.text #rr-prove}
## Proving a station after a repair

1. Switch on. Wait for the ready light.
2. Run the start-of-shift checks: the checker board (S1), then every golden unit and every known-bad unit in its
   marked box.
3. Each must give its own expected result. The station logs the check.
4. Only then take the 维修中 sign off.

**If a check still fails,** stop. Take a photo of the screen and send it to us on WeChat, with the repair sheet.
:::
