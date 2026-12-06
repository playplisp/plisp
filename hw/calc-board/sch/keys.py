# status: draft
"""Sheet 6, keys and wheels: the key matrix (5 rows, 6 columns, 25 keys), the power key, and the two wheels."""
import sys

from lay import Tools, VALUE

T = Tools("keys", "Keys and wheels", "6")
S, W, PW, LB, R, C, tp, gl = T.S, T.W, T.PW, T.LB, T.R, T.C, T.tp, T.gl
T.S.sym("Switch", "SW_Push")

# ============================== matrix ==============================
S.box(5, 6, 106, 76, "Key matrix: a key joins its row to its column")
CX = [40 + 12 * c for c in range(6)]
RY = [20 + 8 * r for r in range(5)]
KEYS = {}
for ref, v in VALUE.items():
    if ref.startswith("SW") and "(r" in v and ref != "SW2":
        r, c = int(v.split("(r")[1][0]), int(v.split(" c")[1][0])
        KEYS[(r, c)] = ref
for r, y in enumerate(RY):
    gl(f"ROW{r}", (12, y), 180, "bidirectional")
    R(f"R{110 + r}", 16, y, 90)
    W((12, y), f"R{110 + r}.1")
    last = max(c for (rr, c) in KEYS if rr == r)
    W(f"R{110 + r}.2", (CX[last] - 6, y))
    LB(f"ROW{r}_K", (26, y))
    T.TVS(f"D{20 + r}", 22, y + 2.5, 270, ref_at=(-1.9, 0), val_at="hide")
    W((22, y), f"D{20 + r}.1")
    PW("GND", f"D{20 + r}.2")
for c, x in enumerate(CX):
    top = min(r for (r, cc) in KEYS if cc == c)
    W((x, RY[top] - 2), (x, 61))
    R(f"R{115 + c}", x, 63.5, 180)
    W((x, 61), f"R{115 + c}.2")
    W(f"R{115 + c}.1", (x, 67))
    gl(f"COL{c}", (x, 67), 270, "bidirectional")
    LB(f"COL{c}_K", (x, 60.6), 90)
    T.TVS(f"D{25 + c}", x + 4, 62.5, 270, ref_at=(1.9, 0), val_at="hide")
    W((x, 59), (x + 4, 59), f"D{25 + c}.1")
    PW("GND", f"D{25 + c}.2")
for (r, c), ref in KEYS.items():
    x, y = CX[c], RY[r]
    S.place("Switch:SW_Push", ref, VALUE[ref], x - 4, y - 2, ref_at=(-1, -3.3), val_at=(-0.5, -2.3))
    W(f"{ref}.1", (x - 6, y))
    W(f"{ref}.2", (x, y - 2))
S.text("R110 to R120: 1 k between each key line and the processor, against static from a finger.", 8, 71.5)
S.text("D20 to D30: places for an ESD diode (H3V3LD5B), not fitted. No diode at each key, as on the first unit.", 8, 73.5)

# ============================== power key ==============================
S.box(108, 6, 158, 28, "Power key: the AC key, at row 0, column 1")
S.place("Switch:SW_Push", "SW2", VALUE["SW2"], 136, 16, ref_at=(-1, -3.3), val_at=(-0.5, -2.3))
gl("PWR_KEY", (120, 16), 180, "output")
W((120, 16), "SW2.1")
W("SW2.2", (141, 16), (141, 18))
PW("GND", (141, 18))
T.TVS("D31", 127, 18.5, 270, ref_at=(1.9, -0.5), val_at="hide")
W((127, 16), "D31.1")
PW("GND", "D31.2")
S.text("To the on/off circuit (sheet 3). D31: a place for", 111, 24.5)
S.text("an ESD diode of 5 V or more, not fitted.", 111, 26)

# ============================== wheels ==============================
S.box(108, 30, 158, 76, "Wheels: two encoders with a push switch")
T.S.sym("Device", "RotaryEncoder_Switch")
for ref, side, y, r0 in (("ENC1", "R", 42, 122), ("ENC2", "L", 60, 125)):
    S.place("Device:RotaryEncoder_Switch", ref, VALUE[ref], 134, y, ref_at=(-1, -4.6), val_at=(4, -3.6))
    # A (131,y-1)  C (131,y)  B (131,y+1)  S1 (137,y-1)  S2 (137,y+1)
    for pin, dy, k in (("A", -3, 0), ("B", 3, 1)):
        R(f"R{r0 + k}", 121, y + dy, 90)
        W(f"{ref}.{pin}", (128, y + dy // 3), (128, y + dy), f"R{r0 + k}.2")
        W(f"R{r0 + k}.1", (117, y + dy))
        gl(f"ENC{side}_{pin}", (117, y + dy), 180, "output")
    W(f"{ref}.C", (126, y), (126, y + 5))
    PW("GND", (126, y + 5))
    R(f"R{r0 + 2}", 143, y - 1, 270)
    W(f"{ref}.S1", f"R{r0 + 2}.2")
    W(f"R{r0 + 2}.1", (147, y - 1))
    gl(f"ENC{side}_SW", (147, y - 1), 0, "output")
    W(f"{ref}.S2", (139, y + 1), (139, y + 3))
    PW("GND", (139, y + 3))
S.text("1 k in each line. The wheel's metal frame is on ground.", 111, 72)

if __name__ == "__main__":
    T.finish(sys.argv)
