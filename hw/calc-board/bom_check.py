# status: draft
"""Every line of the calc board's BOM names one real part, and the part is the right one (the maintainer, 2026-11-27: "Your
BOM must be perfect"; "a script gives a pass fail").

    python hw/calc-board/bom_check.py [--allow-open] [--list]

It reads the golden netlist (calc-board.net, made from calc_board.py: the one source) and bom-catalog.json (rows of
the JLCPCB / LCSC parts catalog, written by bom_catalog.py from the real database; its date is in the file).
For every part, from the fields of the part (docs/design/bom-and-sourcing.md section 2):
  DNP = yes       a footprint with no part: nothing to check;
  Source = board  copper only (a test pad, the keyring hole): nothing to check;
  Source = jlc    JLCPCB fits it. LCSC must be a number that is in the catalog. The catalog's maker part number must
                  be our MPN. The catalog's package must fit our footprint. For a resistor, a capacitor or a crystal
                  the catalog's value must be our value (and its voltage, if our value gives one);
  Source = consign or hand   it needs an MPN; if it has an LCSC number too, that is checked as above;
  Source = open   the part is not decided (calc_board.py OPEN_LINES gives the reason). Red, unless --allow-open: then
                  the open lines are listed and the check passes. The hardware gate runs it so until the schematic is
                  frozen (IP-5); an order needs the check with no option.
The board (calc-board.kicad_pcb) must say the same: KiCad's BOM and the JLCPCB and PCBWay files (tools/hw/bom_export.py)
come from the footprints' fields. Each footprint's LCSC, MPN and Source must be the netlist's, and a part with DNP = yes
must be marked "do not populate" there; so must Manufacturer and Note, and a part with no number (DNP, copper only)
must be out of the BOM and position files (bom_to_board.py sets them; run it after a change to the BOM in calc_board.py).
The catalog's part must be the part the circuit names, not only a part in the same package (identity_faults).
--max-open=N: red if more than N lines are open (the gate gives the number of today; it goes down only).
A value such as "100nF" with a footprint is not a part: a line with no Source is always red. All the parts of one
line (the same value and footprint) must name the same part. It also says basic or extended and the stock of each
part (stock under LOW is named; it is not a fault: it was true on the catalog's date only).
"""

import json
import re
import sys
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
NET = HERE / "calc-board.net"
CATALOG = HERE / "bom-catalog.json"
LOW = 2000

# our footprint (start of its name) -> what the catalog's package must match
PACKAGE = [
    ("R_0402", r"^0402$"), ("C_0402", r"^0402$"), ("C_0805", r"^0805$"), ("C_1206", r"^1206$"),
    ("SOT-23-5", r"^SOT-23-5$"), ("SOT-23-6", r"^SOT-23-6$"), ("SOT-563", r"^SOT-563$"), ("SOT-23", r"^SOT-23(-3)?$"),
    ("SOT-363", r"SOT-363"), ("VSSOP-8_2.3x2", r"^VSSOP-8$"), ("L_0805", r"^0805$"), ("FH34SRJ-10S", r"^SMD,P=0\.5mm"),
    ("D_SOD-323", r"^SOD-323$"), ("D_SOD-123", r"^SOD-123$"), ("D_SMF_SOD-123FL", r"^SOD-123FL$"), ("D_SOD-523", r"^SOD-523$"),
    ("R_0805", r"^0805$"), ("MSOP-10", r"^MSOP-10$"), ("MSOP-8", r"^MSOP-8$"),
    ("QFN-80", r"^QFN-80"), ("VQFN-16", r"QFN-16.*3x3"), ("TQFN-16", r"QFN-16.*3x3"), ("WSON-6", r"^WSON-6.*2x2"),
    ("Texas_X2QFN-12", r"X2-?QFN-12"), ("Crystal_SMD_3215", r"3215"), ("Crystal_SMD_3225", r"3225"),
    ("SOIC-8_5.3x5.3", r"^SOIC-8-208mil$"), ("SOIC-8_3.9x4.9", r"^SOP-8$"), ("L_1008_2520", r"^1008$"), ("Fuse_0805", r"^0805$"),
    ("USB_C_16P_MidMount", r"^SMD$"),                       # the catalog gives no package for the port: MADE_FOR is its check
    ("L_AOTA-B201610S", r"^0806$"),          # 2.0 x 1.6 mm is "0806" in inches
    ("SW_Push_1P1T_XKB_TS-1187A", r"5\.1x5\.1"), ("SW_SPST_B3U-1000P", r"3x2\.5"),
    ("SIQ-02FVS3", r"^SMD$"),                        # the catalog gives no package for the wheel: MADE_FOR is its check
]
# a connector's catalog package is a description, not a name: its maker part number must be the footprint's
BY_NAME = [("JST_SH_SM04B-SRSS-TB", "SM04B-SRSS-TB"), ("JST_SH_SM02B-SRSS-TB", "SM02B-SRSS-TB"), ("JST_GH_SM02B-GHS-TB", "SM02B-GHS-TB")]
# a footprint that is drawn for one maker's part: the catalog's maker part number must start with this, whatever the
# value says ("speaker", "BOOTSEL", a key's legend)
MADE_FOR = BY_NAME + [("SW_Push_1P1T_XKB_TS-1187A", "TS-1187A"), ("SW_SPST_B3U-1000P", "B3U-1000P"), ("L_AOTA-B201610S", "AOTA-B201610S"),
                      ("USB_C_16P_MidMount", "HC-TYPE-C-16P"), ("FH34SRJ-10S", "FH34SRJ-10S-0.5SH"), ("SIQ-02FVS3", "SIQ-02FVS3")]


def identity_faults(ref, value, fp, row):
    """Is the catalog's part the part that the circuit names? The package alone does not say: a BSS138 and an AO3401A
    are both SOT-23. A resistor, a capacitor and a crystal are known by value (want_in_description)."""
    kind, mpn, out = re.sub(r"\d", "", ref), row["mpn"].upper(), []
    name = next((n for start, n in MADE_FOR if fp.startswith(start)), None)
    if name:
        if not mpn.startswith(name.upper()):
            out.append(f"it is {row['mpn']}, our footprint is for {name}")
    elif kind not in ("R", "C", "Y") or not want_in_description(ref, value):   # an "R" that is no resistor: the fuse
        names = [t.upper() for t in value.split() if len(t) >= 5 and re.search(r"[A-Za-z]", t) and re.search(r"\d", t) and not re.fullmatch(r"[\d.]+[a-zA-Z]{1,3}", t)]
        if not any(t in mpn for t in names):
            out.append(f"it is {row['mpn']}, the circuit's value is {value!r}: the value must hold the part's name")
    if kind == "L":      # an inductor's catalog text may not give its value: the maker's code in the part number must
        m = re.match(r"([\d.]+)uH", value)
        code = (m[1].replace(".", "R") if "." in m[1] else m[1] + "R0") if m else None
        if not code or code not in mpn:
            out.append(f"it is {row['mpn']}: no {code or 'value'} in its name for {value.split()[0] if value else 'no value'}")
    return out


# The catalog gives no maker for these numbers. The maker is the one whose part number it is (the datasheet read for the
# circuit: TI SLVSF14 for the TPS61023, Omron's B3U sheet). The assemblers' BOM needs a maker on every line.
MAKER_IF_EMPTY = {"C919459": "Texas Instruments", "C231329": "Omron"}


def maker(lcsc, catalog):
    return (catalog.get(lcsc) or {}).get("maker", "") or MAKER_IF_EMPTY.get(lcsc, "")


def parts(text):
    out = []
    for m in re.finditer(r'\(comp\s+\(ref "([^"]+)"\)\s+\(value "([^"]*)"\)(.*?)(?=\(comp\s+\(ref|\(libparts|\Z)', text, re.S):
        ref, value, rest = m[1], m[2], m[3]
        fp = re.search(r'\(footprint "([^"]*)"', rest)
        fields = dict(re.findall(r'\(field\s+\(name "([^"]+)"\)\s+"([^"]*)"\)', rest))
        out.append((ref, value, fp[1].split(":")[-1] if fp else "", fields))
    return out


def want_in_description(ref, value):
    """What the catalog's description must hold for this part: its value, and its voltage if our value gives one."""
    kind = re.sub(r"\d", "", ref)
    v = value.split()[0] if value else ""
    out = []
    if kind == "R" and v == "0R":
        out.append("0Ω")
    elif kind == "R" and re.fullmatch(r"[\d.]+[kM]?", v):
        out.append(v + "Ω")
    elif kind == "C" and re.fullmatch(r"[\d.]+[pnu]F", v):
        out.append(v)
        out += [t for t in value.split()[1:] if re.fullmatch(r"[\d.]+V", t)]
    elif kind == "Y":
        out.append(re.match(r"[\d.]+k?M?Hz", v)[0] if re.match(r"[\d.]+k?M?Hz", v) else v)
    return out


def check_number(ref, value, fp, fields, catalog):
    lcsc, mpn = fields.get("LCSC", ""), fields.get("MPN", "")
    if not re.fullmatch(r"C\d{3,9}", lcsc):
        return ["no LCSC number"]
    row = catalog.get(lcsc)
    if row is None:
        return [f"{lcsc} is not in the catalog (bom-catalog.json; run bom_catalog.py: it refuses a number the database does not have)"]
    faults = []
    if row["mpn"] != mpn:
        faults.append(f"{lcsc} is {row['mpn']} in the catalog, our MPN is {mpn or 'empty'}")
    rule = next((rx for start, rx in PACKAGE if fp.startswith(start)), None)
    name = next((n for start, n in BY_NAME if fp.startswith(start)), None)
    if rule:
        if not re.search(rule, row["package"]):
            faults.append(f"{lcsc} has the package {row['package']}, our footprint is {fp}")
    elif name:
        if not row["mpn"].startswith(name):
            faults.append(f"{lcsc} is {row['mpn']}, our footprint is for {name}")
    else:
        faults.append(f"no rule says which package fits the footprint {fp}: add one to PACKAGE")
    faults += [f"{lcsc}: {f}" for f in identity_faults(ref, value, fp, row)]
    for token in want_in_description(ref, value):
        if not re.search(r"(?<![\d.])" + re.escape(token) + r"(?![\w.])", row["description"]):
            faults.append(f"{lcsc} is not {token}: {row['description'][:60]}")
    return faults


def faults_of(ref, value, fp, fields, catalog):
    if fields.get("DNP", "").lower() in ("yes", "true", "1") or fields.get("Source") == "board":
        return []
    source = fields.get("Source", "")
    if source == "open":
        return ["OPEN: " + fields.get("Note", "not decided")]
    if source == "jlc":
        return check_number(ref, value, fp, fields, catalog)
    if source in ("consign", "hand"):
        mpn = fields.get("MPN", "")
        if not mpn or (mpn == value and not fields.get("LCSC")):   # a value that is the part number passes when the catalog's row agrees (below)
            return ["no MPN"]
        return check_number(ref, value, fp, fields, catalog) if fields.get("LCSC") else []
    return ["no Source: the line names no part"]


def board_faults(all_parts, catalog):
    """Where the board's footprints do not carry the netlist's BOM fields."""
    sys.path.insert(0, str(HERE))
    from sync import children, sexpr
    pcb = sexpr((HERE / "calc-board.kicad_pcb").read_text(encoding="utf-8"))
    on_board = {}
    for fp in children(pcb, "footprint"):
        props = {p[1]: p[2] for p in children(fp, "property")}
        attr = next(iter(children(fp, "attr")), [])
        on_board[props.get("Reference", "")] = (props, "dnp" in attr, attr)
    out = []
    for ref, value, _, fields in all_parts:
        if ref not in on_board:
            out.append(f"{ref}: not on the board")
            continue
        props, dnp, attr = on_board[ref]
        want = {k: fields.get(k, "") for k in ("Source", "LCSC", "MPN", "Note")}
        want["Manufacturer"] = maker(want["LCSC"], catalog)
        if want["LCSC"] and not want["Manufacturer"]:
            out.append(f"{ref}: {want['LCSC']} has no maker in the catalog: add it to MAKER_IF_EMPTY")
        want["Value"] = value
        for k, v in want.items():
            if props.get(k, "") != v:
                out.append(f"{ref}.{k}: the board has {props.get(k, '')!r}, the netlist {v!r}")
        no_part = fields.get("DNP", "").lower() in ("yes", "true", "1")
        if dnp != no_part:
            out.append(f"{ref}: 'do not populate' is {dnp} on the board")
        out_of_files = no_part or fields.get("Source") == "board"     # or it reaches the assembler's files with no number
        for mark in ("exclude_from_bom", "exclude_from_pos_files"):
            if (mark in attr) != out_of_files:
                out.append(f"{ref}: '{mark}' is {mark in attr} on the board, must be {out_of_files}")
    return out


def main():
    catalog_file = json.loads(CATALOG.read_text(encoding="utf-8"))
    catalog = catalog_file["parts"]
    all_parts = parts(NET.read_text(encoding="utf-8"))
    lines = defaultdict(list)
    for ref, value, fp, fields in all_parts:
        key = (fields.get("LCSC") or fields.get("MPN") or value, fp) if fields.get("Source") in ("jlc", "consign", "hand") else (value, fp)
        lines[key].append((ref, value, fields))
    bad = opened = 0
    kinds, low, notes = defaultdict(int), [], []
    for (name, fp), members in sorted(lines.items(), key=lambda kv: (-len(kv[1]), kv[0])):
        faults = sorted({f for ref, value, fields in members for f in faults_of(ref, value, fp, fields, catalog)})
        is_open = bool(faults) and all(f.startswith("OPEN") for f in faults)
        bad += bool(faults) and not is_open
        opened += is_open
        fields = members[0][2]
        row = catalog.get(fields.get("LCSC", ""))
        if row and not faults:
            kinds[row["library"]] += 1
            if row["stock"] is not None and row["stock"] < LOW:   # None: a row from LCSC's page, which gives no stock
                low.append(f"{fields['LCSC']} {row['mpn']} ({row['stock']})")
        refs = " ".join(sorted((r for r, _, _ in members), key=lambda r: (re.sub(r"\d", "", r), int(re.sub(r"\D", "", r) or 0))))
        values = "/".join(sorted({v for _, v, _ in members}))[:28]
        for note in sorted({f.get("Note", "") for _, _, f in members} - {""}) if not faults else []:
            notes.append(f"{fields.get('LCSC', '')} {values} ({refs[:30]}): {note}")
        if faults or "--list" in sys.argv:
            what = f"{fields.get('LCSC', '')} {row['library'] if row else ''}".strip()
            print(f"{'OPEN ' if is_open else 'FAULT' if faults else 'ok   '} {len(members):3d} x {values} | {fp[:30]} | {what} | {refs[:60]}"
                  + (f" | {'; '.join(faults)}" if faults else ""))
    print(f"calc board BOM: {len(all_parts)} parts in {len(lines)} lines; catalog of {catalog_file['database file date']} ({catalog_file['source']})")
    print(f"  JLCPCB parts that pass: {kinds['basic']} basic, {kinds['extended']} extended; faults: {bad}; open (not decided): {opened}")
    if low:
        print(f"  stock under {LOW} on the catalog's date: " + ", ".join(low))
    for n in notes:
        print("  NOTE", n)
    print(f"  open lines: {opened} (the gate's limit is --max-open; it may go down only)")
    board = board_faults(all_parts, catalog)
    for f in board[:12]:
        print("FAULT board:", f)
    print(f"  board against netlist: {len(board)} differences" + (" (run bom_to_board.py)" if board else ""))
    bad += len(board)
    limit = next((int(a.split("=")[1]) for a in sys.argv if a.startswith("--max-open=")), None)
    if limit is not None and opened > limit:
        print(f"FAULT {opened} lines are open, the limit is {limit}: a new part must have a number")
        bad += 1
    if bad or (opened and "--allow-open" not in sys.argv):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
