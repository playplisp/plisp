#!/usr/bin/env python3
"""The budget of a picture, from the log of the `profile` image (src/profile.rs) and its ELF file.

    python3 -I calc-fw-rp2350/profile.py <log> <elf> [out.json]

Prints, per app: turns a second (a turn is one step of the game; a turn that changes nothing on the
screen sends no picture, and that is not a missed one), the time of each part of an average turn and of
the worst one, what the processor did in that time, and the p'lisp functions that took the most.
Needs llvm-symbolizer (or addr2line -f -i) on PATH.
"""
import bisect
import collections
import json
import re
import subprocess
import sys

BUDGET_MS = 50.0
APP, DRAW, REST, SAME = 1, 2, 3, 4

# The first frame that matches decides, from the innermost inlined function outwards.
GROUPS = [
    ("sound", r"calc-audio/|src/sound\.rs|pio_programs/i2s"),
    ("usb", r"embassy-usb|embassy-rp[^/]*/src/usb|src/usb\.rs"),
    ("keys", r"src/keys\.rs|keytest\.rs|rowpin\.rs"),
    ("waiting for the screen", r"src/panel_dma\.rs"),
    ("memory", r"embedded-alloc|linked_list_allocator|rlsf|calc-core/src/mem\.rs|liballoc/raw_vec|alloc/src/alloc\.rs"),
    ("drawing", r"calc-device/src/|embedded-graphics|src/framebuf\.rs|src/ls027\.rs|src/frankenplisp\.rs"),
    ("reading the draw list", r"calc-core/src/(clojure_app|view|motion)\.rs"),
    ("built-in functions", r"calc-core/src/(corelib|forms)/|calc-core/src/(numbers|seq|value|lazy|hashidx|destructure|native|printer|regex)\.rs"),
    ("running p'lisp", r"calc-core/src/(vm|vm_code|eval|env|ns|prof)\.rs"),
    ("app shell", r"calc-core/src/"),
    ("profiler", r"src/profile\.rs"),
    ("idle", r"embassy-executor|embassy-time|embassy-rp[^/]*/src/time_driver|cortex-m[^/]*/src/asm"),
    ("main loop", r"calc-fw-rp2350/src/"),
]
GROUPS = [(n, re.compile(p)) for n, p in GROUPS]
GENERIC = re.compile(r"/library/|/rustc/|compiler_builtins|atomic|critical-section|portable")


def read_profiles(path):
    out, cur = [], None
    for raw in open(path, "rb").read().decode("latin1").splitlines():
        m = re.match(r"\[[\d.]+\] (PROF|PF|PS|PEND)\b ?(.*)", raw)
        if not m:
            continue
        kind, rest = m.groups()
        if kind == "PROF":
            app, _, all_, _, room, _, period = rest.split()
            cur = dict(app=app, all=int(all_), room=int(room), period=int(period), names={0: ""}, words=[])
        elif cur is None:
            continue
        elif kind == "PF":
            n, name = rest.split(" ", 1)
            cur["names"][int(n)] = name
        elif kind == "PS":
            cur["words"] += [int(rest[i : i + 8], 16) for i in range(0, len(rest) - 7, 8)]
        else:
            if len(cur["words"]) != min(cur["all"], cur["room"]):
                print(f"!! {cur['app']}: {len(cur['words'])} of {cur['all']} words arrived", file=sys.stderr)
            out.append(cur)
            cur = None
    return out


def symbolize(elf, pcs):
    pcs = sorted(pcs)
    text = "".join(f"0x{pc:x}\n" for pc in pcs)
    cmd = ["llvm-symbolizer", f"--obj={elf}", "--inlines", "--demangle", "--output-style=GNU", "--functions=linkage"]
    r = subprocess.run(cmd, input=text, capture_output=True, text=True, check=True).stdout
    frames = {}
    blocks = r.strip().split("\n\n") if "\n\n" in r else None
    if blocks is None or len(blocks) != len(pcs):
        # GNU style has no separator: ask with addresses shown.
        r = subprocess.run(cmd + ["--addresses"], input=text, capture_output=True, text=True, check=True).stdout
        blocks = re.split(r"(?m)^0x[0-9a-f]+\n", r)[1:]
    for pc, b in zip(pcs, blocks):
        lines = [l for l in b.strip().splitlines() if l]
        frames[pc] = list(zip(lines[0::2], lines[1::2]))
    return frames


def group(frames, region):
    if region == 0:
        return "copying memory"  # the ROM: memcpy and memset
    for fn, where in frames:
        if re.search(r"memcpy|memmove|memset|memcmp|__aeabi_mem", fn):
            return "copying memory"
        if GENERIC.search(where):
            # Dropping a value counts as memory work, wherever it is asked for.
            if re.search(r"drop_in_place|Drop", fn):
                return "memory"
            continue
        for name, pat in GROUPS:
            if pat.search(where):
                return name
    fn = frames[0][0] if frames else ""
    if re.search(r"drop_glue|drop_in_place", fn):
        return "memory"
    if re.search(r"div|mod", fn) and re.search(r"compiler_builtins|aeabi|divmod", fn):
        return "built-in functions"  # 64-bit division, for quot, mod and rem
    if any("flatten::Flatten" in f for f, _ in frames):
        return "drawing"
    return "other"


def analyse(p, elf):
    period = p["period"] / 1000
    items, parts, last = [], [], None
    # Marks carry the time; samples lie between them, `period` apart.
    for w in p["words"]:
        if w >> 30 == 3:
            part, us = w >> 26 & 15, w & 0x3FFFFFF
            if last is not None and us < last:
                us += 1 << 26
            last = us
            parts.append((us / 1000, part))
        else:
            items.append((len(parts), w))
    pcs = {pc_of(w) for _, w in items}
    frames = symbolize(elf, pcs)
    # Turns: from each `App` mark to the next.
    starts = [i for i, (_, part) in enumerate(parts) if part == APP]
    pictures = []
    for a, b in zip(starts, starts[1:]):
        t = collections.Counter()
        for k in range(a, b):
            t[parts[k][1]] += parts[k + 1][0] - parts[k][0]
        pictures.append(dict(a=a, b=b, ms=parts[b][0] - parts[a][0], app=t[APP], draw=t[DRAW], rest=t[REST] + t[SAME],
                             sent=any(parts[k][1] == REST for k in range(a, b))))
    lo, hi = (starts[0], starts[-1]) if starts else (0, 0)
    n = max(len(pictures), 1)
    in_app, by_fn, by_fn_kind, whole, native = (collections.Counter() for _ in range(5))
    by_part = collections.defaultdict(collections.Counter)
    where = [k for k, _ in items]
    for at, w in items:
        if not lo < at <= hi:
            continue
        pc, region, f = pc_of(w), w >> 30, w & 255
        g = group(frames.get(pc, []), region)
        whole[g] += 1
        by_part[{1: "app", 2: "draw"}.get(parts[at - 1][1], "rest")][g] += 1
        if parts[at - 1][1] == APP and g not in ("sound", "usb", "keys", "profiler"):
            in_app[g] += 1
            name = p["names"].get(f, "?") or "(no p'lisp function)"
            by_fn[name] += 1
            by_fn_kind[name, g] += 1
        fr = [x for x in frames.get(pc, []) if not GENERIC.search(x[1])]
        native[(fr or frames.get(pc) or [("?", "?")])[0]] += 1
    per = lambda c: {k: round(v * period / n, 2) for k, v in c.most_common()}
    worst = max(pictures, key=lambda q: q["ms"], default=None)
    if worst:
        a, b = bisect.bisect_right(where, worst["a"]), bisect.bisect_right(where, worst["b"])
        does = collections.Counter(group(frames.get(pc_of(w), []), w >> 30) for _, w in items[a:b])
        fns = collections.Counter(p["names"].get(w & 255, "?") or "(none)" for k, w in items[a:b] if parts[k - 1][1] == APP)
        worst = {k: round(worst[k], 1) for k in ("ms", "app", "draw", "rest")} | {
            "whole": {k: round(v * period, 1) for k, v in does.most_common()},
            "functions": {k: round(v * period, 1) for k, v in fns.most_common(4)}}
    span = parts[hi][0] - parts[lo][0] if starts else 1
    avg = lambda k: round(sum(q[k] for q in pictures) / n, 2)
    ms = sorted(q["ms"] for q in pictures)
    return dict(app=p["app"], turns=len(pictures), sent=sum(q["sent"] for q in pictures), per_second=round(1000 * len(pictures) / span, 1),
                over_budget=sum(m > BUDGET_MS + 2.5 for m in ms), median=round(ms[len(ms) // 2], 1) if ms else 0,
                average={k: avg(k) for k in ("ms", "app", "draw", "rest")}, worst=worst, whole=per(whole),
                parts={k: per(v) for k, v in by_part.items()}, in_app=per(in_app), functions=per(by_fn),
                function_kinds={f"{f}|{g}": round(v * period / n, 2) for (f, g), v in by_fn_kind.most_common(60)},
                native=[[round(v * period / n, 2), *k] for k, v in native.most_common(45)],
                samples=sum(whole.values()), lost=max(0, p["all"] - p["room"]))


def pc_of(w):
    return {0: 0, 1: 0x10000000, 2: 0x20000000}[w >> 30] + ((w >> 8 & 0x3FFFFF) << 1)


def main():
    log, elf = sys.argv[1:3]
    out = [analyse(p, elf) for p in read_profiles(log)]
    if len(sys.argv) > 3:
        json.dump(out, open(sys.argv[3], "w"), indent=1)
    for r in out:
        a = r["average"]
        print(f"\n{r['app']}: {r['per_second']} turns/s; {r['sent']} of {r['turns']} changed the picture; {r['over_budget']} late; average {a['ms']} ms = app {a['app']} + draw {a['draw']} "
              f"+ rest {a['rest']}; worst {r['worst']}; {r['samples']} samples, {r['lost']} lost")
        print("  whole picture:", r["whole"])
        for part, g in r["parts"].items():
            print(f"  in {part}:", dict(list(g.items())[:9]))
        print("  p'lisp functions:", dict(list(r["functions"].items())[:12]))
        for ms, fn, where in r["native"][:14]:
            print(f"    {ms:6.2f} ms {fn[:90]}  {where.split('/')[-1]}")


if __name__ == "__main__":
    main()
