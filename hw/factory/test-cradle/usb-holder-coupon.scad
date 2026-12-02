// A fit coupon for the universal USB-C plug holder (the maintainer, 2026-12-02: "a universal usb cable end holder that can
// take a variety of cable ends and line them up precisely").
//
// The metal shell does the locating, the plastic only holds. Every USB-C plug's shell is the same 8.34 x 2.56 mm
// (USB Type-C spec); overmoulds differ by brand. So:
//   - the front wall has a slot the shell's size plus 0.1 mm, with a 45-degree lead-in behind it: that sets where the
//     plug points, whatever cable it is on;
//   - the overmould sits in a channel wide and deep enough for any we take (up to 12.6 x 7, calc.scad's relief), with no
//     floor under it, so it never pushes the shell off its line;
//   - two flexure arms in the side walls pinch the overmould from both sides (equal and opposite, so they hold without
//     steering); they are flat beams in the print's plane, so they bend along their layers (PLA is fine: the pads
//     move 1.5 mm at most, under 1% strain).
// Prints flat on its floor, plug axis along y, no support (fdm-joints.md). The real holder floats in the carriage as now.

shell = [8.34, 2.56];      // the plug's shell (spec)
slot_c = 0.05;             // room a side round the shell
om_max = [12.6, 7.0];      // the biggest overmould we take
grip = 9.6;                // the gap between the pads at rest: smaller than the slimmest overmould (about 10 mm)
H = 14;                    // the walls' height
ax = 7.5;                  // the plug's axis above the bed
W = om_max[0] + 2 * 4.6;   // across: channel and two walls (each a 1.4 mm beam, a 1.6 mm relief, a 1.6 mm outer wall)
L = 36;                    // along the plug
front = 3;                 // the front wall
beam = [1.4, 20];          // the flexures: thickness, free length
$fn = 32;

module plan() difference() {
  square([W, L]);
  // the channel
  translate([(W - om_max[0] - 0.8) / 2, front]) square([om_max[0] + 0.8, L]);
  // the reliefs behind each beam, leaving the beam fixed at its back end and free at its front
  for (s = [-1, 1]) translate([W / 2 + s * (om_max[0] / 2 + 0.4 + beam[0] + 0.8) - 0.8, front + 2]) square([1.6, beam[1]]);
  for (s = [-1, 1]) translate([W / 2 + s * (om_max[0] / 2 + 0.4) + (s < 0 ? -beam[0] - 1.6 : 0), front + 2 - 1.2]) square([beam[0] + 1.6, 1.2]);
}
// the pads on the beams' free ends: they stand into the channel, 45-degree ramps both ways along the plug
module pads() for (s = [-1, 1]) translate([W / 2 + s * (om_max[0] / 2 + 0.4), front + 4]) mirror([s < 0 ? 0 : 1, 0])
  polygon([[0, 0], [(om_max[0] - grip) / 2 + 0.4, (om_max[0] - grip) / 2 + 0.4], [(om_max[0] - grip) / 2 + 0.4, 8], [0, 8 + (om_max[0] - grip) / 2 + 0.4]]);

module holder() difference() {
  linear_extrude(H) union() { plan(); pads(); }
  // the shell's slot through the front wall, and its lead-in from behind
  translate([W / 2 - shell[0] / 2 - slot_c, -1, ax - shell[1] / 2 - slot_c]) cube([shell[0] + 2 * slot_c, front + 2, shell[1] + 2 * slot_c]);
  translate([W / 2, front + 0.01, ax]) rotate([90, 0, 0]) linear_extrude(1.0, scale = [(shell[0] + 0.1) / (shell[0] + 2.5), (shell[1] + 0.1) / (shell[1] + 2.5)])
    square([shell[0] + 2.5, shell[1] + 2.5], center = true);
}
holder();
