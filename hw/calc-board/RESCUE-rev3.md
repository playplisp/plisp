# Calc board revision 3: design for rescue

This is line 5 of the gate before an order (`rev3-signoff.json`, `release_gate.py` item 9). It lists, for each
risky net, how a person with a meter, a soldering iron and a debug probe finds a fault and works around it on a
board that is already made. The net and part names are read from `calc-board.kicad_pcb` (2026-12-05); all the
parts below are on the back of the board unless the line says "front".

## Power

| Net | Measure at | Cut or feed at |
|---|---|---|
| USB 5 V at the plug (`VBUS_J`) to the board (`VBUS`) | TP1 VBUS | R132, the 0 ohm 0805 link: lift it to cut the plug off, feed 5 V at TP1 |
| Cell (`BAT_PLUS`) to `VBAT` | TP3 VBAT | JP2 (open): bridge it to go around the cell switch Q4 |
| `VSYS` (charger output) | TP12 VSYS | feed at TP12 with the cell off and USB off |
| 3.3 V regulator output (`BUCK_OUT`) to `+3V3` | TP20 BUCK OUT, TP4 3V3 | JP1 (bridged): cut it to run the regulator with no load, or to feed `+3V3` at TP4 from a bench supply |
| Core 1.1 V (`+1V1`) | TP5 1V1 | L1: lift it to cut the RP2350's own regulator off, feed 1.1 V at TP5 |
| Host 5 V out (`HOST_5V`) | TP13 HOST 5V, TP18 HOST_N | lift L2 to stop the boost converter |
| Screen 5 V (`PANEL_5V`) | TP14 PANEL 5V | lift L4 to stop the screen's boost converter, feed 5 V at TP14 |
| Expansion 3.3 V (`V3_IO`) to Qwiic 3.3 V (`V3_QWIIC`) | J7 pin 1, J8 or J9 pin 2 | R131, 0 ohm: lift it to cut both Qwiic plugs off |
| Ground | TP2 GND | |

## Clock

- The RP2350 starts on its ring oscillator, so a dead 12 MHz crystal Y1 does not stop the debug port. Reach the
  chip at SWCLK and SWDIO, then read the clock state.
- R2 (1 k) is in series with the crystal drive (`XTAL_OUT`). It is the place to change the drive level.
- There is no test pad on `XIN` or `XTAL_OUT`, on purpose: a pad adds load to the crystal. Measure at C18 and C19.
- TP17 CLKOUT is on the screen's EXTCOMIN line (`PANEL_EXTCOMIN`): a timed signal from firmware is measured there
  with no probe on the crystal.
- The 32.768 kHz crystal Y2 serves only the clock chip. R31 (0 ohm) cuts the clock chip's interrupt (`RTC_INT`)
  off the `ALARM` net.

## Flash and boot

- TP8 SWCLK, TP9 SWDIO, TP6 RUN and TP2 GND are the debug port. With them a board with empty or damaged flash
  can be loaded and started.
- SW27 and TP7 BOOTSEL pull the flash select line (`QSPI_SS`) low through R4 (1 k). Hold it and plug USB in for
  the ROM's USB loader. Pull TP6 RUN to ground to reset.
- TP10 TX and TP11 RX are the UART for boot text.
- The flash U2 and the RAM U3 are SOIC-8 parts with leads. A clip or a probe goes on the leads, and an iron can
  change the part. There are no test pads on the six QSPI lines, on purpose: a stub on them costs signal quality.

## USB

- The data pair has no test pad and no link, on purpose (the short, clean pair is the rule for this bus). R5 and
  R6 (27 ohm) are in series at the RP2350: lift them to cut the chip off the pair.
- If the main plug J1 fails, the cradle pads J11 and the dock edge J12 (front) carry a second USB data pair and
  5 V in.

## Other lines

- TP19 PWR_KEY is the power key line. TP15 and TP16 are the speaker pair.
- The I2C bus is on J8 and J9 (Qwiic) and J7 (SAO) for a logic analyser.
- Each key switch has its leads on the front, so a key row or column is measured at any key.

## Not there, and why

- No link in each load's 3.3 V feed (flash, RAM, clock chip, audio). JP1 cuts all loads at once. A shorted part
  is found with a bench supply at TP4 and a thermal camera or a finger.
- No pad on the charger's control lines. The charger U10 is measured at TP1, TP3 and TP12.
