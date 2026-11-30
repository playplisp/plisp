// status: draft
// perfboard-calc.scad - two-part 3D-printable case for the perfboard handheld p'lisp calc
// (WS-HW, HWD1-T3, milestone HW-4). Parts list: docs/workstreams/WS-HW/parts/perfboard-calc.md.
//
// part = "top"      top shell, flipped for printing (outer face on the bed, no support needed
//                   except the window chamfer, which prints as a bridge-free taper)
// part = "bottom"   bottom shell, as modelled (back face on the bed, open side up)
// part = "keycaps"  26 caps on the 12.7 mm key grid, flange down, stems up (print as one plate of caps)
// part = "assembly" both shells in place plus ghost blocks (board, display, switches, caps, Pico, cell)
// part = "assembly_section"  assembly cut through key column 2 for previews only (no gate row);
//                   -D section_x=<x> or -D section_y=<y> moves the cut plane
// part = "assembly_back"     top shell + ghosts without the bottom shell, for back views (no gate row)
//
// Print notes: 0.2 mm layers, 3 perimeters, no support. Print "top" and "bottom" in separate jobs.
// M2.5 self-tapping screws go in from the back through the bottom shell.
// Coordinates: board lower-left corner = (0,0); X right, Y up (display end = top = +Y);
// Z = 0 at the back face of the case, +Z toward the front. All sizes in mm.
// No libraries, no text(): output is the same on every machine.

part = "assembly";
section_x = -1;   // part "assembly_section" only: cut plane X (keeps x < section_x);
                  // -1 = centre of key column 2.
section_y = -1;   // part "assembly_section" only: if >= 0, cut across Y instead (keeps y < section_y).
                  // -D section_y=95.5 cuts through the Pico centre line and shows the +X wall USB opening.

// ---------------------------------------------------------------- parameters
// Board: parts list PB1-08 (perfboard 80 x 120 mm), thickness 1.6 = standard FR4 (assumed).
board_w   = 80;
board_h   = 120;
board_t   = 1.6;
grid      = 2.54;             // perfboard hole grid (PB1-08)
// Case: brief (clearance 0.5 per side, wall 2.0, corner radius 3).
clr       = 0.5;
wall      = 2.0;
corner_r  = 3;
// Z stack, back to front.
floor_t     = 2.0;            // back wall thickness (assumed)
back_min    = 8;              // least clear depth behind the board (brief); the real depth is
                              // DERIVED below (back_cavity) from the Pico stack and the USB relief
back_force  = 0;              // set > 0 (with -D) only to test the asserts: overrides back_cavity
relief_wall_min = 1.0;        // least wall below the USB plug relief (review)
back_margin = 0.7;            // clearance added above the full Pico stack (review)
plate       = 1.6;            // front plate thickness (assumed)
// Key stack above the board front face (lane owner: printed key caps).
cap_flange_w = 8.0;  cap_flange_t = 1.0;   // cap flange (lane owner)
cap_stem_d   = 5.0;                        // cap stem diameter (lane owner)
cap_socket_d = 3.7;  cap_socket_depth = 0.3; // blind socket centring on the 3.5 plunger (review: 0.3)
key_travel   = 0.3;                        // key travel (assumed)
travel_extra = 0.15;                       // spare gap between flange and switch body at full press (review)
inner_margin = 0.2;                        // margin above the pressed flange (lane owner)
stem_above_up = 1.5;                       // stem top above the outer face, key up (lane owner)
// Split lip (alignment only, no snap fit).
lip_h = 1.0;  lip_t = 1.0;  lip_gap = 0.15;      // assumed
// Screw posts (M2.5 self-tapping; brief).
post_x = 4;   post_y = 4;     // post centres from the board corners (assumed: board holes at 4 mm)
post_d_bot  = 6.4;
post_d_top  = 6.0;
pilot_d     = 2.0;            // pilot hole in top posts (brief)
clear_d     = 2.8;            // clearance hole in bottom posts (brief)
head_d      = 5.0;            // head recess diameter (assumed, M2.5 pan head about 4.5)
head_depth  = 1.5;            // head recess depth (assumed)
ledge_w     = 2.0;            // board ledge width beyond the board-clearance gap (assumed)
ledge_t     = 1.5;            // ledge thickness (assumed)
// Display: parts list section 7, PB1-02 column (Newhaven NHD-C12864FA-RN-FTW-3V).
panel_w = 56.0;  panel_h = 39.0;  panel_t = 2.0;
view_w  = 50.0;  view_h  = 25.0;                 // viewing area (window)
view_dx = 3.0;   view_dy = 2.0;                  // viewing area top-left from the panel top-left
panel_top_margin = 3.0;       // panel top edge to board top edge (assumed)
panel_standoff = 2.3;         // panel back face above the board front: the builder puts a foam or
                              // tape pad of this thickness under the glass (lane owner)
rib_overlap  = 1.2;           // side/top ribs reach this far below the glass front (review: >= 1.0)
pad_gap      = 0.2;           // z-stop pads end this far above the glass front (review)
pad_w = 3.0;  pad_top_h = 1.6;  pad_bot_h = 4.0;   // z-stop pad sizes inside the outline (assumed)
frame_rib_t  = 1.2;           // locating rib thickness (assumed)
pocket_clr   = 0.3;           // rib side clearance to the panel outline (brief)
window_chamfer = 0.6;         // outward chamfer on the window (assumed)
// Keys: brief and parts list PB1-06 (6 x 6 mm tactile, 4.3 mm overall).
sw_size   = 6;
sw_body   = 3.5;              // body height (brief)
sw_total  = 4.3;              // body + plunger (brief, PB1-06)
key_pitch = 5 * grid;         // 12.7 (brief)
key_hole_d = 5.4;             // cap stem 5.0 + clearance (lane owner)
key_gap   = 6;               // display panel bottom to key field top (brief)
row_keys  = [6, 5, 5, 5, 5];  // keys per row, columns from 0 (CONTRACTS layout, brief)
// Back parts.
// The Pico lies ACROSS the board (long axis along X) with its USB end at the +X side: the RIGHT
// side as seen from the FRONT of the case (the LEFT wall when you look at the back, which is
// mirrored in X). Reason: the display pin slot and the capacitors need the area behind them.
pico_l = 51;  pico_w = 21;                       // brief (the old 3.6 mm height is now pico_pcb + usb_conn_h)
pico_yc = 95.5;               // Pico centre line in Y (HWD1-T5: Pico y 85 to 106)
pico_end_inset = 1.0;         // Pico PCB USB end, inside the board's right edge (assumed)
pico_usb_over = 1.3;          // connector overhang past the PCB end (assumed)
header_w      = 2.54;         // width of one header-plastic row along a long Pico edge (1 pitch; assumed)
header_clr    = 0.3;          // least clearance between header/SHIM volume and ledge or pillars (T5 review)
notch_x_back  = 3;            // ledge notch starts this far inside the Pico USB end (T5 review)
notch_y_pad   = 1;            // ledge notch extends this far beyond each long Pico edge (T5 review)
plug_reach_max = 0.5;         // socket front must come within this of the inner wall face (T5 review)
// Display pin slot in the board (pins bent to the back) and the capacitor strip behind it.
// Source: assembly guide, from the Newhaven datasheet page 3. Frame: board lower-left = (0,0),
// seen from the FRONT, Y up.
disp_slot_x0 = 20.5;  disp_slot_x1 = 59.5;  disp_slot_y0 = 73;  disp_slot_y1 = 75.5;
cap_strip_x0 = 20.5;  cap_strip_x1 = 59.5;  cap_strip_y0 = 76;  cap_strip_y1 = 84;
cap_strip_h  = 5;             // tall capacitors on the back (10 capacitors; assembly guide)
pico_slot_gap = 8;            // least gap from the slot top (disp_slot_y1) to the Pico edge (T5)
// Pico stack on the back of the board, front to back (z falls toward the floor). The Pico
// components and its micro-USB socket face the floor. All four are MEASURE-ON-REAL-PARTS.
pico_standoff = 2.5;          // gap board back face to Pico PCB: header plastic (0 if soldered flat)
pico_pcb      = 1.0;          // Pico PCB thickness
usb_conn_h    = 2.8;          // micro-B socket body height, on the Pico component side
usb_conn_w    = 7.5;          // micro-B socket body width
shim          = true;         // Pimoroni LiPo SHIM fitted (planned: order tier 2b)
shim_h        = 2.5;          // ASSUMED: SHIM PCB + parts + JST socket. It solders to the back
                              // (parts-free side) of the Pico, so it sits between the Pico and the
                              // perfboard and ADDS to the standoff
shim_l        = 20;           // ASSUMED: SHIM length along the Pico (ghost only)
back_clear_min = 0.5;         // least clearance between the Pico stack and the floor
usb_in_w = 9;  usb_in_h = 4.5;      // inner cut (brief)
usb_out_w = 11; usb_out_h = 7;      // plug overmould recess (brief)
cell_l = 36;  cell_w = 29;  cell_h = 5;          // Adafruit 1578 (brief)
key_leg_dx = 3.25;  key_leg_dy = 2.25;   // switch legs on the back: half the leg spacing 6.5 x 4.5 (parts file PB1-06)
cell_gap_y = 2.5;           // gap between the capacitor strip bottom edge and the cell (assumed)
cell_clr = 0.4;  rib_t = 1.2;  rib_h = 2.5;      // retaining ribs (assumed)
// Thumbwheel slot (placeholder until the real wheel sample is measured).
wheel_w = 14;  wheel_h = 4;   // brief
wheel_below = 30;             // slot centre below the top of the key field (brief)
wheel_z_above_board = 3.0;    // slot centre above the board top face (assumed; was 2.5, which left
                              // only 0.5 mm of top shell wall below the slot)
wall_clear_min = 1.0;         // least wall above and below an opening in a side wall (T5)
// Speaker grille (optional).
speaker = true;
grille_w = 15;  grille_l = 25;  grille_y0 = 5;  grille_slots = 5;  grille_slot_w = 1.6;
// Lanyard tab.
tab_w = 12;  tab_l = 9;  tab_t = 2.4;  lanyard_d = 3;   // assumed except hole (brief)

// ---------------------------------------------------------------- derived
eff_standoff = pico_standoff + (shim ? shim_h : 0);   // board back face to Pico PCB
pico_stack = eff_standoff + pico_pcb + usb_conn_h;    // board back face to the lowest Pico part
usb_off = eff_standoff + pico_pcb + usb_conn_h / 2;   // board back face to USB socket centre
back_auto = max(back_min, pico_stack + back_margin,
                usb_off + usb_out_h / 2 + relief_wall_min - floor_t);
back_cavity = back_force > 0 ? back_force : back_auto;   // clear depth behind the board
z_bb    = floor_t + back_cavity;         // board back face
z_bt    = z_bb + board_t;                // board front face
z_split = z_bt;                          // the shells meet here
z_plunger = z_bt + sw_total;             // plunger tip (key up)
z_seat  = z_plunger - cap_socket_depth;  // flange underside, cap seated on the plunger
z_flange_top = z_seat + cap_flange_t;    // cap flange top (key up)
z_inner = z_flange_top + key_travel + inner_margin;   // inner face of the front plate
z_top   = z_inner + plate;               // outer front face
cap_stem_len = (z_top + stem_above_up) - z_flange_top;   // stem top 1.5 above outer face, key up
cap_h   = cap_flange_t + cap_stem_len;
panel_z0  = z_bt + panel_standoff;       // display back face
panel_ztop = panel_z0 + panel_t;         // display glass front face
rib_zlo = panel_ztop - rib_overlap;      // side/top ribs reach down to here (below the glass front)
pad_zlo = panel_ztop + pad_gap;          // z-stop pads end here (above the glass front)
pico_z_top = z_bb - eff_standoff;        // Pico PCB face toward the board
pico_z_bot = pico_z_top - pico_pcb;      // Pico PCB face toward the floor (components below it)
usb_z   = pico_z_bot - usb_conn_h / 2;   // micro-USB socket centre height
ccx     = board_w / 2;                   // centre line in X
panel_x0 = ccx - panel_w / 2;
panel_ytop = board_h - panel_top_margin;
panel_ybot = panel_ytop - panel_h;
key_w_field = (row_keys[0] - 1) * key_pitch + sw_size;
key_h_field = (len(row_keys) - 1) * key_pitch + sw_size;
key_ytop = panel_ybot - key_gap;         // top edge of the key field
key_x0   = ccx - (row_keys[0] - 1) * key_pitch / 2;   // centre of column 0
key_y0   = key_ytop - sw_size / 2;       // centre of row 0
wheel_y  = key_ytop - wheel_below;
wheel_z  = z_bt + wheel_z_above_board;
key_leg_y0 = key_y0 - key_leg_dy;        // row-0 switch leg zone on the back of the board
key_leg_y1 = key_y0 + key_leg_dy;
key_leg_x0 = key_x0 - key_leg_dx;
key_leg_x1 = key_x0 + (row_keys[0] - 1) * key_pitch + key_leg_dx;
pico_x1  = board_w - pico_end_inset;     // Pico PCB USB end
pico_x0  = pico_x1 - pico_l;
pico_y0  = pico_yc - pico_w / 2;
pico_y1  = pico_yc + pico_w / 2;
shim_x0  = pico_x1 - shim_l;             // SHIM at the Pico USB end
ledge_notch_x0 = pico_x1 - notch_x_back; // notch in the board ledge for the header plastic / SHIM
ledge_notch_y0 = pico_y0 - notch_y_pad;
ledge_notch_y1 = pico_y1 + notch_y_pad;
ledge_x0 = board_w - ledge_w;            // the right-hand ledge strip spans x ledge_x0 .. board_w + clr
cell_y_top = cap_strip_y0 - cell_gap_y;  // the cell lies below the capacitor strip, hence below the Pico
cell_yc  = cell_y_top - cell_w / 2;
cell_rib_ytop = cell_y_top + cell_clr + rib_t;
cell_rib_xl = ccx - cell_l / 2 - cell_clr - rib_t;
cell_rib_xr = ccx + cell_l / 2 + cell_clr + rib_t;
posts = [[post_x, post_y], [board_w - post_x, post_y],
         [post_x, board_h - post_y], [board_w - post_x, board_h - post_y]];

// ---------------------------------------------------------------- check helpers
// Distance from point (cx,cy) to the rectangle [x0,x1] x [y0,y1] (0 inside).
function rc_dist(x0, y0, x1, y1, cx, cy) = norm([max(x0 - cx, 0, cx - x1), max(y0 - cy, 0, cy - y1)]);
function rects_overlap(ax0, ax1, ay0, ay1, bx0, bx1, by0, by1) =
    ax0 < bx1 && bx0 < ax1 && ay0 < by1 && by0 < ay1;

// ---------------------------------------------------------------- checks
module check() {
    assert(key_w_field + 2 * 2 <= board_w, "key field is wider than the board");
    assert(panel_top_margin + panel_h + key_gap + key_h_field <= board_h,
           "display + gap + key field do not fit the board height");
    assert(view_dx >= 0 && view_dy >= 0 && view_dx + view_w <= panel_w
           && view_dy + view_h <= panel_h, "window is outside the panel outline");
    assert(pico_yc - usb_out_w / 2 >= corner_r + 1 && pico_yc + usb_out_w / 2 <= board_h - (corner_r + 1),
           "USB plug relief is not inside the straight part of the right side wall");
    assert(usb_z - usb_out_h / 2 >= relief_wall_min - 1e-6, "USB plug relief leaves too little wall below it");
    assert((z_split - lip_h) - (usb_z + usb_out_h / 2) >= wall_clear_min - 1e-6,
           "USB plug relief has less than 1 mm of bottom shell wall above it (lip seat)");
    assert(usb_in_h >= usb_conn_h && usb_in_w >= usb_conn_w, "inner USB cut is smaller than the socket");
    assert(usb_out_h > usb_in_h && usb_out_w > usb_in_w, "plug relief is smaller than the inner cut");
    assert(pico_x1 + pico_usb_over <= board_w + clr, "USB connector pokes into the right wall");
    assert((board_w + clr) - (pico_x1 + pico_usb_over) <= plug_reach_max + 1e-6,
           "USB socket front is more than 0.5 mm from the inner wall face (the plug cannot reach it)");
    // Header plastic rows + SHIM (z board back face down to the Pico PCB) vs the ledge. The ledge strip
    // is x ledge_x0 .. board_w + clr; the notch removes x >= ledge_notch_x0 inside its y range.
    assert(ledge_notch_y0 <= pico_y0 - header_clr && ledge_notch_y1 >= pico_y1 + header_clr,
           "ledge notch does not cover the Pico header rows in Y");
    assert(ledge_notch_x0 <= ledge_x0 || pico_x1 + header_clr <= ledge_x0,
           "ledge strip is left under the header plastic / SHIM at the USB end");
    assert(ledge_notch_y1 - ledge_notch_y0 <= 30, "ledge notch is too long: the board would lose its support");
    assert(rc_dist(pico_x0 - header_clr, pico_y0 - header_clr, pico_x1 + header_clr, pico_y1 + header_clr,
                   board_w - post_x, board_h - post_y) >= post_d_bot / 2
           && rc_dist(pico_x0 - header_clr, pico_y0 - header_clr, pico_x1 + header_clr, pico_y1 + header_clr,
                      board_w - post_x, post_y) >= post_d_bot / 2,
           "header/SHIM volume touches a right-hand screw post pillar");
    assert(pico_x0 >= 0 && pico_y1 <= board_h, "Pico is off the board");
    assert(pico_y0 - disp_slot_y1 >= pico_slot_gap - 1e-6, "Pico is too close to the display pin slot");
    assert(rc_dist(pico_x0, pico_y0, pico_x1, pico_y1, post_x, post_y) >= post_d_bot / 2 + 0.5
           && rc_dist(pico_x0, pico_y0, pico_x1, pico_y1, board_w - post_x, post_y) >= post_d_bot / 2 + 0.5
           && rc_dist(pico_x0, pico_y0, pico_x1, pico_y1, post_x, board_h - post_y) >= post_d_bot / 2 + 0.5
           && rc_dist(pico_x0, pico_y0, pico_x1, pico_y1, board_w - post_x, board_h - post_y) >= post_d_bot / 2 + 0.5,
           "Pico is closer than 0.5 mm to a screw post pillar");
    assert(abs(wheel_y - pico_yc) - wheel_w / 2 - usb_out_w / 2 >= 5, "USB relief and wheel slot are less than 5 mm apart in Y");
    assert(cell_rib_ytop <= pico_y0, "the cell pocket must lie below the Pico in Y");
    assert(pico_y0 > key_leg_y1, "Pico is over the row-0 switch legs on the back");
    assert(cap_strip_y0 - key_leg_y1 >= 1.0, "capacitor strip touches the row-0 switch leg zone");
    assert(!rects_overlap(cap_strip_x0, cap_strip_x1, cap_strip_y0, cap_strip_y1, pico_x0, pico_x1, pico_y0, pico_y1),
           "capacitor strip overlaps the Pico");
    assert(!rects_overlap(cap_strip_x0, cap_strip_x1, cap_strip_y0, cap_strip_y1,
                          cell_rib_xl, cell_rib_xr, cell_rib_ytop - (cell_w + 2 * (cell_clr + rib_t)), cell_rib_ytop),
           "capacitor strip overlaps the cell pocket ribs");
    assert(rc_dist(cap_strip_x0, cap_strip_y0, cap_strip_x1, cap_strip_y1, post_x, board_h - post_y) >= post_d_bot / 2
           && rc_dist(cap_strip_x0, cap_strip_y0, cap_strip_x1, cap_strip_y1, board_w - post_x, board_h - post_y) >= post_d_bot / 2
           && rc_dist(cap_strip_x0, cap_strip_y0, cap_strip_x1, cap_strip_y1, post_x, post_y) >= post_d_bot / 2
           && rc_dist(cap_strip_x0, cap_strip_y0, cap_strip_x1, cap_strip_y1, board_w - post_x, post_y) >= post_d_bot / 2,
           "capacitor strip touches a screw post");
    assert(cap_strip_y0 > disp_slot_y1 && cap_strip_y1 < pico_y0, "capacitor strip is not between the slot and the Pico");
    assert(back_cavity >= cap_strip_h + 0.5, "back cavity is too shallow for the capacitors");
    assert(pico_y0 > grille_y0 + grille_l, "Pico is over the speaker grille");
    assert(back_cavity - pico_stack >= back_clear_min - 1e-6, "Pico stack (standoff + SHIM + PCB + socket) leaves too little clearance");
    assert(back_cavity - cell_h >= back_clear_min, "back cavity is too shallow for the cell");
    assert(back_cavity >= back_min, "back cavity is below the 8 mm minimum");
    assert(pico_z_bot - usb_conn_h >= floor_t, "Pico socket touches the floor");
    assert(abs(z_seat - (z_bt + 4.0)) < 1e-6, "seated flange underside must be board front + 4.0");
    assert(z_seat - (z_bt + sw_body) >= key_travel + travel_extra - 1e-6, "cap bottoms out on the switch body");
    assert(cell_y_top - cell_w > grille_y0 + grille_l, "cell overlaps the speaker grille");
    assert(!speaker || grille_w <= board_w - 2 * (post_x + post_d_bot / 2),
           "grille hits the screw posts");
    assert(wheel_z - wheel_h / 2 - z_split >= wall_clear_min - 1e-6,
           "wheel slot has less than 1 mm of top shell wall below it");
    assert(z_top - (wheel_z + wheel_h / 2) >= wall_clear_min - 1e-6,
           "wheel slot has less than 1 mm of top shell wall above it");
    assert(wheel_y - wheel_w / 2 > 0 && wheel_y + wheel_w / 2 < board_h, "wheel slot is off the case");
    assert(key_ytop - key_h_field > post_y + post_d_bot / 2, "key field hits the bottom posts");
    assert(panel_x0 > post_x + post_d_top / 2, "display hits the top posts");
    assert(abs(z_plunger - (z_bt + 4.3)) < 1e-6, "plunger tip must be board front + 4.3");
    assert(abs(z_flange_top - (z_bt + 5.0)) < 1e-6, "flange top must be board front + 5.0");
    assert(abs(z_inner - (z_bt + 5.5)) < 1e-6, "plate inner face must be board front + 5.5");
    assert(abs(z_top - z_inner - 1.6) < 1e-6, "plate must be 1.6 thick");
    assert(abs(z_flange_top + cap_stem_len - (z_top + 1.5)) < 1e-6, "stem top must be 1.5 above the outer face");
    assert(z_flange_top - key_travel + cap_stem_len - z_top >= 1.2 - 1e-6, "pressed stem must stay 1.2 above the face");
    assert(cap_flange_w > key_hole_d && cap_stem_d < key_hole_d, "flange must retain, stem must clear the hole");
    assert(key_pitch - cap_flange_w > 1, "adjacent flanges touch");
    assert(cap_socket_d > 3.5 && cap_socket_depth < cap_flange_t, "cap socket does not fit the plunger");
    assert(key_ytop + (cap_flange_w - sw_size) / 2 < panel_ybot - pocket_clr - 1, "key flange hits the display ribs");
    assert(rib_zlo < panel_ztop - 1.0, "display ribs must reach more than 1.0 mm below the glass front");
    assert(rib_zlo > panel_z0, "display ribs reach below the panel back face");
    assert(pad_zlo > panel_ztop && pad_zlo < z_inner, "z-stop pads must end above the glass and below the plate");
    assert(view_dy - pad_top_h >= 0.2 && pad_w <= view_dx, "z-stop pads cover the viewing window");
    assert(panel_z0 > z_bt, "display is below the board front");
}
check();

// ---------------------------------------------------------------- helpers
module rr2d(x0, y0, w, h, r) {
    hull() for (x = [x0 + r, x0 + w - r], y = [y0 + r, y0 + h - r])
        translate([x, y]) circle(r = r, $fn = 32);
}
// Case outline offset by d from the board-clearance outline (d=0 inner, d=wall outer).
module shape(d) {
    rr2d(-clr - d, -clr - d, board_w + 2 * (clr + d), board_h + 2 * (clr + d), corner_r - wall + d);
}
module prism(d, z0, z1) {
    translate([0, 0, z0]) linear_extrude(height = z1 - z0) shape(d);
}
function key_pos() = [for (r = [0 : len(row_keys) - 1]) for (c = [0 : row_keys[r] - 1])
    [key_x0 + c * key_pitch, key_y0 - r * key_pitch]];

// ---------------------------------------------------------------- bottom shell
module cell_ribs() {
    ow = cell_l + 2 * (cell_clr + rib_t);  oh = cell_w + 2 * (cell_clr + rib_t);
    difference() {
        translate([ccx - ow / 2, cell_yc - oh / 2, floor_t - 0.01]) cube([ow, oh, rib_h]);
        translate([ccx - cell_l / 2 - cell_clr, cell_yc - cell_w / 2 - cell_clr, floor_t - 1])
            cube([cell_l + 2 * cell_clr, cell_w + 2 * cell_clr, rib_h + 2]);
        translate([ccx - (cell_l - 12) / 2, cell_yc - oh, floor_t - 1]) cube([cell_l - 12, 2 * oh, rib_h + 2]);
        translate([ccx - ow, cell_yc - (cell_w - 12) / 2, floor_t - 1]) cube([2 * ow, cell_w - 12, rib_h + 2]);
    }
}
module bottom_shell() {
    difference() {
        union() {
            difference() {
                prism(wall, 0, z_split);
                prism(0, floor_t, z_split + 1);
            }
            // board ledge. The Pico header plastic (pico_standoff tall, directly under the board back
            // face, along both long edges, reaching to about the PCB end) collides with the ledge at
            // the USB end, so the ledge has a NOTCH there; the board stays supported on both sides.
            difference() {
                translate([0, 0, z_bb - ledge_t]) linear_extrude(height = ledge_t)
                    difference() { shape(0.01); offset(delta = -(ledge_w + clr)) shape(0); }
                translate([ledge_notch_x0, ledge_notch_y0, z_bb - ledge_t - 1])
                    cube([board_w + clr + 1 - ledge_notch_x0, ledge_notch_y1 - ledge_notch_y0, ledge_t + 2]);
            }
            for (p = posts) translate([p[0], p[1], floor_t - 0.01])
                cylinder(d = post_d_bot, h = z_bb - floor_t + 0.01, $fn = 32);
            cell_ribs();
            // lanyard tab
            translate([0, 0, 0]) linear_extrude(height = tab_t) difference() {
                rr2d(-clr - wall, -clr - wall - tab_l, tab_w, tab_l + 6, 3);
                translate([-clr - wall + tab_w / 2, -clr - wall - tab_l / 2 - 0.5]) circle(d = lanyard_d, $fn = 24);
            }
        }
        // alignment lip seat: remove the inner half of the wall above the lip line
        prism(lip_t, z_split - lip_h, z_split + 1);
        // screw clearance and head recess
        for (p = posts) translate([p[0], p[1], 0]) {
            translate([0, 0, -1]) cylinder(d = clear_d, h = z_bb + 2, $fn = 24);
            translate([0, 0, -1]) cylinder(d = head_d, h = head_depth + 1, $fn = 24);
        }
        // USB opening in the RIGHT side wall (+X, right as seen from the front): inner part, then plug recess
        translate([board_w + clr - 0.1, pico_yc - usb_in_w / 2, usb_z - usb_in_h / 2])
            cube([wall / 2 + 0.2, usb_in_w, usb_in_h]);
        translate([board_w + clr + wall / 2, pico_yc - usb_out_w / 2, usb_z - usb_out_h / 2])
            cube([wall, usb_out_w, usb_out_h]);
        // speaker grille
        if (speaker) for (i = [0 : grille_slots - 1]) {
            sx = ccx + (i - (grille_slots - 1) / 2) * (grille_w / grille_slots);
            hull() for (y = [grille_y0 + grille_slot_w / 2, grille_y0 + grille_l - grille_slot_w / 2])
                translate([sx, y, -1]) cylinder(d = grille_slot_w, h = floor_t + 2, $fn = 16);
        }
    }
}

// ---------------------------------------------------------------- top shell
module window_cut() {
    wx = ccx - view_w / 2;
    wy = panel_ytop - view_dy - view_h;
    // view_dx is measured from the panel left edge: panel_x0 + view_dx
    vx = panel_x0 + view_dx;
    ch = window_chamfer;
    hull() {
        translate([vx, wy, z_inner - 1]) cube([view_w, view_h, plate - ch + 1]);
        translate([vx - ch, wy - ch, z_top - 0.01]) cube([view_w + 2 * ch, view_h + 2 * ch, 0.02]);
    }
    translate([vx, wy, z_top]) cube([view_w, view_h, 1]);
}
// Locating ribs on the inside of the plate: left, right and top of the panel outline, reaching
// rib_overlap below the glass front so they overlap the panel edge in z.
// The bottom edge (pin ledge, where wires solder) is left open.
module display_ribs() {
    x0 = panel_x0 - pocket_clr;  x1 = panel_x0 + panel_w + pocket_clr;
    y0 = panel_ybot;  y1 = panel_ytop + pocket_clr;
    h = z_inner - rib_zlo + 0.01;
    translate([x0 - frame_rib_t, y0, rib_zlo]) cube([frame_rib_t, y1 - y0 + frame_rib_t, h]);
    translate([x1, y0, rib_zlo]) cube([frame_rib_t, y1 - y0 + frame_rib_t, h]);
    translate([x0 - frame_rib_t, y1, rib_zlo]) cube([x1 - x0 + 2 * frame_rib_t, frame_rib_t, h]);
    // four z-stop pads inside the outline corners (outside the window); they end pad_gap above
    // the glass front, so the plate cannot press on the glass
    hp = z_inner - pad_zlo + 0.01;
    for (px = [panel_x0, panel_x0 + panel_w - pad_w]) {
        translate([px, panel_ytop - pad_top_h, pad_zlo]) cube([pad_w, pad_top_h, hp]);
        translate([px, panel_ybot, pad_zlo]) cube([pad_w, pad_bot_h, hp]);
    }
}
module top_shell() {
    difference() {
        union() {
            difference() {
                union() {
                    prism(wall, z_split, z_top);
                    difference() {
                        prism(lip_t - lip_gap, z_split - lip_h, z_split + 0.01);
                        prism(0, z_split - lip_h - 1, z_split + 1);
                    }
                }
                prism(0, z_split - lip_h - 1, z_inner);
            }
            for (p = posts) translate([p[0], p[1], z_bt])
                cylinder(d = post_d_top, h = z_inner - z_bt + 0.01, $fn = 32);
            display_ribs();
        }
        for (p = posts) translate([p[0], p[1], z_bt - 0.01])
            cylinder(d = pilot_d, h = z_inner - z_bt - 0.5, $fn = 20);
        for (k = key_pos()) translate([k[0], k[1], z_inner - 1])
            cylinder(d = key_hole_d, h = plate + 2, $fn = 24);
        window_cut();
        // thumbwheel slot in the right wall (PLACEHOLDER: size and height to be measured on the real wheel)
        translate([board_w - 0.5, wheel_y - wheel_w / 2, wheel_z - wheel_h / 2])
            cube([wall + clr + 1, wheel_w, wheel_h]);
    }
}

// ---------------------------------------------------------------- key caps
// One cap, flange underside at z=0, centred on the key. Print flange down, no support.
module cap() {
    difference() {
        union() {
            translate([-cap_flange_w / 2, -cap_flange_w / 2, 0]) cube([cap_flange_w, cap_flange_w, cap_flange_t]);
            cylinder(d = cap_stem_d, h = cap_h, $fn = 32);
        }
        translate([0, 0, -0.01]) cylinder(d = cap_socket_d, h = cap_socket_depth + 0.01, $fn = 24);
    }
}

// ---------------------------------------------------------------- ghosts (assembly only)
// sel picks one group (used by the section preview); "all" draws every ghost.
module ghosts(sel = "all", pcb_a = 0.6) {
    if (sel == "all" || sel == "board") color("green", 0.5) difference() {
        translate([0, 0, z_bb]) cube([board_w, board_h, board_t]);
        for (p = posts) translate([p[0], p[1], z_bb - 1]) cylinder(d = 2.7, h = board_t + 2, $fn = 20);
        // display pin slot
        translate([disp_slot_x0, disp_slot_y0, z_bb - 1])
            cube([disp_slot_x1 - disp_slot_x0, disp_slot_y1 - disp_slot_y0, board_t + 2]);
    }
    // capacitor strip on the back of the board (where the 10 capacitors go)
    if (sel == "all" || sel == "capstrip") color("gold", 0.6)
        translate([cap_strip_x0, cap_strip_y0, z_bb - cap_strip_h])
            cube([cap_strip_x1 - cap_strip_x0, cap_strip_y1 - cap_strip_y0, cap_strip_h]);
    if (sel == "all" || sel == "display") color("steelblue", 0.6) translate([panel_x0, panel_ybot, panel_z0])
        cube([panel_w, panel_h, panel_t]);
    if (sel == "all" || sel == "switches") color("silver", 0.7) for (k = key_pos()) translate([k[0], k[1], z_bt]) {
        translate([-sw_size / 2, -sw_size / 2, 0]) cube([sw_size, sw_size, sw_body]);
        cylinder(d = 3.5, h = sw_total, $fn = 20);
    }
    if (sel == "all" || sel == "caps") color("white", 0.8) for (k = key_pos()) translate([k[0], k[1], z_seat]) cap();
    // Pico on the back: PCB, then the micro-USB socket on its component side (facing the floor)
    if (sel == "all" || sel == "pico") {
        color("red", pcb_a) translate([pico_x0, pico_y0, pico_z_bot]) cube([pico_l, pico_w, pico_pcb]);
        // micro-USB socket at the +X end, centred on pico_yc
        color("darkred", 0.8) translate([pico_x1 - 4, pico_yc - usb_conn_w / 2, pico_z_bot - usb_conn_h])
            cube([4 + pico_usb_over, usb_conn_w, usb_conn_h]);
        // header plastic: one row along each long edge of the Pico, full length, directly under the board
        color("royalblue", 0.9) for (hy = [pico_y0, pico_y1 - header_w])
            translate([pico_x0, hy, z_bb - pico_standoff]) cube([pico_l, header_w, pico_standoff]);
        // SHIM between the perfboard and the Pico, at the USB end (it adds to the standoff)
        if (shim) color("purple", 0.6)
            translate([shim_x0, pico_y0, z_bb - pico_standoff - shim_h])
                cube([shim_l, pico_w, shim_h]);
    }
    if (sel == "all" || sel == "cell") color("orange", 0.6) translate([ccx - cell_l / 2, cell_yc - cell_w / 2, floor_t]) cube([cell_l, cell_w, cell_h]);
}
// Section preview: each group is cut with a cutter of its own colour so the cut faces stay legible.
module section_cut(c) {
    if (section_y >= 0) color(c) translate([-50, section_y, -5]) cube([250, 100, 50]);
    else color(c) translate([section_x < 0 ? key_x0 + 2 * key_pitch : section_x, -50, -5]) cube([100, 250, 50]);
}
module section_view() {
    difference() { bottom_shell(); section_cut("goldenrod"); }
    difference() { top_shell(); section_cut("tan"); }
    for (g = [["board", "green"], ["display", "steelblue"], ["switches", "gray"],
              ["caps", "white"], ["pico", "red"], ["cell", "orange"], ["capstrip", "gold"]])
        difference() { ghosts(g[0]); section_cut(g[1]); }
}

// ---------------------------------------------------------------- output
if (part == "top") {
    // print orientation: outer face on the bed
    translate([0, 0, z_top]) rotate([180, 0, 0]) translate([0, 0, 0]) top_shell();
} else if (part == "bottom") {
    bottom_shell();
} else if (part == "keycaps") {
    for (k = key_pos()) translate([k[0], k[1], 0]) cap();
} else if (part == "assembly") {
    full_assembly();
} else if (part == "assembly_section") {
    // preview only (no gate row): cut through the centre of key column 2 (key_x0 + 2 * key_pitch)
    // to show the cap / plate / switch stack
    section_view();
} else if (part == "assembly_back") {
    // preview only (no gate row): the bottom shell is hidden. For the natural "turn the case over"
    // back view use the camera rotation [180, 0, 180] (--camera=0,0,0,180,0,180,500); X is then mirrored.
    top_shell();
    ghosts("all", 0.1);
} else {
    assert(false, "part must be top, bottom, keycaps, assembly, assembly_section or assembly_back");
}
module full_assembly() {
    bottom_shell();
    top_shell();
    ghosts();
}
