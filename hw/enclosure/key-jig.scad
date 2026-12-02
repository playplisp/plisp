// status: printable
// key-jig.scad - a two-part tool to put the one-piece keypad into the printed front (the maintainer, 2026-12-02: "a two part tool where you
// place the faceplate into a recess that has negative space for the keys. You drop the keys in. Then you take a perfect fit tamp and
// push them in"). Sizes from calc.scad and keypad-web.scad, at the Library's printed fit (fdm_fit 0.05, fdm_edges).
//
// 1. The nest: lay the front in it face down; a pocket under each key hole takes the key that comes through.
// 2. Drop the keypad in from the inside, keys down, each in its hole.
// 3. The tamp: press it in until its rim meets the front's edge. A pad under each key pushes that key home, to where the case
//    holds it, and no further; the rim stops it.
//
// part = "nest" (prints on its floor, the recess up) | "tamp" (prints on its base, the pads up) | "both" (in place, to look at)
include <keypad-web.scad>
out = "none";
fdm_fit = 0.05; fdm_edges = true;
part_jig = "both";

jig_room = 0.4;                         // a side, round the front in the nest
jig_floor = 2.0;                        // under the key pockets
jig_border = 5;                         // the nest's and the tamp's border outside the front
nest_up = 3;                            // how far up the front's sides the nest's recess reaches
pocket_room = 0.4;                      // a side, round each key cap in its pocket
pocket_deep = cap_top - z_top + legend_raise + 0.6;   // from the front's face (z_top): the cap above it, its raised legend and room
tamp_ring = 0.85;                       // the tamp's rim meets the front's edge from outside to 0.85 in: the lip and the wheels' flaps (out to 1.48 in at the seam) hang inside that, 0.15 clear
tamp_drop = z_split - 5.5 + 0.3;        // under the seam: the front hangs to z 5.5 (its lip and the wheels' flaps), and room
tamp_base = 2.4;
pad_in = 0.4;                           // each pad is a key's neck, this much smaller a side: it never touches the web

// in the case's coordinates: the nest above the front's face, the tamp below its seam
module front_2d() offset(delta = jig_room) union() { outer_2d(); projection() intersection() { top_shell(); zband(z_top - nest_up - 0.5, z_top); } }   // with its ridges
module nest() difference() {
    translate([0, 0, z_top - nest_up]) linear_extrude(nest_up + pocket_deep + jig_floor) offset(r = jig_border) front_2d();
    translate([0, 0, z_top - nest_up - eps]) linear_extrude(nest_up + eps) front_2d();
    each_key() translate([0, 0, z_top - eps]) linear_extrude(pocket_deep) key_2d($r, -cap_less + pocket_room);
}
module tamp() {
    difference() {
        translate([0, 0, z_split - tamp_drop - tamp_base]) linear_extrude(tamp_drop + tamp_base) offset(r = jig_border) outer_2d();
        translate([0, 0, z_split - tamp_drop]) linear_extrude(tamp_drop + eps) offset(delta = -tamp_ring) outer_2d();
    }
    each_key() translate([0, 0, z_split - tamp_drop - eps]) linear_extrude(w0 - z_split + tamp_drop + eps) neck_2d($r, -pad_in);
}
module neck_2d(r, d = 0) key_2d(r, -inset + d);
// checks, each must be empty (fit.py): "x_nest" the nest against the front and the keypad; "x_tamp" the tamp home, its rim on the
// front's edge, against the front and the keypad home: its pads meet the necks at w0 and only touch
if (part_jig == "nest") translate([0, 0, z_top + pocket_deep + jig_floor]) mirror([0, 0, 1]) nest();
if (part_jig == "tamp") translate([0, 0, -(z_split - tamp_drop - tamp_base)]) tamp();
if (part_jig == "both") { color("silver") nest(); color("orange") tamp(); }
if (part_jig == "x_nest") intersection() { nest(); union() { top_shell(); web(); } }
if (part_jig == "x_tamp") intersection() { tamp(); union() { top_shell(); web(); } }
