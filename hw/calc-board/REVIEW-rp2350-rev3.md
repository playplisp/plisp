# Calc board revision 3: schematic review against Raspberry Pi's RP2350 documents

This is line 2 of the gate before an order (`rev3-signoff.json`, `release_gate.py` item 9). A reviewer that did
not design the board read the netlist of the routed board (`calc-board.kicad_pcb`, 2026-12-05) against
"Hardware design with RP2350" (RP-008280-DS-2, "the guide") and the RP2350 datasheet (RP-008373-DS-4, "DS").
The reviewer fetched both documents and gave the section or page of each rule.

**Result: no fault. Every pin of U1 has the net its function needs.**

## Checked and correct

- All 80 pins and the pad against DS Figure 153 (QFN-80): the eight IOVDD pins, ADC_AVDD, VREG_VIN, USB_OTP_VDD
  and QSPI_IOVDD on `+3V3`; the three DVDD pins and VREG_FB on `+1V1`; VREG_AVDD on its own net; VREG_PGND and
  the pad on `GND`; VREG_LX on L1; XIN, XOUT, SWCLK, SWDIO, RUN, the USB pair and the six QSPI pins. No pin of U1
  is without a net.
- Core regulator (DS 6.3.7 to 6.3.8.2, Figures 22 and 25): L1 3.3 uH AOTA-B201610S3R3-101-T, C1 4.7 uF in,
  C2 and C101 4.7 uF out, R1 33 ohm and C3 4.7 uF on VREG_AVDD. C106 (100 nF on VREG_AVDD) is more than the
  guide asks and does no harm.
- Decoupling (DS 6.1.3): four 100 nF and two 4.7 uF on `+1V1`; one 100 nF for each 3.3 V pin.
- Crystal (guide section 4, Figure 10): ABM8-272-T3, 15 pF and 15 pF, 1 k in series with XOUT.
- Flash and RAM (guide 3.1 and 3.2): `QSPI_SS` goes to the flash U2 only, with R4 1 k to the BOOTSEL key. The RAM
  U3 has its own select `PSRAM_CS` on GPIO0 with the 10 k pull-up R3 that the guide requires. The two chips do
  not share a select.
- USB (guide 5.1): 27 ohm in series on each line.
- RUN (DS page 17): the pin has its own pull-up; D12 pulls it down from the reset chip; TP6 is on it.
- `VBAT_SENSE` is on GPIO41, an ADC pin (DS 12.4), and its divider keeps the pin below IOVDD.

## Findings and their answers

1. **L1's polarity (warning).** DS 6.3.8.3 and Figure 25 put the inductor's dot at the output end. Answer,
   checked on the board 2026-12-05: L1 pad 2 is on `+1V1` at (36.75, 16.63); the footprint's Fab dot is at
   (36.62, 17.08) and its silk dot at (36.75, 15.28), both at the pad 2 end. The assembly drawing must show the
   dot; this goes on the order checklist.
2. **Regulator layout rules (warning).** DS 6.3.8.1 gives layout rules (small loops, one ground point, VREG_FB
   from the output capacitor, no copper under LX). A netlist cannot show them. Open: a layout check of the
   regulator corner against DS 6.3.8.1, before sign-off.
3. **`CHG_STATUS` has no pull-up on the board (warning).** By design: `calc_board.py` says firmware turns on the
   pin's pull-up. Note for the firmware lane. The same holds for `USB_PRESENT` behind its diode D8.
4. **ADC_AVDD is on `+3V3` with no filter (note).** DS 6.1.5 permits it. Its 100 nF must be close to pin 59.
5. **Erratum E9 (note).** On A2 silicon a pin set as an input can hold itself near 2.2 V against a weak
   pull-down; an external pull-down of 8.2 k or less mends it (DS appendix D.5.1), and A3 silicon does not have
   it (DS C.2.1). The board has 8.2 k on `USB_5V_EN` only. The 100 k pull-downs on `AMP_SD` and the panel lines
   are on outputs and matter only until firmware drives them. The keys and wheels use pull-ups, which E9 does
   not touch. Open: confirm at order time which silicon the bought RP2350B is.
6. **Erratum E16, USB_OTP_VDD (note).** The pin is on `+3V3` with its own 100 nF.

## Not verified by this review

- Which capacitor is at which pin, and trace lengths (a layout matter; see finding 2).
- Pin 1 of the diode symbols D8 and D12.
- The ADC's source impedance limit against the 1 M and 1 M divider with 100 nF.
- The signal quality of the USB pair through the switch U13 (the guide has no switch).
- The charger's output type at `CHG_STATUS`.
