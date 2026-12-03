"""Build the factory pack's PDFs from the Markdown sources (src/en, src/zh-Hans) and the renders.

    python hw/factory/pack/build.py                  # every book, Chinese with English, and English only -> out/
    python hw/factory/pack/build.py --out DIR [BOOK] # somewhere else, or one book
    python hw/factory/pack/build.py --out DIR --md   # only the Markdown, the zip and the index page, next to built PDFs
    python hw/factory/pack/build.py --preview        # the same, from the Eevee previews (render.py --preview)
    python hw/factory/pack/build.py --check          # the gate: lint the sources (no pandoc, no browser needed)

The Markdown files are the source of truth; the PDFs are made from them and never edited or committed.
Needs: pandoc (3.x), Chromium (Playwright's, or CHROME=...), and `npm ci` in this folder for the font.

The source format (README.md has the full guide): Pandoc Markdown, with fenced divs for the blocks.
  ::: {.text #id}           prose
  ::: {.step #id scene=NAME} a hand step: the render left, the words right
  :::: {.criterion #id class=2 zone=A}   an inspection criterion (IPC-A-610's structure: target, acceptable, defect)
       ::: {.limit} the measurable limit ::: and one each of
       ::: {.target scene=NAME} ::: {.acceptable scene=NAME} ::: {.defect scene=NAME} :::
Every block has an id, and src/zh-Hans has the same blocks, ids and scenes, in the same order, as src/en.
"""

import functools
import html
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
SRC = HERE / "src"
LANGS = ("zh-Hans", "en")  # Chinese first (factory-test.md §13.2)
# zh-en: Chinese with English; zh-only: Chinese only, as <name>.zh.pdf; en: English only;
# zh: a book already bilingual (the labels, the defect card), as <name>.pdf
MODES = {"zh-en": ("zh-Hans", "en"), "zh-only": ("zh-Hans",), "en": ("en",), "zh": ("zh-Hans",)}
FILE_TAG = {"zh-en": "zh-en", "zh-only": "zh", "en": "en"}
LABEL = {"target": ("目标", "Target"), "acceptable": ("可接受", "Acceptable"), "defect": ("缺陷", "Defect"),
         "limit": ("限度", "Limit"), "class": ("等级", "Class"), "zone": ("区域", "Zone")}
MARK = re.compile(r"<!--b (\S+) (\S+) (\S+)-->|<!--/b-->")
LIMIT = re.compile(r"\d+(\.\d+)?\s*(mm|°|s|lux|cm|%|N|gf|×)")


def books() -> dict:
    return tomllib.loads((HERE / "books.toml").read_text())["book"]


def extras() -> dict:
    """books.toml [extra.*]: papers made elsewhere (the packing flats), listed on the kit page and put in the zip."""
    return tomllib.loads((HERE / "books.toml").read_text()).get("extra", {})


def scenes() -> set:
    return set(tomllib.loads((HERE / "scenes.toml").read_text())["scene"])


def title(md: str) -> str:
    m = re.match(r"---\n(?:.*\n)*?title:\s*(.+)\n(?:.*\n)*?---\n", md)
    return m.group(1).strip() if m else ""


# --- the structure, read without pandoc (for --check) ---------------------------------------------------------------
DIV = re.compile(r"^(:{3,})\s*(\{[^}]*\})?\s*$")


def outline(md: str) -> list:
    """The blocks of one file as (depth, kind, id, attrs), from its fence lines; content outside a block is an error."""
    out, stack, stray = [], [], []
    body = re.sub(r"\A---\n.*?\n---\n", "", md, flags=re.S)
    for n, line in enumerate(body.splitlines(), 1):
        m = DIV.match(line)
        if m and m.group(2):
            a = m.group(2)[1:-1]
            kind = (re.findall(r"\.([\w-]+)", a) or ["?"])[0]
            bid = (re.findall(r"#([\w-]+)", a) or ["-"])[0]
            attrs = dict(re.findall(r'(\w+)=("[^"]*"|\S+)', a))
            out.append((len(stack), kind, bid, {k: v.strip('"') for k, v in attrs.items()}, n))
            stack.append(len(m.group(1)))
        elif m and stack:
            stack.pop()
        elif line.strip() and not stack:
            stray.append(n)
    return out, stray, stack


def lint() -> list[str]:
    errs, known = [], scenes()
    en = sorted((SRC / "en").glob("*.md"))
    zh = {p.name for p in (SRC / "zh-Hans").glob("*.md")}
    for p in en:
        if p.name not in zh:
            errs.append(f"src/zh-Hans/{p.name} is missing")
    for p in (SRC / "zh-Hans").glob("*.md"):
        if not (SRC / "en" / p.name).exists():
            errs.append(f"src/zh-Hans/{p.name} has no English twin in src/en")
    used = set()
    for p in en:
        md = p.read_text()
        o_en, stray, open_ = outline(md)
        for n in stray:
            errs.append(f"src/en/{p.name}:{n}: text outside a block (put it in ::: {{.text #id}})")
        if open_:
            errs.append(f"src/en/{p.name}: a ::: fence is not closed")
        if not title(md):
            errs.append(f"src/en/{p.name}: no title: in its front matter")
        ids = [b[2] for b in o_en if b[2] != "-"]
        for d in {i for i in ids if ids.count(i) > 1}:
            errs.append(f"src/en/{p.name}: id #{d} is used twice")
        for i, (depth, kind, bid, attrs, n) in enumerate(o_en):
            where = f"src/en/{p.name}:{n}"
            if kind not in ("text", "step", "criterion", "limit", "target", "acceptable", "defect"):
                errs.append(f"{where}: unknown block .{kind}")
            if depth == 0 and bid == "-":
                errs.append(f"{where}: a .{kind} block needs an id")
            if "scene" in attrs:
                used.add(attrs["scene"])
                if attrs["scene"] not in known:
                    errs.append(f"{where}: scene {attrs['scene']} is not in scenes.toml")
            if kind == "step" and "scene" not in attrs:
                errs.append(f"{where}: step #{bid} has no scene")
            if kind == "criterion":
                kids = []
                for b in o_en[i + 1 :]:
                    if b[0] <= depth:
                        break
                    if b[0] == depth + 1:
                        kids.append(b)
                kinds = [k[1] for k in kids]
                if kinds != ["limit", "target", "acceptable", "defect"]:
                    errs.append(f"{where}: criterion #{bid} must hold .limit, .target, .acceptable, .defect in that "
                                f"order (it has {', '.join(kinds) or 'none'})")
                for k in kids[1:]:
                    if "scene" not in k[3]:
                        errs.append(f"{where}: criterion #{bid}: its .{k[1]} has no scene (each needs a render)")
                if attrs.get("class") not in ("1", "2", "3"):
                    errs.append(f"{where}: criterion #{bid} needs class=1|2|3 (IPC-A-610's product class; ours is 2)")
                if attrs.get("zone") not in ("A", "B", "C"):
                    errs.append(f"{where}: criterion #{bid} needs zone=A|B|C (factory-test.md §18)")
                lim = limit_text(md, kids[0][4]) if kids and kids[0][1] == "limit" else ""
                if not LIMIT.search(lim):
                    errs.append(f"{where}: criterion #{bid}: its .limit has no measurable number with a unit "
                                f"(mm, °, s, lux, cm, %)")
        zp = SRC / "zh-Hans" / p.name
        if zp.exists():
            zmd = zp.read_text()
            o_zh, zstray, zopen = outline(zmd)
            for n in zstray:
                errs.append(f"src/zh-Hans/{p.name}:{n}: text outside a block")
            if zopen:
                errs.append(f"src/zh-Hans/{p.name}: a ::: fence is not closed")
            if not title(zmd):
                errs.append(f"src/zh-Hans/{p.name}: no title: in its front matter")
            a = [(b[0], b[1], b[2], b[3].get("scene")) for b in o_en]
            b = [(x[0], x[1], x[2], x[3].get("scene")) for x in o_zh]
            if a != b:
                for x, y in zip(a + [None] * len(b), b + [None] * len(a)):
                    if x != y:
                        errs.append(f"src/zh-Hans/{p.name}: blocks differ from src/en from {y or 'its end'} "
                                    f"(English has {x or 'nothing'}): same blocks, ids and scenes, same order")
                        break
            for nm in set(RIG.findall(md)) | set(RIG.findall(zmd)):
                if nm not in rig_timings():
                    errs.append(f"{p.name}: {{{{rig {nm}}}}}: no such entry in rigs/timings.toml")
            if (sorted(RIG.findall(md)) != sorted(RIG.findall(zmd)) or CODES.findall(md) != CODES.findall(zmd) or KIT.findall(md) != KIT.findall(zmd)
                    or DEFECT.findall(md) != DEFECT.findall(zmd)):
                errs.append(f"src/zh-Hans/{p.name}: its {{{{codes ...}}}}, {{{{kit}}}} or {{{{defect ...}}}} lines differ from src/en")
            for d, k, bid, attrs, n in o_zh:
                if k == "criterion":
                    pass
    for b, spec in books().items():
        for entry in spec["files"]:
            f, ids = pick(entry)
            if not (SRC / "en" / f).exists():
                errs.append(f"books.toml: book {b} names {f}, which is not in src/en")
                continue
            have = {x[2] for x in outline((SRC / "en" / f).read_text())[0] if x[0] == 0}
            for i in ids:
                if i not in have:
                    errs.append(f"books.toml: book {b} picks #{i}, which is not a block of {f}")
    unused = {s for s in known if not s.startswith("overview")} - used
    for s in sorted(unused):
        errs.append(f"scenes.toml: scene {s} is not used by any source")
    errs += ref_errors()
    return errs


# Cross-references an operator can follow. The pack never cites the design doc's sections (the maintainer, 2026-11-29: an
# operator looking up "§25.4" finds nothing), so a § anywhere in the words or the codes fails. A reference names a
# heading instead: (see "The four actions") in English, （见"四种操作"） in Chinese, or rig manual, “Spares and savers” /
# 测试台使用手册“备件与保护件” in a code's fix. Each must be a ## heading of that language's sources.
SEE = {"en": re.compile(r'see "([^"]+)"'), "zh-Hans": re.compile(r'见"([^"]+)"')}
MANUAL = {"en": re.compile(r'rig manual, [“"]([^”"]+)[”"]'), "zh-Hans": re.compile(r'测试台使用手册[“"]([^”"]+)[”"]')}


def ref_errors() -> list[str]:
    sys.path.insert(0, str(HERE.parent))
    import codes
    errs, heads = [], {}
    for lang in LANGS:
        heads[lang] = {}
        for f in sorted((SRC / lang).glob("*.md")):
            heads[lang][f.name] = {h.strip() for h in re.findall(r"^## (.+)$", f.read_text(), re.M)}
    for lang in LANGS:
        every = set().union(*heads[lang].values())
        rig = heads[lang].get("50-rig-manual.md", set())
        for f in sorted((SRC / lang).glob("*.md")):
            for n, ln in enumerate(f.read_text().splitlines(), 1):
                if "§" in ln:
                    errs.append(f"src/{lang}/{f.name}:{n}: a § reference; name a heading instead")
                for h in SEE[lang].findall(ln):
                    if h not in every:
                        errs.append(f"src/{lang}/{f.name}:{n}: see \"{h}\": no such ## heading in src/{lang}")
                for h in MANUAL[lang].findall(ln):
                    if h.strip() not in rig:
                        errs.append(f"src/{lang}/{f.name}:{n}: rig manual \"{h.strip()}\": no such ## heading")
    for lang in LANGS:  # the {{kit}} list is made from rig-parts.json, so its words are checked too
        if "§" in kit_table(lang):
            errs.append(f"rigs/rig-parts.json: a § in a part's name ({lang}); the {{{{kit}}}} list shows it to the line lead")
    for c, v in codes.load()["code"].items():
        for lang, text in (("en", v["en"]), ("zh-Hans", v["zh"]), ("en", v["fix"][0]), ("zh-Hans", v["fix"][1])):
            if "§" in text:
                errs.append(f"codes.toml {c}: a § reference; name a rig manual heading instead")
            for h in MANUAL[lang].findall(text):
                if h.strip() not in heads[lang].get("50-rig-manual.md", set()):
                    errs.append(f"codes.toml {c}: rig manual \"{h.strip()}\": no such ## heading in src/{lang}")
    return errs


def pick(entry: str) -> tuple[str, list[str]]:
    """A books.toml file entry: "file.md" (all of it) or "file.md#id1,id2" (only those blocks, in that order)."""
    f, _, ids = entry.partition("#")
    return f, [i for i in ids.split(",") if i]


def limit_text(md: str, line: int) -> str:
    body = re.sub(r"\A---\n.*?\n---\n", "", md, flags=re.S).splitlines()
    out = []
    for ln in body[line:]:
        if DIV.match(ln):
            break
        out.append(ln)
    return " ".join(out)


# --- the build ------------------------------------------------------------------------------------------------------
def tree(h: str) -> list:
    """pandoc's HTML with blocks.lua's markers -> [{kind, id, scene, html, kids}]."""
    root = {"kids": [], "html": ""}
    stack, pos = [root], 0
    for m in MARK.finditer(h):
        stack[-1]["html"] += h[pos : m.start()]
        pos = m.end()
        if m.group(1):
            n = {"kind": m.group(1), "id": m.group(2), "scene": m.group(3), "html": "", "kids": []}
            stack[-1]["kids"].append(n)
            stack.append(n)
        else:
            stack.pop()
    return root["kids"]


CODES = re.compile(r"^\{\{codes (all|top|any|S1|S2|S3|PT|finish)( short)?\}\}$", re.M)


def expand(md: str, lang: str) -> str:
    """A {{codes WHICH}} line becomes the table of those codes from hw/factory/codes.toml (one source, §13.3)."""
    sys.path.insert(0, str(HERE.parent))
    import codes
    sys.path.insert(0, str(HERE))
    import defect_card
    md = CODES.sub(lambda m: codes.table(m.group(1), lang, fix=not m.group(2)), md)
    md = KIT.sub(lambda m: kit_table(lang), md)
    md = DEFECT.sub(lambda m: defect_card.page(m.group(1)), md)
    md = RIG.sub(lambda m: str(rig_timings()[m.group(1)]["value"]), md)
    return BOX.sub(lambda m: box_steps(m.group(2), lang, m.group(1)), md)


RIG = re.compile(r"\{\{rig (\w+)\}\}")  # a number from hw/factory/rigs/timings.toml, inline


def rig_timings() -> dict:
    return tomllib.loads((HERE.parent / "rigs" / "timings.toml").read_text())


DEFECT = re.compile(r"^\{\{defect (front|back)\}\}$", re.M)  # one A4 page of defect cards, drawn to scale (defect_card.py)


BOX = re.compile(r"^( *)\{\{box (fold|pack)\}\}$", re.M)
BOX_DIR = HERE.parents[1] / "packaging" / "founders-box"


def box_steps(which: str, lang: str, indent: str) -> str:
    """{{box fold}}: folding the flat box (box.json "folding"); {{box pack}}: the cradles and the packing order
    (cradle/index.json "steps"). One source, the box lane's; a numbered list in the line's own indent."""
    import json
    if not (BOX_DIR / "box.json").exists():  # a copy without the box's sources (the public export)
        return f"{indent}1. " + ("Follow the steps printed on the box insert." if lang == "en" else "按包装内衬上印的步骤操作。")
    steps = (json.loads((BOX_DIR / "box.json").read_text())["folding"] if which == "fold"
             else json.loads((BOX_DIR / "cradle" / "index.json").read_text())["steps"])
    key = "en" if lang == "en" else "zh"
    return "\n".join(f"{indent}{i}. {st[key]}" for i, st in enumerate(steps, 1))


KIT = re.compile(r"^\{\{kit\}\}$", re.M)
RIG_PARTS = HERE.parent / "rigs" / "rig-parts.json"


def kit_table(lang: str) -> str:
    """A {{kit}} line becomes the packing list, made from hw/factory/rigs/rig-parts.json (one source): each rig's lines,
    then the shared spares, with a box to tick."""
    import json
    d = json.loads(RIG_PARTS.read_text())
    en = lang == "en"
    rows = ["| | " + ("Item" if en else "物品") + " | " + ("Qty" if en else "数量") + " |", "|---|---|---|"]
    groups = [(s["en"] if en else s["zh"], s["lines"]) for s in d["stations"]]
    groups.append(("Shared spares and supplies" if en else "共用备件与耗材", d["shared"]))
    for head, lines in groups:
        rows.append(f"| | **{head}** | |")
        for ln in lines:
            name = (ln["name"] if en else ln["zh"]).replace("|", "/")
            rows.append(f"| ☐ | {name} | {ln['qty']} |")
    return "\n".join(rows)


def pandoc(md: Path) -> list:
    r = subprocess.run(["pandoc", "-f", "markdown-smart", "-t", "html5", "--lua-filter", str(HERE / "blocks.lua")],
                       input=expand(md.read_text(), md.parent.name), check=True, capture_output=True, text=True)
    return tree(r.stdout)


def words(by_lang: dict, langs) -> str:
    return "".join(f'<div class="w {l}" lang="{l}">{by_lang[l]}</div>' for l in langs)


def img(scene: str, renders: Path) -> str:
    return f'<img src="{(renders / (scene + ".jpg")).as_uri()}" alt="{scene}">'


def compose(blocks: dict, langs, renders: Path) -> str:
    """blocks: lang -> list of blocks (the same shape in each language)."""
    first = blocks[langs[0]]
    out = []
    for i, b in enumerate(first):
        same = {l: blocks[l][i] for l in langs}
        if b["kind"] == "text":
            out.append(f'<section class="text" id="{b["id"]}">{words({l: same[l]["html"] for l in langs}, langs)}</section>')
        elif b["kind"] == "step":
            out.append(f'<section class="step" id="{b["id"]}"><figure>{img(b["scene"], renders)}</figure>'
                       f'<div class="body">{words({l: same[l]["html"] for l in langs}, langs)}</div></section>')
        elif b["kind"] == "criterion":
            kids = {l: {k["kind"]: k for k in same[l]["kids"]} for l in langs}
            cols = []
            for k in ("target", "acceptable", "defect"):
                lab = " · ".join(LABEL[k][0 if l != "en" else 1] for l in langs)
                cols.append(f'<div class="grade {k}"><figure>{img(kids[langs[0]][k]["scene"], renders)}</figure>'
                            f'<div class="badge">{lab}</div>{words({l: kids[l][k]["html"] for l in langs}, langs)}</div>')
            lim = " · ".join(LABEL["limit"][0 if l != "en" else 1] for l in langs)
            out.append(f'<section class="criterion" id="{b["id"]}"><div class="head">'
                       f'{words({l: same[l]["html"] for l in langs}, langs)}</div>'
                       f'<div class="limit"><b>{lim}</b>{words({l: kids[l]["limit"]["html"] for l in langs}, langs)}</div>'
                       f'<div class="grades">{"".join(cols)}</div></section>')
    return "\n".join(out)


CSS = """
@page { size: A4 landscape; margin: 14mm 14mm 16mm;
  @bottom-left { content: "p'lisp calc · factory pack · BOOKNAME"; font: 8pt 'Noto Sans SC'; color: #777; }
  @bottom-right { content: counter(page) " / " counter(pages); font: 8pt 'Noto Sans SC'; color: #777; } }
@page :first { @bottom-left { content: none; } @bottom-right { content: none; } }
.ec { font-family: 'Noto Sans Mono', monospace; letter-spacing: 0.02em; white-space: nowrap; }
html { font-family: 'Noto Sans SC', sans-serif; font-size: 10.5pt; color: #1d1b22; line-height: 1.45; }
body { margin: 0; }
.cover { height: 170mm; display: flex; flex-direction: column; justify-content: center; page-break-after: always;
  border-left: 6mm solid #4A1F8C; padding-left: 14mm; }
.cover h1 { font-size: 30pt; margin: 0 0 2mm; } .cover .en-t { font-size: 18pt; color: #555; margin: 0 0 10mm; }
.cover .meta { color: #666; font-size: 9pt; }
.part { page-break-before: always; } .part:first-of-type { page-break-before: auto; }
.part > h1 { font-size: 20pt; border-bottom: 1.5pt solid #4A1F8C; padding-bottom: 2mm; margin: 0 0 5mm; }
.part > h1 .en-t { font-size: 13pt; color: #666; margin-left: 4mm; font-weight: 400; }
h2 { font-size: 13pt; margin: 0 0 2mm; break-after: avoid; } .text table { break-before: avoid; } h3 { font-size: 11pt; margin: 2mm 0 1mm; }
.w.en { color: #4b4b55; } .zh-en .w.en { font-size: 9pt; border-top: 0.5pt dotted #bbb; margin-top: 2mm; padding-top: 1.5mm; }
.zh-en .w.en h2, .zh-en .w.en h3 { font-size: 10pt; }
section { margin-bottom: 5mm; } .step, .criterion, table, tr { break-inside: avoid; } #kit-list table { break-inside: auto; }
.step { display: grid; grid-template-columns: 42% 1fr; gap: 7mm; align-items: start; }
figure { margin: 0; } figure img { width: 100%; border-radius: 2mm; display: block; }
.step .body { padding-top: 1mm; }
.criterion { page-break-inside: avoid; } .criterion .head { margin-bottom: 1mm; }
.limit { background: #F3EFFA; border-left: 2mm solid #4A1F8C; padding: 2mm 3mm; margin: 2mm 0 3mm; font-size: 9.5pt; }
.limit .w { display: inline; margin-left: 2mm; } .limit .w p { display: inline; margin: 0; }
.grades { display: grid; grid-template-columns: 1fr 1fr 1fr; gap: 5mm; }
.grade .badge { font-weight: 700; padding: 1mm 3mm; border-radius: 1.5mm; margin: 2mm 0 1.5mm; display: inline-block; color: #fff; }
.target .badge { background: #1E7A3C; } .acceptable .badge { background: #B07A00; } .defect .badge { background: #B3261E; }
.grade p { margin: 0 0 1mm; font-size: 9.5pt; }
table { border-collapse: collapse; width: 100%; font-size: 9pt; margin: 2mm 0; }
th, td { border: 0.5pt solid #bbb; padding: 1.2mm 2mm; text-align: left; vertical-align: top; } th { background: #F3EFFA; }
"""


def font_css() -> str:
    css = ""
    for font in ("noto-sans-sc", "noto-sans-mono"):  # the mono face is for the error codes (blocks.lua: span.ec)
        d = HERE / "node_modules/@fontsource" / font
        if not d.exists():
            sys.exit("build.py: run `npm ci` in hw/factory/pack for the fonts")
        for w in ("400", "700"):
            css += (d / f"{w}.css").read_text().replace("url(./files/", f"url({(d / 'files').as_uri()}/")
    return css


LAYOUT_CSS = {
    # The laminated quick reference: no cover, two columns, larger type for reading at arm's length.
    "sheet": """
.part { page-break-before: auto; } .part > h1 { font-size: 16pt; margin-bottom: 3mm; }
.sheet-body { columns: 2; column-gap: 8mm; } section { break-inside: avoid; margin-bottom: 4mm; }
html { font-size: 10pt; } table { font-size: 9pt; } .qr { float: right; width: 26mm; text-align: center; font-size: 7pt; color: #555; }
.qr svg { width: 26mm; height: 26mm; display: block; }
.zh-en .sheet-body.inline-en .w.en { display: none; }  /* the Chinese sheet carries its English inline */
""",
    # The defect card: A4 portrait, no margin, one SVG page a side drawn in mm (defect_card.py), so it prints 1:1.
    "card": """
@page { size: A4 portrait; margin: 0; @bottom-left { content: none; } @bottom-right { content: none; } }
.part > h1 { display: none; } .part { page-break-before: auto; } section.text { margin: 0; page-break-after: always; }
section.text p { margin: 0; } svg.defect-page { display: block; width: 210mm; height: 297mm; } .w.en { display: none; }
""",
    # Tote labels: one label a page, the colour from the label's id.
    "labels": """
@page { margin: 8mm; @bottom-left { content: none; } @bottom-right { content: none; } }
.part > h1 { display: none; } .part { page-break-before: auto; }
section.text { page-break-after: always; height: var(--label-h, 186mm); box-sizing: border-box; margin: 0; border: 3mm solid #333; border-radius: 4mm;
  display: flex; flex-direction: column; justify-content: center; align-items: center; text-align: center; }
section.text h1 { font-size: 64pt; margin: 0; line-height: 1.1; } section.text h1 + h1 { font-size: 40pt; }
section.text p { font-size: 13pt; margin-top: 5mm; } .w.en { display: none; }
#label-ok { border-color: #1E7A3C; color: #1E7A3C; } #label-ng { border-color: #B3261E; color: #B3261E; }
#label-doubt { border-color: #C79A00; color: #8A6A00; } #label-s2, #label-s3 { border-color: #4A1F8C; color: #4A1F8C; }
""",
}


def qr_svg(url: str) -> str:
    r = subprocess.run(["node", "-e", "require('qrcode').toString(process.argv[1], {type: 'svg', margin: 0}, "
                        "(e, s) => { if (e) throw e; process.stdout.write(s) })", url],
                       cwd=HERE, check=True, capture_output=True, text=True)
    return r.stdout


def chrome() -> str:
    for c in (os.environ.get("CHROME"), shutil.which("chromium"), shutil.which("google-chrome"),
              "/opt/pw-browsers/chromium/chrome-linux64/chrome", *map(str, Path("/opt/pw-browsers").glob("chromium-*/chrome-linux64/chrome")),
              # Playwright's own download, as on the CI runners (web.yml builds the kit there before a deploy)
              *map(str, sorted(Path(os.environ.get("PLAYWRIGHT_BROWSERS_PATH") or Path.home() / ".cache/ms-playwright")
                               .glob("chromium-*/chrome-linux*/chrome"), reverse=True)),
              # or the headless shell, which is all web.yml installs (npx playwright install chromium-headless-shell)
              *map(str, sorted(Path(os.environ.get("PLAYWRIGHT_BROWSERS_PATH") or Path.home() / ".cache/ms-playwright")
                               .glob("chromium_headless_shell-*/chrome-headless-shell-linux*/chrome-headless-shell"),
                               reverse=True))):
        if c and Path(c).exists():
            return c
    sys.exit("build.py: no Chromium (set CHROME=...)")


# What the kit is made from: its sources, the parts list behind {{kit}}, and the box lane's steps. The build line on every
# cover, Markdown file and the index page is the last commit that touched any of them, so one build carries one line.
REV_PATHS = [HERE, HERE.parent / "rigs" / "rig-parts.json", HERE.parents[1] / "packaging" / "founders-box"]


def deepen() -> None:
    """A shallow clone (the CI checkout) holds one commit, so every path seems to change in it: fetch history first,
    best effort, before any build line or change list is read."""
    git = ["git", "-C", str(HERE)]
    if subprocess.run(git + ["rev-parse", "--is-shallow-repository"], capture_output=True, text=True).stdout.strip() == "true":
        subprocess.run(git + ["fetch", "--quiet", "--deepen=300", "origin"], capture_output=True)


@functools.cache
def revision() -> tuple[str, str]:
    """(short hash, date) of the kit's last change, merges left out; ("draft", "") outside git. Read once a run."""
    deepen()
    r = subprocess.run(["git", "-C", str(HERE), "log", "-1", "--no-merges", "--format=%h %cs", "--", *map(str, REV_PATHS)],
                       capture_output=True, text=True).stdout.strip()
    h, _, d = r.partition(" ")
    return (h or "draft", d)


def rev_line() -> str:
    h, d = revision()
    return f"{h} · {d}" if d else h


def changes(n: int = 8) -> list[tuple[str, str, list[str]]]:
    """The kit's last n changes, newest first: (hash, date, the names of the books whose sources changed). Commit
    messages stay out (the private repo's words); the books' names say what to re-read."""
    git = ["git", "-C", str(HERE)]
    deepen()
    r = subprocess.run(git + ["log", f"-{n}", "--no-merges", "--format=@%h %cs", "--name-only", "--", *map(str, REV_PATHS)],
                       capture_output=True, text=True).stdout
    root = Path(subprocess.run(git + ["rev-parse", "--show-toplevel"], capture_output=True, text=True).stdout.strip() or ".")
    by_file = {}
    for name, spec in books().items():
        for entry in spec["files"]:
            by_file.setdefault(pick(entry)[0], []).append(name)
    out = []
    for chunk in r.split("@")[1:]:
        head, *files = [x for x in chunk.splitlines() if x.strip()]
        h, d = head.split(" ")
        names = []
        for f in files:
            p = (root / f).resolve()
            if p.parent.parent == SRC:
                names += by_file.get(p.name, [])
            elif p.name == "rig-parts.json":
                names += [n for n, sp in books().items() if any("{{kit}}" in (SRC / "en" / pick(e)[0]).read_text()
                                                                  for e in sp["files"] if (SRC / "en" / pick(e)[0]).exists())]
            elif p.name in ("books.toml", "build.py", "blocks.lua") or "founders-box" in p.parts:
                names.append("*")
        out.append((h, d, ["*"] if "*" in names else sorted(set(names), key=list(books()).index)))
    return out


def build(out: Path, only=None, preview=False) -> list[Path]:
    errs = lint()
    if errs:
        sys.exit("build.py: fix the sources first:\n  " + "\n  ".join(errs))
    out.mkdir(parents=True, exist_ok=True)
    renders = HERE / "renders" / ("preview" if preview else "")
    parsed = {}
    made = []
    rev = rev_line()
    (out / "build.txt").write_text(rev + "\n")  # publish() checks the PDFs it zips carry the line it prints
    fcss = font_css()
    for name, spec in books().items():
        if only and name not in only:
            continue
        layout = spec.get("layout", "book")
        for mode in spec.get("modes", ["zh-en", "zh-only", "en"]):
            langs = MODES[mode]
            parts = []
            for entry in spec["files"]:
                f, ids = pick(entry)
                for l in langs:
                    parsed.setdefault((l, f), pandoc(SRC / l / f))
                ts = {l: html.escape(title((SRC / l / f).read_text())) for l in langs}
                # a whole file gets its title; picked blocks (a station card) stand under their own ## headings
                h1 = "" if ids else ts[langs[0]] + (f'<span class="en-t">{ts["en"]}</span>' if len(langs) > 1 else "")
                chosen = {l: [b for b in parsed[(l, f)] if not ids or b["id"] in ids] for l in langs}
                if ids:  # in the order the book lists them
                    chosen = {l: sorted(v, key=lambda b: ids.index(b["id"])) for l, v in chosen.items()}
                body = compose(chosen, langs, renders)
                if layout == "sheet":
                    qr = (f'<div class="qr">{qr_svg(spec["qr"])}完整手册 Full manual</div>'
                          if spec.get("qr") and not parts else "")  # one QR a sheet, on its first part
                    # a Chinese source that carries its English inline (front matter "inline_en: true") hides the
                    # separate English; a picked rig-manual block keeps it
                    inline = "inline_en: true" in (SRC / "zh-Hans" / f).read_text().split("---")[1]
                    body = f'{qr}<div class="sheet-body{" inline-en" if inline else ""}">{body}</div>'
                parts.append(f'<div class="part">{f"<h1>{h1}</h1>" if h1 else ""}{body}</div>')
            t = spec["title"]
            zh, en = "zh-Hans" in langs, "en" in langs
            cover = (f'<div class="cover"><h1>{t[0] if zh else t[1]}</h1>'
                     + (f'<p class="en-t">{t[1]}</p>' if zh and en else "")
                     + f'<p class="meta">p\'lisp calc · U-CALC-CS · {spec["for"][0] if zh else ""}{" · " if zh and en else ""}'
                     f'{spec["for"][1] if en else ""}<br>{rev} · {"PREVIEW (Eevee renders)" if preview else "DRAFT"}</p></div>')
            if layout != "book":
                cover = ""
            css = CSS.replace("BOOKNAME", spec["title"][1]) + LAYOUT_CSS.get(layout, "")
            if spec.get("page"):
                css += f"@page {{ size: {spec['page']}; }}"
            if spec.get("label_h"):
                css += f":root {{ --label-h: {spec['label_h']}; }}"
            doc = (f'<!doctype html><html lang="{langs[0]}" class="{mode}"><head><meta charset="utf-8">'
                   f'<style>{fcss}{css}</style></head><body>{cover}{"".join(parts)}</body></html>')
            with tempfile.NamedTemporaryFile("w", suffix=".html", dir=out, delete=False) as fh:
                fh.write(doc)
            pdf = out / (f"{name}.pdf" if mode == "zh" else f"{name}.{FILE_TAG[mode]}.pdf")
            subprocess.run([chrome(), "--headless", "--no-sandbox", "--disable-gpu", "--no-pdf-header-footer",
                            "--virtual-time-budget=20000", f"--print-to-pdf={pdf}", Path(fh.name).as_uri()],
                           check=True, capture_output=True)
            Path(fh.name).unlink()
            made.append(pdf)
            print(f"built {pdf.relative_to(out.parent) if out.parent in pdf.parents else pdf}")
    return made


def blocks_md(md: str, ids: list) -> str:
    """The fenced divs with these ids, from a Markdown source, in the order given (a picked entry of books.toml)."""
    lines, out = md.splitlines(), []
    for want in ids:
        for i, ln in enumerate(lines):
            if ln.startswith(":::") and re.search(rf"#{re.escape(want)}\b", ln):
                depth, j = 0, i
                while j < len(lines):
                    if lines[j].startswith(":::"):
                        depth += 1 if "{" in lines[j] else -1
                    j += 1
                    if depth == 0:
                        break
                out.append("\n".join(lines[i:j]))
                break
    return "\n\n".join(out)


def markdown(spec: dict, lang: str) -> str:
    """One book as a single Markdown file in one language: its sources in order, the macros expanded (the codes and the
    kit list become tables), the front matter dropped. Pandoc Markdown, so the fenced divs stay."""
    t = spec["title"][0 if lang != "en" else 1]
    parts = [f"% {t}\n", f"{'版本' if lang != 'en' else 'Build'} {rev_line()}"]
    for entry in spec["files"]:
        f, ids = pick(entry)
        md = (SRC / lang / f).read_text()
        md = blocks_md(md, ids) if ids else re.sub(r"\A---\n.*?\n---\n", "", md, flags=re.S)
        parts.append(expand(md, lang))
    return "\n\n".join(parts).strip() + "\n"


def manifest_html(toc, both, size) -> str:
    """The manifest: what is in the pack and who gets it, also the printed table of contents."""
    return ('<nav aria-label="目录 Contents"><table class="toc"><thead><tr><th>手册 <span lang="en" dir="ltr" class="en">Paper</span></th>'
            '<th>给谁 <span lang="en" dir="ltr" class="en">For</span></th><th>PDF</th></tr></thead><tbody>'
            + "".join(f'<tr><td><a href="#{a}">{both(ti)}</a></td><td>{both(fo, "span")}</td>'
                      f'<td class="n">{size(n) if n else "-"}</td></tr>' for a, ti, fo, n in toc)
            + "</tbody></table></nav>")


# What a factory asks before it quotes (a factory-readiness review, 2026-12-03), answered plainly: "not yet" where
# there is no answer. Chinese first. Keep each line true: change it in the same commit as the fact.
READINESS = [
    ("合作工厂", "Partner factory",
     "还没有确定总装工厂，也还没有报价。这套资料是介绍，随询价单一起发出。电路板由嘉立创（JLCPCB）贴片。",
     "No final-assembly partner is engaged or has quoted yet. This kit is an introduction, sent with our request for "
     "quote. JLCPCB makes and assembles the boards."),
    ("良率", "Yield",
     "良率还没有测量；十块工程样板（EVT）是第一批数据。报价时请按你们惯常的报废和返修比例，并告诉我们。",
     "Yield is not yet measured; the ten engineering (EVT) boards are the first data. Quote with your usual scrap and "
     "rework allowance, and tell us what you assumed."),
    ("测试时间", "Test time",
     "估计值，还没有在真实测试台上计时：S1 约 45 秒，S2 约 110 秒（最慢，节拍约 110 秒），S3 约 70 秒（仅带外壳的产品；"
     "裸板批次的 S3 并入 S2）。",
     "Estimates, not yet timed on a real rig: S1 about 45 s, S2 about 110 s (the slowest station, so a takt of about "
     "110 s), S3 about 70 s (shelled units only; bare runs fold S3 into S2)."),
    ("测试台", "Test rigs",
     "测试台由我们制作并在这里验证，然后连同备用易损件一起寄给你们，开箱即用。测试台的文件是开放的，你们也可以自己再做。",
     "We build and prove each rig set here, then ship it to you ready to run, with spare wear parts. The rig files are "
     "open, so you can build more yourselves."),
    ("包装", "Packaging",
     "盒子由 Packlane（美国）按我们的文件印刷和成型，平板运到工厂。1:1 展开图还没有打样。",
     "Packlane (US) prints and converts the box from our files; it arrives flat. The 1:1 drawings are not yet "
     "proof-printed."),
    ("电池", "The cell",
     "单节锂离子软包电池，3.7 V、500 mAh（1.85 Wh），自带保护板。电芯厂须在下单前提供 UN 38.3 测试摘要、IEC 62133-2 报告和 SDS；"
     "我们还没有收到。随设备运输按 IATA PI 967 第 II 部分（低于 20 Wh）。",
     "One Li-ion pouch cell, 3.7 V, 500 mAh (1.85 Wh), with its own protection board. The cell maker must supply the UN "
     "38.3 test summary, an IEC 62133-2 report and an SDS before the order; we do not have them yet. It ships inside "
     "the equipment under IATA PI 967 Section II (under 20 Wh)."),
    ("开放", "Openness",
     "文件是开放的，合作关系不是。我们请你们生产这一批，是因为我们选择了你们，而不是因为我们能阻止你们为别人生产。",
     "The files are open. The relationship isn't. We ask you to build our batch because we chose you, not because we "
     "can stop you building it for someone else."),
]


def readiness_html(esc) -> str:
    return ('<h2 id="before-you-quote">报价前 <span lang="en" dir="ltr" class="en">Before you quote</span></h2><dl class="ready">'
            + "".join(f'<dt>{esc(zt)} <span lang="en" dir="ltr" class="en">{esc(et)}</span></dt>'
                      f'<dd>{esc(zh)}<br><span lang="en" dir="ltr" class="en">{esc(en)}</span></dd>'
                      for zt, et, zh, en in READINESS) + "</dl>")


def publish(out: Path, made: list) -> None:
    """Next to the PDFs: each book's Markdown (English and Chinese), one zip of everything, and an index page."""
    import zipfile
    rev_hash, rev_date = revision()
    rev = rev_line()
    # One build, one line (the maintainer, 2026-12-03: "a partner who finds a mismatch will stop trusting the pack"): the PDFs
    # must come from this same revision, and every cover must print it.
    stamp = (out / "build.txt").read_text().strip() if (out / "build.txt").exists() else None
    if stamp != rev:
        sys.exit(f"build.py: the PDFs in {out} were built at {stamp!r}, the sources are at {rev!r}: build them again")
    if shutil.which("pdftotext"):
        for m in made:
            if (m.name.split(".")[0] in books() and books()[m.name.split(".")[0]].get("layout", "book") == "book"
                    and rev not in subprocess.run(["pdftotext", "-l", "1", str(m), "-"], capture_output=True, text=True).stdout):
                sys.exit(f"build.py: {m.name}'s cover does not say {rev!r}")
    mds = []
    for name, spec in books().items():
        for lang, tag in (("en", "en"), ("zh-Hans", "zh")):
            f = out / f"{name}.{tag}.md"
            f.write_text(markdown(spec, lang))
            mds.append(f)
    log = changes()
    # The zip: the full kit in both versions, every sheet (cards, quick reference, labels, repair) and all the Markdown,
    # in a folder named for the build. The chapter books are parts of the full kit, so they stay out: Cloudflare serves
    # files up to 25 MiB. README.txt says the build, the changes and where each paper is.
    z = out / "plisp-factory-kit.zip"
    top = f"plisp-factory-kit-{rev_hash}"
    readme = (f"p'lisp 工厂套件 / factory kit\n版本 Build {rev}\n\n"
              "本压缩包的文件夹 / Folders in this zip:\n"
              "  *.pdf            手册与卡片 / the books and cards (on the website: /kit/<name>.pdf)\n"
              "  markdown/        每本手册的 Markdown / each book's Markdown (on the website: /kit/<name>.<zh|en>.md)\n"
              + "".join(f"  {n}/  {' '.join(ex['title'])} (on the website: /{ex['dir'].removeprefix('web/public/')}/)\n"
                        for n, ex in extras().items())
              + "\n网页 https://playplisp.com/kit/ 链接到网站上的路径；离线时请用上面的文件夹。\n"
              "The page at https://playplisp.com/kit/ links to the website's paths; offline, use the folders above.\n\n"
              "最近的修改 / Recent changes:\n"
              + "".join(f"  {h} · {d}: {'全部 / all' if names == ['*'] else ', '.join(books()[n]['title'][1] for n in names) or '-'}\n"
                        for h, d, names in log))
    chapters = {n for n, sp in books().items() if n != "kit" and sp.get("layout", "book") == "book" and n != "repair"}
    pdfs = [m for m in sorted(made) if m.name.split(".")[0] not in chapters]
    for drop in ([], [m for m in pdfs if m.name == "kit.en.pdf"], [m for m in pdfs if m.name in ("kit.en.pdf", "kit.zh.pdf")]):
        with zipfile.ZipFile(z, "w", zipfile.ZIP_DEFLATED) as zf:
            zf.writestr(f"{top}/README.txt", readme)
            for f in [m for m in pdfs if m not in drop] + mds:
                zf.write(f, f"{top}/{'markdown/' if f.suffix == '.md' else ''}{f.name}")
            for name, ex in extras().items():
                for f in ex["files"]:
                    src = HERE.parents[2] / ex["dir"] / f"{f[0]}.pdf"
                    if src.exists():  # a copy without the web folder skips them
                        zf.write(src, f"{top}/{name}/{src.name}")
        if z.stat().st_size < 24 * 2**20:
            break
    if z.stat().st_size >= 24 * 2**20:
        sys.exit(f"build.py: {z.name} is {z.stat().st_size >> 20} MiB, over the 25 MiB a Worker serves")

    # Chinese first, as in every book (factory-test.md §13.2): the line reads this page; English follows, smaller.
    # Apostrophes stay literal (quote=False): an escaped one read as "Assembler 's book" (the maintainer, 2026-12-03). The
    # English spans carry lang and dir, so a copy into Word or next to right-to-left text keeps them whole.
    def esc(s):
        return html.escape(s, quote=False)

    def both(pair, tag="b"):
        return (f'<{tag} lang="zh-Hans">{esc(pair[0])}</{tag}> '
                f'<span lang="en" dir="ltr" class="en">{esc(pair[1])}</span>')

    def size(n):  # human units, never "18048 KB" (the maintainer, 2026-12-03)
        return f"{n / 1e6:.1f} MB" if n >= 1e6 else f"{max(1, round(n / 1e3))} KB"

    def wait(n):  # a factory's link to an overseas host can be slow: the time at 2 Mbit/s
        s = n * 8 / 2e6
        return (f"约 {round(s / 60)} 分钟", f"about {round(s / 60)} min") if s >= 90 else (f"约 {max(1, round(s))} 秒", f"about {max(1, round(s))} s")

    rows, toc = [], []
    for name, spec in books().items():
        order = {"zh-en": 0, "pdf": 0, "zh": 1, "en": 2}
        label = {"zh-en": "PDF 中英对照", "pdf": "PDF 中英", "zh": "PDF 中文", "en": "PDF English"}
        pdfs = sorted((m for m in made if m.name.startswith(name + ".") and m.name.count(".") <= 2),
                      key=lambda m: order[m.name.split(".", 1)[1].removesuffix(".pdf")])
        links = " · ".join(f'<a href="/kit/{m.name}">{label[m.name.split(".", 1)[1].removesuffix(".pdf")]}</a> '
                           f'<small>{size(m.stat().st_size)}</small>' for m in pdfs)
        links += ((" · " if links else "") + f'<a href="/kit/{name}.zh.md">Markdown 中文</a> · '
                  f'<a href="/kit/{name}.en.md">Markdown English</a>')
        kind = spec.get("kind", ["", ""])
        a = spec.get("anchor", name)
        rows.append(f'<li id="{a}"><h3>{both(spec["title"], "span")}</h3>{both(spec["for"])} · '
                    f'<small>{both(kind, "span")}</small><br>{links}</li>')
        toc.append((a, spec["title"], spec["for"], pdfs[0].stat().st_size if pdfs else 0))  # the first version listed
    for name, ex in extras().items():
        d = "/" + ex["dir"].removeprefix("web/public/")
        root = HERE.parents[2] / ex["dir"]
        files = "<br>".join(f'{esc(f[1])} <span lang="en" dir="ltr" class="en">{esc(f[2])}</span>: '
                            + " · ".join(f'<a href="{d}/{f[0]}.{x}">{x.upper()}</a>'
                                         + (f' <small>{size((root / f"{f[0]}.{x}").stat().st_size)}</small>'
                                            if (root / f"{f[0]}.{x}").exists() else "")
                                         for x in ex["formats"])
                            for f in ex["files"])
        total = sum((root / f"{f[0]}.pdf").stat().st_size for f in ex["files"] if (root / f"{f[0]}.pdf").exists())
        see = ex.get("see")
        rows.append(f'<li id="{name}" class="big"><h3>{both(ex["title"], "span")}</h3>{both(ex["for"])} · '
                    f'<small>{both(ex["kind"], "span")}</small><br>{files}'
                    + (f'<br><a href="{see[0]}">{both(see[1:])}</a>' if see else "") + "</li>")
        toc.append((name, ex["title"], ex["for"], total))
    names = {n: sp["title"] for n, sp in books().items()}
    changelog = ('<h2 id="changes">最近的修改 <span lang="en" dir="ltr" class="en">Recent changes</span></h2>'
                 '<p><small>每行：版本 · 日期：内容有改动的手册。<span lang="en" dir="ltr" class="en">Each line: build · '
                 'date: the papers whose contents changed.</span></small></p><ul class="log">'
                 + "".join(f'<li><code>{esc(h)}</code> · {esc(d)}: '
                           + ("全部 <span lang=\"en\" dir=\"ltr\" class=\"en\">all</span>" if ns == ["*"]
                              else "，".join(both(names[n], "span") for n in ns) or "-") + "</li>"
                           for h, d, ns in log) + "</ul>")
    # Start with what shows we have done this before (a factory-readiness review, 2026-12-03): the defect card and the
    # outgoing-inspection guide lead the contents and the list.
    first = ["defect-card", "oqc"]
    lead = lambda key: first.index(key) if key in first else len(first)
    order = [books().get(n, {}).get("anchor", n) for n in first]
    rows.sort(key=lambda r: lead(next((n for n, a in zip(first, order) if f'id="{a}"' in r), "")))
    toc.sort(key=lambda r: lead(next((n for n, a in zip(first, order) if r[0] == a), "")))
    manifest = manifest_html(toc, both, size)
    zn = z.stat().st_size
    zw = wait(zn)
    (out / "index.html").write_text(
        '<!doctype html><html lang="zh-Hans"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width">'
        "<title>工厂套件 · p'lisp factory kit</title><style>body{font:16px/1.6 system-ui,'Noto Sans SC','PingFang SC',"
        "'Microsoft YaHei',sans-serif;max-width:46rem;margin:2rem auto;padding:0 16px}"
        "li{margin:0 0 1rem;scroll-margin-top:1rem}li h3{font-size:1.05em;margin:0}li:target{outline:2px solid #7b4fd0;outline-offset:6px}"
        ".en{color:#555;font-weight:400}a{color:#7b4fd0}code{font-size:.95em}"
        "header,footer{font-size:.9em;color:#555}header{margin-bottom:1rem}footer{margin-top:2rem;border-top:1px solid #ddd;padding-top:.5rem}"
        ".toc{border-collapse:collapse;width:100%;font-size:.9em;margin:1rem 0}.toc th,.toc td{border:1px solid #ddd;padding:.3rem .5rem;text-align:left;vertical-align:top}.toc .n{white-space:nowrap}"
        ".log li{margin:0 0 .3rem}.ready dt{font-weight:700;margin-top:.6rem}.ready dd{margin:0 0 0 1rem}"
        # Printing the page (the maintainer, 2026-12-03): no outline, each link's address printed after it, the large items on
        # their own page, the manifest on the first page
        "@media print{body{margin:0;max-width:none;font-size:11pt}li:target{outline:none}"
        "a{color:#000;text-decoration:none}li a[href^='/']:after{content:' <https://playplisp.com' attr(href) '>';font-size:8pt;color:#555;word-break:break-all}"
        ".toc a:after{content:''}li.big{break-before:page}li,tr{break-inside:avoid}.dl:after{content:' <https://playplisp.com/kit/plisp-factory-kit.zip>'}"
        "header a:after,footer a:after{content:''}}</style></head><body>"
        "<header><a href=\"/\">p'lisp</a></header>"
        '<h1>工厂套件 <span lang="en" dir="ltr" class="en">The factory kit</span></h1>'
        "<p>随测试台一起送到工厂的全部文件，每次发布时从源文件生成。中英对照版或纯英文版。"
        f'<a class="dl" href="/kit/{z.name}"><b>下载全部纸质资料：工厂套件 zip（{size(zn)}）</b></a>，按 2 Mbit/s 计{zw[0]}；'
        '每个文件的大小写在链接旁。共有两个 zip，互不包含：这个是纸质资料（手册、卡片、标签和包装展开图，PDF 与 Markdown）；测试台的设计源文件（模型、电路板）是另一个 zip，在<a href="/how-to-clone#files">复刻指南</a>页。 · <a href="https://github.com/playplisp/plisp/tree/main/hw/factory/pack">源文件</a><br>'
        f'版本 <code>{esc(rev_hash)}</code> · {esc(rev_date)}，与每本手册封面上的一致。</p>'
        '<p lang="en" dir="ltr" class="en">Every paper that arrives with the rigs, built from the sources at each deploy: '
        f'Chinese with English, or English only. <a href="/kit/{z.name}">Download every paper: the factory kit zip ({size(zn)})</a>, '
        f'{zw[1]} at 2 Mbit/s; each file\'s size is beside its link. The rigs\' source files (models, boards) are a '
        f'separate zip on <a href="/how-to-clone#files">How to Clone</a>; neither zip holds the other. Build <code>{esc(rev_hash)}</code> · {esc(rev_date)}, the same '
        "line as on every book's cover.</p>"
        f'<p>先看<a href="#{order[0]}">缺陷卡</a>和<a href="#{order[1]}">出货检验指导书</a>。'
        f'<span lang="en" dir="ltr" class="en"> Start with the <a href="#{order[0]}">defect card</a> and the '
        f'<a href="#{order[1]}">outgoing inspection guide</a>.</span></p>'
        f'{readiness_html(esc)}{manifest}{changelog}<h2>文件 <span lang="en" dir="ltr" class="en">Files</span></h2><ul>{"".join(rows)}</ul>'
        '<footer><a href="/">playplisp.com</a> · <a href="/privacy">隐私 Privacy</a> · <a href="/terms">条款 Terms</a><br>'
        '本页使用 Cloudflare 网页分析统计访问量，不设 Cookie，详见隐私说明。'
        '<span lang="en" dir="ltr" class="en">This page counts visits with Cloudflare Web Analytics, which sets no '
        'cookies; see Privacy.</span></footer>'
        "</body></html>\n")
    print(f"built {z.name}, {len(mds)} Markdown files and index.html")


def main(args: list[str]) -> int:
    if args == ["--check"]:
        errs = lint()
        for e in errs:
            print(e)
        if errs:
            return 1
        print(f"build.py: sources are well formed ({len(list((SRC / 'en').glob('*.md')))} files, both languages)")
        return 0
    out = HERE / "out"
    if "--out" in args:
        i = args.index("--out")
        out = Path(args[i + 1]).resolve()
        args = args[:i] + args[i + 2 :]
    preview = "--preview" in args
    only = set(a for a in args if a not in ("--preview", "--md")) or None
    if "--md" in args:  # the Markdown, the zip and the index from PDFs already in out (no Chromium)
        publish(out, sorted(out.glob("*.pdf")))
        return 0
    made = build(out, only, preview)
    if not only:
        publish(out, made)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
