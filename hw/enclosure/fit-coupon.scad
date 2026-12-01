// status: printable
// fit-coupon.scad - choose fdm_fit (calc.scad) for your printer before printing the whole case and keypad (the maintainer's first print,
// 2026-11-30: the keys would not all go in, and the webbing would not go over the posts). Four cells side by side, with 0, 0.1, 0.2
// and 0.3 mm more room a side than the mould: each cell is a piece of the front (1.4 mm plate, one key hole with its lead-in, one
// middle post with its gussets) and a tab of the one-piece keypad (one key on a piece of web with its ring round the post).
// view = "plate" (prints face down, like the front) or "tabs" (prints keys up, like the keypad). Sizes from calc.scad and
// keypad-web.scad; the post at the corner of four keys, as in the case; the cell number, inside the plate above its hole, is the
// room in tenths of a mm.
include <keypad-web.scad>
out = "none";
view = "plate";
fits = [0, 0.1, 0.2, 0.3];
pitch = 24;
kr = 1;                                       // a row 1 key: 14.32 x 12.2
// The post where the case has it: at the corner of four keys (calc.scad's mids[0], from key 1 0), its gussets in the gaps
post = mids[0] - [kx(kr, 0), ky(kr)];
cell_y0 = post[1] - 4.5;
cell = [pitch + 0.01, kh(kr) / 2 + 4.0 - cell_y0];
assert(post[0] + 2.6 + m_fillet < pitch / 2 && -kw(kr) / 2 - 1 > -pitch / 2, "the post or the hole is off its cell");

function hole_room(f) = cap_gap + f;
module cell_plate(f, i) difference() {
    union() {
        translate([-cell[0] / 2, cell_y0, z_in]) cube([cell[0], cell[1], plate]);
        m_tube(post[0], post[1], mid_top_d - 0.1, z_in + eps, z_bt + 0.05);
        for (a = [0:90:270]) m_gusset(post[0], post[1], a, 1.4, 2.6, z_in + eps, z_bt + 0.6, 0.6);
    }
    hull() for (q = [0, plate + m_fillet + 0.1]) translate([0, 0, z_top - q]) linear_extrude(eps) key_2d(kr, cap_gap + mr * q);   // as shell.scad
    hull() for (q = [0, plate, plate + m_fillet + 0.1]) translate([0, 0, z_top - q]) linear_extrude(eps) key_2d(kr, hole_room(f) + mr * min(q, plate) - max(0, q - plate));
    // the lead-in, as shell.scad's (every cell has it, cell 0 too), clear of the post's gussets
    difference() {
        hull() for (q = [-0.05, fdm_lead]) translate([0, 0, z_in - q]) linear_extrude(eps) key_2d(kr, hole_room(f) + q);
        translate([post[0], post[1], z_in - fdm_lead - 0.2]) cylinder(r = 2.6 + m_fillet + 0.3, h = fdm_lead + 0.4);
    }
    let (h = z_in - z_split + m_fillet / 2 + 0.05) translate([post[0], post[1], z_split - eps]) cylinder(d1 = 1.5, d2 = 1.5 - 2 * mr * h, h = h);
    translate([0, kh(kr) / 2 + 2.4, z_in - 0.1]) linear_extrude(0.5) mirror([1, 0, 0]) text(str(i), size = 1.8, halign = "center", valign = "center", font = FONT);   // on the inside: it prints facing up, so no bridge
}
module cell_tab(f, c, i) { $r = kr; $c = c;
    hole = post_ring_hole_at(f);   // keypad-web.scad's post_ring_hole at this fit
    pcap_body(kr, c);   // the key carries its cell's number, raised, not its legend (the maintainer read 8 9 ( ) and could not tell the cells apart)
    translate([0, 0, z_seat]) intersection() {
        translate([0, 0, key_top_h - dish_d - 0.1]) linear_extrude(dish_d + legend_raise + 0.2) offset(r = legend_grow, $fn = 16) text(str(i), size = 5, halign = "center", valign = "center", font = FONT);
        difference() { dish_cyl(kr, eps); dish_cyl(kr, -legend_raise); }
    }
    translate([0, 0, w0]) linear_extrude(web_t) difference() {
        union() {
            neck_2d(kr);
            hull() { neck_2d(kr); translate(post) circle(d = hole + 1.8); }   // a whole ring: in the keypad the other keys' necks cut it in four, each on a spine
        }
        translate(post) circle(d = hole);
    }
}
if (view == "plate") translate([0, 0, z_top]) rotate([180, 0, 0]) for (i = [0:3]) translate([i * pitch, 0, 0]) cell_plate(fits[i], i);
if (view == "tabs") translate([0, 0, -w0]) for (i = [0:3]) translate([i * pitch, 0, 0]) cell_tab(fits[i], i, i);
