// Coupon (the maintainer, 2026-12-05: "I'm pretty sure (not 100% sure) that our 3d print hex nut and screw approach
// doesn't work with our current printers, their print settings, and the available hardware ... I think we need
// additional testing for this").
// nut-fit-coupon.scad - one small plate that measures every bought-hardware fit the rigs use, on our MK3S at our
// standard settings (prints.toml [defaults]). Each cell is labelled with its size in mm. Try the real part in each and
// keep the smallest cell it fits properly; the rig's model then takes that number.
//   Row 1, on a 4 mm plate (as the cradle's spine, spine_t = 4): M3 hex pockets 2.6 deep, across flats 5.6 to 6.2, each
//          over a 3.4 hole. A nut (DIN 934, 5.5 across flats) should drop in and not turn; a bolt head (DIN 933, the
//          same 5.5) the same. Note how much plastic is left under the nut (4 - 2.6 = 1.4 mm), as on the spine.
//   Row 2, on the same plate: M3 clearance holes 3.2, 3.4, 3.6 (the rigs use 3.4). The bolt should pass with no force.
//   Row 3, on a raised 9 mm block: heat-set insert holes, M3 3.8 to 4.4 (the rigs use 4.0 and 4.2) and M2.5 3.3 to 3.9
//          (the rigs use 3.6), each 7 deep. Only if inserts are bought (they are not on rig-parts.json yet).
// Everything opens upward as printed, so it needs no support.
part = "coupon";
$fn = 40;
plate = 4; block = 9; pitch = 11; margin = 5;
af = [5.6, 5.8, 6.0, 6.2];      // M3 nut / bolt head pockets, across flats
nut_d = 2.6;                    // as test-cradle.scad loc_nut()
clear = [3.2, 3.4, 3.6];        // M3 clearance holes
ins3 = [3.8, 4.0, 4.2, 4.4];    // M3 heat-set inserts
ins25 = [3.3, 3.6, 3.9];        // M2.5 heat-set inserts
W = margin * 2 + pitch * 4;     // the plate's width: four cells
rows = [8, 20, 33, 45];         // the rows' centres along y
D = 52;

module label(t, x, y, z) translate([x, y, z - 0.6]) linear_extrude(1) text(t, size = 2.6, halign = "center", valign = "center", font = "Liberation Sans:style=Bold");
function cx(i) = margin + pitch / 2 + i * pitch;

module coupon() difference() {
  union() {
    cube([W, D - 25, plate]);
    translate([0, D - 25, 0]) cube([W, 25, block]);
  }
  for (i = [0:len(af) - 1]) {
    translate([cx(i), rows[0], plate - nut_d]) rotate([0, 0, 30]) cylinder(d = af[i] / cos(30), h = nut_d + 1, $fn = 6);
    translate([cx(i), rows[0], -1]) cylinder(d = 3.4, h = plate + 2);
    label(str(af[i]), cx(i), rows[0] - 5.6, plate);
  }
  for (i = [0:len(clear) - 1]) {
    translate([cx(i), rows[1], -1]) cylinder(d = clear[i], h = plate + 2);
    label(str(clear[i]), cx(i), rows[1] - 4.4, plate);
  }
  label("M3", cx(3), rows[1], plate);
  for (i = [0:len(ins3) - 1]) {
    translate([cx(i), rows[2], block - 7]) cylinder(d = ins3[i], h = 8);
    label(str(ins3[i]), cx(i), rows[2] - 4.6, block);
  }
  for (i = [0:len(ins25) - 1]) {
    translate([cx(i), rows[3], block - 7]) cylinder(d = ins25[i], h = 8);
    label(str(ins25[i]), cx(i), rows[3] - 4.4, block);
  }
  label("M2.5", cx(3), rows[3], block);
}
if (part == "coupon") coupon();
