# S3 slot-and-press test cradle

The design: `docs/design/factory-test.md` §24. The model: `test-cradle.scad` (status draft), built from
`../../enclosure/calc.scad`.

Make the printable parts (OpenSCAD; STL files are not kept in the repo):

```
openscad -D 'form="bare"'  -D 'view="base"' -o base-bare.stl  test-cradle.scad
openscad -D 'form="shell"' -D 'view="base"' -o base-shell.stl test-cradle.scad
openscad -D 'form="bare"'  -D 'view="nest"' -o nest-bare.stl  test-cradle.scad
openscad -D 'form="shell"' -D 'view="nest"' -o nest-shell.stl test-cradle.scad
openscad -D 'view="arm"'      -o arm.stl      test-cradle.scad
openscad -D 'view="carriage"' -o carriage.stl test-cradle.scad
openscad -D 'view="jaw"'      -o jaw.stl      test-cradle.scad
```

Pictures: render the base to STL first, then `-D 'view="scene"' -D 'base_stl="<path>"' -D arm_a=0` (shut) or
`arm_a=-105` (open), with `--preview` (a full CGAL render of the assembly is slow).

Bought parts: a 3 mm steel pin 40 mm long (the hinge), two 8 x 3 mm disc magnets, a five-pin spring-pin block, two
5 mm compression springs (the carriage), rubber feet, and any USB-C to USB-C cable.
