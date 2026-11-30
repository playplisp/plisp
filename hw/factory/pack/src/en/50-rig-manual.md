---
title: The test rigs
---

::: {.text #rig-about}
## Who this is for

This manual is for the operators who run the test rigs and for the line lead who sets them up and keeps them
working. It covers every rig, every light and button, every error code, the logs, and the parts that wear out. The
laminated quick reference at each rig has the parts you need every hour. This manual has the rest.

There are three rigs and one tester. Every unit passes through them in this order:

| Rig | Tests | About |
|---|---|---|
| **S1** bed of nails | the bare board, before anything is fitted: power, chip, memory, clock, USB, charger, sound, keys | 45 s |
| **S2** open unit | the board with its screen, speaker and cell, shell off: USB-C both ways, screen, every key, both wheels, the speaker, the Qwiic ports | 110 s |
| **S3** finished unit | the finished unit: USB-C, the docking pads, the keys, the wheels and the sound (on a shelled run also the shell's fit, the screen in its window and the sound through the grille); then it writes the product firmware and prints the label | 70 s |
| **Parts tester** | each screen, speaker and cell before it is fitted, and a sample of each new lot | 3 to 10 s a part |

A unit goes to the next rig only with a PASS from the one before. The rigs check this from the log and refuse a unit
that skipped one.
:::

::: {.text #rig-safety}
## Safety and handling

- **Wear the wrist strap** on the bench's grounded ESD mat whenever you hold a board or a unit.
- **Cells:** a cell that is puffy, dented, warm or smells goes into the sand bucket at once. Call the line lead. Never
  press, bend or pierce a cell. Never leave a cell on the charger unattended.
- **Pins:** the pogo pins in S1 and the S3 arm are sharp and fragile. Never press them with a finger or a tool. Never
  wipe them sideways.
- **Power:** each rig takes one 20 W USB-C charger at the back. Use only the charger in the kit, or one marked 9 V
  output.
- **Never force a unit** into a nest, a cradle or a clamp. Each fits one way only. If it does not drop in, it is the
  wrong way round.
:::

::: {.text #rig-setup}
## Setting up (the line lead, once per rig)

1. Put each rig on a bench with a grounded ESD mat, the screen at eye height, with room for the trays on both sides.
2. Plug the 20 W charger into the USB-C port at the back. The rig starts by itself in about 20 s.
3. Put an empty USB stick in the front port, under the screen on the right. It holds the logs.
4. Check the spares drawer (front left): every pocket full, the refill bag in your cabinet (see "Spares and savers").
5. **Print the quick reference and laminate it. Mount one at each rig, at eye height beside the screen,** where the
   operator sees it without turning. Its QR code opens this manual.
6. Put the sorting totes beside each rig: **green for OK, red for NG, yellow for doubt.** Use ESD totes in those
   stock colours, and stick a label from the label sheet on each end (a starter set comes with the rigs; print more
   from `labels.pdf` on A4 sticker paper or 100 × 150 mm labels). Put the slotted dividers in, so boards stand
   apart.
7. Run the start-of-shift checks (next section) and keep the checker board and the golden units in their marked box.
8. Give each operator a numbered operator card. Keep the list of who holds which card. The rigs never record names.
:::

::: {.text #rig-glance}
## The rig at a glance

**The screen** shows, in Chinese first: what to put in and how, the current step, and the result with its code and
the one action to take.

**The lights** (left of the screen) say the same without reading:

| Light | Means | Sound |
|---|---|---|
| Green, slow blink | Ready: put a unit in | — |
| Yellow, steady | Testing: hands off | — |
| Yellow, blinking | Waiting for you: press a key, turn a wheel, plug a cable | short beep |
| Green, steady | **OK**: the unit passed | one rising chime |
| Red, flashing | **NG**: the unit failed. Read the code | three low buzzes |
| Red and yellow, flashing | **The rig itself has a fault** (an X code). Do not blame the unit. Call the line lead | long buzz |

**The buttons** (right of the screen):

- **START** lights only when the rig is ready. Press it to begin. At S2 and S3, plugging the unit in also begins.
- **STOP** ends the test at once, turns the unit off and opens the lid. The unit counts as not tested: run it again.
- **重试 Retry** and **呼叫组长 Call** are on the screen, beside the result. **中文/EN** switches the screen's language.
- **The two guard buttons** (S3 only, one on each side of the cradle) are for the OTP step: the screen asks you to hold
  both and press START.

**The ports:** USB stick port, front right (logs). USB-C device port beside it (the line lead's laptop sees the rig as
a USB drive). 20 W power at the back. A mute switch on the light tower turns the sounds off.
:::

::: {.text #rig-shift}
## Every shift

1. **Switch on.** The screen shows the rig's name and **扫描操作卡 Scan your operator card.** Scan your card.
2. **The checker board** (S1), then **the golden and known-bad units** from the rig's marked box: the screen asks for each one. A golden unit must pass; each known-bad unit must fail with the code written on its tag. Put it in and press
   START. Each must give the result the screen expects. START stays dark until all pass. The rig asks again every
   4 hours.
3. **Test units.** For each one: put it in, START, follow the yellow light and the screen. Green: the green tray.
   Red: do what the screen says (see "The four actions").
4. **End of shift:** the screen shows the count of OK and NG and the most common codes, and copies the log to the USB
   stick. Hand the stick to the line lead.

**No card, password or menu can mark a unit OK.** Only a pass can.
:::

::: {.text #rig-s1}
## S1: the bare board

1. Take a board from the incoming tray by its edges.
2. Lay it in the nest **keys up**, the USB-C notch at the top. It drops onto two pins only one way.
3. Close the lid fully. The lid's guard lowers the board onto the pins.
4. Press START. Hands off while the light is yellow (about 45 s).
5. Green: open the lid, put the board in the green tray. Red: the rig prints a red tag. Clip it to the board's edge
   and do what the screen says.

If the screen says **M1-02 Pins not touching** often, the pins or the pads are dirty: call the line lead, who runs the
checker board.
:::

::: {.text #rig-s2}
## S2: the open unit

The screen, speaker and cell are fitted; the shell is not.

1. Lay the unit face up in the open nest under the hood.
2. Plug in the rig's USB-C cable. The test begins and the unit's own screen lights.
3. Follow the unit's screen and the yellow light:
   - **Keys:** press each of the 26 keys once, in any order. A wrong key does not fail the unit; it asks again.
   - **Wheels:** turn each wheel one full turn up, one full turn down, then press it.
   - **Qwiic:** plug the loopback cable into the left port, then the right port, when asked.
   - **Power key:** hold C when asked, until the unit turns off.
4. Green: unplug, the green tray. Red: tag, and the screen's action.
:::

::: {.text #rig-s3}
## S3: the finished unit

**the first run has no shell.** S3 uses the green 裸板 BARE nest, and the bare board slides in on its six feet. The
rig runs its no-shell test, and the screen shows 裸板 BARE at the top. The shell checks are left out, so the codes marked
"shelled runs only" never show on this run.

1. Slide the unit **screen down** into the slot, onto the USB-C plug, until it stops. Do not push hard.
2. Close the arm over the unit's end until the magnets hold it.
3. The test begins. Follow the yellow light: press the keys and turn the wheels as at S2.
4. The rig writes the product firmware. **Do not touch the unit while the screen says 正在写入 Writing.**
5. At the OTP step the screen asks you to **hold both guard buttons and press START**. Keep holding until the screen
   moves on. The rig checks the unit is seated, the arm is closed and the chip is the same one before it writes.
6. The unit turns itself off. Tap C once: its screen starts. Hold C: off again.
7. Green: lift the arm, take the unit out, stick on the label that the rig printed, the green tray.
:::

::: {.text #rig-pt}
## The parts tester

A small board in a printed tray, on USB to S2. It also works alone on its own lights.

- **Screen:** lay the screen's flat cable tail in the clamp, contacts down, and close the clamp fully. The tester draws
  white, black and a checker. Look for any line or dot that stays dark or light.
- **Speaker:** plug it into the SH socket. You hear a short tone.
- **Cell:** plug it into the GH socket. Green light: good. Red light: bad, and a puffy, dented or warm cell goes
  into the sand bucket.

**Every** screen, speaker and cell is tested here just before it is fitted (the cell's test is assembly step H4). Also, when a new lot arrives, the line lead tests 5 from it before the lot goes to the line.
:::

::: {.text #rig-actions}
## The four actions

Every code tells you to do one of four things. You never decide anything else.

| Action | What you do |
|---|---|
| **重试 Retry** | Take the unit out, put it back properly, and run it once more. A second fail: the NG tray |
| **重新开始 Again** | The station is at fault, not the unit (an X code): close the lid, seat the unit or clean the scanner, then press START. Never the NG tray. A third time: call the line lead |
| **不良品 NG** | Clip on the red tag the rig printed and put the unit in the red tray |
| **呼叫组长 Call the line lead** | Stop. Put nothing more in. Call the line lead |

**Always call the line lead** when the lights flash red and yellow (an X code), and when the same code comes three
units in a row: then the rig stops by itself and asks for a golden unit, because the rig is more likely at fault
than three boards.

**How to read a code:** a letter for what failed, the rig's number, and the step. **P1-03** is a power fault found
at S1, step 3. The letters: P power, C chip or memory, U USB, B battery and charger, K keys, W wheels, D display,
S sound, I owner pins and I2C, R clock, M mechanical, F flashing, X the rig itself.
:::

::: {.text #rig-codes-any}
## Codes at any rig

{{codes any}}
:::

::: {.text #rig-codes-s1}
## Codes at S1

{{codes S1}}
:::

::: {.text #rig-codes-s2}
## Codes at S2

{{codes S2}}
:::

::: {.text #rig-codes-s3}
## Codes at S3

{{codes S3}}
:::

::: {.text #rig-codes-pt}
## Codes at the parts tester

{{codes PT}}
:::

::: {.text #rig-savers}
## Spares and savers

The rig never plugs a part straight into its own socket. A cheap **saver** sits between them and takes the wear: a
short pigtail for the speaker and the cell, a short cable for USB-C, a clamp for the screen, and the pogo pins
themselves. Each saver has a QR label, and the rig counts how many times it has been used.

**When the screen says 更换保护件 Replace the saver:**

1. Open the spares drawer (front left of the rig). Take a new saver of the kind the screen shows.
2. Unplug the old saver and plug in the new one.
3. Scan the new saver's QR label and press START. START lights again for the next unit.
4. Put the old saver in the drawer's red slot. The line lead counts them at the end of the shift.

**The drawer** has a shaped pocket for each spare, with a bright floor: an empty pocket shows at a glance. **When you
take the last one of a kind,** tell the line lead. The line lead swaps in the rig's refill bag from the cabinet and
orders a new bag at once, so the drawer always holds one more swap.

**Pogo pins** (S1 and the S3 arm) are pulled and replaced by the line lead with the pin tool from the drawer, never by
bending.
:::

::: {.text #rig-logs}
## Logs and USB

Every test writes one record, keyed by the unit's chip ID, with every value measured, the rig, the operator card's
number and the result. Nobody can edit a record: each one is chained to the one before and signed by the rig.

- **End of each shift:** the rig copies the day's records to the USB stick in the front port, as one signed bundle,
  with a yield sheet (`.xlsx` and `.csv`) for your own records.
- **Every day:** the line lead sends the bundle to the WeChat group. That is how the logs reach us.
- **The USB-C device port:** plug in a laptop and the rig appears as a USB drive with the same files.
- **If the stick is full or missing,** the rig keeps the records and shows **X0-09**. Fit an empty stick.

The logs and the yield sheet are yours to read. Please do not rename or change the bundle: it would no longer
match its signature.
:::

::: {.text #rig-checks}
## Keeping the rigs honest

A rig that drifts can pass bad units or fail good ones. These checks catch it:

| When | Check | Who |
|---|---|---|
| Start of shift, and every 4 h | The checker board (S1): a board with a known part under every pin. It finds a worn, missing or swapped pin | Operator |
| Start of shift | The golden and known-bad units: each must give its own expected result | Operator |
| Same code three in a row | The rig stops and asks for a golden unit | Line lead |
| Saver at its limit | Replace the saver | Operator |
| Weekly | Clean the pins with the brush from the kit, and look at each saver for wear | Line lead |
| A new lot of parts arrives | The parts tester on 5 parts from it, before the lot goes to the line | Line lead |

**If the checker board or a golden unit fails,** the rig is at fault, not the units. Stop and call us on WeChat
with a photo of the screen.
:::

::: {.text #rig-trouble}
## When something else is wrong

| What you see | What to do |
|---|---|
| The screen stays black after switching on | Check the charger is the 20 W one, firmly in the back port. Wait 30 s. Still black: call the line lead |
| No lights, but the screen works | The light cable inside: call the line lead |
| START stays dark | The screen says why: a check is due, the lid is open, or a saver needs replacing |
| The rig does not see the USB stick | Take it out and put it back. Try the spare stick |
| A unit gets hot during a test | Press STOP, unplug it with the wrist strap on, put it in the red tray, call the line lead |
| Anything else | Press STOP, take a photo of the screen, call the line lead |
:::
