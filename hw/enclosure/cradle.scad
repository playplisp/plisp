// status: draft
// cradle.scad - a desk cradle for p'lisp calc (the maintainer, 2026-11-26): it holds the calc leaning back so the screen is easy to read,
// and five spring pins meet the five pads centred on the calc's bottom end (D+, GND, 5 V, GND, D-; CADR-0116). Printable on a
// 0.4 mm printer with no support. A study: where the pads sit on the board's bottom end is not decided (the routing lane proposes it).
//
// view = "view" (the cradle with a calc in it), "cradle" (to print), "cap" (the port's cap, to print), "halfcut", "end" and
// "end_close" (cuts, to look at).
// Frame: calc.scad's, then turned back by lean about the calc's lowest point.
include <calc.scad>
include <dock.scad>
part = "none";
unit = "CS";
view = "view";

lean = 18;                           // degrees back from upright
// The pins, the pads and the guide boss are dock.scad's (CADR-0218): the pads on the board's edge, the pins through the window.
contact_z = dock_z;
block = [16, 6, 10];                 // the five-pin spring block, straight (Adafruit 5413 class), ASSUMED until a part is measured
usbc = [14.2, 20.4, 5.0];            // Adafruit 4090 USB-C breakout, its page: 20.4 x 14.2 x 5.0
fit = 0.5;                           // room round the calc in the pocket
 t = 3;
y_low = y_flat - arc;                // the calc's lowest point, the middle of the curved bottom end
y_floor = y_low - fit;               // the pocket's floor at the middle, where the calc stands (drawn fit above it) and the boss stands

assert(abs(contact_z - z_top / 2) < 3, "the pads are off the flat of the end");

// In the calc's frame: the calc stands on y_low, z = 0 is its back.
module pocket_2d() offset(delta = fit) outer_2d();
module pads() dock_pads();
// The pins drawn against the calc as it is drawn, fit above the floor (seated, they go in pin_press).
module pins(press = pin_press - fit) dock_pins(y_floor, press);
pin_floor = 1.2;                     // the cradle between the block and the pocket's floor, which holds the pins
module pin_block() color("#111") translate([board_w / 2 - block[0] / 2, y_floor - pin_floor - block[2], contact_z - block[1] / 2]) cube(block);

// The cradle: a backed pedestal (the maintainer, 2026-11-26). Its footprint is a cat's head seen from above: a flat front with an ear at each
// front corner as a foot, the sides curving in to a round back. A dome rises from it and leans over to meet the calc's back; in front of
// the calc it stays low, under the bottom row of keys. Desk frame: x across, y back, z up; the calc's lowest point at (board_w / 2, 0, z0).
z0 = 9;                              // the calc's lowest point above the desk: room for the pin block and the wires under it
foot = [124, 98];                   // the footprint's width and depth
front_y = -24; dome_h = 96; dome_y = 24;   // the flat front; how high the dome is, and where its top is
ear_h = 3;               // the ear feet: how far they reach, how high
lip_z = 15;                          // the front stays this low, under the keys
// Hollow, to be filled with steel shot (or beans, or sand) for weight (the maintainer, 2026-11-26). The cavity's roof leans 45 degrees, so it
// prints with no support; pause the print (PrusaSlicer: "Add pause print" at hollow_close) and pour the fill in before the roof closes.
hollow = true; shell_t = 2.4; hollow_h = 72;
// A screw cap in the base (the maintainer, 2026-11-26): fill it after printing, empty it, or ship it empty. Coarse thread, made as a twisted
// lobe, which a 0.4 mm printer makes well standing up: the lobe moves out 2 pi port_lobe / port_pitch per mm of height, 0.94 here, so its
// underside leans 43 degrees, under the 45 a print allows. The cap sits 1 mm into the base, with a slot for a coin.
port = true; port_at = [64, 34]; port_d = 26; port_pitch = 6; port_len = 7; port_clr = 0.35; port_lobe = 0.9;
module turned() translate([board_w / 2, 0, z0]) rotate([90 - lean, 0, 0]) translate([-board_w / 2, -y_low, 0]) children();
module desk_cut() translate([-100, -100, -100]) cube([300, 300, 100]);
// The head: a flat front, then a curve that rounds to the back (a superellipse, rounder than a parabola).
head_p = 2.6;
function head(n = 64) = concat(
    [for (k = [0:n]) let (a = 180 * k / n, c = cos(a), sn = sin(a)) [board_w / 2 + foot[0] / 2 * sign(c) * pow(abs(c), 2 / head_p), front_y + foot[1] * pow(sn, 2 / head_p)]]);
module head_2d() offset(r = 5) offset(delta = -5) polygon(head());
// The ears: a rounded foot at each front corner, a little out past the front and the side.
module ears_2d() for (s = [-1, 1]) translate([board_w / 2 + s * (foot[0] / 2 - 4), front_y + 3]) rotate(s * -35) hull() { circle(r = 8); translate([0, -9]) circle(r = 4); }
// The dome: slices of the head that shrink toward the top, as an ellipse, toward (board_w / 2, dome_y), to a cap, not a point.
module dome() hull() for (k = [0:20]) let (z = dome_h * k / 20, f = 0.12 + 0.88 * sqrt(max(0, 1 - pow(z / dome_h, 2))))
    translate([board_w / 2, dome_y, z]) linear_extrude(0.01) scale([f, f]) translate([-board_w / 2, -dome_y]) head_2d();
// The cavity: the dome shrunk by shell_t, under a roof that leans 45 degrees, kept shell_t from the calc's pocket and from everything
// cut from below.
module dome_inner() hull() for (k = [0:20]) let (z = dome_h * k / 20, f = 0.12 + 0.88 * sqrt(max(0, 1 - pow(z / dome_h, 2))))
    translate([board_w / 2, dome_y, z]) linear_extrude(0.01) scale([f, f]) translate([-board_w / 2, -dome_y]) offset(delta = -shell_t - 1.5 * (1 - f) * 0) head_2d();
module roof45() translate([board_w / 2, dome_y, 0]) linear_extrude(hollow_h, scale = 0.001) translate([-board_w / 2, -dome_y]) offset(delta = -shell_t) head_2d();
module cut_below() {
    turned() translate([board_w / 2 - block[0] / 2 - 0.2, y_floor - pin_floor - block[2] - 30, contact_z - block[1] / 2 - 0.2]) cube([block[0] + 0.4, block[2] + 30, block[1] + 0.4]);
    translate([board_w / 2 - 5, -8, -0.01]) cube([10, front_y + foot[1] - 2 + 8, 4]);
    translate([board_w / 2 - usbc[0] / 2 - 0.3, front_y + foot[1] - usbc[1] - 1.5, -0.01]) cube([usbc[0] + 0.6, usbc[1] + 10, usbc[2] + 0.4]);
}
module cavity() difference() {
    intersection() { roof45(); scale([1, 1, 1]) translate([0, 0, 0]) offset_3d_dome(); }
    translate([-100, -100, -1]) cube([300, 300, shell_t + 1]);
    minkowski() { union() { turned() translate([0, 0, -fit]) linear_extrude(z_top + cap_above + 40) pocket_2d(); turned() translate([-100, -100, -200]) cube([0.01, 0.01, 0.01]); } sphere(shell_t, $fn = 8); }
    minkowski() { cut_below(); cube(2 * shell_t, center = true); }
    // in front of the calc, the low part stays solid
    difference() { translate([-100, -200, 0]) cube([300, 400, 100]); turned() translate([-100, -100, -200]) cube([300, 400, 200 - fit - shell_t]); }
}
// The dome less its skin: a hull of slices shrunk by shell_t and lowered by it.
module offset_3d_dome() hull() for (k = [0:20]) let (z = (dome_h - shell_t) * k / 20, f = 0.12 + 0.88 * sqrt(max(0, 1 - pow(z / (dome_h - shell_t), 2))))
    translate([board_w / 2, dome_y, z]) linear_extrude(0.01) scale([f, f]) translate([-board_w / 2, -dome_y]) offset(delta = -shell_t / max(f, 0.3)) head_2d();
module thread(d, len, e = port_lobe) linear_extrude(len, twist = -360 * len / port_pitch, convexity = 4) translate([e, 0]) circle(d = d - 2 * e, $fn = 64);
module port_hole() translate([port_at[0], port_at[1], -0.01]) { thread(port_d + 2 * port_clr, port_len + 3); cylinder(d = port_d + 4, h = 1.01); }
module port_boss() translate([port_at[0], port_at[1], 0]) cylinder(d = port_d + 2 * port_lobe + 2 * shell_t + 2, h = port_len + 1.5);
module cap() difference() {
    union() { cylinder(d = port_d + 3.6, h = 1); translate([0, 0, 1]) thread(port_d, port_len - 0.5); }
    translate([-port_d / 3, -0.6, -0.01]) cube([2 * port_d / 3, 1.2, 0.8]);   // a coin slot
}
// Two gentle tabs (the maintainer, 2026-11-26): up the face's rim beside the keys (the keys start 0.6 in from the board's edge), they seat
// the calc and stop it tipping forward out of the cradle. Rounded, and leaning back with the calc, so they print with no support.
tab_up = 18; tab_t = 3.2; tab_r = 1.6;
module front_tabs() turned() for (x = [ox - t / 2, board_w - ox + t / 2 - 2 * (ox + clr + wall) - 0]) hull() for (y = [y_low - 8, y_flat + tab_up], z = [z_top + fit + tab_r, z_top + fit + tab_t]) {
    xs = x < board_w / 2 ? ox - t + tab_r : W + ox + t - tab_r;
    xe = x < board_w / 2 ? keys_x0 - 0.8 - tab_r : keys_x1 + 0.8 + tab_r;
    for (xx = [xs, xe]) translate([xx, y, z]) sphere(r = tab_r, $fn = 20);
}
// The tabs go on after the calc's pocket is cut, or the pocket cuts away the part of them over the face.
// The guide boss (dock.scad) stands on the pocket's floor after the pocket is cut, and goes into the calc's contact window.
module cradle() union() { cradle_body(); difference() { front_tabs(); desk_cut(); } turned() dock_boss(y_floor); }
module cradle_body() difference() {
    union() {
        intersection() {
            dome();
            union() {
                turned() translate([-100, -100, -200]) cube([300, 400, 200 - fit - 0.01]);     // behind the calc's back
                translate([-100, -200, 0]) cube([300, 400, lip_z]);                          // and low in front of it
            }
        }
        linear_extrude(ear_h) ears_2d();
    }
    desk_cut();
    if (hollow) difference() { cavity(); if (port) port_boss(); }
    if (hollow && port) port_hole();
    // the calc's place: its outline, a little bigger, through its thickness and up out of the top
    turned() translate([0, 0, -fit]) linear_extrude(z_top + cap_above + 40) pocket_2d();
    turned() translate([0, y_low + 30, -fit]) linear_extrude(60) offset(delta = fit) square([board_w, 200]);   // nothing above the calc's middle
    // the pins' block from below; a channel for its wires to the USB-C board, whose port is at the back
    turned() {
        translate([board_w / 2 - block[0] / 2 - 0.2, y_floor - pin_floor - block[2] - 30, contact_z - block[1] / 2 - 0.2]) cube([block[0] + 0.4, block[2] + 30, block[1] + 0.4]);
        for (k = [0:dock_n - 1]) translate([dock_x(k), y_floor + boss[2] + 1, contact_z]) rotate([90, 0, 0]) cylinder(d = pin_d + 0.4, h = boss[2] + pin_floor + 2, $fn = 16);
    }
    translate([board_w / 2 - 5, -8, -0.01]) cube([10, front_y + foot[1] - 2 + 8, 4]);
    translate([board_w / 2 - usbc[0] / 2 - 0.3, front_y + foot[1] - usbc[1] - 1.5, -0.01]) cube([usbc[0] + 0.6, usbc[1] + 10, usbc[2] + 0.4]);
}
module calc_ghost() { shells(); faceplate(); key_ghosts(); pads(); }

if (view == "view") { color("#7FB0FF") cradle(); turned() { calc_ghost(); pins(); pin_block(); } }
if (view == "cradle") cradle();
if (view == "cavity") cavity();
if (view == "cap") cap();
if (view == "halfcut") intersection() { color("#7FB0FF") cradle(); translate([port_at[0], -100, -1]) cube([100, 300, 200]); }
if (view == "contact") intersection() {
    union() { color("#7FB0FF") cradle(); turned() { calc_ghost(); pins(); pin_block(); } }
    translate([board_w / 2 - 14, -100, -100]) cube([28, 300, 300]);
}
if (view == "end") { calc_ghost(); pins(); pin_block(); }
if (view == "end_close") intersection() { union() { calc_ghost(); pins(); pin_block(); } translate([board_w / 2 - 22, y_low - 14, -5]) cube([44, 26, 25]); }
