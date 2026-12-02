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
tail_l = 22;                                  // the arm's tail, behind the hinge: the thumb press that opens it
mag_d = 8; mag_h = 3;                         // two 8 x 3 mm disc magnets hold the arm shut. ASSUMED
nest_t = 4;                                   // the nest's floor
om_max = [plug_w, plug_h];                    // the biggest overmould the unit's own relief takes (calc.scad: 12.6 x 7.0)
om_hole = [om_max[0] + 0.6, om_max[1] + 0.6];
float = 0.6;                                  // the carriage floats this much each way across, so the plug finds the port
car = [18, 34, 14];                           // the plug carriage: across, along u, through z
car_travel = 4;                               // its springs let it go down this far: the plug goes fully in, then the unit lands
// Rules for this joint, and the proposed level-stud revision: docs/workstreams/WS-FK/fdm-joints.md.
// The nest-to-base joint (the maintainer's first print, 2026-12-01: the round pegs and the tight pocket are poor for FDM). Diamond
// pegs (self-centring, no round top to sag), 0.25 mm a side round each peg and 0.4 mm a side round the nest in its pocket
// (FDM 0.3-0.5), a 45-degree lead-in on the pocket's mouth and on every peg tip, rounded inside corners. Both mating faces
// print as top or bottom faces (the block's top, the nest's floor on the bed): no support touches them. view = "coupon_base"
// and "coupon_nest" print just the joint, in the same orientation as the full parts, to test the fit first.
peg_s = 4;                                    // the diamond peg: a 4 mm square turned 45 degrees (5.7 mm across the points)
peg_h = 4.6;                                  // its height above the block's top
peg_c = 0.25;                                 // room round each peg, a side
pocket_c = 0.4;                               // room round the nest in the base's pocket, a side
pocket_lead = 1.2;                            // the pocket's 45-degree lead-in
corner_r = 1.5;                               // the nest's outside corners, round its floor (the pocket's: corner_r + pocket_c)
peg_q = [[-(Wd / 2 - 6), zb + 4], [Wd / 2 - 6, zf - 2]];   // across and through z; one off centre, so the nest goes in one way only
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
        translate([0, -nest_t, 0]) linear_extrude_u(nest_t) offset(r = corner_r) offset(delta = -corner_r) end_box(fit + 3);
        funnel_walls();
    }
    // the overmould passes through; the unit's own relief (shell) or nothing (bare) takes it above the floor
    translate([0, -nest_t - 1, usb_z]) cube([om_hole[0], 2 * nest_t + 4, om_hole[1]], center = true);
    // the receptacle's shell, 0.5 out past the bare board's edge
    if (bare) translate([0, -0.6, usb_z]) cube([usb_w + 1, 1.3, usb_h + 1], center = true);
    // two diamond holes for the base's pegs, with a 0.5 mm lead-in at the floor
    for (q = peg_q) translate([q[0], -nest_t - 0.01, q[1]]) rotate([-90, 0, 0]) {
        linear_extrude(3) diamond(peg_s + 2 * peg_c);
        linear_extrude(0.5, scale = (peg_s + 2 * peg_c) / (peg_s + 2 * peg_c + 1)) diamond(peg_s + 2 * peg_c + 1);
    }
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
            // the tail (the maintainer, 2026-11-30): press it down to open, like a stapler. A pull up on the handle would lift the rig;
            // a press down on the tail cannot tip it (tip_check.py)
            for (s = [-1, 1]) hull() {
                translate([s * 11, u_dock, pivot_z]) rotate([0, 90, 0]) cylinder(d = 10, h = 6, center = true);
                translate([s * 11, u_dock + tail_l * cos(lean + 50), pivot_z - tail_l * sin(lean + 50)]) rotate([0, 90, 0]) cylinder(d = 9, h = 6, center = true);
            }
            translate([0, u_dock + tail_l * cos(lean + 50), pivot_z - tail_l * sin(lean + 50)]) rotate([0, 90, 0]) cylinder(d = 11, h = 28, center = true);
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
wall_b = 3.0;                                  // the base's walls (2.0 in the first draft: the maintainer, 2026-11-30, "too optimistic and fragile")
win_x = 20;                                    // the spine windows' outer edge (see spine())
// ---- The base, second draft (the maintainer, 2026-11-30: the skeleton was fragile, sharp-cornered and looked like it would topple).
// Now: a low, wide, rounded plinth with a steel ballast plate under it; the box under the nest stands on it; two rounded fins
// carry the spine. It prints as two parts, each flat on the bed with no support: the LOWER part (plinth, box, fins, the spine's
// short lower end) and the SPINE plate (front face down, the hinge knuckles up), joined by four M3 countersunk screws into
// heat-set inserts in the fins. Tipping: tip_check.py (forces at the arm's handle; see factory-test.md §29).
plinth = [150, 175, 12];                       // across, front to back, thick
plinth_y0 = -70;                               // its front edge (desk y): a thumb rest in front of the nest
plinth_r = 22;                                 // corner radius, in plan
edge_r = 3;                                    // the top edge's round; the bottom edge has a 2 mm chamfer for fingers
sole = [140, 165, 4];                          // the steel sole: a laser-cut 4 mm plate screwed under the plinth (about 720 g), the
                                               // rig's weight as low as it goes; the rubber feet stick to it. The plinth's underside stays flat
fin_x = spine_w / 2 - 5;                       // the fins' middle, across
fin_t = 9;                                     // the fins' thickness
fin_u = [34, u_dock * 0.82];                   // the fins carry the spine plate between these u
ins_u = [44, u_dock * 0.76];                   // the M3 inserts in each fin's top face, along u
spine_u0 = 30;                                 // the spine plate starts here; below it the spine is part of the lower part
module rrect(d, r) translate([r, r]) offset(r = r) square([d[0] - 2 * r, d[1] - 2 * r]);
module plinth_plan(o = 0) translate([-plinth[0] / 2, plinth_y0]) offset(delta = o) rrect([plinth[0], plinth[1]], plinth_r);
module plinth_body() hull() {
    linear_extrude(0.01) plinth_plan(-1);                                   // the bottom chamfer, 1 in 2 (steeper than 45 degrees)
    translate([0, 0, 2]) linear_extrude(plinth[2] - 2 - edge_r) plinth_plan();
    for (k = [1:4]) let(t = k * 90 / 4)                                     // the top edge's round, in four steps
        translate([0, 0, plinth[2] - edge_r + edge_r * sin(t)]) linear_extrude(0.01) plinth_plan(-edge_r * (1 - cos(t)));
}
module spine() difference() {
    translate([-spine_w / 2, -10, zb - fit - spine_t]) linear_extrude_z(spine_t) translate([0, 0]) rrect([spine_w, u_dock + 6], 6);
    // two windows, leaving a rim, a middle bar (the mic) and the hinge end solid. They stay within |x| <= win_x, so all six
    // Bumpon feet (calc.scad feet_at, PR 770: nearest |x - 40| = 27, radius 5.59) rest on solid spine, whatever their y
    for (s = [-1, 1]) translate([s > 0 ? 6 : -win_x, 8, zb - fit - spine_t - 1]) linear_extrude_z(spine_t + 2) rrect([win_x - 6, u_dock - 30], 3);
}
module linear_extrude_z(h) linear_extrude(h) children();
module knuckles() for (s = [-1, 1]) hull() {
    translate([s * 18, u_dock, pivot_z]) rotate([0, 90, 0]) cylinder(d = 10, h = 6, center = true);
    translate([s * 18 - 3, u_dock - 14, zb - fit - spine_t]) cube([6, 10, spine_t]);
}
block_u0 = car_u0 - car_travel - 2.5 - wall_b;  // the box's lower end: just below the carriage's pocket
module block() translate([-Wd / 2 - fit - 3.3 - wall_b, block_u0, zb - fit - spine_t]) cube([Wd + 2 * (fit + 3.3 + wall_b), -nest_t - block_u0, zf + fit + 3.3 + wall_b - (zb - fit - spine_t)]);
module block_in(d) translate([-Wd / 2 - fit - 3.3 - wall_b + d, block_u0 + d, zb - fit - spine_t + d]) cube([Wd + 2 * (fit + 3.3 + wall_b) - 2 * d, -nest_t - block_u0 - 2 * d, zf + fit + 3.3 + wall_b - (zb - fit - spine_t) - 2 * d]);
module grounded() hull() { children(); linear_extrude(1) projection() children(); }
// a fin: a rounded wall from the plinth up to the spine's back face, flat on top where the spine plate sits
module fin(s) hull() {
    for (u = fin_u) to_desk() translate([s * fin_x, u, zb - fit - spine_t - 2]) cylinder(d = fin_t, h = 2);
    for (u = fin_u) translate([0, 0, plinth[2] - 1]) linear_extrude(1) projection() to_desk() translate([s * fin_x, u, zb - fit - spine_t - 2]) cylinder(d = fin_t + 8, h = 2);
}
module inserts() for (s = [-1, 1], u = ins_u) to_desk() translate([s * fin_x, u, zb - fit - spine_t + 0.01]) mirror([0, 0, 1]) cylinder(d = 4.0, h = 6.5);   // M3 x 5.7 heat-set inserts
module csk() for (s = [-1, 1], u = ins_u) translate([s * fin_x, u, zb - fit - spine_t - 0.01]) { cylinder(d = 3.4, h = spine_t + 1); translate([0, 0, spine_t - 1.7 + 0.02]) cylinder(d1 = 3.4, d2 = 6.6, h = 1.7); }
// the lower part, as it sits on the desk (and as it prints: the plinth on the bed)
module base_lower() color(bare ? "#A63A32" : "#C9A227") // rig-parts.json "filament": S2 red, S3 gold
   difference() {
    union() {
        plinth_body();
        // the box under the nest, grounded and solid (a hollow box has a ceiling that needs support), every edge rounded
        minkowski() { grounded() to_desk() block_in(2.5); sphere(r = 2.5, $fn = 16); }
        grounded() to_desk() translate([-car[0] / 2 - float - wall_b, block_u0, usb_z - car[2] / 2 - float - wall_b]) cube([car[0] + 2 * (float + wall_b), -nest_t - block_u0, car[2] + 2 * (float + wall_b)]);
        // the spine's lower end, up to the plate
        to_desk() intersection() { spine(); translate([-100, -50, -50]) cube([200, spine_u0 + 50, 100]); }
        for (s = [-1, 1]) fin(s);
    }
    desk_cut();
    base_cuts();
    inserts();
    // four M3 heat-set inserts for the steel sole, from below; the cable's groove from under the box out of the right side
    for (p = sole_screws()) translate([p[0], p[1], -0.01]) cylinder(d = 4.0, h = 6.5);
    translate([0, -22, -0.01]) linear_extrude(7) hull() { circle(d = 9.5); translate([plinth[0], 0]) circle(d = 9.5); }
    translate([0, -22, -0.01]) cylinder(d = 9.5, h = 40);
    // two holes to screw the rig to the bench (M4, counterbored): a knock at the arm's top tips a free rig at 3.5 to 5 N
    for (sx = [-1, 1]) translate([sx * 66, 20, -0.01]) { cylinder(d = 4.5, h = plinth[2] + 1); translate([0, 0, plinth[2] - 4]) cylinder(d = 8.5, h = 5); }
    // the thumb rest: a shallow dish in front of the nest, where the other hand holds the rig down at lift-out
    intersection() { translate([0, plinth_y0 + 17, plinth[2] + 60 - 2]) sphere(r = 60, $fn = 96); translate([-50, plinth_y0, 0]) cube([100, 40, plinth[2] + 0.5]); }
}
function sole_screws() = [for (sx = [-1, 1], y = [plinth_y0 + 30, plinth_y0 + plinth[1] - 30]) [sx * (sole[0] / 2 - 12), y]];
// the steel sole, as cut (a DXF for the laser: view = "sole"): rounded like the plinth, 5 mm inside its edge, four countersunk
// M3 holes into the plinth, the two bench holes, a notch for the cable
module sole_plan() difference() {
    translate([-sole[0] / 2, plinth_y0 + (plinth[1] - sole[1]) / 2]) rrect([sole[0], sole[1]], plinth_r - 5);
    for (p = sole_screws()) translate(p) circle(d = 3.4);
    for (sx = [-1, 1]) translate([sx * 66, 20]) circle(d = 4.5);
    translate([0, -22 - 5]) square([sole[0], 10]);
}
module sole_part() color("#8A8F98") translate([0, 0, -sole[2]]) linear_extrude(sole[2]) sole_plan();
module spine_plate() color("#5A5F6B") difference() {
    union() { intersection() { spine(); translate([-100, spine_u0, -50]) cube([200, 300, 100]); } knuckles(); }
    csk();
    translate([0, u_dock, pivot_z]) rotate([0, 90, 0]) cylinder(d = 3.05, h = 50, center = true);
    translate([0, y_end - spk_y, zb - fit - spine_t - 1]) cylinder(d = 10, h = spine_t + 1.01);
}
module diamond(a) rotate(45) square(a, center = true);
module pocket_2d(d = 0) offset(r = corner_r + pocket_c + d) offset(delta = -corner_r) end_box(fit + 3);
module base_cuts() to_desk() {
    translate([0, -nest_t, 0]) linear_extrude_u(nest_t + 40) pocket_2d();
    // the lead-in: the pocket's mouth opens 45 degrees, so the nest finds its way in and a layer edge cannot catch it
    translate([0, -nest_t + 2.5 - pocket_lead, 0]) hull() { linear_extrude_u(0.01) pocket_2d(); translate([0, pocket_lead, 0]) linear_extrude_u(40) pocket_2d(pocket_lead); }
    translate([-car[0] / 2 - float, car_u0 - car_travel - 2.5, usb_z - car[2] / 2 - float]) cube([car[0] + 2 * float, car[1] + car_travel + 4, car[2] + 2 * float]);   // opens into the nest's room: no sliver of a ceiling
    translate([-4, block_u0 - 1, usb_z - 4]) cube([8, wall_b + 2, 8]);
    translate([0, u_dock, pivot_z]) rotate([0, 90, 0]) cylinder(d = 3.05, h = 50, center = true);
    for (s = [-1, 1]) translate([s * 11, u_dock - 4, pivot_z + 8]) rotate([90, 0, 0]) cylinder(d = mag_d + 0.3, h = mag_h + 0.2, center = true);
}
module base() { base_lower(); to_desk() spine_plate(); to_desk() pegs(); }
// the pegs: diamonds standing on the block's top, a 45-degree point on each tip
module pegs() for (q = peg_q) translate([q[0], -nest_t - 2, q[1]]) rotate([-90, 0, 0]) {
    linear_extrude(peg_h - 0.8) diamond(peg_s);
    translate([0, 0, peg_h - 0.8]) linear_extrude(0.8, scale = (peg_s - 1.6) / peg_s) diamond(peg_s);
}
// The fit coupons: just the joint, cut from the real parts and printed the same way up, so the layers act as in the full
// parts (the maintainer, 2026-12-01). The base's: a slab of the block round the pocket, cut flat at coupon_z and set on the bed,
// still leaning back by lean. The nest's: its floor and the first 3 mm of its walls, floor on the bed as the nest prints.
coupon_z = 38;                                // cut this far above the desk: about 10 mm under the block's top
module coupon_base() translate([0, 0, -coupon_z]) intersection() {
    union() { base_lower(); to_desk() pegs(); }
    translate([-(Wd / 2 + 14), -40, coupon_z]) cube([Wd + 28, 46, 22]);
}
module coupon_nest() intersection() { rotate([90, 0, 0]) translate([0, nest_t, 0]) nest(); translate([-100, -100, 0]) cube([200, 200, nest_t + 3]); }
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
if (view == "coupon_base") coupon_base();
if (view == "coupon_nest") coupon_nest();
if (view == "sole") sole_plan();                                        // the steel sole, for the laser (DXF)
if (view == "base_lower") union() { base_lower(); to_desk() pegs(); }      // the plinth on the bed
if (view == "base_spine") translate([0, 0, zb - fit]) mirror([0, 0, 1]) spine_plate();   // front face down, the knuckles up
// Print orientations: each part flat on the bed, no support.
if (view == "nest") rotate([90, 0, 0]) translate([0, nest_t, 0]) nest();                 // the floor on the bed, the walls up
// the arm: its two halves side by side, each on its outer face (z = 14 - |x|), the pin block and pins left out
module arm_half() translate([0, 0, 14]) rotate([0, 90, 0]) translate([0, -u_dock, -contact_z])
    intersection() { arm_closed(false); translate([0, -500, -500]) cube(1000); }
if (view == "arm") { translate([-40, 0, 0]) arm_half(); translate([40, 0, 0]) mirror([1, 0, 0]) arm_half(); }
if (view == "carriage") translate([0, -car_u0, car[2] / 2 - usb_z]) carriage();
if (view == "jaw") rotate([90, 0, 0]) translate([0, -car_u0 - 6.2, -usb_z - car[2] / 2 - 0.8]) jaw();   // on its side
