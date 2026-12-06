# status: draft
"""Sheet 3, power: 5 V in, charger, cell, 3.3 V, the on/off latch, the long-press reset, the cell's voltage divider.
The power path runs along the top, left to right. Run: python power.py OUTDIR"""
import sys
from pathlib import Path

import kisch
from kisch import Sheet

HERE = Path(__file__).parent
NET = HERE.parent / "calc-board.net"
VALUE = kisch.values(NET)

S = Sheet("power", "Power: 5 V in, charger, cell, 3.3 V, on/off", page="3")
for lb, nm in (("Device", "R"), ("Device", "C"), ("Device", "L"), ("Device", "D_Schottky"),
               ("Transistor_FET", "Q_PMOS_GSD"), ("Transistor_FET", "Q_NMOS_GSD"),
               ("Battery_Management", "BQ24075RGT"), ("Regulator_Switching", "TLV62569DBV"),
               ("74xGxx", "SN74LVC1G14DBV"), ("Jumper", "SolderJumper_2_Open"), ("Jumper", "SolderJumper_2_Bridged"),
               ("Connector_Generic_MountingPin", "Conn_01x02_MountingPin"), ("Connector", "TestPoint")):
    S.sym(lb, nm)


def two(kind):
    def f(ref, x, y, rot=0, **kw):
        return S.place(f"Device:{kind}", ref, VALUE[ref], x, y, rot, **kw)
    return f


R, C, L, D = two("R"), two("C"), two("L"), two("D_Schottky")
W, PW, LB, P = S.W, S.PW, S.L, S.P
w = lambda s: 0.21 * len(s)


def fet(ref, x, y, style):
    """style: 'n' gate left, source down. 'n<' gate right. 'p' gate left, source up. 'pass' in a rail: source left,
    drain right, gate down. 'nup' gate left, source up."""
    kind = "Q_PMOS_GSD" if style[0] == "p" else "Q_NMOS_GSD"
    v = VALUE[ref]
    side = {"n": (0, None), "n<": (0, "y"), "p": (0, "x"), "nup": (0, "x"), "pass": (90, "y")}[style]
    if style == "pass":
        ra, va = (-1.6, -2.7), (2.2, -2.7)
    elif style == "n<":
        ra, va = (-2.1 - w(ref), -0.5), (-2.1 - w(v), 0.5)
    else:
        ra, va = (2.1 + w(ref), -0.5), (2.1 + w(v), 0.5)
    return S.place(f"Transistor_FET:{kind}", ref, v, x, y, side[0], side[1], ref_at=ra, val_at=va)


def tp(ref, x, y, rot=0):
    return S.place("Connector:TestPoint", ref, VALUE[ref], x, y, rot,
                   ref_at=(0.9 + w(ref), -1.0 if rot == 0 else 1.0), val_at="hide")


def gl(name, at, rot, shape):
    LB(name, at, rot, "global", shape)


# ============================== 5 V in ==============================
S.o = (-2, 0)
S.box(7, 5, 57.5, 30, "5 V in: the port, or the cradle")
gl("VBUS", (15, 12), 180, "input")
W((15, 12), (34, 12))
fet("Q1", 36, 13, "pass")                       # S (34,12)  D (38,12)  G (36,15)
R("R9", 20, 14.5)                               # holds Q2 off
W((20, 12), "R9.1")
fet("Q2", 25, 16, "p")                          # G (23,16)  S (26,14)  D (26,18)
W("Q2.2", (26, 12))
W("R9.2", (20, 16), "Q2.1")
fet("Q3", 19, 20, "n")                          # G (17,20)  D (20,18)  S (20,22)
W("Q3.3", (20, 16))
PW("GND", "Q3.2")
gl("HOST_HOLD", (15, 20), 180, "input")
W((15, 20), "Q3.1")
R("R7", 31, 14.5)
W((31, 12), "R7.1")
W("R7.2", (31, 18))
W("Q2.3", (36, 18), "Q1.1")
R("R8", 36, 20.5)
W((36, 18), "R8.1")
PW("GND", "R8.2")
S.text("Q1 passes the port's 5 V. Its gate is at half of VBUS (R7, R8).", 8, 26.5)
S.text("While the port gives 5 V out (HOST_HOLD high), Q2 holds Q1 off.", 8, 28)
D("D6", 44, 12, 180)                            # A (42.5)  K (45.5)
W("Q1.3", "D6.2")
D("D7", 44, 8, 180)
gl("CRADLE_5V", (42, 8), 180, "input")
W((42, 8), "D7.2")
W("D7.1", (48, 8), (48, 12))
W("D6.1", (62, 12))
LB("V5IN", (48.5, 12))
S.flag((58, 12))
C("C23", 52, 14.5)
W((52, 12), "C23.1")
PW("GND", "C23.2")

# ============================== charger ==============================
S.o = (-4, 0)
S.box(60.5, 5, 99.5, 46, "Charger with power path")
U10 = S.place("Battery_Management:BQ24075RGT", "U10", VALUE["U10"], 76, 24, ref_at=(-3.4, -5.7), val_at=(4.6, -5.7))
# left  x=71: SYSOFF 20, CE 22, TMR 23, EN1 24, EN2 25, ILIM 27, ISET 28.  right x=81: OUT 20, BAT 23, TS 25, PGOOD 27, CHG 28
W((64, 12), (76, 12), "U10.13")
PW("GND", "U10.8", 1)
LB("SYSOFF", (69, 20), 180)
W((69, 20), "U10.15")
S.NC("U10.14")
W("U10.4", (69, 22), (69, 25), "U10.5")
PW("GND", (69, 25))
R("R10", 63.5, 21.5)                            # EN1 high: 500 mA from the input
W("U10.6", (63.5, 24), "R10.2")
PW("VSYS", "R10.1")
R("R11", 62, 30.5)
W("U10.12", (62, 27), "R11.1")
PW("GND", "R11.2")
R("R12", 67, 30.5)
W("U10.16", (67, 28), "R12.1")
PW("GND", "R12.2")
S.text("EN1 high, EN2 low: 500 mA from the input", 61.5, 37.5)
S.text("ISET 3.57k: 250 mA into the cell", 61.5, 39)
S.text("TMR open: 5 h timer", 61.5, 40.5)
# right side
W("U10.10", (84, 20), (84, 12), (130, 12))      # VSYS, along the top
C("C24", 88, 14.5)
W((88, 12), "C24.1")
PW("GND", "C24.2")
PW("VSYS", (93, 12), 1)
tp("TP12", 97, 12)
W("U10.2", (102, 23))                           # VBAT, to the cell's switch
C("C25", 89, 25.5)
W((89, 23), "C25.1")
PW("GND", "C25.2")
PW("VBAT", (93, 23), 1)
tp("TP3", 97, 23)
R("R13", 85, 29.5)                              # NTC beside the cell
W("U10.1", (85, 25), "R13.1")
PW("GND", "R13.2")
W("U10.7", (83, 27), (83, 38), (89, 38))
R("R14", 87, 35.5)
W("R14.2", (87, 38))
PW("VSYS", "R14.1")
LB("PGOOD_N", (83.3, 38))
D("D8", 90.5, 38)                               # K (89)  A (92)
gl("USB_PRESENT", (93, 38), 0, "output")
W("D8.2", (93, 38))
W("U10.9", (82, 28), (82, 42), (93, 42))
gl("CHG_STATUS", (93, 42), 0, "output")
S.text("Both are open drain, low when true.", 83, 44.5)

# ============================== cell ==============================
S.box(100.5, 15, 131, 46, "Cell, with a switch against a reversed cell")
Q4 = fet("Q4", 108, 24, "pass")                 # S (106,23)  D (110,23)  G (108,26)
Q4.fields = ((1.4 + w("Q4"), 2.6), (1.4 + w(VALUE["Q4"]), 3.6))
W((102, 23), "Q4.2")
JP2 = S.place("Jumper:SolderJumper_2_Open", "JP2", VALUE["JP2"], 108, 19.5, 180, ref_at=(-4.2, -1.1),
              val_at=(1.5, -1.1))
W("JP2.2", (106, 23))
W("JP2.1", (110, 23))
W("Q4.3", (125, 23))
J10 = S.place("Connector_Generic_MountingPin:Conn_01x02_MountingPin", "J10", VALUE["J10"], 127, 23,
              ref_at=(0, -2.8), val_at=(-1.5, -1.8))
W("J10.2", (123, 24), (123, 26))
PW("GND", (123, 26))
PW("GND", "J10.MP", 0.5)
R("R101", 104, 25.5)
W((104, 23), "R101.1")
W("R101.2", (104, 28), (108, 28))
W("Q4.1", (108, 30))
fet("Q15", 109, 32, "n<")                       # G (111,32)  D (108,30)  S (108,34)
PW("GND", "Q15.2")
R("R103", 114, 29.5)
PW("VSYS", "R103.1")
W("R103.2", (114, 32), "Q15.1")
R("R102", 120, 25.5)
W((120, 23), "R102.1")
fet("Q16", 119, 31, "nup")                      # G (117,31)  S (120,29)  D (120,33)
W("R102.2", "Q16.2")
W("Q16.1", (116.5, 31), (116.5, 33))
PW("GND", (116.5, 33))
W("Q16.3", (120, 37), (114, 37), (114, 32))
S.text("Cell reversed: Q16 turns on and pulls Q15's gate below ground.", 101.5, 42)
S.text("Q15 and Q4 go off.", 101.5, 43.5)

# ============================== 3.3 V ==============================
S.o = (0, 0)
S.box(128, 5, 159.7, 30, "3.3 V buck")
W((126, 12), (133, 12))
C("C26", 129.5, 14.5)
W((129.5, 12), "C26.1")
PW("GND", "C26.2")
U14 = S.place("Regulator_Switching:TLV62569DBV", "U14", VALUE["U14"], 136, 13, ref_at=(-1.4, -2.8), val_at=(-3.3, 3.6))
# VIN (133,12)  EN (133,13)  SW (139,12)  FB (139,13)  GND (136,16)
W("U14.1", (132, 13), (132, 12))
PW("GND", "U14.2", 0.5)
JP1 = S.place("Jumper:SolderJumper_2_Bridged", "JP1", VALUE["JP1"], 156, 12, ref_at=(-0.4, -2.1), val_at=(-0.4, -1.1))
L("L3", 143, 12, 90, ref_at=(0, -2.3), val_at=(1.5, -1.3))     # 1 (141.5)  2 (144.5)
W("U14.3", "L3.1")
W("L3.2", "JP1.1")
R("R15", 147, 14.5)
W((147, 12), "R15.1")
R("R16", 147, 20.5)
W("R15.2", "R16.1")
PW("GND", "R16.2")
W("U14.5", (140, 13), (140, 18), (147, 18))
S.text("0.6 V x (1 + 453k / 100k) = 3.32 V", 129, 27)
C("C27", 152, 14.5)
W((152, 12), "C27.1")
PW("GND", "C27.2")
T20 = tp("TP20", 153.5, 12)
T20.fields = ((0, -2.6), "hide")
PW("+3V3", "JP1.2", 1.5)
T4 = tp("TP4", 158, 12, 180)
T4.fields = ((0, 2.5), "hide")

# ============================== on/off latch ==============================
S.box(5, 49, 75, 90, "On and off: three ways to hold the power on")
gl("PWR_HOLD", (16, 58), 180, "input")
R("R18", 22, 58, 90)
W((16, 58), "R18.1")
D("D2", 29, 58, 180)
W("R18.2", "D2.2")
W("D2.1", (44, 58), (44, 84))
S.text("the processor holds it", 7, 56)

gl("PWR_KEY", (16, 68), 180, "bidirectional")
fet("Q6", 28, 68, "p")                          # G (26,68)  S (29,66)  D (29,70)
W((16, 68), "Q6.1")
tp("TP19", 18, 68, 180)
R("R17", 20, 65.5)
W("R17.2", (20, 68))
W("R17.1", (29, 64), "Q6.2")
PW("VBAT", (26, 64), 1)
D("D1", 23, 71.5, 270)                          # K up
W((23, 68), "D1.1")
gl("KEY_C", (16, 75), 180, "output")
W("D1.2", (23, 75), (16, 75))
R("R21", 29, 73.5)
W("Q6.3", "R21.1")
PW("GND", "R21.2")
R("R22", 35, 71, 90)
W((29, 71), "R22.1")
D("D9", 40, 71, 180)
W("R22.2", "D9.2")
W("D9.1", (44, 71))
LB("C_TAP", (30, 71))
S.text("the C key (it pulls PWR_KEY to ground)", 7, 63)

fet("Q7", 28, 84, "p")                          # G (26,84)  S (29,82)  D (29,86)
PW("VSYS", "Q7.2", 1)
LB("PGOOD_N", (20, 84), 180)
W((20, 84), "Q7.1")
R("R23", 35, 86, 90)
W("Q7.3", "R23.1")
D("D10", 40, 86, 180)
W("R23.2", "D10.2")
W("D10.1", (44, 86), (44, 84))
S.text("5 V at the input", 7, 81)

W((44, 71), (60, 71))
LB("PWR_LATCH", (45, 71))
R("R19", 52, 74.5)
W((52, 71), "R19.1")
PW("GND", "R19.2")
C("C28", 56, 74.5)
W((56, 71), "C28.1")
PW("GND", "C28.2")
fet("Q5", 62, 71, "n")                          # G (60,71)  D (63,69)  S (63,73)
PW("GND", "Q5.2")
R("R20", 63, 63.5)
PW("VBAT", "R20.1")
W("R20.2", "Q5.3")
W((63, 67), (68, 67))
LB("SYSOFF", (68, 67))
S.text("SYSOFF high: the charger cuts the cell from VSYS.", 46, 80)
S.text("C28 and R19 hold the latch for about 0.2 s", 46, 81.5)
S.text("through a reset.", 46, 83)

# ============================== long-press reset ==============================
S.box(77, 49, 127, 73, "Hold C for 10 s: reset")
LB("C_TAP", (85, 62), 180)
R("R24", 91, 62, 90)
W((85, 62), "R24.1")
D("D11", 91, 58)                                # K (89.5)  A (92.5)
W("D11.1", (88, 58), (88, 62))
W("D11.2", (94, 58), (94, 62))
W("R24.2", (101, 62))
C("C29", 97, 64.5)
W((97, 62), "C29.1")
PW("GND", "C29.2")
U11 = S.place("74xGxx:SN74LVC1G14DBV", "U11", VALUE["U11"], 107, 62, ref_at=(4.2, 1.6), val_at=(6.2, 2.6))
# in (101,62)  out (112,62)  VCC (105,58)  GND (105,66)  NC (104,60)
S.NC("U11.1")
PW("GND", "U11.3")
W("U11.5", (105, 54))
PW("VBAT", (105, 54))
C("C102", 111, 56.5)
W((105, 55), "C102.1")
PW("GND", "C102.2")
D("D12", 116, 62)                               # K (114.5)  A (117.5)
W("U11.4", "D12.1")
gl("RUN", (119, 62), 0, "output")
W("D12.2", (119, 62))
S.text("1M and 22 uF: about 10 s. D11 empties C29 when C is let go.", 82.5, 70.5)

# ============================== cell voltage ==============================
S.box(81, 75, 121, 97, "Cell voltage to the ADC")
fet("Q10", 88, 90, "n")                         # G (86,90)  D (89,88)  S (89,92)
PW("GND", "Q10.2")
W("Q10.1", (84.5, 90))
PW("+3V3", (84.5, 90), 1)
R("R25", 89, 83.5)
W("R25.2", "Q10.3")
fet("Q9", 96, 86, "p")                          # G (94,86)  S (97,84)  D (97,88)
W((89, 86), "Q9.1")
W("R25.1", (97, 82), "Q9.2")
PW("VBAT", (93, 82), 1)
R("R26", 103, 89, 90)
W("Q9.3", (97, 89), "R26.1")
W("R26.2", (113, 89))
R("R27", 107, 91.5)
W((107, 89), "R27.1")
PW("GND", "R27.2")
C("C30", 111, 91.5)
W((111, 89), "C30.1")
PW("GND", "C30.2")
gl("VBAT_SENSE", (113, 89), 0, "output")
S.text("On only while 3.3 V is on, so the cell", 99, 80.5)
S.text("does not feed an unpowered pin.", 99, 82)

if __name__ == "__main__":
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE
    sch = out / "power.kicad_sch"
    S.write(sch)
    bad = kisch.check(S, sch, kisch.golden(NET))
    print("\n".join(bad) if bad else f"netlist: {len([r for r in S.parts if r[0] != '#'])} parts, all pins match")
    kisch.render(sch, out)
