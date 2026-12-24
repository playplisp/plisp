// status: draft
// calc.scad - the case for the calc board (U-CALC-CS, hw/calc-board): two wheels, USB-C on top, a
// speaker mount and real key tops. Stage 2 of hw/STATUS.md. NOT for printing before the maintainer's yes.
//
// part = "top" | "bottom" (printable positions), "keys" (the 26 key tops), "assembly",
// "assembly_back" (no bottom shell), "exploded". Frame: board lower-left corner = (0, 0), seen
// from the FRONT, Y up, mm. Z from the outside of the back. The face is the simulator's
// (calc-sim/src/app.rs draw_face, theme "midnight"; the maintainer, 2026-11-24), at 85 mm for its 504 pt
// body: corner, bottom arc, bezel, key grid, colours. The differences are in calc.md. ASSUMED = not from a part or a datasheet; measure.

part = "assembly";
keep = undef;   // leads.py: which keep-out (lead_keepout_names)
// One board and its wheels, one shell (shell.scad) in two variants (CADR-0158, CADR-0161). unit = "CS": the Crowd Supply calc
// (U-CALC-CS), which works bare (part = "bare"); a backer may print the shell and the keys. unit = "SH": the shelled calc
// (U-CALC-SH), moulded. Only post_type differs (shells.py checks).
unit = "SH";
assert(unit == "SH" || unit == "CS", "unit is SH or CS");
cs = unit == "CS";
$fn = 40;
eps = 0.01;

// Board (placeholder outline, place.py) and shells
// Revision 2: the board and the shells are `grow` taller than revision 1, at the top. It was 17.75 for the 2.8 inch TFT
// (CADR-0193); with the Sharp memory LCD (CADR-0197) it is 4.1 (the maintainer, 2026-11-27: "With the sharp can we shrink
// the height back down for the PCB and case?"). Below the screen nothing moves: the keys, the cell, the speaker, the posts. What is at the
// top goes up by `grow` (the USB-C port, the keyring hole, the top screw, the SAO port); the wheels stay level with the
// middle of the screen (the maintainer, 2026-11-24).
grow = 4.1;   // the Sharp module is 42.82 high (revision 1's panel: 36) and starts 2.71 lower, just above the keys; 0.23 of board above it. It is 62.8 wide: it goes between the two top screw posts
board_w = 80; board_h = 105.2 + grow; board_t = 1.2; board_r = 4;
clr = 0.5; wall = 2.0;
U = 85 / 504;                       // mm per simulator point
// screw: "M3" (the maintainer, 2026-12-06, CADR-0292: "far more popular"), or "M2", the case until then (M2 x 10, head_d below).
screw = "M3"; m3 = screw == "M3";
// M3 heads, two cases (the maintainer, 2026-12-06: "support both", CADR-0296): "flat", a countersunk M3 x 12 (90 degrees, 6.0 across at
// most), its top sink under the back's face; "cap", his hex-socket head (5.29 across, 3.89 high, measured), M3 x 8, in a recess.
// head_h is where the screw's length starts: the head's top (flat) or its underside (cap, M2). Each tip ends at 12.3, past the nut.
head = "flat"; sink = 0.3;
assert(head == "flat" || head == "cap", "head");
flat = m3 && head == "flat";
screw_l = !m3 ? 10 : flat ? 12 : 8;
// M3 (his card, 2026-12-06: "M3 everywhere, taller case"): an M3 nut's post is 1.5 wider, so the lower posts go drop lower, and the
// board and the shells grow drop at the bottom with them. Everything that the bottom edge carries (J11, J12, the dock, the cradle) moves down drop.
drop = m3 ? 0.75 : 0;
body_h_flat = 676 * U + grow + drop; arc = 14 * U; corner_r = 36 * U; back_r = 3; front_r = 1;   // outer edge fillets (the maintainer, 2026-11-24)
floor_t = 1.6; back_cavity = 5.6; plate = 1.4;
ledge_w = 1.5;
assert(screw == "M2" || screw == "M3", "screw");
posts = [[18, -2.6 - drop], [62, -2.6 - drop]]; post_hole = m3 ? 3.2 : 2.4; head_d = !m3 ? 4.3 : flat ? 6.0 : 5.7; head_h = !m3 ? 1.6 : flat ? sink : 4.3;   // M2 pan head: 3.7 to 4.0 across, 1.46 to 1.72 high (a shop's page, 2026-11-25)

// Keys: the simulator's grid (6 + 4 x 5 wide flat keys), on 2.5 mm tactile switches
// (XKB TS-1187A-C-E-B, 5.1 x 5.1 x 2.5; body height and travel ASSUMED)
legends = [["SHIFT", "C", "DEL", "MR", "M+", "√"], ["7", "8", "9", "(", ")"],
           ["4", "5", "6", "×", "÷"], ["1", "2", "3", "+", "−"], ["0", ".", "SPC", "ANS", "="]];
// The SHIFT meanings (web/public/keymap.json).
shifts = [["", "AC", "UNDO", "MC", "M−", "x²"], ["", "", "", "", ""],
          ["", "", "", "pow", "%"], ["", "", "", "", "(−)"], ["MUTE", "E", "", "REPLAY", "VIEW"]];
rows = [6, 5, 5, 5, 5];
// The key switch: XKB TS-1187A-B-A-B (the brass button, BOM), 1.50 mm tall, its cover 0.90 mm above the board (XKB's drawing,
// the board lane 2026-11-28; the 2.5 mm variant comes only in 260 gf, so not that one).
sw_body = 0.9; sw_total = 1.5; travel = 0.25;
keys_x0 = 0.6; keys_x1 = 79.4; key_gap_xy = 1.8;
row0_y = 61.1; row0_h = 9.1; row1_y = 48.6; row_pitch = 14.0; key_h = 12.2;
cap_r = 8 * U; cap_gap = 0.2;
// A printed case and keypad (FDM) need more room than the mould: a printed key comes out a little fat and a printed hole a little
// thin (the maintainer's first print, 2026-11-30: the keys would not all go in at once). fdm_fit is the extra room a side, on the key holes
// and on the keypad's rings round the middle posts, with a lead-in under each key hole; 0 (the default) is the mould's shape.
// The Library's printable front passes 0.05 (2026-12-01: ribs of three lines; the printed caps are smaller instead), its keypad 0.05
// with its rings at fdm_ring; fit-coupon.scad prints 0, 0.1, 0.2 and 0.3 side by side.
fdm_fit = 0; fdm_lead = 0.2;   // the lead-in was 0.6 until the maintainer's third print (2026-12-01): it ate the ribs between the holes from below; the printed caps carry their own 0.6 lead-in
// fdm_edges (the Library's printed back and front; the maintainer, 2026-12-02): a reveal round the seam where the halves meet, a groove
// at 45 degrees (fdm_reveal deep on the front, fdm_reveal_back on the back, whose rim is thinner), so halves that do not line up
// perfectly read as a shadow line, and each half's bed edge a 45 degree
// chamfer up to where its round edge turns past 45 degrees, so the first layers' squash (elephant's foot) does not show and the
// round no longer hangs out over the bed. false (the default) is the mould's shape: the flat back and its rounds are unchanged.
fdm_edges = false; fdm_reveal = 0.4; fdm_reveal_back = 0.25;
flange = 0.55; flange_t = 0.8; socket_d = 3.7; socket_h = 0.15;   // socket: 0.15 deep on the 0.6 mm of plunger above the cover, so a pressed key clears the cover
cap_above = 1.5; legend_h = 0.6;
// theme "midnight"
C_WHEEL = "#1B1B1E";   // the part's own black dial
C_DEVICE = "#3B2161"; C_BEZEL = "#121214"; C_GOLD = "#F2C14E"; C_TEXT = "#F2F1F7"; C_EQ_INK = "#16131F";
C_NUM = "#2A2C36"; C_OP = "#353247"; C_PAREN = "#3A3352"; C_FN = "#24262F"; C_CLEAR = "#3D2A30"; C_SHIFT = "#3A3220"; C_EQ = "#A78BFA";
key_col = [[C_SHIFT, C_CLEAR, C_CLEAR, C_FN, C_FN, C_FN], [C_NUM, C_NUM, C_NUM, C_PAREN, C_PAREN],
           [C_NUM, C_NUM, C_NUM, C_OP, C_OP], [C_NUM, C_NUM, C_NUM, C_OP, C_OP], [C_NUM, C_NUM, C_FN, C_FN, C_EQ]];

// Panel: its outline, window and the window's offset come from hw/screen/panel.json, the one source (panel.scad is
// what hw/screen/panel.py makes of it). win_y is the window's centre; the module sits win_dx, win_dy off it.
include <panel.scad>
panel_flange = 0.5;   // the flange the module's place was set with: the flange grew to 0.55 (2026-12-24) and the module, the window, the wheel and the ridge stay where they were; the clearance is now 0.05
panel_y0 = row0_y + row0_h / 2 + panel_flange + 0.1;   // the module's lower edge: as near the top key row as its flange lets it
win_y = panel_y0 + panel_h / 2 + win_dy;
panel_cx = board_w / 2 - win_dx; panel_cy = win_y - win_dy;   // the module's centre
// The black frame is the same width all round the image (the maintainer, 2026-11-27: "It looks thick and lopsided").
// NOT FINAL (PLI-361): win_w/win_h (panel.scad) are now the whole 200 x 120 active area, 5.9 mm taller than the shell printed so far. Inset, glass lip and key-row clearance are open: do not print or quote a mould from this until PLI-361 closes.
bezel_b = 2.0; bezel_w = win_w + 2 * bezel_b; bezel_h = win_h + 2 * bezel_b; bezel_r = 10 * U; bezel_t = 0.2;   // a black label on the face: a recess for an inlay would print in the air (2026-11-25)
panel_gap = 1.3;   // ASSUMED: module back above the board, on a frame or foam tape: room for a flat-cable connector 1.2 high on the board's front, under the module (its cable leaves at the lower edge and folds back under it)
// How much thicker the front is than revision 1's (13.2 mm in all). The TFT was 4.55 thick and needed 1.7 (CADR-0193);
// the Sharp module is 1.64 thick and needs none.
front_grow = 0;

// Wheels: Mitsumi SIQ-02FVS3 (its drawing: dial 14.5 dia x 2, top 4.0 above the board, 15 detents;
// the body reaches 3.85 outward of the dial centre, 10.3 wide, 2 high), one per side, level with the middle of the
// screen (the maintainer, 2026-11-24). Each part is soldered to the back of the main board, dial toward
// the back, 2.4 mm behind the middle. The board's edges are straight: a tab would catch a finger (the maintainer,
// 2026-11-24). So the part is moved in until its outer lands (3.98 outward of the dial centre: Mitsumi's
// "Land Dimensions", two lands at 45 degrees, 4 to 5.2 out and 0.85 wide, read off the drawing) are on the
// board, and the shell has a scoop at each wheel.
// The rule for how much shows (the maintainer, 2026-11-24): as little as possible while one thumb
// swipe turns several detents. Geometry only: the part of the rim that is out is a chord of
// 2 sqrt(out (D - out)); a detent is pi D / 15 of rim. At the scoop's floor 1.75 is out: 9.4 mm, 3.1 detents. The
// thumb's own width adds to that. A smaller dial gives more detents for the same swipe, so it is
// the part's own 14.5 mm dial. No part body or board may show (the maintainer).
wheel_y = win_y; part_d = 14.5; part_z = 2.0; body_out = 3.85; body_w = 10.3; body_h = 2.0;
dial_d = 14.5; dial_t = 2.0; rim_out = 0.5; ridges = 18; ridge_h = 0.5; swipe_min = 3;   // the part's own dial, no custom part
land_out = 3.98; land_edge = 0.25;                            // the outer lands, and their distance to the edge
scoop = 1.25; scoop_l = 4.6; scoop_end = 3.2;        // the shell's scoop, half length and ends
pad_x = 0.3; pad_l = 8.4;                                    // the wall is thicker inside, behind the scoop
slot_clr = 0.3;

// USB-C on the top edge, on the back of the board (place.py J1)
// HCTL HC-TYPE-C-16P-CB0.8 (LCSC C2894900; board rev 3; it replaced the GCT USB4505, drawing rev A2, with the same shell, lands
// and cutout): shell 8.94 x 3.16 x 6.5, opening 8.34 x 2.56; mid mount, the shell goes 0.80 into the board (the USB4505: 1.00); board cutout 9.24 x 6.20; the mouth is 0.50 past the board edge; legs at
// +-5.62. When a plug is in, its overmould (6.5 high at most) stays 2.05 or more from the mouth, and
// this wall is 2.0, so the plug needs almost no recess.
usb_x = 40; usb_w = 8.94; usb_h = 3.16; usb_l = 6.5; usb_sink = 0.8; usb_over = 0.5;
usb_cut_w = 9.24; usb_cut_l = 6.2; usb_leg_x = 5.62;
usb_clr = 0.2; plug_w = 12.6; plug_h = 7.0; relief_d = 0.5;    // plug_w ASSUMED

// Speaker: INGHAi GSPK3020035PN-8R1.0W-L100, 30 x 20 x 3.5 (LCSC C530556, chosen: parts list CS-11). Its sheet
// (hw/datasheets/GSPK3020035PN-8R1.0W-L100.md, Figure 1): a 30 x 20 racetrack, 3.3 body and a foam ring to 3.5, a lug at the
// end away from the wires, red and black leads 85 +/- 3. Pocket with clips.
spk_l = 30; spk_w = 20; spk_h = 3.5; spk_x = 40; spk_y = 15; spk_clr = 0.5;   // 0.5: past the frame's 0.45 root fillet (was 0.4)
spk_body_h = 3.3; spk_lug_r = 2.5; spk_cover_d = 13;   // the lug and the round front cover are read off the drawing, not dimensioned
// Cell: a 403040 with its protection board, 43 x 30 x 4.2 (DG-9 is open, no maker is chosen; GMB's sheet gives 40 long
// without the board). the maintainer, 2026-11-27: "we don't want a smaller battery": the back's middle supports move outward
// instead (mids_back). Nothing on the board over it.
cell_l = 43; cell_w = 30; cell_h = 4.2; cell_x = 40; cell_y = 46; cell_clr = 0.5;
// The cell's own shape inside that envelope (the maintainer, 2026-11-27: "more of a lipo"): a 40 mm pouch, rounded in plan and at its
// edges, its side seals folded up, and the sealed end at +x carrying the protection board, where the leads leave.
cell_pouch_l = 40; cell_seal = 0.4; cell_r = 2;
rib_t = 1.2; rib_h = 2.5;
// Posts under the key area (the maintainer, 2026-11-24), from the floor to the board, between the keys and
// round the cell and the speaker. Nothing on the back of the board may stand there.
key_posts = [[15.8, 55], [64.2, 55], [15.8, 27.6], [64.2, 27.6],
             [15.8, 13.6], [64.2, 13.6], [40, 27.9], [28, 65.5], [52, 65.5]];
key_post_d = 2.4;
// Where four keys meet, 7 8 4 5 and ( ) x /, a plain post on each side holds the board (the maintainer, 2026-11-25; it was a screw). The flange of
// every large key is cut back at all four corners (the caps are not), so there are still only two key shapes and none has a place.
// Pins for owners (ASK-0105). KiCad's board takes these places from here (board-params.json), sync.py compares them.
// Rev 3 (the board lane, 2026-11-30): the row is J6, 7 pins (GND, 3V3, TX, RX, 35, 42, 43) up the left edge, pin 1 at the
// top (KiCad y 28.0), then down the board 2.54 apart.
row_pin1 = [4.0, 81.3]; row_n = 7; row_step = [0, -2.54];
sao_pin1 = [75.0, 94.5 + grow];                                      // the SAO port: pin 1, then 2 to its right, rows upward
// Qwiic: JST SM04B-SRSS-TB on the back, its plug side to the board's edge. Body 6.0 wide, 2.575 from its centre to its
// face (KiCad's footprint); 2.95 high (JST's SH sheet, page 3: 2.9 and 0.05 above the lands). A slot in the shell at both (the right one was missing until 2026-11-29).
qwiic_in = 3.1; qwiic_y = 46; qwiic_w = 6.0; qwiic_h = 2.95; qwiic_face = 2.575; qwiic_slot_w = 10.0;   // a Qwiic plug (6.0 x 3.0) with 2 mm a side for a fingernail (the maintainer, 2026-11-29: "very small, will it be tight?")
qwiic = [[qwiic_in, qwiic_y], [board_w - qwiic_in, qwiic_y]];
ring_at = [4.6, board_h - 2.8]; ring_hole = 3.6; ring_d = 5.1;   // the keyring hole, plated, and its ring on both faces
top_hole = [75.2, board_h - 2.55, post_hole];   // the hole for the shells' top right screw; the top left one is in the keyring hole (2026-11-25)
corners = [ring_at, top_hole];
// Rev 3: the screen's FPC goes through a routed slot to J2 on the back (the board lane, 2026-11-30, KiCad x 35-45, y 43.6-45.6).
// J2 (Hirose FH34SRJ) sits on the back at (40, 70.7), its mouth down toward the slot; nothing else on the back in j2_keepout.
fpc_slot = [35, 63.7, 45, 65.7]; fpc_slot_r = 0.5;   // (x0, y0, x1, y1), corner radius
j2_at = [40, 70.7]; j2_keepout = [34.6, 63.3, 45.4, 68.2];
// Rev 3: four 2.2 holes for a cover over the cell on a bare board (ASK-0160 item 5), 2.4 clear round each. The upper two sit
// above the top key row's switch pads, outboard of J2's keep-out and inboard of J10, 3.2 from the key posts at y 65.5; the
// lower two sit between key rows 2 and 3, 3.2 out from the key posts at y 27.6 (they were on those posts until 2026-11-30).
cover_holes = [[24.8, 65.6], [55.2, 65.6], [12.6, 27.6], [67.4, 27.6]]; cover_hole = 2.2; cover_clear = 2.4;
for (h = cover_holes) {
    for (q = key_posts) assert(norm(h - q) >= (cover_clear + key_post_d) / 2 + 0.5, "a cover hole meets a key post");
    for (f = feet_at) assert(norm(h - f) >= (cover_clear + foot_d[0]) / 2 + 0.5, "a cover hole meets a foot");
    assert(h[0] + cover_clear / 2 < j2_keepout[0] || h[0] - cover_clear / 2 > j2_keepout[2] || h[1] + cover_clear / 2 < j2_keepout[1], "a cover hole is in J2's keep-out");
}
// The shells' screws, M2 x 10 from the back. How a post of the front takes one is the one difference between the shells
// (the maintainer, 2026-11-25): "insert", brass, put in by the factory; "nut", a plain M2 nut slid in by hand; "tap", a screw
// that cuts its own thread. Where four keys meet there is no room for either.
post_type = cs ? "nut" : "insert";
assert(post_type == "insert" || post_type == "nut" || post_type == "tap", "post_type");
screws = [for (q = concat(corners, posts)) [q[0], q[1]]];
mid_post_d = 4.2; mid_top_d = 3.1; mid_flange_d = 5.8;   // clears the moulded top's ribs round a middle post

// Derived
ox = -clr - wall; W = board_w + 2 * (clr + wall); y_top = board_h + clr + wall; y_flat = y_top - body_h_flat;
post_t = (posts[0][0] - ox - corner_r) / (W - 2 * corner_r);   // where a post is along the bottom arc
row0_w = (keys_x1 - keys_x0 - 5 * key_gap_xy) / 6; key_w = (keys_x1 - keys_x0 - 4 * key_gap_xy) / 5;
z_bb = floor_t + back_cavity; z_bt = z_bb + board_t; z_split = z_bt;
z_seat = z_bt + sw_total - socket_h; z_ft = z_seat + flange_t;
// The front plate sits over whichever is higher: a key's flange at full travel, or the Sharp module's glass (0.46 mm under it, as
// revision 2). With the 1.5 mm switch the module sets it, so the case stays 13.2 mm and the keys reach 0.85 mm further down.
panel_room = 0.46;
z_in = max(z_ft + travel + 0.15, z_bt + panel_gap + panel_t + panel_room) + front_grow; z_top = z_in + plate;
dial_z = z_bb - part_z - dial_t / 2;
usb_z = z_bb - usb_h / 2 + usb_sink;
cap_top = z_top + cap_above;

function kw(r) = r == 0 ? row0_w : key_w;
function kh(r) = r == 0 ? row0_h : key_h;
function kx(r, c) = keys_x0 + kw(r) / 2 + c * (kw(r) + key_gap_xy);
function ky(r) = r == 0 ? row0_y : row1_y - (r - 1) * row_pitch;
mids = [for (c = [0, 3]) [(kx(1, c) + kx(1, c + 1)) / 2, (ky(1) + ky(2)) / 2]];
// The back's supports under the middle posts: plain supports with no screw (CADR-0161), so they need not stand under the front's
// posts; they stand mid_shift outward, clear of the 43 mm cell (2026-11-27). mid_back_w: the cross of ribs.
mid_shift = 1.6; mid_back_w = 3.6;
mids_back = [for (k = [0, 1]) [mids[k][0] + (k == 0 ? -mid_shift : mid_shift), mids[k][1]]];

assert(sw_body + 0.15 < sw_total - socket_h - travel + 2 * eps, "the flange hits the switch body");
assert(dial_z - dial_t / 2 - slot_clr > floor_t + 0.5, "the wheel slot cuts the floor");
assert(dial_z + dial_t / 2 + slot_clr < z_in, "the wheel slot reaches the front plate");
// The wheel's centre is 2.40 behind the middle of the edge, plus half of front_grow if the front is thicker (the TFT's
// front was: 3.25, the maintainer, 2026-11-27, "accept the wheel offset").
assert(abs(dial_z - z_top / 2) < 2.45 + front_grow / 2 && abs(wheel_y - win_y) < 0.1, "the wheel is further from the middle than the maintainer chose");
assert(dial_cx(1) + land_out <= board_w - land_edge + 0.02, "the wheel's outer lands are too near the board's edge");
assert(wall + clr - scoop - pad_x >= 0.95 - eps, "the wall behind the scoop is thin");
assert(wheel_y + scoop_l + scoop_end <= ridge_y - ridge_r, "the scoop reaches the side ridges");
assert(dial_z - dial_t / 2 - slot_clr >= back_r - 0.15, "the wheel slot cuts the back fillet");
assert(dial_z + dial_t / 2 + 0.3 <= z_bt + panel_gap, "a dial touches the panel");
assert(usb_z + usb_h / 2 + 0.3 <= z_bt + panel_gap, "the USB port touches the panel");
assert(wheel_y - (dial_d + 2) / 2 > row0_y + row0_h / 2 + flange, "a wheel reaches the top key row");
assert(2 * flange + 0.5 < key_gap_xy, "key flanges touch");
assert((ky(0) - kh(0) / 2) - (ky(1) + kh(1) / 2) >= 2 * flange + 0.2, "rows touch");
assert(keys_x0 - flange > -clr + 0.3 && ky(4) - kh(4) / 2 - flange >= posts[0][1] + post_hole / 2, "a key meets a wall or a post's hole");
assert(win_w < bezel_w && win_h < bezel_h && plate >= 1.4 - eps, "the bezel");
assert(cell_h + 0.8 <= back_cavity + eps, "the cell touches the parts on the board");
assert(spk_h + 2.0 <= back_cavity, "the speaker touches the parts on the board");
assert(cell_y - cell_w / 2 - cell_clr - rib_t > spk_y + spk_w / 2 + spk_clr + rib_t,
       "the cell meets the speaker");
assert(panel_cy - panel_h / 2 > row0_y + row0_h / 2 + flange && win_y - win_h / 2 > row0_y + row0_h / 2 + flange, "the panel meets the top key row");
assert(panel_gap + panel_t < z_in - z_bt, "the panel does not fit under the plate");
assert(plug_h / 2 <= usb_z - 1, "the plug relief cuts the back");
assert(wall - relief_d >= 1.0, "the skin behind the plug relief is thin");
assert(ridge_y - ridge_r > wheel_y + dial_d / 2 && ridge_y + (ridge_n - 1) * ridge_p + ridge_r < y_top - corner_r, "the side ridges meet the wheel or the corner");
for (q = key_posts) {
    assert(abs(q[0] - cell_x) > cell_l / 2 + cell_clr + key_post_d / 2 || abs(q[1] - cell_y) > cell_w / 2 + cell_clr + key_post_d / 2, "a key post meets the cell");
    assert(abs(q[0] - spk_x) > spk_l / 2 + spk_clr + key_post_d / 2 || abs(q[1] - spk_y) > spk_w / 2 + spk_clr + key_post_d / 2, "a key post meets the speaker");
}
mid_room = norm([key_gap_xy / 2 + cap_r, (row_pitch - key_h) / 2 + cap_r]) - cap_r;   // a mid screw's centre to a key's corner
assert(mid_room - cap_gap >= mid_top_d / 2, "a middle post meets a key");
assert(cell_x - cell_l / 2 - cell_clr - rib_t >= mids_back[0][0] + mid_back_w / 2 + 0.2, "a middle support meets the cell ribs");
assert(back_r == 3 && front_r == 1, "the outer edge fillets");
assert(z_bb - qwiic_h - 0.8 > back_r, "the Qwiic slot cuts the back fillet");   // 0.8: the slot's floor under the connector (shell.scad)
assert(cell_x - cell_l / 2 - cell_clr - rib_t > qwiic_in + 3.3, "a Qwiic connector meets the cell ribs");
assert(min([for (q = concat(key_posts, mids_back)) max(abs(q[0] - qwiic_in) - 3.3, abs(q[1] - qwiic_y) - 4.2)]) > mid_post_d / 2, "a post meets a Qwiic connector");
// the wall left at the cavity's back corner, and a screw head's recess inside the flat of the back
assert(back_r - norm([back_r - wall, back_r - floor_t]) >= 1.2, "the back corner is thin");
assert(posts[0][1] - post_hole / 2 - (y_flat + wall + clr - arc * 4 * post_t * (1 - post_t)) >= 1.0, "the board is thin below a post hole");
// M3: the recess reaches 0.8 into the back's round edge, as the top screws' recesses do (0.95, calc.md): the rim is sharp there.
assert(posts[0][1] - head_d / 2 - (y_flat - arc * 4 * post_t * (1 - post_t) + back_r) >= (m3 ? -0.95 : 0.05), "a screw recess breaks the back fillet");
assert(2 * sqrt((rim_out + scoop) * (dial_d - rim_out - scoop)) / (PI * dial_d / 15) >= swipe_min, "a swipe turns too few detents");
// The port is on the board: if the front is thicker (front_grow), it is front_grow / 2 behind the middle, as the wheels.
// The rev 3 port (HC-TYPE-C-16P-CB0.8) sits 0.8 into the board, not 1.0, so it is 0.2 behind the middle until the rev 3 shell
// (the module on tape, a thinner front) sets the stack again and centres it.
assert(abs(usb_z - z_top / 2 + front_grow / 2) < 0.25, "USB-C is not in the middle of the thickness");
assert(cell_x + cell_l / 2 + cell_clr + rib_t < board_w + clr + wall + rim_out - dial_d - 0.8, "a dial meets the cell ribs");
assert(cell_y + cell_w / 2 + 2 < wheel_y - dial_d / 2, "a dial meets the cell");

module rr(w, h, r) { translate([r, r]) offset(r) square([w - 2 * r, h - 2 * r]); }
// The simulator's body_outline: rounded corners, and a parabola that drops by arc at the bottom.
module outer_2d() {
    hull() {
        translate([ox, y_flat]) rr(W, body_h_flat, corner_r);
        polygon([for (k = [0:48]) let (t = k / 48) [ox + corner_r + (W - 2 * corner_r) * t, y_flat - arc * 4 * t * (1 - t)]]);
    }
}
module inner_2d(d = 0) difference() {
    offset(delta = d - wall) outer_2d();
    for (x = [-10, board_w + pad_x]) translate([x, wheel_y - pad_l]) square([10 - pad_x, 2 * pad_l]);
}
module zband(a, b) { translate([-100, -100, a]) cube([300, 300, b - a]); }
// Grip ridges on each side above the wheel (the maintainer, 2026-11-24). Made bars a fingertip finds (the maintainer, 2026-11-28: the fading
// 0.45 mm ridges were "insubstantial ... make them functional instead of cosmetic"): four, 0.8 mm proud, 2.1 apart, the whole
// flat of the side from the back's fillet to the front's. They run with the mould's pull, so they need no slide.
ridge_n = 4; ridge_p = 2.1; ridge_r = 0.8; ridge_l = (ridge_n - 1) * ridge_p; ridge_y = wheel_y + 8.84;
ridge_end_r = 0.7; ridge_z_back = back_r + 1.5 * ridge_end_r; ridge_z_front = z_top - front_r - 1.5 * ridge_end_r;   // from ridge_r at the split to ridge_end_r here (the taper is the sides' draft, over 1 degree), then a point
module each_mid() { for (p = mids) translate(p) children(); }
module each_key() { for (r = [0:4], c = [0:rows[r] - 1]) translate([kx(r, c), ky(r)]) { $r = r; $c = c; children(); } }

// Both wheels: side = 1 right, -1 left. The centre puts the rim rim_out past the outer wall.
function dial_cx(side) = side > 0 ? board_w + clr + wall + rim_out - dial_d / 2 : -clr - wall - rim_out + dial_d / 2;
module dial(side, d, t) {
    translate([dial_cx(side), wheel_y, dial_z - t / 2]) cylinder(d = d, h = t, $fn = 120);
}
// CS: the bottom of the board follows the shell's curve (the maintainer, 2026-11-24), clr inside the shell's wall.
module board_foot() intersection() { offset(delta = -wall - clr) outer_2d(); translate([-50, -50]) square([200, 70]); }
// The cell's and the speaker's plugs on the board's back: place, turn (KiCad's, see place.py), and the wire's way as seen from the front.
cell_plug = [60, 66.6, 180]; cell_wire = [[60, 64.4], [60, 62.6], [58, 61]];
spk_plug = [61.5, 8.5, 90]; spk_wire = [[59, 8.5], [56.5, 8.5], [55, 10]];
// The sockets and their plugs, for leads.py (the maintainer, 2026-11-29: "ensure that the back shell features that frame the battery and speaker
// won't interfere with the plugs and wires"). Socket: across, centre to mouth, centre to back, height off the board (the mouth is local +y,
// turned by the plug's turn). From the KiCad footprints' B.Fab outlines; the heights are JST's (GH SM02B-GHS-TB 4.25, SH SM02B-SRSS-TB 2.95).
gh_socket = [5.75, 2.45, 1.6, 4.35]; sh_socket = [4.0, 2.575, 1.675, 2.95];
// Plug, outside the mouth: across, out of it, through. ASSUMED from JST's catalogue sizes (GHR-02V-S, SHR-02V-S; no drawing in hw/datasheets).
gh_plug = [4.25, 3.0, 3.4]; sh_plug = [3.0, 2.5, 2.5];
// The vendor-crimped leads (factory-test.md §16): 30 +/- 3 mm, two wires of lead_d. Their slack folds flat in a bay beside the plug
// (x0, y0, x1, y1): the shells keep out of it from the floor to the board.
lead_d = 0.8; lead_l = [27, 33]; lead_room = 0.3;
cell_bay = [63.0, 56.6, 68.0, 66.0]; spk_bay = [56.6, 11.2, 62.4, 19.4];
// The main board: straight edges, the keyring hole, and the holes of the shells' screws.
module board_2d() difference() {
    union() {
        rr(board_w, board_h, board_r);
        board_foot();
    }
    translate([usb_x - usb_cut_w / 2, board_h - usb_cut_l]) square([usb_cut_w, 8]);
    for (s = [-1, 1], y = [1.6, 5.6]) translate([usb_x + s * usb_leg_x - 0.3, board_h - y - 0.8]) square([0.6, 1.6]);
    for (q = posts) translate(q) circle(d = post_hole);   // the shell's screw posts go through
    translate(ring_at) circle(d = ring_hole);
    translate([top_hole[0], top_hole[1]]) circle(d = top_hole[2]);
    for (q = cover_holes) translate(q) circle(d = cover_hole);
    translate([fpc_slot[0], fpc_slot[1]]) offset(r = fpc_slot_r) offset(delta = -fpc_slot_r) square([fpc_slot[2] - fpc_slot[0], fpc_slot[3] - fpc_slot[1]]);
    for (s = [1, -1], q = [-3, 3]) translate([dial_cx(s) - s * 4.5, wheel_y + q]) circle(d = 1.6);   // the part's two pegs
}
// The wheel as it looks: the part's own, 18 ridges, their shape ASSUMED.
module ridged_dial() {
    difference() {
        linear_extrude(dial_t) union() {
            circle(d = dial_d - 2 * ridge_h, $fn = 120);
            for (i = [0:ridges - 1]) rotate(i * 360 / ridges) translate([dial_d / 2 - ridge_h, 0])
                scale([1, 1.5]) circle(r = ridge_h, $fn = 24);
        }
        translate([0, 0, dial_t - 0.4]) cylinder(d = 8, h = dial_t, $fn = 60);
    }
}
module stadium(w, h) { hull() for (s = [-1, 1]) translate([s * (w - h) / 2, 0]) circle(d = h); }
include <shell.scad>
module bezel_inlay(g = 0) {
    translate([board_w / 2 - bezel_w / 2 - g, win_y - bezel_h / 2 - g, z_top]) linear_extrude(bezel_t + g) difference() {
        rr(bezel_w + 2 * g, bezel_h + 2 * g, bezel_r);
        if (g == 0) translate([bezel_w / 2, bezel_h / 2]) square([win_w, win_h], center = true);
    }
}
module key_2d(r, d = 0) { offset(cap_r + d) square([kw(r) - 2 * cap_r, kh(r) - 2 * cap_r], center = true); }
FONT = "Liberation Sans:style=Bold";
module main_2d(r, c) {
    t = legends[r][c];
    translate([0, shifts[r][c] == "" ? 0 : r == 0 ? -1.4 : -1.6])
        text(t, size = len(t) > 3 ? 2.1 : len(t) > 2 ? 2.6 : len(t) > 1 ? 2.8 : r == 0 ? 3.2 : 4, font = FONT, halign = "center", valign = "center");
}
module shift_2d(r, c) {
    t = shifts[r][c];
    translate([0, r == 0 ? 2.4 : 3.2])
        if (t != "") text(t, size = 1.9, font = FONT, halign = "center", valign = "center");
}
// A key top: the simulator's corner, a small edge, and a shallow dish like a keyboard key's (the maintainer, 2026-11-28: "scooped a
// little - still wide and flat mostly thin but with a little curvature"): a cylinder across the key, dish_d deep in the middle,
// level with the top at the key's sides. The two symbols are inlays legend_h deep under the dish, in their own parts
// ("keys_main", "keys_shift"), for a multi-colour print.
key_top_h = cap_top - z_seat;
dish_d = 0.3;
function dish_r(r) = (pow(kw(r) / 2, 2) + pow(dish_d, 2)) / (2 * dish_d);   // about 86 mm on a wide key, 56 on a top-row key
module dish_cyl(r, grow = 0) translate([0, 0, key_top_h - dish_d + dish_r(r)]) rotate([90, 0, 0]) cylinder(r = dish_r(r) + grow, h = kh(r) + 4, center = true, $fn = 720);
module legend_3d() intersection() {
    translate([0, 0, key_top_h - dish_d - legend_h - 0.1]) linear_extrude(dish_d + legend_h + 0.2) children();
    difference() { dish_cyl($r, legend_h); dish_cyl($r, -eps); }
}
// Drawn for a two-part mould (the maintainer, 2026-11-28: "can you get the keys to be drawn for a mould?"), pulled out of their tops:
// every side leans key_draft (narrower going up), and each key is hollow from below, key_wall thick, with a stem in the middle
// that carries the socket onto the switch's plunger. The hollow and the stem lean the other way, so the core leaves downward.
// The legends: inlays legend_h deep for a two-colour print. Their walls cannot lean, so the moulded keys are drawn without
// them (legend_inlay = false, as mould.py renders them) and the factory pad-prints the legends on the dish.
// The screen's cable (Sharp LCP-1112041, the board lane 2026-11-28): it folds back under the module and its loop stands up to
// 1.9 mm out from the module's lower edge, 9.5 wide, centred on x 40, from the board to the module's back. The keys over it
// get a relief from below, cable_room clear of it at full travel.
cable_loop = [9.5, 1.9]; cable_x = 40; cable_room = 0.25;
// What a key above the loop gives up, in the board's frame, already lifted by travel so it clears pressed; leaning out toward
// its opening, for the core.
module cable_relief() translate([0, 0, travel]) hull() for (q = [0, 1]) translate([0, 0, z_bt + q * (panel_gap + cable_room)]) linear_extrude(eps) projection() cable_box(cable_room + kd(panel_gap + cable_room) * (1 - q));
module cable_box(grow = 0) translate([cable_x - cable_loop[0] / 2 - grow, panel_cy - panel_h / 2 - cable_loop[1] - grow, z_bt - eps]) cube([cable_loop[0] + 2 * grow, cable_loop[1] + grow + 0.5, panel_gap + eps + grow]);
key_fillet = 0.4;   // 0.33 x key_wall: the roots of the stem and of the hollow's roof (shell.scad m_fillet)
key_draft = 1.1; key_wall = 1.2; key_roof = 1.0; stem_wall = 0.4; stem_bore = 2.3; legend_inlay = true;   // draft 1.1: a margin over the rule's 1.0; stem_wall: the lip round the socket, so the tube is 1.10 thick at its foot and the core's steel between stem and wall stays over 1 mm on the top row legend_inlay = true;
function kd(h) = h * tan(key_draft);
key_hollow_deeper = 0.5;   // the moulded keys have no inlay, so their roof was 1.9 mm over a 1.2 mm wall (a sink mark risk, the maintainer 2026-12-24): 0.5 deeper
key_core_r = 0.6;          // the hollow's corner radius in plan (it was cap_r - key_wall = 0.15, a near-sharp corner on the core steel; the maintainer 2026-12-24)
key_hollow_h = key_top_h - dish_d - legend_h - key_roof + (legend_inlay ? 0 : key_hollow_deeper);   // the hollow's roof: key_roof under the deepest inlay (the inlay print), or the thinner roof of a moulded key
module core_2d(r, d) offset(key_core_r) square([kw(r) + 2 * d - 2 * key_core_r, kh(r) + 2 * d - 2 * key_core_r], center = true);
module drafted(r, z0, z1, d0) hull() for (z = [z0, z1]) translate([0, 0, z]) linear_extrude(eps) key_2d(r, d0 - kd(z - z0));
module key_top(r, c) {
    difference() {
        union() {
            difference() {
                hull() for (z = [0, flange_t - eps]) translate([0, 0, z]) linear_extrude(eps) key_2d(r, flange - kd(z));
                if (r > 0) for (x = [-1, 1], y = [-1, 1]) translate([x * (key_w + key_gap_xy) / 2, y * row_pitch / 2, -1]) cylinder(d1 = mid_flange_d - 2 * kd(1), d2 = mid_flange_d + 2 * kd(flange_t + 1), h = flange_t + 2);
            }
            drafted(r, 0, key_top_h - 0.5, 0);
            hull() { translate([0, 0, key_top_h - 0.5 - eps]) linear_extrude(eps) key_2d(r, -kd(key_top_h - 0.5)); translate([0, 0, key_top_h - eps]) linear_extrude(eps) key_2d(r, -0.4 - kd(key_top_h)); }
        }
        difference() {   // the hollow, leaning in toward its roof, less the stem, leaning out toward its root
            // its roof's edge round, key_fillet (the maintainer, 2026-11-29: fillets at every root), as the back's floor meets its wall
            hull() { translate([0, 0, -eps]) linear_extrude(eps) core_2d(r, -key_wall);
                for (a = [0:30:90]) let (z = key_hollow_h - key_fillet * (1 - cos(a))) translate([0, 0, z - eps]) linear_extrude(eps) core_2d(r, -key_wall - kd(z) - key_fillet * (1 - sin(a))); }
            cylinder(d1 = socket_d + 2 * stem_wall, d2 = socket_d + 2 * stem_wall + 2 * kd(key_hollow_h + 1), h = key_hollow_h + 1);
            // and the stem's root, where it hangs from the roof
            let (d = socket_d + 2 * stem_wall + 2 * kd(key_hollow_h)) for (i = [0:2]) hull() for (a = [30 * i, 30 * i + 30]) let (t = key_fillet * (1 - cos(a)), e = key_fillet * (1 - sin(a)))
                translate([0, 0, key_hollow_h - t - eps]) cylinder(d = d + 2 * (e - kd(t)), h = eps + (a == 0 ? 1 : 0));
        }
        translate([0, 0, -eps]) cylinder(d1 = socket_d + 2 * kd(socket_h), d2 = socket_d, h = socket_h);
        // the stem is a tube, so it is not a thick lump: the plunger (3.1) bears on the ring round a stem_bore hole
        // it goes 0.03 on into the roof, so its end is a hole's end and not a rib's corner at the roof's face (mould.py's root rule); the roof keeps 0.97
        translate([0, 0, socket_h - eps]) let (h = key_hollow_h - socket_h + 0.03) cylinder(d1 = stem_bore, d2 = stem_bore - 2 * kd(h), h = h);
        // the cable's relief, from below, its walls leaning out toward the opening
        translate([-kx(r, c), -ky(r), -z_seat]) cable_relief();
        dish_cyl(r);
        if (legend_inlay) legend_3d() { main_2d(r, c); shift_2d(r, c); }
    }
}
module keys() { each_key() key_top($r, $c); }

// The socket: shell, tongue, legs and tails. y = 0 at the mouth, +y inward before the turn.
module usb_port() translate([usb_x, board_h + usb_over, usb_z]) rotate([90, 0, 0]) {
    color("silver") difference() {
        linear_extrude(usb_l) stadium(usb_w, usb_h);
        translate([0, 0, -eps]) linear_extrude(4.6) stadium(8.34, 2.56);
    }
    color("#15151a") { translate([0, 0, 0.16]) linear_extrude(4.45) stadium(6.69, 0.7);
                       translate([0, 0, 4.4]) linear_extrude(0.3) stadium(8.3, 2.5); }
    color("goldenrod") for (s = [-1, 1], k = [0:5]) translate([-2.6 + k * 1.04 - 0.12, s * 0.33 - 0.06, 0.9]) cube([0.25, 0.12, 3]);
    // legs: out to the sides at the board face, then into the board (its back face is usb_h/2 - usb_sink above the centre)
    zf = usb_h / 2 - usb_sink;
    color("silver") for (s = [-1, 1], l = [[2.1, 1.2], [6.1, 0.8]]) {
        translate([s > 0 ? usb_w / 2 - 0.3 : -usb_leg_x - 0.15, zf - 0.3, l[0] - l[1] / 2]) cube([usb_leg_x - usb_w / 2 + 0.45, 0.3, l[1]]);
        translate([s * usb_leg_x - 0.15, zf - 0.3, l[0] - l[1] / 2]) cube([0.3, 1.1, l[1]]);
    }
    color("goldenrod") for (x = [-3.2, -2.4, -1.75, -1.25, -0.75, -0.25, 0.25, 0.75, 1.25, 1.75, 2.4, 3.2]) translate([x - 0.1, zf - 0.13, usb_l]) cube([0.2, 0.12, 0.7]);
}
module ghosts(bare = false) {
    color("darkgreen") translate([0, 0, z_bb]) linear_extrude(board_t) board_2d();
    color([0.75, 0.8, 0.72]) translate([panel_cx - panel_w / 2, panel_cy - panel_h / 2, z_bt + panel_gap]) cube([panel_w, panel_h, panel_t]);
    color("silver") for (s = [1, -1]) translate([dial_cx(s), wheel_y, z_bb - body_h]) rotate(s > 0 ? 0 : 180) translate([-7.25, -body_w / 2]) cube([7.25 + body_out, body_w, body_h]);
    color(C_WHEEL) for (s = [1, -1]) translate([dial_cx(s), wheel_y, dial_z - dial_t / 2]) rotate(s > 0 ? 0 : 180) ridged_dial();
    usb_port();
    translate([cell_x, cell_y, bare ? z_bb - cell_h : floor_t]) cell_part();
    translate([spk_x, spk_y, bare ? z_bb - spk_h : floor_t]) speaker_part();
    leads(bare);
}
module rrect(l, w, r) offset(r) square([l - 2 * r, w - 2 * r], center = true);
// The pouch cell, centred in plan, its bottom at z = 0; the board-side face is its top.
module cell_part() {
    bw = cell_w - 2 * cell_seal;
    translate([-cell_l / 2 + cell_pouch_l / 2, 0, 0]) {
        color("#c9cacd") hull() {   // the pouch: soft edges
            translate([0, 0, 0.7]) linear_extrude(cell_h - 1.4) rrect(cell_pouch_l, bw, cell_r);
            linear_extrude(cell_h) rrect(cell_pouch_l - 1.4, bw - 1.4, cell_r - 0.7);
        }
        color("#b7b8bb") for (s = [-1, 1]) translate([-cell_pouch_l / 2 + 2, s > 0 ? bw / 2 : -bw / 2 - cell_seal, 0.4]) cube([cell_pouch_l - 4, cell_seal, cell_h - 0.8]);   // side seals, folded up
        color("#c9cacd") translate([cell_pouch_l / 2 - 0.5, -bw / 2 + 1, cell_h / 2 - 0.15]) cube([cell_l - cell_pouch_l + 0.5, bw - 2, 0.3]);   // the sealed end
        color("silver") for (y = [-6, 6]) translate([cell_pouch_l / 2, y - 2, cell_h / 2 - 0.25]) cube([1.6, 4, 0.1]);   // the tabs
        color("darkgreen") translate([cell_pouch_l / 2 + 0.3, -bw / 2 + 2, cell_h / 2 - 1.0]) cube([cell_l - cell_pouch_l - 0.4, bw - 4, 0.8]);   // protection board, on the open face
    }
}
// The speaker, centred in plan, its front (foam ring, cover) at z = 0, the wires out at +x.
module speaker_part() {
    color("#1b1b1e") translate([0, 0, spk_h - spk_body_h]) linear_extrude(spk_body_h) stadium(spk_l, spk_w);
    color("#3a3a3a") linear_extrude(spk_h - spk_body_h + 0.01) difference() { stadium(spk_l, spk_w); offset(-1.2) stadium(spk_l, spk_w); }   // foam ring
    color("silver") translate([0, 0, spk_h - spk_body_h - 0.1]) cylinder(d = spk_cover_d, h = 0.15);
    color("white") translate([-spk_l / 2, 0, spk_h - spk_body_h]) linear_extrude(0.6) circle(r = spk_lug_r);
}
// Red and black leads from each part to its plug on the board (the plug places and wire ways above).
// [x, y, z] points; each lead starts at its part and climbs to its plug on the board's back (z_bb). bare: the part stuck to the board
// (as the factory fits it, factory-test.md §17), else lying on the back's floor.
function cell_lead(k, bare) = let (zc = (bare ? z_bb - cell_h : floor_t) + cell_h / 2, zp = z_bb - 0.5)   // zc: the sealed end, where its protection board is
    [[cell_x + cell_l / 2, cell_y + 12 + k * 0.8, zc - 0.6], [cell_wire[2][0] + k * 0.8, cell_wire[2][1], zc], [cell_wire[1][0] + k * 0.8, cell_wire[1][1], zp],
     [cell_wire[0][0] + k * 0.8, cell_wire[0][1], zp]];
function spk_lead(k, bare) = let (zs = (bare ? z_bb - spk_h : floor_t) + spk_h - 0.6, zp = z_bb - 0.5)   // zs: the speaker's back, where its leads leave
    [[spk_x + spk_l / 2, spk_y + k * 1.2, zs], [spk_wire[2][0], spk_wire[2][1] + k * 0.8, zs], [spk_wire[1][0], spk_wire[1][1] + k * 0.8, zp],
     [spk_wire[0][0], spk_wire[0][1] + k * 0.8, zp]];
module wire(pts, d = 0.7) for (i = [0:len(pts) - 2]) hull() for (q = [pts[i], pts[i + 1]]) translate(q) sphere(d = d, $fn = 8);
module leads(bare) for (k = [-1, 1]) {
    color(k > 0 ? "#c01818" : "#151515") wire(cell_lead(k, bare));   // the cell's red to J10 pin 1, BAT_PLUS (x 60.8; the board lane 2026-11-28)
    color(k < 0 ? "#c01818" : "#151515") wire(spk_lead(k, bare));
}
// A socket on the board's back, and the plug in it (out of its mouth only; room round it).
module socket_body(at, b) translate([at[0], at[1], z_bb - b[3]]) rotate(at[2]) translate([-b[0] / 2, -b[2], 0]) cube([b[0], b[1] + b[2], b[3]]);
module plug_body(at, b, p, room = 0) translate([at[0], at[1], z_bb - b[3] / 2]) rotate(at[2])
    translate([-p[0] / 2 - room, b[1] - room, -p[2] / 2 - room]) cube([p[0] + 2 * room, p[1] + 2 * room, p[2] + 2 * room]);
// What the shells must keep out of, one at a time for leads.py (k: which; undef, all): the sockets and plugs, the leads with lead_room
// in both of the part's places, the bays for their slack, and the cell and speaker in both places. Each is swept up to the split, the
// way the board and all it carries goes down into the back shell (factory-test.md §17, step H6).
lead_keepout_names = ["J10 socket", "J10 plug", "J3 socket", "J3 plug", "cell leads", "speaker leads", "cell lead bay", "speaker lead bay", "cell", "speaker"];
module up_to_split() hull() { children(); translate([0, 0, 40]) children(); }
module lead_keepout(k) {
    module one(i) if (is_undef(k) || k == i) children();
    one(0) up_to_split() socket_body(cell_plug, gh_socket);
    one(1) up_to_split() plug_body(cell_plug, gh_socket, gh_plug, lead_room);
    one(2) up_to_split() socket_body(spk_plug, sh_socket);
    one(3) up_to_split() plug_body(spk_plug, sh_socket, sh_plug, lead_room);
    one(4) for (bare = [false, true], k = [-1, 1]) let (p = cell_lead(k, bare)) for (i = [0:len(p) - 2]) hull() for (q = [p[i], p[i + 1]], z = [0, 40]) translate(q + [0, 0, z]) sphere(d = lead_d + 2 * lead_room, $fn = 12);
    one(5) for (bare = [false, true], k = [-1, 1]) let (p = spk_lead(k, bare)) for (i = [0:len(p) - 2]) hull() for (q = [p[i], p[i + 1]], z = [0, 40]) translate(q + [0, 0, z]) sphere(d = lead_d + 2 * lead_room, $fn = 12);
    one(6) translate([cell_bay[0], cell_bay[1], floor_t + 0.01]) cube([cell_bay[2] - cell_bay[0], cell_bay[3] - cell_bay[1], 40]);
    one(7) translate([spk_bay[0], spk_bay[1], floor_t + 0.01]) cube([spk_bay[2] - spk_bay[0], spk_bay[3] - spk_bay[1], 40]);
    one(8) translate([cell_x - cell_l / 2, cell_y - cell_w / 2, floor_t + 0.01]) cube([cell_l, cell_w, 40]);
    one(9) translate([spk_x - spk_l / 2, spk_y - spk_w / 2, floor_t + 0.01]) cube([spk_l, spk_w, 40]);
}
// The ink of the bare board's two faces, 2D, white only (the maintainer, 2026-11-25). It is the art in ink/, not drawn here: a legend
// above changes the keys of the shelled unit, and the gate then asks for new art (ink/make.py).
include <ink/art.scad>
module label_white() intersection() { board_2d(); ink_front(); }
module label_back() intersection() { board_2d(); ink_back(); }
// The Crowd Supply board bare: six stick-on feet, the cell and the speaker stuck to its back.
// 3M Bumpon SJ5303 (crowd-supply-calc.md CS-25): 11.18 across at the board, 5.08 tall; its rounded end drawn as a 9.0 face (ASSUMED,
// no drawing in hw/datasheets). Each stands 0.5 clear of the back's parts, 2.5 of a test pad (factory-test.md §5) and clear of the cell,
// the speaker, J10, J3, their plugs, leads and lead bays (the maintainer, 2026-11-29: SJ5303 for the 7 mm cones). Five of the six moved for it:
// (74, 6) to (74, 18.5) off TP15 and U4; (6, 66) to (6, 61.75) off R21; (74, 66) to (74, 55.5) off R47 and Q12; (14, 99) to (13, 98.5)
// off Y2; (66, 99) to (72.5, 89) off Q7. No other place on the right half takes an 11 mm foot.
// Rev 3: (6, 61.75) to (6, 55.9) off J6's pins 6 and 7, with leads.py's 2.5 mm round a row of holes (58.8, the first rev 3
// place, was 2.06 short of it), and (72.5, 89) to (71.8, 89.3) off R122, a new part of rev 3 (the board lane, 2026-12-05).
feet_at = [[6, 6], [74, 18.5], [6, 55.9], [74, 55.5], [13, 98.5], [71.8, 89.3]];
foot_d = [11.18, 9.0]; foot_h = 5.08;   // across at the board, across at its end; tall
module foot(grow = 0) cylinder(d1 = foot_d[1], d2 = foot_d[0], h = foot_h + grow);
foot_y = y_flat + wall + clr;   // the board's bottom at its sides
module bare_board() {
    assert(cs, "only the CS board works bare");
    ghosts(bare = true);
    color("white") translate([0, 0, z_bt]) linear_extrude(0.03) label_white();
    color("white") translate([0, 0, z_bb - 0.03]) linear_extrude(0.03) label_back();
    color("silver") for (z = [z_bt, z_bb - 0.04]) translate([ring_at[0], ring_at[1], z]) linear_extrude(0.04) difference() { circle(d = ring_d); circle(d = ring_hole); }
    color("black") each_key() translate([0, 0, z_bt]) { translate([-2.55, -2.55, 0]) cube([5.1, 5.1, sw_body]); cylinder(d = 3.1, h = sw_total); }
    color("#333") for (f = feet_at) translate([f[0], f[1], z_bb - foot_h]) foot();
}
module fit_inside() {
    translate([0, 0, z_bb + eps]) linear_extrude(board_t - 2 * eps) offset(delta = -eps) board_2d();
    cable_box();
    translate([panel_cx - panel_w / 2, panel_cy - panel_h / 2, z_bt + panel_gap]) cube([panel_w, panel_h, panel_t]);
    for (s = [1, -1]) translate([dial_cx(s), wheel_y, 0]) {
        translate([0, 0, dial_z - dial_t / 2]) cylinder(d = dial_d, h = dial_t);
        rotate(s > 0 ? 0 : 180) translate([-7.25, -body_w / 2, z_bb - body_h]) cube([7.25 + body_out, body_w, body_h]);
    }
    translate([usb_x, board_h + usb_over, usb_z]) rotate([90, 0, 0]) linear_extrude(usb_l) stadium(usb_w, usb_h);
    for (q = qwiic) translate([q[0] - qwiic_face, q[1] - qwiic_w / 2, z_bb - qwiic_h]) cube([2 * qwiic_face, qwiic_w, qwiic_h - eps]);
    translate([cell_x - cell_l / 2, cell_y - cell_w / 2, floor_t + eps]) cube([cell_l, cell_w, cell_h]);
    translate([spk_x - spk_l / 2, spk_y - spk_w / 2, floor_t + eps]) cube([spk_l, spk_w, spk_h]);
    translate([spk_x - spk_l / 2, spk_y, floor_t + eps]) cylinder(r = spk_lug_r + spk_clr, h = spk_h);   // the lug stands past spk_l
    each_key() translate([-2.55, -2.55, z_bt]) cube([5.1, 5.1, sw_body]);
}
module key_ghosts() {
    each_key() translate([0, 0, z_seat]) {
        color(key_col[$r][$c]) key_top($r, $c);
        color($r == 0 && $c == 0 ? C_GOLD : $r == 4 && $c == 4 ? C_EQ_INK : C_TEXT) legend_3d() main_2d($r, $c);
        color(C_GOLD) legend_3d() shift_2d($r, $c);
    }
}
module faceplate() { color(C_BEZEL) bezel_inlay(); }
module shells() { color(C_DEVICE) { bottom(); top_shell(); } }

// The numbers that the site's 3D board draws (board3d.py writes board3d.json from this). Sizes and places of
// what shows, and nothing else (CADR-0037). mm, board's lower-left corner = (0, 0), z = 0 on the board's face.
// What KiCad needs besides board3d.json, not for the site. mm, calc.scad's frame. keepouts: [x0, y0, x1, y1] on the back.
function box(x, y, w, h) = [x - w / 2, y - h / 2, x + w / 2, y + h / 2];
if (part == "params") {
    assert(cs, "the CS board");
    echo(PARAMS = [
        ["row", [["pins", [for (k = [0:row_n - 1]) row_pin1 + k * row_step]]]],
        ["sao", [["pins", [for (k = [0:5]) [sao_pin1[0] + (k % 2) * 2.54, sao_pin1[1] + floor(k / 2) * 2.54]]]]],
        ["qwiic", [["at", qwiic]]],
        ["usb_cut_w", usb_cut_w],
        ["keepouts", concat([["cell", box(cell_x, cell_y, cell_l + 2 * (cell_clr + rib_t), cell_w + 2 * (cell_clr + rib_t))],
                             ["speaker", box(spk_x, spk_y, spk_l + 2 * (spk_clr + rib_t), spk_w + 2 * (spk_clr + rib_t))],
                             ["cradle pads", box(40, -2.2 - drop, 17, 5.2)]],
                            [for (k = [0:len(key_posts) - 1]) [str("key post ", k + 1), box(key_posts[k][0], key_posts[k][1], key_post_d, key_post_d)]],
                            [for (k = [0:len(mids_back) - 1]) [str("middle post ", k + 1), box(mids_back[k][0], mids_back[k][1], mid_post_d, mid_post_d)]],
                            [["top screw", box(top_hole[0], top_hole[1], m_post_d, m_post_d)]],
                            // the moulded shell's ribs stand at the board's back edge (plastics lane)
                            [for (y = m_edge_y, x = [0.75, board_w - 0.75]) [str("rib ", x, " ", y), box(x, y, 1.5, 0.8)]],
                            [for (x = m_edge_top) [str("rib top ", x), box(x, board_h - 0.75, 0.8, 1.5)]],
                            [for (x = m_edge_foot) [str("rib foot ", x), box(x, -5.5 - drop, 0.8, 3)]],
                            [for (p = posts) [str("post rib x ", p[0]), box(p[0], p[1], 8, 0.8)]], [for (p = posts) [str("post rib y ", p[0]), box(p[0], p[1], 0.8, 9)]],
                            [for (p = posts) [str("post ", p[0]), box(p[0], p[1], m_post_d, m_post_d)]],
                            [for (p = corners) [str("corner rib x ", p[0]), box(p[0] + (p[0] < 40 ? -3 : 3), p[1], 6, 0.8)]], [for (p = corners) [str("corner rib y ", p[0]), box(p[0], p[1] + 3, 0.8, 6)]])]]);
}
touch_wheel = [28, 42];   // the area beside a wheel that a thumb on the site's picture may use (WEB-HOME, WS-HW-2)
if (part == "board3d") {
    assert(cs, "the site shows the CS board");
    echo(BOARD3D = [
        ["board", [["ring", concat(ring_at, ring_d)], ["w", board_w], ["h", board_h], ["t", board_t], ["r", board_r], ["foot_y", foot_y], ["foot_arc", arc], ["foot_r", corner_r - wall - clr], ["holes", concat([concat(ring_at, ring_hole), top_hole], [for (q = posts) [q[0], q[1], post_hole]], [for (q = cover_holes) [q[0], q[1], cover_hole]])], ["slot", concat(fpc_slot, fpc_slot_r)]]],
        ["keys", [for (r = [0:4], c = [0:rows[r] - 1]) [["cap", legends[r][c]], ["shift", shifts[r][c]], ["x", kx(r, c)], ["y", ky(r)], ["w", kw(r)], ["h", kh(r)]]]],
        ["key_r", cap_r],
        ["switch", [["size", 5.1], ["body", sw_body], ["total", sw_total], ["plunger_d", 3.1], ["metal", true]]],   // metal: the button is brass (the BOM's TS-1187A-B-A-B; XKB's drawing of the family, "TS-1187A-X-X-X": "Button, Brass, Yellow"; WS-HW-9)
        ["panel", [["x", panel_cx], ["y", panel_cy], ["w", panel_w], ["h", panel_h], ["t", panel_t], ["gap", panel_gap], ["win_w", win_w], ["win_h", win_h], ["win_dx", win_dx], ["win_dy", win_dy]]],
        ["wheels", [["x", [dial_cx(1), dial_cx(-1)]], ["y", wheel_y], ["d", dial_d], ["t", dial_t], ["z_top", dial_z + dial_t / 2 - z_bt], ["ridges", ridges], ["detents", 15], ["ridge_h", ridge_h], ["body", [body_out, part_d / 2, body_w, body_h]]]],
        ["touch", [["key_gap", key_gap_xy], ["wheel", [["w", touch_wheel[0]], ["h", touch_wheel[1]]]]]],   // mm: where a tap on the site may fall (WS-HW-2)
        ["usb", [["x", usb_x], ["w", usb_w], ["h", usb_h], ["l", usb_l], ["over", usb_over], ["z", usb_z - z_bt]]],
        ["plugs", [["cell", [["at", cell_plug], ["wire", cell_wire]]], ["speaker", [["at", spk_plug], ["wire", spk_wire]]]]],
        ["cell", [["x", cell_x], ["y", cell_y], ["l", cell_l], ["w", cell_w], ["t", cell_h], ["pouch_l", cell_pouch_l], ["seal", cell_seal], ["r", cell_r], ["end", "+x"]]],   // a pouch: WS-WEB-23 draws it; "end" names the side cell_part() builds, not a setting
        ["speaker", [["x", spk_x], ["y", spk_y], ["l", spk_l], ["w", spk_w], ["t", spk_h], ["body_t", spk_body_h], ["lug_r", spk_lug_r], ["cover_d", spk_cover_d], ["wires", "+x"], ["part", "GSPK3020035PN-8R1.0W-L100"]]],   // "wires" names the side speaker_part() builds; lug_r, cover_d are read off the drawing
        ["feet", [["at", feet_at], ["h", foot_h], ["d", foot_d]]],
        // the shells' outer outline (x, y: its lower left corner, above the foot arc) and the black bezel on the face (x, y: its centre): the flat simulator draws them (WS-HW-10)
        ["shell", [["x", ox], ["y", y_flat], ["w", W], ["h", body_h_flat], ["r", corner_r], ["arc", arc]]],
        ["bezel", [["x", board_w / 2], ["y", win_y], ["w", bezel_w], ["h", bezel_h], ["r", bezel_r]]],
        ["colors", [["board", "#4A1F8C"], ["white", "#FFFFFF"], ["tan", "#C9B26A"], ["wheel", C_WHEEL], ["actuator", "#B5A642"]]]]);   // actuator: brass, the key switch's button (the maintainer, 2026-11-29: "keep the brass")
}
else if (part == "bare") bare_board();
else if (part == "params") { }
else if (part == "label_white") label_white();
else if (part == "label_back") label_back();
else if (part == "top") translate([0, 0, z_top]) mirror([0, 0, 1]) mirror([1, 0, 0]) top_shell();
else if (part == "bottom") bottom();
else if (part == "keys") keys();
else if (part == "keys_main") each_key() legend_3d() main_2d($r, $c);
else if (part == "keys_shift") each_key() legend_3d() shift_2d($r, $c);
else if (part == "bezel") translate([0, 0, -z_top]) bezel_inlay();
else if (part == "assembly") { shells(); faceplate(); ghosts(); key_ghosts(); }
else if (part == "assembly_back") { color(C_DEVICE) top_shell(); ghosts(); }
else if (part == "exploded") {
    color(C_DEVICE) bottom();
    translate([0, 0, 25]) ghosts();
    translate([0, 0, 55]) key_ghosts();
    translate([0, 0, 85]) { color(C_DEVICE) top_shell(); faceplate(); }
}
// What two things may not share, in their places (fit.py): nothing may be left. The board and the panel are drawn 0.02 smaller.
else if (part == "clash_halves") intersection() { bottom(); top_shell(); }
// leads.py: the back shell against each keep-out swept up (the board goes down into it), the front against it where it stands
else if (part == "clash_leads") union() { intersection() { bottom(); lead_keepout(keep); } intersection() { top_shell(); intersection() { lead_keepout(keep); zband(0, z_bb); } } }
else if (part == "clash_inside") intersection() { union() { bottom(); top_shell(); } fit_inside(); }
else if (part == "clash_keys") intersection() { union() { top_shell(); cable_box(); } union() for (z = [0, -travel]) translate([0, 0, z]) each_key() translate([0, 0, z_seat]) key_top($r, $c); }
else if (part == "shells") { bottom(); translate([0, 0, 0.5]) top_shell(); }   // shells.py
else if (part == "zone") m_post_zone();
else if (part == "nut_test") nut_test();
else if (part == "trap_test") trap_test();
else if (part == "grip_test") grip_test();
else if (part == "seat_test") seat_test();
else if (part != "none") assert(false, "unknown part");   // "none": a file that includes this one draws its own
