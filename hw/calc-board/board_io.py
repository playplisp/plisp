"""Write board-io.json, the owners' pins for the site (WS-HW-5), from the golden netlist and calc.scad's places.

    uv run --frozen --project hw python hw/calc-board/board_io.py          # write it, and the site's copy
    uv run --frozen --project hw python hw/calc-board/board_io.py --check  # the gate: is it current?

Owners' pins only (CADR-0138): each pin's label, GPIO and place, the free GPIO, the rail and the clock's name. The netlist itself
is not published (CADR-0037). sync.py proves that KiCad has the pins at these places.
"""

import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "board-io.json"
WEB = HERE.parents[1] / "web" / "public" / "board-io.json"
CONNECTORS = (("J6", "row", "Wire row", False), ("J7", "sao", "SAO port", False), ("J8", "qwiic-left", "Qwiic, left", True), ("J9", "qwiic-right", "Qwiic, right", True))


def make() -> str:
    text = (HERE / "calc-board.net").read_text(encoding="utf-8")
    par = json.loads((HERE.parent / "enclosure" / "board-params.json").read_text(encoding="utf-8"))
    value = dict(re.findall(r'\(comp\s+\(ref "([^"]+)"\)\s+\(value "([^"]*)"\)', text))
    nets = {m[1]: re.findall(r'\(node\s+\(ref "([^"]+)"\)\s+\(pin "([^"]+)"\)', m[2]) for m in
            re.finditer(r'\(net\s+\(code "?\d+"?\)\s+\(name "([^"]*)"\)(.*?)(?=\(net\s+\(code|\Z)', text, re.S)}
    where = {node: name for name, nodes in nets.items() for node in nodes}
    pins = {p: g for g, p in gpio_pins().items()}

    def gpio(net, seen=frozenset()):
        """The GPIO of a net, straight or through one series resistor."""
        for ref, pin in nets[net]:
            if ref == "U1" and pin in pins:
                return pins[pin]
        if seen:
            return None
        for ref, pin in nets[net]:
            if ref.startswith("R") and value[ref] == "100":
                found = gpio(where[(ref, "1" if pin == "2" else "2")], seen | {ref})
                if found is not None:
                    return found
        return None

    def label(net, n):
        fixed = {"GND": "GND", "V3_IO": "3.3 V", "V3_QWIIC": "3.3 V", "IO_TX": "TX", "IO_RX": "RX", "IO_SDA": "SDA", "IO_SCL": "SCL"}
        if net in fixed:
            return fixed[net]
        if n is None:
            raise SystemExit(f"board_io: {net} is on a connector with no GPIO behind it")
        return f"{n}"

    connectors = []
    for ref, name, title, fitted in CONNECTORS:
        if ("NOT FITTED" in value[ref]) == fitted:
            raise SystemExit(f"board_io: {ref} is {value[ref]}, not {'fitted' if fitted else 'left empty'}")
        out = []
        for k in range(1, 1 + sum(r == ref and p.isdigit() for r, p in where)):
            net = where[(ref, str(k))]
            n = None if net in ("GND", "V3_IO", "V3_QWIIC") else gpio(net)
            x, y = place(par, name, k)
            out.append({"label": label(net, n), **({} if n is None else {"gpio": n}), "x": x, "y": y})
        connectors.append({"id": name, "name": title, "fitted": fitted, "pins": out})
    used = {g for p, g in pins.items() if ("U1", p) in where}
    fuse = [v for r, v in value.items() if v.startswith("FUSE")]
    if len(fuse) != 1:
        raise SystemExit(f"board_io: {len(fuse)} fuses")
    data = {"schema": 1, "source": "hw/calc-board/board_io.py; do not edit", "connectors": connectors, "free": sorted(set(range(48)) - used),
            "rail": {"volts": 3.3, "fuse_ma": int(re.search(r"\d+", fuse[0])[0])}, "clock": re.match(r"[A-Z]+\d+", value["U5"])[0]}
    return json.dumps(data, ensure_ascii=False, indent=1) + "\n"


def place(par, name, k):
    """A pin's place, mm, in board3d.json's frame. A Qwiic's four contacts are 1 mm apart, 2 mm inward of its centre."""
    if name in ("row", "sao"):
        return par[name]["pins"][k - 1]
    left = name == "qwiic-left"
    x, y = par["qwiic"]["at"][0 if left else 1]
    return [round(x + (2.0 if left else -2.0), 3), round(y + (k - 2.5) * (1 if left else -1), 3)]


def gpio_pins() -> dict[int, str]:
    """GPIO -> pin of U1, from calc_board.py's own table (check.py compares it with KiCad's symbol)."""
    src = (HERE / "calc_board.py").read_text(encoding="utf-8")
    table = re.search(r"GP = dict\(enumerate\(\((.*?)\)\)\)", src, re.S)[1]
    return {g: p for g, p in enumerate(re.findall(r"\d+", table))}


def main() -> int:
    text = make()
    files = [OUT] + ([WEB] if WEB.parent.exists() else [])
    if "--check" in sys.argv[1:]:
        stale = [f for f in files if not f.exists() or f.read_text(encoding="utf-8") != text]
        for f in stale:
            print(f"{f} is not what the netlist and calc.scad give: run hw/calc-board/board_io.py")
        print("board-io.json is current" if not stale else "stale")
        return 1 if stale else 0
    for f in files:
        f.write_text(text, encoding="utf-8", newline="\n")
        print(f"wrote {f}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
