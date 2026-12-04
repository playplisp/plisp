---
title: Cosmetic standard
---

::: {.text #zones}
## Zones on the first run

There is no shell, so the owner sees the whole board. **Zone A covers the front and the back of the board, the
screen, the keys and the wheels.** **Zone B is the board's two sides and its USB-C end, with the port**, which the owner
sees only side-on. **Zone C is the bottom edge with the docking pads.** Each limit below names its zone; most are zone A's. Measure a defect with the defect card only after
you have seen it at 30 cm.
:::

:::: {.criterion #wires class=2 zone=A}
## Cell and speaker leads

::: {.limit}
Each lead lies within 1.5 mm of the board along its path and crosses no part, foot, pad or hole. The plug is fully home, with 0 mm of gap.
:::

::: {.target scene=wires-target}
Short, flat, in the path, plug home.
:::

::: {.acceptable scene=wires-acceptable}
The leads stand up to 1.5 mm off the board, but stay in the path and cross nothing. Ship.
:::

::: {.defect scene=wires-defect}
The leads loop out past the foot and over the board's edge. They will catch, chafe and pull the plug.
:::
::::

:::: {.criterion #cell class=2 zone=A}
## Cell position

::: {.limit}
The cell sits inside its corner marks, at most 0.5 mm off and 1° turned. Its adhesive shows 0 mm past the pouch.
:::

::: {.target scene=cell-target}
Square in its marks.
:::

::: {.acceptable scene=cell-acceptable}
0.5 mm to one side, still inside the marks. Ship.
:::

::: {.defect scene=cell-defect}
2.5 mm off and turned 4°: over its marks and toward the foot. Rework: peel it off and use a new pad. Never re-use the
old pad.
:::
::::

:::: {.criterion #key class=2 zone=A}
## Key switches

::: {.limit}
Each switch sits flat: its top at most 0.2 mm higher on one side than the other (about 2°), and level with its
neighbours within 0.2 mm.
:::

::: {.target scene=key-target}
Flat and level with its row.
:::

::: {.acceptable scene=key-acceptable}
Tilted about 2°, which is 0.2 mm across the switch. You can only see it from the side. It works. Ship.
:::

::: {.defect scene=key-defect}
Tilted 8°: one side lifted off its pads. Reject. The station may pass it today, but the joint will crack.
:::
::::

:::: {.criterion #click class=2 zone=A}
## Key click (press every key)

::: {.limit}
Press each key straight down with a fingertip. The brass button stands 0.6 mm above its black body (±0.1 mm) and is
centred within 0.2 mm. It travels about 0.25 mm with one crisp click, and springs back at once. No key is stuck,
mushy, double-clicking or scratchy. Compare with the golden unit's feel when in doubt.
:::

::: {.target scene=click-target}
Centred, standing proud, one crisp click, springs back.
:::

::: {.acceptable scene=click-acceptable}
The button sits 0.15 mm off centre in its body, but clicks and returns like the golden unit. Ship.
:::

::: {.defect scene=click-defect}
The button is sunk into its body and gives no click: it is stuck down. Reject (the station may have missed a key that
stuck after its test).
:::
::::

:::: {.criterion #wheel class=2 zone=A}
## Scroll wheels

::: {.limit}
Each wheel sits square to the board, tipped at most 2°, with its gap to the board's edge even to within 0.2 mm. It
turns freely through a full turn both ways, with 15 even clicks a turn: no rub, no skipped or doubled click, no wobble
you can feel.
:::

::: {.target scene=wheel-target}
Square to the board, even gap, free turning, even clicks.
:::

::: {.acceptable scene=wheel-acceptable}
Tipped about 2°: you see it only from the side. It turns freely with even clicks. Ship.
:::

::: {.defect scene=wheel-defect}
Tipped about 9° and lifted off the board on one side: a joint is open, and the wheel rubs. Reject.
:::
::::

:::: {.criterion #usb class=2 zone=B}
## USB-C port

::: {.limit}
The port sits flat on the board and square to its edge: tipped at most 2°, standing out past the edge the same on both
sides to within 0.2 mm. Inside: no debris, flux or bent contact, looking straight in under the light. Its four legs
are soldered, with no bridge and no ball. A C plug goes in and out smoothly, with a positive click, both ways up.
:::

::: {.target scene=usb-target}
Flat, square, clean inside.
:::

::: {.acceptable scene=usb-acceptable}
Tipped about 1.5°: you see it only by sighting along the board's edge. A plug goes in smoothly both ways. Ship.
:::

::: {.defect scene=usb-defect}
Tipped about 7°: the rear legs have lifted off their pads. The port will break off with use. Reject.
:::
::::

:::: {.criterion #square class=2 zone=B}
## Turned on the board: USB-C port and scroll wheels

::: {.limit}
Look straight down on the back. The USB-C port is square to the board's edge: turned at most 1°, which is 0.15 mm
across its 9 mm face. A scroll wheel may turn more, at most 3°, because a wheel is round: a small turn moves only its
body, and it still clears the edge and clicks evenly. The port is held tighter because a plug, the rigs' cables and
later the shell's opening must all line up with it; a turned port strains the plug and its joints every time.
:::

::: {.target scene=square-target}
Port and wheel both square to the edge.
:::

::: {.acceptable scene=square-acceptable}
Port turned about 0.7°, wheel turned about 2.5°: both inside their limits. Ship.
:::

::: {.defect scene=square-defect}
Port turned about 3°: one side stands out past the edge more than the other, and a plug goes in at an angle. Reject,
even though the wheel beside it (turned about 2.5°) would pass.
:::
::::

:::: {.criterion #screen class=2 zone=A}
## Screen face

::: {.limit}
No scratch seen at 30 cm on the screen's face: 0 mm allowed. No dust, hair or fibre under the protector or the front film. Dust on
top of the protector is not a defect: blow it off at the ionizing fan.
:::

::: {.target scene=screen-target}
Clean, with no marks.
:::

::: {.acceptable scene=screen-acceptable}
A speck of dust on top of the protector film, which moves when you blow it. Blow it off at the ionizing fan, look
again, and ship.
:::

::: {.defect scene=screen-defect}
A scratch on the face. Reject, whatever its length. If you are not sure whether it is on top or under the film, put
the unit in the doubt tray.
:::
::::

:::: {.criterion #ink class=2 zone=A}
## Ink: smudges and extra ink

::: {.limit}
No smudge or extra ink you can see at 30 cm. Measure with the card: a mark smaller than its 0.1 mm dot is allowed, at most 1
on each face. A bigger mark, or a second small one on the same face, is a reject.
:::

::: {.target scene=ink-target}
Clean purple and clean white, nothing in between.
:::

::: {.acceptable scene=ink-acceptable}
A speck of ink smaller than the card's 0.1 mm dot, found only with the loupe. It does not count. Ship.
:::

::: {.defect scene=ink-defect}
An ink smudge about 1 mm across on the purple, seen at once at 30 cm. Reject.
:::
::::

:::: {.criterion #lines class=2 zone=A}
## Ink: thin lines (the outlines round the key groups)

::: {.limit}
Every line is continuous. A line may thin to no less than half its width, over at most 1.5 mm of its length. Any
break (purple across the whole line) is a defect, however short.
:::

::: {.target scene=lines-target}
Even width, sharp edges, no breaks.
:::

::: {.acceptable scene=lines-acceptable}
The line thins to about half its width for about 1 mm, but white still runs all the way along. Ship, and count it:
several in a lot means the screen is wearing.
:::

::: {.defect scene=lines-defect}
A break: purple right across the line. The outline is open. Reject.
:::
::::

:::: {.criterion #legend class=2 zone=A}
## Ink: legends (the numbers and the words on the keys)

::: {.limit}
Every character is complete and reads at 30 cm at a glance: no stroke missing or broken, no counter (the holes in 0,
4, 6, 8, 9, A, R) filled or closed, no ink bridging two characters. Edge roughness under 0.1 mm does not count.
:::

::: {.target scene=legend-target}
Each number is crisp, with open counters.
:::

::: {.acceptable scene=legend-acceptable}
A tiny bump of white on the edge of the 8, under 0.1 mm. The 8 still reads as an 8 at a glance. Ship.
:::

::: {.defect scene=legend-defect}
White ink over the top of the 8: its upper hole is gone, and it can read as a 9 or a 0. A key that can be misread is
always a defect. Reject.
:::
::::

:::: {.criterion #pad class=2 zone=A}
## Ink: the white number pads

::: {.limit}
The big white areas show every flaw, so they get their own limit. Pinholes (purple showing through): at most 2 per
pad, each under 0.15 mm, none inside a legend. Coverage: no purple tint, mottling or streak seen at 30 cm. Dirt: no
grey, brown or fingerprint mark of any size on white. Edges: rough by less than 0.1 mm.
:::

::: {.target scene=pad-target}
Solid, even white, clean edges.
:::

::: {.acceptable scene=pad-acceptable}
Two pinholes under 0.15 mm on one pad, away from the number. You find them only by looking for them. Ship, and count
them.
:::

::: {.defect scene=pad-defect}
A cluster of pinholes (three, one over 0.15 mm) and a grey mark on the white. Reject. If the mark wipes off with a dry
lint-free cloth, clean it and look again; never use a solvent on the ink.
:::
::::

:::: {.criterion #register class=2 zone=A}
## Ink: register (the ink's place on the board)

::: {.limit}
The white ink sits within 0.2 mm of its place: each switch stays centred in its pad's opening, and the gap between a
switch and the ink is even on all sides to within 0.2 mm.
:::

::: {.target scene=register-target}
Each switch sits centred in its opening.
:::

::: {.acceptable scene=register-acceptable}
The ink is 0.2 mm to one side. Only a careful look shows it. Ship.
:::

::: {.defect scene=register-defect}
The ink is about 0.8 mm off: the openings look lopsided round the switches, and the whole board looks off. Reject the
lot's boards from that print run, and tell the board fab.
:::
::::

:::: {.criterion #flux class=2 zone=A}
## Flux and residue

::: {.limit}
No residue you can see at 30 cm: no amber film, no white crust, no blob. A dull, clear film inside a part's footprint,
only seen when you tilt the board under the light, is acceptable.
:::

::: {.target scene=flux-target}
Clean joints, no residue.
:::

::: {.acceptable scene=flux-acceptable}
A thin, clear film at one chip's pins, only seen when you tilt the board. Ship, and count it.
:::

::: {.defect scene=flux-defect}
Amber blobs beside and across the chips, seen at once. Reject. The line lead tells the SMT line, because the whole
lot may have it.
:::
::::
