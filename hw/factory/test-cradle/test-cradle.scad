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
arm_open = -110;                              // open: up past the docking end and behind the face, out of the unit's way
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

// ---- The arm, fourth draft (the maintainer, 2026-12-02: option A of three sketches): three joints, all turning about x.
//   1 shoulder - the snap joint of arm-snap-coupon.scad: the upper arm's two braces carry cone bumps that snap into cone
//                detents in two walls on the spine (fdm-joints.md §4). 0.65 mm preload a side (his v2 coupon): it turns
//                by hand and holds where it is put.
//   2 elbow    - behind the rig: the forearm laps on the upper arm's end, an M3 x 16 bolt through both and a wing nut
//                on the outside. Set once so the head lands on the docking end, then leave it.
//   3 head     - a short piece that holds the pin block, on a printed snap pin just behind the block, so the pins are
//                close to its axis and turning is most of their freedom: the head lies flat on the end by itself.
// The thumb tab branches off the forearm three quarters of the way from the elbow to the head (the maintainer): hold it down
// with a thumb while the test runs, lift it to open. The pin block is glued into the head (fdm-joints.md §6).
// Printing: the upper arm lies as the snap coupon's arm does (braces bending along their layers); the forearm and the head
// lie on their side faces, so the elbow's and the head's rubbing faces print level (fdm-joints.md §2 rule 1).
use <elbow-coupon.scad>                       // pin(): the printed snap pin, as the coupon prints it
sh_gap = 20.4; sh_pre = 0.65;                 // the shoulder: between the spine's walls; each brace's preload
br_t = 1.6; br_len = 30; br_bump = 26;        // the braces: thickness, length, the bump's centre from the crossbar
bump_d = 6.6; bump_h = 1.8; det_d = 6.4; cone = 100;   // as arm-snap-coupon.scad
det_h = (det_d / 2) / tan(cone / 2);
arm_H = 8;                                    // the upper arm's height (as the coupon's arm)
head_u = u_dock + pin_out - pin_pre;          // the pin block's face
J1 = [head_u + 4, pivot_z];                   // the shoulder, (u, z)
up_a = -32.6;                                 // the upper arm's direction from the shoulder: back and away from the unit
up_d = [cos(up_a), sin(up_a)];
J2 = J1 + (br_bump + 5) * up_d;               // the elbow, in the middle of the braces' crossbar
J3 = [head_u + 13, contact_z];                // the head's pivot, just behind the pin block
xw = sh_gap / 2 + sh_pre;                     // the upper arm's half width (the braces' outer faces)
fa_x = [xw, xw + 6];                          // the forearm's slab, across
hd_bore = 6.7;                                // the head's bore on the 6.0 printed pin (was 6.4: it turned stiffly)
hd_gap = 0.3;                                 // the head's ear stands off the forearm, so the faces do not rub (the maintainer, 2026-12-03: "Head turns minor friction")
hd_x = [xw - 6, xw - hd_gap];                 // the head's ear, beside the forearm
// The head locates off the spine, not off the arm (the maintainer, 2026-12-03, CADR-0278: the three joints' play adds up at the
// head). A locator block hangs under the spine's top end, past the unit's end and behind its back, so a unit going in or
// out never meets it. Its +u face carries a pyramid stud (fdm-joints.md §2 rules 3-5); a leg on the head carries the
// socket. Closing the arm, the head drops onto the stud and the lands meet when the pins have their preload. The
// locator slides on one M3 x 16 bolt in a slot (+-2 mm along u, +-1 mm across) and is tightened once set.
loc_face = head_u + 5.7;                      // the locator's +u face, where the lands meet when shut
loc_len = 14;                                 // along u, back from the face
loc_x = 9.8;                                  // half width: inside the shoulder walls (sh_gap / 2 = 10.2)
loc_z0 = -17;                                 // its back; the upper arm's tail sweeps past at about -18.5
stud_b = 12; stud_h = 3.5;                    // the stud: base square and height (fdm-joints.md §2 rule 3: at least 12 x 3)
stud_z = bare ? -9.5 : -10.5;                 // its centre: under the spine's back face with a land above it
loc_bolt_l = bare ? 16 : 12;                  // M3 x 16 as the elbow's (S2); the shelled form's thinner locator takes M3 x 12 (S3, later)
sock_room = 0.3; sock_tip = 0.6; sock_ch = 0.6;   // rule 5: room on each face, over the tip; rule 6: the mouth's chamfer
loc_bolt_u = loc_face - 9;                    // the bolt, through the spine; its nut sits flush in the spine's front face
loc_adj = [1, 2];                             // the slot's play: across, along u
// The arm's catch (the maintainer, 2026-12-10 card: "At the head, on the locator"; his L0.8 coupon pick, 2026-12-07: shaking and
// drops never move it, a fingernail lifts it). arm-snap-coupon.scad v4, moved: the FORK hangs under the locator (fixed),
// two fingers spaced across x that bend along their print layers; the POST reaches from a keel under the head's leg along
// -u between them, and its wedge head (60-degree ramp first, 45-degree underside) snaps past the fingers as the head
// lands on the stud. Coupon sizes: fingers 1.8 x 24, 8 deep (the gap is wider here, see cat_g) (along u), head 0.8 past the fingers' inner faces.
cat_f = [1.8, 24, 8];                         // a finger: across (it bends this way), down from the locator, along u
cat_g = 2 * (loc_adj[0] + 7.6 / 2) + 1.0;     // the gap between the fingers (10.6): wider than the bolt-head pocket (+-4.8) by
                                              // 0.5 a side, so the pocket no longer cuts the fingers' roots away (v1 had 5.0: the
                                              // pocket left a 1 mm sliver and an air gap, his print 2026-12-11) and the bolt stays reachable
cat_d = 0.8;                                  // the wedge's reach past each finger (the coupon's L0.8; each finger flexes as before)
cat_neck = [4.7, 3];                          // the post's neck: across (narrower than the gap; the wedge reaches the fingers), and through z at the fingers' tips
cat_u0 = loc_face - loc_len;                  // the fingers' -u face: the locator's back end, flat on the bed as it prints
cat_z = loc_z0 - cat_f[1] + 0.5;              // the neck's lowest face, 0.5 above the fingers' tips (as the coupon)
tab_at = J2 + 0.75 * (J3 - J2);               // where the thumb tab leaves the forearm
tab_end = tab_at + 32 * [cos(90), sin(90)];   // its pad: straight out toward the operator, past the face
wall_u = [112, J1[0] + 3.5];                  // the shoulder walls along u: from inside the spine's end to past the detent
module at(p, x = 0) translate([x, p[0], p[1]]) children();
module across(d, x0, x1) translate([x0, 0, 0]) rotate([0, 90, 0]) cylinder(d = d, h = x1 - x0);   // a round boss along x
// The upper arm, in its own frame (x across, y along the arm from the shoulder, z its height), as it prints (z + arm_H / 2)
module upper_local() difference() {
    union() {
        for (s = [-1, 1]) hull() {
            translate([s > 0 ? xw - br_t : -xw, -(br_len - br_bump) + br_t / 2, -arm_H / 2]) cube([br_t, br_len - br_t / 2, arm_H]);
            translate([s * (xw - br_t / 2), -(br_len - br_bump) + br_t / 2, -arm_H / 2]) cylinder(d = br_t - 0.02, h = arm_H, $fn = 24);
        }
        translate([-xw, br_bump - 0.5, -arm_H / 2]) cube([2 * xw, 10.5, arm_H]);                 // the crossbar
        for (s = [-1, 1]) translate([s * xw, 0, 0]) mirror([s < 0 ? 1 : 0, 0, 0]) translate([-0.02, 0, 0])
            rotate([0, 90, 0]) cylinder(d1 = bump_d, d2 = bump_d - 2 * bump_h * tan(cone / 2), h = bump_h);
    }
    // the elbow: the bolt's head in a hex pocket from the -x side (it cannot turn), 6 mm of boss left under the forearm
    translate([0, br_bump + 5, 0]) {
        rotate([0, 90, 0]) translate([0, 0, -xw - 1]) cylinder(d = 3.4, h = 2 * xw + 2);
        rotate([0, 90, 0]) translate([0, 0, -xw - 0.01]) rotate([0, 0, 30]) cylinder(d = 6.1 / cos(30), h = 2 * xw - 6 + 0.01, $fn = 6);
    }
}
module upper_arm() color("#2F6FD0") at(J1) rotate([up_a, 0, 0]) upper_local();
module forearm() color("#F08A2B") difference() {
    union() {
        hull() { at(J2) across(14, fa_x[0], fa_x[1]); at(J3) across(14, fa_x[0], fa_x[1]); }
        hull() { at(tab_at) across(10, fa_x[0], fa_x[1]); at(tab_end) across(16, fa_x[0], fa_x[1]); }   // the thumb tab
    }
    at(J2) { across(3.4, fa_x[0] - 1, fa_x[1] + 1); across(7.4, fa_x[1] - 1, fa_x[1] + 1); }          // the bolt; the washer's seat
    at(J3) { across(6.4, fa_x[0] - 1, fa_x[1] + 1); translate([fa_x[1] - 3.2, 0, 0]) rotate([0, 90, 0]) cylinder(d = 7.3 / cos(30), h = 3.3, $fn = 6); }   // the pin's head keyed
}
module head() color("#C0302A") difference() {
    union() {
        translate([-pblock[0] / 2 - 2, head_u, contact_z - pblock[2] / 2 - 2]) cube([pblock[0] + 2 + xw - hd_gap - pblock[0] / 2, pblock[1] + 2.2, pblock[2] + 4]);
        hull() { at(J3) across(13, hd_x[0], hd_x[1]); translate([hd_x[0], head_u + 6, contact_z - pblock[2] / 2 - 2]) cube([hd_x[1] - hd_x[0], 1, pblock[2] + 4]); }
        translate([-loc_x, loc_face, loc_z0]) cube([2 * loc_x, head_u + pblock[1] + 2.2 - loc_face, contact_z - pblock[2] / 2 - 2 - loc_z0 + 0.01]);   // the leg: inside the shoulder walls (x < 10.2) where it passes them,
        translate([0, wall_u[1] + 0.2, loc_z0]) cube([hd_x[1], head_u + pblock[1] + 2.2 - wall_u[1] - 0.2, contact_z - pblock[2] / 2 - 2 - loc_z0 + 0.01]);   // and out to the ear's face past them, so it prints on the bed
        cat_post();
    }
    loc_socket();
    translate([-pblock[0] / 2 - 0.2, head_u - 0.01, contact_z - pblock[2] / 2 - 0.2]) cube([pblock[0] + 0.4, pblock[1] + 0.2, pblock[2] + 0.4]);
    at(J3) across(hd_bore, hd_x[0] - 1, hd_x[1] + 1);                                                  // turns freely on the pin
    translate([0, head_u + 5, contact_z]) rotate([-90, 0, 0]) cylinder(d = 4, h = 20);                 // the pins' wires out
}
// The catch's fork, on the locator: two fingers hanging under it, round-tipped
module cat_fork() for (sx = [-1, 1]) translate([sx < 0 ? -cat_g / 2 - cat_f[0] : cat_g / 2, cat_u0, loc_z0 + 0.01]) hull() {
    translate([0, 0, -cat_f[1] + cat_f[0] / 2]) cube([cat_f[0], cat_f[2], cat_f[1] - cat_f[0] / 2]);
    translate([cat_f[0] / 2, 0, -cat_f[1] + cat_f[0] / 2]) rotate([-90, 0, 0]) cylinder(d = cat_f[0], h = cat_f[2]);
}
// The catch's post, on the head: a keel down from the leg (its +x side a 45-degree roof, the side down as the head prints),
// the neck along -u between the fingers, and the wedge past the fingers' -u face. The keel stays inside x = +-6.8, clear of
// the upper arm's braces (x >= 9.25) as they pass the shoulder.
module cat_post() {
    kz = [cat_z - 1, loc_z0 + 0.01];
    translate([0, 0, kz[0]]) linear_extrude(kz[1] - kz[0])
        polygon([[-3.5, loc_face], [3.5, loc_face], [6.75, loc_face + 2.5], [3.5, loc_face + 5], [-3.5, loc_face + 5]]);
    translate([-cat_neck[0] / 2, cat_u0 - 0.1, cat_z]) cube([cat_neck[0], loc_face - cat_u0 + 0.11, cat_neck[1]]);
    // the wedge, along -u past the fingers' -u face: the 60-degree ramp only where the fingers ride (0.5 inside their inner
    // faces), then in to the neck's width at 50 degrees, so the head prints on its side with no long overhang
    w0 = cat_g / 2; rise = cat_d * 1.05; xi = w0 - 0.5; ramp = (w0 + cat_d - xi) * tan(60);
    xn = cat_neck[0] / 2; back = (xi - xn) / tan(50);
    translate([0, cat_u0 - 0.1, cat_z]) linear_extrude(cat_neck[1])
        polygon([[-w0, 0], [w0, 0], [w0 + cat_d, -rise], [xi, -rise - ramp], [xn, -rise - ramp - back],
                 [-xn, -rise - ramp - back], [-xi, -rise - ramp], [-w0 - cat_d, -rise]]);
}
// a square truncated pyramid along +u, base b at u = 0, height h, 45-degree faces
// (k > 1 tapers it a little faster: the socket's walls then lean just under 45 degrees as the head prints on its side)
module pyr_u(b, h, k = 1) rotate([-90, 0, 0]) linear_extrude(h, scale = (b - 2 * h * k) / b) square(b, center = true);
module loc_socket() translate([0, loc_face - 0.01, stud_z]) {
    pyr_u(stud_b + 2 * sock_room, stud_h + sock_tip + 0.01, 1.01);
    translate([0, 0.01 - sock_ch, 0]) pyr_u(stud_b + 2 * sock_room + 2 * sock_ch, sock_ch + 0.01);   // the mouth's chamfer
}
sb = zb - fit - spine_t;                       // the spine plate's back face
module locator() color("#5A5F6B") difference() {
    union() {
        translate([-loc_x, loc_face - loc_len, loc_z0]) cube([2 * loc_x, loc_len, sb - loc_z0]);
        translate([0, loc_face, stud_z]) pyr_u(stud_b, stud_h);
        cat_fork();
    }
    // the bolt's slot through it, and a pocket for the head and its washer in its back; each ends in a 45-degree point
    // toward +u, which is up as it prints, so neither needs support
    loc_slot(3.4, sb - loc_z0 + 2);
    loc_slot(7.6, 1 + loc_head_d);
}
module loc_slot(d, h) hull() for (sx = [-1, 1]) {
    for (su = [-1, 1]) translate([sx * loc_adj[0], loc_bolt_u + su * loc_adj[1], loc_z0 - 1]) cylinder(d = d, h = h);
    translate([sx * loc_adj[0], loc_bolt_u + loc_adj[1] + d / 2 * sqrt(2), loc_z0 - 1]) cylinder(d = 0.01, h = h);
}
loc_head_d = (sb - loc_z0) + spine_t - loc_bolt_l + 0.6;   // the pocket's depth: the bolt's tip stops 0.6 under the spine's front
m3_nut_af = 5.7;   // M3 nut pocket across flats: drops in, keyed, the bolt pulls it onto the floor (case trap test 2026-12-05, nuts 5.38 AF; CADR-0289)
module loc_nut() translate([0, loc_bolt_u, zb - fit - 2.6]) { rotate([0, 0, 30]) cylinder(d = m3_nut_af / cos(30), h = 2.61, $fn = 6); translate([0, 0, -spine_t]) cylinder(d = 3.4, h = spine_t + 0.1); }
module arm_closed(bought = true) {   // bought = false: the printed parts alone
    upper_arm(); forearm(); head();
    if (bought) color("#111") translate([-pblock[0] / 2, head_u, contact_z - pblock[2] / 2]) cube(pblock);
    if (bought) color("#E0B040") for (k = [0:pin_n - 1]) translate([(k - (pin_n - 1) / 2) * pin_p, u_dock - 0.01, contact_z]) rotate([-90, 0, 0]) cylinder(d = pin_d * 0.6, h = head_u - u_dock + 0.02);
    if (bought) color("#AAA") { at(J2) across(3, xw - 6 - 2, fa_x[1] + 5); at(J2) across(12, fa_x[1] + 1.3, fa_x[1] + 4); at(J3) across(5.8, hd_x[0] - 1, fa_x[1]); }
}
module arm(a = 0) at(J1) rotate([a, 0, 0]) at(-J1) arm_closed();
// The shoulder's outer [ ] on the spine plate: two walls with the cone detents.
module shoulder_frame() for (s = [-1, 1]) difference() {
    translate([s > 0 ? sh_gap / 2 : -sh_gap / 2 - 5, wall_u[0], J1[1] - 10]) cube([5, wall_u[1] - wall_u[0], -0.3 - (J1[1] - 10)]);
    at(J1, s * sh_gap / 2) mirror([s < 0 ? 1 : 0, 0, 0]) translate([-0.01, 0, 0]) rotate([0, 90, 0]) cylinder(d1 = det_d + 0.02, d2 = 0.02, h = det_h + 0.01);
}

// ---- The base: the spine behind the unit, the block under the nest with the carriage's pocket, the shoulder walls, a mic in the
// spine behind the speaker, and a channel that takes the cable and the pins' wires out of the back.
// The base is a skeleton (the shell lane, 2026-11-28: the solid wedge first drawn was a 20 h, 194 g print): a 4 mm spine plate with
// windows, two struts to the desk, and a hollow box under the nest that keeps 2 mm walls round the nest and the carriage.
wall_b = 3.0;                                  // the base's walls (2.0 in the first draft: the maintainer, 2026-11-30, "too optimistic and fragile")
win_x = 20;                                    // the spine windows' outer edge (see spine())
// ---- The base, second draft (the maintainer, 2026-11-30: the skeleton was fragile, sharp-cornered and looked like it would topple).
// Now: a low, wide, rounded plinth (12-03: with a ballast pocket, no steel); the box under the nest stands on it; two rounded fins
// carry the spine. It prints as two parts, each flat on the bed with no support: the LOWER part (plinth, box, fins, the spine's
// short lower end) and the SPINE plate (front face down, the shoulder walls up), joined by four M3 countersunk screws into
// heat-set inserts in the fins, and the pocket's lid. Tipping: tip_check.py (forces at the arm's handle; see factory-test.md §29).
plinth = [150, 175, 12];                       // across, front to back, thick
plinth_y0 = -70;                               // its front edge (desk y): a thumb rest in front of the nest
plinth_r = 22;                                 // corner radius, in plan
edge_r = 3;                                    // the top edge's round; the bottom edge has a 2 mm chamfer for fingers
// No steel (the maintainer, 2026-12-03: "where did the steel come from and how do I afford it"; the 4-6 mm laser-cut sole of
// 2026-11-30..12-02 is gone). The rig is screwed to the bench through the two M4 holes by default. Free-standing, it takes
// weight in the ballast pocket: a tray let into the plinth's top behind the fins, filled with steel BBs (or sand, coins) and
// closed by a printed lid glued on its ledge. Tipping, both ways: tip_check.py.
bal = [110, 50];                               // the ballast pocket, across and front to back
bal_y0 = 44;                                   // its front edge (desk y), behind the fins
bal_r = 10;                                    // its corner radius
bal_floor = 3;                                 // the plinth left under it
lid_t = 1.6; lid_step = 1.5; lid_room = 0.2;   // the lid sits on a ledge lid_step wide, flush with the plinth's top
module bal_plan(o = 0) translate([-bal[0] / 2, bal_y0]) offset(delta = o) rrect(bal, bal_r);
module ballast_cut() {
    translate([0, 0, bal_floor]) linear_extrude(plinth[2]) bal_plan();
    translate([0, 0, plinth[2] - lid_t]) linear_extrude(lid_t + 1) bal_plan(lid_step);
}
module bal_lid() color("#5A5F6B") linear_extrude(lid_t) bal_plan(lid_step - lid_room);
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
// the spine runs from u = -10 to just short of the head's leg: under the shoulder walls (they start at u = 112) and
// the locator's bolt. u_dock + 6 ended it 0.5 mm short of the walls, so they printed as floating islands (2026-12-03)
spine_len = loc_face - 0.7 + 10;
module spine() difference() {
    translate([-spine_w / 2, -10, zb - fit - spine_t]) linear_extrude_z(spine_t) translate([0, 0]) rrect([spine_w, spine_len], 6);
    // two windows, leaving a rim, a middle bar (the mic) and the hinge end solid. They stay within |x| <= win_x, so all six
    // Bumpon feet (calc.scad feet_at, PR 770: nearest |x - 40| = 27, radius 5.59) rest on solid spine, whatever their y
    for (s = [-1, 1]) translate([s > 0 ? 6 : -win_x, 8, zb - fit - spine_t - 1]) linear_extrude_z(spine_t + 2) rrect([win_x - 6, u_dock - 30], 3);
}
module linear_extrude_z(h) linear_extrude(h) children();
block_u0 = car_u0 - car_travel - 2.5 - wall_b;  // the box's lower end: just below the carriage's pocket
module block() translate([-Wd / 2 - fit - 3.3 - wall_b, block_u0, zb - fit - spine_t]) cube([Wd + 2 * (fit + 3.3 + wall_b), -nest_t - block_u0, zf + fit + 3.3 + wall_b - (zb - fit - spine_t)]);
module block_in(d) translate([-Wd / 2 - fit - 3.3 - wall_b + d, block_u0 + d, zb - fit - spine_t + d]) cube([Wd + 2 * (fit + 3.3 + wall_b) - 2 * d, -nest_t - block_u0 - 2 * d, zf + fit + 3.3 + wall_b - (zb - fit - spine_t) - 2 * d]);
module grounded() hull() { children(); linear_extrude(1) projection() children(); }
// a fin: a rounded wall from the plinth up to the spine's back face, flat on top where the spine plate sits
module fin(s) hull() {
    for (u = fin_u) to_desk() translate([s * fin_x, u, zb - fit - spine_t - 2]) cylinder(d = fin_t, h = 2);
    for (u = fin_u) translate([0, 0, plinth[2] - 1]) linear_extrude(1) projection() to_desk() translate([s * fin_x, u, zb - fit - spine_t - 2]) cylinder(d = fin_t + 8, h = 2);
}
// The Qwiic port test (the maintainer, 2026-12-07, CADR-0319; S2 only, the bare form). Two tester boards of our own (rig panel,
// rig-qwiic-l/-r.kicad_pcb: an AT24C02C at 0x50 left, 0x51 right, and a Qwiic socket) sit in a slot on each fin's outer face,
// the socket at the top, its mouth up. A pigtail stays in each tester; its free end reaches the port on that side (calc.scad
// qwiic), so the cable is tied to the rig and cannot be dropped or lost. The pigtail is the wear part (JST-SH is rated about
// 50 matings): spares are in the kit.
// The slot (his 12-07: "rig slots instead of glue"): the board goes in face out at the open mouth above, then slides down
// under two lips that cover its long edges, onto the slot's floor; two crush ribs on the back hold it. The calc's LEFT port
// (calc x = qwiic_in) is on the desk's +x side, the operator's right, because the unit sits upside down: each slot is
// labelled with its tester ("L 50", "R 51"), since the two boards have one outline and only the strap differs.
qt_board = [12, 16, 1.6];                       // the tester: across (the socket edge), tall, thick (rig boards lane, 2026-12-07)
qt_room = 0.2;                                  // room round its edges, a side
qt_lip = [1.1, 1.0];                            // each lip: over the board's edge, and thick (parts start 2.1 in from the edge)
qt_back = 36.2;                                 // the slot's back face, desk x: the fin's face is 39.5-40 here, so the lips are 1.0-1.7 thick
qt_y = 28; qt_z1 = 78;                          // the board's middle along desk y and its top edge (desk z)
module qwiic_slots() for (s = [-1, 1]) mirror([s < 0 ? 1 : 0, 0, 0]) {
    w = qt_board[0] + 2 * qt_room; t = qt_board[2] + 0.3; h = qt_board[1];
    z0 = qt_z1 - h;
    // the channel the board sits in, with two crush ribs left on its back
    difference() {
        translate([qt_back, qt_y - w / 2, z0]) cube([t, w, h + 0.01]);
        for (k = [-1, 1]) translate([qt_back - 0.01, qt_y + k * 3.5 - 0.4, z0]) cube([0.21, 0.8, h]);
    }
    // the window between the lips: the socket and the EEPROM stand out through it
    translate([qt_back + t - 0.01, qt_y - w / 2 + qt_lip[0], z0]) cube([20, w - 2 * qt_lip[0], h + 0.01]);
    // the mouth above, the board's height again, open to the outside; a 55-degree roof, so it prints with no support
    translate([qt_back, 0, 0]) rotate([90, 0, 90]) linear_extrude(20)
        polygon([[qt_y - w / 2, qt_z1], [qt_y + w / 2, qt_z1], [qt_y + w / 2, qt_z1 + h], [qt_y, qt_z1 + h + w / 2 * tan(55)], [qt_y - w / 2, qt_z1 + h]]);
    // the label under the slot, 0.6 deep in the fin's face
    translate([qt_back + 3.2, qt_y, z0 - 8]) rotate([90, 0, 90]) linear_extrude(5)
        mirror([s < 0 ? 1 : 0, 0, 0]) text(s > 0 ? "L 50" : "R 51", size = 4, halign = "center", font = "Liberation Sans:style=Bold");
}
// The testers and their pigtails as they sit in the slots (for the pictures and rigs3d; bought parts, not printed): the
// board, its socket at the top and the EEPROM under it, and the pigtail up to the port on that side of the unit.
qt_port = [board_w / 2, (y_end - qwiic_y) * cos(90 - lean) - (z_bb - qwiic_h / 2) * sin(90 - lean),
           u0 + (y_end - qwiic_y) * sin(90 - lean) + (z_bb - qwiic_h / 2) * cos(90 - lean)];   // the left port's mouth, desk
module qwiic_testers() for (s = [-1, 1]) mirror([s < 0 ? 1 : 0, 0, 0]) {
    x0 = qt_back + 0.15; z0 = qt_z1 - qt_board[1];
    color("#4A1F8C") translate([x0, qt_y - qt_board[0] / 2, z0]) cube([qt_board[2], qt_board[0], qt_board[1]]);
    color("#F2F2EE") translate([x0 + qt_board[2], qt_y - 3.9, qt_z1 - 6.5]) cube([2.9, 7.8, 6.5]);     // SM04B-SRSS-TB
    color("#1D1D20") translate([x0 + qt_board[2], qt_y - 2.8, z0 + 1.1]) cube([1.75, 5.6, 7.4]);       // AT24C02C, SOIC-8
    xs = x0 + qt_board[2] + 1.45;
    path = [[xs, qt_y, qt_z1 - 1], [xs + 1, qt_y, qt_z1 + 12], [qt_port[0] + 8, qt_y - 4, qt_port[2] - 10],
            [qt_port[0] + 6, qt_port[1], qt_port[2]], [qt_port[0] + 0.5, qt_port[1], qt_port[2]]];
    color("#222") for (k = [0:len(path) - 2]) hull() for (q = [path[k], path[k + 1]]) translate(q) sphere(d = 1.6, $fn = 8);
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
    ballast_cut();
    if (bare) qwiic_slots();     // the Qwiic testers (CADR-0319)
    // the cable's groove, from under the box out of the right side
    translate([0, -22, -0.01]) linear_extrude(7) hull() { circle(d = 9.5); translate([plinth[0], 0]) circle(d = 9.5); }
    translate([0, -22, -0.01]) cylinder(d = 9.5, h = 40);
    // two holes to screw the rig to the bench (M4, counterbored): a knock at the arm's top tips a free rig at 3.5 to 5 N
    for (sx = [-1, 1]) translate([sx * 66, 20, -0.01]) { cylinder(d = 4.5, h = plinth[2] + 1); translate([0, 0, plinth[2] - 4]) cylinder(d = 8.5, h = 5); }
    // the thumb rest: a shallow dish in front of the nest, where the other hand holds the rig down at lift-out
    intersection() { translate([0, plinth_y0 + 17, plinth[2] + 60 - 2]) sphere(r = 60, $fn = 96); translate([-50, plinth_y0, 0]) cube([100, 40, plinth[2] + 0.5]); }
}
module spine_plate() color("#5A5F6B") difference() {
    union() { intersection() { spine(); translate([-100, spine_u0, -50]) cube([200, 300, 100]); } shoulder_frame(); }
    csk();
    loc_nut();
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
}
module base() { base_lower(); to_desk() spine_plate(); to_desk() pegs(); to_desk() locator(); }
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
if (view == "locator") rotate([90, 0, 0]) translate([0, -(loc_face - loc_len), 0]) locator();   // its -u face on the bed, the stud up
if (view == "lid") bal_lid();                                            // the ballast pocket's lid, flat on the bed
if (view == "base_lower") union() { base_lower(); to_desk() pegs(); }      // the plinth on the bed
if (view == "base_spine") translate([0, 0, zb - fit]) mirror([0, 0, 1]) spine_plate();   // front face down, the shoulder walls up
// Print orientations: each part flat on the bed, no support.
if (view == "nest") rotate([90, 0, 0]) translate([0, nest_t, 0]) nest();                 // the floor on the bed, the walls up
// the arm, as it prints, no support: the upper arm as the snap coupon's arm, the forearm and the head on their side faces,
// and the head's snap pin
arm_parts = ["upper", "fore", "head", "pin"];
function want(p) = search([p], arm_parts)[0] != [];
if (view == "arm") {
    if (want("upper")) translate([0, 0, arm_H / 2]) upper_local();
    if (want("fore")) translate([60, -100, -fa_x[0]]) rotate([0, -90, 0]) forearm();
    if (want("head")) translate([-40, -110, xw - hd_gap]) rotate([0, 90, 0]) head();
    if (want("pin")) translate([-30, 40, 0]) pin();
}
if (view == "carriage") translate([0, -car_u0, car[2] / 2 - usb_z]) carriage();
if (view == "jaw") rotate([90, 0, 0]) translate([0, -car_u0 - 6.2, -usb_z - car[2] / 2 - 0.8]) jaw();   // on its side
