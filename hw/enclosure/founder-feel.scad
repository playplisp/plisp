// status: draft
// founder-feel.scad - a print to hold: the bare edition, the bare board with no shell, at its real size (the maintainer, 2026-11-28:
// "a flat backed, pcb bare edition board, with buttons and screen actual size ... Just a test print to feel it myself").
// The back is flat (whole = false): nothing below the board's back is drawn. whole = true adds the back as built (below). The wheels are their outline, ridges and all, as thick as the part,
// joined to the board. Each key switch (TS-1187A) has its four legs and a solder fillet on each pad, leaning on the switch's body.
// The board, the keys, the screen and the wheels all come from calc.scad and panel.scad. Where each switch is, and which way it
// turns, comes from the KiCad board: founder_feel.py reads it and passes sw. Without it, the keys of calc.scad, all turned 0.
include <calc.scad>
part = "none";
unit = "CS";
sw = [];                                    // [x, y, turn] for each switch, in calc.scad's frame (founder_feel.py)
show = "all";                               // or one colour's parts, for a viewer: "board", "switch", "solder", "screen"
// TS-1187A, the footprint's pads and legs (KiCad: SW_Push_1P1T_XKB_TS-1187A): pads 1.0 along x by 0.75 at (+-3, +-1.875); the
// legs leave the body at y +-1.6 to +-2.1 and reach x +-3.25.
sw_half = 2.55; pad = [1.0, 0.75]; pad_at = [3, 1.875]; leg_w = 0.5; leg_t = 0.2; leg_end = 3.25;
fil_h = 0.45;                               // how high a fillet climbs the leg's end and the body, ASSUMED from photos
z0 = z_bb;                                  // the board's back is the bed

module switch_fp() {
    if (show == "all" || show == "switch") switch_body();
    if (show == "all" || show == "solder") solder();
}
module switch_body() {
    color("#222") translate([-sw_half, -sw_half, 0]) cube([2 * sw_half, 2 * sw_half, sw_body]);
    color("#444") cylinder(d = 3.1, h = sw_total, $fn = 40);
}
module solder() {
    color("silver") for (sx = [-1, 1], sy = [-1, 1]) translate([sx > 0 ? sw_half - 0.1 : -leg_end, sy * pad_at[1] - leg_w / 2, 0]) cube([leg_end - sw_half + 0.1, leg_w, leg_t]);
    // the fillet: wets the whole pad, and surface tension draws it up the leg and against the body
    color("#ccc") for (sx = [-1, 1], sy = [-1, 1]) intersection() {
        hull() {
            translate([sx * pad_at[0], sy * pad_at[1], 0]) scale([pad[0] / 2 + 0.05, pad[1] / 2 + 0.05, 0.3]) sphere(r = 1, $fn = 32);   // a dome over the pad
            translate([sx * (sw_half + 0.05), sy * pad_at[1], 0]) scale([0.1, leg_w / 2 + 0.1, fil_h]) sphere(r = 1, $fn = 24);          // drawn up the body
        }
        translate([-5, -5, 0]) cube([10, 10, 2]);
    }
}
module switches() {
    if (len(sw) > 0) for (s = sw) translate([s[0], s[1], z_bt]) rotate(s[2]) switch_fp();
    else each_key() translate([0, 0, z_bt]) switch_fp();
}
// The Sharp module on its tape: one block from the board up to the glass. The image's window is a 0.3 mm step, to see it.
module screen() difference() {
    translate([panel_cx - panel_w / 2, panel_cy - panel_h / 2, z_bt]) cube([panel_w, panel_h, panel_gap + panel_t]);
    translate([board_w / 2 - win_w / 2, win_y - win_h / 2, z_bt + panel_gap + panel_t - 0.3]) cube([win_w, win_h, 1]);
}
// The wheels: their outline from the board's back to the dial's thickness; over the board, the board's top.
module wheels() for (s = [1, -1]) difference() {
    translate([dial_cx(s), wheel_y, z0]) linear_extrude(dial_t) projection() ridged_dial();
    translate([0, 0, z_bt]) linear_extrude(10) rr(board_w, board_h, board_r);
    translate([0, 0, z0 - 1]) linear_extrude(10) difference() { rr(board_w, board_h, board_r); board_2d(); }   // the board's holes stay holes
}
// No USB-C: a mid-mount port does not print (the maintainer, 2026-11-28). The board is whole where its cut and leg slots were.
module board_flat() union() { board_2d(); intersection() { rr(board_w, board_h, board_r); translate([usb_x - 10, board_h - 10]) square([20, 10]); } }
// show_wheels = false: the board to fit inside the case (the maintainer, 2026-12-07). The feel print's wheels lie on the board's face, 4 mm
// above the real dials (under the board, dial_z), so in the case they cut 1 mm into the front's wall; with the back flat on the
// bed the real dials cannot print, so the stand-in has none.
show_wheels = true;
module founder_feel() translate([0, 0, -z0]) {
    if (show == "all" || show == "board") { color("#5f3a99") translate([0, 0, z_bb]) linear_extrude(board_t) board_flat(); if (show_wheels) color("#5f3a99") wheels(); }
    switches();
    if (show == "all" || show == "screen") color([0.75, 0.8, 0.72]) screen();
}
// The whole unit (the maintainer, 2026-11-28: the feel print "proves the buttons are well spaced and the screen is a good size", so a
// whole one): the same front, and its back as built: the two wheel parts at their real size and place, the cell and the speaker
// stuck to the back, and the six stick-on feet. One piece, no split (halves warp and do not meet). lay: printed face down,
// turned this far from flat about y, so the face, the switches and the screen lean 45 degrees and need no support.
whole = false; lay = 135;
module back_parts() {
    color("silver") for (s = [1, -1]) translate([dial_cx(s), wheel_y, z_bb - body_h]) rotate(s > 0 ? 0 : 180) translate([-7.25, -body_w / 2]) cube([7.25 + body_out, body_w, body_h + eps]);
    color(C_WHEEL) for (s = [1, -1]) translate([dial_cx(s), wheel_y, dial_z - dial_t / 2]) {
        rotate(s > 0 ? 0 : 180) ridged_dial();
        cylinder(d = 3, h = z_bb - dial_z + dial_t / 2 + eps, $fn = 24);   // the part's axle, so the dial is joined
    }
    translate([cell_x, cell_y, z_bb - cell_h + eps]) cell_part();   // eps: into the board, not face to face
    translate([spk_x, spk_y, z_bb - spk_h + eps]) speaker_part();
    color("#333") for (f = feet_at) translate([f[0], f[1], z_bb - foot_h]) foot(eps);
}
module founder_whole() {
    color("#5f3a99") translate([0, 0, z_bb]) linear_extrude(board_t) board_flat();
    switches();
    color([0.75, 0.8, 0.72]) screen();
    back_parts();
}
if (whole) rotate([0, lay, 0]) founder_whole();
else founder_feel();
