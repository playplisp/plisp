"""Checks of the calc board's golden netlist that ERC cannot do. The erc gate runs this file.

1. The expected table below, a second copy of the pin map (h22-board-inputs.md section 2 and
   CADR-0106's second wheel), equals the netlist: each GPIO has exactly its net, and the rest
   have none. GPIO n is found by NAME in KiCad's RP2350B symbol, so a wrong pin number in the
   design shows.
2. The pins that the firmware already has agree with calc-device/src/pins.rs.
3. The matrix: each key joins its row to its column, 25 keys; C (SW2) joins PWR_KEY to GND (CADR-0112).
4. Each wheel's signals go to its own A, B and S1, and its commons to GND.
5. The other parts, pin by pin, and each resistor, capacitor and inductor by value and nets.
It does not prove the tables right: the same author wrote both copies, and pin numbers of parts
other than U1 are not compared with KiCad's symbols. The left wheel is not in pins.rs.
Standard library only, and tools/hw/gate.py to find KiCad.
"""

from __future__ import annotations

import re
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
sys.path.insert(0, str(REPO / "tools" / "hw"))
import gate  # noqa: E402

EXPECT = {
    # Revision 2's order (route2/pins_rev2.py): each net on the side of U1 that looks at its parts.
    0: "PSRAM_CS", 1: "CHG_STATUS", 2: "USB_5V_EN", 3: "PWR_HOLD", 4: "CRADLE_DET", 5: "ENCR_A", 6: "ENCR_B", 7: "ENCR_SW",
    8: "PANEL_SENSE_N", 9: "PANEL_SET", 10: "PANEL_CLR", 11: "AMP_SD", 12: "I2S_DIN", 13: "I2S_BCLK", 14: "I2S_LRCLK",
    15: "COL5", 16: "COL4", 17: "COL3", 18: "COL1", 19: "ROW2", 20: "ROW0", 21: "PANEL_SCS", 22: "PANEL_SCLK", 23: "PANEL_SI",
    24: "ROW3", 25: "ROW1", 26: "ROW4", 27: "COL2", 28: "UART_TX", 29: "UART_RX", 30: "COL0", 31: "KEY_C",
    32: "RTC_SDA", 33: "RTC_SCL", 34: "USB_PRESENT", 35: "GPIO35", 36: "GPIO36", 37: "GPIO37", 38: "IO_SDA", 39: "IO_SCL",
    40: "USB_ALERT", 41: "VBAT_SENSE", 42: "GPIO42", 43: "GPIO43", 44: "ENCL_A", 45: "ENCL_B", 46: "ENCL_SW", 47: "RTC_WAKE",
}
# Every other pin of U1 that has a name with one meaning.
OTHER = {
    "IOVDD": "+3V3", "DVDD": "+1V1", "ADC_AVDD": "+3V3", "VREG_VIN": "+3V3",
    "USB_OTP_VDD": "+3V3", "QSPI_IOVDD": "+3V3", "VREG_AVDD": "VREG_AVDD", "VREG_FB": "+1V1",
    "VREG_LX": "VREG_LX", "VREG_PGND": "GND", "GND": "GND", "XIN": "XIN", "XOUT": "XOUT",
    "SWCLK": "SWCLK", "SWDIO": "SWDIO", "RUN": "RUN", "USB_DP": "USB_DP_MCU",
    "USB_DM": "USB_DM_MCU", "QSPI_SCLK": "QSPI_SCLK", "QSPI_SD0": "QSPI_SD0",
    "QSPI_SD1": "QSPI_SD1", "QSPI_SD2": "QSPI_SD2", "QSPI_SD3": "QSPI_SD3",
    "~{QSPI_SS}": "QSPI_SS",
}
MEM = {"2": "QSPI_SD1", "3": "QSPI_SD2", "4": "GND", "5": "QSPI_SD0", "6": "QSPI_SCLK",
       "7": "QSPI_SD3", "8": "+3V3"}
PARTS = {
    "U2": {"1": "QSPI_SS", **MEM}, "U3": {"1": "PSRAM_CS", **MEM},
    "U4": {"1": "I2S_DIN", "2": None, "3": "GND", "4": "AMP_SD", "7": "VSYS", "8": "VSYS",
           "9": "SPK_P", "10": "SPK_N", "11": "GND", "14": "I2S_LRCLK", "15": "GND",
           "16": "I2S_BCLK", "17": "GND"},
    # Revision 3: the port's 5 V pins are on VBUS_J; a 0 ohm (a ferrite's place) joins it to VBUS, a surge diode guards it.
    "J1": {"A1": "GND", "A4": "VBUS_J", "A5": "CC1", "A6": "USB_DP", "A7": "USB_DM", "A8": None,
           "A9": "VBUS_J", "A12": "GND", "B1": "GND", "B4": "VBUS_J", "B5": "CC2", "B6": "USB_DP",
           "B7": "USB_DM", "B8": None, "B9": "VBUS_J", "B12": "GND", "SH": "GND"},
    "D32": {"1": "VBUS_J", "2": "GND"},
    # Revision 3, static protection: a diode's place on each key line's part side and on the power key's line ...
    **{f"D{20 + i}": {"1": f"ROW{i}_K", "2": "GND"} for i in range(5)},
    **{f"D{25 + i}": {"1": f"COL{i}_K", "2": "GND"} for i in range(6)}, "D31": {"1": "PWR_KEY", "2": "GND"},
    # ... a fitted diode at each signal pad of the IO row (J6) and the SAO port (J7) ...
    **{f"D{33 + i}": {"1": n, "2": "GND"} for i, n in enumerate(("IO_TX", "IO_RX", "IO_35", "IO_42", "IO_43", "IO_36", "IO_37", "IO_SDA", "IO_SCL"))},
    # ... and a four-line array at each Qwiic port (SRV05-4: 1, 3, 4, 6 lines, 2 ground, 5 the supply).
    **{u: {"1": "IO_SDA", "2": "GND", "3": "IO_SCL", "4": None, "5": "V3_QWIIC", "6": None} for u in ("U20", "U21")},
    # The Sharp panel's flat cable (Sharp spec, Table 4-1): 1 SCLK, 2 SI, 3 SCS, 4 EXTCOMIN, 5 DISP, 6 VDDA, 7 VDD,
    # 8 EXTMODE (high), 9 VSS, 10 VSSA; MP: the connector's two mounting pads. Revision 3: the connector is on the
    # back, so its contact 11 - t has the panel's terminal t (calc_board.py).
    "J2": {**dict(zip(map(str, range(10, 0, -1)), ("PANEL_SCLK", "PANEL_SI", "PANEL_SCS", "PANEL_EXTCOMIN", "PANEL_DISP",
                                                   "PANEL_5V", "PANEL_5V", "PANEL_5V", "GND", "GND"))), "MP": "GND"},
    "J3": {"1": "SPK_P", "2": "SPK_N"},
    **{f"TP{n}": {"1": net} for n, net in enumerate(("VBUS", "GND", "VBAT", "+3V3", "+1V1", "RUN", "BOOTSEL", "SWCLK", "SWDIO", "UART_TX", "UART_RX",
                                                         "VSYS", "HOST_5V", "PANEL_5V", "SPK_P", "SPK_N", "PANEL_EXTCOMIN", "HOST_N", "PWR_KEY", "BUCK_OUT"), 1)},
    # A FET: 1 gate, 2 source, 3 drain.
    "Q1": {"1": "VBUS_G", "2": "VBUS", "3": "VBUS_SW"}, "Q2": {"1": "HOST_OFF_N", "2": "VBUS", "3": "VBUS_G"},
    "Q3": {"1": "HOST_HOLD", "2": "GND", "3": "HOST_OFF_N"}, "Q4": {"1": "BAT_GATE", "2": "VBAT", "3": "BAT_PLUS"},
    "Q15": {"1": "BAT_SENSE", "2": "GND", "3": "BAT_GATE"}, "Q16": {"1": "GND", "2": "BAT_REV", "3": "BAT_SENSE"},   # CADR-0219
    "Q5": {"1": "PWR_LATCH", "2": "GND", "3": "SYSOFF"}, "Q6": {"1": "PWR_KEY", "2": "VBAT", "3": "C_TAP"},
    "Q7": {"1": "PGOOD_N", "2": "VSYS", "3": "V5_ON"}, "Q8": {"1": "HOST_N", "2": "USB_5V_EN", "3": "HOST_ACT"},
    "Q9": {"1": "VSENSE_G", "2": "VBAT", "3": "VSENSE_TOP"}, "Q10": {"1": "+3V3", "2": "GND", "3": "VSENSE_G"},
    # The Sharp panel's on/off bit (CADR-0205): SET pulls the flip-flop's clock low (on at its release), CLR its clear,
    # SENSE reads the bit, Q14 joins the cell to the 5 V boost while the bit's inverse is low (its gate through 10 k).
    "Q11": {"1": "PANEL_SET", "2": "GND", "3": "PANEL_CLK"}, "Q12": {"1": "PANEL_CLR", "2": "GND", "3": "PANEL_CLR_N"},
    "Q13": {"1": "PANEL_ON", "2": "GND", "3": "PANEL_SENSE_N"}, "Q14": {"1": "PANEL_GATE", "2": "VBAT", "3": "PANEL_VIN"},
    # TPS61222 (TI SLVS776): 1 VIN, 2 FB (to VOUT on the fixed part), 3 GND, 4 VOUT, 5 L, 6 EN.
    "U16": {"1": "PANEL_VIN", "2": "PANEL_5V", "3": "GND", "4": "PANEL_5V", "5": "PANEL_LX", "6": "PANEL_VIN"},
    # TPS3839, SOT-23 (TI SBVS193): 1 GND, 2 RESET, 3 VDD.
    "U17": {"1": "GND", "2": "PANEL_UV_N", "3": "VBAT"},
    # SN74LVC1G74, DCU (TI SCES794): 1 CLK, 2 D, 3 Q-bar, 4 GND, 5 Q, 6 CLR-bar, 7 PRE-bar, 8 VCC.
    "U18": {"1": "PANEL_CLK", "2": "VBAT", "3": "PANEL_ON_N", "4": "GND", "5": "PANEL_ON", "6": "PANEL_CLR_N", "7": "VBAT", "8": "VBAT"},
    # A diode: 1 cathode, 2 anode.
    "D6": {"1": "V5IN", "2": "VBUS_SW"}, "D7": {"1": "V5IN", "2": "CRADLE_5V"}, "D8": {"1": "PGOOD_N", "2": "USB_PRESENT"},
    "D9": {"1": "PWR_LATCH", "2": "LATCH_C"}, "D10": {"1": "PWR_LATCH", "2": "LATCH_5V"}, "D11": {"1": "C_TAP", "2": "RST_RC"},
    "D12": {"1": "RST_N", "2": "RUN"}, "D13": {"1": "HOST_HOLD", "2": "HOST_ACT"},
    "U10": {"1": "CHG_TS", "2": "VBAT", "3": "VBAT", "4": "GND", "5": "GND", "6": "CHG_EN1", "7": "PGOOD_N", "8": "GND", "9": "CHG_STATUS",
            "10": "VSYS", "11": "VSYS", "12": "CHG_ILIM", "13": "V5IN", "14": None, "15": "SYSOFF", "16": "CHG_ISET", "17": "GND"},
    "U11": {"1": None, "2": "RST_RC", "3": "GND", "4": "RST_N", "5": "VBAT"},
    "U13": {"1": "+3V3", "2": "CRADLE_DET", "3": "USB_DM_MUX", "4": "USB_DP_MUX", "5": "GND", "6": "USB_DP", "7": "USB_DM", "8": "CRADLE_DP",
            "9": "CRADLE_DM", "10": "GND"},
    "U14": {"1": "VSYS", "2": "GND", "3": "BUCK_SW", "4": "VSYS", "5": "BUCK_FB"},
    "JP1": {"1": "BUCK_OUT", "2": "+3V3"},
    "U15": {"1": "CRADLE_DP", "2": "GND", "3": "CRADLE_DM", "4": "CRADLE_DM", "5": "CRADLE_5V", "6": "CRADLE_DP"},
    "J10": {"1": "BAT_PLUS", "2": "GND", "MP": "GND"}, "J11": {"1": "CRADLE_DP", "2": "GND", "3": "CRADLE_5V", "4": "GND", "5": "CRADLE_DM"},
    "D1": {"1": "PWR_KEY", "2": "KEY_C"}, "D2": {"1": "PWR_LATCH", "2": "HOLD_A"},
    "D3": {"1": "RTC_INT", "2": "RTC_WAKE"}, "Y2": {"1": "RTC_OSCI", "2": "RTC_OSCO"},
    "U5": {"1": "RTC_OSCI", "2": "RTC_OSCO", "3": "RTC_INT", "4": "GND", "5": "RTC_SDA", "6": "RTC_SCL", "7": "PANEL_EXTCOMIN", "8": "RTC_VDD"},   # 7: CLKOUT
    "J6": dict(zip("1234567", ("GND", "V3_IO", "IO_TX", "IO_RX", "IO_35", "IO_42", "IO_43"))),   # revision 3: seven pins, at the left edge
    "J7": dict(zip("123456", ("V3_IO", "GND", "IO_SDA", "IO_SCL", "IO_36", "IO_37"))),
    "J8": {"1": "GND", "2": "V3_QWIIC", "3": "IO_SDA", "4": "IO_SCL", "MP": "GND"},
    "J9": {"1": "GND", "2": "V3_QWIIC", "3": "IO_SDA", "4": "IO_SCL", "MP": "GND"},
    "D4": {"1": "RTC_VDD", "2": "VBAT"}, "D5": {"1": "RTC_VDD", "2": "+3V3"},
    "U6": {"1": "CC1", "2": "CC2", "3": "GND", "4": "VBUS_DET", "5": "GND", "6": "USB_ALERT", "7": "RTC_SDA", "8": "RTC_SCL",
           "9": "HOST_N", "10": "GND", "11": "GND", "12": "+3V3"},
    "U7": {"1": "BOOST_FB", "2": "USB_5V_EN", "3": "VSYS", "4": "GND", "5": "BOOST_SW", "6": "HOST_5V"},
    "U8": {"1": "VBUS", "2": "HOST_ILIM", "3": "USB_ALERT", "4": "HOST_N", "5": "GND", "6": "HOST_5V", "7": "GND"},
    "U9": {"1": "USB_DP", "2": "GND", "3": "USB_DM", "4": "USB_DM", "5": "+3V3", "6": "USB_DP"},   # revision 3: the clamp pin on 3.3 V
    "H1": {"1": "GND"},
    "Y1": {"1": "XIN", "2": "GND", "3": "XTAL_OUT", "4": "GND"},
    "SW27": {"1": "BOOTSEL", "2": "GND"}, "L1": {"1": "VREG_LX", "2": "+1V1"},
}
# (value, net, net) -> how many.
TWO_PIN = {
    ("3.3uH AOTA-B201610S3R3-101-T", "VREG_LX", "+1V1"): 1,
    ("33", "+3V3", "VREG_AVDD"): 1, ("1k", "XOUT", "XTAL_OUT"): 1, ("10k", "+3V3", "PSRAM_CS"): 1,
    ("1k", "QSPI_SS", "BOOTSEL"): 1, ("27", "USB_DP_MUX", "USB_DP_MCU"): 1,
    ("27", "USB_DM_MUX", "USB_DM_MCU"): 1, ("887k", "VBUS", "VBUS_DET"): 1, ("10k", "+3V3", "USB_ALERT"): 1, ("100k", "+3V3", "HOST_N"): 1,
    ("8.2k", "USB_5V_EN", "GND"): 1, ("1uH DFE252012F-1R0M=P2", "VSYS", "BOOST_SW"): 1, ("732k", "HOST_5V", "BOOST_FB"): 1,
    ("100k", "BOOST_FB", "GND"): 1, ("100uF", "HOST_5V", "GND"): 1, ("100nF", "HOST_5V", "GND"): 1,
    ("45.3k 1%", "HOST_ILIM", "GND"): 1, ("4.7uF 25V", "VBUS", "GND"): 1,
    ("100k", "VBUS", "VBUS_G"): 1, ("100k", "VBUS_G", "GND"): 1, ("100k", "VBUS", "HOST_OFF_N"): 1, ("4.7uF 25V", "V5IN", "GND"): 1,
    ("47k", "VSYS", "CHG_EN1"): 1, ("3.09k 1%", "CHG_ILIM", "GND"): 1, ("3.57k 1%", "CHG_ISET", "GND"): 1, ("10k NTC NCP15XH103F03RC", "CHG_TS", "GND"): 1,
    ("470k", "VBAT", "BAT_GATE"): 1, ("100k", "BAT_PLUS", "BAT_REV"): 1, ("1M", "VSYS", "BAT_SENSE"): 1,   # CADR-0219
    ("4.7uF", "VBAT", "GND"): 1, ("100k", "VSYS", "PGOOD_N"): 1, ("2.2uH WIP252012P-2R2ML", "BUCK_SW", "BUCK_OUT"): 1, ("453k 1%", "BUCK_OUT", "BUCK_FB"): 1,
    ("100k 1%", "BUCK_FB", "GND"): 1, ("4.7uF", "VSYS", "GND"): 1, ("22uF", "BUCK_OUT", "GND"): 1, ("100k", "VBAT", "PWR_KEY"): 1,
    ("1M", "VBAT", "SYSOFF"): 1, ("10k", "C_TAP", "GND"): 1, ("1k", "C_TAP", "LATCH_C"): 1, ("1k", "V5_ON", "LATCH_5V"): 1,
    ("1M", "C_TAP", "RST_RC"): 1, ("22uF", "RST_RC", "GND"): 1, ("100nF", "ALARM", "PWR_KEY"): 1, ("100k", "HOST_ACT", "GND"): 1,
    ("470k", "HOST_HOLD", "GND"): 1, ("1uF", "HOST_HOLD", "GND"): 1, ("100k", "CRADLE_5V", "CRADLE_DET"): 1, ("150k", "CRADLE_DET", "GND"): 1,
    ("1M", "VSENSE_TOP", "VBAT_SENSE"): 1, ("1M", "VBAT", "VSENSE_G"): 1, ("1M", "VBAT_SENSE", "GND"): 1, ("100k", "AMP_SD", "GND"): 1, ("100k", "PWR_LATCH", "GND"): 1, ("1k", "PWR_HOLD", "HOLD_A"): 1,
    ("2.2uF", "PWR_LATCH", "GND"): 1, ("100nF", "RTC_VDD", "GND"): 1, ("1uF", "RTC_VDD", "GND"): 1,
    ("22pF", "RTC_OSCI", "GND"): 1, ("FUSE 200mA JK-SMD0805-020-30V", "+3V3", "V3_IO"): 1, ("10k", "+3V3", "UART_RX"): 1,
    ("100", "UART_TX", "IO_TX"): 1, ("100", "UART_RX", "IO_RX"): 1, ("100", "GPIO35", "IO_35"): 1,
    ("100", "GPIO36", "IO_36"): 1, ("100", "GPIO37", "IO_37"): 1, ("100", "GPIO42", "IO_42"): 1, ("100", "GPIO43", "IO_43"): 1,
    ("4.7k", "V3_IO", "IO_SDA"): 1, ("4.7k", "V3_IO", "IO_SCL"): 1, ("4.7k", "+3V3", "RTC_SDA"): 1, ("4.7k", "+3V3", "RTC_SCL"): 1,
    ("1M", "RTC_VDD", "RTC_INT"): 1, ("0R", "RTC_INT", "ALARM"): 1,
    # revision 3: the second 4.7 uF on 1.1 V; 1 k in each key and wheel line; the two ferrite places
    ("4.7uF", "+3V3", "GND"): 1, ("4.7uF", "+1V1", "GND"): 2,
    **{("1k", n, n + "_K"): 1 for n in (*(f"ROW{i}" for i in range(5)), *(f"COL{i}" for i in range(6)),
                                        *(f"ENC{s}_{x}" for s in "LR" for x in ("A", "B", "SW")))},
    ("0R", "V3_IO", "V3_QWIIC"): 1, ("0R 0805", "VBUS", "VBUS_J"): 1, ("4.7uF", "VREG_AVDD", "GND"): 1,
    ("100nF", "+1V1", "GND"): 4, ("100nF", "+3V3", "GND"): 16, ("100nF", "VREG_AVDD", "GND"): 1, ("10uF", "+3V3", "GND"): 1,
    ("15pF", "XIN", "GND"): 1, ("15pF", "XTAL_OUT", "GND"): 1, ("100nF", "VBAT_SENSE", "GND"): 1,
    ("10uF", "VSYS", "GND"): 3, ("100nF", "VSYS", "GND"): 1,
    # the Sharp panel's circuit
    ("100k", "PANEL_SCLK", "GND"): 1, ("100k", "PANEL_SI", "GND"): 1, ("100k", "PANEL_SCS", "GND"): 1,
    ("100k", "PANEL_SET", "GND"): 1, ("100k", "PANEL_CLR", "GND"): 1, ("100k", "PANEL_UV_N", "PANEL_CLR_N"): 1,
    ("1M", "VBAT", "PANEL_CLK"): 1, ("1M", "PANEL_VIN", "GND"): 1, ("100nF", "VBAT", "GND"): 2,   # U18's and U11's (C102, revision 3)
    ("4.7M", "PANEL_CLR_N", "GND"): 1, ("10k", "PANEL_ON_N", "PANEL_GATE"): 1, ("100nF", "VBAT", "PANEL_GATE"): 1,
    ("10uF", "PANEL_VIN", "GND"): 1, ("10uF", "PANEL_5V", "GND"): 1, ("100nF", "PANEL_5V", "GND"): 1, ("1uF", "PANEL_5V", "GND"): 1,
    ("4.7uH LQM21PN4R7MGRD", "PANEL_VIN", "PANEL_LX"): 1,
    ("100k", "PANEL_ON", "PANEL_DISP"): 1, ("100nF", "PANEL_DISP", "GND"): 1, ("4.7M", "PANEL_DISP", "PANEL_EXTCOMIN"): 1,
}
ROW_LENGTHS = (6, 5, 5, 5, 5)
# Our net -> its field in calc-board/src/lib.rs, CALC_RP2350B: (field, index in the field's list or None). Revision 2
# has its own pin order (route2/pins_rev2.py), so the calc board is no longer held to the perfboard's pins.rs.
RUST = {
    "UART_TX": ("uart_tx", None), "UART_RX": ("uart_rx", None),
    "PANEL_SCLK": ("sclk", None), "PANEL_SI": ("si", None), "PANEL_SCS": ("scs", None), "PANEL_SET": ("set", None),
    "PANEL_CLR": ("clr", None), "PANEL_SENSE_N": ("sense_n", None),
    **{f"ROW{i}": ("rows", i) for i in range(5)}, **{f"COL{i}": ("cols", i) for i in range(6)},
    "ENCL_A": ("left.a", None), "ENCL_B": ("left.b", None), "ENCL_SW": ("left.sw", None),
    "ENCR_A": ("right.a", None), "ENCR_B": ("right.b", None), "ENCR_SW": ("right.sw", None),
    "I2S_BCLK": ("bclk", None), "I2S_LRCLK": ("lrclk", None), "I2S_DIN": ("din", None), "AMP_SD": ("amp_sd", None),
    "KEY_C": ("key_c", None), "PWR_HOLD": ("hold", None), "USB_PRESENT": ("usb_present", None),
    "CHG_STATUS": ("charging", None), "CRADLE_DET": ("cradle", None),
    "RTC_SDA": ("clock.sda", None), "RTC_SCL": ("clock.scl", None), "RTC_WAKE": ("clock.int", None),
    "IO_SDA": ("pads.sda", None), "IO_SCL": ("pads.scl", None),
    "GPIO35": ("gpio", 0), "GPIO36": ("gpio", 1), "GPIO37": ("gpio", 2), "GPIO42": ("adc", 0), "GPIO43": ("adc", 1),
    "USB_ALERT": ("alert", None), "USB_5V_EN": ("boost_en", None),
}


def symbol_pins() -> dict[str, str]:
    lib = gate.kicad_share(gate.find_tool("kicad-cli")) / "symbols" / "MCU_RaspberryPi.kicad_sym"
    text = lib.read_text(encoding="utf-8")
    body = text[text.index('\n\t(symbol "RP2350B"') + 1:]
    end = body.find("\n\t(symbol ", 1)
    body = body if end < 0 else body[:end]
    pins = {num: name for name, num in re.findall(
        r'\(name "([^"]+)".*?\(number "([^"]+)"', body, re.S)}
    if len(pins) != 81:
        raise SystemExit(f"check: expected 81 pins in RP2350B, found {len(pins)}")
    return pins


def main() -> int:
    text = (HERE / "calc-board.net").read_text(encoding="utf-8")
    nets = {}
    for m in re.finditer(r'\(net\s+\(code "?\d+"?\)\s+\(name "([^"]*)"\)(.*?)(?=\(net\s+\(code|\Z)',
                         text, re.S):
        nets[m[1]] = set(f"{a}.{b}" for a, b in re.findall(
            r'\(node\s+\(ref "([^"]+)"\)\s+\(pin "([^"]+)"\)', m[2]))
    where = {p: n for n, ps in nets.items() for p in ps}
    problems = []

    def expect(pin, net):
        if where.get(pin) != net:
            problems.append(f"{pin}: on {where.get(pin)}, expected {net}")

    for num, name in symbol_pins().items():
        g = re.fullmatch(r"GPIO(\d+)(/ADC\d)?", name)
        if g:
            expect(f"U1.{num}", EXPECT.get(int(g[1])))
        elif name in OTHER:
            expect(f"U1.{num}", OTHER[name])
        else:
            problems.append(f"U1.{num} ({name}) has no expected net")

    rust = (REPO / "calc-board" / "src" / "lib.rs").read_text(encoding="utf-8")
    block = re.search(r"pub const CALC_RP2350B: BoardPins = BoardPins [{](.*?)[}];", rust, re.S)
    if not block or ".." in block[1]:
        problems.append("lib.rs: CALC_RP2350B is not there, or it takes fields from another board (..)")
    else:
        lines = dict(re.findall(r"(?m)^    (\w+): (.*),$", block[1]))   # the top fields, one a line
        gpio = {n: g for g, n in EXPECT.items()}
        for net, (field, idx) in RUST.items():
            top, _, sub = field.partition(".")
            m = re.search(rf"(?<!\w){sub or field}: (\[[^\]]*\]|\d+)", lines.get(top, "") if sub else block[1])
            nums = [int(x) for x in re.findall(r"\d+", m[1])] if m else []
            if not nums or nums[idx or 0] != gpio[net]:
                problems.append(f"lib.rs: CALC_RP2350B {field} says {nums}, the board has {net} on GPIO {gpio[net]}")

    n = 0
    for r, length in enumerate(ROW_LENGTHS):
        for c in range(length):
            n += 1
            power = (r, c) == (0, 1)
            expect(f"SW{n}.1", "PWR_KEY" if power else f"ROW{r}_K")   # revision 3: the keys are behind 1 k
            expect(f"SW{n}.2", "GND" if power else f"COL{c}_K")
    for ref, s in (("ENC1", "R"), ("ENC2", "L")):
        for pin, net in (("A", f"ENC{s}_A_K"), ("B", f"ENC{s}_B_K"), ("S1", f"ENC{s}_SW_K"),
                         ("C", "GND"), ("S2", "GND")):
            expect(f"{ref}.{pin}", net)
    for ref, want in PARTS.items():
        for pin, net in want.items():
            expect(f"{ref}.{pin}", net)
    # Two-pin parts: each value with its pair of nets, and how many of them.
    values = dict(re.findall(r'\(comp\s+\(ref "([^"]+)"\)\s+\(value "([^"]*)"\)', text))
    got = Counter((values[r], *sorted((str(where.get(f"{r}.1")), str(where.get(f"{r}.2")))))
                  for r in values if re.fullmatch(r"[RCL]\d+", r))
    want = Counter({(v, *sorted((a, b))): k for (v, a, b), k in TWO_PIN.items()})
    for key in sorted(got.keys() | want.keys()):
        if got[key] != want[key]:
            problems.append(f"{key}: {got[key]} in the netlist, {want[key]} expected")
    for p in problems:
        print(f"check: {p}")
    print(f"calc-board check: {len(nets)} nets, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
