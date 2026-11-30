// status: draft
// cat-ears-cradle.scad - remix of the desk cradle (cradle.scad, by @plisp) with two anime cat ears on top of its dome, so the
// cat's head the foot already draws gets its ears (CADR-0196 decision 5). The ears stand on the back of the dome, 4 mm thick,
// leaning back with the calc, and need no support. view = "cradle" (to print) or "view" (with a calc in it).
include <../cradle.scad>
include <ears.scad>
view = "cradle";

// The ears stand on the back of the dome, behind the face the calc leans on (the maintainer, 2026-11-27: "The ears should be back on
// the dome"), leaning back with the calc, so they never touch it. Made in the calc's frame (turned(): z = 0 is the calc's back,
// minus z is behind it), so a change to lean moves them too.
cradle_ear_dx = 24; cradle_ear_t = 4; cradle_ear_gap = 1.5;    // ears' centres from the middle; thickness; room behind the calc's back
cradle_ear_up = 22; cradle_ear_root = 18;                      // how far an ear stands above the dome; how far down into it
// the dome's height at dx from its middle, along x (dome() in cradle.scad: the slice scale f falls as sqrt(1 - (z/h)^2))
function dome_z(dx) = let (f = min(1, dx / (foot[0] / 2)), s = max(0, (f - 0.12) / 0.88)) dome_h * sqrt(max(0, 1 - s * s));
ear_zc = -fit - cradle_ear_gap - cradle_ear_t;                 // the ear's back face, in the calc's frame
// the calc-frame y whose desk height (at the ear) is z: turned() puts calc y at desk z0 + (y - y_low) sin(90 - lean) + z cos(90 - lean)
function calc_y(z) = y_low + (z - z0 - (ear_zc + cradle_ear_t / 2) * cos(90 - lean)) / sin(90 - lean);
ear_y0 = calc_y(dome_z(cradle_ear_dx) - cradle_ear_root);
ear_len = calc_y(dome_z(cradle_ear_dx) + cradle_ear_up) - ear_y0;
assert(ear_zc + cradle_ear_t < -fit, "an ear reaches the calc's pocket");
module cradle_ears() turned() for (s = [-1, 1]) translate([board_w / 2 + s * cradle_ear_dx, ear_y0, ear_zc])
    linear_extrude(cradle_ear_t) ear_2d(base = 26, h = ear_len, lean = s * 14);
// The ears' roots inside the dome leave its hollow as it was, so nothing hangs in there.
module cat_ears_cradle() union() { cradle(); difference() { cradle_ears(); desk_cut(); if (hollow) cavity(); } }

if (view == "cradle") cat_ears_cradle();
if (view == "view") { color("#7FB0FF") cat_ears_cradle(); turned() { calc_ghost(); pins(); pin_block(); } }
