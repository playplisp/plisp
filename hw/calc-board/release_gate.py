# status: draft
"""The release gate of the calc board's revision 2: is the board "final for real"? (the maintainer, 2026-11-29.)

    python hw/calc-board/release_gate.py            # every item, red items as one list; exit 1 if one is red
    python hw/calc-board/release_gate.py --ci       # the hardware gate's row (see below)
    python hw/calc-board/release_gate.py --sign     # all green: write RELEASE-rev2.lock (the board is final)

The items are those of RELEASE-rev2.md, in its order. "Final" means: every item is green, RELEASE-rev2.lock is written
by --sign, and the commit has the sign-off's tag (calc-board-rev2-final for the first, calc-board-rev2-final-2 for the
second, and so on: RELEASE-rev2.md lists them). The lock holds the hash of each file the factory gets its
data from. Any later change to one of them makes the lock stale: --ci is then red until the gate is run and signed
again. Before the first --sign there is no lock, and --ci only prints the red items (the board is in work; a red row
would stop every other lane's merge).

Item 5 runs every script row of the hardware gate (some minutes). The lock cannot guard against its own removal: a
PR that deletes RELEASE-rev2.lock shows that in its diff, and --ci is red when the tag is there and the lock is not.
The case's model (board3d.json) is not locked: the case lane works on; items 4 and 5 judge it at each run.

An item that needs a tool this machine does not have (KiCad, uv) is red here, with that reason: it is not skipped.
"""

import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
BOARD = HERE / "calc-board.kicad_pcb"
LOCK = HERE / "RELEASE-rev2.lock"
SOURCES = HERE / "footprint-sources.json"
PROBES = REPO / "hw" / "factory" / "rigs" / "probe-map.json"   # WS-FK writes it: where each rig's pins touch the board
# The files the factory's data comes from. A change to one of them reopens the release.
LOCKED = ["hw/calc-board/calc-board.kicad_pcb", "hw/calc-board/calc-board.kicad_pro", "hw/calc-board/calc-board.net",
          "hw/calc-board/calc_board.py", "hw/calc-board/bom-catalog.json", "hw/calc-board/fab/bom-jlcpcb.csv",
          "hw/calc-board/fab/bom-pcbway.csv", "hw/calc-board/footprint-sources.json", "hw/calc-board/jlc-rules.kicad_dru",
          "hw/calc-board/release_gate.py", "hw/calc-board/RELEASE-rev2.md", "hw/factory/rigs/probe-map.json"]
LOCKED += sorted(p.relative_to(REPO).as_posix() for p in (HERE / "plisp.pretty").glob("*.kicad_mod"))
# The hardware gate's rows that judge the shells against this board (hw/gate.toml).
SHELL_ROWS = ["calc connector openings", "calc case mould pull", "calc mould two-part", "calc shells alike",
              "calc case fit", "calc-board KiCad and OpenSCAD sync"]
TOOLING = [(4.6, 2.8), (62.0, 111.9)]   # the fixture's two pins: H1 and the lower right cut-out (sent to WS-FK 2026-11-29)
TAG = "calc-board-rev2-final"
# A sign-off gets the next number only when the hardware changed: a change to the gate itself or to its checklist is
# signed under the same number.
SOFT = ("hw/calc-board/release_gate.py", "hw/calc-board/RELEASE-rev2.md")


def tag_of(n):
    return TAG if n == 1 else f"{TAG}-{n}"
J2_AT = (40.0, 35.6)   # the screen plug, from Sharp's drawing LCP-1112041 fig. 8 (the folded cable's end)


def run(*cmd):
    try:
        p = subprocess.run([str(c) for c in cmd], cwd=REPO, capture_output=True, text=True, encoding="utf-8", errors="replace")
    except FileNotFoundError:
        return None, f"{cmd[0]} is not on this machine"
    return p.returncode, (p.stdout + p.stderr)


def kicad_cli():
    for c in ("kicad-cli", r"%LOCALAPPDATA%\Programs\KiCad\10.0\bin\kicad-cli.exe", r"C:\Program Files\KiCad\10.0\bin\kicad-cli.exe"):
        if shutil.which(c) or Path(c).exists():
            return c
    return None


def footprints():
    """(reference, footprint name, x, y) of every footprint on the board."""
    text = BOARD.read_text(encoding="utf-8")
    out = []
    for m in re.finditer(r'\n\t\(footprint "([^"]+)"(.*?)(?=\n\t\(footprint "|\n\t\((?:gr_|segment|via|zone|arc)|\Z)', text, re.S):
        at = re.search(r'\(at (-?[\d.]+) (-?[\d.]+)', m[2])
        ref = re.search(r'\(property "Reference" "([^"]*)"', m[2])
        out.append((ref[1] if ref else "", m[1].split(":")[-1], float(at[1]), float(at[2])))
    return out


def item_bom():
    red = []
    code, out = run(sys.executable, HERE / "bom_check.py")
    if code != 0:
        red += ["BOM check (bom_check.py, no option): " + (ln.strip() for ln in out.splitlines() if "FAULT" in ln or "OPEN" in ln).__next__()] if ("FAULT" in out or "OPEN" in out) else [f"BOM check did not run: {out.strip()[-200:]}"]
    code, out = run(sys.executable, REPO / "tools" / "hw" / "bom_export.py", BOARD, "--out", HERE / "fab", "--check")
    if code != 0:
        red.append("assemblers' BOM files (bom_export.py --check): " + (out.strip().splitlines() or ["no output"])[-1][:200])
    return red


def item_footprints():
    red = []
    fps = footprints()
    red += [f"{ref} has a placeholder footprint ({name})" for ref, name, _, _ in fps if "PLACEHOLDER" in name.upper()]
    src = json.loads(SOURCES.read_text(encoding="utf-8"))["footprints"] if SOURCES.exists() else {}
    names = sorted({name for _, name, _, _ in fps})
    missing = [n for n in names if n not in src]
    unchecked = [n for n in names if n in src and not (src[n].get("drawing") and re.fullmatch(r"20\d\d-\d\d-\d\d", src[n].get("checked") or ""))]
    if missing:
        red.append(f"{len(missing)} footprints are not in footprint-sources.json: " + ", ".join(missing))
    if unchecked:
        red.append(f"{len(unchecked)} footprints are not checked against their part's own drawing (footprint-sources.json): " + ", ".join(unchecked))
    return red


def item_drc():
    red = []
    cli = kicad_cli()
    if cli is None:
        return ["KiCad's check cannot run: kicad-cli is not on this machine"]
    for label, rules in (("the project's rules", None), ("JLCPCB's limits (jlc-rules.kicad_dru)", HERE / "jlc-rules.kicad_dru")):
        with tempfile.TemporaryDirectory() as tmp:
            for suffix in (".kicad_pcb", ".kicad_pro"):
                shutil.copy(BOARD.with_suffix(suffix), Path(tmp) / ("calc-board" + suffix))
            if rules:
                shutil.copy(rules, Path(tmp) / "calc-board.kicad_dru")
            out = Path(tmp) / "drc.json"
            run(cli, "pcb", "drc", "--severity-all", "--format", "json", "-o", out, Path(tmp) / "calc-board.kicad_pcb")
            if not out.exists():
                red.append(f"KiCad's check with {label} gave no report")
                continue
            d = json.loads(out.read_text(encoding="utf-8"))
            if d["violations"] or d["unconnected_items"]:
                kinds = sorted({v["type"] for v in d["violations"]})
                red.append(f"KiCad's check with {label}: {len(d['violations'])} faults ({', '.join(kinds)}), {len(d['unconnected_items'])} open connections")
    code, out = run("uv", "run", "--frozen", "--project", "hw", "python", "tools/hw/gate.py", "--only", "skidl")
    if code != 0:
        red.append("the circuit's check (gate.py --only skidl, ERC): " + (out.strip().splitlines() or ["no output"])[-1][:200])
    return red


def item_open():
    red = []
    fps = {ref: (name, x, y) for ref, name, x, y in footprints()}
    j2 = fps.get("J2")
    if not j2 or abs(j2[1] - J2_AT[0]) > 0.05 or abs(j2[2] - J2_AT[1]) > 0.05:
        red.append(f"the screen plug J2 is not at {J2_AT} (Sharp's drawing): {j2}")
    for ref in ("ENC1", "ENC2"):
        if fps.get(ref, ("",))[0] != "SIQ-02FVS3":
            red.append(f"the wheel {ref} does not have the footprint SIQ-02FVS3")
    net = (HERE / "calc-board.net").read_text(encoding="utf-8")
    u3 = re.search(r'\(comp\s+\(ref "U3"\)(.*?)\(comp\s+\(ref', net, re.S)
    if not u3 or not re.search(r'\(name "LCSC"\)\s+"C\d+"', u3[1]):
        red.append("the PSRAM U3 has no catalog number")
    sw = json.loads((REPO / "hw" / "enclosure" / "board3d.json").read_text(encoding="utf-8")).get("switch", {})
    if sw.get("total") != 1.5:
        red.append(f"the key switch's height in the case's model is {sw.get('total')}, the part's (TS-1187A-B-A-B) is 1.5 mm")
    if sum(1 for r in fps if r.startswith("FID")) < 3:
        red.append("fewer than 3 fiducials")
    # The two tooling holes are holes the board has for other reasons: the keyring's plated hole H1, and the lower right
    # cut-out of the outline (a circle on Edge.Cuts). WS-FK's fixture pins go into these two.
    cuts = [(float(m[1]), float(m[2])) for m in re.finditer(r'\(gr_circle\s+\(center (-?[\d.]+) (-?[\d.]+)\)(.*?)\n\t\)', BOARD.read_text(encoding="utf-8"), re.S)
            if '(layer "Edge.Cuts")' in m[3]]
    h1 = fps.get("H1")
    if not h1 or abs(h1[1] - TOOLING[0][0]) > 0.05 or abs(h1[2] - TOOLING[0][1]) > 0.05:
        red.append(f"the tooling hole H1 is not at {TOOLING[0]}: {h1}")
    if not any(abs(x - TOOLING[1][0]) < 0.05 and abs(y - TOOLING[1][1]) < 0.05 for x, y in cuts):
        red.append(f"the lower right tooling hole (a cut-out at {TOOLING[1]}) is not in the outline")
    return red


def item_shell():
    code, out = run("uv", "run", "--frozen", "--project", "hw", "python", "tools/hw/gate.py", "--only", "check")
    if code is None:
        return [f"the shell checks cannot run: {out}"]
    red = []
    for row in SHELL_ROWS:
        if not re.search(rf"^ok\s+check {re.escape(row)}\s*$", out, re.M):
            red.append(f"hardware gate row '{row}' is not green")
    return red


def item_rigs():
    pads = sorted((ref, x, y) for ref, name, x, y in footprints() if ref.startswith("TP"))
    if not PROBES.exists():
        return [f"the rigs' probe map is not in the repository ({PROBES.relative_to(REPO).as_posix()}; WS-FK): the {len(pads)} test pads cannot be compared with the S1 to S3 rigs"]
    probes = json.loads(PROBES.read_text(encoding="utf-8"))["pads"]   # {"TP12": [x, y], ...}, KiCad's frame, mm
    red = [f"{ref}: the board has it at ({x}, {y}), the rigs at {probes.get(ref)}" for ref, x, y in pads
           if ref not in probes or abs(probes[ref][0] - x) > 0.05 or abs(probes[ref][1] - y) > 0.05]
    red += [f"{ref}: the rigs have a pin for it, the board has no such pad" for ref in sorted(set(probes) - {p[0] for p in pads})]
    return red


def item_dock():
    """CADR-0173: the five docking contacts are on the calc's bottom END face (a cubby's pins come up from the slot's
    floor). J11, the five pads on the board's back, stays for the factory rigs. The end contacts are the part J12: it
    must be in the circuit, on the three cradle nets, and at the board's bottom edge in the middle of its width."""
    net = (HERE / "calc-board.net").read_text(encoding="utf-8")
    j12 = re.search(r'\(comp\s+\(ref "J12"\)', net)
    if not j12:
        return ["the end contacts for the cubby (J12, CADR-0173) are not in the circuit: the board has only the back pads J11, which a pin in a slot's floor cannot reach (ASK-0156)"]
    red = []
    for name in ("CRADLE_DP", "CRADLE_5V", "CRADLE_DM"):
        block = re.search(rf'\(net\s+\(code "?\d+"?\)\s+\(name "/?{name}"\)(.*?)(?=\(net\s+\(code|\Z)', net, re.S)
        if not block or '(ref "J12")' not in block[1]:
            red.append(f"J12 has no pad on {name}")
    # the order across the edge is CADR-0116's, pin 1 to 5: D+, GND, 5 V, GND, D- (a turned order would pass the tests above)
    order = {}
    for name in ("CRADLE_DP", "GND", "CRADLE_5V", "CRADLE_DM"):
        block = re.search(rf'\(net\s+\(code "?\d+"?\)\s+\(name "/?{name}"\)(.*?)(?=\(net\s+\(code|\Z)', net, re.S)
        for pin in re.findall(r'\(node\s+\(ref "J12"\)\s+\(pin "(\d)"', block[1] if block else ""):
            order[pin] = name
    if [order.get(str(n)) for n in range(1, 6)] != ["CRADLE_DP", "GND", "CRADLE_5V", "GND", "CRADLE_DM"]:
        red.append(f"J12's pins 1 to 5 are not D+, GND, 5 V, GND, D-: {order}")
    gnd = re.search(r'\(net\s+\(code "?\d+"?\)\s+\(name "/?GND"\)(.*?)(?=\(net\s+\(code|\Z)', net, re.S)
    if not gnd or len(re.findall(r'\(ref "J12"\)', gnd[1])) < 2:
        red.append("J12 does not have two pads on GND (the order is D+, GND, 5 V, GND, D-)")
    at = {ref: (x, y) for ref, _, x, y in footprints()}.get("J12")
    # the board's bottom edge is at y 115.47 on the centre line; the row "netlist and board parity" proves the pads' nets
    if not at or abs(at[0] - 40.0) > 0.05 or not 113.0 <= at[1] <= 115.6:
        red.append(f"J12 is not at the bottom edge in the middle of the width (x 40.0, y 113.0 to 115.6): {at}")
    return red


ITEMS = [("1. BOM: every line has a real part, the assemblers' files are current", item_bom),
         ("2. Footprints: no placeholder, each checked against its part's drawing", item_footprints),
         ("3. ERC and DRC clean, with the project's rules and with JLCPCB's limits", item_drc),
         ("4. Open items of revision 2 closed (screen plug, wheels, PSRAM, switch height, tooling holes)", item_open),
         ("5. Shells: connector openings, mould and fit against this board", item_shell),
         ("6. Factory test pads are where the S1 to S3 rigs touch", item_rigs),
         ("7. Docking contacts on the bottom end face, for the cubby (CADR-0173)", item_dock)]


def hashes():
    return {p: hashlib.sha256((REPO / p).read_bytes().replace(b"\r\n", b"\n")).hexdigest() if (REPO / p).exists() else "missing" for p in LOCKED}


def main():
    ci = "--ci" in sys.argv
    if ci and not LOCK.exists():
        code, tags = run("git", "tag", "-l", TAG)
        if code == 0 and TAG in tags:   # best effort: CI may not have the tags
            print(f"FAULT the tag {TAG} is there and RELEASE-rev2.lock is not: the lock was taken away after the sign-off")
            return 1
        print("release gate: revision 2 is not signed (no RELEASE-rev2.lock): the board is in work. Run release_gate.py for the red items.")
        return 0
    if ci:   # signed: the locked files must be the signed ones
        was = json.loads(LOCK.read_text(encoding="utf-8"))["files"]
        now = hashes()
        changed = sorted(p for p in set(was) | set(now) if was.get(p) != now.get(p))   # both ways: a file taken off the list is a change
        for p in changed:
            print(f"FAULT {p} changed after revision 2 was signed (or is not in the lock): run release_gate.py, mend the red items, and --sign again")
        print(f"release gate: revision 2 is signed; {len(changed)} of {len(LOCKED)} locked files changed")
        return 1 if changed else 0
    reds = []
    for title, check in ITEMS:
        red = check()
        print(("RED   " if red else "green ") + title)
        for r in red:
            print("        " + r)
        reds += red
    old = json.loads(LOCK.read_text(encoding="utf-8")) if LOCK.exists() else {}
    now = hashes()
    was_n = old.get("sign", 2 if old else 0)   # the lock of PR 809 has no number: it is the second sign-off
    same_hw = bool(old) and all(old.get("files", {}).get(p) == now[p] for p in now if p not in SOFT)
    n = was_n if same_hw else was_n + 1
    print(f"release gate: {len(reds)} red items" + ("" if reds else f": revision 2 can be signed (--sign), sign-off {n}, tag {tag_of(n)}"))
    if "--sign" in sys.argv and not reds:
        LOCK.write_text(json.dumps({"what": "calc board revision 2, signed by release_gate.py --sign; do not edit", "sign": n, "tag": tag_of(n),
                                    "files": now}, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(f"wrote {LOCK.name}")
    return 1 if reds else 0


if __name__ == "__main__":
    sys.exit(main())
