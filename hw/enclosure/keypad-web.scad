// status: printable
// keypad-web.scad - the calc's 26 keys as one plastic piece, to test fit and bend (the maintainer said yes to a test print,
// 2026-11-24). Keys face up, flat on the bed, 0.4 mm nozzle, 0.2 mm layers, no supports. It does not slide out of a mould
// (calc.md), so it is for printing only. Sizes come from calc.scad, which is draft.

include <calc.scad>
part = "none";
// rings: the four posts of SH (CS has the first two)
inset = 0.9; web_t = 1.0; arm_w = 0.8; arm_gap = 0.4; spine_w = 1.6; rings = concat(mids, [[15.82, 13.6], [64.18, 13.6]]); bump_d = 1.6;
// bump_gap: the bumps' room under the plate. 0.1 until the maintainer's v4 print (2026-12-02): printed a layer tall, they pressed the web
// down off the plate, which pulled the keys back out of their holes and held the case open
bump_gap = 0.35;
w0 = z_seat; w1 = w0 + web_t; cap0 = w1 + travel + 0.15;
// A ring's hole clears the middle post's four gussets (shell.scad: r 1.4 at z_bt + 0.6, 2.6 at the plate), not only its tube: until
// 2026-11-30 it was mid_top_d + 0.4 across and sat 0.26 into each gusset, so the web stood on the posts and would not go down
// (the maintainer's first print). Room: 0.2 a side, and fdm_fit more when printed.
// Round a middle post the four keys' necks (arm_gap clear) cut the ring into four pieces, each on a spine, which hold the post
// from four sides; web_2d drops any sliver under 0.3 mm that is left.
function gusset_r(z) = 1.4 + (2.6 - 1.4) * (z - (z_bt + 0.6)) / (z_in - (z_bt + 0.6));
// the maintainer's coupon (2026-11-30): cell 2 (fdm_fit 0.2) fits best, and the posts cannot get smaller, so a ring gets ring_more on top:
// the key is held by its hole in the front, not by the ring. The web's sizes are under cap_less below.
ring_more = 0.1;
function post_ring_hole_at(f) = 2 * (gusset_r(w1) + mr * (w1 - w0) + 0.2 + f + ring_more);
// The rings keep the coupon's 0.2 when the front's holes go tighter (fdm_fit 0.05 from 2026-12-01, for ribs of three walls).
fdm_ring = 0.2;
post_ring_hole = post_ring_hole_at(fdm_fit > 0 ? max(fdm_fit, fdm_ring) : 0); post_ring_d = post_ring_hole + 1.8;
// The shoulder from the neck out to the cap rises at 40 degrees from upright (it was 45), from cap0 to the plate's underside, so a
// slicer does not put support under it, where it would be trapped against the web (the maintainer's first print).
shoulder_h = z_in - cap0;
assert(atan((inset - cap_less) / shoulder_h) <= 41, "the cap's shoulder is too flat to print without support");
module neck_2d(r) key_2d(r, -inset);
// The printed caps are cap_less a side smaller than the moulded keys (the maintainer's print of 2026-12-01: the keys did not go into the
// fit 0.2 front, and its ribs cannot get thinner; since then the front is 0.05 and its ribs stronger). The front keeps its holes; the cap's room in them is cap_gap + fdm_fit + cap_less.
cap_less = 0.45;   // 0.15 until the maintainer's second print (2026-12-01): the printed front's grid is not true, so the caps meet slightly wrong holes;
// 0.3 until his v4 print (2026-12-02): some keys still stuck part way in, on small errors in the holes' corners
// That print also found the web too weak: it is 1.0 thick (0.8 until 2026-12-02, 0.6 before), its spines 1.6 wide and its arms 0.8 (1.2 and 0.6 before).
// The smaller caps let the thicker web keep the shoulder under 41 degrees. Each cap's top edge has a 0.6 lead-in (0.4 before),
// so a cap finds a hole that is a little off.
module cap_2d(r, d = 0) key_2d(r, -cap_less + d);
// The main legends stand legend_raise proud of the dish (the maintainer, 2026-11-30: "prefer raised to inset"): two 0.2 mm layers on top
// of the key, in the key's own filament, so one filament prints them. Each stroke grows by legend_grow a side: the bold font's
// thinnest strokes (0.15 of the size, 0.32 on a 2.1 legend) become 0.48 or more, over a 0.4 nozzle's 0.45 line. The SHIFT legends
// (1.9 high, 0.29 strokes, too fine to print raised) are left off: they go on the sticker sheet with the hacker layer.
legend_raise = 0.4; legend_grow = 0.08;
assert(0.15 * 2.1 + 2 * legend_grow >= 0.45, "a raised legend's thinnest stroke is under one 0.4 nozzle line");
module raised_legend(r, c) translate([0, 0, z_seat]) intersection() {
    translate([0, 0, key_top_h - dish_d - 0.1]) linear_extrude(dish_d + legend_raise + 0.2) offset(r = legend_grow, $fn = 16) main_2d(r, c);
    difference() { dish_cyl(r, eps); dish_cyl(r, -legend_raise); }
}
module pcap(r, c) union() { pcap_body(r, c); raised_legend(r, c); }
module pcap_body(r, c) difference() {
    union() {
        translate([0, 0, w0]) linear_extrude(cap0 - w0 + eps) neck_2d(r);
        hull() { translate([0, 0, cap0]) linear_extrude(eps) neck_2d(r); translate([0, 0, cap0 + shoulder_h]) linear_extrude(eps) cap_2d(r); }
        translate([0, 0, cap0 + shoulder_h]) linear_extrude(cap_top - 0.5 - cap0 - shoulder_h) cap_2d(r);
        hull() { translate([0, 0, cap_top - 0.5 - eps]) linear_extrude(eps) cap_2d(r); translate([0, 0, cap_top - eps]) linear_extrude(eps) cap_2d(r, -0.6); }
    }
    translate([0, 0, w0 - eps]) cylinder(d = socket_d, h = socket_h);
    translate([-kx(r, c), -ky(r), 0]) cable_relief();   // the screen's cable loop under the top row (calc.scad)
    translate([0, 0, z_seat]) dish_cyl(r);   // calc.scad's key_top dish; the legends stand on it (raised_legend)
}
gy = [for (r = [0:3]) ((ky(r) - kh(r) / 2) + (ky(r + 1) + kh(r + 1) / 2)) / 2];
bot_y = 0.5; top_y = ky(0) + kh(0) / 2; x0 = 0.9; x1 = 79.1;
module bar(x0, y0, x1, y1, w) hull() { translate([x0, y0]) circle(d = w, $fn = 16); translate([x1, y1]) circle(d = w, $fn = 16); }
module lattice_2d() {
    for (y = gy) bar(x0, y, x1, y, spine_w);
    bar(kx(1, 0), bot_y, kx(1, 4), bot_y, 0.6);
    for (r = [1:4], c = [0:3]) let (x = (kx(r, c) + kx(r, c + 1)) / 2) bar(x, r == 4 ? bot_y : gy[r], x, gy[r - 1], spine_w);
    for (m = rings) translate(m) circle(d = post_ring_d);
    rim_2d();
}
// The rim (v4, the maintainer's print of 2026-12-01: "the keys on the edges are only grounded by the web on their inside faces, which
// means they lift from the outside if you pull at them"). A frame round the whole web: the outer columns' arms lie in its sides,
// and the top and bottom rows' arms run on to it (arms_2d), so every edge key is held from outside too. It keeps rim_wall clear of
// the shell's inner wall (x -0.24 and 80.24, y -0.18 at the bottom bosses), stays under the screen (its edge is at y panel_cy -
// panel_h / 2) and leaves out the span over the screen's cable loop (cable_box). lattice_2d's difference keeps it arm_gap off each neck.
rim_wall = 0.2; rim_l = -0.24 + rim_wall; rim_r = 80.24 - rim_wall; rim_b = -0.18 + rim_wall; rim_t = panel_cy - panel_h / 2 - 0.3;
rim_cable = [cable_x - cable_loop[0] / 2 - 0.5, cable_x + cable_loop[0] / 2 + 0.5];
module rim_2d() difference() {
    union() {
        translate([rim_l, rim_b]) square([1.1, rim_t - rim_b]);
        translate([rim_r - 1.1, rim_b]) square([1.1, rim_t - rim_b]);
        translate([rim_l, rim_b]) square([rim_r - rim_l, 1.0]);
        translate([rim_l, rim_t - 1.1]) square([rim_r - rim_l, 1.1]);
    }
    translate([rim_cable[0], rim_t - 1.2]) square([rim_cable[1] - rim_cable[0], 1.3]);
}
// two arms a key, up its sides: fixed to the rail above (row 0: below) and to the key's far end
module arms_2d(r, c) {
    nx = kw(r) / 2 - inset; ny = kh(r) / 2 - inset; a = arm_gap + arm_w / 2; e = r == 0 ? ny - 1.2 : -ny + 1.2;
    for (s = [-1, 1]) let (ax = s * (nx + a), rim = r == 0 ? rim_t - 0.5 : r == 4 ? rim_b + 0.5 : undef) {
        bar(ax, (r == 0 ? gy[0] : gy[r - 1]) - ky(r), ax, e, arm_w); bar(ax, e, s * (nx - 0.4), e, arm_w);
        // v4: the top and bottom rows' arms run on to the rim, except where the rim stops for the cable
        if (rim != undef && !(r == 0 && kx(r, c) + ax > rim_cable[0] - 0.5 && kx(r, c) + ax < rim_cable[1] + 0.5)) bar(ax, e, ax, rim - ky(r), arm_w);
    }
}
module web_2d() offset(r = 0.15) offset(r = -0.15) difference() {
    intersection() { translate([-0.3, 0]) square([80.6, 100]); union() {
        difference() { lattice_2d(); each_key() offset(arm_gap) neck_2d($r); }
        each_key() arms_2d($r, $c);
        each_key() neck_2d($r);
    } }
    for (m = rings) translate(m) circle(d = post_ring_hole);
}
module bumps() for (r = [0:3], c = [0:3]) let (p = [(kx(1, c) + kx(1, c + 1)) / 2, gy[r]]) if (r != 1 && !(r == 3 && (c == 0 || c == 3))) translate([p[0], p[1], w0]) cylinder(d = bump_d, h = z_in - bump_gap - w0);   // from the web's underside: a bump past a bar's edge would hang
// The plunger's socket is cut after the web joins the keys: until 2026-12-07 the web's slab (web_2d holds each neck) filled it, so
// every key stood socket_h high on its plunger and the bumps had 0.2 under the plate, not bump_gap; a print ate that, and the plate
// pressed the keypad onto the switches (the maintainer's fit of front, keypad, back and the board print: the middle bulged)
module web() difference() {
    union() { each_key() pcap($r, $c); translate([0, 0, w0]) linear_extrude(web_t) web_2d(); bumps(); }
    each_key() translate([0, 0, w0 - eps]) cylinder(d = socket_d, h = socket_h + eps);
}
assert(min([for (r = [0:4]) kw(r)]) > 0, "sizes from calc.scad");
// The accepted printed fit (CADR-0279, the maintainer's v5 print, 2026-12-03: "fit together perfectly and easily, and the web is
// strong"). Change one of these only with a new print and a CADR that supersedes 0279. fdm_fit stays free: the Library prints at
// 0.05, and another printer may need its own (fit-coupon.scad).
assert(cap_less == 0.45 && web_t == 1.0 && inset == 0.9 && bump_gap == 0.35 && cap_gap == 0.2 && fdm_lead == 0.2,
    "the printed keypad's fit is locked by CADR-0279");
out = "web";    // "web" | checks: "x_top", "x_press" (web pressed against the top shell and the screen's cable), each must be empty
if (out == "web") translate([0, 0, -w0]) web();
if (out == "x_top") intersection() { top_shell(); web(); }
if (out == "x_press") intersection() { union() { top_shell(); cable_box(); } each_key() translate([0, 0, -travel]) pcap($r, $c); }
