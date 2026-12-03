// A fit coupon for the screwless arm pivot: two [ ] shapes, one inside the other (the maintainer, 2026-12-02: "remove that
// [metal rod] and have it be plastic on plastic ... bend the braces slightly, push, and they would snap into place with
// friction"; "we were trying to have no screws"; "I was assuming we would do whole arm spares, and the test is like two
// [ ] braces one inside the other").
//
// Two parts (docs/workstreams/WS-FK/fdm-joints.md §4):
//   frame - the outer [ ]: a base and two stiff walls, a cone detent in each wall's inner face
//   arm   - the inner [ ]: the arm's end with its two braces printed on, a cone bump on each brace's outer face
// Push the arm's end down between the walls: the bumps' flanks squeeze the braces in, and they spring out into the
// detents. Cone in cone (100 degrees) keeps the pivot centred as it wears, and the braces' preload gives the friction.
// The braces are part of the arm: a worn arm is swapped whole.
//
// Both print with no support. The arm lies flat, so its braces bend along their layers. Sized for PLA (the maintainer,
// 2026-12-02: "we have no petg so make everything pla for now"): 1.6 mm braces, 26 mm to the bump, a 1.8 mm bump, so
// snapping in bends them under 1%; PLA's limit is about 2.5%. PETG prints the same file.
// The frame stands its walls up. The cones' axes lie level: 100 degrees keeps each
// underside 50 degrees from level.
//
//   openscad -D 'part="arm"' -o arm.stl hw/factory/test-cradle/arm-snap-coupon.scad   (frame, arm, all, v2)

part = "all";
$fn = 48;

cone = 100;          // the cones' included angle
bump_d = 6.6;        // the bump's base on the brace
bump_h = 1.8;        // its height, its tip cut flat
hole_d = 6.4;        // the detent's mouth: smaller than the bump, so the cones meet before the brace meets the wall
hole_h = (hole_d / 2) / tan(cone / 2);
gap = 20.4;          // between the frame's walls
preload = 0.65;      // each brace stands out this far beyond the wall at rest (v2's pick; v1 printed 0.2)
brace = [1.6, 30];   // the brace: thickness, length from the arm's end (sized for PLA: under 1% strain to snap in)
H = 8;               // the arm's thickness as printed
bump_y = 26;         // the bump's centre along the brace
wall = [5, 16, 20];  // the frame's wall: thickness, along the arm, height
axis_z = 13;         // the pivot's axis above the frame's base
base_t = 4;

module cone_solid(d, h, trunc) // along +x, its base at x = 0
  rotate([0, 90, 0]) cylinder(d1 = d, d2 = d - 2 * trunc * tan(cone / 2), h = trunc);

module arm(preload = preload, catch_h = 0) {
  w = gap + 2 * preload;
  difference() {
    union() {
      // the braces and the arm's end
      for (s = [-1, 1]) translate([s < 0 ? -w / 2 : w / 2 - brace[0], 0, 0]) hull() {
        cube([brace[0], brace[1] - 1, H]);
        translate([brace[0] / 2, brace[1] - 1, 0]) cylinder(d = brace[0], h = H);
      }
      translate([-w / 2, -6, 0]) cube([w, 6, H]);
      translate([-6, -18, 0]) cube([12, 12.01, H]);
      // the bumps
      for (s = [-1, 1]) translate([s * w / 2, bump_y, H / 2]) mirror([s < 0 ? 1 : 0, 0, 0]) cone_solid(bump_d, bump_h, bump_h);
      // v3: the shut catch, a smaller, steeper bump nearer the arm's end (catch_h = 0: none)
      if (catch_h > 0) for (s = [-1, 1]) translate([s * w / 2, bump_y - catch_r, H / 2]) mirror([s < 0 ? 1 : 0, 0, 0])
        rotate([0, 90, 0]) cylinder(d1 = catch_d, d2 = catch_d - 2 * catch_h * tan(catch_cone / 2), h = catch_h);
    }
    translate([0, -14.5, H - 0.6]) linear_extrude(1) text(catch_h > 0 ? str("C", catch_h) : preload == 0.65 ? "ARM" : str(preload), size = 3.5, halign = "center", valign = "center", font = "Liberation Sans:style=Bold");
  }
}

module frame(catch = false) {
  L = wall[1];
  y0 = catch ? -6 : 0;   // v3: the walls run 6 mm further, under the catch's path
  difference() {
    union() {
      translate([-gap / 2 - wall[0], y0, 0]) cube([gap + 2 * wall[0], L - y0, base_t]);
      for (s = [-1, 1]) translate([s < 0 ? -gap / 2 - wall[0] : gap / 2, y0, 0]) cube([wall[0], L - y0, wall[2]]);
    }
    // v3: the shut dimple, where the catch lands with the arm level (as in "fit")
    if (catch) for (s = [-1, 1]) translate([s * gap / 2, L / 2 - catch_r, axis_z]) mirror([s < 0 ? 1 : 0, 0, 0])
      translate([-0.01, 0, 0]) rotate([0, 90, 0]) cylinder(d1 = catch_d - 0.2 + 0.02, d2 = 0.02, h = (catch_d - 0.2) / 2 / tan(catch_cone / 2) + 0.01);
    // the detents
    for (s = [-1, 1]) translate([s * gap / 2, L / 2, axis_z]) mirror([s < 0 ? 1 : 0, 0, 0])
      translate([-0.01, 0, 0]) rotate([0, 90, 0]) cylinder(d1 = hole_d + 0.02, d2 = 0.02, h = hole_h + 0.01);
    // a lead-in down the inside of each wall's top edge: the braces start in the gap
    for (s = [-1, 1]) translate([s * gap / 2, y0 - 0.01, wall[2]]) rotate([-90, 0, 0])
      linear_extrude(L - y0 + 0.02) polygon([[-1.2, 0], [1.2, 0], [0, 1.2]]);
    translate([-gap / 2 + 0.5, 1.5, base_t - 0.6]) linear_extrude(1) text("FRAME", size = 3.5, font = "Liberation Sans:style=Bold");
  }
}

if (part == "frame") frame();
if (part == "arm") arm();
// v2 (the maintainer, 2026-12-02, first print: "it is very very loose so it's easy to move back and forth. The braces bent
// without breaking"): one frame and three arms with more preload, each labelled with it. Try each in the frame and keep
// the one that turns smoothly with no play. 0.65 bends the braces about 0.9%, still under 1%.
v2 = [0.35, 0.5, 0.65];
if (part == "v2") { frame(); for (k = [0:2]) translate([-34 + 34 * k, 42, 0]) arm(v2[k]); }
// v3 (the maintainer, 2026-12-03: "Printed catch, click to shut"): the arm clicks shut and stays shut against the pins' push
// (about 2.5 to 5 N [E]). A second bump on each brace, catch_r nearer the arm's end than the pivot, drops into a dimple
// in each wall when the arm is level; anywhere else it rides on the wall's face. Its flanks are steeper (120 degrees
// included) than the pivot's, so it holds harder than it turns. One frame and three arms, catch heights 0.4, 0.6, 0.8
// mm, each labelled "C" and its height: pick the one that clicks firmly and still lifts open with a thumb.
catch_r = 7;         // from the pivot's axis
catch_d = 3.4;       // the catch's base
catch_cone = 120;    // its included angle
v3 = [0.4, 0.6, 0.8];
ch = 0.6;            // part = "v3_arm": its catch height
if (part == "v3_frame") frame(true);
if (part == "v3_arm") arm(preload, ch);
if (part == "v3") { frame(true); for (k = [0:2]) translate([-34 + 34 * k, 48, 0]) arm(preload, v3[k]); }
if (part == "fit3") { color("#A63A32") frame(true); color("#1D1D20") translate([0, wall[1] / 2 - bump_y, axis_z - H / 2]) arm(preload, 0.6); }
if (part == "all") { frame(); translate([0, 50, 0]) arm(); }
if (part == "fit") { color("#A63A32") frame(); color("#1D1D20") translate([0, wall[1] / 2 - bump_y, axis_z - H / 2]) arm(); } // a look only
