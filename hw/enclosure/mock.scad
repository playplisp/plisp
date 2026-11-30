// status: draft
// mock.scad - the solid mock calc (the maintainer, 2026-11-27: "solid mock calculator", seeded on the Library's Printable models shelf,
// CADR-0196): the case as one solid, the hull of its two shells, with the keys standing on its face. Nothing inside, no screws:
// it is for holding, for photos and for trying the size in a hand or a pocket. Print it on its back, no support.
// The shape comes from calc.scad (the one source); this file only joins its pieces.
include <calc.scad>
part = "none";
unit = "SH";

module mock() union() { hull() { bottom(); top_shell(); } translate([0, 0, z_seat]) keys(); }
mock();
