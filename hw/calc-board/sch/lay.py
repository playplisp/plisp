# status: draft
"""What every sheet's layout file uses: the sheet, the netlist's values, and short names for the common parts."""
from pathlib import Path

import kisch
from kisch import Q, Sheet

HERE = Path(__file__).parent
NET = HERE.parent / "calc-board.net"
VALUE = kisch.values(NET)
w = lambda s: 0.21 * len(s)
FONT = ["effects", ["font", ["size", 1.27, 1.27]]]


def boxsym(name, left=(), right=(), top=(), bottom=(), width=None):
    """A plain rectangle symbol for a part that KiCad's libraries do not have. Each side: (number, name) pairs, top to
    bottom or left to right; None leaves a place empty."""
    rows = max(len(left), len(right), 1)
    cols = max(len(top), len(bottom))
    longest = max([len(n[1]) for n in left if n] + [0]) + max([len(n[1]) for n in right if n] + [0])
    hw = width or max(3, (longest * 0.45 + 1.5) / 2, (cols + 1) / 2)
    hw = round(hw + 0.49)
    hh = (rows + 1) / 2
    hh = round(hh + 0.49) if (rows % 2 == 0) else hh
    pins = []

    def pin(num, nm, x, y, ang):
        pins.append(["pin", "passive", "line", ["at", x * 2.54, y * 2.54, ang], ["length", 2.54],
                     ["name", Q(nm), FONT], ["number", Q(str(num)), FONT]])
    for side, x, ang in ((left, -hw - 1, 0), (right, hw + 1, 180)):
        y0 = (len(side) - 1) / 2
        for i, p in enumerate(side):
            if p:
                pin(p[0], p[1], x, round(y0 - i + 0.01), ang)
    for side, y, ang in ((top, hh + 1, 270), (bottom, -hh - 1, 90)):
        x0 = -(len(side) - 1) // 2
        for i, p in enumerate(side):
            if p:
                pin(p[0], p[1], x0 + i, y, ang)
    hide = ["effects", ["font", ["size", 1.27, 1.27]], ["hide", "yes"]]
    return ["symbol", Q(f"calc:{name}"), ["pin_names", ["offset", 1.016]], ["exclude_from_sim", "no"],
            ["in_bom", "yes"], ["on_board", "yes"],
            ["property", Q("Reference"), Q("U"), ["at", 0, 0, 0], FONT],
            ["property", Q("Value"), Q(name), ["at", 0, 0, 0], FONT],
            ["property", Q("Footprint"), Q(""), ["at", 0, 0, 0], hide],
            ["property", Q("Datasheet"), Q(""), ["at", 0, 0, 0], hide],
            ["symbol", Q(f"{name}_0_1"), ["rectangle", ["start", -hw * 2.54, hh * 2.54], ["end", hw * 2.54, -hh * 2.54],
                                          ["stroke", ["width", 0.254], ["type", "default"]],
                                          ["fill", ["type", "background"]]]],
            ["symbol", Q(f"{name}_1_1")] + pins]


class Tools:
    def __init__(self, name, title, page, paper="A3"):
        S = self.S = Sheet(name, title, page=page, paper=paper)
        for lb, nm in (("Device", "R"), ("Device", "C"), ("Device", "L"), ("Device", "D_Schottky"), ("Device", "D_TVS"),
                       ("Transistor_FET", "Q_PMOS_GSD"), ("Transistor_FET", "Q_NMOS_GSD"), ("Connector", "TestPoint")):
            S.sym(lb, nm)
        self.W, self.PW, self.LB, self.P, self.NC, self.text, self.box = S.W, S.PW, S.L, S.P, S.NC, S.text, S.box
        self.R, self.C, self.L, self.D, self.TVS = (self.two(k) for k in ("R", "C", "L", "D_Schottky", "D_TVS"))

    def two(self, kind):
        def f(ref, x, y, rot=0, **kw):
            return self.S.place(f"Device:{kind}", ref, VALUE[ref], x, y, rot, **kw)
        return f

    def part(self, libname, name, ref, x, y, rot=0, mirror=None, ref_at=None, val_at=None):
        key = self.S.sym(libname, name)
        return self.S.place(key, ref, VALUE[ref], x, y, rot, mirror, ref_at=ref_at, val_at=val_at)

    def custom(self, sym, ref, x, y, rot=0, mirror=None, ref_at=None, val_at=None):
        key = str(sym[1])
        self.S.libsyms.setdefault(key, sym)
        return self.S.place(key, ref, VALUE[ref], x, y, rot, mirror, ref_at=ref_at, val_at=val_at)

    def fet(self, ref, x, y, style):
        """'n' gate left, source down. 'n<' gate right. 'p' gate left, source up. 'p<' gate right, source up.
        'nup' gate left, source up. 'pass' in a rail: source left, drain right, gate down. 'pass<': source right."""
        kind = "Q_PMOS_GSD" if style[0] == "p" else "Q_NMOS_GSD"
        v = VALUE[ref]
        rot, mir = {"n": (0, None), "n<": (0, "y"), "p": (0, "x"), "p<": (180, None), "nup": (0, "x"),
                    "pass": (90, "y"), "pass<": (90, None)}[style]
        if style.startswith("pass"):
            ra, va = (1.4 + w(ref), 2.6), (1.4 + w(v), 3.6)
        elif style.endswith("<"):
            ra, va = (-2.1 - w(ref), -0.5), (-2.1 - w(v), 0.5)
        else:
            ra, va = (2.1 + w(ref), -0.5), (2.1 + w(v), 0.5)
        return self.S.place(f"Transistor_FET:{kind}", ref, v, x, y, rot, mir, ref_at=ra, val_at=va)

    def tp(self, ref, x, y, rot=0, at=None):
        if at is None:
            at = {0: (0.9 + w(ref), -1.0), 180: (0.9 + w(ref), 1.0), 90: (-1.6 - w(ref), 0), 270: (1.6 + w(ref), 0)}[rot]
        return self.S.place("Connector:TestPoint", ref, VALUE[ref], x, y, rot, ref_at=at, val_at="hide")

    def gl(self, name, at, rot=0, shape="bidirectional"):
        self.S.L(name, at, rot, "global", shape)

    def out(self, at, name, shape="output", d=2):
        """A wire of d steps from a point (a pin) to the right, and the label."""
        p = self.S.P(at)
        self.S.segs.append((p, (p[0] + d, p[1])))
        self.S.labels.append((name, (p[0] + d, p[1]), 0, "global", shape))

    def inp(self, at, name, shape="input", d=2):
        p = self.S.P(at)
        self.S.segs.append((p, (p[0] - d, p[1])))
        self.S.labels.append((name, (p[0] - d, p[1]), 180, "global", shape))

    def finish(self, argv):
        import sys
        out = Path(argv[1]) if len(argv) > 1 else HERE
        sch = out / f"{self.S.name}.kicad_sch"
        self.S.write(sch)
        bad = kisch.check(self.S, sch, kisch.golden(NET))
        n = len([r for r in self.S.parts if r[0] != "#"])
        print(f"{self.S.name}: " + ("\n".join(bad) if bad else f"{n} parts, all pins match"))
        kisch.render(sch, out)
        (out / f"{self.S.name}.net").unlink(missing_ok=True)
        return not bad
