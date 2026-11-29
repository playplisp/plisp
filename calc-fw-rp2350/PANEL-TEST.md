# Panel test build — the perfboard display (WS-FW-2)

For `hw/perfboard-calc/ASSEMBLY.md` step 4.9: "Flash a display test build: the panel shows its
test image". The build drives the NHD-C12864FA (ST7565R) on SPI0: SCK GP2, SI GP3, A0 GP4,
CS1B GP5, /RES GP28 (`src/pb1.rs`). It shows one test image and steps the contrast. It does not
touch the flash store, and it does not read the keys or the wheel, so it is safe before step 6.

## Build, flash, watch

Run from the repo root.

1. Build:
   `cargo build --release -p calc-fw-rp2350 --target thumbv8m.main-none-eabihf --features panel-test,board-pb1`
2. Copy the ELF, so that the calculator build does not overwrite it:
   `cp target/thumbv8m.main-none-eabihf/release/calc-fw-rp2350 target/calc-fw-rp2350.panel-test.elf`
3. Connect the Debug Probe (PB1-14) to SWD (J2) and its UART to J1. Power the unit from USB only
   (step 4.9).
4. Open the UART at 115200 baud, 8N1 (for example `picocom -b 115200 /dev/ttyACM0`).
5. Flash and run:
   `probe-rs download --chip RP235x --reset target/calc-fw-rp2350.panel-test.elf`
6. No probe: this repo's docs name no ELF-to-UF2 tool (no `elf2uf2`, no `picotool`), so there is
   no UF2/BOOTSEL path yet. Use the probe.
7. To go back to the calculator: build with `--features board-pb1` only, and flash that ELF.

## What you should see

On the UART, once:

```
BOOT
PANEL-TEST NHD-C12864FA ST7565R 128x64 SPI 12500000 Hz, column offset 0, ADC normal, COM normal, ratio 1
```

If the Pico crashed in an earlier build, a line `CRASH <kind>` comes after `BOOT` once. That is
an old note from the earlier build, not a fault of this test.

Then, every 4 seconds, for ever, one line per contrast step:

```
CONTRAST 1/3 volume=0x20 (32)
CONTRAST 2/3 volume=0x30 (48)
CONTRAST 3/3 volume=0x3F (63)
CONTRAST 1/3 volume=0x20 (32)
...
```

On the panel (dark pixels on the light background), with the pins at the bottom:

1. **Border:** a 1-pixel line on all four edges of the active area. All 128 columns and all
   64 rows are lit at the edges.
2. **Corners:** a small filled square in each corner, inside the border. Beside each one is its
   label, `TL`, `TR`, `BL`, `BR`, and each label is in its own corner (TL at top left).
3. **Text:** `p'lisp 128x64` near the top, centred, and readable (not mirrored).
4. **Checkerboards:** two blocks below the text. The left one alternates single pixels (it looks
   gray). The right one has 4-pixel squares.
5. **Contrast:** the whole image gets darker at each step: step 1 is the lightest and step 3 the
   darkest. Write down which step reads best, and send it with the step number and volume to
   WS-FW. Step 3 (0x3F) is the datasheet's value and the calculator build's value.

## What a wrong image means

1. **Border missing on the left, and the right border 4 pixels in from the right edge:** the
   column offset is wrong (the glass shows RAM columns 4–131, not 0–127). Set `col_offset: 4` in `st7565::NHD_C12864FA` (`src/st7565.rs`) and
   build again.
2. **Mirrored left to right** (TL on the right, letters reversed): ADC direction. Set
   `adc_reverse: true` (and the column offset is then likely 4).
3. **Upside down** (TL at the bottom): COM direction. Set `com_reverse: true`.
4. **Rotated 180°** (both 2 and 3): the panel is the other way round. Set both.
5. **Image shifted down or up, with the border wrapping round:** the start line. Report it.
6. **Nothing at all, but the UART lines appear:** wiring, reset or contrast. Check the
   continuity of `WIRING.md` §5 for DISP_SCK, DISP_MOSI, DISP_DC, DISP_CS, DISP_RST; 3V3 on
   display pin 14; the 10 capacitors (C1–C10), and the pin 17–19 link. Wait for step 3 (the
   darkest).
7. **All dark or all pixels on, at every step:** contrast too high for this panel, or a
   capacitor on V0–V4 (pins 23–27) is wrong. Report it with the step.
8. **Noise, or a partial or garbled image:** SPI signal quality on the 30 AWG wires. Lower
   `SPI_HZ` in `src/pb1.rs` (for example to 4 MHz) and build again. Report the result.
9. **No UART lines:** the firmware did not start. Check the flash step and J1 first.

## What this build proves, and what it does not

It proves the display wiring, the init sequence, the column offset, the orientation, and a
usable contrast. It does not measure the flush time (the WS-FW-3 budget of 2 ms, WS-FW README):
that is a measurement for FW-1 on the calculator build.
