// status: draft
// dummy.scad - a dummy p'lisp calc (the maintainer, 2026-11-27): the shell's outside, the keys and the wheels as one solid, to print in one
// go, back down, with no support. Made from calc.scad and shell.scad, so it follows every change to them; nothing inside. The grille
// slots go as deep as the back is thick, then close at 45 degrees; the USB-C and the two Qwiic openings are 1.2 mm pockets, their
// flat roofs short bridges held on three sides.
include <calc.scad>
part = "none";
unit = "CS";

module body() difference() {
    union() {
        m_outer();
        side_ridges();
        // the key tops, standing on the face as far as they stand out of it
        // the key "5" stands at its pressed height, travel lower, to feel the travel (the maintainer, 2026-11-27)
        each_key() translate([0, 0, z_top - 0.01 - ($r == 2 && $c == 1 ? travel : 0)]) {
            linear_extrude(cap_above - 0.5 + 0.01) key_2d($r);
            hull() { translate([0, 0, cap_above - 0.5]) linear_extrude(0.01) key_2d($r); translate([0, 0, cap_above - 0.01]) linear_extrude(0.01) key_2d($r, -0.4); }
        }
    }
    // the screen: a pocket as deep as the front's plate, open upward
    translate([board_w / 2 - win_w / 2, win_y - win_h / 2, z_in]) cube([win_w, win_h, plate + 1]);
    m_scoops();
    // the grille: each slot up through the back, then a 45-degree roof
    for (i = [-4:4]) translate([spk_x + i * 2.6, spk_y, -0.01]) hull() for (q = [-1, 1]) translate([0, q * (6.5 - abs(i) * 0.6), 0]) {
        cylinder(d = 1.4, h = floor_t, $fn = 20);
        cylinder(d1 = 1.4, d2 = 0.01, h = floor_t + 0.7, $fn = 20);
    }
    // USB-C in the top end and a Qwiic opening in each side, 1.2 mm deep, so they read
    translate([usb_x, y_top + 0.01, usb_z]) rotate([90, 0, 0]) linear_extrude(1.21) stadium(usb_w, usb_h);
    for (s = [1, -1]) translate([s > 0 ? ox - 0.01 : ox + W + 0.01, qwiic_y, z_bb - qwiic_h]) rotate([90, 0, s > 0 ? 90 : -90])
        linear_extrude(1.4) translate([-qwiic_w / 2, 0]) square([qwiic_w, qwiic_h]);
}
// the wheels' rims, out past the scoops, added after the scoops are cut. Under each, a 45-degree cone down into the solid body,
// so nothing hangs over the scoop.
module rims() for (s = [1, -1]) translate([dial_cx(s), wheel_y, dial_z - dial_t / 2]) intersection() {
    hull() {
        translate([0, 0, dial_t / 2]) cylinder(d = dial_d, h = dial_t / 2, $fn = 90);
        translate([0, 0, dial_t / 2 - dial_d / 2]) cylinder(d = 0.01, h = 0.01, $fn = 8);
    }
    translate([-50, -50, -(dial_z - dial_t / 2)]) cube([100, 100, 50]);   // not below the bed
}
module dummy() union() { body(); rims(); }
dummy();
