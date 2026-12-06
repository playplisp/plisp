# status: draft
"""The release gate of the calc board's revision 3: is the board "final for real"? (the maintainer, 2026-11-29, for revision 2.)

    python hw/calc-board/release_gate.py            # every item, red items as one list; exit 1 if one is red
    python hw/calc-board/release_gate.py --ci       # the hardware gate's row (see below)
    python hw/calc-board/release_gate.py --sign     # all green: write RELEASE-rev3.lock (the board is final)

The items are those of RELEASE-rev3.md, in its order. "Final" means: every item is green, RELEASE-rev3.lock is written
by --sign, and the commit has the sign-off's tag (calc-board-rev3-final for the first, calc-board-rev3-final-2 for the
second, and so on: RELEASE-rev3.md lists them). The lock holds the hash of each file the factory gets its
data from. Any later change to one of them makes the lock stale: --ci is then red until the gate is run and signed
again. Before the first --sign there is no lock, and --ci only prints that the board is in work (a red row
would stop every other lane's merge).

Revision 2 stays as it is at its tag calc-board-rev2-final-2; RELEASE-rev2.md and RELEASE-rev2.lock are its record and
are not read here.

Item 5 runs every script row of the hardware gate (some minutes). The lock cannot guard against its own removal: a
PR that deletes RELEASE-rev3.lock shows that in its diff, and --ci is red when the tag is there and the lock is not.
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
LOCK = HERE / "RELEASE-rev3.lock"
SIGNOFF = HERE / "rev3-signoff.json"   # the checker's score and the six lines of the gate before an order, with their evidence
SOURCES = HERE / "footprint-sources.json"
PROBES = REPO / "hw" / "factory" / "rigs" / "probe-map.json"   # WS-FK writes it: where each rig's pins touch the board
# The files the factory's data comes from. A change to one of them reopens the release.
LOCKED = ["hw/calc-board/calc-board.kicad_pcb", "hw/calc-board/calc-board.kicad_pro", "hw/calc-board/calc-board.net",
          "hw/calc-board/calc_board.py", "hw/calc-board/bom-catalog.json", "hw/calc-board/fab/bom-jlcpcb.csv",
          "hw/calc-board/fab/bom-pcbway.csv", "hw/calc-board/footprint-sources.json", "hw/calc-board/jlc-rules.kicad_dru",
          "hw/calc-board/release_gate.py", "hw/calc-board/RELEASE-rev3.md", "hw/calc-board/rev3-signoff.json",
          "hw/factory/rigs/probe-map.json"]
LOCKED += sorted(p.relative_to(REPO).as_posix() for p in (HERE / "plisp.pretty").glob("*.kicad_mod"))
# The hardware gate's rows that judge the shells against this board (hw/gate.toml).
SHELL_ROWS = ["calc connector openings", "calc case mould pull", "calc mould two-part", "calc shells alike",
              "calc case fit", "calc-board KiCad and OpenSCAD sync"]
TOOLING = [(4.6, 2.8), (62.0, 112.65)]   # the fixture's two pins: H1 and the lower right cut-out. The cut-out moved 0.75 mm
# down with the longer board (CADR-0292); WS-FK was told 111.9 on 2026-11-29 and 112.65 on 2026-12-06
TAG = "calc-board-rev3-final"
# A sign-off gets the next number only when the hardware changed: a change to the gate itself or to its checklist is
# signed under the same number.
SOFT = ("hw/calc-board/release_gate.py", "hw/calc-board/RELEASE-rev3.md")


def tag_of(n):
    return TAG if n == 1 else f"{TAG}-{n}"
J2_AT = (40.0, 38.6)   # the screen plug, on the back below the slot (calc.scad j2_at, the plastics lane, 2026-11-30)
SLOT = (35.0, 43.6, 45.0, 45.6)   # the slot for the screen's tail (calc.scad fpc_slot, in KiCad's frame)
COVER_HOLES = [(24.8, 43.7), (55.2, 43.7), (12.6, 81.7), (67.4, 81.7)]   # 2.2 mm, for a cover over the cell (calc.scad cover_holes)
BAR = 85.0   # the board checker's overall score that revision 3 needs (CADR-0281)
LINES = 6    # the gate before an order (docs/workstreams/WS-HW/rev3-plan.md section 5)


def run(*cmd):
    try:
        p = subprocess.run([str(c) for c in cmd], cwd=REPO, capture_output=True, text=True, encoding="utf-8", errors="replace")
    except FileNotFoundError:
        return None, f"{cmd[0]} is not on this machine"
    return p.returncode, (p.stdout + p.stderr)


def kicad_cli():
    for c in ("kicad-cli", str(Path.home() / "AppData/Local/Programs/KiCad/10.0/bin/kicad-cli.exe"), r"C:\Program Files\KiCad\10.0\bin\kicad-cli.exe"):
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
    """Revision 3's changes that a file can show (docs/workstreams/WS-HW/rev3-plan.md section 1), and what revision 2's
    gate held that must still be true."""
    red = []
    text = BOARD.read_text(encoding="utf-8")
    ink = json.loads((REPO / "hw" / "enclosure" / "ink" / "silk-art.json").read_text(encoding="utf-8"))
    if ink.get("revision") != 3:
        red.append(f"the silkscreen art (hw/enclosure/ink/silk-art.json) is revision {ink.get('revision')}'s: the back says 'rev 2', "
                   "and its labels for USB-C, the IO row and a Qwiic socket are where revision 2 had the parts")
    fps = {ref: (name, x, y) for ref, name, x, y in footprints()}
    j2 = fps.get("J2")
    if not j2 or abs(j2[1] - J2_AT[0]) > 0.05 or abs(j2[2] - J2_AT[1]) > 0.05:
        red.append(f"the screen plug J2 is not at {J2_AT}: {j2}")
    side = re.search(r'\(footprint "[^"]*FH34SRJ[^"]*"\s*\(layer "([^"]+)"', text)
    if not side or side[1] != "B.Cu":
        red.append("the screen plug J2 is not on the back (plan row 1)")
    lines = [tuple(float(v) for v in m.groups()) for m in re.finditer(
        r'\(gr_line\s+\(start (-?[\d.]+) (-?[\d.]+)\)\s+\(end (-?[\d.]+) (-?[\d.]+)\)(?:(?!\(gr_).)*?\(layer "Edge.Cuts"\)', text, re.S)]
    inside = [q for q in lines if all(SLOT[0] - 0.01 <= q[i] <= SLOT[2] + 0.01 and SLOT[1] - 0.01 <= q[i + 1] <= SLOT[3] + 0.01 for i in (0, 2))]
    if len(inside) != 4:
        red.append(f"the slot for the screen's tail at {SLOT} is not in the outline (plan row 1): {len(inside)} of its 4 lines")
    cuts = [(float(m[1]), float(m[2])) for m in re.finditer(r'\(gr_circle\s+\(center (-?[\d.]+) (-?[\d.]+)\)(.*?)\n\t\)', text, re.S)
            if '(layer "Edge.Cuts")' in m[3]]
    for hole in COVER_HOLES:
        if not any(abs(x - hole[0]) < 0.05 and abs(y - hole[1]) < 0.05 for x, y in cuts):
            red.append(f"the cover hole at {hole} is not in the outline (plan row 8)")
    net = (HERE / "calc-board.net").read_text(encoding="utf-8")
    values = re.findall(r'\(comp\s+\(ref "([^"]+)"\)\s+\(value "([^"]*)"', net)
    count = lambda want: sum(1 for _, v in values if v == want)   # noqa: E731
    if count("1k") < 17:
        red.append(f"{count('1k')} resistors of 1 k: the 11 key lines and the 6 wheel lines need 17 (plan row 2)")
    if sum(1 for _, v in values if v.startswith("ESD H3V3LD5B")) < 12:
        red.append("fewer than 12 places for an ESD diode on the key lines and the power key's line (plan row 2)")
    if count("SRV05-4") < 2:
        red.append("fewer than 2 four-line ESD arrays at the Qwiic ports (plan row 2)")
    if count("SMF24A") != 1:
        red.append("no surge diode on the USB 5 V (plan row 9)")
    if fps.get("L1", ("",))[0] != "L_AOTA-B201610S_dot":
        red.append("the coil L1 does not have the footprint with the polarity dot (plan row 4)")
    if fps.get("J6", ("",))[0] != "PinHeader_1x07_P2.54mm_Vertical":
        red.append("the IO row J6 is not the 7-pin row")
    for ref in ("J7", "J8", "J9"):   # CADR-0284: the SAO header and both Qwiic ports are complete
        pins = set(re.findall(rf'\(node\s+\(ref "{ref}"\)\s+\(pin "(\d)"', net))
        if len(pins) != (6 if ref == "J7" else 4):
            red.append(f"{ref} has {len(pins)} pins on a net: the SAO header and both Qwiic ports stay complete (CADR-0284)")
    for ref in ("ENC1", "ENC2"):
        if fps.get(ref, ("",))[0] != "SIQ-02FVS3":
            red.append(f"the wheel {ref} does not have the footprint SIQ-02FVS3")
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
    # the board's bottom edge is at y 116.22 on the centre line (0.75 mm longer, CADR-0292); the row "netlist and board parity" proves the pads' nets
    if not at or abs(at[0] - 40.0) > 0.05 or not 113.75 <= at[1] <= 116.35:
        red.append(f"J12 is not at the bottom edge in the middle of the width (x 40.0, y 113.75 to 116.35): {at}")
    return red


def board_hash():
    return hashlib.sha256(BOARD.read_bytes().replace(b"\r\n", b"\n")).hexdigest()


def item_checker():
    """CADR-0281: the layout checker (class C2, JLC rules) gives this very board 85 or more overall. The checker
    is not in this repository, so its result is written to rev3-signoff.json with the board's hash."""
    if not SIGNOFF.exists():
        return [f"{SIGNOFF.name} is not there"]
    c = json.loads(SIGNOFF.read_text(encoding="utf-8")).get("checker", {})
    red = []
    if c.get("board_sha256") != board_hash():
        red.append("the checker's score in rev3-signoff.json is for another board: score this board and write its score and hash")
    elif not (isinstance(c.get("overall"), (int, float)) and c["overall"] >= BAR and c.get("hard_failed") == 0 and c.get("connected_pct") == 100):
        red.append(f"the checker gives overall {c.get('overall')}, connected {c.get('connected_pct')} %, hard rules failed {c.get('hard_failed')}: the bar is {BAR}, 100 % and 0")
    return red


def item_before_order():
    """The six lines of the gate before an order: each is done, or the maintainer waived it by name. The evidence is a file, a
    PR or his words with their date. Only his words close line 3 and line 6, and a waiver."""
    if not SIGNOFF.exists():
        return [f"{SIGNOFF.name} is not there"]
    lines = json.loads(SIGNOFF.read_text(encoding="utf-8")).get("before_order", [])
    red = []
    if len(lines) != LINES:
        red.append(f"rev3-signoff.json has {len(lines)} lines of the gate before an order, not {LINES}")
    for k, ln in enumerate(lines, 1):
        if ln.get("state") not in ("done", "waived") or not str(ln.get("evidence", "")).strip():
            red.append(f"line {k} is open: {ln.get('what', '')}")
    code, out = run(sys.executable, REPO / "hw" / "mech" / "audit.py", "--check")
    if code != 0:
        red.append("line 4: the fit audit is red: " + (out.strip().splitlines() or ["no output"])[-1][:200])
    return red


ITEMS = [("1. BOM: every line has a real part, the assemblers' files are current", item_bom),
         ("2. Footprints: no placeholder, each checked against its part's drawing", item_footprints),
         ("3. ERC and DRC clean, with the project's rules and with JLCPCB's limits", item_drc),
         ("4. Revision 3's changes are on the board (slot, screen plug on the back, 1 k and ESD places, cover holes, SAO and Qwiic complete)", item_open),
         ("5. Shells: connector openings, mould and fit against this board", item_shell),
         ("6. Factory test pads are where the S1 to S3 rigs touch", item_rigs),
         ("7. Docking contacts on the bottom end face, for the cubby (CADR-0173)", item_dock),
         ("8. The board checker gives this board 85 or more, all connected, no hard rule failed (CADR-0281)", item_checker),
         ("9. The gate before an order: six lines, each done or waived by the maintainer", item_before_order)]


def hashes():
    return {p: hashlib.sha256((REPO / p).read_bytes().replace(b"\r\n", b"\n")).hexdigest() if (REPO / p).exists() else "missing" for p in LOCKED}


def main():
    ci = "--ci" in sys.argv
    if ci and not LOCK.exists():
        code, tags = run("git", "tag", "-l", TAG)
        if code == 0 and TAG in tags:   # best effort: CI may not have the tags
            print(f"FAULT the tag {TAG} is there and RELEASE-rev3.lock is not: the lock was taken away after the sign-off")
            return 1
        print("release gate: revision 3 is not signed (no RELEASE-rev3.lock): the board is in work. Run release_gate.py for the red items.")
        return 0
    if ci:   # signed: the locked files must be the signed ones
        was = json.loads(LOCK.read_text(encoding="utf-8"))["files"]
        now = hashes()
        changed = sorted(p for p in set(was) | set(now) if was.get(p) != now.get(p))   # both ways: a file taken off the list is a change
        for p in changed:
            print(f"FAULT {p} changed after revision 3 was signed (or is not in the lock): run release_gate.py, mend the red items, and --sign again")
        print(f"release gate: revision 3 is signed; {len(changed)} of {len(LOCKED)} locked files changed")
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
    was_n = old.get("sign", 0)
    same_hw = bool(old) and all(old.get("files", {}).get(p) == now[p] for p in now if p not in SOFT)
    n = was_n if same_hw else was_n + 1
    print(f"release gate: {len(reds)} red items" + ("" if reds else f": revision 3 can be signed (--sign), sign-off {n}, tag {tag_of(n)}"))
    if "--sign" in sys.argv and not reds:
        LOCK.write_text(json.dumps({"what": "calc board revision 3, signed by release_gate.py --sign; do not edit", "sign": n, "tag": tag_of(n),
                                    "files": now}, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(f"wrote {LOCK.name}")
    return 1 if reds else 0


if __name__ == "__main__":
    sys.exit(main())
