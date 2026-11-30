# The factory pack

The papers that go to the factory with the kit: the hand assembly steps, the cosmetic standard and the outgoing
inspection (OQC) guide, for the first run of the p'lisp calc (U-CALC-CS, no shell). Design:
`docs/design/factory-test.md` §14, §17, §18, §19. Owner: WS-FK.

**The Markdown files are the source of truth.** The PDFs are built from them, and are never edited or committed. Each deploy of playplisp.com builds them from `main` and serves them at `/kit/<book>.zh-en.pdf` and
`/kit/<book>.en.pdf` (`web.yml`; the maintainer, 2026-11-29: "Built at each deploy"), for the How to Clone page's kit links.

| Path | What |
|---|---|
| `src/en/*.md`, `src/zh-Hans/*.md` | The words, one file per chapter, in English and Simplified Chinese. Same file names, same blocks |
| `books.toml` | Which chapters make which book: the full kit, the assembler's, the inspector's, and one per function |
| `scenes.toml` | Every picture: camera, exploded parts, and the defect it shows |
| `scene.py` | The Blender scene (bamboo desk, a green gridded ESD bench mat, the unit), built from calc.scad and the board's data |
| `parts.scad` | calc.scad's bare unit, one piece at a time, for `scene.py` |
| `render.py` | Renders the scenes: Eevee previews first, Cycles finals after sign-off |
| `build.py`, `blocks.lua` | Markdown → HTML (pandoc) → PDF (Chromium); `--check` lints the sources |
| `renders/` | The final renders (committed) and `manifest.json` (the hash of what each was made from) |

## Edit the words

Write in [Pandoc Markdown](https://pandoc.org/MANUAL.html#pandocs-markdown). Everything sits in a block (a fenced div)
with an id:

```markdown
::: {.text #trays}
## The trays at every bench
Prose, lists and tables.
:::

::: {.step #h3 scene=h3-speaker}
## H3 · Speaker
1. The steps. The picture goes on the left, these words on the right.

**Check:** what the operator looks at before the next step.
:::

:::: {.criterion #cell class=2 zone=A}
## Cell position

::: {.limit}
A number with its unit: at most 0.5 mm off and 1° turned.
:::

::: {.target scene=cell-target}
What we want.
:::

::: {.acceptable scene=cell-acceptable}
Not perfect, inside the limit: ship it, and count it.
:::

::: {.defect scene=cell-defect}
Outside the limit: reject.
:::
::::
```

The rules, which `build.py --check` (and the hw gate) enforce:

1. Every English file has a Chinese twin with the **same blocks, ids and scenes, in the same order**. Change both in
   the same commit. Machine-translated Chinese is marked for a native reader's check before the pilot.
2. Every criterion holds `.limit`, `.target`, `.acceptable`, `.defect`, in that order. Each picture has a scene. The
   limit has a measurable number with a unit. The criterion names its class (`class=2`: IPC-A-610's product class,
   the structure we follow without copying its text) and zone (`zone=A|B|C`, factory-test.md §18).
3. Every scene in `scenes.toml` is used, and every scene a source uses exists.

## Make the pictures and the PDFs

```sh
cd hw/factory/pack
npm ci                                   # the Chinese font (Noto Sans SC, OFL)
pip install bpy==5.2.5                   # Blender as a Python module (or put blender on PATH)
export PACK_BPY=$(which python)          # the Python that has bpy

python render.py --preview               # 1. Eevee previews -> renders/preview/ (minutes)
python build.py --preview                # 2. PDFs from the previews -> out/; the maintainer signs these off
python render.py                         # 3. after sign-off: Cycles finals -> renders/ (an hour or so), commit them
python build.py                          # 4. the PDFs -> out/: <book>.zh-en.pdf and <book>.en.pdf
python build.py --check                  # the lint; render.py --check says whether renders/ is current
```

Each book is built twice: Chinese with English under it (for the factory), and English only (for review).
Needs pandoc 3, OpenSCAD 2021 or later, and Chromium (Playwright's is found by itself; else `CHROME=`).

## The pictures

Renders, not photos: they come from the design, so they change when the design does, and `render.py --check` fails
when one is stale. Defects are modelled (a tilted switch, a misplaced cell, a lead out of its path, dust, a scratch,
an ink smudge, flux) and drawn a little larger than life, so that they show on paper. After the pilot, photos of the
signed limit samples replace the renders where texture decides the call.
