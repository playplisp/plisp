#!/usr/bin/env python3
"""Builds the rev 3 pre-order packet page from the sim data in sim/ and the check outputs. python3 build_packet.py OUT.html"""
import json, os, sys
H = os.path.dirname(os.path.abspath(__file__))
def load(n): return [list(map(float, l.split())) for l in open(f'{H}/sim/{n}.txt') if l.strip() and not l.startswith(' t')]
def down(rows, t0, t1, n=240, cols=(1, 2, 3, 5, 6, 10)):
    out = []
    for i in range(n + 1):
        t = t0 + (t1 - t0) * i / n
        r = min(rows, key=lambda x: abs(x[0] - t)) if False else None
    import bisect
    ts = [r[0] for r in rows]
    for i in range(n + 1):
        t = t0 + (t1 - t0) * i / n; k = min(bisect.bisect_left(ts, t), len(rows) - 1); r = rows[k]
        out.append([round(t, 3)] + [round(r[c], 3) for c in cols])
    return out
SC = {
 's1': ('S1  Tap C once, firmware holds the latch for 2.5 s', 's1', 4, 'Cell 3.7 V. On at the tap, stays on while the chip holds, off 0.3 s after the hold drops.'),
 's2': ('S2  Tap C, firmware never holds', 's2', 2, 'Bad firmware cannot keep itself on: 3.3 V is gone 0.29 s after C is released.'),
 's3': ('S3  Hold C for 14 s, firmware never holds', 's3', 16, 'Old-model waveform (diodes leak too much): the reset shows at 9.8 s. The corrected model resets at about 16.7 s at a full 22 uF. Watch RST_RC climb.'),
 's4': ('S4  5 V for 2.5 s, no key', 's4', 5, 'Starts from 5 V alone, and goes off 0.5 s after the 5 V leaves.'),
 's6': ('S6  Cell in backwards, then 5 V', 's6', 2, 'Runs from 5 V. Q4 stays off, so the cell sees almost nothing (about 8 uA).'),
 's5': ('S5  Cell in backwards, no 5 V, tap C', 's5', 2, 'Nothing turns on. 4 uA from the cell.'),
}
wf = {k: {'title': v[0], 'note': v[3], 'd': down(load(v[1]), 0, v[2])} for k, v in SC.items()}
sweep = json.load(open(f'{H}/sim/reset_sweep_fixed.json'))
pf = json.load(open(f'{H}/jlc_preflight.json'))
rc = json.load(open(f'{H}/rescue_check.json'))
tc = json.load(open(f'{H}/sim/toy_check.json'))
data = dict(wf=wf, sweep=sweep, tc=tc)
tpl = open(f'{H}/packet_template.html').read()
html = tpl.replace('/*DATA*/', 'const D=' + json.dumps(data, separators=(',', ':')) + ';')
html = html.replace('{{PF_TRACK}}', str(pf['min_track_width_mm'])).replace('{{PF_VIAS}}', str(pf['vias'])).replace('{{RC_N}}', str(len(rc['rows']))).replace('{{TC_MAX}}', str(max(r[5] for r in tc)))
open(sys.argv[1], 'w').write(html); print(len(html), 'bytes')
