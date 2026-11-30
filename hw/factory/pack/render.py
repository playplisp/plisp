"""Render the factory pack's pictures (scenes.toml) with Blender, from calc.scad and the board's data.

    python hw/factory/pack/render.py --preview     # step 1: quick Eevee previews -> renders/preview/ (not committed)
    python hw/factory/pack/render.py [scene ...]   # step 2, after the previews are signed off: Cycles finals
    python hw/factory/pack/render.py --check       # the gate: every render is current (hashes only, no Blender)

Blender: set PACK_BPY to a Python that has bpy (pip install bpy==5.2.5 pillow), or put `blender` on PATH.
The renders and renders/manifest.json are committed; build.py makes the PDFs from them.
"""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
HW = HERE.parents[1]
OUT = HERE / "renders"
PIECES = ["board", "ink_front", "ink_back", "ring", "panel", "switch_body", "plunger", "wheels", "wheel_body", "usb",
          "cell", "speaker", "feet"]
# What the pictures are made from. A change in any of them makes every render stale.
INPUTS = [HERE / "scene.py", HERE / "parts.scad", HW / "enclosure/calc.scad", HW / "enclosure/shell.scad",
          HW / "enclosure/panel.scad", HW / "enclosure/ink/art.scad", HW / "enclosure/board3d.json",
          HW / "enclosure/board3d-parts.json", HW / "enclosure/board3d-copper.json", HW / "screen/panel.json"]
PACKZ = "[7.2, 8.4, 1.2, 4.2, 3.5, 1.3, 1.64, 0.9, 1.5]"  # scene.py's heights; parts.scad echoes the real ones


def scenes() -> dict:
    t = tomllib.loads((HERE / "scenes.toml").read_text())
    out = {}
    for name, s in t["scene"].items():
        s = dict(s)
        v = s.pop("view")
        s["camera"] = t["views"][v] if isinstance(v, str) else v
        for g in ("target", "acceptable", "defect"):
            if name.endswith("-" + g):
                s["grade"] = g
        out[name] = s
    return out


def digest(scene: dict) -> str:
    h = hashlib.sha256()
    for p in INPUTS:
        h.update(p.read_bytes())
    h.update(json.dumps(scene, sort_keys=True).encode())
    return h.hexdigest()[:16]


def check() -> int:
    man = json.loads((OUT / "manifest.json").read_text()) if (OUT / "manifest.json").exists() else {}
    bad = [n for n, s in scenes().items() if man.get(n) != digest(s) or not (OUT / f"{n}.jpg").exists()]
    extra = [p.stem for p in OUT.glob("*.jpg") if p.stem not in scenes()]
    for n in bad:
        print(f"render.py: {n} is stale or missing")
    for n in extra:
        print(f"render.py: renders/{n}.jpg has no scene in scenes.toml")
    if bad or extra:
        print("Run: python hw/factory/pack/render.py   (OpenSCAD and Blender's bpy)")
        return 1
    print(f"render.py: {len(man)} renders are current")
    return 0


def blender_cmd() -> list[str]:
    if os.environ.get("PACK_BPY"):
        return [os.environ["PACK_BPY"], str(HERE / "scene.py")]
    if shutil.which("blender"):
        return ["blender", "--background", "--python", str(HERE / "scene.py"), "--"]
    sys.exit("render.py: no Blender: set PACK_BPY to a Python with bpy, or install blender")


def main(args: list[str]) -> int:
    global OUT
    if args == ["--check"]:
        return check()
    preview = "--preview" in args
    args = [a for a in args if a != "--preview"]
    if preview:
        OUT = OUT / "preview"
        os.environ["PACK_ENGINE"] = "eevee"
    all_scenes = scenes()
    todo = {n: all_scenes[n] for n in (args or all_scenes)}
    osc = shutil.which("openscad") or sys.exit("render.py: OpenSCAD is not on PATH")
    run = ["xvfb-run", "-a", osc] if shutil.which("xvfb-run") else [osc]
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        z = subprocess.run(run + ["-o", f"{tmp}/z.echo", str(HERE / "parts.scad")], capture_output=True, text=True)
        if f"PACKZ = {PACKZ}" not in (Path(f"{tmp}/z.echo").read_text() if Path(f"{tmp}/z.echo").exists() else z.stderr):
            sys.exit(f"render.py: calc.scad's heights changed; update scene.py and PACKZ\n{z.stderr[-400:]}")

        def piece(p):
            subprocess.run(run + ["-D", f'piece="{p}"', "-o", f"{tmp}/{p}.stl", str(HERE / "parts.scad")],
                           check=True, capture_output=True)

        with ThreadPoolExecutor(4) as ex:
            list(ex.map(piece, PIECES))
        cmd = (["xvfb-run", "-a"] if shutil.which("xvfb-run") else []) + blender_cmd()  # Eevee needs a display

        def one(item):
            n, s = item
            r = subprocess.run(cmd + [tmp, json.dumps(s), str(OUT / f"{n}.jpg")], capture_output=True, text=True)
            if r.returncode or not (OUT / f"{n}.jpg").exists():
                sys.exit(f"render.py: {n} failed\n{r.stderr[-800:]}")
            print(f"rendered {n}")
            return n

        with ThreadPoolExecutor(2) as ex:
            done = list(ex.map(one, todo.items()))
    if preview:
        return 0
    man = json.loads((OUT / "manifest.json").read_text()) if (OUT / "manifest.json").exists() else {}
    man = {n: d for n, d in man.items() if n in all_scenes}
    man.update({n: digest(all_scenes[n]) for n in done})
    (OUT / "manifest.json").write_text(json.dumps(dict(sorted(man.items())), indent=1) + "\n")
    return check() if not args else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
