# The moulded parts: what we ask of the mould

For the factory and its moulder, with the shells' source (`shell.scad`, `calc.scad`, unit `SH`). Draft, status: the
moulder's own DFM report comes first and wins where it differs.

## A two-part mould, nothing more

Every moulded part comes out of a plain two-plate mould, pulled straight along its z: the front shell out of its face,
the back shell out of its back, the keys out of their tops. No side actions, no lifters, no slides.

`mould.py` checks it on every change to the OpenSCAD (the gate, CI and a pre-commit hook): no face hides from the half
it faces (no undercut), and every face of the two shells leans from the pull (draft: 1 degree on outer walls, 0.5 per side
on ribs, bosses and posts). The keys too (2026-11-28): hollow from below, 1 degree on every side, legends pad-printed. A
self-test first shows the check failing a spool and a straight cylinder and passing a cone.

**Rib roots (the maintainer, 2026-11-29).** Every rib, gusset, post and boss meets the wall it stands on with a round fillet:
0.45 mm in the shells (0.28 x the 1.6 mm back floor, 0.32 x the 1.4 mm front plate) and 0.4 mm inside the keys (0.33 x the
1.2 mm key wall). That is the common 0.25 to 0.5 x the wall, at its low end, so the root does not grow into a thick spot
that sinks. It helps the melt flow round the root, takes away the sharp corner a crack starts from, and keeps a printed
rib from snapping along a layer line. `mould.py` fails a rib face that comes down to its wall more steeply than the fillet
allows (`rib_fillet_min` in `mould-rules.toml`), with a self-test of a sharp and a rounded rib. In the steel, these are
the round edges of the core's pockets. The same file reports wall thickness, rib and boss ratios against `mould-rules.toml`.

## Gates: no mark on a visible face (the maintainer, 2026-11-28)

In a two-plate mould the sprue comes in through one half and the runner runs along the parting line. So:

- **Submarine (tunnel) gates** that land on an inside wall or a rib, under the parting line, or
- **edge gates at the parting line**, where the two halves meet,
- never on the face, the back's outside, the keys' tops or the sides.
- Ejector pins push on inside faces only: ribs, bosses, posts, the inside of the walls.
- No three-plate mould and no hot runner unless the DFM report shows one is needed.

Where a gate may go, per part:

| Part | Allowed | Not allowed |
|---|---|---|
| Front shell | A sub gate onto the inside of a side wall below the screen, or onto the key web's ribs from inside; an edge gate on the lip at the parting line, at the bottom end | The face, the window's edge, the key holes' edges, the outside of the sides |
| Back shell | A sub gate onto the inside of a side wall or onto a cell rib; an edge gate at the parting line at the bottom end | The back's outside, the grille, the sides, the USB-C and Qwiic openings |
| Keys | The underside of the flange or the web between keys | The key tops and their legends |

## Not checked by our scripts

Flow, fill, weld lines, warp, cooling and cycle time. The moulder's free DFM report does these.

## For the write-up (the maintainer, 2026-11-28)

The build log and launch story should cover the DFM work, the automated mould checks (`mould.py` and `pull.py`,
run on every OpenSCAD change, with their pictures), and why a two-part mould is the goal: with no side actions or lifters
the tool is cheaper and simpler, cycles are faster, and there are fewer moving steel parts to wear or leave defects.
