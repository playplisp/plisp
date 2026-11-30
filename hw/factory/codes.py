"""The rigs' error codes (codes.toml): the check, and the tables the factory pack prints.

    python hw/factory/codes.py --check      # the gate: every code is well formed
    python hw/factory/codes.py              # print the table (English)

build.py imports table() to fill a source's {{codes ...}} line: {{codes all}}, {{codes top}}, {{codes S1}} and so on.
"""

import re
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
FORM = re.compile(r"^([A-Z])([0-4])-(\d\d)$")
STATION = {"0": ("任意工位", "Any station"), "1": ("S1 针床", "S1 bed of nails"), "2": ("S2 开放产品", "S2 open unit"),
           "3": ("S3 成品", "S3 finished unit"), "4": ("来料检测仪", "Parts tester")}
HEAD = {"code": ("代码", "Code"), "what": ("含义", "What it means"), "do": ("操作", "What you do"),
        "fix": ("维修提示", "Repair hint")}


def load() -> dict:
    return tomllib.loads((HERE / "codes.toml").read_text())


def errors(t: dict) -> list[str]:
    err = []
    for c, v in t["code"].items():
        m = FORM.match(c)
        if not m:
            err.append(f"{c}: not the form P1-03 (letter, station 0-4, two digits)")
            continue
        if m.group(1) not in t["letters"]:
            err.append(f"{c}: letter {m.group(1)} is not in [letters]")
        if v.get("action") not in t["actions"]:
            err.append(f"{c}: action must be one of {', '.join(t['actions'])}")
        for k in ("zh", "en"):
            if not v.get(k):
                err.append(f"{c}: no {k} text")
        if not (isinstance(v.get("fix"), list) and len(v["fix"]) == 2 and all(v["fix"])):
            err.append(f"{c}: fix must be [English, Chinese]")
        if m.group(1) == "X" and v.get("action") not in ("again", "call"):
            err.append(f"{c}: an X code is the station's fault, so its action is again or call, never retry or ng")
        if m.group(1) != "X" and v.get("action") == "again":
            err.append(f"{c}: again is only for X codes (the station's fault)")
    seen = {}
    for c in t["code"]:
        m = FORM.match(c)
        if m and (m.group(2), m.group(3)) in seen:
            err.append(f"{c}: number {m.group(3)} at station {m.group(2)} is taken by {seen[m.group(2), m.group(3)]}")
        elif m:
            seen[m.group(2), m.group(3)] = c
    top = [c for c, v in t["code"].items() if v.get("top")]
    if not 8 <= len(top) <= 20:
        err.append(f"{len(top)} codes are top = true; the cheat sheet holds 8 to 20")
    return err


def rows(t: dict, which: str) -> list:
    out = []
    for c, v in t["code"].items():
        st = c[1]
        if which == "finish":  # the finish steps on a bare run: S3's codes that are not for a shell
            if st == "3" and not v.get("shelled"):
                out.append((c, v))
        elif which == "all" or (which == "top" and v.get("top")) or which == {"0": "any", "1": "S1", "2": "S2", "3": "S3",
                                                                            "4": "PT"}[st]:
            out.append((c, v))
    return out


def table(which: str, lang: str, fix: bool = True) -> str:
    """A pipe table for a Markdown source. lang: 'en' or 'zh-Hans'."""
    t = load()
    i = 1 if lang == "en" else 0
    cols = ["code", "what", "do"] + (["fix"] if fix else [])
    lines = ["| " + " | ".join(HEAD[k][i] for k in cols) + " |", "|" + "---|" * len(cols)]
    for c, v in rows(t, which):
        what = v["en"] if i else (v["zh"] if fix else f'{v["zh"]}<br>{v["en"]}')  # the short Chinese table carries English too
        act = t["actions"][v["action"]][i] if (i or fix) else f'{t["actions"][v["action"]][0]}<br>{t["actions"][v["action"]][1].split(":")[0].split(".")[0]}'
        cells = [f"**{c}**", what, act]
        if fix:
            cells.append(v["fix"][0] if i else v["fix"][1])
        lines.append("| " + " | ".join(x.replace("|", "/") for x in cells) + " |")
    return "\n".join(lines)


def main(args: list[str]) -> int:
    t = load()
    err = errors(t)
    for e in err:
        print(f"codes.py: {e}")
    if "--check" in args:
        if not err:
            print(f"codes.py: {len(t['code'])} codes, {sum(1 for v in t['code'].values() if v.get('top'))} on the "
                  "cheat sheet")
        return 1 if err else 0
    print(table("all", "en"))
    return 1 if err else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
