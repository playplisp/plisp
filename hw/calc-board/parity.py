"""The routed board has the netlist's circuit. The gate runs this file.

    uv run --frozen --project hw python hw/calc-board/parity.py [netlist.net [board.kicad_pcb]]

calc-board.net is the circuit (SKiDL makes it from calc_board.py, and the gate holds it equal to that). KiCad's own check
of a board against its schematic needs a KiCad schematic, and this design has none. So this file reads both as text and
fails when: a part is in one and not in the other, or two times on the board; a part's footprint differs; a pin of the netlist is on another net on
the board, or has no pad there; a pad of the board has a net that the netlist does not give it. A pad with no number
(a hole, a mark) is not a pin.
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from sync import child, children, sexpr  # noqa: E402


def main() -> int:
    net = sexpr(Path(sys.argv[1] if sys.argv[1:] else HERE / "calc-board.net").read_text(encoding="utf-8"))
    pcb = sexpr(Path(sys.argv[2] if sys.argv[2:] else HERE / "calc-board.kicad_pcb").read_text(encoding="utf-8"))
    want_fp = {child(c, "ref")[1]: child(c, "footprint")[1] for c in children(child(net, "components"), "comp")}
    want = {}   # (ref, pin) -> net
    for n in children(child(net, "nets"), "net"):
        name = child(n, "name")[1]
        for node in children(n, "node"):
            want[(child(node, "ref")[1], child(node, "pin")[1])] = name
    got_fp, nets, seen = {}, {}, {}
    problems = []
    for fp in children(pcb, "footprint"):
        ref = next((p[2] for p in children(fp, "property") if p[1] == "Reference"), None) or ""
        seen[ref] = seen.get(ref, 0) + 1
        got_fp[ref] = fp[1]
        for pad in children(fp, "pad"):
            n = child(pad, "net")
            name = n[-1] if n else ""
            if not ref and name:
                problems.append(f"a part with no reference has a pad on net {name}")
            if pad[1] != "":
                nets.setdefault((ref, pad[1]), set()).add(name)   # several pads may share a number (a shell, a thermal pad)
    for ref, n in sorted(seen.items()):
        if ref and n > 1:
            problems.append(f"{ref}: {n} footprints on the board")
    got = {key: next(iter(s)) if len(s) == 1 else "(not one net: " + ", ".join(sorted(x or "none" for x in s)) + ")" for key, s in nets.items()}
    for ref in sorted(set(want_fp) - set(got_fp)):
        problems.append(f"{ref}: in the netlist, not on the board")
    for ref in sorted(r for r in set(got_fp) - set(want_fp) if r):
        problems.append(f"{ref}: on the board, not in the netlist")
    for ref in sorted(set(want_fp) & set(got_fp)):
        if want_fp[ref].split(":")[-1] != got_fp[ref].split(":")[-1]:   # the board's copy has no library name
            problems.append(f"{ref}: footprint {got_fp[ref]} on the board, {want_fp[ref]} in the netlist")
    for key in sorted(want):
        if key[0] not in got_fp:
            continue
        if key not in got:
            problems.append(f"{key[0]} pin {key[1]}: net {want[key]} in the netlist, no pad on the board")
        elif got[key] != want[key]:
            problems.append(f"{key[0]} pin {key[1]}: net {got[key] or '(none)'} on the board, {want[key]} in the netlist")
    for key in sorted(got):
        if got[key] and key not in want and key[0] in want_fp:
            problems.append(f"{key[0]} pad {key[1]}: net {got[key]} on the board, no net in the netlist")
    for p in problems[:40]:
        print("parity:", p)
    print(f"parity: {len(want_fp)} parts and {len(want)} pins in the netlist, {len(got_fp)} parts on the board, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
