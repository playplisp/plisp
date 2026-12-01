# S3 slot-and-press test cradle

The design: `docs/design/factory-test.md` §24. The model: `test-cradle.scad` (status draft), built from
`../../enclosure/calc.scad`.

Make the printable parts (OpenSCAD; STL files are not kept in the repo):

```
openscad -D 'form="bare"'  -D 'view="base_lower"' -o lower-bare.stl  test-cradle.scad
openscad -D 'form="shell"' -D 'view="base_lower"' -o lower-shell.stl test-cradle.scad
openscad -D 'view="base_spine"' -o spine.stl test-cradle.scad
openscad -D 'view="sole"'       -o sole.dxf  test-cradle.scad   # the steel sole, for the laser
openscad -D 'form="bare"'  -D 'view="nest"' -o nest-bare.stl  test-cradle.scad
openscad -D 'form="shell"' -D 'view="nest"' -o nest-shell.stl test-cradle.scad
openscad -D 'view="arm"'      -o arm.stl      test-cradle.scad
openscad -D 'view="carriage"' -o carriage.stl test-cradle.scad
openscad -D 'view="jaw"'      -o jaw.stl      test-cradle.scad
```

**Print the fit coupons first** (2026-12-01): just the nest-to-base joint, cut from the real parts and printed the same
way up, so the layers act as in the full parts. `coupon_base` is a 16 mm slab of the block under the nest, still leaning
back 20 degrees, with the two diamond pegs. `coupon_nest` is the nest's floor and the first 3 mm of its walls, floor on
the bed. Push the nest coupon onto the pegs: it should go on by hand with no force and sit flat with no rock.

```
openscad -D 'form="bare"' -D 'view="coupon_base"' -o coupon-base.stl test-cradle.scad
openscad -D 'form="bare"' -D 'view="coupon_nest"' -o coupon-nest.stl test-cradle.scad
```

The joint (the maintainer's first print, 2026-12-01): diamond pegs, not round ones; 0.25 mm a side round each peg, 0.4 mm a side
round the nest in its pocket; a 45-degree lead-in on the pocket and on each peg's tip; rounded corners. Both mating faces
print as a top face or on the bed, so no support touches them. Too tight or too loose: change `peg_c` and `pocket_c`.

Pictures: render the base to STL first, then `-D 'view="scene"' -D 'base_stl="<path>"' -D arm_a=0` (shut) or
`arm_a=-105` (open), with `--preview` (a full CGAL render of the assembly is slow).

Bought parts: a 3 mm steel pin 40 mm long (the hinge), two 8 x 3 mm disc magnets, a five-pin spring-pin block, two
5 mm compression springs (the carriage), any USB-C to USB-C cable, and for the base (second draft, 2026-11-30): the steel
sole (4 mm, laser-cut from `sole.dxf`, about 700 g), eight M3 x 5.7 heat-set inserts, four M3 x 10 and four M3 x 8
countersunk screws (sole and spine plate), four rubber feet on the sole, and an M3 x 30 screw and nut for the arm.

Checks: `python ../print_check.py` (every part prints with no support) and `python tip_check.py` (closing the arm cannot
tip the rig; the tail that opens it is pressed inside the feet). A knock at the very top of the arm tips a loose rig at
3.5 to 5 N; on the line, screw it to the bench through the two M4 holes.
