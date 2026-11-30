// status: draft
// parts.scad - the bare unit (U-CALC-CS), one piece at a time, for the factory pack's renders (render.py).
// Every piece comes from calc.scad, so a change there changes the renders (and build.py --check goes red).
//   openscad -D 'piece="board"' -o board.stl parts.scad
// Pieces: board, ink_front, ink_back, ring, panel, switch_body, plunger, wheels, wheel_body, usb, cell, speaker, feet,
// and "z" (echo only: the heights render.py needs). Frame: calc.scad's (board lower-left = 0, seen from the front, mm).
include <../../enclosure/calc.scad>
unit = "CS";
part = "params";
piece = "z";

if (piece == "z") echo(PACKZ = [z_bb, z_bt, board_t, cell_h, spk_h, panel_gap, panel_t, sw_body, sw_total]);
else if (piece == "board") translate([0, 0, z_bb]) linear_extrude(board_t) board_2d();
else if (piece == "ink_front") translate([0, 0, z_bt]) linear_extrude(0.03) label_white();
else if (piece == "ink_back") translate([0, 0, z_bb - 0.03]) linear_extrude(0.03) label_back();
else if (piece == "ring") for (z = [z_bt, z_bb - 0.04]) translate([ring_at[0], ring_at[1], z]) linear_extrude(0.04) difference() { circle(d = ring_d); circle(d = ring_hole); }
else if (piece == "panel") translate([panel_cx - panel_w / 2, panel_cy - panel_h / 2, z_bt + panel_gap]) cube([panel_w, panel_h, panel_t]);
else if (piece == "switch_body") each_key() translate([-2.55, -2.55, z_bt]) cube([5.1, 5.1, sw_body]);
else if (piece == "plunger") each_key() translate([0, 0, z_bt]) cylinder(d = 3.1, h = sw_total);
else if (piece == "wheels") for (s = [1, -1]) translate([dial_cx(s), wheel_y, dial_z - dial_t / 2]) rotate(s > 0 ? 0 : 180) ridged_dial();
else if (piece == "wheel_body") for (s = [1, -1]) translate([dial_cx(s), wheel_y, z_bb - body_h]) rotate(s > 0 ? 0 : 180) translate([-7.25, -body_w / 2]) cube([7.25 + body_out, body_w, body_h]);
else if (piece == "usb") usb_port();
else if (piece == "cell") translate([cell_x, cell_y, z_bb - cell_h]) cell_part();
else if (piece == "speaker") translate([spk_x, spk_y, z_bb - spk_h]) speaker_part();
else if (piece == "feet") for (f = feet_at) translate([f[0], f[1], z_bb - 5.8]) cylinder(d1 = 5, d2 = 7, h = 5.8);
