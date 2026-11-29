# Writes calc-device/tests/rig16/*.edn: station screens as draw lists, Han glyphs as Unifont sprites.
# Run: python3 calc-device/tests/rig16/gen.py calc-device/tests/rig16 (needs Pillow and Unifont at the path below).
# Temporary: the renderer gets a CJK face next (WS-PL-27), and these screens then draw text.
import sys
from PIL import Image, ImageDraw, ImageFont
F = ImageFont.truetype('/usr/share/fonts/opentype/unifont/unifont.otf', 16)
def glyph(ch):
    w = 16 if ord(ch) > 0x2000 else 8
    im = Image.new('1', (w, 16), 0); ImageDraw.Draw(im).text((0, 0), ch, font=F, fill=1)
    bits = []
    for y in range(16):
        for bx in range(0, w, 8):
            b = 0
            for i in range(8):
                if im.getpixel((bx + i, y)): b |= 0x80 >> i
            bits.append(b)
    return w, bits
def han(x, y, s, ink, scale=1, center=False):
    gl = [glyph(c) for c in s]
    width = sum(w for w, _ in gl) * scale
    if center: x = x - width // 2
    out = []
    for (w, bits) in gl:
        out.append(f'[:sprite {{:sprite/w {w} :sprite/h 16 :sprite/bits [{" ".join(map(str,bits))}]}} {x} {y} {{:ink :{ink} :scale {scale}}}]')
        x += w * scale
    return out
def text(x, y, s, ink, align='left', font='normal'):
    return [f'[:text {x} {y} "{s}" {{:ink :{ink} :align :{align} :font :{font}}}]']
W, H = 240, 160
ROLE = {'idle': ('black', 'snow'), 'run': ('yellow', 'black'), 'wait': ('yellow', 'black'),
        'ok': ('green', 'black'), 'ng': ('red', 'snow'), 'fault': ('orange', 'black')}
def screen(role, step, zh, en, zh2='', en2='', mark=None, code=None, bar=None):
    bg, fg = ROLE[role]
    c = ['[:clear]', f'[:fill 0 0 {W} {H} {{:ink :{bg}}}]',
         # header: station and step on slate, language key top right
         f'[:fill 0 0 {W} 20 {{:ink :slate}}]']
    c += text(4, 5, step, 'snow')
    c += [f'[:rect 186 2 52 16 {{:ink :snow}}]'] + han(189, 2, '中文', 'snow') + text(222, 5, 'EN', 'silver')
    y = 24 if mark else 30
    if mark:
        c += han(W // 2, y, mark, fg, scale=2, center=True); y += 34
    if code:
        c += text(W // 2, y, code, fg, align='center'); y += 14
    c += han(W // 2, y, zh, fg, scale=2, center=True); y += 34
    c += text(W // 2, y, en, fg, align='center'); y += 14
    if zh2:
        c += han(W // 2, y, zh2, fg, center=True); y += 18
        c += text(W // 2, y, en2, fg, align='center', font='small')
    if bar is not None:
        c += [f'[:rect 20 140 200 10 {{:ink :{fg}}}]', f'[:fill 22 142 {int(196*bar)} 6 {{:ink :{fg}}}]']
    return '[' + '\n '.join(c) + ']\n'
S = {
 'idle': screen('idle', 'S2  READY', '放入电路板', 'Place the board, keys up', '按键朝上，插入USB', 'Keys up, then plug in USB-C'),
 'run': screen('run', 'S2  STEP 3/12', '测试按键', 'Testing the keys', '请勿触碰', 'Hands off', bar=0.25),
 'ok': screen('ok', 'S2  OK', '合格', 'OK  PASS', '放入绿色托盘', 'Green tray', mark='✓'),
 'ng': screen('ng', 'S2  NG', '不良品', 'NG  FAIL', '3V3短路，放入红色托盘', 'Short on 3V3: red tray', mark='✗', code='P2-03'),
 'fault': screen('fault', 'S2  STATION', '呼叫组长', 'Call the line lead', '工位故障，不是产品问题', 'Station fault, not the unit', code='X2-01'),
}
for k, v in S.items():
    open(f'{sys.argv[1]}/{k}.edn', 'w').write(f';; Station screen "{k}" at 240x160 (WS-PL-27 preview), written by a script; Han glyphs are Unifont 16x16 sprites.\n' + v)
