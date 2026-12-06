# status: draft
"""U-CALC-CS, the p'lisp calc board (RP2350B): the first netlist. DRAFT, before IP-5.

Sources:
  [parts]  docs/workstreams/WS-HW/parts/crowd-supply-calc.md (CS-nn; CS-20 and CS-21 give
           Raspberry Pi's minimal-design values, RP-008280-DS-2 Figure 16)
  [h22]    docs/workstreams/WS-HW/h22-board-inputs.md section 2 (pin map proposal)
  [0062]   CADR-0062: RP2350B, PSRAM chip select on GPIO 47
  [0106]   CADR-0106: a second wheel. Its GPIO 23-25 are this design's proposal.

Open inputs are connectors whose value says OPEN: the panel (CADR-0043
quote). Key and wheel footprints are nominal (DG-2; no datasheet pads).
No ERC() or generate_netlist() here (hw/README.md). Pins are taken by NUMBER.
"""

from skidl import POWER, SKIDL, TEMPLATE, Net, Part, Pin

T = Pin.types
R0402, C0402 = "Resistor_SMD:R_0402_1005Metric", "Capacitor_SMD:C_0402_1005Metric"
C0805 = "Capacitor_SMD:C_0805_2012Metric"


def part(lib, name, ref, fp, value=None):
    p = Part(lib, name, ref=ref, tag=ref, footprint=fp)
    if value:
        p.value = value
    return p


def template(name, prefix, pins):
    return Part(name=name, tool=SKIDL, dest=TEMPLATE, ref_prefix=prefix,
                pins=[Pin(num=str(n), name=nm, func=f) for n, nm, f in pins])


gnd, v3, v11 = Net("GND"), Net("+3V3"), Net("+1V1")
vbus, vsys = Net("VBUS"), Net("VSYS")
count = {"R": 0, "C": 0}


def two(kind, value, a, b, fp=None):
    count[kind] += 1
    p = part("Device", kind, f"{kind}{count[kind]}", fp or {"R": R0402, "C": C0402}[kind], value)
    a += p[1]
    b += p[2]


# --- U1 RP2350B -------------------------------------------------------------------
u1 = part("MCU_RaspberryPi", "RP2350B", "U1",
          "Package_DFN_QFN:QFN-80-1EP_10x10mm_P0.4mm_EP3.4x3.4mm_ThermalVias")
# GPIO -> pin of the QFN-80; check.py compares each with KiCad's symbol.
GP = dict(enumerate((
    77, 78, 79, 80, 1, 2, 3, 4, 6, 7, 8, 9, 11, 12, 13, 14, 16, 17, 18, 19, 20, 21, 22, 23,
    25, 26, 27, 28, 36, 37, 38, 39, 40, 42, 43, 44, 45, 46, 47, 48, 49, 52, 53, 54, 55, 56,
    57, 58)))
used = set()


def wire(name, gpio, *pins):
    used.add(gpio)
    net = Net(name)
    net += u1[GP[gpio]]
    for p in pins:
        net += p
    return net


for p in (5, 15, 24, 29, 41, 50, 60, 76, 59, 64, 68, 69):  # IOVDD x8, ADC, VREG_VIN, USB, QSPI
    v3 += u1[p]
for p in (10, 32, 51, 65):  # DVDD x3, VREG_FB
    v11 += u1[p]
gnd += u1[62], u1[81]
# Core regulator [parts CS-20]. VREG_AVDD is filtered from +3V3 by 33R and 4.7uF.
# Revision 3: the coil's own footprint, with the polarity dot at pad 2 (the 1.1 V end). RP2350 datasheet 6.3.8: "The
# inductor must be marked for polarity ... and placed on the layout as indicated in Figure 23": the dot is at the
# output capacitor's end, not at VREG_LX. KiCad's footprint has no mark, so revision 2 did not say which way round.
l1 = part("Device", "L", "L1", "plisp:L_AOTA-B201610S_dot",
          "3.3uH AOTA-B201610S3R3-101-T")
Net("VREG_LX").connect(u1[63], l1[1])
v11 += l1[2]
avdd = Net("VREG_AVDD")
avdd += u1[61]
two("R", "33", v3, avdd)
# These two nets get their power through L1 and R1, which ERC reads as passive. POWER is SKiDL's
# form of KiCad's PWR_FLAG: it says that the net is driven; it hides no other check.
v11.drive = avdd.drive = POWER
for net in (v3, v11, avdd):
    two("C", "4.7uF", net, gnd)
# Revision 3: a second 4.7 uF on the 1.1 V net, at the far side of the chip (RP2350 datasheet 6.3.8.1: "for best
# performance we recommend a second 4.7 uF capacitor is used on the VOUT net ... Don't place this near LX/COUT").
# Its own reference: the counter's next number would move every later capacitor's number.
_c = part("Device", "C", "C101", C0402, "4.7uF")
v11 += _c[1]
gnd += _c[2]
# Decoupling [parts CS-21]: 3 on +1V1 and 9 on +3V3 (pins 68 and 69 share one). CS-21 does not
# say which capacitor serves ADC_AVDD (pin 59), so this draft adds a tenth. To check.
for _ in range(3):
    two("C", "100nF", v11, gnd)
for _ in range(10):
    two("C", "100nF", v3, gnd)
two("C", "10uF", v3, gnd, C0805)
# Revision 3: one 100 nF for each supply pin of U1, each within 3 mm of its pin (the layout checker's rule NEW-g4-07,
# and the Raspberry Pi minimal design's habit). Before: 13 small capacitors for 17 pins. Two more on 3.3 V (so pins 68
# and 69 no longer share), one more on 1.1 V (at VREG_FB's pin, on the output side of the regulator's capacitor), and one
# on VREG_AVDD after its 33 ohm (beside the 4.7 uF that the datasheet asks for). Their own references, as C101.
for _ref, _net in (("C103", v3), ("C104", v3), ("C105", v11), ("C106", avdd)):
    _c = part("Device", "C", _ref, C0402, "100nF")
    _net += _c[1]
    gnd += _c[2]

# --- Crystal [parts CS-04] ----------------------------------------------------------
y1 = part("Device", "Crystal_GND24", "Y1", "Crystal:Crystal_SMD_3225-4Pin_3.2x2.5mm",
          "12MHz ABM8-272-T3")
xin, xout, xtal = Net("XIN"), Net("XOUT"), Net("XTAL_OUT")
xin += u1[30], y1[1]
xout += u1[31]
xtal += y1[3]
gnd += y1[2], y1[4]
two("R", "1k", xout, xtal)
two("C", "15pF", xin, gnd)
two("C", "15pF", xtal, gnd)

# --- QSPI bus: flash [parts CS-02] and PSRAM [parts CS-03, 0062] ---------------------
u2 = part("Memory_Flash", "W25Q128JVS", "U2", "Package_SO:SOIC-8_5.3x5.3mm_P1.27mm",
          "W25Q128JVSIQ")
u3 = part("Memory_RAM", "APS6404L-3SQRx-SN", "U3", "Package_SO:SOIC-8_3.9x4.9mm_P1.27mm",
          "APS6404L-3SQR-SN")
for name, mcu, fl, ps in (("QSPI_SCLK", 71, 6, 6), ("QSPI_SD0", 72, 5, 5),
                          ("QSPI_SD1", 74, 2, 2), ("QSPI_SD2", 73, 3, 3),
                          ("QSPI_SD3", 70, 7, 7)):
    Net(name).connect(u1[mcu], u2[fl], u3[ps])
qss = Net("QSPI_SS")
qss += u1[75], u2[1]
v3 += u2[8], u3[8]
gnd += u2[4], u3[4]
two("C", "100nF", v3, gnd)
two("C", "100nF", v3, gnd)
psram_cs = wire("PSRAM_CS", 0, u3[1])   # XIP_CS1n is on GPIO 0, 8, 19 or 47: 0 is beside the flash pins (route2/pins_rev2.py)
two("R", "10k", v3, psram_cs)  # holds the PSRAM off at reset
boot = part("Switch", "SW_Push", "SW27", "Button_Switch_SMD:SW_SPST_B3U-1000P", "BOOTSEL")
bsel = Net("BOOTSEL")
bsel += boot[1]
gnd += boot[2]
two("R", "1k", qss, bsel)

# --- USB-C [parts CS-16], device and host [ASK-0123] -----------------------------------
# Revision 3: the port is HCTL HC-TYPE-C-16P-CB0.8 (LCSC C2894900: 1285 in stock on 2026-11-30; GCT's USB4505: 10).
# Its drawing (HC-TYPE-C-16P-CB0.8 rev A, sheets 1 and 2) has the same shell (8.94 x 3.16 x 6.5), lands, slots and
# cutout as GCT's; the one difference is that its shell sits 0.8 mm into the board, not 1.0.
j1 = part("Connector", "USB_C_Receptacle_USB2.0_16P", "J1",
          "plisp:USB_C_16P_MidMount_CB0.8", "HC-TYPE-C-16P-CB0.8")
# Revision 3: the port's 5 V pins have their own net. Between it and VBUS is a place for a ferrite (the research lane's
# rule E4, docs/design/certification-checklist.md): 0 ohm in 0805 now (Uniroyal's sheet V.3, section 7: a 0805 jumper
# carries 2 A; the port takes or gives 0.5 A). At the port, a surge diode with a 24 V stand-off (SMF24A): a 5 V part,
# as rule U5 first asked, would conduct and burn on a faulty charger's 20 V, which the switch Q1 is made to stand. It
# clamps at 38.9 V at its rated pulse, over the 30 V of Q1 and Q2: it takes the edge off a surge, it is no guarantee.
vbus_j = Net("VBUS_J")
vbus_j += j1["A4"], j1["A9"], j1["B4"], j1["B9"]
_r = part("Device", "R", "R132", "Resistor_SMD:R_0805_2012Metric", "0R 0805")
vbus_j += _r[1]
vbus += _r[2]
_d = part("Device", "D_TVS", "D32", "plisp:D_SMF_SOD-123FL", "SMF24A")
vbus_j += _d[1]
gnd += _d[2]
gnd += j1["A1"], j1["A12"], j1["B1"], j1["B12"], j1["SH"]
dp, dm, dpm, dmm = Net("USB_DP"), Net("USB_DM"), Net("USB_DP_MCU"), Net("USB_DM_MCU")
dp += j1["A6"], j1["B6"]
dm += j1["A7"], j1["B7"]
# The cradle takes the USB port while its 5 V is there [0116]. FSUSB42: SEL low is the port.
mdp, mdm, cdp, cdm = Net("USB_DP_MUX"), Net("USB_DM_MUX"), Net("CRADLE_DP"), Net("CRADLE_DM")
u13 = part("Interface_USB", "FSUSB42MUX", "U13", "Package_SO:MSOP-10_3x3mm_P0.5mm", "FSUSB42MUX")
v3 += u13[1]
gnd += u13[5], u13[10]
# The switch's two channels are the same. Revision 2 gives D+ the channel of pins 4, 6 and 8 and D- the other one
# (revision 1: the other way round): the two outputs then reach U1's pins 66 and 67 without a crossing (route2/floorplan.py).
mdp += u13[4]
mdm += u13[3]
dp += u13[6]
dm += u13[7]
cdp += u13[8]
cdm += u13[9]
two("C", "100nF", v3, gnd)
dpm += u1[67]
dmm += u1[66]
two("R", "27", mdp, dpm)
two("R", "27", mdm, dmm)
cc1, cc2 = Net("CC1"), Net("CC2")
cc1 += j1["A5"]
cc2 += j1["B5"]
for pin in ("A8", "B8"):
    j1[pin] += NC  # noqa: F821

# --- Power [DG-9, parts CS-13 to CS-15, CADR-0112, CADR-0116, CADR-0151]. Read: TI SLUS810N (BQ24075), SLVSDG1C (TLV62569).
vbat = Net("VBAT")
SOT23 = "Package_TO_SOT_SMD:SOT-23"


def fet(kind, ref, g, d, s, value):
    q = part("Transistor_FET", f"Q_{kind}MOS_GSD", ref, SOT23, value)
    q[1].func = T.PASSIVE   # a gate: some are driven through a resistor only
    g += q[1]
    s += q[2]
    d += q[3]


# Revision 3: the SOD-323 diodes are on the maker's lands (0.7 x 0.7; the footprint audit of 2026-11-29).
def schottky(ref, a, k, value="BAT54WS", fp="plisp:D_SOD-323_0.7x0.7"):
    d = part("Device", "D_Schottky", ref, fp, value)
    a += d["A"]
    k += d["K"]


# 5 V in: the port through a switch that is off while the port gives 5 V itself, or the cradle; a diode each, so neither feeds the
# other (CADR-0116). The switch's gate is at half of VBUS, so it stands 20 V. A faulty charger that gives 20 V
# still kills U8 (a 7 V part): that is accepted. (Revision 3: U9's clamp pin is on 3.3 V, so U9 no longer sees it.) The diodes cost about 0.3 V.
vsw, v5in, vcr = Net("VBUS_SW"), Net("V5IN"), Net("CRADLE_5V")
vgate, hoff = Net("VBUS_G"), Net("HOST_OFF_N")
hact, hhold = Net("HOST_ACT"), Net("HOST_HOLD")
fet("P", "Q1", vgate, vsw, vbus, "AO3401A")
two("R", "100k", vbus, vgate)
two("R", "100k", vgate, gnd)
fet("P", "Q2", hoff, vgate, vbus, "AO3401A")
two("R", "100k", vbus, hoff)
fet("N", "Q3", hhold, hoff, gnd, "BSS138")
schottky("D6", vsw, v5in, "B5819W", "Diode_SMD:D_SOD-123")
schottky("D7", vcr, v5in, "B5819W", "Diode_SMD:D_SOD-123")
v5in.drive = gnd.drive = POWER
two("C", "4.7uF 25V", v5in, gnd, C0805)
# Charger with power path. 500 mA from the input (EN1 high, EN2 low; 100 mA until VSYS is up), 250 mA into the 500 mAh cell. No thermistor in a
# two-wire cell: TS holds 10k. TMR open: the 5 h timer. VSYS stays below 5.3 V here (the input's diode), so under the buck's and the amp's 5.5 V. SYSOFF high cuts the cell from VSYS (4 to 6.5 uA left); 5 V at the input powers VSYS.
u10 = part("Battery_Management", "BQ24075RGT", "U10", "Package_DFN_QFN:VQFN-16-1EP_3x3mm_P0.5mm_EP1.6x1.6mm", "BQ24075RGTR")
sysoff, pgood, en1 = Net("SYSOFF"), Net("PGOOD_N"), Net("CHG_EN1")
v5in += u10[13]
vsys += u10[10], u10[11]
vbat += u10[2], u10[3]
gnd += u10[4], u10[5], u10[8], u10[17]
sysoff += u10[15]
en1 += u10[6]
pgood += u10[7]
u10[14] += NC  # noqa: F821
two("R", "47k", vsys, en1)
# TS: a 10k NTC on the board's back 2 mm from the cell, which is stuck there (the maintainer, 2026-11-30: "do both now", ASK-0158;
# CADR-0219). TI SLUS810N: the pin gives 75 uA; charging stops under 0.3 V (hot) and over 2.1 V (cold); "The allowed
# temperature range for 103AT-2 type thermistor is 0 C to 50 C". Murata NCP15XH103 has the 103AT's B (3434 K, 25/85).
# Before: a fixed 10k, so the charger never stopped for temperature.
for pin, value, name in ((12, "3.09k 1%", "CHG_ILIM"), (16, "3.57k 1%", "CHG_ISET"), (1, "10k NTC NCP15XH103F03RC", "CHG_TS")):
    n_ = Net(name)
    n_ += u10[pin]
    two("R", value, n_, gnd)
two("C", "10uF", vsys, gnd, C0805)
two("C", "4.7uF", vbat, gnd, C0805)
u10[9].func = u10[7].func = T.PASSIVE  # open drain
wire("CHG_STATUS", 1, u10[9])  # low while it charges: firmware turns on the pin's pull-up
schottky("D8", wire("USB_PRESENT", 34), pgood)  # LOW when 5 V is there (PGOOD): the diode keeps VSYS off the pin; its pull-up on
two("R", "100k", vsys, pgood)
# The cell's plug: JST GH, so that it cannot go into the speaker's (SH). The cell has its own protection (a pack with a
# protection board: the order must say so).
batp = Net("BAT_PLUS")
j10 = part("Connector_Generic_MountingPin", "Conn_01x02_MountingPin", "J10", "Connector_JST:JST_GH_SM02B-GHS-TB_1x02-1MP_P1.25mm_Horizontal", "SM02B-GHS-TB cell")
batp += j10[1]
gnd += j10[2], j10["MP"]
# A cell plugged the wrong way round (the maintainer, 2026-11-30: "do both now", ASK-0158; CADR-0219). Q4 is in the cell's
# plus lead (drain at the plug, source at VBAT; its body diode lets the cell feed VBAT, never the other way). Before,
# its gate was at ground: a reversed cell kept it off only with no 5 V, because with 5 V the charger lifts VBAT, the
# source, and Q4 turned on into the reversed cell. Now:
#   R101 (470k) holds Q4's gate at VBAT: off, unless Q15 pulls the gate to ground.
#   Q15 is on while BAT_SENSE is high. R103 (1M) pulls BAT_SENSE up to VSYS, which the 5 V input feeds, and Q16's body
#     diode lifts it from the cell (to the cell's voltage less 0.6 V) when there is no 5 V.
#   Q16 (gate at ground, source at the plug through R102) turns on when the plug goes about 1 to 1.8 V or more BELOW ground:
#     it then pulls BAT_SENSE down to the plug's negative voltage, and Q15 and Q4 go off.
# Cases (steady state; nothing here was built or simulated: the first boards test it):
#   cell the right way, no 5 V, unit off: BAT_SENSE = (cell - 0.4 V) x 1M / 1.1M (2.4 to 3.5 V), Q15 on, Q4 on (VGS -3.0 to
#     -4.2 V);
#   cell the right way, 5 V: the same, and R103 holds BAT_SENSE up as well;
#   cell reversed (-2.5 to -4.2 V at the plug), with 5 V or without: Q16's VGS is +1.8 to +3.9 V, it is on, BAT_SENSE
#     is -1.8 to -3.9 V (R102 carries the 2 to 9 uA of R103), Q15 off, Q4's gate at VBAT, Q4 off. Q4 stands 8.4 V at
#     most (limit 30 V). With no 5 V, R103 pulls VSYS and VBAT to about -0.3 V with under 4 uA (the chips' input diodes);
#   no cell, an empty cell (0 V), or a cell whose protection has opened, with 5 V: Q16 is off, R103 holds BAT_SENSE at
#     VSYS, Q15 is on and Q4's gate is at ground, as it always was before this change: the charger reaches the plug;
#   a reversed cell weaker than 1.0 to 1.8 V (by Q16's threshold, 0.8 to 1.5 V): not seen as reversed. A pack's
#     protection opens long before a cell is that low. The firmware cannot see a reversed cell: the unit then runs from
#     5 V only, and VBAT reads as a full cell.
# Limits read: AO3401A (AOS rev 3.1) VGS +-12 V, threshold -0.5 to -1.3 V, VDS -30 V; BSS138 (JCET) VGS +-20 V,
# threshold 0.8 to 1.5 V, 100 nA off at 30 V and 25 C (0.05 V across R101; at 50 C several times more, still under
# Q4's least threshold; not covered: hotter than the product's range). Cost: 9 to 12 uA more from the cell while the unit is
# off (R101 across the cell with Q15 on, 6 to 9 uA; the cell through R102, Q16's diode and R103 into VSYS, 2 to 4 uA).
# Not covered: the moments when a reversed cell is plugged in with 5 V present, and each time 5 V comes back with the
# cell still reversed (Q4's gate follows its source through R101 in about 0.3 ms: for 1 to 2 ms Q4 passes part of the
# charger's current, a few millijoules), and a static spark at the plug.
q4g, q15g, q16s = Net("BAT_GATE"), Net("BAT_SENSE"), Net("BAT_REV")
fet("P", "Q4", q4g, batp, vbat, "AO3401A")
# Revision 3, for rescue: an open solder jumper across Q4. A drop of solder joins the cell straight to VBAT if the
# switch block has a fault on a made board (the block passed its simulation, 2026-12-02; no bench test yet). Bridged,
# the board has no protection against a reversed cell.
jp2 = part("Jumper", "SolderJumper_2_Open", "JP2", "Jumper:SolderJumper-2_P1.3mm_Open_RoundedPad1.0x1.5mm", "CELL SWITCH BYPASS")
batp += jp2[1]
vbat += jp2[2]
fet("N", "Q15", q15g, q4g, gnd, "BSS138")
fet("N", "Q16", gnd, q15g, q16s, "BSS138")
# Their own references (R101 to R103), not the counter's: the board is routed, and a new part in the middle of the
# file would give every later resistor a new number.
for ref_, value_, a_, b_ in (("R101", "470k", vbat, q4g), ("R102", "100k", batp, q16s), ("R103", "1M", vsys, q15g)):
    r_ = part("Device", "R", ref_, R0402, value_)
    a_ += r_[1]
    b_ += r_[2]
# 3.3 V: a buck that passes the cell straight through when it is low (100 % duty).
u14 = part("Regulator_Switching", "TLV62569DBV", "U14", "Package_TO_SOT_SMD:SOT-23-5", "TLV62569DBVR")
bksw, bkfb = Net("BUCK_SW"), Net("BUCK_FB")
vsys += u14[1], u14[4]
gnd += u14[2]
bksw += u14[3]
bkfb += u14[5]
l3 = part("Device", "L", "L3", "Inductor_SMD:L_1008_2520Metric", "2.2uH WIP252012P-2R2ML")
bksw += l3[1]
# Revision 2 (calc-board-reference-check.md section 3; factory-test.md A2): the buck's output is its own net, joined
# to +3V3 by a jumper that is closed in copper. On a first board the bridge can be cut: the 3.3 V is then measured at
# the pad (TP20) before the chip gets it, and a drop of solder closes the jumper again. No part is fitted.
bkout = Net("BUCK_OUT")
bkout += l3[2]
bkout.drive = POWER
two("R", "453k 1%", bkout, bkfb)  # 0.6 V x (1 + 453/100) = 3.32 V
two("R", "100k 1%", bkfb, gnd)
two("C", "4.7uF", vsys, gnd, C0805)
two("C", "22uF", bkout, gnd, C0805)
jp1 = part("Jumper", "SolderJumper_2_Bridged", "JP1", "Jumper:SolderJumper-2_P1.3mm_Bridged2Bar_RoundedPad1.0x1.5mm", "3V3 link")
bkout += jp1[1]
v3 += jp1[2]
v3.drive = POWER
pwr_key = Net("PWR_KEY")
two("R", "100k", vbat, pwr_key)
# The latch [0112]: SYSOFF is pulled up to the cell (off) and Q5 pulls it down while PWR_LATCH is high. PWR_LATCH is charged by
# the chip (D2), by C (Q6: the cell, for a tap too), and by 5 V (Q7: VSYS, only while PGOOD is low), each through a diode.
# The hold node rides through a reset, when the pin floats: 2.2 uF and 100k from about 3.0 V stay above 1.0 V for
# about 240 ms, 190 ms with 20 % less capacitance (arithmetic; the block's input must still be on at 1.0 V and leak
# little). 2.2 uF is what must be left at 3 V: a small ceramic loses much of its value there, so choose the part by that. The
# diode keeps the pin's own pull-down, on after a reset, off the node. So a cut is PWR_HOLD driven low and then the
# same wait. 1k limits the charging current.
hold, hold_a, latch = wire("PWR_HOLD", 3), Net("HOLD_A"), Net("PWR_LATCH")
two("R", "1k", hold, hold_a)
d2 = part("Device", "D_Schottky", "D2", "plisp:D_SOD-323_0.7x0.7", "BAT54WS")
hold_a += d2["A"]
latch += d2["K"]
two("R", "100k", latch, gnd)
two("C", "2.2uF", latch, gnd)
ctap, la, lb, von = Net("C_TAP"), Net("LATCH_C"), Net("LATCH_5V"), Net("V5_ON")
fet("N", "Q5", latch, sysoff, gnd, "SI2302")
two("R", "1M", vbat, sysoff)
fet("P", "Q6", pwr_key, ctap, vbat, "AO3401A")
two("R", "10k", ctap, gnd)  # RUN lets go about 0.2 s after C, before the latch does
two("R", "1k", ctap, la)
schottky("D9", la, latch)
fet("P", "Q7", pgood, von, vsys, "AO3401A")
two("R", "1k", von, lb)
schottky("D10", lb, latch)
# C held for about 10 s (6 to 14: provisional) resets the chip: 1M and 22 uF to a Schmitt gate on the cell, then a diode to RUN. Values are provisional
# (the capacitor loses some at 3 V; the gate's threshold is about 0.6 of the cell). It lets go when C does.
rrc, rny = Net("RST_RC"), Net("RST_N")
two("R", "1M", ctap, rrc)
two("C", "22uF", rrc, gnd, C0805)
schottky("D11", rrc, ctap)
u11 = part("74xGxx", "SN74LVC1G14DBV", "U11", "Package_TO_SOT_SMD:SOT-23-5", "SN74LVC1G14DBVR")
u11[1] += NC  # noqa: F821
rrc += u11[2]
gnd += u11[3]
rny += u11[4]
vbat += u11[5]
# Revision 3: the gate's own 100 nF at its supply pin (TI's rule for each logic part; the layout rubric of 2026-12-02
# found none). Its own reference, as C101.
_c = part("Device", "C", "C102", C0402, "100nF")
vbat += _c[1]
gnd += _c[2]
run = Net("RUN")
schottky("D12", run, rny)
# C's own pin: the diode lets C pull it low and keeps the cell's pull-up out of an unpowered chip. Firmware turns on
# the pin's own pull-up; before that the pin may read as pressed (its state after reset is not checked). The diode's drop against the input-low limit is not checked (stage 4).
d1 = part("Device", "D_Schottky", "D1", "plisp:D_SOD-323_0.7x0.7", "BAT54WS")
wire("KEY_C", 31, d1["A"])
pwr_key += d1["K"]
vsense = wire("VBAT_SENSE", 41)
vsw_, vsg = Net("VSENSE_TOP"), Net("VSENSE_G")  # off with the 3.3 V, so that the cell does not feed the chip's pin
fet("P", "Q9", vsg, vsw_, vbat, "AO3401A")
fet("N", "Q10", v3, vsg, gnd, "BSS138")
two("R", "1M", vbat, vsg)
two("R", "1M", vsw_, vsense)  # provisional values
two("R", "1M", vsense, gnd)
two("C", "100nF", vsense, gnd)

# --- Clock chip [ASK-0103]: on the cell, ahead of the latch and behind the cell's protection, so it runs while the
# power is cut. A voltage is never above the pin's limit: SDA and SCL pull up to 3.3 V only. BM8563 datasheet: input high is
# 0.7 x its supply, so 2.94 V at 4.2 V; 0.55 uA typical, 0.95 uA at most over temperature, with CLKOUT off. CLKOUT is on
# at power-up: firmware turns it off. Its supply is the higher of the cell and 3.3 V, through two diodes: with the cell out
# and USB in, SDA and SCL would else be above the chip's supply (its limit is 0.5 V over). The BM8563 table is
# partly illegible in the copy read: confirm its currents. Every diode here: at most 0.1 uA back at 4.2 V, 25 C.
rtc_vdd = Net("RTC_VDD")
rtc_vdd.drive = POWER
for ref, src in (("D4", vbat), ("D5", v3)):
    d = part("Device", "D_Schottky", ref, "plisp:D_SOD-323_0.7x0.7", "BAS70WS")
    src += d["A"]
    rtc_vdd += d["K"]
u5 = part("Timer_RTC", "PCF8563T", "U5", "Package_SO:MSOP-8_3x3mm_P0.65mm", "BM8563EMA")
rtc_vdd += u5["VDD"]
gnd += u5["VSS"]
two("C", "100nF", rtc_vdd, gnd)
two("C", "1uF", rtc_vdd, gnd)
osci, osco = Net("RTC_OSCI"), Net("RTC_OSCO")
y2 = part("Device", "Crystal", "Y2", "Crystal:Crystal_SMD_3215-2Pin_3.2x1.5mm", "32.768kHz 12.5pF")
osci += u5["OSCI"], y2[1]
osco += u5["OSCO"], y2[2]
two("C", "22pF", osci, gnd)  # provisional: set from CLKOUT on the first board
sda = wire("RTC_SDA", 32, u5["SDA"])
scl = wire("RTC_SCL", 33, u5["SCL"])
two("R", "4.7k", v3, sda)
two("R", "4.7k", v3, scl)
# INT is open drain, pulled up to the cell so that it works while the power is cut. Its diode, as C's, keeps the cell off
# GPIO 34; firmware turns on that pin's pull-up. The alarm is a source of the latch (CADR-0200, WS-HW-11): its link is
# fitted, and the capacitor makes a pulse of it, because INT stays low until it is cleared.
alarm = Net("RTC_INT")
alarm += u5["~{INT}"]
two("R", "1M", rtc_vdd, alarm)  # 4 uA while INT is low: firmware clears it before a power cut
d3 = part("Device", "D_Schottky", "D3", "plisp:D_SOD-323_0.7x0.7", "BAT54WS")
wire("RTC_WAKE", 47, d3["A"])
alarm += d3["K"]
link = Net("ALARM")
two("R", "0R", alarm, link)
two("C", "100nF", link, pwr_key)  # a pulse, as a tap of C

# --- USB host [ASK-0123]: the port gives 5 V to what is plugged in. Read: TI SLLSEN9F (TUSB320), SLVSF14B (TPS61023),
# SLVS841G (TPS2552). Read 2026-12-03 for the I2C address only: the TUSB320LI's own sheet, SLLSEP2D (the stocked part; the parts thread reports that its pins match). Two locks: firmware starts the boost
# (USB_5V_EN, off at reset), and the CC chip alone turns the switch on, only while it is attached as a source. So a
# firmware fault cannot drive 5 V into a charger; a CC chip fault cannot start the boost. HOST_N low with 3.3 V dead turns the switch on, but then the boost has no enable. Switch: about 575 mA (524 to 638 by the sheet's equations), blocks reverse current.
# The CC chip starts as a sink (PORT low), as the two 5.1k did: unpowered it still pulls CC down, so a dead cell charges.
# Firmware sets dual role over I2C0, while nothing is attached, and runs the datasheet's sequence after dead battery.
# While HOST_N is low AND USB_5V_EN is high, the block must cut the port's VBUS, not the cradle's 5 V, from its charger,
# USB_PRESENT and the latch (both: with 3.3 V off HOST_N is low too, and an off calc must charge and start; WS-FW). The cradle's
# 5 V joins after the cut, and the cut lets go a little later than USB_5V_EN (VBUS is still falling),
# or the cell charges itself and the power never goes off. Firmware stops the boost before a power cut, and when the
# cradle's 5 V comes. VDD rises within 25 ms (the block). CC pins stand 6 V, not more: a faulty 20 V charger is not covered.
u6 = part("Interface_USB", "TUSB320", "U6", "Package_DFN_QFN:Texas_X2QFN-12_1.6x1.6mm_P0.4mm", "TUSB320LIRWBR")
cc1 += u6[1]
cc2 += u6[2]
v3 += u6[12]
gnd += u6[10], u6[11], u6[3], u6[5]  # enabled; sink at start; I2C, address 0x47 (ADDR low; SLLSEP2D, pin table and table 5: the LI part. The plain TUSB320 is at 0x60)
two("C", "100nF", v3, gnd)
vdet = Net("VBUS_DET")
vdet += u6[4]
two("R", "887k", vbus, vdet)
u6[7] += sda
u6[8] += scl
u6[6].func = T.PASSIVE  # open drain: ERC warns when it meets a two-way pin
alert = wire("USB_ALERT", 40, u6[6])  # the CC chip's interrupt and the switch's fault, both open drain
two("R", "10k", v3, alert)
host = Net("HOST_N")
host += u6[9]
two("R", "100k", v3, host)
boost = template("TPS61023", "U", [(1, "FB", T.INPUT), (2, "EN", T.INPUT), (3, "VIN", T.PWRIN), (4, "GND", T.PWRIN), (5, "SW", T.PASSIVE),
                                   (6, "VOUT", T.PWROUT)])
u7 = boost(ref="U7", tag="U7", value="TPS61023DRLR", footprint="Package_TO_SOT_SMD:SOT-563")
host5, bfb, bsw = Net("HOST_5V"), Net("BOOST_FB"), Net("BOOST_SW")
vsys += u7[3]
gnd += u7[4]
host5 += u7[6]
bfb += u7[1]
bsw += u7[5]
en5 = wire("USB_5V_EN", 2, u7[2])
fet("P", "Q8", host, hact, en5, "AO3401A")  # HOST_ACT = USB_5V_EN high and HOST_N low
two("R", "100k", hact, gnd)
schottky("D13", hact, hhold)  # and about half a second longer, while VBUS falls
two("R", "470k", hhold, gnd)
two("C", "1uF", hhold, gnd)
two("R", "8.2k", en5, gnd)  # strong enough for RP2350 erratum E9
l2 = part("Device", "L", "L2", "Inductor_SMD:L_1008_2520Metric", "1uH DFE252012F-1R0M=P2")
vsys += l2[1]
bsw += l2[2]
two("R", "732k", host5, bfb)  # 0.595 V x (1 + 732/100) = 4.95 V
two("R", "100k", bfb, gnd)
two("C", "10uF", vsys, gnd, C0805)
two("C", "100uF", host5, gnd, "Capacitor_SMD:C_1206_3216Metric")  # a host port wants 120 uF; off VBUS while the switch is open
two("C", "100nF", host5, gnd)
sw5 = template("TPS2552DRV", "U", [(1, "OUT", T.PASSIVE), (2, "ILIM", T.PASSIVE), (3, "FAULT_N", T.PASSIVE), (4, "EN_N", T.INPUT), (5, "GND", T.PWRIN),
                                   (6, "IN", T.PWRIN), (7, "PAD", T.PASSIVE)])
u8 = sw5(ref="U8", tag="U8", value="TPS2552DRVR", footprint="Package_SON:WSON-6-1EP_2x2mm_P0.65mm_EP1x1.6mm")
host5 += u8[6]
vbus += u8[1]
gnd += u8[5], u8[7]
alert += u8[3]
host += u8[4]
ilim = Net("HOST_ILIM")
ilim += u8[2]
two("R", "45.3k 1%", ilim, gnd)
two("C", "4.7uF 25V", vbus, gnd, C0805)  # a sink may have 10 uF at most on VBUS: the block's part must be small
u9 = part("Power_Protection", "USBLC6-2SC6", "U9", "Package_TO_SOT_SMD:SOT-23-6", "USBLC6-2SC6")
dp += u9[1], u9[6]
dm += u9[3], u9[4]
v3 += u9[5]   # revision 3 (rule U5): the clamp pin on 3.3 V, not on VBUS: D+ and D- clamp nearer their own level, and a
#               faulty charger's 20 V does not reach this 6 V part. While 3.3 V is off, the host holds D+ and D- low.
gnd += u9[2]

# --- The cradle's five contacts [0116]: pads on the back, D+ GND 5V GND D-.
j11 = part("Connector_Generic", "Conn_01x05", "J11", "plisp:CRADLE_PADS_5_P2.54mm", "CRADLE PADS")
cdp += j11[1]
gnd += j11[2], j11[4]
vcr += j11[3]
cdm += j11[5]
# The same five contacts on the bottom end face [0173, ASK-0156]: plated half-holes on the board's edge, for a cubby's
# pins that come up from the slot's floor. J11 stays for the factory rigs.
j12 = part("Connector_Generic", "Conn_01x05", "J12", "plisp:DOCK_EDGE_5_P2.54mm", "DOCK EDGE")
cdp += j12[1]
gnd += j12[2], j12[4]
vcr += j12[3]
cdm += j12[5]
u15 = part("Power_Protection", "USBLC6-2SC6", "U15", "Package_TO_SOT_SMD:SOT-23-6", "USBLC6-2SC6")
cdp += u15[1], u15[6]
cdm += u15[3], u15[4]
vcr += u15[5]
gnd += u15[2]
cdet = wire("CRADLE_DET", 4, u13[2])  # high with the cradle's 5 V: firmware stops giving 5 V
two("R", "100k", vcr, cdet)
two("R", "150k", cdet, gnd)

# --- Display [CADR-0197, CADR-0200, WS-HW-11]: the Sharp LS027B7DH01A memory LCD, on its 10-contact flat cable. Read:
# Sharp's numbers as the board design notes (private for now) sections 3 and 4 give them (spec LCP-1112041); TI SLVS776 (TPS6122x),
# SBVS193 (TPS3839), SCES794 (SN74LVC1G74); Hirose's catalog page for the FH34SRJ. Not read: Sharp's own drawing.
# The panel holds its picture with the calc off, so its supply and its on/off state live on the cell's rail (VBAT),
# ahead of the latch. One bit, PANEL_ON, is that state: a flip-flop (U18) that the undervoltage part (U17, 3.08 V)
# holds cleared below its threshold and at every start of the cell's rail. So the panel is OFF after a cell change, and
# the clock chip's CLKOUT, which starts at 32.768 kHz, never reaches EXTCOMIN (20 Hz at most) before firmware set it to
# 1 Hz. Firmware turns the panel on and off with two pulses, each through a transistor whose gate is pulled down: an
# RP2350 with no power changes nothing and takes no current. ON is the flip-flop's CLOCK (its D is high), not its
# preset: the clear input wins over a clock edge, so a pulse while the cell is under 3.08 V does nothing, and the two
# outputs are never high together (preset and clear both low would give that: DISP high with no 5 V). The panel goes
# on at the END of the SET pulse (the clock's rising edge). PANEL_ON is:
#   - the supply: Q14 joins the cell to the 5 V boost (U16). The boost passes its input to its output when it is
#     off (TI: "Pass-Through Function during Shutdown"), so it is cut at its input, and its EN is that input. Q14's
#     gate moves in about 1 ms (10 k, 0.1 uF): 21 uF behind a hard switch would pull the cell's rail under 3.08 V
#     for an instant, and the undervoltage part would turn the panel off again;
#   - DISP, through 100 k and the 0.1 uF that Sharp asks for: about 10 ms later, when the 5 V is up;
#   - the pull-up of CLKOUT (open drain), taken from DISP: EXTCOMIN toggles only while DISP is high.
# Off, by a pulse or by undervoltage: DISP falls, EXTCOMIN stops, and the 5 V falls after them: the boost runs on
# from its input capacitor for about a second, then its output empties through the panel in some seconds. That is
# Sharp's order, with no firmware. On: DISP rises before firmware cleared the panel's memory, so the
# panel may show its old or random picture until the clear (WS-FW accepts this; it sends the clear at once).
# All the flip-flop's inputs are at a rail or tied: an input between the rails costs up to 500 uA (TI, delta ICC).
# Held current, estimated, not measured: panel 10 uA at 5 V (about 16 uA from the cell), boost 5.5 uA, the 1 M at the
# boost's input about 4 uA, flip-flop under 1 uA (10 at most), undervoltage part 0.15 uA, the two 4.7 M about 1 uA:
# about 27 uA. Firmware: SCLK, SI and SCS low while the panel is off; read PANEL_SENSE_N, because a dip of the cell
# under 3.08 V turns the panel off and it stays off.
# Revision 3 (the maintainer, 2026-11-30: "like if the connector was in the back and there was a routed hole?"): the connector
# is on the board's BACK. The cable leaves the module's lower edge, goes down through a slot in the board and back up
# under it; the module lies flat on the front. Seen from the front, each of the cable's lines is where it was (the bend
# is along x), but a connector on the back is the mirror of one on the front: the panel's terminal t is now the
# connector's contact 11 - t. The cable's contacts (on the module's back face, Sharp's figure 8-1, "Back side up") then
# look at the board: the FH34SRJ takes contacts on both faces (Hirose's catalog page, 2017.5: "Top & Bottom contact").
ffc = template("FH34SRJ-10S", "J", [(n, name, f) for n, name, f in (
    (10, "SCLK", T.INPUT), (9, "SI", T.INPUT), (8, "SCS", T.INPUT), (7, "EXTCOMIN", T.INPUT), (6, "DISP", T.INPUT),
    (5, "VDDA", T.PWRIN), (4, "VDD", T.PWRIN), (3, "EXTMODE", T.INPUT), (2, "VSS", T.PWRIN), (1, "VSSA", T.PWRIN),
    ("MP", "MP", T.PASSIVE))])
j2 = ffc(ref="J2", tag="J2", value="FH34SRJ-10S-0.5SH(50)", footprint="plisp:FH34SRJ-10S-0.5SH")
for name, gpio, pin in (("PANEL_SCLK", 22, 1), ("PANEL_SI", 23, 2), ("PANEL_SCS", 21, 3)):   # SPI0: SCK 22, TX 23; pin: the panel's terminal
    two("R", "100k", wire(name, gpio, j2[11 - pin]), gnd)   # low while the RP2350 has no power (Sharp, Remark 6-2)
gnd += j2[11 - 9], j2[11 - 10], j2["MP"]
p_on, p_onb, p_disp, p5, p_vin = Net("PANEL_ON"), Net("PANEL_ON_N"), Net("PANEL_DISP"), Net("PANEL_5V"), Net("PANEL_VIN")
p_pre, p_clr, p_uv, p_g = Net("PANEL_CLK"), Net("PANEL_CLR_N"), Net("PANEL_UV_N"), Net("PANEL_GATE")
uvp = template("TPS3839", "U", [(1, "GND", T.PWRIN), (2, "RESET", T.OUTPUT), (3, "VDD", T.PWRIN)])
u17 = uvp(ref="U17", tag="U17", value="TPS3839G33DBZR", footprint=SOT23)
vbat += u17[3]
gnd += u17[1]
p_uv += u17[2]
two("R", "100k", p_uv, p_clr)   # the undervoltage part clears; firmware's CLR transistor pulls the same node low
two("R", "4.7M", p_clr, gnd)    # cleared too while the undervoltage part's output is not yet valid (cell under about 0.9 V)
dff = template("SN74LVC1G74", "U", [(1, "CLK", T.INPUT), (2, "D", T.INPUT), (3, "Q_N", T.OUTPUT), (4, "GND", T.PWRIN),
                                    (5, "Q", T.OUTPUT), (6, "CLR_N", T.INPUT), (7, "PRE_N", T.INPUT), (8, "VCC", T.PWRIN)])
u18 = dff(ref="U18", tag="U18", value="SN74LVC1G74DCUR", footprint="Package_SO:VSSOP-8_2.3x2mm_P0.5mm")
vbat += u18[8]
gnd += u18[4]
vbat += u18[2], u18[7]   # D high; preset not used
p_onb += u18[3]
p_on += u18[5]
p_clr += u18[6]
p_pre += u18[1]          # the clock: high at rest
two("R", "1M", vbat, p_pre)
two("C", "100nF", vbat, gnd)
p_set = wire("PANEL_SET", 9)      # a high pulse: on, at its end. Only after CLKOUT is 1 Hz
p_off = wire("PANEL_CLR", 10)     # a high pulse: off. After the panel's memory clear and one frame
two("R", "100k", p_set, gnd)
two("R", "100k", p_off, gnd)
fet("N", "Q11", p_set, p_pre, gnd, "BSS138")
fet("N", "Q12", p_off, p_clr, gnd, "BSS138")
fet("N", "Q13", p_on, wire("PANEL_SENSE_N", 8), gnd, "BSS138")   # low = the panel is on; firmware turns on the pin's pull-up
fet("P", "Q14", p_g, p_vin, vbat, "AO3401A")
two("R", "10k", p_onb, p_g)
two("C", "100nF", vbat, p_g)
p_vin.drive = POWER   # through Q14, which ERC reads as passive
two("R", "1M", p_vin, gnd)   # the boost's EN is its input: it must not float when Q14 is off
two("C", "10uF", p_vin, gnd, C0805)
b5 = template("TPS61222", "U", [(1, "VIN", T.PWRIN), (2, "FB", T.INPUT), (3, "GND", T.PWRIN), (4, "VOUT", T.PWROUT),
                                (5, "L", T.PASSIVE), (6, "EN", T.INPUT)])
u16 = b5(ref="U16", tag="U16", value="TPS61222DCKR", footprint="Package_TO_SOT_SMD:SOT-363_SC-70-6")
p_vin += u16[1], u16[6]
gnd += u16[3]
p5 += u16[4], u16[2]   # the fixed 5 V part: FB to VOUT (TI, pin table)
l4 = part("Device", "L", "L4", "Inductor_SMD:L_0805_2012Metric", "4.7uH LQM21PN4R7MGRD")
p_vin += l4[1]
Net("PANEL_LX").connect(l4[2], u16[5])
two("C", "10uF", p5, gnd, C0805)
p5 += j2[11 - 6], j2[11 - 7], j2[11 - 8]   # VDDA, VDD, and EXTMODE high: VCOM from the EXTCOMIN pin
two("C", "100nF", p5, gnd)  # VDDA to VSS (Sharp, Figure 9-1)
two("C", "1uF", p5, gnd)    # VDD to VSS
two("R", "100k", p_on, p_disp)
p_disp += j2[11 - 5]
two("C", "100nF", p_disp, gnd)   # DISP to VSS (Sharp, Figure 9-1)
extcom = Net("PANEL_EXTCOMIN")
extcom += j2[11 - 4], u5["CLKO"]   # the clock chip's 1 Hz, with the RP2350 off too (CADR-0200)
two("R", "4.7M", p_disp, extcom)   # CLKOUT is open drain. A slow edge (about 0.2 ms): no edge limit of EXTCOMIN was read

# --- Keys: the MCU scans the matrix, 5 x 6, no diodes (as the perfboard unit), but for C [0112] ---------
KEYMAP = [["SHIFT", "AC", "DEL", "MR", "M+", "SQRT"], ["7", "8", "9", "(", ")"],
          ["4", "5", "6", "MUL", "DIV"], ["1", "2", "3", "+", "-"], ["0", ".", "SPC", "ANS", "="]]
# Revision 2: each line is on the pin that looks at its keys (route2/pins_rev2.py), so the numbers are not in a row.
rows = [wire(f"ROW{r}", g) for r, g in enumerate((20, 25, 19, 24, 26))]
cols = [wire(f"COL{c}", g) for c, g in enumerate((30, 18, 27, 17, 16, 15))]


# Static protection for a board that is held in the hand with no shell (item 4 of ASK-0160; the maintainer, 2026-11-30: "Sign,
# then start item 4 after", and, on the open question whether the key's brass button touches a contact: "can you just do
# it optimistically?"). A finger on a key, a wheel or a Qwiic pin must not reach a processor pin directly:
#   each key line and each wheel line has 1 k between the part and the processor (the line's name stays at the
#   processor, so the pin map does not change; the part's side has the name with _K);
#   each key line, and the power key's line, has a place for a 3.3 V ESD diode to ground on the part's side. It is NOT
#   FITTED by default: fit it (one BOM line) if a meter shows the brass button on a contact, or an ESD test asks for it;
#   each Qwiic port has a four-line ESD array, fitted: its pins are open to fingers and cables.
# Own references (R110 on, D20 on, U20, U21), not the counters': the board is routed.
def guarded(line, n, diode=True):
    """The part's side of a processor line: through 1 k, with a diode's place to ground."""
    k = Net(line.name + "_K")
    r = part("Device", "R", f"R{110 + n}", R0402, "1k")
    line += r[1]
    k += r[2]
    if diode:
        esd_place(k, n)
    return k


def esd_place(net, n, value="ESD H3V3LD5B, NOT FITTED"):
    d = part("Device", "D_TVS", f"D{20 + n}", "Diode_SMD:D_SOD-523", value)
    net.connect(d[1])
    gnd.connect(d[2])


rows_k = [guarded(line, i) for i, line in enumerate(rows)]
cols_k = [guarded(line, 5 + i) for i, line in enumerate(cols)]
# The C key's line goes to the power latch, not to a processor pin: a diode's place only. Its value names no 3.3 V
# part: PWR_KEY rises to the cell's 4.2 V, and a 3.3 V diode there can hold the board on (rubric check of 2026-12-02).
# If a diode is ever fitted there, it is a part with a stand-off of 5 V or more.
esd_place(pwr_key, 11, "ESD 5V OR MORE, NOT FITTED")
n = 0
for r, legends in enumerate(KEYMAP):
    for c, legend in enumerate(legends):
        n += 1
        sw = part("Switch", "SW_Push", f"SW{n}",
                  "Button_Switch_SMD:SW_Push_1P1T_XKB_TS-1187A", f"{legend} (r{r} c{c})")
        if legend == "AC":  # the C key: its place in the matrix stays empty
            pwr_key += sw[1]
            gnd += sw[2]
            continue
        rows_k[r] += sw[1]
        cols_k[c] += sw[2]

# --- Wheels. ENC1 = right (pins unchanged); ENC2 = left [0106]. -------------
# The raw turn of the two is opposite; firmware corrects it, so the wiring is the same.
for ref, side, base in (("ENC1", "R", 5), ("ENC2", "L", 44)):
    e = part("Device", "RotaryEncoder_Switch", ref, "plisp:SIQ-02FVS3",   # the footprint's S2 pads are the frame's lands
             f"SIQ-02FVS3 {side}")
    # 1 k in each line (the wheel's metal frame is on ground already: no diode's place)
    for k_, (pin_, name_) in enumerate((("A", "A"), ("B", "B"), ("S1", "SW"))):
        guarded(wire(f"ENC{side}_{name_}", base + k_), 12 + (0 if side == "R" else 3) + k_, diode=False).connect(e[pin_])
    gnd += e["C"], e["S2"]

# --- Sound [parts CS-10 to CS-12]: MAX98357A, speaker; no slider (the maintainer, 2026-11-25) --------------
u4 = part("Audio", "MAX98357A", "U4",
          "Package_DFN_QFN:TQFN-16-1EP_3x3mm_P0.5mm_EP1.23x1.23mm", "MAX98357A")
wire("I2S_BCLK", 13, u4[16])
wire("I2S_LRCLK", 14, u4[14])
wire("I2S_DIN", 12, u4[1])
sd = wire("AMP_SD", 11, u4[4])
two("R", "100k", sd, gnd)  # off until the firmware drives it
vsys += u4[7], u4[8]
u4[17].func = T.PASSIVE  # the exposed pad; KiCad's symbol gives it no type
gnd += u4[3], u4[11], u4[15], u4[17]
u4[2] += NC  # noqa: F821  gain pin open = 9 dB, as the perfboard breakout
for p in (5, 6, 12, 13):
    u4[p] += NC  # noqa: F821
two("C", "10uF", vsys, gnd, C0805)
two("C", "100nF", vsys, gnd)
j3 = part("Connector_Generic", "Conn_01x02", "J3",
          "Connector_JST:JST_SH_SM02B-SRSS-TB_1x02-1MP_P1.00mm_Horizontal", "speaker")
spk_p, spk_n = Net("SPK_P"), Net("SPK_N")
spk_p.connect(u4[9], j3[1])
spk_n.connect(u4[10], j3[2])

# --- Pins for owners [ASK-0105]: a row for wires, an SAO badge port, two Qwiic ports. 3.3 V only, from the switched rail
# through a resettable fuse: no cell voltage and no 5 V. 100R in each signal but I2C. I2C1 is apart from the
# clock's bus, so a bad wire cannot hang it. WS-FW: these pins stay inputs in exam mode.
v3io = Net("V3_IO")
two("R", "FUSE 200mA JK-SMD0805-020-30V", v3, v3io, "Fuse:Fuse_0805_2012Metric")
io = {name: Net(name) for name in ("IO_TX", "IO_RX", "IO_35", "IO_42", "IO_43", "IO_36", "IO_37")}
for name, gpio in (("IO_35", 35), ("IO_42", 42), ("IO_43", 43), ("IO_36", 36), ("IO_37", 37)):
    two("R", "100", wire(f"GPIO{gpio}", gpio), io[name])
sda1, scl1 = wire("IO_SDA", 38), wire("IO_SCL", 39)
two("R", "4.7k", v3io, sda1)  # the factory fits both Qwiic connectors, so the pull-ups too (the maintainer, 2026-11-25)
two("R", "4.7k", v3io, scl1)
# Revision 3: the row stands at the board's left edge, beside the screen (the maintainer, 2026-11-30: "edge is actually better
# ergonomically for a hacker"): with the screen flat on the board, a row under its edge cannot be soldered. Between the
# left wheel and the first key there is room for seven pins at 2.54 mm, so the second ground pin is gone.
row = part("Connector_Generic", "Conn_01x07", "J6", "Connector_PinHeader_2.54mm:PinHeader_1x07_P2.54mm_Vertical", "IO ROW, NOT FITTED")
gnd += row[1]
v3io += row[2]
for n, name in enumerate(("IO_TX", "IO_RX", "IO_35", "IO_42", "IO_43"), 3):
    io[name] += row[n]
# SAO: 3.3 V, GND, SDA, SCL, two GPIO. The order is SAO v1.69bis.
sao = part("Connector_Generic", "Conn_02x03_Odd_Even", "J7", "Connector_PinHeader_2.54mm:PinHeader_2x03_P2.54mm_Vertical", "SAO, NOT FITTED")
v3io += sao[1]
gnd += sao[2]
sda1 += sao[3]
scl1 += sao[4]
io["IO_36"] += sao[5]
io["IO_37"] += sao[6]
# Revision 3 (the maintainer, 2026-11-30: static protection "on exposed user-touchable interfaces (like the thumbwheels,
# Qwiic/SAO headers, and dock pads)" before the run of bare boards): the IO row's and the SAO port's bare pads are open
# to fingers too. A 3.3 V ESD diode to ground at each signal pad, FITTED (H3V3LD5B: bi-directional, 12.5 pF typical,
# 0.2 uA at 3.3 V at most; sheet rev 2.0). The pads' 3.3 V pin is on V3_IO, which the Qwiic arrays' supply pin clamps.
# The dock's contacts (J11, J12) have U15 on both data lines and its clamp pin on their 5 V. The wheels have a
# grounded metal frame and 1 k in each line.
for _n, _net in enumerate((io["IO_TX"], io["IO_RX"], io["IO_35"], io["IO_42"], io["IO_43"], io["IO_36"], io["IO_37"], sda1, scl1)):
    _d = part("Device", "D_TVS", f"D{33 + _n}", "Diode_SMD:D_SOD-523", "ESD H3V3LD5B")
    _net += _d[1]
    gnd += _d[2]
# Revision 3: a place for a ferrite in the Qwiic ports' 3.3 V (the research lane's rule E4,
# docs/design/certification-checklist.md): 0 ohm now; a ferrite bead of the same size if a lab's scan asks for it.
v3q = Net("V3_QWIIC")
_r = part("Device", "R", "R131", R0402, "0R")
v3io += _r[1]
v3q += _r[2]
for ref, esd in (("J8", "U20"), ("J9", "U21")):  # Qwiic: GND, 3.3 V, SDA, SCL
    q = part("Connector_Generic_MountingPin", "Conn_01x04_MountingPin", ref, "Connector_JST:JST_SH_SM04B-SRSS-TB_1x04-1MP_P1.00mm_Horizontal", "SM04B-SRSS-TB")
    gnd += q[1], q["MP"]
    v3q += q[2]
    sda1 += q[3]
    scl1 += q[4]
    # The port's ESD array (item 4, above). Tech Public SRV05-4 sheet, "Circuit and pin schematic": pins 1, 3, 4, 6 are
    # the four lines, 2 is ground, 5 is the supply's clamp. Two lines are used; the other two stay open.
    a = part("Power_Protection", "SRV05-4", esd, "Package_TO_SOT_SMD:SOT-23-6", "SRV05-4")
    sda1 += a[1]
    gnd += a[2]
    scl1 += a[3]
    a[4] += NC  # noqa: F821
    v3q += a[5]
    a[6] += NC  # noqa: F821

# --- The keyring hole: plated, with a ring on both faces so that a metal ring does not wear it (the maintainer, 2026-11-25: "Yes
# the ring for real both sides"). On GND, so that a spark from a key goes there. No part is fitted.
gnd += part("Mechanical", "MountingHole_Pad", "H1", "plisp:KEYRING_3.6mm_PTH_D5.1", "KEYRING")[1]
# Three marks for a camera on the back, the parts' side (docs/design/factory-test.md section 3): 1 mm of bare copper in a
# 2 mm opening of the mask, far apart and not in a line. No pin, no part.
for n_ in (1, 2, 3):
    part("Mechanical", "Fiducial", f"FID{n_}", "Fiducial:Fiducial_1mm_Mask2mm", "FIDUCIAL")

# --- Factory test pads (the maintainer, 2026-11-24): eleven, in place of a debug header.
tx = wire("UART_TX", 28)
rx = wire("UART_RX", 29)
two("R", "100", tx, io["IO_TX"])
two("R", "100", rx, io["IO_RX"])
two("R", "10k", v3, rx)  # RX idles high with nothing on the pad (WS-FW)
swclk, swdio = Net("SWCLK"), Net("SWDIO")
swclk += u1[33]
swdio += u1[34]
run += u1[35]
for n_, (net, value) in enumerate(((vbus, "VBUS"), (gnd, "GND"), (vbat, "VBAT"), (v3, "3V3"), (v11, "1V1"), (run, "RUN"), (bsel, "BOOTSEL"),
                                   (swclk, "SWCLK"), (swdio, "SWDIO"), (tx, "TX"), (rx, "RX")), 1):
    net += part("Connector", "TestPoint", f"TP{n_}", "TestPoint:TestPoint_Pad_D1.5mm", value)[1]
# The factory fixture's pads (docs/design/factory-test.md section 3, A1 to A9): copper only, on the back.
for n_, (net, value) in enumerate(((vsys, "VSYS"), (host5, "HOST 5V"), (p5, "PANEL 5V"), (spk_p, "SPK+"), (spk_n, "SPK-"),
                                   (extcom, "CLKOUT"), (host, "HOST_N"), (pwr_key, "PWR_KEY"), (bkout, "BUCK OUT")), 12):
    net += part("Connector", "TestPoint", f"TP{n_}", "TestPoint:TestPoint_Pad_D1.5mm", value)[1]

for g in range(48):
    if g not in used:
        u1[GP[g]] += NC  # noqa: F821

# --- The BOM: which real part each line is (the maintainer, 2026-11-27: "Your BOM must be perfect ... the LCSC Part Number (for
# JLCPCB) or the MPN for every line"). bom_check.py reads these fields from the netlist and is red for a line without them.
# (value, start of the footprint's name) -> (Source, LCSC, MPN). Source: jlc = JLCPCB fits it; board = copper only, no part.
# Numbers and stock: the jlcparts database of 2026-11-19 (docs/workstreams/WS-HW/README.md) and
# docs/workstreams/WS-HW/parts/crowd-supply-calc.md. "basic" parts cost no loading fee (docs/design/bom-and-sourcing.md).
# A line that is NOT here is not decided: see OPEN_LINES. Do not give it a number to make the check green.
R_, C_, C8_ = "R_0402", "C_0402", "C_0805"
BOM = {
    # resistors, 0402, 1 %: Uni-Royal basic parts where JLCPCB has the value as basic
    ("100k", R_): ("jlc", "C25741", "0402WGF1003TCE"), ("100k 1%", R_): ("jlc", "C25741", "0402WGF1003TCE"),
    ("100", R_): ("jlc", "C25076", "0402WGF1000TCE"), ("1M", R_): ("jlc", "C26083", "0402WGF1004TCE"),
    ("1k", R_): ("jlc", "C11702", "0402WGF1001TCE"), ("10k", R_): ("jlc", "C25744", "0402WGF1002TCE"),
    ("10k 1%", R_): ("jlc", "C25744", "0402WGF1002TCE"), ("4.7k", R_): ("jlc", "C25900", "0402WGF4701TCE"),
    ("33", R_): ("jlc", "C25105", "0402WGF330JTCE"), ("47k", R_): ("jlc", "C25792", "0402WGF4702TCE"),
    # not basic at JLCPCB (an extended part each; bom_check.py prints which are)
    ("150k", R_): ("jlc", "C25755", "0402WGF1503TCE"), ("470k", R_): ("jlc", "C25790", "0402WGF4703TCE"),
    ("8.2k", R_): ("jlc", "C25924", "0402WGF8201TCE"),
    ("27", R_): ("jlc", "C138021", "RC0402FR-0727RL"), ("453k 1%", R_): ("jlc", "C27009", "0402WGF4533TCE"),
    ("3.09k 1%", R_): ("jlc", "C11460", "0402WGF3091TCE"), ("45.3k 1%", R_): ("jlc", "C137977", "RC0402FR-0745K3L"),
    ("887k", R_): ("jlc", "C409935", "ERJ2RKF8873X"), ("732k", R_): ("jlc", "C409928", "ERJ2RKF7323X"),
    ("3.57k 1%", R_): ("jlc", "C2076810", "ERJ2RKF3571X"),
    # capacitors: basic parts
    ("100nF", C_): ("jlc", "C1525", "CL05B104KO5NNNC"),      # 16 V X7R
    ("4.7uF", C_): ("jlc", "C23733", "CL05A475MP5NRNC"),     # 10 V X5R
    ("1uF", C_): ("jlc", "C52923", "CL05A105KA5NQNC"),       # 25 V X5R
    ("2.2uF", C_): ("jlc", "C12530", "CL05A225MQ5NSNC"),     # 6.3 V X5R
    ("15pF", C_): ("jlc", "C1548", "0402CG150J500NT"), ("22pF", C_): ("jlc", "C1555", "0402CG220J500NT"),   # 50 V C0G
    ("10uF", C8_): ("jlc", "C15850", "CL21A106KAYNNNE"),     # 25 V X5R
    ("22uF", C8_): ("jlc", "C45783", "CL21A226MAQNNNE"),     # 25 V X5R
    ("4.7uF", C8_): ("jlc", "C1779", "CL21A475KAQNNNE"), ("4.7uF 25V", C8_): ("jlc", "C1779", "CL21A475KAQNNNE"),   # 25 V X5R
    # a fourth item is a Note: bom_check.py prints it at every run, so that a weak choice is never a silent green
    ("100uF", "C_1206"): ("jlc", "C15008", "CL31A107MQHNNNE", "a 6.3 V X5R part on the port's 5 V: 79 % of its rating, and much less than 100 uF there. Choose a 10 V part or a polymer part before an order"),
    # semiconductors and chips (parts list CS-01 to CS-17)
    ("RP2350B", "QFN-80"): ("jlc", "C42415655", "RP2350B"),
    ("AO3401A", "SOT-23"): ("jlc", "C15127", "AO3401A"), ("SI2302", "SOT-23"): ("jlc", "C2891732", "SI2302"),
    ("BSS138", "SOT-23"): ("jlc", "C78284", "BSS138"),
    ("BAT54WS", "D_SOD-323"): ("jlc", "C7502694", "BAT54WS"), ("B5819W", "D_SOD-123"): ("jlc", "C2943878", "B5819W"),
    ("USBLC6-2SC6", "SOT-23-6"): ("jlc", "C2827654", "USBLC6-2SC6"),
    # the Qwiic ports' ESD arrays: 362536 in stock on 2026-11-19
    ("SRV05-4", "SOT-23-6"): ("jlc", "C558418", "SRV05-4"),
    ("ESD H3V3LD5B", "D_SOD-523"): ("jlc", "C20615817", "H3V3LD5B"),   # the IO row's and the SAO port's diodes: 4121647 in stock on 2026-11-19
    ("FSUSB42MUX", "MSOP-10"): ("jlc", "C11355", "FSUSB42MUX"),
    ("SN74LVC1G14DBVR", "SOT-23-5"): ("jlc", "C7835", "SN74LVC1G14DBVR"), ("TLV62569DBVR", "SOT-23-5"): ("jlc", "C141836", "TLV62569DBVR"),
    ("TPS2552DRVR", "WSON-6"): ("jlc", "C473916", "TPS2552DRVR"), ("TPS61023DRLR", "SOT-563"): ("jlc", "C919459", "TPS61023DRLR"),
    ("TUSB320LIRWBR", "Texas_X2QFN-12"): ("jlc", "C2836598", "TUSB320LIRWBR"), ("BQ24075RGTR", "VQFN-16"): ("jlc", "C15464", "BQ24075RGTR"),
    ("BM8563EMA", "MSOP-8"): ("jlc", "C269878", "BM8563EMA"), ("MAX98357A", "TQFN-16"): ("jlc", "C910544", "MAX98357AETE+T"),
    ("32.768kHz 12.5pF", "Crystal_SMD_3215"): ("jlc", "C32346", "Q13FC13500004"),
    ("12MHz ABM8-272-T3", "Crystal_SMD_3225"): ("jlc", "C20625731", "ABM8-272-T3"),
    ("3.3uH AOTA-B201610S3R3-101-T", "L_AOTA"): ("jlc", "C42411119", "AOTA-B201610S3R3-101-T"),   # 119 in stock on 2026-11-19
    # chosen 2026-11-27 from the catalog (the maintainer: "Why do I need to provide input?": the picks are ours to make)
    ("W25Q128JVSIQ", "SOIC-8_5.3x5.3"): ("jlc", "C97521", "W25Q128JVSIQ"),          # 16 MB flash; basic
    ("BAS70WS", "D_SOD-323"): ("jlc", "C7502716", "BAS70WS"),                       # at the clock chip: 100 nA back at most
    ("1uH DFE252012F-1R0M=P2", "L_1008"): ("jlc", "C435392", "DFE252012F-1R0M=P2"),  # the boost's coil: 3.3 A, saturation 4.7 A
    ("2.2uH WIP252012P-2R2ML", "L_1008"): ("jlc", "C964122", "WIP252012P-2R2ML"),    # the buck's coil: 2.06 A, saturation 2.73 A
    ("FUSE 200mA JK-SMD0805-020-30V", "Fuse_0805"): ("jlc", "C516070", "JK-SMD0805-020-30V", "the catalog gives 0.5 to 4.5 ohm: at 200 mA the owners' 3.3 V may drop by up to 0.9 V. Read the maker's sheet before an order"),   # holds 200 mA
    # The port: the part the footprint is drawn for. 47 in stock on 2026-11-19: enough for the first boards only. Its
    # drawing asks for a 0.8 mm board; ours is 1.2 mm. Revision 2 changes to HCTL HC-TYPE-C-16P-CB0.8 (C2894900), which
    # needs its own footprint and a port opening 0.2 mm lower in the case.
    ("HC-TYPE-C-16P-CB0.8", "USB_C_16P_MidMount"): ("jlc", "C2894900", "HC-TYPE-C-16P-CB0.8", "1285 in stock on 2026-11-30 (LCSC's page)"),
    ("0R 0805", "R_0805"): ("jlc", "C17477", "0805W8F0000T5E"),   # the ferrite's place on the port's 5 V; basic
    ("SMF24A", "D_SMF_SOD-123FL"): ("jlc", "C169430", "SMF24A"),       # 106522 in stock in the catalog of 2026-11-19
    # the Sharp panel's circuit (CADR-0197, CADR-0200), from the catalog of 2026-11-19
    ("TPS61222DCKR", "SOT-363"): ("jlc", "C116461", "TPS61222DCKR"), ("TPS3839G33DBZR", "SOT-23"): ("jlc", "C485802", "TPS3839G33DBZR"),
    ("SN74LVC1G74DCUR", "VSSOP-8"): ("jlc", "C70285", "SN74LVC1G74DCUR"),
    ("4.7uH LQM21PN4R7MGRD", "L_0805"): ("jlc", "C86090", "LQM21PN4R7MGRD"),   # 800 mA, 0.29 ohm; the boost's switch limit is 0.4 A at most
    ("FH34SRJ-10S-0.5SH(50)", "FH34SRJ-10S"): ("jlc", "C324723", "FH34SRJ-10S-0.5SH(50)"),
    ("4.7M", R_): ("jlc", "C474132", "0402WGF4704TCE"), ("0R", R_): ("jlc", "C17168", "0402WGF0000TCE"),
    # the charger's thermistor (10k, B 3380 K at 25/50 and 3434 K at 25/85): 303083 in stock on 2026-11-19
    ("10k NTC NCP15XH103F03RC", R_): ("jlc", "C77131", "NCP15XH103F03RC"),
    # switches and connectors
    ("", "SW_Push_1P1T_XKB_TS-1187A"): ("jlc", "C318884", "TS-1187A-B-A-B"),   # every key; basic. The force grade is DG-2's to confirm
    ("BOOTSEL", "SW_SPST_B3U-1000P"): ("jlc", "C231329", "B3U-1000P"),
    ("SM04B-SRSS-TB", "JST_SH_SM04B"): ("jlc", "C160404", "SM04B-SRSS-TB(LF)(SN)"),
    ("speaker", "JST_SH_SM02B"): ("jlc", "C160402", "SM02B-SRSS-TB(LF)(SN)"),
    ("SM02B-GHS-TB cell", "JST_GH_SM02B"): ("jlc", "C189893", "SM02B-GHS-TB(LF)(SN)"),
    # The PSRAM: JLCPCB's assembly catalog does not list it (2026-11-19). LCSC lists it as C5333729 but had none on
    # 2026-11-29 ("Not available now"); Mouser had 106372 (bom_catalog.py LCSC_PAGES). "consign": we buy it and send it
    # to the assembler, or pre-order it into the JLCPCB parts library when LCSC has it again.
    ("APS6404L-3SQR-SN", "SOIC-8_3.9x4.9"): ("consign", "C5333729", "APS6404L-3SQR-SN", "not in JLCPCB's assembly catalog, and LCSC had none on 2026-11-29: buy it at Mouser (878-APS6404L-3SQR-SN; 106372 in stock that day) and consign it"),
    # The wheels: the reflow type, fitted by the assembler as any other part (the footprint is from Mitsumi's sheet).
    ("SIQ-02FVS3 L", "SIQ-02FVS3"): ("jlc", "C2925423", "SIQ-02FVS3"), ("SIQ-02FVS3 R", "SIQ-02FVS3"): ("jlc", "C2925423", "SIQ-02FVS3"),
    # copper only: no part is bought or fitted
    ("FIDUCIAL", "Fiducial"): ("board", "", ""),
    ("", "TestPoint_Pad"): ("board", "", ""), ("3V3 link", "SolderJumper"): ("board", "", ""), ("CELL SWITCH BYPASS", "SolderJumper"): ("board", "", ""), ("KEYRING", "KEYRING"): ("board", "", ""), ("CRADLE PADS", "CRADLE_PADS"): ("board", "", ""), ("DOCK EDGE", "DOCK_EDGE"): ("board", "", ""),
}
DNP = {"0R DNP", "IO ROW, NOT FITTED", "SAO, NOT FITTED", "ESD H3V3LD5B, NOT FITTED", "ESD 5V OR MORE, NOT FITTED"}   # a footprint with no part on it
# Not decided, so bom_check.py stays red for them (the reason; what is known):
OPEN_LINES = {}
import builtins as _b  # noqa: E402

for _p in _b.default_circuit.parts:
    _fp = _p.footprint.split(":")[-1]
    if _p.value in DNP:
        _p.fields["DNP"] = "yes"
        continue
    _hit = [v for (val, fp), v in BOM.items() if _fp.startswith(fp) and val in ("", _p.value)]
    if len(_hit) > 1:
        _hit = [v for (val, fp), v in BOM.items() if _fp.startswith(fp) and val == _p.value]
    if len(_hit) == 1:
        _p.fields["Source"], _p.fields["LCSC"], _p.fields["MPN"] = _hit[0][:3]
        if len(_hit[0]) > 3:
            _p.fields["Note"] = _hit[0][3]
    elif _p.value in OPEN_LINES:
        _p.fields["Source"], _p.fields["Note"] = "open", OPEN_LINES[_p.value]
    else:
        raise SystemExit(f"BOM: {_p.ref} ({_p.value}, {_fp}) is in no list: {len(_hit)} lines of BOM fit it")
