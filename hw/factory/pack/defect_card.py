"""The defect card, drawn to scale in millimetres (rig-parts.json "Defect cards"; 00-about.md, the magnifier row).

One A4 page of 8 cards (85 x 54 mm, 2 x 4) as SVG with a viewBox in mm, so Chromium prints it 1:1. The front measures
(dots and lines from 0.1 mm), the back is for photos (a 50 mm rule, 10 mm squares, a mid-grey patch). The two pages
line up for long-edge duplex: the grid is symmetric about the page's centre line. Each page has a 100 mm check line,
because a printer set to "fit to page" shrinks the card and every measurement with it.
"""

W, H = 210, 297
CW, CH = 85, 54
XS = (15, 110)
YS = (42, 101, 160, 219)
INK = "#1d1b22"
FONT = "font-family=\"'Noto Sans SC', sans-serif\""


def t(x, y, s, size=2.2, anchor="start", weight=400, fill=INK):
    return (f'<text x="{x:.2f}" y="{y:.2f}" font-size="{size}" text-anchor="{anchor}" font-weight="{weight}" '
            f'fill="{fill}" {FONT}>{s}</text>')


def front(x, y):
    o = [t(x + 4, y + 6, "缺陷卡 · 测量面", 3, weight=700), t(x + CW - 4, y + 6, "Defect card · measure", 2.4, "end"),
         t(x + 4, y + 12.5, "点 Dots (mm)", 2)]
    dots = (0.1, 0.2, 0.3, 0.5, 0.8, 1.0, 1.5, 2.0)
    for i, d in enumerate(dots):
        cx = x + 8 + i * 9.6
        o.append(f'<circle cx="{cx:.2f}" cy="{y + 17:.2f}" r="{d / 2}" fill="{INK}"/>')
        o.append(t(cx, y + 22.5, f"{d:g}", 1.9, "middle"))
    o.append(t(x + 4, y + 28, "线宽 Line width (mm)", 2))
    for i, w in enumerate((0.1, 0.2, 0.3, 0.5)):
        lx = x + 6 + i * 19.5
        o.append(f'<rect x="{lx:.2f}" y="{y + 31 - w / 2:.3f}" width="12" height="{w}" fill="{INK}"/>')
        o.append(t(lx + 14, y + 31.8, f"{w:g}", 1.9))
    o.append(t(x + 4, y + 39, "线长 Line length (mm)", 2))
    lx = x + 6
    for ln in (0.5, 1, 2, 3, 5, 10):
        o.append(f'<rect x="{lx:.2f}" y="{y + 42.9:.2f}" width="{ln}" height="0.2" fill="{INK}"/>')
        o.append(t(lx + ln / 2, y + 47.5, f"{ln:g}", 1.9, "middle"))
        lx += ln + 6.5
    o.append(t(x + CW / 2, y + CH - 2.2, "30 cm 看得见才算缺陷；本卡只用于测量 · Count it at 30 cm; this card only measures", 1.6, "middle", fill="#555"))
    return o


def back(x, y):
    o = [t(x + 4, y + 6, "缺陷卡 · 拍照面", 3, weight=700), t(x + CW - 4, y + 6, "Defect card · photo", 2.4, "end")]
    rx, ry = x + 5, y + 14  # the 50 mm rule, 1 mm ticks, 5 and 10 mm longer
    o.append(f'<rect x="{rx}" y="{ry}" width="50" height="0.25" fill="{INK}"/>')
    for i in range(51):
        h = 3 if i % 10 == 0 else 2 if i % 5 == 0 else 1.2
        o.append(f'<rect x="{rx + i - 0.075:.3f}" y="{ry}" width="0.15" height="{h}" fill="{INK}"/>')
        if i % 10 == 0:
            o.append(t(rx + i, ry + 5.6, str(i), 1.9, "middle"))
    o.append(t(rx + 52, ry + 2.4, "mm", 2))
    gx, gy = x + 5, y + 24  # 10 mm squares, 5 x 2
    for i in range(6):
        o.append(f'<rect x="{gx + i * 10 - 0.1:.2f}" y="{gy}" width="0.2" height="20" fill="{INK}"/>')
    for j in range(3):
        o.append(f'<rect x="{gx}" y="{gy + j * 10 - 0.1:.2f}" width="50" height="0.2" fill="{INK}"/>')
    o.append(t(gx + 25, gy + 23.4, "10 mm 方格 squares", 1.9, "middle"))
    # mid grey, about 18 % reflectance, so the phone's exposure and white balance come out the same in every photo
    o.append(f'<rect x="{x + 61}" y="{y + 12}" width="20" height="32" fill="#777777"/>')
    o.append(t(x + 71, y + 47.5, "灰卡 Grey", 1.9, "middle"))
    o.append(t(x + CW / 2, y + CH - 2.2, "拍照时把本面放在缺陷旁 · Lay this side by the defect for a photo", 1.6, "middle", fill="#555"))
    return o


def page(side: str) -> str:
    o = [t(15, 12, "缺陷卡 Defect card · " + ("正面 front" if side == "front" else "背面 back, long-edge duplex"), 4, weight=700),
         t(15, 19, "按 100 % 实际尺寸打印，不要“适合页面”。用尺量下面这条线：必须是 100 mm，否则重新设置打印机。", 2.8),
         t(15, 23.5, "Print at 100 % (actual size), never “fit to page”. Measure the line below: it must be 100 mm, "
           "or set the printer again.", 2.8),
         t(15, 27.5, "0.1 mm 的点和线需要 600 dpi 以上的激光打印机或印刷厂；印在 250 g 以上卡纸上，裁切后覆膜。 "
           "The 0.1 mm marks need a 600 dpi laser or a print shop; 250 g card, cut, then laminate.", 2.1, fill="#555"),
         f'<rect x="15" y="31" width="100" height="0.3" fill="{INK}"/>',
         f'<rect x="15" y="29.5" width="0.3" height="3.3" fill="{INK}"/><rect x="114.7" y="29.5" width="0.3" height="3.3" fill="{INK}"/>',
         t(118, 32, "← 100 mm →", 2.6)]
    for x in XS:
        for y in YS:
            o.append(f'<rect x="{x}" y="{y}" width="{CW}" height="{CH}" rx="3" fill="none" stroke="#bbb" stroke-width="0.2" '
                     'stroke-dasharray="1 1"/>')
            o += front(x, y) if side == "front" else back(x, y)
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}mm" height="{H}mm" viewBox="0 0 {W} {H}" '
            f'class="defect-page">{"".join(o)}</svg>')
