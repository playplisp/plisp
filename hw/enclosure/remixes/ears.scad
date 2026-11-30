// status: draft
// ears.scad - an anime cat ear, for the Printable models remixes (CADR-0196). the maintainer, 2026-11-27: "a remix for the calculator
// that gives it anime cat ears on top". 2D: the ear's outline in x (across) and y (up), its base on y = 0 and centred on x = 0.
// lean: degrees the tip leans toward +x; a left ear takes a negative lean. (Not mirror(): OpenSCAD 2021 drops a mirrored
// 2D shape inside linear_extrude here.)
ear_base = 22; ear_h = 20; ear_tip_r = 1.6; ear_lean = 12;
module ear_2d(base = ear_base, h = ear_h, r = ear_tip_r, lean = ear_lean)
    hull() {
        translate([-base / 2, -1]) square([base, 1]);
        rotate(-lean) translate([0, h - r]) circle(r = r, $fn = 24);
    }
// The pink inside of the ear: the same shape, smaller and set up from the base.
module ear_inner_2d(base = ear_base, h = ear_h, lean = ear_lean)
    translate([0, h * 0.18]) ear_2d(base * 0.55, h * 0.62, ear_tip_r * 0.8, lean);
