// Fit coupons for the arm's two new joints (the maintainer, 2026-12-02: "the bracer needs an additional 2 degrees of freedom
// ... One to act like an elbow so that the alignment doesn't need to be mm perfect, and another to allow the pogo pin
// connection to rotate at the end of the arm. If the tolerances are such that the shoulder joint rotates easily and the
// elbow takes a small amount of force, the tester can make the line up once when they sit down"; "the friction fit
// might take a screw and wingnut"; "design both ways I don't have the screw and wingnut").
//
// The elbow is a lap joint: two flat bars, one on the other, a pin through both. The faces that rub are the bars' top
// and bottom faces, flat on the printer (docs/workstreams/WS-FK/fdm-joints.md §2 rule 1).
//   Printed elbow: a printed snap pin. Its hex head sits in a pocket in the upper bar, so it turns with that bar; the
//     forearm turns on it with friction. Three forearms, holes 5.9, 6.1 and 6.3 mm for the 6.0 mm pin: try each, keep
//     the one that takes a firm push to move and stays where it is put.
//   Bolted elbow: an M3 x 20 hex bolt (its head in the same kind of pocket), a spring washer, a flat washer and an M3
//     wing nut on top. Turn the wing nut to set the friction.
// The wrist lets the pin head turn about the forearm's long axis, so the pins sit square on the pads: the head's round
// stem snaps through a bore in the forearm's end and turns freely in it; the pins' wires go through the stem.
//
// Everything prints flat with no support. part = "upper" | "pin" | "fore" (with hole) | "upper_bolt" | "fore_bolt" |
// "wrist" | "head", or a whole plate: "printed_set" | "bolt_set" | "wrist_set" | "all"
//   openscad -D 'part="fore"' -D hole=6.1 -o fore.stl hw/factory/test-cradle/elbow-coupon.scad

part = "all";
hole = 6.1;          // the forearm's elbow hole, for the printed pin
$fn = 48;

bar = [14, 50, 6];   // width, length, thickness of each bar
lap_d = 22;          // the round end where the bars lap
pin_d = 6.0; pin_flat = 0.9;   // the pin, printed on its side with 0.9 mm flats top and bottom (the round meets them at 45 degrees)
hex = 7.0;           // the pin's head across flats (pocket 7.3)
hex_t = 3;
m3 = [3.4, 5.5, 2.4];  // the bolt: clearance hole, hex head across flats, head height (DIN 933 M3)

module bar_shape(len) hull() { cylinder(d = lap_d, h = bar[2]); translate([-bar[0] / 2, 0, 0]) cube([bar[0], len, bar[2]]); }
module label(t) translate([0, bar[1] - 8, bar[2] - 0.6]) linear_extrude(1) text(t, size = 4, halign = "center", valign = "center", font = "Liberation Sans:style=Bold");

// The upper bar (on the shoulder's side): the pin's hex head drops into a pocket on its underside (open at the bed).
module upper(pocket = hex + 0.3, deep = hex_t + 0.2, through = pin_d + 0.4) difference() {
  bar_shape(bar[1]);
  translate([0, 0, -0.01]) cylinder(d = pocket / cos(30), h = deep, $fn = 6);
  translate([0, 0, -1]) cylinder(d = through, h = bar[2] + 2);
  translate([0, 0, -0.01]) cylinder(d1 = pocket / cos(30) + 1.2, d2 = pocket / cos(30), h = 0.8, $fn = 6);  // the pocket's mouth eased: no elephant's foot
  label("UP");
}

// A forearm: the friction hole. The label says its size.
module fore(h = hole, txt = undef) difference() {
  bar_shape(bar[1]);
  translate([0, 0, -1]) cylinder(d = h, h = bar[2] + 2);
  for (z = [-0.01, bar[2] - 0.5]) translate([0, 0, z]) cylinder(d1 = z < 0 ? h + 1 : h, d2 = z < 0 ? h : h + 1, h = z < 0 ? 0.7 : 0.51);
  label(txt == undef ? str(h) : txt);
}

// The printed pin, as it prints: on its side (axis along x), the flats on the bed and on top. Hex head, a 6.0 mm shank
// through both bars (12 mm), then two springy prongs with a 45-degree barb that clicks over the forearm's top.
pin_len = 2 * bar[2];   // the head sits in the upper bar's pocket, so the barb clicks over the forearm's top (was hex_t longer: 3 mm of play)
module pin() {
  slot = 1.8; prong = 8; barb = 0.6;
  intersection() {
    translate([0, 0, pin_d / 2 - pin_flat]) rotate([0, 90, 0]) difference() {
      union() {
        rotate([0, 0, 30]) cylinder(d = hex / cos(30), h = hex_t, $fn = 6);   // a flat on the bed
        cylinder(d = pin_d, h = pin_len + 0.3);
        translate([0, 0, pin_len + 0.3]) cylinder(d1 = pin_d + 2 * barb, d2 = pin_d - 1, h = 2.6);   // the barb
      }
      translate([-pin_d, -slot / 2, pin_len + 3 - prong]) cube([2 * pin_d, slot, prong + 1]);        // the slot between the prongs
    }
    translate([-1, -10, 0]) cube([40, 20, pin_d - 2 * pin_flat]);
  }
}

// The bolted pair: M3 clearance holes, a hex pocket for the bolt's head under the upper bar.
module upper_bolt() upper(pocket = m3[1] + 0.3, deep = m3[2] + 0.2, through = m3[0]);
module fore_bolt() difference() {
  fore(m3[0], "M3");
  translate([0, 0, bar[2] - 1]) cylinder(d = 7.4, h = 2);   // a seat for the flat washer
}

// The wrist. The forearm's end is a block with a bore along the bar (a teardrop, its point up, so it prints with no
// support); the head's stem turns in it, and its barb clicks over the block's far face.
wrist = [20, 14, 17];    // the block: width, length along the bar, height
bore = 10.4; stem_d = 9.8;
module wrist() difference() {
  union() {
    translate([-bar[0] / 2, 0, 0]) cube([bar[0], bar[1], bar[2]]);
    translate([-wrist[0] / 2, bar[1], 0]) cube([wrist[0], wrist[1], wrist[2]]);
  }
  translate([0, bar[1] - 1, wrist[2] / 2]) rotate([-90, 0, 0]) rotate([0, 0, 180]) linear_extrude(wrist[1] + 2)
    hull() { circle(d = bore); translate([0, bore / 2 / cos(45) - 0.01]) square(0.02, center = true); }
  translate([0, 20, bar[2] - 0.6]) linear_extrude(1) text("WRIST", size = 4, halign = "center", valign = "center", font = "Liberation Sans:style=Bold");
}
// The head: a plate (the pin block goes on it in the real arm), the stem standing up from it with a wire hole through.
module head() difference() {
  union() {
    translate([-14, -9, 0]) cube([28, 18, 4]);
    cylinder(d = stem_d, h = 4 + wrist[1] + 0.3);
    translate([0, 0, 4 + wrist[1] + 0.3]) cylinder(d1 = stem_d, d2 = stem_d + 1.2, h = 0.6);            // the barb, flaring at 45 degrees
    translate([0, 0, 4 + wrist[1] + 0.9]) cylinder(d1 = stem_d + 1.2, d2 = stem_d - 1.5, h = 2.4);
  }
  translate([0, 0, -1]) cylinder(d = 4, h = 40);                // the wires
  translate([-stem_d, -1, 4 + wrist[1] - 6]) cube([2 * stem_d, 2, 20]); // the slot that lets the barb spring in
}

if (part == "upper") upper();
if (part == "fore") fore();
if (part == "pin") pin();
if (part == "upper_bolt") upper_bolt();
if (part == "fore_bolt") fore_bolt();
if (part == "wrist") wrist();
if (part == "head") head();
if (part == "all") { printed_set(); translate([110, 0, 0]) bolt_set(); translate([170, 0, 0]) wrist_set(); }
// The plates, laid out to print in one go
module printed_set() { upper(); for (k = [0:2]) translate([26 * (k + 1), 0, 0]) fore([5.9, 6.1, 6.3][k]); for (k = [0:2]) translate([-10 + 22 * k, -26, 0]) pin(); }
module bolt_set() { upper_bolt(); translate([26, 0, 0]) fore_bolt(); }
module wrist_set() { wrist(); translate([36, 20, 0]) head(); }
if (part == "printed_set") printed_set();
if (part == "bolt_set") bolt_set();
if (part == "wrist_set") wrist_set();
