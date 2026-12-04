---
title: Outgoing inspection (OQC)
---

::: {.text #who}
## Who and when

- **Every unit** gets a final look at the end of the line: about 30 s a unit, under the rules in "How to look", by an
  operator **who did not build it**.
- Then a **second person audits a sample** of the lot before it is packed for shipping.
- An inspector works at most 2 hours at a time, then changes task for at least 15 minutes. Tired eyes pass defects and
  reject good units.
:::

::: {.text #sample}
## The sample and the decision

The lot is up to 150 units. The audit sample is **20 units**, taken at random from across the whole lot (sampling as
ANSI/ASQ Z1.4, general level II, code letter F).

| Finding | What it is | Accept the lot with |
|---|---|---|
| Critical | Safety or function: a swollen cell, a dead unit, a missing or wrong label | 0 |
| Major | Any **Defect** picture in the cosmetic standard | 0 |
| Minor | A zone B or C **Defect** (the board's sides, its USB-C end, its bottom edge), or one hidden under the cell or the speaker | at most 1 |

**If the sample fails, the whole lot gets a 100% look again**, with the failed criterion first. Then a new sample of
20 is drawn.

**A Critical failure needs more than a look.** A dead unit, a unit that fails a test, or a warm or swollen cell: the
whole lot goes back through S2, every unit, before the new sample. A swollen or warm cell goes into the sand
bucket at once, and the line lead calls us on WeChat the same day. A label fault alone needs only the 100% look.

An **Acceptable** finding is never a reject. It is counted. If more than 3 of the 20 units show the same Acceptable
finding, the line lead tells the station that makes it (for example SMT for flux or keys, or H5 for the cell), because
the process is drifting.
:::

::: {.text #record}
## What you record

Each finding goes in the log under the unit's chip ID (scan the label): the criterion's name (for example "wires"),
Target, Acceptable or Defect, and one photo with the phone. The station shows the same codes as the tests. Nobody
types anything but a scan and a choice.
:::

::: {.text #calibrate}
## Keeping inspectors in step

Two careful people can look at the same unit and disagree. That is the hardest part of visual inspection, so we test
for it:

1. **Before the pilot and every Monday**, each inspector judges the same set of 20 marked units (golden, acceptable
   and defect units from the kit's limit-sample box) without seeing the answers.
2. An inspector needs **18 of 20 right (90%)**, and **no Defect called Target**. Otherwise they review the limit samples
   with the line lead and take the test again.
3. The line lead keeps the scores. If two inspectors often disagree on one criterion, the criterion is unclear: tell
   us on WeChat and we make its limit or its pictures clearer.

**Doubt is allowed and cheap.** The yellow tray exists so that nobody has to guess. A unit in it costs a minute of the
line lead's time; a wrong call costs a return.
:::

::: {.text #send-defects}
## Send us real defects

The pictures in this guide are drawn from the design. Real defects teach us more. After the pilot, photos of real
units replace the drawings where texture decides the call. So when you find **a defect the guide does not show**, **a
unit you put in the yellow tray**, or **two inspectors who disagree**, photograph it and send it to us. A good photo
takes one minute.

**Take two photos with an ordinary phone:**

1. **Light.** Use daylight from a window or the inspection lamp. **No flash**: it puts glare on the glass and the
   mask, and hides the defect. Turn the unit until no reflection covers the defect.
2. **Lay it on the bench's ESD mat, with the defect card beside the defect, back side up.** Its back has a 50 mm rule
   and 10 mm squares, so the photo shows the size on any mat.
3. **Photo 1, the whole unit:** about 30 cm away, the whole unit in the frame, and a finger pointing at the defect
   (not covering it).
4. **Photo 2, the close-up: zoom, do not come closer.** Use the main camera at **2×** (or 3×), with the phone
   **15 to 20 cm** from the defect. Most phone cameras cannot focus closer than about 10 cm, and the "macro" mode or
   lens on most phones gives a small, soft picture. Do not use it.
5. **Tap the defect on the screen** to focus on it. Rest your elbows on the bench and hold still.
6. **Check it before you send it:** spread two fingers on the photo. If the edge of the defect is not sharp, take it
   again.

**Send it in the WeChat group** with **原图 Original** ticked, so WeChat does not shrink it. In the same message write
the unit's chip ID (scan the label), the criterion's name (for example "screen"), your call (Target, Acceptable,
Defect, or "not sure"), and the station's code if a station showed one.

We answer each photo. When enough of one kind arrive, the criterion gets a new picture or a clearer limit, and the
next version of this guide says so.
:::

::: {.text #design-notes}
## Design notes (why the guide reads this way)

We built this guide on what inspectors and quality engineers say about visual inspection in public, not on any
standard's text:

- **Over-magnification.** Inspectors who look closer than the standard's view find "defects" that no owner will ever
  see, and reject good units. So a defect here counts only if it is seen at 30 cm, and the loupe is for measuring only.
- **Borderline calls.** Most disagreement is about units near a limit. So every criterion has a picture of a unit at
  the limit (Acceptable), a number to measure against, and a doubt tray instead of a guess.
- **Acceptable is not a defect.** In the IPC-A-610 structure, a condition that is not perfect but still meets the
  requirement is acceptable, and a trend of them is a process signal, not a reason to reject. We count them.
- **Measuring the inspectors.** Attribute agreement checks (the share of known samples each inspector calls right,
  and how well inspectors agree beyond chance) are the usual way to show that a visual check works. The Monday test is
  a small version of it.
- **Fatigue.** Detection falls during long, repetitive visual checks, which is why we set a time per unit and breaks.

Sources: IPC-A-610's public table of contents (ipc.org); ANSI's summary of IPC-A-610J (blog.ansi.org); PCBCart and
Wevolver on Class 2 and Class 3 inspection; Quality Magazine on Cohen's kappa; Fabrico on attribute agreement
analysis; ISPE on visual inspection programmes.
:::
