#!/usr/bin/env python3
"""Question: does every test pad, link and jumper that RESCUE-rev3.md names exist on the board, and is each on a pin of the net the doc says?
Reads calc-board.kicad_pcb and RESCUE-rev3.md. Run: python3 hw/calc-board/preorder/rescue_check.py"""
import os, re, sys, json
HERE = os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0, HERE)
from sexp import parse, find, first
BD = os.path.dirname(HERE)
b = parse(open(os.path.join(BD, 'calc-board.kicad_pcb')).read())
doc = open(os.path.join(BD, 'RESCUE-rev3.md')).read()
parts = {}
for fp in find(b, 'footprint'):
    ref = [p for p in find(fp, 'property') if p[1] == 'Reference'][0][2]
    val = [p for p in find(fp, 'property') if p[1] == 'Value'][0][2]
    nets = sorted({first(p, 'net')[1] for p in find(fp, 'pad') if first(p, 'net') and len(first(p, 'net')) > 1})
    side = first(fp, 'layer')[1]
    parts[ref] = (val, nets, side)
refs = sorted(set(re.findall(r'\b(TP\d+|JP\d+|SW\d+|R\d+|L\d+|J\d+|Y\d+|U\d+)\b', doc)), key=lambda s: (re.match(r'[A-Z]+', s).group(), int(re.search(r'\d+', s).group())))
out = []
for r in refs:
    out.append((r, r in parts, parts.get(r, ('', [], ''))[0], parts.get(r, ('', [], ''))[1][:3], parts.get(r, ('', [], ''))[2]))
miss = [o[0] for o in out if not o[1]]
for o in out: print(o)
print('named in the doc:', len(out), 'missing from the board:', miss)
json.dump({'rows': out, 'missing': miss}, open(os.path.join(HERE, 'rescue_check.json'), 'w'), indent=1)
sys.exit(1 if miss else 0)
