"""Write board3d.json and board3d-silk.json, the data of the site's 3D board, from calc.scad (unit CS).

    uv run --frozen --project hw python hw/enclosure/board3d.py          # write it
    uv run --frozen --project hw python hw/enclosure/board3d.py --check  # the gate: is it current?

One source: change calc.scad, run this, commit the files. It also updates the site's copy, if there is one.
Only the sizes and places of what shows are in it, no design file (CADR-0037).
"""

import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
WEB = HERE.parents[1] / "web" / "public"  # the site's copies
sys.path.insert(0, str(HERE.parents[1] / "tools" / "hw"))
from gate import find_tool  # noqa: E402


# The fields that the site reads (contract request WS-HW-2). Adding one: add it here. Renaming or dropping one: raise
# SCHEMA too, and tell WEB-HOME, so that the site can refuse data it does not know.
SCHEMA = 2
FIELDS = """
bezel.h bezel.r bezel.w bezel.x bezel.y
board.foot_arc board.foot_r board.foot_y board.h board.holes board.r board.ring board.slot board.t board.w cell.end cell.l cell.pouch_l
cell.r cell.seal cell.t cell.w cell.x cell.y colors.actuator colors.board colors.tan colors.wheel colors.white feet.at feet.d feet.h key_r
keys[].cap keys[].h keys[].shift keys[].w keys[].x keys[].y panel.gap panel.h panel.t panel.w
panel.win_dx panel.win_dy panel.win_h panel.win_w panel.x panel.y plugs.cell.at plugs.cell.wire plugs.speaker.at plugs.speaker.wire schema shell.arc shell.h shell.r shell.w shell.x shell.y silk source speaker.body_t speaker.cover_d speaker.l speaker.lug_r speaker.part speaker.t speaker.w
speaker.wires speaker.x speaker.y switch.body switch.metal switch.plunger_d switch.size switch.total touch.key_gap touch.wheel.h
touch.wheel.w usb.h usb.l usb.over usb.w usb.x usb.z wheels.body wheels.d wheels.detents
wheels.ridge_h wheels.ridges wheels.t wheels.x wheels.y wheels.z_top
"""


def paths(v, at="") -> set[str]:
    """Every named value: keys[].cap, touch.wheel.w ... A list of objects is one path with []."""
    if isinstance(v, dict):
        return {p for k, x in v.items() for p in paths(x, f"{at}.{k}" if at else k)}
    if isinstance(v, list) and v and all(isinstance(x, dict) for x in v):
        every = [paths(x, f"{at}[]") for x in v]
        if any(e != every[0] for e in every):
            raise SystemExit(f"board3d: not every item of {at} has the same fields")
        return every[0]
    return {at}


def tidy(v):
    """The echo's [key, value] lists become objects; numbers get 3 decimals."""
    if isinstance(v, list):
        if v and all(isinstance(x, list) and len(x) == 2 and isinstance(x[0], str) for x in v):
            return {k: tidy(x) for k, x in v}
        return [tidy(x) for x in v]
    return round(v, 3) if isinstance(v, float) else v


def openscad(part: str, out: Path) -> str:
    cmd = [str(find_tool("openscad")), "-D", 'unit="CS"', "-D", f'part="{part}"', "-o", str(out), str(HERE / "calc.scad")]
    subprocess.run(cmd, check=True, capture_output=True)
    return out.read_text(encoding="utf-8")


def ink(part: str, tmp: Path) -> str:
    """The shape of one ink, an SVG path in the board's mm: x from the left edge, y = minus the height, even-odd."""
    found = re.findall(r'<path d="([^"]*)"', openscad(part, tmp / f"{part}.svg"))
    if len(found) != 1:
        raise SystemExit(f"board3d: {part} gave {len(found)} paths")
    d = re.sub(r"-?\d+\.\d+", lambda m: f"{float(m[0]):.2f}".rstrip("0").rstrip("."), found[0])
    d = re.sub(r"(?<![\d.])-0(?![\d.])", "0", " ".join(d.split()))
    return re.sub(r" ?([MLz]) ?", r"\1", d)   # each letter is enough of a gap


def make() -> dict[str, str]:
    """The text of each file: board3d.json and board3d-silk.json (WS-HW-3)."""
    with tempfile.TemporaryDirectory() as name:
        tmp = Path(name)
        text = openscad("board3d", tmp / "x.echo")
        front, back = ([{"ink": "white", "d": ink(part, tmp)}] for part in ("label_white", "label_back"))
        more = openscad("params", tmp / "p.echo")
    raw = re.search(r"^ECHO: BOARD3D = (.*)$", text, re.M)
    raw2 = re.search(r"^ECHO: PARAMS = (.*)$", more, re.M)
    if not raw or not raw2:
        raise SystemExit("calc.scad gave no BOARD3D or PARAMS echo:\n" + text + more)
    params = {"source": "hw/enclosure/calc.scad by board3d.py; do not edit", **tidy(json.loads(raw2[1]))}
    data = {"schema": SCHEMA, "source": "hw/enclosure/calc.scad by board3d.py; do not edit", "silk": True, **tidy(json.loads(raw[1]))}
    want, got = set(FIELDS.split()), paths(data)
    if want != got:
        raise SystemExit(f"board3d: fields gone {sorted(want - got)}, new {sorted(got - want)}. Read the note above FIELDS.")
    for x in front + back:
        if x["ink"] not in data["colors"]:
            raise SystemExit(f"board3d: ink {x['ink']} is not a colour of board3d.json")
    silk = {"schema": 1, "front": front, "back": back}
    return {"board3d.json": json.dumps(data, ensure_ascii=False, indent=1) + "\n",
            "board3d-silk.json": json.dumps(silk, ensure_ascii=False, indent=1) + "\n",
            "board-params.json": json.dumps(params, ensure_ascii=False, indent=1) + "\n"}


PRIVATE = {"board-params.json"}   # for KiCad (sync.py), not for the site


def main() -> int:
    texts = {d / name: t for name, t in make().items() for d in ([HERE, WEB] if (WEB / "board3d.json").exists() and name not in PRIVATE else [HERE])}
    if "--check" in sys.argv[1:]:
        leaked = [WEB / n for n in PRIVATE if (WEB / n).exists()]
        if leaked:
            print(f"{leaked} must not be in the site's folder (CADR-0133)")
            return 1
        stale = [f for f, t in texts.items() if not f.exists() or f.read_text(encoding="utf-8") != t]
        for f in stale:
            print(f"{f} is not what calc.scad gives: run hw/enclosure/board3d.py")
        if stale:
            return 1
        print("board3d.json, board3d-silk.json and board-params.json are current")
        return 0
    for f, t in texts.items():
        f.write_text(t, encoding="utf-8", newline="\n")
        print(f"wrote {f}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
