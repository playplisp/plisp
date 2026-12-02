#!/usr/bin/env python3
"""Make the case and keypad print files (hw/enclosure/prints.toml) as PrusaSlicer 3MF projects with their settings in them (CADR-0261).

Each job takes the Library's own STLs (web/public/model-files/, built by web/scripts/models.mjs), so a print file is always the
model the Library shows. The profiles and the project's settings come from WS-FK's hw/factory/prusa3mf.py, used as it is. The
parts stay separate objects, laid out in rows on the printer's bed. Then it slices each project once, as a check.

  python3 hw/enclosure/print3mf.py OUT_DIR [JOB ...]

Needs prusa-slicer (2.7 or newer) on PATH.
"""
import importlib.util
import re
import struct
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
MODELS = ROOT / "web/public/model-files"


def factory():
    """WS-FK's hw/factory/prusa3mf.py, for its profile reading."""
    path = HERE.parent / "factory/prusa3mf.py"
    if not path.exists():
        sys.exit("print3mf.py: needs WS-FK's hw/factory/prusa3mf.py, which is not in this tree")
    spec = importlib.util.spec_from_file_location("prusa3mf", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def read_stl(path):
    """A binary STL as (vertices, triangles), with shared corners merged."""
    data = path.read_bytes()
    n = struct.unpack_from("<I", data, 80)[0]
    index, verts, tris = {}, [], []
    for i in range(n):
        vals = struct.unpack_from("<12f", data, 84 + 50 * i)
        tri = []
        for k in range(3):
            v = tuple(round(c, 5) for c in vals[3 + 3 * k:6 + 3 * k])
            if v not in index:
                index[v] = len(verts)
                verts.append(v)
            tri.append(index[v])
        tris.append(tri)
    return verts, tris


def layout(sizes, bed, gap=5.0):
    """Each part's corner on the bed: rows from the front, tallest parts first; None when they do not fit."""
    order = sorted(range(len(sizes)), key=lambda i: -sizes[i][1])
    at, x, y, row = [None] * len(sizes), gap, gap, 0.0
    for i in order:
        w, h = sizes[i]
        if w + 2 * gap > bed[0]:
            return None
        if x + w + gap > bed[0]:
            x, y, row = gap, y + row + gap, 0.0
        if y + h + gap > bed[1]:
            return None
        at[i], x, row = (x, y), x + w + gap, max(row, h)
    # centre the whole layout on the bed
    used = (max(at[i][0] + sizes[i][0] for i in order) + gap, max(at[i][1] + sizes[i][1] for i in order) + gap)
    dx, dy = (bed[0] - used[0]) / 2, (bed[1] - used[1]) / 2
    return [(a[0] + dx, a[1] + dy) for a in at]


def write_3mf(out, parts, bed):
    """A plain 3MF: each part its own object, flat on the bed, where layout() puts it."""
    meshes = [read_stl(p) for p in parts]
    lows = [[min(v[k] for v in verts) for k in range(3)] for verts, _ in meshes]
    sizes = [[max(v[k] for v in verts) - lo[k] for k in range(2)] for (verts, _), lo in zip(meshes, lows)]
    at = layout(sizes, bed)
    if at is None:
        return False
    objs, items = [], []
    for k, ((verts, tris), lo, (x, y), p) in enumerate(zip(meshes, lows, at, parts), 1):
        v = "".join(f'<vertex x="{a - lo[0]:.5f}" y="{b - lo[1]:.5f}" z="{c - lo[2]:.5f}"/>' for a, b, c in verts)
        t = "".join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in tris)
        objs.append(f'<object id="{k}" name="{p.parent.name} {p.stem}" type="model"><mesh><vertices>{v}</vertices><triangles>{t}</triangles></mesh></object>')
        items.append(f'<item objectid="{k}" transform="1 0 0 0 1 0 0 0 1 {x:.3f} {y:.3f} 0"/>')
    model = ('<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">'
             f'<resources>{"".join(objs)}</resources><build>{"".join(items)}</build></model>')
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr("_rels/.rels", '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr("3D/3dmodel.model", model)
    return True


def main(argv):
    if not argv:
        print(__doc__)
        return 2
    out_dir, only = Path(argv[0]), set(argv[1:])
    if not shutil.which("prusa-slicer"):
        print("print3mf.py: prusa-slicer is not on PATH", file=sys.stderr)
        return 2
    f = factory()
    bundle = next((p for p in f.BUNDLES if p.exists()), None)
    if bundle is None:
        print("print3mf.py: PrusaSlicer's PrusaResearch.ini not found", file=sys.stderr)
        return 2
    sections = f.read_bundle(bundle)
    spec = tomllib.loads((HERE / "prints.toml").read_text(encoding="utf-8"))
    d = spec["defaults"]
    out_dir.mkdir(parents=True, exist_ok=True)
    failed = 0
    for job in spec["job"]:
        if only and job["name"] not in only:
            continue
        stls = [MODELS / p for p in job["parts"]]
        missing = [str(s) for s in stls if not s.exists()]
        if missing:
            print(f"FAIL {job['name']}: missing {', '.join(missing)} (run node web/scripts/models.mjs)")
            failed += 1
            continue
        print_, filament = job.get("print", d["print"]), job.get("filament", d["filament"])
        cfg = f.config(sections, spec["printer"], print_, filament, {**d.get("set", {}), **job.get("set", {})})
        with tempfile.TemporaryDirectory() as t:
            tmp = Path(t)
            ini = tmp / "job.ini"
            ini.write_text("".join(f"{k} = {v}\n" for k, v in sorted(cfg.items())), encoding="utf-8")
            out = out_dir / f"{job['name']}.3mf"
            bed = [max(float(c.split("x")[k]) for c in cfg["bed_shape"].split(",")) for k in (0, 1)]
            plain = tmp / "plain.3mf"
            if not write_3mf(plain, stls, bed):
                print(f"FAIL {job['name']}: the parts do not fit on a {bed[0]:g} x {bed[1]:g} bed")
                failed += 1
                continue
            r = subprocess.run(["prusa-slicer", "--load", str(ini), "--export-3mf", "--output", str(out), str(plain)], capture_output=True, text=True)
            ok = r.returncode == 0 and out.exists()
            err = r.stderr
            if ok:  # PrusaSlicer's CLI leaves the project's settings out of the 3MF: put them in as its GUI does (as prusa3mf.py)
                with zipfile.ZipFile(out, "a", zipfile.ZIP_DEFLATED) as z:
                    z.writestr("Metadata/Slic3r_PE.config", "; generated by PrusaSlicer 2.7.2 (hw/enclosure/print3mf.py)\n\n" + "".join(f"; {k} = {v}\n" for k, v in sorted(cfg.items())))
                g = tmp / "check.gcode"
                s = subprocess.run(["prusa-slicer", "--export-gcode", "--output", str(g), str(out)], capture_output=True, text=True)
                text = g.read_text(errors="replace") if g.exists() else ""
                want = {"filament_settings_id": filament, "print_settings_id": print_}
                err = s.stderr
                ok = s.returncode == 0 and all(f"; {k} = " in text and v in text for k, v in want.items())
                est = re.search(r"; estimated printing time \(normal mode\) = (.+)", text)
                grams = re.search(r"; total filament used \[g\] = (.+)", text)
        failed += not ok
        detail = f"{print_}, {filament}" + (f", {est[1]}, {grams[1]} g" if ok and est and grams else "")
        print(f"{'ok  ' if ok else 'FAIL'} {job['name']}: {detail}")
        if not ok:
            print((err or "")[-800:], file=sys.stderr)
    print(f"print3mf.py: {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
