# status: draft
"""The whole drawn schematic: writes each sheet and the first page, then checks the set against the netlist that
calc_board.py writes (CADR-0036: that file is the circuit; these sheets are its drawing).

    python book.py [outdir]

The check: every part is on one sheet only, no part is missing, and every net of the set has the netlist's pins and
no others. Then KiCad's ERC, and one PDF of all pages."""
import json
import subprocess
import sys
from pathlib import Path

import kisch
from kisch import G, Q, Sheet

HERE = Path(__file__).parent
NET = HERE.parent / "calc-board.net"
# name, page, the box's title, what is on it, the box's place on the first page
SHEETS = [
    ("usb", "4", "USB", "port, CC chip, 5 V out as a host, cradle contacts", (10, 24)),
    ("power", "3", "Power", "5 V in, charger, cell, 3.3 V, on/off circuit", (10, 52)),
    ("mcu", "2", "Processor", "RP2350B, flash, RAM, crystal, debug pads", (62, 38)),
    ("screen", "5", "Screen", "on/off bit, 5 V supply, connector", (114, 16)),
    ("keys", "6", "Keys and wheels", "key matrix, power key, two encoders", (114, 36)),
    ("sound", "7", "Sound and clock", "speaker amplifier, clock chip", (114, 56)),
    ("ports", "8", "Add-on ports", "Qwiic, SAO, pin row", (114, 76)),
]
FLAGS = []   # the flags are on the sheets, at a wire with a real pin (a flag alone with a power symbol fails ERC)


def root(out):
    S = Sheet("calc-board", "p'lisp calc board, revision 3", page="1")
    S.text("p'lisp calc board, revision 3", 10, 10, size=3, bold=True)
    S.text("Signals between sheets are global labels. Supply rails are power symbols.", 10, 13)
    S.text("The netlist comes from calc_board.py (SKiDL). These sheets are its drawing, checked pin by pin against it.", 10, 15)

    def line(*pts):
        S.items.append(["polyline", ["pts"] + [["xy", x * G, y * G] for x, y in pts],
                        ["stroke", ["width", 0.3], ["type", "solid"]], ["fill", ["type", "none"]], ["uuid", S.uid()]])
    line((44, 30), (53, 30), (53, 42), (62, 42))
    line((44, 58), (53, 58), (53, 46), (62, 46))
    line((96, 44), (105, 44))
    line((105, 22), (105, 82))
    for y in (22, 42, 62, 82):
        line((105, y), (114, y))
    S.text("USB data, CC alert", 45, 29.3)
    S.text("rails, on/off, cell voltage", 45, 60.3)
    S.text("SPI, on/off", 106, 21.3)
    S.text("rows, columns", 106, 41.3)
    S.text("I2S, I2C", 106, 61.3)
    S.text("I2C1, UART", 106, 81.3)
    rails = ["Supply rails",
             "VBUS: 5 V at the USB port (sheet 4)",
             "VSYS: the charger's output, from USB or from the cell (sheet 3)",
             "VBAT: the cell (sheet 3). The clock chip and the screen stay on it with the calc off",
             "+3V3: buck converter from VSYS, off with the calc (sheet 3)",
             "+1V1: the RP2350's own core regulator (sheet 2)",
             "PANEL_5V: the screen's 5 V, from the cell (sheet 5)",
             "V3_IO: fused 3.3 V for the add-on ports (sheet 8)"]
    for i, t in enumerate(rails):
        S.text(t, 10, 76 + 2 * i, bold=(i == 0))
    S.text("Revision 3, 2026-12-05: static protection on the open ports, one 100 nF at each supply pin of the processor, M3 holes.", 10, 96)
    for name, page, title, what, (x, y) in SHEETS:
        w, h = 34, 12
        eff = ["effects", ["font", ["size", 1.27, 1.27]], ["justify", "left", "bottom"]]
        S.items.append(["sheet", ["at", x * G, y * G], ["size", w * G, h * G], ["fields_autoplaced", "yes"],
                        ["stroke", ["width", 0.1524], ["type", "solid"]], ["fill", ["color", 0, 0, 0, 0.0]],
                        ["uuid", Q(kisch.sheet_uuid(name))],
                        ["property", Q("Sheetname"), Q(title), ["at", x * G, y * G - 0.7, 0], eff],
                        ["property", Q("Sheetfile"), Q(f"{name}.kicad_sch"), ["at", x * G, (y + h) * G + 0.6, 0],
                         ["effects", ["font", ["size", 1.27, 1.27]], ["justify", "left", "top"]]],
                        ["instances", ["project", Q("calc-board"), ["path", Q("/" + kisch.ROOT), ["page", Q(page)]]]]])
        S.text(f"Sheet {page}", x + 1, y + 3)
        S.text(what, x + 1, y + 5.5)
    if FLAGS:
        S.box(10, 84, 80, 100, "Supply flags for KiCad's rule check (no parts)")
        for i, net in enumerate(FLAGS):
            x = 16 + 12 * i
            S.W((x, 93), (x + 4, 93))
            S.PW(net, (x, 93), 1)
            S.flag((x + 4, 93))
    S.write(out / "calc-board.kicad_sch")
    pro = {"meta": {"filename": "calc-board.kicad_pro", "version": 3},
           "erc": {"rule_severities": {"lib_symbol_issues": "ignore", "lib_symbol_mismatch": "ignore",
                                       "footprint_link_issues": "ignore"}},
           "sheets": [[kisch.ROOT, "Root"]] + [[kisch.sheet_uuid(n), t] for n, _, t, _, _ in SHEETS]}
    (out / "calc-board.kicad_pro").write_text(json.dumps(pro, indent=2) + "\n", encoding="utf-8", newline="\n")
    return out / "calc-board.kicad_sch"


def main(argv):
    out = Path(argv[1]) if len(argv) > 1 else HERE
    ok = True
    for name, *_ in SHEETS:
        r = subprocess.run([sys.executable, "-X", "utf8", str(HERE / f"{name}.py"), str(out)], capture_output=True,
                           text=True, encoding="utf-8")
        line = (r.stdout.strip().splitlines() or [r.stderr.strip()[-300:]])[-1]
        print(line)
        ok &= line.endswith("all pins match")
        (out / f"{name}.pdf").unlink(missing_ok=True)
        (out / f"{name}.net").unlink(missing_ok=True)   # the set's PDF has every page
    sch = root(out)
    gold = kisch.golden(NET)
    mine = kisch.export_nets(sch, out / "book.net")
    refs = [str(c) for c in kisch.values(out / "book.net")]
    want = set(kisch.values(NET))
    bad = [f"{r} is drawn {refs.count(r)} times" for r in sorted(set(refs)) if refs.count(r) > 1]
    bad += [f"{r} is not drawn" for r in sorted(want - set(refs))]
    bad += [f"{r} is drawn but is not in the netlist" for r in sorted(set(refs) - want) if not r.startswith("#")]
    of = {n: net for net, nodes in gold.items() for n in nodes}
    seen = set()
    for name, nodes in mine.items():
        g = {of.get(n) for n in nodes}
        if g == {None}:
            continue            # a pin that the netlist leaves open
        if len(g) != 1:
            bad.append(f"net {name} joins {sorted(map(str, g))}")
            continue
        g = g.pop()
        if nodes != gold[g]:
            bad.append(f"{g}: missing {sorted(gold[g] - nodes)} extra {sorted(nodes - gold[g])} (drawn as {name})")
        seen.add(g)
    bad += [f"net {g} is not drawn" for g in sorted(set(gold) - seen) if len(gold[g]) > 1]
    print("whole set: " + ("\n".join(bad) if bad else f"{len(set(refs))} parts, {len(seen)} nets, all match"))
    (out / "book.net").unlink(missing_ok=True)
    erc = out / "calc-board-erc.json"
    erc.unlink(missing_ok=True)
    subprocess.run([str(kisch.CLI), "sch", "erc", "--format", "json", "--severity-all", "-o", str(erc), str(sch)],
                   capture_output=True)
    if not erc.is_file():
        print("ERC: KiCad wrote no report")
        return False
    rep = json.loads(erc.read_text(encoding="utf-8"))
    erc.unlink()
    count = {}
    for sh in rep.get("sheets", []):
        for v in sh.get("violations", []):
            key = (v["severity"], v["type"])
            count[key] = count.get(key, 0) + 1
            if v["severity"] == "error":
                print("  ERC", sh.get("path"), v["type"], v["description"], [i["description"] for i in v["items"]][:2])
    print("ERC:", ", ".join(f"{n} {s} {t}" for (s, t), n in sorted(count.items())) or "clean")
    kisch.render(sch, out)
    return ok and not bad and not any(s == "error" for s, _ in count)


if __name__ == "__main__":
    sys.exit(0 if main(sys.argv) else 1)
