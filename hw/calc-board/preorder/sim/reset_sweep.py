"""Question: does C held down reset the chip in the 6 to 14 s target across part tolerance, the gate's threshold and the cell voltage?
Method: the S3 netlist of gen.py (cell, C held from 0.1 s, firmware never holds), C29 and the Schmitt threshold swept.
Threshold: SN74LVC1G14 VT+ is 1.5 to 1.87 V at VCC 3 V and 2.16 to 2.74 V at 4.5 V (TI SCES, 5.5): 0.50-0.62 of VCC at 3 V, 0.48-0.61 at 4.5 V.
C29 22 uF 0805 X5R: the capacitor loses much of its value at a few volts of bias, so 11 to 26 uF is swept (assumption, not read from the part's curve)."""
import subprocess, os, tempfile, itertools, json, re
from concurrent.futures import ProcessPoolExecutor
import gen, sys
IS = sys.argv[1] if len(sys.argv) > 1 else 'is=2u n=1.05'
def one(args):
    c, vt, vb, r = args
    net = gen.BASE.format(CELL=f'0 0 1m {vb} 100 {vb}', V5='0 0 100 0', KEY='0 0 0.1 0 0.101 1 40 1 40.001 0 100 0', HOLD='0', TEND=40, RCELL=0.1)
    net = net.replace('is=2u n=1.05', IS)
    net = net.replace('C29 rst_rc 0 22u', f'C29 rst_rc 0 {c}u').replace('0.55*V(vbat)', f'{vt}*V(vbat)').replace('R24 c_tap rst_rc 1Meg', f'R24 c_tap rst_rc {r}')
    net = net.replace('.tran 1m', '.tran 5m')
    d = tempfile.mkdtemp(); open(f'{d}/a.cir', 'w').write(net)
    subprocess.run(['ngspice', '-b', 'a.cir'], cwd=d, capture_output=True)
    rows = [list(map(float, l.split())) for l in open(f'{d}/out.txt') if l.strip() and not l.startswith(' t')]
    for x in rows:
        if x[0] > 0.2 and x[3] < 0.5 and x[0] > 1: return (c, vt, vb, r, x[0] - 0.1)
    return (c, vt, vb, r, None)
if __name__ == '__main__':
    grid = list(itertools.product([11, 16, 22, 26], [0.48, 0.55, 0.62], [3.0, 3.7, 4.2], ['1Meg']))
    with ProcessPoolExecutor(8) as ex: res = list(ex.map(one, grid))
    json.dump(res, open(sys.argv[2] if len(sys.argv) > 2 else 'reset_sweep.json', 'w'))
    ts = [r[4] for r in res if r[4]]
    print('runs', len(res), 'no reset in 40 s:', sum(1 for r in res if r[4] is None), 'min/max s', min(ts), max(ts))
    for r in res: print(r)
