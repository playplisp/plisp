// status: draft (first print to test fit; not yet printed)
// test-cradle.scad - the S3 slot-and-press test cradle for p'lisp calc (docs/design/factory-test.md §24).
// the maintainer, 2026-11-28: the unit slides in UPSIDE DOWN, USB-C end first, down a funnel onto a commodity C-to-C cable held in
// its own floating holder; then a hinged arm swings down and five spring pins meet the docking pads on the other end
// (CADR-0116, CADR-0173). Screen, keys and wheels stay visible and pressable. One seating tests both: slot, close the arm,
// press the keys, open, lift out.
// Every size of the unit comes from ../../enclosure/calc.scad (one source of truth): a change to the shell or board changes
// the nest. form = "shell" (the shelled run) or "bare" (the first run: the bare board on its six feet).
//
// view = "view" (closed, with the unit), "open" (arm up, unit above the funnel), "section" (cut through the middle),
//        "base", "nest", "arm", "carriage", "jaw" (to print: each part as it prints).
// Frames: calc.scad's (x across, y up the unit, z out of the face); the seat frame S (x across, centred; u from the USB end's
// stop face toward the docking end; z as calc's); the desk (x across, y away from the operator, z up).
include <../../enclosure/calc.scad>
part = "none";
unit = "CS";
form = "shell";
view = "view";
arm_a = 0;
$fn = 32;

bare = form == "bare";
lean = 20;                                    // degrees back from upright, as the desk cradle (cradle.scad: 18)
fit = 0.3;                                    // room round the unit in the funnel's straight part
y_end = bare ? board_h : y_top;               // the USB-C end that stands on the stop face (bare: the board's edge)
y_dock = bare ? y_flat - arc + wall + clr : y_flat - arc;   // the docking end, middle of its curve (bare: board_foot's lowest point)
Wd = bare ? board_w : W;                      // the unit's width at the USB end
zb = bare ? z_bb - foot_h : 0;                   // the back that the spine touches: the shell's back, or the tips of the six feet
zf = bare ? z_bt + panel_gap + panel_t : z_top;   // the front at the USB end: the face, or the Sharp module's front
u_mouth = y_end - (board_h + usb_over);       // the receptacle's mouth in S (shell: 2.0 inside its relief; bare: 0.5 below the edge)
u_dock = y_end - y_dock;                      // the docking pads' plane in S
contact_z = (z_bb + z_bt) / 2;                // the pads' centre through the thickness (as cradle.scad; CADR-0173 decision 1 may move it)
pin_n = 5; pin_p = 2.54; pin_d = 1.5; pin_out = 1.6; pin_pre = 0.6;   // spring pins: out at rest, and pressed by this much when shut. ASSUMED
pblock = [16, 10, 6];                         // the five-pin block: across, along u, through z. ASSUMED (Adafruit 5413 class)
wall_h = 9;                                   // the funnel's side walls: their top stays below the wheels
lead = 3;                                     // the funnel's 45-degree lead-in at the top of every wall
lip_h = bare ? 8 : 5;                         // the front lip (shell: full width, below the window; bare: corner tabs beside the panel)
tab_x = 33;                                   // bare: the corner tabs start this far from the middle (the panel ends at 31.4)
spine_w = 76; spine_t = 4;                    // the backrest: a spine behind the unit, the full length; touches the shell's back or the feet
pivot_z = contact_z - 32;                     // the arm's hinge, behind the spine, level with the pads: the pins then move along u. Fixed to the pads, so one arm fits both forms
arm_open = -105;                              // open: back over the spine, out of the way of the funnel
mag_d = 8; mag_h = 3;                         // two 8 x 3 mm disc magnets hold the arm shut. ASSUMED
nest_t = 4;                                   // the nest's floor
om_max = [plug_w, plug_h];                    // the biggest overmould the unit's own relief takes (calc.scad: 12.6 x 7.0)
om_hole = [om_max[0] + 0.6, om_max[1] + 0.6];
float = 0.6;                                  // the carriage floats this much each way across, so the plug finds the port
car = [18, 34, 14];                           // the plug carriage: across, along u, through z
car_travel = 4;                               // its springs let it go down this far: the plug goes fully in, then the unit lands
u0 = 52;                                      // the stop face's middle, this high above the desk (room for the carriage and the cable's bend)

assert(wall_h < (bare ? board_h : y_end) - (wheel_y + dial_d / 2), "the funnel's walls reach the wheels");
assert(bare || lip_h < y_end - (win_y + win_h / 2), "the front lip covers the window");
// The grip ridges above the wheel (calc.scad): the lead-in must stay clear of them (the shell lane, 2026-11-28: 0.73 mm today).
assert(bare || y_end - (ridge_y + (ridge_n - 1) * ridge_p + ridge_r) >= wall_h - lead, "the funnel's straight walls reach the grip ridges");
assert(u_dock > 100, "the docking end is not where the arm reaches");
echo(FORM = form, U_MOUTH = u_mouth, U_DOCK = u_dock, ZB = zb, ZF = zf, WHEEL_GAP = y_end - (wheel_y + dial_d / 2) - wall_h);

// The unit in S: turned end for end about z (the screen still faces the operator), its USB end on u = 0.
module in_seat() translate([0, 0, 0]) mirror([1, 0, 0]) mirror([0, 1, 0]) translate([-board_w / 2, -y_end, 0]) children();
// S into the desk: up the u axis leaning back by lean, the face toward the operator.
module to_desk() translate([0, 0, u0]) rotate([90 - lean, 0, 0]) children();
// A light ghost of the unit for the pictures (the real parts are calc.scad's; this one renders in seconds).
module unit_ghost() in_seat() {
    if (bare) { color("#4A1F8C") translate([0, 0, z_bb]) linear_extrude(board_t) board_2d(); color("#333") for (f = feet_at) translate([f[0], f[1], z_bb - foot_h]) foot(); }
    else color(C_DEVICE) linear_extrude(z_top) outer_2d();
    color([0.75, 0.8, 0.72]) translate([panel_cx - panel_w / 2, panel_cy - panel_h / 2, bare ? z_bt + panel_gap : z_top - 0.4]) cube([panel_w, panel_h, bare ? panel_t : 0.5]);
    color(C_WHEEL) for (s = [1, -1]) translate([dial_cx(s), wheel_y, dial_z - dial_t / 2]) cylinder(d = dial_d, h = dial_t);
    each_key() color(key_col[$r][$c]) translate([0, 0, bare ? z_bt : z_top]) linear_extrude(bare ? sw_total + cap_above : cap_above) key_2d($r);
    color("silver") translate([usb_x, board_h + usb_over, usb_z]) rotate([90, 0, 0]) linear_extrude(usb_l) stadium(usb_w, usb_h);
    color("#E0B040") for (k = [0:4]) translate([board_w / 2 + (k - 2) * pin_p - 0.8, y_dock - 0.05, contact_z - 0.5]) cube([1.6, 0.1, 1]);
}
module desk_cut() translate([-200, -200, -100]) cube([400, 400, 100]);

// The unit's cross-section at the USB end, x by z (a rounded box), and grown by d.
module end_box(d = 0) translate([-Wd / 2 - d, zb - d]) square([Wd + 2 * d, zf - zb + 2 * d]);

// ---- The nest: a drop-in insert, one per form, coloured and labelled so the wrong one is plain to see.
module funnel_walls() {
    // side walls with a lead-in; the inner faces straight for wall_h - lead, then out at 45 degrees
    for (s = [-1, 1]) hull() {
        translate([s * (Wd / 2 + fit + 1.5), 0, (zb + zf) / 2]) cube([3, 0.01, zf - zb + 2 * fit + 6], center = true);
        translate([s * (Wd / 2 + fit + 1.5), wall_h - lead, (zb + zf) / 2]) cube([3, 0.01, zf - zb + 2 * fit + 6], center = true);
        translate([s * (Wd / 2 + fit + lead + 1.5), wall_h, (zb + zf) / 2]) cube([3, 0.01, zf - zb + 2 * fit + 6], center = true);
    }
    // the front: a full lip below the window (shell) or two corner tabs beside the panel (bare)
    for (seg = bare ? [[-Wd / 2 - fit - 3, -tab_x], [tab_x, Wd / 2 + fit + 3]] : [[-Wd / 2 - fit - 3, Wd / 2 + fit + 3]])
        hull() {
            translate([seg[0], 0, zf + fit]) cube([seg[1] - seg[0], lip_h - lead, 2.4]);
            translate([seg[0], lip_h - 0.01, zf + fit + lead]) cube([seg[1] - seg[0], 0.01, 2.4 - lead + 3]);
        }
}
module nest() color(bare ? "#3FA34D" : "#7B4FD0") difference() {
    union() {
        translate([0, -nest_t, 0]) linear_extrude_u(nest_t) end_box(fit + 3);
        funnel_walls();
    }
    // the overmould passes through; the unit's own relief (shell) or nothing (bare) takes it above the floor
    translate([0, -nest_t - 1, usb_z]) cube([om_hole[0], 2 * nest_t + 4, om_hole[1]], center = true);
    // the receptacle's shell, 0.5 out past the bare board's edge
    if (bare) translate([0, -0.6, usb_z]) cube([usb_w + 1, 1.3, usb_h + 1], center = true);
    // two holes for the base's pegs (one off centre: the nest goes in one way only)
    for (q = [[-(Wd / 2 - 6), zb + 4], [Wd / 2 - 6, zf - 2]]) translate([q[0], -nest_t - 0.01, q[1]]) rotate([-90, 0, 0]) cylinder(d = 5.4, h = 3);
    // the label, cut 0.6 into the front of the floor
    translate([0, -nest_t / 2, zf + fit + 3 - 0.6]) linear_extrude(1) text(bare ? "裸板 BARE" : "外壳 SHELL", size = 3.2, halign = "center", valign = "center", font = "Noto Sans CJK SC:style=Bold");
}
// linear_extrude along +u (S's y) of a shape drawn in x by z
module linear_extrude_u(h) rotate([90, 0, 0]) mirror([0, 0, 1]) linear_extrude(h) children();

// ---- The plug carriage: floats across, springs along u. A V-channel and a flexure jaw centre any overmould; a thumb
// wedge closes the jaw. The cable lifts out with no tool.
car_u0 = -nest_t - car[1] - 1;               // the carriage's lower end at rest
module carriage() color("#E8E8E8") difference() {
    translate([-car[0] / 2, car_u0, usb_z - car[2] / 2]) cube(car);
    // the V-channel along u, 90 degrees, its axis on the plug's axis: an overmould of any width sits centred in z
    translate([0, car_u0 - 1, usb_z]) rotate([-90, 0, 0]) rotate(45) translate([-6, -6, 0]) cube([12, 12, car[1] + 2]);
    // the jaw's slot, and the wedge's channel
    translate([-car[0] / 2 - 1, car_u0 + 6, usb_z + car[2] / 2 - 2.2]) cube([car[0] + 2, car[1] - 12, 3]);
    // seats for the two springs in its lower end
    for (sx = [-1, 1]) translate([sx * 6, car_u0 - 0.01, usb_z]) rotate([-90, 0, 0]) cylinder(d = 5.4, h = 3);
}
// The jaw is the thumb wedge: it slides across through the slot, 2.8 mm thick at the thumb end and 1.2 mm at the other, so
// pushing it further presses a thicker overmould down into the V. First article: test it with thin and thick cables.
module jaw() color("#F0B030") translate([0, car_u0 + 6.2, usb_z + car[2] / 2 + 0.8]) hull() {
    translate([-car[0] / 2 - 4, 0, -2.8]) cube([1, car[1] - 12.4, 2.8]);
    translate([car[0] / 2 + 1, 0, -1.2]) cube([1, car[1] - 12.4, 1.2]);
    translate([-car[0] / 2 - 8, 0, -2.8]) cube([4, car[1] - 12.4, 6]);   // the thumb tab
}
module springs() color("#999") for (s = [-1, 1]) translate([s * 6, car_u0 - car_travel - 2, usb_z]) rotate([-90, 0, 0]) cylinder(d = 5, h = car_travel + 2);
module cable() color("#222") {
    translate([0, car_u0 - 2, usb_z]) rotate([-90, 0, 0]) translate([-5.5, -3, 0]) cube([11, 6, car[1] + nest_t + (bare ? -1.5 : 1.0) - 0 + 2 - 0.01]);   // the overmould (11 x 6, a common size)
    translate([0, u_mouth - 1.0, usb_z]) rotate([-90, 0, 0]) linear_extrude(6.6) stadium(8.34, 2.56);   // the plug's shell, 1.0 short of fully in [E]
    translate([0, car_u0 - 2, usb_z]) rotate([90, 0, 0]) cylinder(d = 3.5, h = 14);
}

// ---- The arm: one hinge behind the spine, level with the docking pads, so the pins come straight down the unit's axis for the
// last millimetres. A handle at the front for the thumb. Two magnets hold it shut; a stop on the spine sets the pins' press.
module arm_closed(bought = true) {   // bought = false: the printed arm alone, as it prints
    head_u = u_dock + pin_out - pin_pre;      // the pin block's face
    color("#E05A2B") difference() {
        union() {
            // the head over the docking end
            translate([-14, head_u, contact_z - 7]) cube([28, pblock[1] + 2, 14]);
            // two cheeks back to the hinge
            for (s = [-1, 1]) hull() {
                translate([s * 11 - 3, head_u, contact_z - 7]) cube([6, pblock[1] + 2, 1]);
                translate([s * 11, u_dock, pivot_z]) rotate([0, 90, 0]) cylinder(d = 10, h = 6, center = true);
            }
            // the handle, out past the face
            // as wide as the head, so each printed half lies flat on its outer face (no overhang to support)
            hull() { translate([-14, head_u + 4, contact_z]) cube([28, 8, 1]); translate([-14, head_u + 3, contact_z + 11]) cube([28, 6, 14]); }
        }
        translate([-pblock[0] / 2 - 0.2, head_u - 0.01, contact_z - pblock[2] / 2 - 0.2]) cube([pblock[0] + 0.4, pblock[1] + 0.2, pblock[2] + 0.4]);
        translate([0, u_dock, pivot_z]) rotate([0, 90, 0]) cylinder(d = 3.2, h = 40, center = true);   // a 3 mm steel pin
        for (s = [-1, 1]) translate([s * 11, u_dock - 4, pivot_z + 8]) rotate([90, 0, 0]) cylinder(d = mag_d + 0.3, h = mag_h + 0.2, center = true);
        // the arm prints as two halves (cut at x = 0, each on its outer face: no supports); an M3 x 30 screw and nut
        // through the handle, the steel hinge pin and the pin block in its pocket hold them together
        translate([0, u_dock + pin_out - pin_pre + 7.5, contact_z + 11]) rotate([0, 90, 0]) cylinder(d = 3.3, h = 40, center = true);
    }
    if (bought) color("#111") translate([-pblock[0] / 2, head_u, contact_z - pblock[2] / 2]) cube(pblock);
    if (bought) color("#E0B040") for (k = [0:pin_n - 1]) translate([(k - (pin_n - 1) / 2) * pin_p, u_dock - 0.01, contact_z]) rotate([-90, 0, 0]) cylinder(d = pin_d * 0.6, h = head_u - u_dock + 0.02);
}
module arm(a = 0) translate([0, u_dock, pivot_z]) rotate([a, 0, 0]) translate([0, -u_dock, -pivot_z]) arm_closed();

// ---- The base: the spine behind the unit, the block under the nest with the carriage's pocket, the hinge knuckles, a mic in the
// spine behind the speaker, and a channel that takes the cable and the pins' wires out of the back.
// The base is a skeleton (the shell lane, 2026-11-28: the solid wedge first drawn was a 20 h, 194 g print): a 4 mm spine plate with
// windows, two struts to the desk, and a hollow box under the nest that keeps 2 mm walls round the nest and the carriage.
wall_b = 2.0;                                 // the base's walls
win_x = 20;                                    // the spine windows' outer edge (see spine())
module spine() difference() {
    translate([-spine_w / 2, -10, zb - fit - spine_t]) cube([spine_w, u_dock + 6, spine_t]);
    // two windows, leaving a rim, a middle bar (the mic) and the hinge end solid. They stay within |x| <= win_x, so all six
    // Bumpon feet (calc.scad feet_at, PR 770: nearest |x - 40| = 27, radius 5.59) rest on solid spine, whatever their y
    for (s = [-1, 1]) translate([s > 0 ? 6 : -win_x, 8, zb - fit - spine_t - 1]) cube([win_x - 6, u_dock - 30, spine_t + 2]);
}
module knuckles() for (s = [-1, 1]) hull() {
    translate([s * 18, u_dock, pivot_z]) rotate([0, 90, 0]) cylinder(d = 10, h = 6, center = true);
    translate([s * 18 - 3, u_dock - 14, zb - fit - spine_t]) cube([6, 10, spine_t]);
}
block_u0 = car_u0 - car_travel - 2.5 - wall_b;  // the box's lower end: just below the carriage's pocket
module block() translate([-Wd / 2 - fit - 3.3 - wall_b, block_u0, zb - fit - spine_t]) cube([Wd + 2 * (fit + 3.3 + wall_b), -nest_t - block_u0, zf + fit + 3.3 + wall_b - (zb - fit - spine_t)]);
module grounded() hull() { children(); linear_extrude(1) projection() children(); }
// a strut from a point in the seat frame straight down to the desk, 6 mm square
module strut(p) hull() { to_desk() translate(p) cube(6, center = true); translate([0, 0, 3]) linear_extrude(0.01) projection() to_desk() translate(p) cube(6, center = true); }
module base() color("#5A5F6B") union() { base_body(); to_desk() pegs(); }
module base_body() difference() {
    union() {
        // the box under the nest, grounded, then hollowed from below
        difference() {
            grounded() to_desk() block();
            hull() {
                to_desk() translate([-Wd / 2 - fit - 3.3, block_u0 + wall_b, zb - fit - spine_t + wall_b]) cube([Wd + 2 * (fit + 3.3), -nest_t - block_u0 - 2 * wall_b, zf + fit + 3.3 - (zb - fit - spine_t)]);
                translate([0, 0, -1]) linear_extrude(1) offset(delta = -wall_b) projection() to_desk() block();
            }
        }
        // the carriage's sleeve, and a floor plate that ties the box to the struts
        to_desk() translate([-car[0] / 2 - float - wall_b, block_u0, usb_z - car[2] / 2 - float - wall_b]) cube([car[0] + 2 * (float + wall_b), -nest_t - block_u0, car[2] + 2 * (float + wall_b)]);
        to_desk() spine();
        to_desk() knuckles();
        for (s = [-1, 1]) strut([s * (spine_w / 2 - 3), u_dock * 0.7, zb - fit - spine_t - 3]);
        // feet: a bar between the struts' feet, and one from each foot forward under the box
        hull() for (s = [-1, 1]) linear_extrude(3) projection() to_desk() translate([s * (spine_w / 2 - 3), u_dock * 0.7, zb - fit - spine_t - 3]) cube(6, center = true);
        for (s = [-1, 1]) hull() { translate([s * (spine_w / 2 - 3) - 3, 0, 0]) cube([6, 6, 3]); linear_extrude(3) projection() to_desk() translate([s * (spine_w / 2 - 3), u_dock * 0.7, zb - fit - spine_t - 3]) cube(6, center = true); }
    }
    desk_cut();
    to_desk() {
        // room for the nest
        translate([0, -nest_t, 0]) linear_extrude_u(nest_t + 40) end_box(fit + 3.3);
        // the carriage's pocket: its float across, its travel down
        translate([-car[0] / 2 - float, car_u0 - car_travel - 2.5, usb_z - car[2] / 2 - float]) cube([car[0] + 2 * float, car[1] + car_travel + 3, car[2] + 2 * float]);
        // the cable's way out of the pocket's lower end
        translate([-4, block_u0 - 1, usb_z - 4]) cube([8, wall_b + 2, 8]);
        // the hinge pin, the magnets, the mic behind the speaker
        translate([0, u_dock, pivot_z]) rotate([0, 90, 0]) cylinder(d = 3.05, h = 50, center = true);
        for (s = [-1, 1]) translate([s * 11, u_dock - 4, pivot_z + 8]) rotate([90, 0, 0]) cylinder(d = mag_d + 0.3, h = mag_h + 0.2, center = true);
        translate([0, y_end - spk_y, zb - fit - spine_t - 1]) cylinder(d = 10, h = spine_t + 1.01);
    }
}

module pegs() for (q = [[-(Wd / 2 - 6), zb + 4], [Wd / 2 - 6, zf - 2]]) translate([q[0], -nest_t - 2, q[1]]) rotate([-90, 0, 0]) cylinder(d = 5, h = 4.6);
module everything(a = 0, lift = 0) {
    base();
    to_desk() { nest(); carriage(); jaw(); springs(); cable(); arm(a); translate([0, lift, 0]) unit_ghost(); }
}
// The pictures: the base from its rendered STL (base_stl), the rest live, so colours stay.
base_stl = "";
module scene(a = 0, lift = 0) { color("#6A707C") import(base_stl); to_desk() { nest(); carriage(); jaw(); springs(); cable(); arm(a); translate([0, lift, 0]) unit_ghost(); } }
if (view == "scene") scene(arm_a, arm_a > 0 ? 25 : 0);
piece = "nest";   // view = "piece": one part where it sits, for the 3D page
if (view == "piece") to_desk() { if (piece == "nest") nest(); if (piece == "carriage") { carriage(); jaw(); springs(); } if (piece == "cable") cable(); if (piece == "arm") arm_closed(); }
if (view == "ghost") to_desk() unit_ghost();
if (view == "parts") to_desk() { nest(); carriage(); jaw(); springs(); cable(); }
if (view == "arm_at") to_desk() arm(arm_a);
if (view == "view") everything();
if (view == "open") everything(arm_open, 30);
if (view == "section") intersection() { everything(); translate([-1, -200, -1]) cube([200, 400, 300]); }
if (view == "base") base();
// Print orientations: each part flat on the bed, no support.
if (view == "nest") rotate([90, 0, 0]) translate([0, nest_t, 0]) nest();                 // the floor on the bed, the walls up
// the arm: its two halves side by side, each on its outer face (z = 14 - |x|), the pin block and pins left out
module arm_half() translate([0, 0, 14]) rotate([0, 90, 0]) translate([0, -u_dock, -contact_z])
    intersection() { arm_closed(false); translate([0, -500, -500]) cube(1000); }
if (view == "arm") { translate([-40, 0, 0]) arm_half(); translate([40, 0, 0]) mirror([1, 0, 0]) arm_half(); }
if (view == "carriage") translate([0, -car_u0, car[2] / 2 - usb_z]) carriage();
if (view == "jaw") rotate([90, 0, 0]) translate([0, -car_u0 - 6.2, -usb_z - car[2] / 2 - 0.8]) jaw();   // on its side
