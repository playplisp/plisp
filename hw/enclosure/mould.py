"""Can a two-part mould make it? The moulded parts of calc.scad (unit "SH"), pulled along z, against mould-rules.toml.

    uv run --frozen --project hw python hw/enclosure/mould.py             # the three moulded parts, the gate
    uv run --frozen --project hw python hw/enclosure/mould.py --pictures  # also out/mould/<part>.png
    uv run --frozen --project hw python hw/enclosure/mould.py a.stl ...   # any STL, pulled along z
    uv run --frozen --project hw python hw/enclosure/mould.py a.step ...  # any STEP (build123d, hw/cad): the same mesh checks on its
                                                                          # tessellation, plus an exact B-rep draft check (no mesh noise)

Per part, with trimesh (the maintainer, 2026-11-28: "use the scriptable trimesh and have it run only when the openscad changes"):
- undercut: a face that faces one mould half but cannot see it (a ray from it along the pull hits the part);
- draft: a face that leans less than draft_outer (outer walls) or draft_inner (ribs, bosses, posts) from the pull;
- walls: the thickness behind each face (a ray into the part), against wall_min and wall_max;
- ribs: an inner face's thickness against the nominal wall, between rib_min and rib_max;
- bosses: the insert boss's diameter and wall, from calc.scad's numbers;
- rib roots: every rib, gusset, post and boss that stands on the floor (the back), the plate (the front) or the roof (the keys) meets
  it with a fillet of at least rib_fillet_min x that wall (the maintainer, 2026-11-29). A sharp root, or one rounded less than that, fails.
Which of these fail the check is `enforce` in mould-rules.toml; the others print as notes.
Not checked (said in the report): rib height, rib spacing, flow, fill, warp. pull.py is the older column
check of the same pull; both run in the gate.
"""

import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

import numpy as np
import trimesh

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "tools" / "hw"))
from gate import find_tool  # noqa: E402

RULES = tomllib.loads((HERE / "mould-rules.toml").read_text(encoding="utf-8"))
PARTS = {"top": "front shell", "bottom": "back shell", "keys": "keys"}
NOT_CHECKED = "rib height, rib spacing, flow, fill, warp"


def rules(profile="production"):
    return {**RULES["common"], **RULES["production"], **RULES.get(profile, {})}


def scad(*args):
    done = subprocess.run([str(find_tool("openscad")), "--backend=Manifold", *args], capture_output=True, text=True)
    if done.returncode:
        raise SystemExit(f"mould: OpenSCAD failed ({done.returncode}): {done.stderr[-2000:]}")
    return done


def params():
    """calc.scad's numbers the boss and rib rules need."""
    with tempfile.TemporaryDirectory() as tmp:
        f = Path(tmp) / "p.scad"
        f.write_text(f'include <{(HERE / "calc.scad").as_posix()}>\npart = "none";\n'
                     'echo(MOULD = [wall, plate, floor_t, ins_boss, ins_hole, m_rib_t, key_wall, key_hollow_h, [for (p = screws) [p[0], p[1], head_d / 2 + 0.05]]]);\n', encoding="utf-8")
        out = scad("-D", "legend_inlay=false", "-o", str(Path(tmp) / "p.echo"), str(f))   # the moulded keys have no inlay: their hollow is deeper
        text = (Path(tmp) / "p.echo").read_text() + out.stderr
    vals = eval(text.split("MOULD = ")[1].split("\n")[0])
    return dict(zip(["wall", "plate", "floor_t", "ins_boss", "ins_hole", "rib_t", "key_wall", "key_hollow_h", "screws"], vals))


CHUNK = 500   # rays at a time: all at once took over 13 GB on the back shell; 4000 still peaked at 5.2 GB, which Fedora's oomd killed (12-23); 500 peaks at 1.9 GB, same output, same time


def first_hit(mesh, origins, dirs, faces=False):
    """Distance to the first hit along each ray, inf where none (and the face hit, -1 where none)."""
    d = np.full(len(origins), np.inf)
    f = np.full(len(origins), -1)
    for k in range(0, len(origins), CHUNK):
        o, v = origins[k:k + CHUNK], dirs[k:k + CHUNK]
        loc, ray, tri = mesh.ray.intersects_location(o, v, multiple_hits=False)
        if len(ray):
            d[k + ray] = np.linalg.norm(np.reshape(loc, (-1, 3)) - o[ray], axis=1)
            f[k + ray] = tri
    return (d, f) if faces else d


def near_hull(hull, points, band):
    out = np.zeros(len(points), bool)
    for k in range(0, len(points), CHUNK):
        out[k:k + CHUNK] = np.abs(trimesh.proximity.signed_distance(hull, points[k:k + CHUNK])) < band
    return out


def thickness(mesh):
    """The material behind each face: the least of the ray straight in and the two chords across it in x and y (so the
    top of a 2 mm rim measures 2, not its height). And the face the straight ray comes out of."""
    n, c = mesh.face_normals, mesh.triangles_center
    inside = c - n * 0.01
    t, back = first_hit(mesh, inside, -n, faces=True)
    for axis in (np.array([1.0, 0, 0]), np.array([0, 1.0, 0])):
        d = np.tile(axis, (len(c), 1))
        across = first_hit(mesh, inside, d) + first_hit(mesh, inside, -d)
        t = np.minimum(t, np.where(np.abs(n @ axis) < 0.7, across, np.inf))
    return t, back


def thin_roots(mesh, wall, root, r):
    """The rib faces that come down to the wall they stand on with less than the fillet the rules ask. root: (z of that wall's face,
    +1 if the ribs stand toward +z, -1 toward -z, the wall's own thickness). A fillet of radius f in 30 degree steps (shell.scad
    m_root) turns steeper than 60 degrees from the wall only f / 2 out from it; a rib face that is steeper than that nearer the
    wall is a sharp root or too small a fillet. A face that goes on through the wall is a hole, not a rib; so is one inside a screw's
    hole (holes: [x, y, r]), where the recess's roof prints as bridges just above the floor."""
    z0, up, t, *rest = root
    c = mesh.triangles_center
    in_hole = np.zeros(len(c), bool)
    for x, y, rad in (rest[0] if rest else []):
        in_hole |= np.hypot(c[:, 0] - x, c[:, 1] - y) < rad
    tri = mesh.triangles[:, :, 2] * up
    lo, hi = tri.min(axis=1) - z0 * up, tri.max(axis=1) - z0 * up
    # a face is part of the flat facet it lies in: a hole's wall, cut through a fillet, is one facet with the rest of the hole
    for f in mesh.facets:
        lo[f] = lo[f].min()
    steep = np.abs(mesh.face_normals[:, 2]) < 0.5
    near = r["rib_fillet_min"] * t / 2 - 0.01
    return steep & ~wall & ~in_hole & (lo > -0.01) & (lo < near) & (hi - lo > r["sliver"])   # a sliver is the edge of a hull step


def check(mesh, nominal, r, root=None):
    """Each face's class, and a list of (rule, faces mask, note)."""
    n, c, area = mesh.face_normals, mesh.triangles_center, mesh.area_faces
    tall = np.ptp(mesh.triangles[:, :, 2], axis=1) > r["sliver"]
    hull = mesh.convex_hull
    outer = near_hull(hull, c, r["outer_band"])
    # undercut: faces up must see +z, faces down must see -z
    up, down = n[:, 2] > 1e-3, n[:, 2] < -1e-3
    z = np.array([0, 0, 1.0])
    under = np.zeros(len(n), bool)
    for m, d in ((up, z), (down, -z)):
        idx = np.nonzero(m)[0]
        if len(idx):
            under[idx] = np.isfinite(first_hit(mesh, c[idx] + n[idx] * 0.01, np.tile(d, (len(idx), 1))))
    lean = np.degrees(np.arcsin(np.clip(np.abs(n[:, 2]), 0, 1)))
    need = np.where(outer, r["draft_outer"], r["draft_inner"])
    undrafted = tall & (lean < need - 0.02)
    thick, back = thickness(mesh)
    # a wall has the outside on one of its two faces; a rib, boss or post has inside faces on both
    wall = outer | ((back >= 0) & outer[np.maximum(back, 0)])
    thin = wall & np.isfinite(thick) & (thick < r["wall_min"] - 0.02)
    fat = np.isfinite(thick) & (thick > r["wall_max"] + 0.02)
    rib = ~wall & np.isfinite(thick) & (thick < nominal * 0.9)
    rib_fat = rib & (thick > nominal * r["rib_max"] + 0.02)
    rib_thin = rib & (thick < nominal * r["rib_min"] - 0.02)
    found = [("undercut", under, "faces one half and cannot leave it"),
             ("draft", undrafted, f"leans under {r['draft_outer']} degree (outer) or {r['draft_inner']} (ribs, bosses)"),
             ("thin wall", thin, f"under {r['wall_min']} mm"),
             ("thick spot", fat, f"over {r['wall_max']} mm: sinks"),
             ("rib too thick", rib_fat, f"over {r['rib_max']:.0%} of the {nominal} mm wall: sink behind it"),
             ("rib too thin", rib_thin, f"under {r['rib_min']:.0%} of the {nominal} mm wall: may not fill")]
    if root is not None:
        found.append(("sharp rib root", thin_roots(mesh, wall, root, r),
                      f"a rib meets its {root[2]} mm wall with no fillet, or one under {r['rib_fillet_min']} x the wall"))
    return {"outer": outer, "wall": wall, "thick": thick, "area": area, "centre": c}, found


def bosses(p, r):
    out = []
    od, hole = p["ins_boss"], p["ins_hole"]
    if od < r["boss_od_min"] * hole:
        out.append(f"insert boss {od} mm round a {hole} mm hole: {od / hole:.2f} x the hole, the rule is {r['boss_od_min']} x")
    w = (od - hole) / 2
    if w > r["boss_wall_max"] * p["wall"]:
        out.append(f"insert boss wall {w:.2f} mm: over {r['boss_wall_max']:.0%} of the {p['wall']} mm wall, sink")
    return out


def picture(mesh, found, path, title):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    from mpl_toolkits.mplot3d.art3d import Poly3DCollection
    colour = np.tile([0.78, 0.78, 0.82, 1.0], (len(mesh.faces), 1))
    paint = {"undercut": [0.85, 0.1, 0.1, 1], "draft": [0.95, 0.7, 0.1, 1], "thin wall": [0.2, 0.4, 0.95, 1],
             "thick spot": [0.6, 0.2, 0.8, 1], "rib too thick": [0.6, 0.2, 0.8, 1], "rib too thin": [0.2, 0.4, 0.95, 1],
             "sharp rib root": [0.1, 0.75, 0.3, 1]}
    for name, mask, _ in found:
        colour[mask] = paint[name]
    shade = 0.55 + 0.45 * np.abs(mesh.face_normals @ np.array([0.3, -0.5, 0.8]) / np.linalg.norm([0.3, -0.5, 0.8]))
    colour[:, :3] *= shade[:, None]
    fig = plt.figure(figsize=(12, 6), dpi=110)
    for k, (elev, azim, label) in enumerate(((55, -60, "pull side +z"), (-55, -60, "pull side -z"))):
        ax = fig.add_subplot(1, 2, k + 1, projection="3d")
        ax.add_collection3d(Poly3DCollection(mesh.triangles, facecolors=colour, linewidths=0))
        lo, hi = mesh.bounds
        ax.set_xlim(lo[0], hi[0]); ax.set_ylim(lo[1], hi[1]); ax.set_zlim(lo[2], hi[2])
        ax.set_box_aspect(hi - lo); ax.view_init(elev, azim); ax.set_axis_off(); ax.set_title(label, fontsize=9)
    fig.suptitle(f"{title}: red undercut, amber draft, blue thin, purple thick or sink, green sharp rib root", fontsize=10)
    fig.tight_layout(); fig.savefig(path); plt.close(fig)


def report(name, mesh, nominal, r, pictures=None, extra=(), enforce=None, root=None, exact=False) -> bool:
    """exact: the part is a STEP and its B-rep check passed, and every wall leans at least draft_outer, so the mesh draft rule only notes (a ruled loft face is cut into
    triangles that lean less than the surface, so it flags a face that leans 1.1 degrees)."""
    info, found = check(mesh, nominal, r, root)
    enforce = r["enforce"] if enforce is None else enforce
    if exact:
        enforce = [e for e in enforce if e != "draft"]
    ok = True
    t = info["thick"][np.isfinite(info["thick"])]
    print(f"{name}: {len(mesh.faces)} faces, walls {np.percentile(t, 5):.2f} to {np.percentile(t, 95):.2f} mm (5th to 95th percentile)")
    for rule, mask, note in found:
        a = info["area"][mask].sum()
        bad = rule in enforce and a > 0.05
        ok &= not bad
        tag = "FAIL" if bad else ("note" if a > 0.05 else "ok  ")
        print(f"  {tag} {rule}: {a:.1f} mm2 {note}" if a > 0.05 else f"  {tag} {rule}")
        if a > 0.05:
            for i in np.argsort(-info["area"] * mask)[:3]:
                if mask[i]:
                    x, y, zz = info["centre"][i]
                    print(f"         at x {x:.1f} y {y:.1f} z {zz:.2f}")
    for e in extra:
        bad = "boss" in enforce
        ok &= not bad
        print(f"  {'FAIL' if bad else 'note'} boss: {e}")
    print(f"  not checked: {NOT_CHECKED}")
    if pictures:
        picture(mesh, found, pictures / f"{name.split()[0]}.png", name)
    return ok


def self_test():
    """The check must catch an undercut and a straight wall, and pass a drafted part, or its "ok" means nothing."""
    r = rules("production")
    shapes = {"cone": "cylinder(r1 = 10, r2 = 6, h = 8, $fn = 64);",
              "straight": "cylinder(r = 10, h = 8, $fn = 64);",
              "spool": "cylinder(r = 10, h = 3, $fn = 64); cylinder(r = 3, h = 16, $fn = 64); translate([0, 0, 13]) cylinder(r = 10, h = 3, $fn = 64);"}
    # a plate with a drafted rib on it: with no fillet, and with shell.scad's own m_root fillet of 0.5 on a 2 mm plate
    rib = "include <%s>\ntranslate([-20, -20, -2]) cube([40, 40, 2]);\nm_block(0, 0, 1, 20, -0.001, 6, f = %s);\n"
    roots = {"sharp root": (rib % ((HERE / "calc.scad").as_posix(), 0), False), "fillet root": (rib % ((HERE / "calc.scad").as_posix(), 0.5), True)}
    got = {}
    with tempfile.TemporaryDirectory() as tmp:
        for name, (code, want) in roots.items():
            src, out = Path(tmp) / "r.scad", Path(tmp) / "r.stl"
            src.write_text(code, encoding="utf-8")
            scad("-D", 'part="none"', "-o", str(out), str(src))
            bad = dict((f[0], bool(f[1].any())) for f in check(trimesh.load(out, force="mesh"), 2.0, r, (0.0, 1, 2.0))[1])["sharp rib root"]
            assert bad != want, f"self-test: a {name} must {'pass' if want else 'fail'} the rib root rule"
        for name, code in shapes.items():
            src, out = Path(tmp) / f"{name}.scad", Path(tmp) / f"{name}.stl"
            src.write_text(code, encoding="utf-8")
            scad("-o", str(out), str(src))
            got[name] = {f[0]: bool(f[1].any()) for f in check(trimesh.load(out, force="mesh"), 2.0, r)[1]}
    assert not got["cone"]["undercut"] and not got["cone"]["draft"], f"self-test: a cone must pass: {got['cone']}"
    assert got["straight"]["draft"], "self-test: a straight cylinder must fail draft"
    assert got["spool"]["undercut"], "self-test: a spool (two discs on a stem) must fail undercut"


def load_part(path):
    """(mesh, shape or None): an STL as it is; a STEP read with build123d, tessellated at 0.01 mm / 0.05 rad (hw/cad/parity.py)."""
    if Path(path).suffix.lower() in (".step", ".stp"):
        sys.path.insert(0, str(HERE.parent / "cad"))
        import parity
        shape = parity.read_step(path)
        return parity.step_mesh(shape), shape
    return trimesh.load(path, force="mesh"), None


def brep_report(name, mesh, shape, r):
    """The exact draft check of a STEP (hw/cad/brep_draft.py). Returns (ok, strict, lines): strict is True when every wall of the
    part leans at least draft_outer, so no wall can have been given the looser inner rule by its centre point."""
    sys.path.insert(0, str(HERE.parent / "cad"))
    import brep_draft
    hull = mesh.convex_hull
    outer = lambda c: abs(trimesh.proximity.signed_distance(hull, np.array([c]))[0]) < r["outer_band"]   # noqa: E731
    bad, area = brep_draft.undrafted(shape, outer, r)
    ok = area <= 0.05
    sampled = sum(1 for b in bad if b["sampled"])
    lean = min((f["lean_deg"] for f in brep_draft.face_leans(shape) if f["height"] > r["sliver"]), default=90.0)
    strict = lean >= r["draft_outer"] - 0.02
    lines = [f"  {'ok  ' if ok else 'FAIL'} exact draft (B-rep): {area:.1f} mm2 in {len(bad)} faces lean under the rule" + (f" ({sampled} sampled, not exact)" if sampled else "")]
    for b in sorted(bad, key=lambda b: -b["area"])[:3]:
        x, y, z = b["centre"]
        lines.append(f"         {b['type']} leans {b['lean_deg']:.2f} of {b['need_deg']} degrees, {b['area']:.1f} mm2, at x {x:.1f} y {y:.1f} z {z:.2f}")
    return ok, strict, lines


def main() -> int:
    self_test()
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    pics = HERE.parents[1] / "out" / "mould" if "--pictures" in sys.argv else None
    if pics:
        pics.mkdir(parents=True, exist_ok=True)
    r = rules("production")
    if args:
        ok = True
        for a in args:
            mesh, shape = load_part(a)
            lines, exact_ok = [], False
            if shape is not None:
                good, strict, lines = brep_report(Path(a).stem, mesh, shape, r)
                ok &= good
                exact_ok = good and strict
            ok &= report(Path(a).stem, mesh, 2.0, r, pics, exact=exact_ok)
            print(chr(10).join(lines))
        return 0 if ok else 1
    p = params()
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        for part, label in PARTS.items():
            out = Path(tmp) / f"{part}.stl"
            # legend_inlay=false: the moulded keys are pad-printed (calc.scad); the inlays are for a two-colour print
            scad("-D", 'unit="SH"', "-D", f'part="{part}"', "-D", "legend_inlay=false", "-o", str(out), str(HERE / "calc.scad"))
            mesh = trimesh.load(out, force="mesh")
            nominal = {"top": min(p["wall"], p["plate"]), "bottom": min(p["wall"], p["floor_t"]), "keys": p["wall"]}[part]
            # where the ribs stand: the back's floor, the front's plate (the part is drawn face down), the keys' roof inside
            root = {"bottom": (p["floor_t"], 1, p["floor_t"], p["screws"]), "top": (p["plate"], 1, p["plate"]),
                    "keys": (p["key_hollow_h"], -1, p["key_wall"])}[part]
            ok &= report(f"{part} ({label})", mesh, nominal, r, pics, bosses(p, r) if part == "top" else (), root=root)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
