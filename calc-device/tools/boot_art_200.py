"""The boot pictures at 200x120 (the Sharp's logical screen, CADR-0197), made from the 128x64 ones in
calc-device/src/boot_art.rs (ASK-0153 B: "Redraw all 8 at 200x120"). Each picture is split into solid ink, solid paper
and dithered regions; the solid ones are scaled 1.5x smoothly and kept crisp, the dithered ones are dithered again
(4x4 Bayer) from their scaled grey. The result is centred. Writes calc-device/src/boot_art_200.rs; --check fails if it
is stale. Needs numpy and scipy (`pip install numpy scipy pillow`); --png DIR also writes 3x previews.
"""
import re, sys, pathlib, numpy as np
from scipy import ndimage as nd
ROOT = pathlib.Path(__file__).resolve().parents[2]
src = (ROOT / 'calc-device' / 'src' / 'boot_art.rs').read_text(encoding='utf8')
OUT = ROOT / 'calc-device' / 'src' / 'boot_art_200.rs'
NAMES = ['GUM_SOLID','GUM_GLOSS','GUM_BALLOON','GUM_SPHERE','GUM_CHROME','FAT_BLACK']
def load(name):
    body = re.search(r'static %s: Bits = \[(.*?)\];' % name, src, re.S).group(1)
    b = [int(x,16) for x in re.findall(r'0x[0-9a-fA-F]{2}', body)]
    return np.unpackbits(np.array(b,dtype=np.uint8)).reshape(64,128).astype(bool)
BAYER = np.array([[0,8,2,10],[12,4,14,6],[3,11,1,9],[15,7,13,5]])/16+1/32
W,H,S = 200,120,1.5
def up(a, sig, order=3):
    z = np.clip(nd.zoom(nd.gaussian_filter(a.astype(float), sig), S, order=order),0,1)
    out = np.zeros((H,W)); h,w = z.shape; y0,x0=(H-h)//2,(W-w)//2
    out[y0:y0+h,x0:x0+w] = z; return out
bay = np.tile(BAYER,(H//4+1,W//4+1))[:H,:W]

def picture(n):
    a = load(n)
    # texture: pixels whose four neighbours all differ from them (checkers and dither)
    alt = (a != np.roll(a,1,1)) & (a != np.roll(a,1,0)) & (a != np.roll(a,-1,1)) & (a != np.roll(a,-1,0))
    texreg = nd.binary_closing(nd.binary_dilation(alt, iterations=1), iterations=2)
    tone = up(a, 0.9)
    ink = up(a & ~texreg, 0.7) > 0.5
    paper = up(~a & ~texreg, 0.7) > 0.5
    treg = up(texreg, 0.7) > 0.5
    return np.where(ink, True, np.where(paper, False, np.where(treg, tone > bay, tone > 0.5)))

def fnv():
    h = 0xcbf29ce484222325
    for n in NAMES:
        for b in np.packbits(load(n).astype(np.uint8), axis=1).flatten():
            h = ((h ^ int(b)) * 0x100000001b3) & 0xffffffffffffffff
    return h

def rust():
    out = ['// made by calc-device/tools/boot_art_200.py from calc-device/src/boot_art.rs; do not edit.',
           '//! The boot pictures at 200x120 (CADR-0208, ASK-0153).', '',
           'use crate::boot_art::Bits200;', '',
           '/// FNV-1a 64 of the 128x64 sources, in NAMES order; a test fails when they change and this file does not.',
           'pub const SOURCE_FNV: u64 = 0x%016x;' % fnv(), '']
    for n in NAMES:
        bits = np.packbits(picture(n).astype(np.uint8), axis=1)
        out.append('#[rustfmt::skip]')
        out.append('pub static %s_200: Bits200 = [' % n)
        for row in bits:
            out.append('    ' + ' '.join('0x%02x,' % b for b in row))
        out.append('];')
        out.append('')
    return '\n'.join(out)

if __name__ == '__main__':
    text = rust()
    if '--check' in sys.argv:
        if OUT.read_text(encoding='utf8') != text:
            sys.exit('calc-device/src/boot_art_200.rs is stale: run calc-device/tools/boot_art_200.py')
    else:
        OUT.write_text(text, encoding='utf8')
    if '--png' in sys.argv:
        from PIL import Image
        d = pathlib.Path(sys.argv[sys.argv.index('--png') + 1])
        for n in NAMES:
            Image.fromarray((picture(n) * 255).astype(np.uint8)).resize((W*3, H*3), Image.NEAREST).save(d / (n + '.png'))
