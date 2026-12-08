// status: draft
// shell.scad - the shell of calc.scad, which includes this file: one shape, moulded (unit "SH") and printed (unit "CS"). It goes
// round the bare board and stock wheels, unchanged (CADR-0158). Both halves slide straight out of a two-part mould and every
// face leans (pull.py). Parting plane: z_split. Below it a face narrows downward, above it upward; the inside too, so a wall keeps
// its thickness. Only the front's screw posts ask post_type; nothing else here may ask which unit it is (shells.py).

m_wall_deg = 2;                        // the walls: 1 to 2 for a smooth finish, 3 for a light texture (DFM review, 2026-11-25; not chosen)
m_rib_deg = 1.1; m_open_deg = 3.1;     // ribs, posts, holes; side openings, where steel meets steel
mw = tan(m_wall_deg); mr = tan(m_rib_deg); mo = tan(m_open_deg);
m_rib_t = 0.75; m_radius = 1.0;        // a rib's free edge; the radius in the floor's corner
// The root of every rib, gusset, post and boss is round (the maintainer, 2026-11-29: "small fillets at the base of ribs and gussets", for melt
// flow, fewer stress risers, and printed ribs that do not snap along a layer line). m_fillet: 0.28 x the floor, 0.32 x the front plate, inside
// the common 0.25 to 0.5 x the wall, at the low end so the root does not grow into a thick spot that sinks. mould.py checks every root.
m_fillet = 0.45;
m_lip_h = 1.5; m_lip_t = 0.95; m_lip_in = 0.2; m_lip_gap = 0.2; m_lip_deg = 3;   // the lip hangs from the top, inside the bottom's rim
seat_z = flat ? sink + (head_d - 3.6) / 2 : head_h;   // the top of a head's seat: a countersink's cone ends at the hole (m_hole0)
// m_hole0 3.6 for M3 (3.45 until the maintainer, 2026-12-07: "the plastic shaft is a little bit tight so they're cutting threads into the plastic")
m_post_d = m3 ? 5.2 : 4.2; m_hole0 = m3 ? 3.6 : 2.45; m_collar_d = head_d + 2.4; m_collar_h = seat_z + 1.4; head_step = 0.2; m_pilot0 = 1.72; corner_d = 4.0;
m_foot = [[15.82, 13.6], [64.18, 13.6]];        // the top's posts that hold the board's lower part down, over key_posts
m_edge_y = [4, 20, 34, 56, 66]; m_edge_top = [22, 30, 50, 58]; m_edge_foot = [27, 53];   // ribs under the board's edge
m_slot = 6.0; m_usb = 8.2; m_qw = 6.0;          // half widths: the wheel's slot, and the gaps in the lip
// Brass insert, M2: SPIROL Series 14 short, tapered (its Inserts for Plastics design guide): 2.92 long, 3.58 over the knurl, the hole 3.12 at
// the mouth and 3.00 at 2.92; 0.8 deeper than the insert is asked (2 pitches). Boss 5.0 is the least (Albany County's chart); SPIROL's best is 2 x 3.58.
ins_hole = m3 ? 4.0 : 3.14; ins_end = m3 ? 3.85 : 3.02; ins_l = m3 ? 3.0 : 2.92; ins_boss = m3 ? 7.0 : 5.0; ins_deep = m3 ? 3.7 : 3.5;
// M3: a short tapered insert, 3.0 long, 4.6 over the knurl, the hole 4.0 at the mouth (ASSUMED: no M3 insert chosen yet). It takes a
// screw 2 shorter than the nut does (ins_screw_l): M3 x 10 flat, M3 x 6 cap.
ins_screw_l = !m3 ? screw_l : flat ? 10 : 6;
// M2 nut, DIN 934: 4.0 across the flats, 1.6 thick. It slides into a side slot in the front's post (nut_trap, 2026-12-06); until then
// the pocket was open at the seam and six sides gripped it (the maintainer, 2026-11-25). nut_w is the pocket across the flats: from the test fixture (part "nut_test"), NOT MEASURED YET.
nut_w = m3 ? 5.5 : 4.0; nut_deep = m3 ? 2.8 : 2.0; nut_wall = 0.9; nut_lead = 0.3; m_flat_y = -0.15;   // m_flat_y: where the lower insert and self-tapping posts stop, beside the keys
nut_test_w = [for (k = [0:8]) 4.20 - 0.05 * k];
m_lo = dial_z - dial_t / 2 - slot_clr; m_hi = dial_z + dial_t / 2 + slot_clr;

assert(m_lip_t + m_lip_gap + 1.04 <= wall + m_lip_in, "the rim outside the lip is thinner than PC can fill");
assert(m_lip_in <= clr - 0.3 + eps, "the lip is too near the board");
assert(m_collar_h - head_h >= 1.1, "a screw head's seat is thin");
assert(m_rib_t + 2 * mr * back_cavity <= 0.62 * floor_t, "a rib's foot is thick: a sink mark on the back");
assert(m_fillet >= 0.25 * max(floor_t, plate) && m_fillet <= 0.5 * min(floor_t, plate), "a root fillet outside 0.25 to 0.5 x the wall");
assert(m_fillet < panel_room, "a root fillet in the front reaches the panel");
assert(m_lo >= back_r - 0.15 && m_hi < z_split, "the wheel slot");
assert(min([for (y = m_edge_y) abs(y - qwiic_y)]) > 4.2 + 1, "an edge rib meets a Qwiic connector");
assert(max(m_edge_y) + 1 < wheel_y - dial_d / 2 - 2, "an edge rib meets a wheel");
assert(nut_deep >= 1.6, "a nut stands out of its pocket");
assert(post_type != "insert" || head_h + ins_screw_l <= z_bt + 0.05 + ins_deep, "a screw reaches the end of its hole");
assert(z_bt + 0.05 + ins_deep <= z_top - 1.0, "the front is thin over an insert");
assert(min([for (x = m_edge_foot) abs(x - 40)]) > 17 / 2 + 1, "an edge rib meets the cradle's pads");

function mz(z) = abs(z - z_split);
module m_slice(z, d) translate([0, 0, z]) linear_extrude(eps) offset(delta = d) outer_2d();
// d is from the drafted outside: 0 is the outside, -wall the inside.
module m_body(z0, z1, d) hull() for (z = [z0, z1 - eps]) m_slice(z, d - mw * mz(z));
module m_outer() hull() {
    for (i = [0:9]) let (a = fdm_edges ? 45 + i * 5 : i * 10, e = 1 - sin(a), q = 1 - cos(a)) {
        m_slice(back_r * q, -back_r * e - mw * mz(back_r * q));
        m_slice(z_top - front_r * q - eps, -front_r * e - mw * mz(z_top - front_r * q));
        m_slice(z_split - eps / 2, 0);
    }
    // fdm_edges (calc.scad): below the rounds' 45 degree points, a chamfer to the bed, 0.9 out for 1 up so it leans under 45 degrees
    if (fdm_edges) let (q = 1 - cos(45), e = 1 - sin(45)) {
        m_slice(0, -back_r * (e + 0.9 * q) - mw * mz(back_r * q));
        m_slice(z_top - eps, -front_r * (e + 0.9 * q) - mw * mz(z_top - front_r * q));
    }
}
// fdm_edges: the seam's reveal, a 45 degree groove: fdm_reveal deep on the front's edge, fdm_reveal_back on the back's (the back's
// rim outside the lip is only about 1.05 mm, so its edge keeps 0.8; the front has about 2.2 there)
module m_reveal() if (fdm_edges) difference() {
    zband(z_split - fdm_reveal_back, z_split + fdm_reveal);
    hull() { m_slice(z_split - fdm_reveal_back, -mw * fdm_reveal_back); m_slice(z_split - eps, -fdm_reveal_back); }
    hull() { m_slice(z_split - eps / 2, -fdm_reveal); m_slice(z_split + fdm_reveal - eps, -mw * fdm_reveal); }
}
module m_cavity() hull() {     // the bottom's, with the corner of the floor round
    for (i = [0:4]) let (a = i * 22.5, q = m_radius * (1 - cos(a))) m_slice(floor_t + q, -wall - m_radius * (1 - sin(a)) - mw * mz(floor_t + q));
    m_slice(z_split, -wall);
}
// The fillet round a root: the 2D child is the foot at z0, the wall it stands on; up: it stands toward +z. Three flat steps of 30
// degrees follow the radius r (a face never turns more than 30 degrees at a joint); k: how much the foot itself leans, so each step
// keeps the same lean as the rib above it. Every face of it leans more than the rib does, so the draft holds.
module m_root(z0, up, r = m_fillet, k = mr) for (i = [0:2]) hull() for (a = [30 * i, 30 * i + 30]) let (t = r * (1 - cos(a)), e = r * (1 - sin(a)))
    translate([0, 0, up ? z0 + t : z0 - t - eps]) linear_extrude(eps) offset(delta = e - k * t) children();
// A block that stands on z0 and is w x l at z1, its free end. z1 < z0: it hangs. f: its root fillet.
module m_block(x, y, w, l, z0, z1, k = mr, f = m_fillet) let (h = abs(z1 - z0), W0 = w + 2 * k * h, L0 = l + 2 * k * h) translate([x, y, 0]) {
    translate([0, 0, z0]) mirror([0, 0, z1 < z0 ? 1 : 0]) linear_extrude(h, scale = [w / W0, l / L0]) square([W0, L0], center = true);
    if (f > 0) m_root(z0, z1 > z0, f, k) square([W0, L0], center = true);
}
module m_tube(x, y, d, z0, z1, f = m_fillet) translate([x, y, 0]) let (D = d + 2 * mr * abs(z1 - z0)) {
    translate([0, 0, min(z0, z1)]) cylinder(d1 = z1 > z0 ? D : d, d2 = z1 > z0 ? d : D, h = abs(z1 - z0));
    if (f > 0) m_root(z0, z1 > z0, f) circle(d = D);
}
module m_cross(x, y, w, z0, z1) { m_block(x, y, w, m_rib_t, z0, z1); m_block(x, y, m_rib_t, w, z0, z1); }
// A gusset at angle a: from a post's middle to r1 at its foot z0, and to r0 at z1. Its root fillet follows its sloping end.
module m_gusset(x, y, a, r0, r1, z0, z1, t = m_rib_t, f = m_fillet) translate([x, y, 0]) rotate(a) {
    h = abs(z1 - z0); up = z1 > z0;
    hull() {
        translate([0, -t / 2 - mr * h, up ? z0 : z0 - eps]) cube([r1, t + 2 * mr * h, eps]);
        translate([0, -t / 2, up ? z1 - eps : z1]) cube([r0, t, eps]);
    }
    // each step: the gusset's own section at that height, grown by the fillet; its end slopes in by (r1 - r0) / h
    if (f > 0) for (i = [0:2]) hull() for (q = [30 * i, 30 * i + 30]) let (s = f * (1 - cos(q)), e = f * (1 - sin(q)), w = t + 2 * mr * (h - s))
        translate([-e, -w / 2 - e, up ? z0 + s : z0 - s - eps]) cube([r1 - (r1 - r0) * s / h + 2 * e, w + 2 * e, eps]);
}
// A slot in a wall that faces x, wider toward the split.
module m_gap(x, y, half, z0, z1 = z_split + 1, g = 0) hull() for (z = [z0, z1])
    translate([x, y, z]) linear_extrude(eps) square([12, 2 * (half + g + mo * (z - z0))], center = true);
module m_sides() for (s = [0, 1]) translate([s * board_w, 0, 0]) mirror([s, 0, 0]) children();   // the left side, and its mirror

// A dish in the outside of each side at the wheel, deepest at the split, so both halves slide out of it. In the top's
// flap, below the split, it gets deeper downward: steel of the other half makes that face.
module m_scoops(flap = false) {
    a = 3 + scoop; k = sqrt(1 - pow(3 / a, 2)); dz = z_split - dial_z;
    m_sides() hull() for (q = [-1, 1]) {
        translate([-clr - wall - 3, wheel_y + q * scoop_l, z_split]) scale([a, scoop_end / k, 3.4 / k]) sphere(1, $fn = 90);
        translate([-clr - wall - 3 + mw * dz, wheel_y + q * (scoop_l + (flap ? 0.3 : -0.3)), dial_z]) scale(flap ? [a - (mw - mr) * dz + 0.02, (scoop_end + 0.4) / k, 4.0 / k] : [a - 0.1, (scoop_end - 0.4) / k, 4.0 / k]) sphere(1, $fn = 90);
    }
}
// The grip ridges: ridge_r at the split, ridge_end_r at z1 (calc.scad).
module m_ridges(z1, r1, z0) m_sides() for (k = [0:ridge_n - 1]) hull() {
    translate([-clr - wall, ridge_y + k * ridge_p, z0]) sphere(ridge_r, $fn = 24);
    translate([-clr - wall + mw * mz(z1) + (ridge_r - r1) / 2 + 0.1, ridge_y + k * ridge_p, z1]) sphere(r1, $fn = 24);
    // a pointed end, 1.5 r1 long so its sides are under 40 degrees from the pull, so a fat ridge's end prints face down and leaves the mould (CADR-0159)
    if (r1 > 0.1) let (z2 = z1 + sign(z1 - z0) * 1.5 * r1) translate([-clr - wall + mw * mz(z2) + (ridge_r - r1) / 2 + 0.1, ridge_y + k * ridge_p, z2]) sphere(0.06, $fn = 12);
}
module m_usb_relief() hull() for (z = [z_split, usb_z - plug_h / 2, usb_z + plug_h / 2]) let (w = plug_w + 0.6 - 2 * mo * mz(z))
    translate([usb_x - w / 2, board_h + clr + wall - relief_d + mr * mz(z), z]) cube([w, 5, eps]);
// Where the lip and its rim stop: the wheels, USB-C and the Qwiic slot. k makes the gap longer.
module m_stop(y, half) hull() for (z = [z_split - 3, z_split + 1]) translate([0, y, z]) linear_extrude(eps)
    square([14, 2 * (half + mr * (z_split - z))], center = true);
module m_lip_gaps(k) {
    m_sides() m_stop(wheel_y, 9.4 + k);
    m_sides() m_stop(qwiic_y, m_qw + k);   // both Qwiic ports, J8 and J9 (only the left had one until 2026-11-29)
    translate([usb_x, board_h, 0]) rotate(90) m_stop(0, m_usb + k);
    if (contact_window) translate([board_w / 2, y_flat - arc, 0]) rotate(90) m_stop(0, cw_half + 1 + k);
}
// Between two outlines: a ring from z_split down to z1. o, i: its outside and inside; lo, li: how much each leans.
module m_ring(z1, o, i, lo, li) difference() {
    hull() for (z = [z_split, z1]) m_slice(z, o - lo * mz(z));
    hull() for (z = [z_split + 0.5, z1 - 0.5]) m_slice(z, i + li * (z_split - z));
}

module m_bottom() difference() {
    union() {
        difference() {
            intersection() { m_outer(); zband(0, z_split); }
            difference() {
                m_cavity();
                // the wall is thicker inside, behind the scoop
                m_sides() hull() for (z = [0, z_split + 1]) translate([-10, wheel_y - pad_l - mr * (z_split - z), z])
                    cube([10 - pad_x + mw * (z_split - z), 2 * (pad_l + mr * (z_split - z)), eps]);
            }
        }
        intersection() { m_ridges(ridge_z_back, ridge_end_r, z_split + 0.1); zband(0, z_split); }
        intersection() {
            m_body(0.5, z_split, -wall + 0.5);
            union() {
                for (x = [0, board_w], y = m_edge_y) m_block(x, y, 2 * ledge_w, m_rib_t, floor_t - eps, z_bb);
                for (x = m_edge_top) m_block(x, board_h, m_rib_t, 2 * ledge_w, floor_t - eps, z_bb);
                for (x = m_edge_foot) m_block(x, y_flat + wall + clr - arc * 0.87, m_rib_t, 2 * ledge_w + 1.5, floor_t - eps, z_bb);
                for (p = posts) {     // on ribs that carry the board's edge
                    m_tube(p[0], p[1], m_post_d, floor_t - eps, z_bb);
                    m_block(p[0], p[1], 8, m_rib_t, floor_t - eps, z_bb);
                    m_block(p[0], p[1], m_rib_t, 9, floor_t - eps, z_bb);
                }
                for (p = corners) {
                    m_tube(p[0], p[1], m_post_d, floor_t - eps, z_bb);
                    m_block(p[0] + (p[0] < 40 ? -3 : 3), p[1], 6, m_rib_t, floor_t - eps, z_bb);
                    m_block(p[0], p[1] + 3, m_rib_t, 6, floor_t - eps, z_bb);
                }
                for (p = mids_back) {
                    m_cross(p[0], p[1], mid_back_w, floor_t - eps, z_bb);
                    for (a = [90, 270, p[0] < board_w / 2 ? 180 : 0]) m_gusset(p[0], p[1], a, 1.9, 3.6, floor_t - eps, z_bb - 1.6);   // none toward the cell
                }
                for (p = screws) m_tube(p[0], p[1], m_collar_d, floor_t - eps, m_collar_h);   // its root fillet took the place of a 0.45 x 0.4 chamfer
                for (q = key_posts) m_cross(q[0], q[1], key_post_d, floor_t - eps, z_bb);
                m_frame(cell_x, cell_y, cell_l, cell_w, cell_clr, m_plug_corner(cell_plug, cell_x, cell_y));
                m_frame(spk_x, spk_y, spk_l, spk_w, spk_clr, m_plug_corner(spk_plug, spk_x, spk_y));
            }
        }
    }
    // the rim that the lip goes into
    difference() {
        m_ring(z_split - m_lip_h - 0.15, -wall - m_lip_in + m_lip_t + m_lip_gap, -wall - 0.6, tan(m_lip_deg), mr);
        m_lip_gaps(0);
    }
    // a countersunk head: its top sink under the face, a 90 degree cone that prints with no bridge, face down
    if (flat) for (p = screws) translate([p[0], p[1], 0]) {
        translate([0, 0, -eps]) cylinder(d1 = head_d + 2 * mr * sink, d2 = head_d, h = sink + 2 * eps);
        translate([0, 0, sink]) cylinder(d1 = head_d, d2 = m_hole0, h = (head_d - m_hole0) / 2);
        translate([0, 0, sink + (head_d - m_hole0) / 2 - eps]) cylinder(d1 = m_hole0, d2 = m_hole0 - 2 * mr * 8, h = 8);
    }
    else for (p = screws) translate([p[0], p[1], 0]) {
        translate([0, 0, -eps]) cylinder(d1 = head_d + 2 * mr * head_h, d2 = head_d, h = head_h);
        // the recess' roof prints as two bridges, one layer each: first across, then square, then the hole is round
        intersection() { cylinder(d1 = head_d, d2 = head_d - 2 * mr * (head_h + head_step), h = head_h + head_step); m_block(0, 0, m_hole0, 10, head_h - 2 * eps, head_h + head_step, f = 0); }
        m_block(0, 0, m_hole0, m_hole0, head_h - 2 * eps, head_h + 2 * head_step, f = 0);   // cuts: no fillet
        translate([0, 0, head_h - 2 * eps]) cylinder(d1 = m_hole0, d2 = m_hole0 - 2 * mr * 8, h = 8);
    }
    grille();
    m_scoops();
    m_wheel_slot();
    m_contact_window();
    // USB-C, open to the split, where the top shell closes it
    translate([usb_x, board_h + clr + wall + 2, 0]) rotate([90, 0, 0]) linear_extrude(wall + 4) hull() {
        for (s = [-1, 1]) translate([s * (usb_w - usb_h) / 2, usb_z]) circle(d = usb_h + 2 * usb_clr);
        for (s = [-1, 1]) translate([s * (usb_w / 2 + usb_clr + mo * 3) - 0.1, z_split + 1]) square([0.2, eps]);
    }
    m_usb_relief();
    m_sides() m_gap(-6, qwiic_y, qwiic_slot_w / 2, z_bb - qwiic_h - 0.8);   // 0.8 under the connector: a plug and its room
}
// Corners round the cell and round the speaker: both are stuck to the board (factory-test.md §17, H3 and H5), so these only hold one
// that comes unstuck. Three corners, not four (the maintainer, 2026-11-29: "won't interfere with the plugs and wires?"): the corner nearest the
// part's plug is left out, as it stood in the plug (J10's GH plug) or across the leads (J3's). leads.py checks the plugs, the leads and
// the room for their slack against both shells.
function m_plug_corner(plug, x, y) = [sign(plug[0] - x), sign(plug[1] - y)];
module m_frame(x, y, l, w, c, drop = [0, 0]) for (sx = [-1, 1], sy = [-1, 1]) if ([sx, sy] != drop) {
    a = l / 2 + c + m_rib_t / 2 + mr * rib_h; b = w / 2 + c + m_rib_t / 2 + mr * rib_h;
    m_block(x + sx * (a - 3.5), y + sy * b, 7.75, m_rib_t, floor_t - eps, floor_t + rib_h);
    m_block(x + sx * a, y + sy * (b - 2.5), m_rib_t, 5.75, floor_t - eps, floor_t + rib_h);
}

// What post_type changes: these two, and nothing outside m_post_zone.
function m_lower(p) = p[1] < 10;
module m_top_post(p) {
    z1 = z_bt + 0.05;
    if (post_type == "nut") difference() {
        nut_post(p, z1, z_in + eps);
        if (m_lower(p)) translate([p[0], p[1], 0]) nut_open();
        translate([panel_cx - panel_w / 2 - 0.1, 10, 0]) cube([panel_w + 0.2, 200, 60]);   // the panel's place
    }
    else difference() {
        m_tube(p[0], p[1], post_type == "insert" ? ins_boss : corner_d, z_in + eps, z1);
        if (m_lower(p)) hull() for (z = [z1 - 1, z_in + 1]) translate([p[0] - 10, m_flat_y - mr * (z_in - z), z]) cube([20, 10, eps]);
    }
    // the flat face's own root fillet, which the cut took away: up to m_fillet past m_flat_y, at the plate only, 1.0 above the keys' flanges
    if (post_type != "nut" && m_lower(p)) translate([p[0], p[1], 0]) m_root(z_in + eps, false) intersection() {
        circle(d = (post_type == "insert" ? ins_boss : corner_d) + 2 * mr * (z_in - z_bt));
        translate([-10, m_flat_y - p[1] - 10]) square([20, 10]);
    }
    if (post_type != "nut") {
        if (m_lower(p)) { m_gusset(p[0], p[1], 270, 5, 5, z_in + eps, z_split + 0.6, 0.6); for (a = [0, 180]) m_gusset(p[0], p[1], a, 2, 4.4, z_in + eps, z_split + 0.6, 0.6); }
        else { m_gusset(p[0], p[1], p[0] < 40 ? 180 : 0, 9, 9, z_in + eps, z_bt + 0.6, 0.6); m_gusset(p[0], p[1], 90, 9, 9, z_in + eps, z_bt + 0.6, 0.6); }
    }
}
module m_top_hole(p) translate([p[0], p[1], z_bt + 0.05]) {
    if (post_type == "insert") translate([0, 0, -eps]) cylinder(d1 = ins_hole, d2 = ins_hole - (ins_hole - ins_end) * ins_deep / ins_l, h = ins_deep);
    if (post_type == "tap") translate([-p[0], -p[1], -z_bt - 0.05]) m_pilot(p);
    // M3: a flat toward the wall at the top corners too (a corner would reach 0.3 into the wall), and no lead-in past the wall's inside
    if (post_type == "nut" && fdm_fit == 0) intersection() {
        nut_pocket(nut_w, nut_hole_end - z_bt - 0.05, m_lower(p) || m3 ? 0 : 30);
        translate([-p[0], -p[1], -z_bt - 0.05]) m_body(z_bt - 1, z_in + 1, -wall - m_lip_in - 0.05);   // inside the lip
    }
    if (post_type == "nut" && fdm_fit > 0) nut_trap(nut_hole_end - z_bt - 0.05, m_lower(p) ? 90 : p[0] < 40 ? 0 : 180, run = m_lower(p) ? 0.6 : nut_run);
}
// The lower posts are cut straight through beside the keys, so the pocket is open there and grips five sides (the maintainer, 2026-11-25: four are plenty).
module nut_open(w = nut_w) translate([-10, w / 2 - 0.05, -1]) cube([20, 10, 40]);
// A nut's post, round, with the walls of nut_wall at the hexagon's corners, and its pocket: open at z = 0, z into the post.
function nut_post_d(w = nut_w) = w / cos(30) + 2 * nut_wall;
module nut_post(p, z0, z1) translate([p[0], p[1], 0]) { translate([0, 0, z0]) cylinder(d = nut_post_d(), h = z1 - z0); m_root(z1 - eps, false, m_fillet, 0) circle(d = nut_post_d()); }
module nut_pocket(w, deep, turn = 30) {     // turn 30: flats to the sides, a corner up; 0: a flat up, for the open posts
    translate([0, 0, -eps]) rotate(turn) cylinder(d = w / cos(30), h = nut_deep + eps, $fn = 6);
    translate([0, 0, -eps]) rotate(turn) cylinder(d1 = (w + 2 * nut_lead) / cos(30), d2 = w / cos(30), h = nut_lead, $fn = 6);
    cylinder(d = m3 ? m_hole0 : 2.3, h = deep);   // M3: on into the plate, past the tip (deep: nut_hole_end)
}
// The trap, printed fronts only (the maintainer, 2026-12-06: "the inside has to hold the nut strongly enough that the screw pulls the shell
// together"): until then the pocket opened at the seam, toward the screw's head, and tightening pulled the nut back out of it. Now
// the nut slides in from the side, dir (the lower posts: toward the keys, where the post is open; the top corners: toward the middle),
// and sits on nut_floor of plastic, which the screw pulls it against. Its flats lie along the slot, so it cannot turn.
// It prints with no support (his: a support in the slot leaves residue that stops the nut): the front prints face down, so the floor
// is a bridge of nut_w + nut_slot_room over the slot, held on three sides. The screw's hole stops one layer (nut_skin) short of the
// slot, so that bridge is whole; the screw pokes through it. The slot's mouth has a lead-in of nut_mouth a side (trap_slot), so a
// string there does not stop the nut. Put the nuts in before the keypad: it covers the lower posts' slots. The moulded front keeps the pocket (a side slot is a side action in the mould).
// M3 (the maintainer, 2026-12-07: "unable to force the nuts in", "lots of debris in the hole"): the slot is 0.2 taller, 0.4 into the
// plate (1.0 of plate stays), for the bridge's sag and strings; and its groove runs on nut_run past the post, a whole nut long, so a
// nut slid along the plate's inside drops into it before it meets the floor's edge. Until then the groove stopped 0.6 past the post:
// a nut on the plate stood 0.05 proud of the floor (0.2 under the screen, and a rib in the way at the top right post). The lower
// posts' slots open into a key hole, so their groove stays 0.6.
nut_floor = 1.0; nut_slot_h = nut_deep - 0.25 + (m3 ? 0.2 : 0); nut_slot_room = m3 ? 0.3 : 0.2;   // M3 5.8 (12-07): the case's nut stuck half way in a 5.7 slot that passed in the trap test
 nut_skin = 0.2; nut_mouth = 0.3;
// M3: the nut is 2.4 thick, so the slot goes 0.2 into the plate (1.2 of it stays) and the tip's hole goes on into the plate, past z_in.
nut_t = m3 ? 2.4 : 1.6; nut_hole_end = max(z_in, head_h + screw_l + 0.2);
assert(head_h + screw_l >= z_bt + 0.05 + nut_floor + nut_t + 0.3, "the screw does not reach through the nut");
assert(nut_hole_end <= z_top - 0.6, "the screw's hole is near the front's face");
assert(!m3 || post_type != "tap", "no M3 self-tapping post yet: m_pilot is M2's");
assert(z_bt + 0.05 + nut_floor + nut_slot_h <= (m3 ? z_top - 1.0 : z_in - 0.4), "the slot is too near the plate");
module nut_trap(deep, dir, w = nut_w + nut_slot_room, skin = nut_skin, run = 0.6) {
    translate([0, 0, -eps]) cylinder(d = m_hole0, h = nut_floor - skin + eps);   // the screw's way into the floor
    translate([0, 0, nut_floor + nut_slot_h - eps]) cylinder(d = m_hole0, h = deep - nut_floor - nut_slot_h);   // and on past the nut, for its tip
    translate([0, 0, nut_floor]) rotate(dir) trap_slot(w, nut_slot_h, nut_post_d() / 2, run, nut_grip);
}
// The slot: the nut's hexagon, flats along x, and a straight slot w wide out of the post (radius r), 0.6 past its face, through
// whatever rib meets the post there; its mouth widens by nut_mouth a side, from nut_mouth inside the face to nut_mouth outside it.
nut_run = m3 ? nut_w / cos(30) + 1.0 : 0.6;
// grip (the maintainer, 2026-12-07: "it can be fairly loose ... the benefit of perfect fit ... is that repair is less likely to lose a nut"):
// two upright ribs, r 0.4, one each side of the slot just past the seated nut's flank (inside the post), standing (w - nut_w + grip) / 2 into it, so the nut
// crosses grip of plastic on the way in and is held once it is home. 0 is no ribs. The grip test (grip_test) prints 0 to 0.3.
nut_grip = m3 ? 0.1 : 0;
module trap_slot(w, h, r, run = nut_run, grip = 0) difference() {
    union() {
        cylinder(d = w / cos(30), h = h, $fn = 6);
        translate([0, -w / 2, 0]) cube([r + run, w, h]);
        hull() { translate([r - nut_mouth, -w / 2, 0]) cube([eps, w, h]); translate([r + nut_mouth, -w / 2 - nut_mouth, 0]) cube([0.6 - nut_mouth, w + 2 * nut_mouth, h]); }
    }
    if (grip > 0) for (s = [-1, 1]) translate([nut_w / cos(30) / 2 - (nut_w / 2 - 0.15) * tan(30) + 0.55, s * (w / 2 + 0.4 - (w - nut_w + grip) / 2), -1]) cylinder(r = 0.4, h = h + 2, $fn = 24);
}
// A 45 degree roof in place of the bridge does not fit: at nut_w wide it is 2.1 deep, and the post is 3.35 tall.
// The trap test (2026-12-06), printed as it lies: the plate on the bed, each post up, its slot's bridge near the top. Each cell is
// [label, nut across the flats, nut thick, screw hole, skin, slot across the flats]. The M3 row is for the nuts on hand; the M2 row is
// the case's own (shell.scad nut_trap), for when M2 nuts come. Each has the case's 1.0 floor over the slot and 0.6 under it, its
// mouth's lead-in, and a hole on to the bed, so any screw length goes through.
trap_cells = [
    [["M3 56", 5.5, 2.4, 3.4, 0.2, 5.6], ["M3 57", 5.5, 2.4, 3.4, 0.2, 5.7], ["M3 58", 5.5, 2.4, 3.4, 0.2, 5.8], ["M3 57o", 5.5, 2.4, 3.4, 0, 5.7]],
    [["M2 41", 4.0, 1.6, m_hole0, 0.2, 4.1], ["M2 42", 4.0, 1.6, m_hole0, 0.2, 4.2], ["M2 43", 4.0, 1.6, m_hole0, 0.2, 4.3], ["M2 42o", 4.0, 1.6, m_hole0, 0, 4.2]]];
module trap_test() {
    pitch = 13; base = plate;
    for (r = [0, 1], k = [0:3]) let (c = trap_cells[r][k], w = c[5], h = c[2] + 0.15, d = w / cos(30) + 2 * nut_wall, top = base + 0.6 + h + nut_floor)
        translate([k * pitch, -16 * r, 0]) {
            difference() {
                union() {
                    translate([-pitch / 2, -8, 0]) cube([pitch, 16, base]);
                    cylinder(d = d, h = top);
                }
                translate([0, 0, -eps]) cylinder(d = c[3], h = base + 0.6 + h + eps);   // under the slot, on to the bed
                translate([0, 0, base + 0.6 + h + c[4]]) cylinder(d = c[3], h = 10);   // the floor's hole, c[4] short of the slot
                translate([0, 0, base + 0.6]) rotate(-90) trap_slot(w, h, d / 2, 0.6);
            }
            translate([0, 6, base - eps]) linear_extrude(0.6) text(c[0], size = 2.4, font = FONT, halign = "center", valign = "center");
        }
}
// The grip test (the maintainer, 2026-12-07, M3 only): four M3 traps as the case's (slot nut_w + nut_slot_room by nut_slot_h, on the
// 1.0 floor, its skin, printed as the front prints), their ribs gripping 0, 0.1, 0.2 and 0.3 (labels G0 to G3). The pick is the
// most grip that still lets a nut in by finger and holds it upside down; nut_grip takes it.
module grip_test() {
    pitch = 13; base = plate; w = nut_w + nut_slot_room; h = nut_slot_h; d = w / cos(30) + 2 * nut_wall; top = base + 0.6 + h + nut_floor;
    assert(m3, "the grip test is M3 only");
    for (k = [0:3]) translate([k * pitch, 0, 0]) {
        difference() {
            union() { translate([-pitch / 2, -8, 0]) cube([pitch, 16, base]); cylinder(d = d, h = top); }
            translate([0, 0, -eps]) cylinder(d = m_hole0, h = base + 0.6 + h + eps);
            translate([0, 0, base + 0.6 + h + nut_skin]) cylinder(d = m_hole0, h = 10);
            translate([0, 0, base + 0.6]) rotate(-90) trap_slot(w, h, d / 2, 0.6, k / 10);
        }
        translate([0, 6, base - eps]) linear_extrude(0.6) text(str("G", k), size = 2.4, font = FONT, halign = "center", valign = "center");
    }
}
// The test fixture: the same post and pocket, the same way up as the front prints, from the widest to the tightest.
// Upper row: whole posts. Lower row: open on one side, as the lower posts are.
// The screw seat test (CADR-0296), two columns as the case stacks them, printed as the front prints: its face on the bed, so
// the nut's floor is the same bridge as the case's, whole under a skin (nut_skin). Left: the countersunk seat (M3 x 12, its top
// 0.3 under the back's face); right: the hex-socket head's recess (M3 x 8, head 5.29 x 3.89). Each screw goes through the
// board's place into an M3 nut in a 5.7 side slot on a 1.0 floor; its tip's hole stops 0.6 under the front's face. Solid
// between: it tests the seat, the length and the nut, not the shells' walls. The first print (2026-12-06) printed back face
// down: the slot's roof was a bridge with the tip's hole through it, and it sagged and came off.
module seat_test() {
    hole = 3.45; w = 5.7; d = 11;
    for (k = [0, 1]) translate([k * 14, 0, z_top]) mirror([0, 0, 1]) difference() {   // case z, mirrored on to the bed
        cylinder(d = d, h = z_top, $fn = 64);
        if (k == 0) {
            translate([0, 0, -eps]) cylinder(d = 6.0, h = sink + eps);
            translate([0, 0, sink - eps]) cylinder(d1 = 6.0, d2 = hole, h = (6.0 - hole) / 2 + eps);
        } else translate([0, 0, -eps]) cylinder(d = 5.7, h = 4.3 + eps);
        translate([0, 0, -eps]) cylinder(d = hole, h = z_bt + 0.05 + nut_floor - nut_skin + eps);   // up to the floor's skin
        translate([0, 0, z_bt + 0.05 + nut_floor]) rotate(90) trap_slot(w, 2.55, d / 2, 0.6);
        translate([0, 0, z_bt + 0.05 + nut_floor + 2.55 - eps]) cylinder(d = hole, h = z_top - 0.6 - (z_bt + 0.05 + nut_floor + 2.55));   // the tip's
        translate([0, -4.3, -eps]) linear_extrude(0.4 + eps) text(k == 0 ? "C" : "H", size = 1.8, font = FONT, halign = "center", valign = "center");
    }
}
module nut_test() {
    n = len(nut_test_w); pitch = 9; base = plate; h = z_in - z_bt - 0.05;
    difference() {
        union() {
            translate([-5, -14.5, 0]) cube([pitch * (n - 1) + 10, 24.5, base]);
            for (k = [0:n - 1], r = [0, 1]) translate([k * pitch, -9 * r, base - eps]) difference() {
                cylinder(d = nut_post_d(nut_test_w[k]), h = h + eps);
                if (r == 1) translate([0, 0, 1 + eps]) rotate(180) nut_open(nut_test_w[k]);
            }
        }
        for (k = [0:n - 1], r = [0, 1]) translate([k * pitch, -9 * r, base + h]) mirror([0, 0, 1]) nut_pocket(nut_test_w[k], h + base + 1, r == 1 ? 0 : 30);   // through the plate, to push a nut back out
    }
    for (k = [0:n - 1]) translate([k * pitch, 6.8, base - eps]) linear_extrude(0.6) text(str(round(nut_test_w[k] * 100)), size = 3.2, font = FONT, halign = "center", valign = "center");
}
module m_pilot(p) translate([p[0], p[1], z_split - eps]) {
    cylinder(d1 = m_pilot0, d2 = m_pilot0 - 2 * mr * (z_in - z_split), h = z_in - z_split);
    cylinder(d1 = 2.3, d2 = 1.5, h = 0.4);   // the screw's way in
}
module m_post_zone() for (p = concat(corners, posts)) translate([p[0] - 9, p[1] - 9, z_bt]) cube([18, m_lower(p) ? 9 + 5.6 : 18, m_zone_top - z_bt + 0.5 + eps]);   // 0.5: the front is drawn that much higher for shells.py
// Up to the front plate, or to the insert's hole where it goes into a thin front (front_grow 0: 0.14 mm into it).
m_zone_top = max(z_in, z_bt + 0.05 + ins_deep, nut_hole_end);   // M3: the nut pocket's hole goes on past z_in
// The wheel sits below the split, so the back has a slot open to the split, and this flap of the front comes down into it and
// closes it over the dial: the two halves meet round the wheel (the maintainer, 2026-11-25).
// A study (the maintainer, 2026-11-26: a desk cradle and the class case meet five pads centred on the bottom end): a window in the back's bottom
// end, open to the split like the USB-C, through which a tab of the board or a side-facing contact part (CADR-0173, option D or C) brings the pads out.
// CADR-0218 (the maintainer, ASK-0156: no tab if it works): the pads are plated half-holes on the board's own bottom edge, and the dock's pins
// reach in through this window past a guide boss (dock.scad) that the window locates. The window is centred on the board's mid-plane
// (dock_z); a calc that goes in either way up is for a later shell and board (the maintainer, 2026-11-29).
contact_window = true; cw_half = 7.5; cw_z0 = 5.8;   // on (the maintainer, 2026-11-29: "no bottom pins"): the window CADR-0173 asks for
module m_contact_window() if (contact_window) translate([board_w / 2, y_flat - arc, 0]) rotate(90) m_gap(0, 0, cw_half, cw_z0);
// and its top, in the front: cw_top above the split, narrowing upward, so the pins at the board's middle have room
cw_top = 1.4;
assert(abs((cw_z0 + z_split + cw_top) / 2 - (z_bb + z_bt) / 2) < 0.01, "the contact window is not centred on the board's mid-plane");
module m_contact_window_top() if (contact_window) translate([board_w / 2, y_flat - arc, 0]) rotate(90) hull() for (z = [z_split - 1, z_split + cw_top])
    translate([0, 0, z]) linear_extrude(eps) square([12, 2 * (cw_half + mo * (z_split - cw_z0) - mo * max(0, z - z_split))], center = true);   // as wide as the back's window at the split
module m_wheel_slot() m_sides() m_gap(-6, wheel_y, m_slot, m_lo);
module m_flap() m_sides() intersection() {
    hull() for (z = [m_hi, z_split]) translate([-clr - wall + mw * mz(z), wheel_y - 20, z]) cube([wall + clr - pad_x - (mw + mr) * mz(z), 40, eps]);
    m_gap(-6, wheel_y, m_slot, m_lo, z_split + eps, -0.2);
}
module m_top() difference() {
    union() {
        difference() {
            intersection() { m_outer(); zband(z_split, z_top); }
            hull() { m_slice(z_split - eps, -wall - m_lip_in); m_slice(z_in - eps, -wall - m_lip_in - mw * mz(z_in)); }
        }
        intersection() { m_ridges(ridge_z_front, ridge_end_r, z_split - 0.1); zband(z_split, z_top); }
        difference() { m_ring(z_split - m_lip_h, -wall - m_lip_in + m_lip_t, -wall - m_lip_in, tan(m_lip_deg), mr); m_lip_gaps(0.3); }
        m_flap();
        intersection() {
            m_body(z_split - 0.1, z_top - 0.6, -wall - m_lip_in + 0.5);
            union() {
                for (p = concat(corners, posts)) m_top_post(p);
                for (p = mids) {
                    m_tube(p[0], p[1], mid_top_d - 0.1, z_in + eps, z_bt + 0.05);
                    for (a = [0:90:270]) m_gusset(p[0], p[1], a, 1.4, 2.6, z_in + eps, z_bt + 0.6, 0.6);
                }
                for (p = m_foot) m_cross(p[0], p[1], 2.0, z_in + eps, z_bt + 0.05);
                // panel corners
                for (sx = [-1, 1], sy = [-1, 1]) let (z = z_bt + panel_gap + 0.4, k = 0.4 + mr * (z_in - z), x = panel_cx + sx * (panel_w / 2 + 0.3), y = panel_cy + sy * (panel_h / 2 + 0.3)) {
                    m_block(x + sx * k, sy > 0 ? y - 1.2 : panel_cy - panel_h / 2 + 2.15, 0.8, 4, z_in + eps, z);
                    // below the module the top key row is 0.1 away (revision 2): no rib across its lower edge, only up its sides
                    if (sy > 0) m_block(x - sx * 1.2, y + sy * k, 4, 0.8, z_in + eps, z);
                }
            }
        }
    }
    let (h = plate + 0.1, w = win_w + 2 * mr * h, l = win_h + 2 * mr * h) translate([board_w / 2, win_y, z_in - 0.1])
        linear_extrude(h + eps, scale = [win_w / w, win_h / l]) square([w, l], center = true);
    // the keys' holes, on m_fillet past the plate: a root fillet never reaches into a key's way. Printed, the wider hole closes in at
    // 45 degrees below the plate instead (a flat end there would leave a ledge on the middle posts' gussets), clear of the 40 degree
    // shoulder of the printed keypad's caps
    each_key() hull() for (q = [0, plate + m_fillet + 0.1]) translate([0, 0, z_top - q]) linear_extrude(eps) key_2d($r, cap_gap + mr * q);
    if (fdm_fit > 0) each_key() hull() for (q = [0, plate, plate + m_fillet + 0.1]) translate([0, 0, z_top - q]) linear_extrude(eps)
        key_2d($r, cap_gap + fdm_fit + mr * min(q, plate) - max(0, q - plate));
    // printed only: the holes' corners square (the maintainer's v4 print, 2026-12-02: small errors in a hole's corner stopped a key; with
    // straight ribs crossing, a round cap corner has room to spare there), but round as before beside the middle posts and the feet's
    // crosses, which stand where four holes meet
    if (fdm_fit > 0) difference() {
        each_key() hull() for (q = [0, plate, plate + m_fillet + 0.1]) translate([0, 0, z_top - q]) linear_extrude(eps)
            let (d = cap_gap + fdm_fit + mr * min(q, plate) - max(0, q - plate)) square([kw($r) + 2 * d, kh($r) + 2 * d], center = true);
        for (p = concat(mids, m_foot)) translate([p[0], p[1], z_in - m_fillet - 0.5]) cylinder(r = mid_top_d / 2 + 0.3, h = plate + m_fillet + 1);
    }
    // printed only: a 45 degree lead-in under each key hole, so a key finds its hole from inside; kept inside the front's walls
    // and clear of the middle posts' gussets, the feet's crosses, the lower posts' flat faces and the panel's corner ribs (with their fillets), so it leaves no ledge under them
    if (fdm_fit > 0) intersection() {
        each_key() hull() for (q = [-0.05, fdm_lead]) translate([0, 0, z_in - q]) linear_extrude(eps) key_2d($r, cap_gap + fdm_fit + q);
        translate([0, 0, z_in - fdm_lead - 0.1]) linear_extrude(2 * fdm_lead + 0.2) difference() {
            offset(delta = -wall - m_lip_in - mw * mz(z_in) - 0.05) outer_2d();
            for (p = mids) translate(p) circle(r = 2.6 + m_fillet + 0.3);
            for (p = m_foot) translate(p) circle(r = 1.0 + m_fillet + 0.5);
            for (p = posts) if (m_lower(p)) translate([p[0] - 4.4 - m_fillet - 0.5, p[1] - 10]) square([2 * (4.4 + m_fillet + 0.5), m_flat_y - p[1] + 10 + m_fillet + 0.3]);
            for (sx = [-1, 1], sy = [-1, 1]) translate([panel_cx + sx * (panel_w / 2 + 0.3), panel_cy + sy * (panel_h / 2 + 0.3)]) square(2 * (1.2 + 0.4 + m_fillet + 0.3), center = true);
        }
    }
    for (p = concat(corners, posts)) m_top_hole(p);
    // a core, so that it does not sink; on m_fillet / 2 + 0.05 into the plate, so its end is not a corner at the plate's face (mould.py)
    for (p = mids) let (h = z_in - z_split + m_fillet / 2 + 0.05) translate([p[0], p[1], z_split - eps]) cylinder(d1 = 1.5, d2 = 1.5 - 2 * mr * h, h = h);
    m_scoops(true);
    m_usb_relief();
    m_contact_window_top();
}

// The names that calc.scad and the site's look-alike use.
module bottom() difference() { m_bottom(); m_reveal(); }
module top_shell() difference() { m_top(); m_reveal(); }
module outer_solid() m_outer();
module scoops() { m_scoops(); }
module side_ridges() { intersection() { m_ridges(ridge_z_back, ridge_end_r, z_split + 0.1); zband(0, z_split); } intersection() { m_ridges(ridge_z_front, ridge_end_r, z_split - 0.1); zband(z_split, z_top); } }
module grille() for (i = [-4:4]) translate([spk_x + i * 2.6, spk_y, 0]) hull() for (q = [-1, 1])
    translate([0, q * (6.5 - abs(i) * 0.6), -eps]) cylinder(d1 = 1.4, d2 = 1.4 + 2 * mr * (floor_t + 0.1), h = floor_t + 0.1, $fn = 20);
