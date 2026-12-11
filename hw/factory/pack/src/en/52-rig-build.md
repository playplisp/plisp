---
title: Test stations · Build your own
---

::: {.text #rb-what}
## What this book is for

Every station is open: the printed parts, the parts list, the software and this book are the same files we use. A
partner factory, a school or anyone can build their own stations from them. The sources are linked from
playplisp.com/how-to-clone.

A set is one S1, one S2 and the parts tester (S3 joins later, for runs with a shell). Build and prove one set before you build more.
:::

::: {.text #rb-parts}
## The parts

Everything a set needs, from the same list as our own kit. [E] marks a price we estimated, not one we were quoted.

{{kit}}
:::

::: {.text #rb-print}
## Printing the parts

- **Printer:** any printer with a bed of at least 250 × 210 mm. Rig parts print with organic supports where a part needs
  them; the print files (3MF) already have them set. (The calculator's own printed parts differ: they print with no
  supports.)
- **Material:** PLA for every part.
- **Colours:** each station in its own colour, so a part on the bench says where it belongs: **S1 black, S2 muted scarlet, S3
  (later, for runs with a shell) sparkly gold.**
- **Print the fit test pieces first** (the joint, the arm's snap, the USB-C holder). If a fit is tight or loose,
  change the printer's settings before you print the large parts.
- **Brass inserts:** press each M3 and M2.5 insert in with a soldering iron, straight, flush with the surface.
:::

::: {.text #rb-assemble}
## Putting a station together

1. Fit the brass inserts in every printed part.
2. Screw the computer board onto the bottom plate's tall standoffs. Screw the instrument board under the base's top,
   on its four posts, parts facing down, its long header to the back.
3. Put the screen into the frame and run its cable through the slot. Drop the three light pipes (natural PLA) and the
   two button caps into their holes from behind, then screw the back plate on: it holds them. Screw the FL and FR
   boards onto the posts on the back plate's rear face, LEDs and keys toward the plate.
4. Screw the frame onto the base's front from inside, two M3.
5. Lower the bottom plate into the base, the board's ports to the back opening, and screw it in with four M3.
6. Slide the drawer onto its rails until it stops. Fill its pockets (the first book, "Spares and savers").
7. Build the station's cradle or bed of nails, and plug its cable into the instrument board.
8. Cradle stations: set the head locator once. Put the M3 nut in the hex pocket in the spine's front, hang the locator
   under the spine's top end on the M3 × 16 bolt and washer, finger tight. Seat the golden unit, shut the arm: the
   head drops onto the locator's stud. Slide the locator until the five pins sit on the five pads with the head flat,
   then tighten the bolt. Open and shut three times: the pins land on the pads each time.
9. S2 only: fit the two Qwiic testers. Plug a Qwiic cable into each tester's socket. Put the tester marked **L** (0x50)
   in the slot marked **L 50**, face out, at the open mouth above the slot, then slide it down until it stops. Put the
   **R** tester (0x51) in the slot marked **R 51** the same way. Do not swap them: the test tells the ports apart by the
   address. The cables stay on the cradle; a worn cable is a spare from the drawer.
:::

::: {.text #rb-software}
## Loading the software

1. Download the station image (the rig image release) from the source page.
2. Write it to the computer's built-in memory over its USB-C port, with the computer maker's free tool.
3. On an empty USB stick, make a text file named `role` holding one word: `S1` or `S2` (`S3` later, for runs
   with a shell). The parts tester needs no stick: it is a small board on USB to S2. Put the stick in the
   station's front port. The station reads its name from it and never guesses.
:::

::: {.text #rb-first}
## The first check

A new station is proved the same way as a repaired one: the checker board, then the golden and known-bad units, each
with its expected result (the second book, "Proving a station after a repair"). Ask us for golden and known-bad
units, or build them as the source page shows.
:::
