# status: draft
"""Sheet 2, the processor: RP2350B, its core regulator, crystal, flash, RAM, boot key, debug pads, decoupling."""
import sys

import kisch
from lay import Tools, VALUE, NET

T = Tools("mcu", "Processor, flash and RAM", "2")
S, W, PW, LB, R, C, L, tp, gl = T.S, T.W, T.PW, T.LB, T.R, T.C, T.L, T.tp, T.gl
GOLD = kisch.golden(NET)
OF = {n: net for net, nodes in GOLD.items() for n in nodes}

U1 = T.part("MCU_RaspberryPi", "RP2350B", "U1", 94, 55, ref_at=(-8.5, -21.7), val_at=(7.5, 22.7))

# ---- right side: every GPIO goes to another sheet by name
OUT = {"USB_5V_EN", "PWR_HOLD", "PANEL_SET", "PANEL_CLR", "AMP_SD", "I2S_DIN", "I2S_BCLK", "I2S_LRCLK", "PANEL_SCS",
       "PANEL_SCLK", "PANEL_SI", "UART_TX"}
IN = {"CHG_STATUS", "CRADLE_DET", "ENCR_A", "ENCR_B", "ENCR_SW", "PANEL_SENSE_N", "UART_RX", "KEY_C", "USB_PRESENT",
      "USB_ALERT", "VBAT_SENSE", "RTC_WAKE", "ENCL_A", "ENCL_B", "ENCL_SW"}
shape = lambda n: "output" if n in OUT else "input" if n in IN else "bidirectional"
for num, pin in U1.pins.items():
    net = OF.get(f"U1.{num}")
    x, y = U1.pin(num)
    if pin[3].startswith("GPIO") and x > 94:
        if net == "PSRAM_CS":
            W((x, y), (x + 2, y))
            LB("PSRAM_CS", (x + 2, y))
        else:
            T.out((x, y), net, shape(net), d=3)
    elif pin[3].startswith("GPIO"):
        T.inp((x, y), net, shape(net), d=2)

# ---- left side
T.inp("U1.35", "RUN", "input", d=5)
tp("TP6", 81, 42)
T.inp("U1.66", "USB_DM_MCU", "bidirectional")
T.inp("U1.67", "USB_DP_MCU", "bidirectional")
S.box(27, 37, 61.5, 78.5, "Flash and RAM on one QSPI bus")
U2 = T.part("Memory_Flash", "W25Q128JVS", "U2", 36, 52, mirror="y", ref_at=(-3.5, -4.6), val_at=(-4.2, 4.6))
U3 = T.part("Memory_RAM", "APS6404L-3SQRx-SN", "U3", 36, 70, mirror="y", ref_at=(-3.5, -4.6), val_at=(-5.6, 4.9))
for u1, u2 in ((75, 1), (71, 6), (72, 5), (74, 2), (73, 3), (70, 7)):
    W(f"U2.{u2}", f"U1.{u1}")
for i, pin in enumerate((6, 5, 2, 3, 7)):            # the RAM's taps: clock nearest the chips
    W((48 + i, 50 + i), (48 + i, 68 + i), f"U3.{pin}")
W("U3.1", (46, 67))
LB("PSRAM_CS", (40.7, 67))
R("R3", 46, 64.5)
W("R3.2", (46, 67))
PW("+3V3", "R3.1")
S.text("R3 holds the RAM off at reset", 41, 76.5)
W("U2.8", (36, 45))
PW("+3V3", (36, 45))
W((36, 46), (30, 46), (30, 47))
C("C20", 30, 48.5, ref_at=(-3.0, -0.5), val_at=(-3.8, 0.5))
PW("GND", "C20.2")
PW("GND", "U2.4", 0.5)
W("U3.8", (36, 63))
PW("+3V3", (36, 63))
W((36, 64), (30, 64), (30, 65))
C("C21", 30, 66.5, ref_at=(-3.0, -0.5), val_at=(-3.8, 0.5))
PW("GND", "C21.2")
PW("GND", "U3.4", 0.5)
# boot key
R("R4", 56, 45.5, 180)
W((56, 49), "R4.1")
W("R4.2", (56, 42), (50, 42))
SW = T.part("Switch", "SW_Push", "SW27", 48, 42, 180, ref_at=(0, -2.6), val_at=(0, -1.6))
PW("GND", "SW27.2", 1)
tp("TP7", 53, 42)
S.text("hold at power-up: USB boot", 28, 40.4)

# crystal
S.o = (14, 0)
W("U1.30", (56, 57), (56, 59), (57, 59))
Y1 = T.part("Device", "Crystal_GND24", "Y1", 58.5, 59, ref_at=(0, -3.7), val_at=(0, -2.7))
R("R2", 66, 61, 270)
W("U1.31", "R2.1")
W("R2.2", (61, 61), (61, 59), "Y1.3")
C("C18", 56, 61.5, ref_at=(-2.7, -0.5), val_at=(-3.1, 0.5))
W((56, 59), "C18.1")
PW("GND", "C18.2")
C("C19", 61, 63.5)
W((61, 61), "C19.1")
PW("GND", "C19.2")
PW("GND", "Y1.2", 0.5)
# debug
W("U1.33", (68, 64))
tp("TP8", 68, 64, 90, at=(-2.2, -0.9))
W("U1.34", (68, 65))
tp("TP9", 68, 65, 90, at=(-2.2, 0.9))

# ---- top: supplies and the core regulator
W("U1.61", (73, 26), (60, 26))
R("R1", 58.5, 26, 90)
W("R1.1", (55, 26))
PW("+3V3", (55, 26))
C("C106", 68, 28.5)
W((68, 26), "C106.1")
PW("GND", "C106.2")
C("C3", 64, 28.5)
W((64, 26), "C3.1")
PW("GND", "C3.2")
LB("VREG_AVDD", (66, 26))
S.flag((73, 26))
for n in (68, 59, 69, 50, 64):
    W(f"U1.{n}", ("y", 29))
W((75, 29), (81, 29))
PW("+3V3", (78, 29), 1.5)
W("U1.63", (82, 24), (86.5, 24))
L1 = L("L1", 88, 24, 90, ref_at=(0, -2.3), val_at=(4, -1.3))
W("L1.2", (103, 24))
C("C2", 93, 26.5)
W((93, 24), "C2.1")
PW("GND", "C2.2")
W("U1.65", (83, 31), (97, 31), (97, 24))
W("U1.10", (85, 31))
tp("TP5", 100, 24)
PW("+1V1", (103, 24), 1)
S.text("Core regulator. L1 has a polarity dot: the dot is at the", 104.5, 27)
S.text("+1V1 end (RP2350 datasheet 6.3.8). C2 is its output capacitor.", 104.5, 28.5)

# ---- bottom
W("U1.62", (79, 79), (80, 79))
W("U1.81", (80, 80))
PW("GND", (80, 80))
W((80, 79), (84, 79))
tp("TP2", 84, 79, 270, at=(2.3, 0))

# ---- decoupling
S.o = (0, 0)
S.box(6, 81, 80, 108, "Decoupling: one 100 nF at each supply pin")
row = ["C1", "C17", "C7", "C8", "C9", "C10", "C11", "C12", "C13", "C14", "C15", "C16", "C103", "C104"]
W((9, 87), (12 + 4.5 * (len(row) - 1), 87))
W((9, 92), (12 + 4.5 * (len(row) - 1), 92))
for i, ref in enumerate(row):
    C(ref, 12 + 4.5 * i, 89.5, ref_at=(0.5, -1.1) if False else None)
    W((12 + 4.5 * i, 87), f"{ref}.1")
    W((12 + 4.5 * i, 92), f"{ref}.2")
PW("+3V3", (9, 87), 1)
PW("GND", (9, 92), 1)
W((70.5, 87), (75, 87))
S.flag((75, 87))
W((70.5, 92), (75, 92))
S.flag((75, 92), 180)
S.text("C1 is the regulator's input capacitor, at VREG_VIN.", 12, 94.8)
row = ["C101", "C4", "C5", "C6", "C105"]
W((9, 99), (12 + 4.5 * (len(row) - 1), 99))
W((9, 104), (12 + 4.5 * (len(row) - 1), 104))
for i, ref in enumerate(row):
    C(ref, 12 + 4.5 * i, 101.5)
    W((12 + 4.5 * i, 99), f"{ref}.1")
    W((12 + 4.5 * i, 104), f"{ref}.2")
PW("+1V1", (9, 99), 1)
W((30, 99), (34, 99))
S.flag((34, 99))
PW("GND", (9, 104), 1)
S.text("C101: the second 4.7 uF on +1V1, at the far side of the chip (datasheet 6.3.8.1).", 35, 102)

if __name__ == "__main__":
    T.finish(sys.argv)
