// status: draft
// dock.scad - the one slot interface that the desk cradle and the class cubby share (CADR-0173, CADR-0218). Include it after calc.scad.
// Calc frame: z = 0 is the calc's back, dock_y0 the lowest point of its bottom end, x = board_w / 2 its middle.
//
// CADR-0218 (the maintainer, ASK-0156: "no tab if it works", the tab as the reserve): the five pads are plated half-holes on the board's own
// bottom edge (J12), wall + clr inside the shell's outside face, on the board's mid-plane. The dock's pins reach in through the shell's
// contact window (shell.scad) past a guide boss: the boss goes into the window, and the window's sides set where the pins land, closer
// than the slot alone can. The calc goes in one way up, keys forward: side rails, so a slot could take it either way up (CADR-0173
// decision 2), wait for a later shell and board (the maintainer, 2026-11-29: "move cubby flip into a future shell and board"; "Rails is a
// compromise solution").

dock_z = (z_bb + z_bt) / 2;          // the pads' centre through the thickness: the board's mid-plane
dock_n = 5; dock_p = 2.54;           // D+, GND, 5 V, GND, D- (CADR-0116)
pad_w = 1.6; pad_t = board_t;        // a pad: across, and through the thickness (the half-hole's plating on the 1.2 mm edge)
dock_y0 = y_flat - arc;              // the bottom end's lowest point, at the middle
edge_in = wall + clr;                // how far the board's edge is inside the end's outside face, at the middle
pin_d = 1.5; pin_tip = 0.9;          // spring pins: body and tip, ASSUMED until a part is chosen
pin_stand = 4.1; pin_travel = 2.0;   // free, out of the slot's floor; and how far a pin goes in. ASSUMED (a long-stroke pin)
pin_press = pin_stand - edge_in;     // how far the pins go in with the calc seated on the floor
// The guide boss on the slot's floor: across, through the thickness, how high; with a lead-in on its top edges.
boss = [14.6, 3.7, 2.0]; boss_lead = 0.5;

// What the shell gives: the window, its height through the thickness (the back's notch from cw_z0 to the split and the front's to cw_top).
dock_win = [2 * cw_half, z_split + cw_top - cw_z0];
assert(abs(cw_z0 + dock_win[1] / 2 - dock_z) < 0.01, "the window is not centred on the pads");
assert(boss[0] <= dock_win[0] - 0.3 + 1e-6 && boss[1] <= dock_win[1] - 0.3 + 1e-6, "the boss is tight in the window: 0.15 a side at least");
assert(boss[2] <= edge_in - 0.4, "the boss reaches the board's edge");
assert(pin_press >= 0.25 * pin_travel && pin_press <= 0.9 * pin_travel, "the pins are pressed too little or too far");
assert((dock_n - 1) / 2 * dock_p + pin_d / 2 <= boss[0] / 2 - 0.6, "an outer pin is near the boss's side");
// How far the guide lets a tip wander (the boss's play in the window), against what keeps the tip whole on its pad.
dock_play = [(dock_win[0] - boss[0]) / 2, (dock_win[1] - boss[1]) / 2];
echo(DOCK_PLAY = dock_play, ON_PAD = [(pad_w - pin_tip) / 2, (pad_t - pin_tip) / 2], PIN_PRESS = pin_press);
assert(dock_play[0] <= (pad_w - pin_tip) / 2 + 1e-6 && dock_play[1] <= (pad_t - pin_tip) / 2 + 1e-6, "the guide lets a tip off its pad");
// The curved end across the five pads: how much higher the outer pads are than the middle one.
pad_rise = arc * 4 * pow((dock_n - 1) / 2 * dock_p / (W - 2 * corner_r), 2);
assert(pad_rise < pin_travel / 4, "the end's curve is a large part of the pins' travel");

function dock_x(k) = board_w / 2 + (k - (dock_n - 1) / 2) * dock_p;
// The pads on the board's edge, to look at.
module dock_pads() color("#E0B040") for (k = [0:dock_n - 1]) translate([dock_x(k) - pad_w / 2, dock_y0 + edge_in - 0.04, z_bb]) cube([pad_w, 0.05, pad_t]);
// The boss, standing on a floor at y0 (the calc's lowest point when it is seated), with its pins' holes.
module dock_boss(y0 = dock_y0) translate([board_w / 2, y0, dock_z]) difference() {
    hull() {
        translate([-boss[0] / 2, -1, -boss[1] / 2]) cube([boss[0], 1 + boss[2] - boss_lead, boss[1]]);
        translate([-boss[0] / 2 + boss_lead, -1, -boss[1] / 2 + boss_lead]) cube([boss[0] - 2 * boss_lead, 1 + boss[2], boss[1] - 2 * boss_lead]);
    }
    for (k = [0:dock_n - 1]) translate([dock_x(k) - board_w / 2, -2, 0]) rotate([-90, 0, 0]) cylinder(d = pin_d + 0.3, h = boss[2] + 3, $fn = 24);
}
// The pins, out of a floor at y0, pressed in by press (0: free).
module dock_pins(y0 = dock_y0, press = pin_press) for (k = [0:dock_n - 1]) translate([dock_x(k), y0, dock_z]) rotate([-90, 0, 0]) {
    color("#C8A030") translate([0, 0, -6]) cylinder(d = pin_d, h = 6 + pin_stand - press - 0.6, $fn = 24);
    color("#E0B040") cylinder(d = pin_tip, h = pin_stand - press, $fn = 24);
}
