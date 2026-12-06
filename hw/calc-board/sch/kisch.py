# status: draft
"""Write a KiCad schematic sheet from a hand-made layout: parts at stated places, wires drawn point by point.

The circuit's source stays `calc_board.py` (CADR-0036). A sheet made with this file is a drawing of it for a reader;
`check()` exports the sheet's netlist with kicad-cli and compares every pin's net with the golden netlist.

Coordinates are in grid steps of 2.54 mm (halves allowed), x to the right, y down, as on the sheet.
"""
import copy
import math
import pickle
import re
import subprocess
import uuid
import os
from pathlib import Path

G = 2.54
KICAD = Path(os.environ.get("KICAD_HOME") or Path.home() / "AppData/Local/Programs/KiCad/10.0")   # KiCad 10's folder
SYMDIR = KICAD / "share/kicad/symbols"
CLI = KICAD / "bin/kicad-cli.exe"
NS = uuid.UUID("6f1d3c1e-0b7a-4c57-9d0e-7a1f1c0a51c0")


class Q(str):
    """A quoted string in an s-expression."""


def parse(text):
    tok = re.compile(r'\(|\)|"(?:\\.|[^"\\])*"|[^\s()]+')
    stack, cur = [], []
    for m in tok.finditer(text):
        t = m.group(0)
        if t == "(":
            stack.append(cur)
            cur = []
        elif t == ")":
            done, cur = cur, stack.pop()
            cur.append(done)
        elif t[0] == '"':
            cur.append(Q(t[1:-1].replace('\\"', '"').replace("\\\\", "\\")))
        else:
            cur.append(t)
    return cur[0]


def emit(x, depth=0):
    if isinstance(x, Q):
        return '"' + x.replace("\\", "\\\\").replace('"', '\\"') + '"'
    if isinstance(x, str):
        return x
    if isinstance(x, float):
        return f"{x:.4f}".rstrip("0").rstrip(".")
    if isinstance(x, int):
        return str(x)
    flat = "(" + " ".join(emit(i) for i in x) + ")"
    if len(flat) < 100 or depth > 6:
        return flat
    pad = "\n" + "\t" * (depth + 1)
    return "(" + emit(x[0]) + "".join(pad + emit(i, depth + 1) for i in x[1:]) + "\n" + "\t" * depth + ")"


_libs = {}


def lib(name, symdir=SYMDIR):
    if name not in _libs:
        src = Path(symdir) / f"{name}.kicad_sym"
        cache = Path(__file__).parents[2] / "build" / "sch-cache" / f"{name}.pickle"
        if cache.exists() and cache.stat().st_mtime > src.stat().st_mtime:
            _libs[name] = pickle.loads(cache.read_bytes())
        else:
            tree = parse(src.read_text(encoding="utf-8"))
            _libs[name] = {s[1]: s for s in tree[1:] if isinstance(s, list) and s[0] == "symbol"}
            cache.parent.mkdir(parents=True, exist_ok=True)
            cache.write_bytes(pickle.dumps(_libs[name]))
    return _libs[name]


def libsym(libname, name):
    """The symbol, with `extends` flattened, named for a sheet's lib_symbols."""
    s = copy.deepcopy(lib(libname)[name])
    ext = [i for i in s if isinstance(i, list) and i[0] == "extends"]
    if ext:
        parent = ext[0][1]
        base = libsym(libname, parent)
        props = {i[1]: i for i in s if isinstance(i, list) and i[0] == "property"}
        out = []
        for i in base:
            if isinstance(i, list) and i[0] == "property" and i[1] in props:
                out.append(props.pop(i[1]))
            elif isinstance(i, list) and i[0] == "symbol":
                i[1] = Q(name + i[1][len(parent):])
                out.append(i)
            else:
                out.append(i)
        out[1:1] = []
        s = out + list(props.values())
    s[1] = Q(f"{libname}:{name}")
    return s


def sympins(sym):
    """number -> (x, y, angle, name) in the symbol's own frame (y up)."""
    pins = {}
    for sub in sym:
        if isinstance(sub, list) and sub[0] == "symbol":
            for p in sub:
                if isinstance(p, list) and p[0] == "pin":
                    d = {i[0]: i for i in p if isinstance(i, list)}
                    at = d["at"]
                    pins[str(d["number"][1])] = (float(at[1]), float(at[2]), float(at[3]) if len(at) > 3 else 0.0,
                                                 str(d["name"][1]))
    return pins


def xform(x, y, rot, mirror):
    """Symbol frame (y up) -> offset on the sheet (y down): turned first, then mirrored on the sheet."""
    sx, sy = x, -y
    a = math.radians(rot)
    c, s = round(math.cos(a)), round(math.sin(a))
    sx, sy = sx * c + sy * s, -sx * s + sy * c
    if mirror == "y":
        sx = -sx
    if mirror == "x":
        sy = -sy
    return sx, sy


class Part:
    def __init__(self, sheet, lib_id, ref, value, x, y, rot, mirror, sym, fields, footprint):
        self.sheet, self.lib_id, self.ref, self.value = sheet, lib_id, ref, value
        self.x, self.y, self.rot, self.mirror = x * G, y * G, rot, mirror
        self.pins = sympins(sym)
        self.fields, self.footprint = fields, footprint

    def pin(self, n):
        n = str(n)
        if n not in self.pins:
            byname = [k for k, v in self.pins.items() if v[3] == n]
            if len(byname) != 1:
                raise KeyError(f"{self.ref}: pin {n}: {sorted(self.pins)}")
            n = byname[0]
        px, py, _, _ = self.pins[n]
        dx, dy = xform(px, py, self.rot, self.mirror)
        return (round((self.x + dx) / G, 4), round((self.y + dy) / G, 4))


class Sheet:
    def __init__(self, name, title, paper="A3", rev="3", page="1", pages="1"):
        self.name, self.title, self.paper, self.rev, self.page, self.pages = name, title, paper, rev, page, pages
        self.uuid = str(uuid.uuid5(NS, name))
        self.libsyms, self.parts, self.items, self.segs = {}, {}, [], []
        self.labels, self.noconn, self.npwr, self.n = [], [], 0, 0
        self.o = (0, 0)   # added to every stated point (not to a pin's place): moves a block as one

    def uid(self):
        self.n += 1
        return Q(str(uuid.uuid5(NS, f"{self.name}/{self.n}")))

    # ---- parts
    def sym(self, libname, name, alias=None):
        key = alias or f"{libname}:{name}"
        if key not in self.libsyms:
            self.libsyms[key] = libsym(libname, name)
        return key

    def power_sym(self, net):
        """A supply symbol. KiCad's own where it has one; else KiCad's VCC with the net's name."""
        if net in lib("power"):
            return self.sym("power", net)
        key = f"calc:{net}"
        if key not in self.libsyms:
            s = libsym("power", "VCC")
            s[1] = Q(key)
            for i in s:
                if isinstance(i, list) and i[0] == "property" and i[1] == "Value":
                    i[2] = Q(net)
                if isinstance(i, list) and i[0] == "symbol":
                    i[1] = Q(net + i[1][3:])
                    for p in i:
                        if isinstance(p, list) and p[0] == "pin":
                            for f in p:
                                if isinstance(f, list) and f[0] == "name":
                                    f[1] = Q(net)
            self.libsyms[key] = s
        return key

    def place(self, lib_id, ref, value, x, y, rot=0, mirror=None, ref_at=None, val_at=None, footprint=""):
        x, y = x + self.o[0], y + self.o[1]
        p = Part(self, lib_id, ref, value, x, y, rot, mirror, self.libsyms[lib_id], (ref_at, val_at), footprint)
        if ref in self.parts:
            raise ValueError(f"{ref} placed twice")
        self.parts[ref] = p
        return p

    def P(self, where):
        """A point: (x, y), or 'R7.1' (a pin's end)."""
        if isinstance(where, str):
            ref, pin = where.split(".", 1)
            return self.parts[ref].pin(pin)
        return (where[0] + self.o[0], where[1] + self.o[1])

    # ---- wires
    def W(self, *pts, first="h"):
        """A wire through the points. ('x', v) and ('y', v) move one axis. Two points that are not in line are joined
        by a corner: horizontal first (first='h') or vertical first ('v')."""
        cur = self.P(pts[0])
        for nxt in pts[1:]:
            if isinstance(nxt, tuple) and nxt[0] == "x":
                nxt = (nxt[1] + self.o[0], cur[1])
            elif isinstance(nxt, tuple) and nxt[0] == "y":
                nxt = (cur[0], nxt[1] + self.o[1])
            elif isinstance(nxt, tuple) and nxt[0] == "dx":
                nxt = (cur[0] + nxt[1], cur[1])
            elif isinstance(nxt, tuple) and nxt[0] == "dy":
                nxt = (cur[0], cur[1] + nxt[1])
            else:
                nxt = self.P(nxt)
            if cur[0] != nxt[0] and cur[1] != nxt[1]:
                mid = (nxt[0], cur[1]) if first == "h" else (cur[0], nxt[1])
                self.segs.append((cur, mid))
                cur = mid
            if cur != nxt:
                self.segs.append((cur, nxt))
            cur = nxt
        return cur

    def PW(self, net, at, d=0, rot=None):
        """A supply symbol at a point, after a stub of d steps (down for GND, up for the others)."""
        at = self.P(at)
        down = net.startswith("GND")
        end = (at[0], at[1] + (d if down else -d))
        if d:
            self.segs.append((at, end))
        self.npwr += 1
        key = self.power_sym(net)
        r = 0 if rot is None else rot
        ref = f"#PWR{self.page}{self.npwr:03d}"
        self.parts[ref] = Part(self, key, ref, net, end[0], end[1], r, None, self.libsyms[key], (None, None), "")
        return end

    def flag(self, at, rot=0, show=True):
        """A PWR_FLAG on a net that no output pin drives (a net fed through a switch, a link or a connector)."""
        at = self.P(at)
        key = self.sym("power", "PWR_FLAG")
        self.npwr += 1
        ref = f"#FLG{self.page}{self.npwr:03d}"
        self.parts[ref] = Part(self, key, ref, "PWR_FLAG", at[0], at[1], rot, None, self.libsyms[key],
                               (None, None if show else "hide"), "")

    def L(self, name, at, rot=0, kind="local", shape="input"):
        self.labels.append((name, self.P(at), rot, kind, shape))

    def NC(self, *where):
        for w in where:
            self.noconn.append(self.P(w))

    def text(self, s, x, y, size=1.27, bold=False):
        font = ["font", ["size", size, size]] + ([["bold", "yes"]] if bold else [])
        x, y = x + self.o[0], y + self.o[1]
        self.items.append(["text", Q(s), ["exclude_from_sim", "no"], ["at", x * G, y * G, 0],
                           ["effects", font, ["justify", "left", "bottom"]], ["uuid", self.uid()]])

    def box(self, x0, y0, x1, y1, title=None):
        o, self.o = self.o, (0, 0)
        x0, y0, x1, y1 = x0 + o[0], y0 + o[1], x1 + o[0], y1 + o[1]
        self.items.append(["rectangle", ["start", x0 * G, y0 * G], ["end", x1 * G, y1 * G],
                           ["stroke", ["width", 0], ["type", "dash"]], ["fill", ["type", "none"]],
                           ["uuid", self.uid()]])
        if title:
            self.text(title, x0 + 0.5, y0 + 1.3, size=2.0, bold=True)
        self.o = o

    # ---- output
    def junctions(self):
        ends = {}
        for a, b in self.segs:
            for p in (a, b):
                ends[p] = ends.get(p, 0) + 1
        pins = set()
        for part in self.parts.values():
            for n in part.pins:
                pins.add(part.pin(n))
        out = set()
        pts = set(ends) | pins
        for p in pts:
            inside = sum(1 for a, b in self.segs if p != a and p != b and on(p, a, b))
            n = ends.get(p, 0) + (1 if p in pins else 0)
            if (inside and n) or n >= 3:
                out.add(p)
        return sorted(out)

    def write(self, path):
        t = ["kicad_sch", ["version", 20231120], ["generator", Q("eeschema")], ["generator_version", Q("8.0")],
             ["uuid", Q(self.uuid)], ["paper", Q(self.paper)],
             ["title_block", ["title", Q(self.title)], ["date", Q("2026-12-05")], ["rev", Q(self.rev)], ["company", Q("p'lisp calc")],
              ["comment", 1, Q("status: draft")]],
             ["lib_symbols"] + list(self.libsyms.values())]
        for p in self.junctions():
            t.append(["junction", ["at", p[0] * G, p[1] * G], ["diameter", 0], ["color", 0, 0, 0, 0],
                      ["uuid", self.uid()]])
        for p in self.noconn:
            t.append(["no_connect", ["at", p[0] * G, p[1] * G], ["uuid", self.uid()]])
        for a, b in self.segs:
            t.append(["wire", ["pts", ["xy", a[0] * G, a[1] * G], ["xy", b[0] * G, b[1] * G]],
                      ["stroke", ["width", 0], ["type", "default"]], ["uuid", self.uid()]])
        t += self.items
        for name, at, rot, kind, shape in self.labels:
            just = ["justify", "right" if rot in (180, 270) else "left"] + (["bottom"] if kind == "local" else [])
            eff = ["effects", ["font", ["size", 1.27, 1.27]], just]
            if kind == "local":
                t.append(["label", Q(name), ["at", at[0] * G, at[1] * G, rot], eff, ["uuid", self.uid()]])
            else:
                t.append(["global_label", Q(name), ["shape", shape], ["at", at[0] * G, at[1] * G, rot], eff,
                          ["uuid", self.uid()]])
        for p in self.parts.values():
            t.append(self.instance(p))
        t.append(["sheet_instances", ["path", Q("/"), ["page", Q(self.page)]]])
        Path(path).write_text(emit(t) + "\n", encoding="utf-8", newline="\n")

    def instance(self, p):
        power = p.ref.startswith("#")
        turned = p.rot in (90, 270)
        n = len(p.pins)
        ref_at, val_at = p.fields
        just = None
        w = lambda s: 0.21 * len(s)
        if power:
            down = p.value.startswith("GND")
            ref_at, val_at = (0, 0), (0, 1.5 if down else -1.5)
            if p.rot == 90:          # a ground symbol that points to the right
                val_at = (2.5, 0)
            if p.value == "PWR_FLAG":
                val_at = {0: (0, -2.0), 180: (0, 2.0), 270: (4.9, 0), 90: (-4.9, 0)}[p.rot]
            if p.fields[1] == "hide":
                val_at = "hide"
        elif n == 2:
            a, b = [p.pin(k) for k in list(p.pins)[:2]]
            flat = a[1] == b[1]          # lies along the sheet's x
            body = {"D": 0.55, "S": 0.55, "C": 0.8}.get(p.lib_id.split(":")[1][0], 0.45)
            if flat:
                ref_at = ref_at or (0, -body - 0.6)
                val_at = val_at or (0, body + 0.6)
            elif p.rot == 0 and not p.mirror:
                just = "left"
                ref_at = ref_at or (body + 0.35, -0.5)
                val_at = val_at or (body + 0.35, 0.5)
            else:
                ref_at = ref_at or (body + 0.45 + w(p.ref), -0.5)
                val_at = val_at or (body + 0.45 + w(p.value), 0.5)
        else:
            ref_at = ref_at or (0, -3)
            val_at = val_at or (0, 3)
        ang = 90 if turned else 0

        def prop(name, val, off, hide=False):
            if off == "hide":
                off, hide = (0, 0), True
            eff = ["effects", ["font", ["size", 1.27, 1.27]]]
            if just and not hide:
                eff.append(["justify", just])
            if hide:
                eff.append(["hide", "yes"])
            return ["property", Q(name), Q(val), ["at", p.x + off[0] * G, p.y + off[1] * G, 0 if hide else ang], eff]

        s = ["symbol", ["lib_id", Q(p.lib_id)], ["at", p.x, p.y, p.rot]]
        if p.mirror:
            s.append(["mirror", p.mirror])
        s += [["unit", 1], ["exclude_from_sim", "no"], ["in_bom", "no" if power else "yes"], ["on_board", "yes"],
              ["dnp", "yes" if "NOT FITTED" in p.value.upper() else "no"], ["uuid", self.uid()],
              prop("Reference", p.ref, ref_at, hide=power), prop("Value", p.value, val_at),
              prop("Footprint", p.footprint, (0, 0), hide=True), prop("Datasheet", "", (0, 0), hide=True)]
        for num in p.pins:
            s.append(["pin", Q(num), ["uuid", self.uid()]])
        s.append(["instances", ["project", Q("calc-board"),
                                ["path", Q("/" + self.uuid), ["reference", Q(p.ref)], ["unit", 1]],
                                ["path", Q(f"/{ROOT}/{sheet_uuid(self.name)}"), ["reference", Q(p.ref)], ["unit", 1]]]])
        return s


ROOT = str(uuid.uuid5(NS, "calc-board"))


def sheet_uuid(name):
    """The uuid of a sheet's box on the first page."""
    return str(uuid.uuid5(NS, "calc-board/" + name))


def on(p, a, b):
    if a[0] == b[0] == p[0]:
        return min(a[1], b[1]) < p[1] < max(a[1], b[1])
    if a[1] == b[1] == p[1]:
        return min(a[0], b[0]) < p[0] < max(a[0], b[0])
    return False


def export_nets(sch, out):
    subprocess.run([str(CLI), "sch", "export", "netlist", "--format", "kicadsexpr", "-o", str(out), str(sch)],
                   check=True, capture_output=True)
    tree = parse(Path(out).read_text(encoding="utf-8"))
    nets = {}
    for sec in tree:
        if isinstance(sec, list) and sec[0] == "nets":
            for net in sec[1:]:
                d = [i for i in net if isinstance(i, list)]
                name = next(str(i[1]) for i in d if i[0] == "name")
                nodes = set()
                for i in d:
                    if i[0] == "node":
                        f = {j[0]: str(j[1]) for j in i if isinstance(j, list)}
                        nodes.add(f"{f['ref']}.{f['pin']}")
                nets[name] = nodes
    return nets


def golden(path):
    """net -> {ref.pin}, from the netlist that calc_board.py writes."""
    tree = parse(Path(path).read_text(encoding="utf-8"))
    nets = {}
    for sec in tree:
        if isinstance(sec, list) and sec[0] == "nets":
            for net in sec[1:]:
                d = [i for i in net if isinstance(i, list)]
                name = next(str(i[1]) for i in d if i[0] == "name")
                nets[name] = {"%s.%s" % tuple(str(j[1]) for j in i if isinstance(j, list) and j[0] in ("ref", "pin"))
                              for i in d if i[0] == "node"}
    return nets


def values(path):
    """ref -> value, from the same netlist."""
    tree = parse(Path(path).read_text(encoding="utf-8"))
    out = {}
    for sec in tree:
        if isinstance(sec, list) and sec[0] == "components":
            for comp in sec[1:]:
                f = {i[0]: str(i[1]) for i in comp if isinstance(i, list) and len(i) > 1 and not isinstance(i[1], list)}
                out[f["ref"]] = f.get("value", "")
    return out


def check(sheet, sch, gold, skip=()):
    """Every pin on the sheet is on the golden net, with the golden net's fellows on this sheet and no others. A net
    that has pins on other sheets must carry the golden name."""
    mine = export_nets(sch, Path(sch).with_suffix(".net"))
    refs = {r for r in sheet.parts if not r.startswith("#")}
    of = {}
    for net, nodes in gold.items():
        for n in nodes:
            of[n] = net
    bad = []
    seen = set()
    for name, nodes in mine.items():
        if name.startswith("unconnected-") and len(nodes) == 1 and not (nodes & set(of)):
            seen |= nodes
            continue
        gnets = {of.get(n, "?") for n in nodes}
        if len(gnets) != 1:
            bad.append(f"sheet net {name} joins golden nets {sorted(gnets)}: {sorted(nodes)}")
            continue
        g = gnets.pop()
        want = {n for n in gold.get(g, ()) if n.split(".")[0] in refs}
        if nodes != want:
            bad.append(f"{g}: missing {sorted(want - nodes)} extra {sorted(nodes - want)} (sheet net {name})")
        if gold.get(g, set()) - want and name.lstrip("/") != g:
            bad.append(f"{g} leaves the sheet but is named {name} here")
        seen |= nodes
    for r in sorted(refs):
        for n in sheet.parts[r].pins:
            node = f"{r}.{n}"
            if node not in seen and node in of and node not in skip:
                bad.append(f"{node} ({of[node]}) is on no net")
    return bad


def render(sch, outdir):
    subprocess.run([str(CLI), "sch", "export", "pdf", "-o", str(Path(outdir) / (Path(sch).stem + ".pdf")), str(sch)],
                   check=True, capture_output=True)


if __name__ == "__main__":
    import sys
    from kisch import libsym, sympins  # so that the cache names this module, not __main__
    for arg in sys.argv[1:]:
        l, n = arg.split(":")
        s = libsym(l, n)
        print(arg, {k: (v[0] / G, -v[1] / G, v[3]) for k, v in sympins(s).items()})
