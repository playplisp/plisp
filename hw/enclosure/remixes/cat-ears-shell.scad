// status: draft
// cat-ears-shell.scad - remix of the p'lisp calc shell (calc.scad, by @plisp) with two anime cat ears on its top edge
// (CADR-0196 decision 5). The ears stand on the straight part of the top edge, clear of the USB-C opening at top centre, and go
// through the case's full thickness: each shell carries its own half of each ear, so the two halves still close on the same line.
// part = "bottom" (the back shell, to print) or "top" (the front shell, face down, to print), "assembly" (to look at).
include <../calc.scad>
include <ears.scad>
part = "assembly";
unit = "SH";

ear_x = [16, board_w - 16];          // board x of each ear's centre; the plug's opening is at usb_x +- plug_w / 2
ear_sink = wall;                     // how far each ear goes down into the top wall, so it fuses with it
inner_d = 0.6;                       // how deep the inner ear is cut into the front face
assert(ear_x[0] + ear_base / 2 < usb_x - plug_w / 2 - 2 && ear_x[1] - ear_base / 2 > usb_x + plug_w / 2 + 2, "an ear is over the USB-C opening");
assert(ear_x[0] - ear_base / 2 > ox + corner_r, "an ear is on the rounded corner");

module ears_3d(a, b) for (k = [0, 1]) translate([ear_x[k], y_top - ear_sink, a]) linear_extrude(b - a) ear_2d(lean = (2 * k - 1) * ear_lean);
module inner_cut() for (k = [0, 1]) translate([ear_x[k], y_top - ear_sink, z_top - inner_d]) linear_extrude(inner_d + 1) ear_inner_2d(lean = (2 * k - 1) * ear_lean);
module ear_back() ears_3d(0, z_split);
module ear_front() difference() { ears_3d(z_split, z_top); inner_cut(); }

if (part == "bottom") union() { bottom(); ear_back(); }
else if (part == "top") translate([0, 0, z_top]) mirror([0, 0, 1]) mirror([1, 0, 0]) union() { top_shell(); ear_front(); }
else if (part == "assembly") { union() { bottom(); ear_back(); } translate([0, 0, 0.5]) union() { top_shell(); ear_front(); } }
