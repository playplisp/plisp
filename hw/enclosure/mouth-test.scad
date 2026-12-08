// status: printable
// mouth-test.scad - an M3 nut trap coupon (shell.scad's slot and floor) with a V mouth that turns a nut flat as it goes in.
include <calc.scad>
part = "none";
// The mouth test (the maintainer, 2026-12-07, after the grip test: "If the hexagon is not aligned (wide) it won't go in"; G0, no ribs,
// was best). A nut is 6.35 across its corners, so it enters a 5.8 slot only flat first. Each trap here has two guide walls out of the
// post, a V that narrows from vee_w to the slot at a half angle of 20, 30 or 45 degrees (V20, V30, V45): a turned nut's corner meets
// a slope and the push turns it flat. No grip ribs. As the grip test: M3, the case's slot and floor, printed as the front prints.
vee_w = 7.6;
module mouth_test() {
    pitch = 16; base = plate; w = nut_w + nut_slot_room; h = nut_slot_h; d = w / cos(30) + 2 * nut_wall; top = base + 0.6 + h + nut_floor;
    x0 = w / cos(30) / 2 + 0.2;   // the slot is straight from the hexagon's corner to x0, then the V opens
    assert(m3, "the mouth test is M3 only");
    angles = [20, 30, 45];
    for (k = [0:2]) let (a = angles[k], L = (vee_w - w) / 2 / tan(a), x1 = x0 + L + 0.8, gw = vee_w / 2 + 1.2)
        translate([k * pitch, 0, 0]) {
            difference() {
                union() {
                    translate([-pitch / 2, -9, 0]) cube([pitch, 18, base]);
                    cylinder(d = d, h = top, $fn = 64);
                    // the guide walls, as tall as the slot and its floor, out to x1 (along -y once turned)
                    rotate(-90) translate([0, -gw, 0]) cube([x1, 2 * gw, top]);
                }
                translate([0, 0, -eps]) cylinder(d = m_hole0, h = base + 0.6 + h + eps);
                translate([0, 0, base + 0.6 + h + nut_skin]) cylinder(d = m_hole0, h = 10);
                translate([0, 0, base + 0.6]) rotate(-90) {
                    trap_slot(w, h, d / 2, 0.6, 0);
                    translate([0, -w / 2, 0]) cube([x0 + eps, w, h]);
                    hull() { translate([x0, -w / 2, 0]) cube([eps, w, h]); translate([x0 + L, -vee_w / 2, 0]) cube([eps, vee_w, h]); }
                    translate([x0 + L - eps, -vee_w / 2, 0]) cube([x1 - x0 - L + 1, vee_w, h]);
                }
                // the V's roof is open above the guide walls past the post, so no long bridge: the walls stop at the slot's top there
                translate([0, 0, base + 0.6 + h]) rotate(-90) translate([d / 2, -gw - 1, 0]) cube([x1, 2 * gw + 2, 10]);
            }
            translate([0, 7.5, base - eps]) linear_extrude(0.6) text(str("V", a), size = 2.4, font = FONT, halign = "center", valign = "center");
        }
}
mouth_test();
