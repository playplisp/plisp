# status: draft
"""Sheet 8, add-on ports: the fused 3.3 V, the two Qwiic ports, the SAO port and the row of pins."""
import sys

from lay import Tools, VALUE

T = Tools("ports", "Add-on ports: Qwiic, SAO, pin row", "8")
S, W, PW, LB, R, C, tp, gl = T.S, T.W, T.PW, T.LB, T.R, T.C, T.tp, T.gl


def esd(ref, x, y, side=1.9, drop=0):
    """An ESD diode that hangs from a line at (x, y)."""
    T.TVS(ref, x, y + 2.5 + drop, 270, ref_at=(side, 0), val_at="hide")
    W((x, y), f"{ref}.1")
    PW("GND", f"{ref}.2")


# ============================== supply ==============================
S.box(5, 6, 70, 26, "3.3 V for add-ons: through a fuse, off with the calc")
PW("+3V3", (12, 15), 1)
T.S.sym("Device", "Polyfuse")
S.place("Device:Polyfuse", "R56", VALUE["R56"], 20, 15, 90, ref_at=(0, -1.7), val_at=(2, 1.8))
W((12, 15), "R56.1")
R("R131", 42, 15, 90)
W("R56.2", "R131.1")
PW("V3_IO", (27, 15), 1)
W("R131.2", (56, 15))
PW("V3_QWIIC", (56, 15), 1)
S.flag((33, 15))
S.flag((49, 15))
S.text("R56: resettable fuse, 200 mA (JK-SMD0805-020-30V).", 8, 20.5)
S.text("R131: a place for a ferrite in the Qwiic ports' supply.", 8, 22.5)
S.text("No cell voltage and no 5 V on these ports.", 8, 24.5)

# ============================== Qwiic ==============================
S.box(72, 6, 158, 70, "Qwiic ports: I2C1, apart from the clock chip's bus")
gl("IO_SCL", (80, 25), 180, "bidirectional")
gl("IO_SDA", (80, 26), 180, "bidirectional")
R("R63", 86, 20.5)
W("R63.2", (86, 25))
PW("V3_IO", "R63.1")
R("R62", 91, 20.5)
W("R62.2", (91, 26))
PW("V3_IO", "R62.1")
esd("D41", 97, 25, drop=1)
esd("D40", 103, 26)
for j, y in (("J8", 27), ("J9", 59)):
    T.part("Connector_Generic_MountingPin", "Conn_01x04_MountingPin", j, 142, y, mirror="x", ref_at=(3.5, -0.6),
           val_at=(7, 0.6))
    # pins x=140: 4 SCL y-2, 3 SDA y-1, 2 3.3 V y, 1 GND y+1; MP (142, y-4)
    W(f"{j}.1", (139, y + 1), (139, y + 2))
    PW("GND", (139, y + 2))
    W(f"{j}.MP", (142, y - 5), (146, y - 5), (146, y - 3))
    PW("GND", (146, y - 3))
    W(f"{j}.2", (135, y), (135, y - 6))
    PW("V3_QWIIC", (135, y - 6))
W((80, 25), "J8.4")
W((80, 26), "J8.3")
W((130, 26), (130, 58), "J9.3")
W((132, 25), (132, 57), "J9.4")
for u, y in (("U20", 36), ("U21", 52)):
    T.part("Power_Protection", "SRV05-4", u, 118, y, ref_at=(-3.3, -4.6), val_at=(4.5, -4.4))
    PW("GND", f"{u}.2", 0.5)
    S.NC(f"{u}.4", f"{u}.6")
# U20: IO1 (113,35)  IO2 (113,37)  VP (118,31)  VN (118,41).  U21: IO1 (113,51)  IO2 (113,53)  VP (118,47)
W((110, 26), (110, 51), "U21.1")
W((110, 35), "U20.1")
W((108, 25), (108, 53), "U21.3")
W((108, 37), "U20.3")
W("U20.5", (118, 30), (126, 30))
W("U21.5", (118, 46), (126, 46), (126, 30))
PW("V3_QWIIC", (126, 30), 1)
S.text("The factory fits both connectors and the pull-ups.", 76, 62)
S.text("U20, U21: one ESD array for each port (two of its four lines are used).", 76, 64)
S.text("D40, D41: ESD H3V3LD5B, for the SAO port's bare pads on the same bus.", 76, 66)

# ============================== row and SAO ==============================
S.box(5, 28, 70, 111, "Pin row and SAO port (not fitted): 100 ohm and an ESD diode in each signal")
J6 = T.part("Connector_Generic", "Conn_01x07", "J6", 58, 60, ref_at=(0, -4.7), val_at=(0.5, 4.8))
# pins x=56: 1 GND 51, 2 3.3 V 52, 3 TX 53, 4 RX 54, 5 55, 6 56, 7 57
ROWS = (("UART_TX", "R64", "D33", 38, 48, 3), ("UART_RX", "R65", "D34", 49, 46, 4), ("GPIO35", "R57", "D35", 57, 44, 5),
        ("GPIO42", "R58", "D36", 65, 46, 6), ("GPIO43", "R59", "D37", 73, 48, 7))
for name, r, d, y, jog, pin in ROWS:
    gl(name, (13, y), 180, "bidirectional")
    R(r, 22, y, 90)
    W((13, y), f"{r}.1")
    esd(d, 29, y)
    if jog:
        W(f"{r}.2", (jog, y), (jog, S.P(f"J6.{pin}")[1]), f"J6.{pin}")
    else:
        W(f"{r}.2", f"J6.{pin}")
LB("IO_TX", (33, 38))
LB("IO_RX", (33, 49))
LB("IO_35", (33, 57))
LB("IO_42", (33, 65))
LB("IO_43", (33, 73))
tp("TP10", 16, 38)
tp("TP11", 15, 49, 180)
R("R66", 18, 45.5)
W("R66.2", (18, 49))
PW("+3V3", "R66.1")
W("J6.1", (54, 57))
PW("GND", (54, 57), rot=270)
W("J6.2", (51, 58), (51, 51))
PW("V3_IO", (51, 51))
T.S.sym("Connector_Generic", "Conn_02x03_Odd_Even")
J7 = T.part("Connector_Generic", "Conn_02x03_Odd_Even", "J7", 53, 92, ref_at=(0.5, -2.7), val_at=(0.5, 2.8))
# odd pins x=51: 1 3.3 V 87, 3 SDA 88, 5 IO_36 89.  even x=56: 2 GND 87, 4 SCL 88, 6 IO_37 89
gl("GPIO36", (13, 93), 180, "bidirectional")
R("R60", 22, 93, 90)
W((13, 93), "R60.1")
esd("D38", 29, 93)
W("R60.2", "J7.5")
LB("IO_36", (33, 93))
gl("GPIO37", (13, 100), 180, "bidirectional")
R("R61", 22, 100, 90)
W((13, 100), "R61.1")
esd("D39", 29, 100)
W("R61.2", (61, 100), (61, 93), "J7.6")
LB("IO_37", (33, 100))
W("J7.1", (49, 91), (49, 87))
PW("V3_IO", (49, 87))
W("J7.3", (46, 92), (46, 88), (43, 88))
gl("IO_SDA", (43, 88), 180, "bidirectional")
W("J7.2", (58, 91))
PW("GND", (58, 91), rot=90)
W("J7.4", (63, 92))
gl("IO_SCL", (63, 92), 0, "bidirectional")
S.text("The SAO port's order is SAO v1.69bis.", 8, 108.5)
S.text("D33 to D39: ESD H3V3LD5B, fitted.", 40, 108.5)
S.text("TP10, TP11: the UART for boot text.", 8, 32)

# ============================== board marks ==============================
S.box(72, 72, 158, 94, "Board: keyring hole and fiducials")
T.S.sym("Mechanical", "MountingHole_Pad")
S.place("Mechanical:MountingHole_Pad", "H1", VALUE["H1"], 82, 81, ref_at=(3, -1), val_at=(4.2, 0))
PW("GND", "H1.1", 1)
T.S.sym("Mechanical", "Fiducial")
for n in (1, 2, 3):
    S.place("Mechanical:Fiducial", f"FID{n}", VALUE[f"FID{n}"], 96 + 12 * n, 81, ref_at=(0, -2.2), val_at=(0, 2.2))
S.text("The keyring hole's plating is on ground.", 76, 90)

if __name__ == "__main__":
    T.finish(sys.argv)
