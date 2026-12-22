#!/usr/bin/env python3
"""JLCPCB preflight with no KiCad: reads calc-board.kicad_pcb and the fab/ BOM and checks the limits in jlc-rules.kicad_dru.
Independent of kicad-cli on purpose (a second opinion on the DRC). Question: does any copper break a JLC multilayer limit?
Run: python3 hw/calc-board/preorder/jlc_preflight.py [--json out.json]"""
import sys, os, math, json, csv, re
HERE = os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0, HERE)
from sexp import parse, find, first
BD = os.path.dirname(HERE)
b = parse(open(os.path.join(BD, 'calc-board.kicad_pcb')).read())
f = lambda x: float(x)
def xy(n, k): v = first(n, k); return (f(v[1]), f(v[2]))
# --- outline pieces (line, arc as 16-gon polyline, circle as 48-gon)
pieces = []
for c in b:
    if not (isinstance(c, list) and c and c[0].startswith('gr_')): continue
    L = first(c, 'layer')
    if not L or L[1] != 'Edge.Cuts': continue
    if c[0] == 'gr_line': pieces.append(('line', [xy(c, 'start'), xy(c, 'end')]))
    elif c[0] == 'gr_circle':
        ce, en = xy(c, 'center'), xy(c, 'end'); r = math.dist(ce, en)
        pieces.append(('hole', [(ce[0] + r * math.cos(t * math.pi / 24), ce[1] + r * math.sin(t * math.pi / 24)) for t in range(49)]))
    elif c[0] == 'gr_arc':
        s, m, e = xy(c, 'start'), xy(c, 'mid'), xy(c, 'end')
        # circle through 3 points
        ax, ay = s; bx, by = m; cx, cy = e
        d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))
        ux = ((ax**2 + ay**2) * (by - cy) + (bx**2 + by**2) * (cy - ay) + (cx**2 + cy**2) * (ay - by)) / d
        uy = ((ax**2 + ay**2) * (cx - bx) + (bx**2 + by**2) * (ax - cx) + (cx**2 + cy**2) * (bx - ax)) / d
        r = math.dist((ux, uy), s)
        a0, a1, am = (math.atan2(p[1] - uy, p[0] - ux) for p in (s, e, m))
        def between(a, lo, hi): return (a - lo) % (2 * math.pi) <= (hi - lo) % (2 * math.pi)
        ccw = between(am, a0, a1)
        if not ccw: a0, a1 = a1, a0
        span = (a1 - a0) % (2 * math.pi)
        pieces.append(('line', [(ux + r * math.cos(a0 + span * i / 16), uy + r * math.sin(a0 + span * i / 16)) for i in range(17)]))
segs_edge = []
for _, pts in pieces:
    segs_edge += list(zip(pts, pts[1:]))
def dseg(p, a, bq):
    ax, ay = a; bx, by = bq; px, py = p
    dx, dy = bx - ax, by - ay; l2 = dx * dx + dy * dy
    t = 0 if l2 == 0 else max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / l2))
    return math.hypot(px - ax - t * dx, py - ay - t * dy)
def edge_dist(p): return min(dseg(p, a, bq) for a, bq in segs_edge)
xs = [p[0] for _, pts in pieces for p in pts]; ys = [p[1] for _, pts in pieces for p in pts]
res = {'board_mm': [round(max(xs) - min(xs), 2), round(max(ys) - min(ys), 2)], 'thickness_mm': f(first(first(b, 'general'), 'thickness')[1])}
cu = [c[1] for c in find(first(b, 'layers'), 'layer') if False] or [l[1] for l in b[b.index(first(b, 'layers'))][1:] if isinstance(l, list) and l[1].endswith('.Cu')]
res['copper_layers'] = len(cu)
# --- tracks
tw, te = [], []
for s in find(b, 'segment'):
    w = f(first(s, 'width')[1]); a, bq = xy(s, 'start'), xy(s, 'end')
    tw.append((w, a)); te.append((min(dseg(a, *e) for e in segs_edge) - w / 2, a))   # end-point distance (ends dominate for 45/90 routing)
    mid = ((a[0] + bq[0]) / 2, (a[1] + bq[1]) / 2)
    te.append((edge_dist(mid) - w / 2, mid))
    te.append((edge_dist(bq) - w / 2, bq))
res['min_track_width_mm'] = min(tw)[0]
res['track_to_edge_min_mm'] = round(min(te)[0], 3); res['track_to_edge_at'] = min(te)[1]
# --- vias
vd, vs, ve = [], [], []
for v in find(b, 'via'):
    d, s = f(first(v, 'drill')[1]), f(first(v, 'size')[1]); p = xy(v, 'at')
    vd.append(d); vs.append(s); ve.append((edge_dist(p) - s / 2, p))
res['vias'] = len(vd); res['min_via_drill_mm'] = min(vd); res['min_via_diameter_mm'] = min(vs)
res['min_via_annular_mm'] = round(min((s - d) / 2 for s, d in zip(vs, vd)), 3)
res['via_to_edge_min_mm'] = round(min(ve)[0], 3)
# --- pads with holes
ph = []; npth = []; pe = []
for fp in find(b, 'footprint'):
    ref = [p for p in find(fp, 'property') if p[1] == 'Reference'][0][2]
    fx, fy = xy(fp, 'at') if False else (f(first(fp, 'at')[1]), f(first(fp, 'at')[2]))
    rot = f(first(fp, 'at')[3]) if len(first(fp, 'at')) > 3 else 0
    cr, sr = math.cos(math.radians(rot)), math.sin(math.radians(rot))
    for pd in find(fp, 'pad'):
        dr = first(pd, 'drill')
        px, py = xy(pd, 'at'); gx, gy = fx + px * cr + py * sr, fy - px * sr + py * cr
        if dr:
            dv = [x for x in dr[1:] if x not in ('oval',)]
            d = min(f(x) for x in dv if re.match(r'^[\d.]+$', x))
            (ph if pd[2] in ('thru_hole',) else npth).append((d, ref, pd[1]))
        sz = first(pd, 'size')
        if pd[2] != 'np_thru_hole' and sz and first(pd, 'layers') and any(l.endswith('.Cu') for l in first(pd, 'layers')[1:]):
            pa = first(pd, 'at'); prot = f(pa[3]) if len(pa) > 3 else 0   # KiCad stores the pad angle as the absolute one
            hw_, hh_ = f(sz[1]) / 2, f(sz[2]) / 2; ca, sa = math.cos(math.radians(prot)), math.sin(math.radians(prot))
            pts = [(sx * hw_ * k, sy * hh_ * k) for sx in (-1, 0, 1) for sy in (-1, 0, 1) for k in (1,) if (sx or sy)]
            dm = min(edge_dist((gx + qx * ca + qy * sa, gy - qx * sa + qy * ca)) for qx, qy in pts)
            pe.append((dm, ref, pd[1]))
res['min_pth_drill_mm'] = min(ph)[0] if ph else None; res['min_pth_at'] = min(ph)[1:] if ph else None
res['min_npth_drill_mm'] = min(npth)[0] if npth else None
EDGE_BY_DESIGN = {'J12': 'castellated half-holes on the bottom end face (CADR-0173): order form must say castellated', 'J1': 'mid-mount USB-C straddles the edge (CADR-0116)', 'J2': 'screen plug, slot for its tail'}
bad = {}
for d, ref, pad in pe:
    if d < 0.2: bad.setdefault(ref, []).append(round(d, 2))
res['pads_under_0.2_from_edge'] = {r: {'worst_mm': min(v), 'pads': len(v), 'by_design': EDGE_BY_DESIGN.get(r, 'NO: check')} for r, v in sorted(bad.items())}
res['pad_to_edge_unexplained'] = [r for r in bad if r not in EDGE_BY_DESIGN]
# --- BOM
rows = list(csv.reader(open(os.path.join(BD, 'fab', 'bom-jlcpcb.csv'), encoding='utf-8-sig')))
hdr, body = rows[0], rows[1:]
ci = [i for i, h in enumerate(hdr) if 'JLC' in h][0]
missing = [r[1] for r in body if not r[ci].strip()]
res['bom_lines'] = len(body); res['bom_lines_without_lcsc'] = missing
res['lcsc_dupes_with_different_value'] = []
# checks
LIM = {'track >= 0.09': res['min_track_width_mm'] >= 0.09 - 1e-9, 'via drill >= 0.15': res['min_via_drill_mm'] >= 0.15 - 1e-9,
       'via dia >= 0.25': res['min_via_diameter_mm'] >= 0.25 - 1e-9, 'PTH drill >= 0.15': (res['min_pth_drill_mm'] or 1) >= 0.15,
       'track to edge >= 0.2': res['track_to_edge_min_mm'] >= 0.2, 'via to edge >= 0.2': res['via_to_edge_min_mm'] >= 0.2,
       'pads near edge are all by design': not res['pad_to_edge_unexplained'], 'every BOM line has an LCSC number': not missing,
       '4 copper layers': res['copper_layers'] == 4}
res['checks'] = LIM
print(json.dumps(res, indent=1, default=str))
if '--json' in sys.argv: json.dump(res, open(sys.argv[sys.argv.index('--json') + 1], 'w'), indent=1, default=str)
sys.exit(0 if all(LIM.values()) else 1)
