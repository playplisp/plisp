// The level-stud joint coupons (docs/workstreams/WS-FK/fdm-joints.md §3; the maintainer, 2026-12-02: "They can be pyramids
// like on a studded belt"). Two flat pieces that print in minutes, each in the same orientation as the full part:
//   block - a slab of the base's block top with its two studs: square truncated pyramids, faces at 45 degrees, sides
//           along x and y (never turned 45), 16 mm and 12 mm at the base so it fits one way only
//   nest  - a slab of the nest's level underside with the two sockets, open at the bed: 0.3 mm room on each face,
//           0.6 mm over each tip. No chamfer at the mouths: the socket's own 47-degree wall already widens to the bed,
//           and a chamfer there leaves a ledge that needs support
// Put the nest on the block: it should drop onto the studs, centre itself on the slopes, and sit flat on the lands
// without rocking. Then the cradle's base and nest are redrawn with them (fdm-joints.md §3).
//   openscad -D 'part="block"' -o block.stl hw/factory/test-cradle/stud-coupon.scad   (block, nest, both)

part = "both";
face = 47;                             // the faces' slope from the bed: 45 in the rule, 2 more so the check passes them
stud_h = 4;
run = stud_h / tan(face);              // how far each face comes in over the stud's height
studs = [[-16, 16, 16 - 2 * run], [16, 12, 12 - 2 * run]];   // x, base width, top width
room = 0.3; over = 0.6;
slab = [64, 30];
block_t = 4; nest_t = 6.5;

module pyramid(b, t, h) hull() { translate([-b / 2, -b / 2, 0]) cube([b, b, 0.01]); translate([-t / 2, -t / 2, h - 0.01]) cube([t, t, 0.01]); }
module plate(t) translate([-slab[0] / 2, -slab[1] / 2, 0]) cube([slab[0], slab[1], t]);
module label(t, z) translate([0, -slab[1] / 2 + 4, z - 0.6]) linear_extrude(1) text(t, size = 4, halign = "center", valign = "center", font = "Liberation Sans:style=Bold");

module block() difference() {
  union() { plate(block_t); for (s = studs) translate([s[0], 0, block_t - 0.01]) pyramid(s[1], s[2], stud_h + 0.01); }
  label("BLOCK", block_t);
}
// As it prints: the sockets open at the bed (z = 0), the slab's top up.
module nest() {
  g = room / sin(face);   // 0.3 mm square to the face, measured across
  difference() {
    plate(nest_t);
    for (s = studs) translate([s[0], 0, -0.01]) {
      pyramid(s[1] + 2 * g, s[1] + 2 * g - 2 * (stud_h + over) / tan(face), stud_h + over + 0.01);
    }
    label("NEST", nest_t);
  }
}

if (part == "block") block();
if (part == "nest") nest();
if (part == "both") { block(); translate([0, 40, 0]) nest(); }
