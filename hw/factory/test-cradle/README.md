# S3 slot-and-press test cradle

The design: `docs/design/factory-test.md` §24. The model: `test-cradle.scad` (status draft), built from
`../../enclosure/calc.scad`.

Make the printable parts (OpenSCAD; STL files are not kept in the repo):

```
openscad -D 'form="bare"'  -D 'view="base_lower"' -o lower-bare.stl  test-cradle.scad
openscad -D 'form="shell"' -D 'view="base_lower"' -o lower-shell.stl test-cradle.scad
openscad -D 'view="base_spine"' -o spine.stl test-cradle.scad
openscad -D 'view="lid"'        -o lid.stl   test-cradle.scad   # the ballast pocket's lid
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
`arm_a=-110` (open), with `--preview` (a full CGAL render of the assembly is slow).

Bought parts: an M3 x 16 hex bolt, an M3 wing nut, an M3 flat washer and an M3 spring washer (the arm's elbow), a
five-pin spring-pin block (glued into the head), two
5 mm compression springs (the carriage), any USB-C to USB-C cable, and for the base: four M3 x 5.7 heat-set inserts and
four M3 x 10 countersunk screws (the spine plate), four rubber feet, and two M4 wood screws to hold it to the bench.
There is no steel (2026-12-03): the rig is screwed down by default. To stand it free, fill the ballast pocket behind the
fins with steel BBs (about 190 g; sand or coins also work), then glue its lid on.

The arm (fourth draft, 2026-12-02, the maintainer's option A): three joints, all turning about the same direction. The
shoulder snaps into two walls on the spine plate (fdm-joints.md §4, 0.65 mm preload); the elbow, behind the rig, is set
once with the wing nut; the head turns freely on a printed snap pin just behind the pin block, so it lies flat on the
docking end by itself. The thumb tab leaves the forearm three quarters of the way from the elbow to the head. One plate:
upper arm, forearm, head and the head's pin.

Checks: `python ../print_check.py` (every part prints with no support) and `python tip_check.py` (the rig stands on its
feet, empty or with the pocket full, and the tail that opens it is pressed inside the feet). A loose rig is light: closing
the arm tips it at about 2.7 N empty and 5.3 N with the pocket full, and a knock at the arm's top at 1 to 2 N. So screw
it to the bench through the two M4 holes, or hold the thumb rest while you close the arm.
