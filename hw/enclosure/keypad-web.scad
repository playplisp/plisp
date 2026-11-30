// status: printable
// keypad-web.scad - the calc's 26 keys as one plastic piece, to test fit and bend (the maintainer said yes to a test print,
// 2026-11-24). Keys face up, flat on the bed, 0.4 mm nozzle, 0.2 mm layers, no supports. It does not slide out of a mould
// (calc.md), so it is for printing only. Sizes come from calc.scad, which is draft.

include <calc.scad>
part = "none";
// rings: the four posts of SH (CS has the first two)
inset = 0.9; web_t = 0.6; arm_w = 0.6; arm_gap = 0.4; spine_w = 0.8; rings = concat(mids, [[15.82, 13.6], [64.18, 13.6]]); bump_d = 1.6;
w0 = z_seat; w1 = w0 + web_t; cap0 = w1 + travel + 0.15;
// A ring's hole clears the middle post's four gussets (shell.scad: r 1.4 at z_bt + 0.6, 2.6 at the plate), not only its tube: until
// 2026-11-30 it was mid_top_d + 0.4 across and sat 0.26 into each gusset, so the web stood on the posts and would not go down
// (the maintainer's first print). Room: 0.2 a side, and fdm_fit more when printed.
// Round a middle post the four keys' necks (arm_gap clear) cut the ring into four pieces, each on a spine, which hold the post
// from four sides; web_2d drops any sliver under 0.3 mm that is left.
function gusset_r(z) = 1.4 + (2.6 - 1.4) * (z - (z_bt + 0.6)) / (z_in - (z_bt + 0.6));
post_ring_hole = 2 * (gusset_r(w1) + mr * (w1 - w0) + 0.2 + fdm_fit); post_ring_d = post_ring_hole + 1.8;
// The shoulder from the neck out to the cap rises at 40 degrees from upright (it was 45), from cap0 to the plate's underside, so a
// slicer does not put support under it, where it would be trapped against the web (the maintainer's first print).
shoulder_h = z_in - cap0;
assert(atan(inset / shoulder_h) <= 41, "the cap's shoulder is too flat to print without support");
module neck_2d(r) key_2d(r, -inset);
module pcap(r, c) difference() {
    union() {
        translate([0, 0, w0]) linear_extrude(cap0 - w0 + eps) neck_2d(r);
        hull() { translate([0, 0, cap0]) linear_extrude(eps) neck_2d(r); translate([0, 0, cap0 + shoulder_h]) linear_extrude(eps) key_2d(r); }
        translate([0, 0, cap0 + shoulder_h]) linear_extrude(cap_top - 0.5 - cap0 - shoulder_h) key_2d(r);
        hull() { translate([0, 0, cap_top - 0.5 - eps]) linear_extrude(eps) key_2d(r); translate([0, 0, cap_top - eps]) linear_extrude(eps) key_2d(r, -0.4); }
    }
    translate([0, 0, w0 - eps]) cylinder(d = socket_d, h = socket_h);
    translate([-kx(r, c), -ky(r), 0]) cable_relief();   // the screen's cable loop under the top row (calc.scad)
    translate([0, 0, z_seat]) { dish_cyl(r); legend_3d() { main_2d(r, c); shift_2d(r, c); } }   // the dish and the inlays of calc.scad's key_top
}
gy = [for (r = [0:3]) ((ky(r) - kh(r) / 2) + (ky(r + 1) + kh(r + 1) / 2)) / 2];
bot_y = 0.5; top_y = ky(0) + kh(0) / 2; x0 = 0.9; x1 = 79.1;
module bar(x0, y0, x1, y1, w) hull() { translate([x0, y0]) circle(d = w, $fn = 16); translate([x1, y1]) circle(d = w, $fn = 16); }
module lattice_2d() {
    for (y = gy) bar(x0, y, x1, y, spine_w);
    bar(kx(1, 0), bot_y, kx(1, 4), bot_y, 0.6);
    for (r = [1:4], c = [0:3]) let (x = (kx(r, c) + kx(r, c + 1)) / 2) bar(x, r == 4 ? bot_y : gy[r], x, gy[r - 1], spine_w);
    for (m = rings) translate(m) circle(d = post_ring_d);
}
// two arms a key, up its sides: fixed to the rail above (row 0: below) and to the key's far end
module arms_2d(r, c) {
    nx = kw(r) / 2 - inset; ny = kh(r) / 2 - inset; a = arm_gap + arm_w / 2; e = r == 0 ? ny - 1.2 : -ny + 1.2;
    for (s = [-1, 1]) { bar(s * (nx + a), (r == 0 ? gy[0] : gy[r - 1]) - ky(r), s * (nx + a), e, arm_w); bar(s * (nx + a), e, s * (nx - 0.4), e, arm_w); }
}
module web_2d() offset(r = 0.15) offset(r = -0.15) difference() {
    intersection() { translate([-0.3, 0]) square([80.6, 100]); union() {
        difference() { lattice_2d(); each_key() offset(arm_gap) neck_2d($r); }
        each_key() arms_2d($r, $c);
        each_key() neck_2d($r);
    } }
    for (m = rings) translate(m) circle(d = post_ring_hole);
}
module bumps() for (r = [0:3], c = [0:3]) let (p = [(kx(1, c) + kx(1, c + 1)) / 2, gy[r]]) if (r != 1 && !(r == 3 && (c == 0 || c == 3))) translate([p[0], p[1], w0]) cylinder(d = bump_d, h = z_in - 0.1 - w0);   // from the web's underside: a bump past a bar's edge would hang
module web() { each_key() pcap($r, $c); translate([0, 0, w0]) linear_extrude(web_t) web_2d(); bumps(); }
assert(min([for (r = [0:4]) kw(r)]) > 0, "sizes from calc.scad");
out = "web";    // "web" | checks: "x_top", "x_press" (web pressed against the top shell and the screen's cable), each must be empty
if (out == "web") translate([0, 0, -w0]) web();
if (out == "x_top") intersection() { top_shell(); web(); }
if (out == "x_press") intersection() { union() { top_shell(); cable_box(); } each_key() translate([0, 0, -travel]) pcap($r, $c); }
