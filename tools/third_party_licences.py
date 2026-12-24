#!/usr/bin/env python3
"""third_party_licences.py: licence texts of the crates linked into the calculator firmware.

The licences of the Rust crates in the firmware (MIT, Apache-2.0, BSD, ...) require their notice to
travel with the binary. Many crates leave their licence file out of the published package, so the
text is taken from the upstream repository at the exact commit the package was built from
(`.cargo_vcs_info.json` in the package). Texts are committed under docs/third-party/ so a build
needs no network.

  python3 tools/third_party_licences.py [--preset P] [--target T] fetch   download the missing texts into docs/third-party/
  python3 tools/third_party_licences.py [--preset P] [--target T] write OUT   write the notices file to OUT
  python3 tools/third_party_licences.py [--preset P] [--target T] check   exit 1 if a linked crate has no text

Presets: firmware (calc-fw-rp2350, thumbv8m, the default), plisp-cli (the `plisp` command, features
sim, the host target unless --target is given), plisp-wasm (the npm package, wasm32).

Every mode fails (exit 1) when a linked crate has neither a notice file in its package nor a
committed text. Our own crates (no registry source) are covered by the p'lisp texts.
"""
import json, os, re, shutil, subprocess, sys, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VENDOR = ROOT / "docs" / "third-party"
TARGET = "thumbv8m.main-none-eabihf"
PREFIXES = ("LICENSE", "LICENCE", "NOTICE", "COPYING", "UNLICENSE")
GUESS = ["LICENSE-MIT", "LICENSE-APACHE", "LICENSE", "LICENSE.md", "LICENSE.txt", "LICENSE-0BSD",
         "LICENSE-BSD3", "COPYING", "LICENCE.md", "NOTICE", "LICENSE-MIT.md", "LICENSE-MIT.txt",
         "LICENSE-APACHE.md", "LICENSE-APACHE.txt", "LICENSE-ZLIB", "LICENSE-ZLIB.md", "LICENSE-ZLIB.txt"]


PRESETS = {
    "firmware": ("calc-fw-rp2350", ["unbranded"], TARGET, "firmware"),
    "plisp-cli": ("plisp-cli", ["sim"], None, "plisp command"),
    "plisp-wasm": ("plisp-wasm", [], "wasm32-unknown-unknown", "npm package"),
}


def linked(package, features, target):
    """The packages in the normal-dependency closure of `package`, from `cargo metadata`."""
    cmd = ["cargo", "metadata", "--format-version", "1", "--manifest-path", str(ROOT / "Cargo.toml"),
           "--locked"]
    if target:
        cmd += ["--filter-platform", target]
    else:
        cmd += ["--filter-platform", subprocess.check_output(["rustc", "-vV"], text=True)
                .split("host: ")[1].split()[0]]
    for f in features:
        cmd += ["--features", f]
    m = json.loads(subprocess.check_output(cmd))
    pk = {p["id"]: p for p in m["packages"]}
    nodes = {n["id"]: n for n in m["resolve"]["nodes"]}
    start = next(i for i, p in pk.items() if p["name"] == package)
    seen, todo = set(), [start]
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((pk[i] for i in seen if pk[i]["source"]), key=lambda p: (p["name"], p["version"]))


# A file counts as a licence text only if it says so in the licences' own words. A file that only links
# to a licence, is empty or is source code does not count (the fonts' and objc2's files were like that).
MARKERS = ("permission is hereby granted", "apache license", "redistribution and use", "permission to use, copy",
           "mozilla public license", "blue oak model license", "the software is provided", "sil open font license",
           "ubuntu font licence", "boost software license", "this is free and unencumbered", "creative commons",
           "permission is granted", "community data license agreement")
SKIP_EXT = {".rs", ".toml", ".json", ".py", ".c", ".h", ".s", ".ttf", ".wasm"}
# Files the name rule misses: a crate that bundles other works (fonts) with their own licences.
EXTRA_FILES = {
    "epaint_default_fonts": ["fonts/Hack-Regular.txt", "fonts/egui-icons.txt"],
}
NAME_WORDS = PREFIXES + ("OFL", "UFL")


def is_text(path):
    if path.name == "README-LICENSE.txt":  # parse_int: the project's own README text, see INLINE
        return True
    if path.suffix.lower() in SKIP_EXT:
        return False
    return valid(read(path))


def valid(text):
    t = text.lower()
    return len(t) > 300 and any(m in t for m in MARKERS)


def package_files(p):
    d = Path(p["manifest_path"]).parent
    out = []
    for dp, dn, fn in os.walk(d):
        if Path(dp).relative_to(d).parts.__len__() > 2:
            dn[:] = []
        out += [Path(dp) / f for f in fn
                if f.upper().startswith(NAME_WORDS) or "LICENSE" in f.upper() or "LICENCE" in f.upper()]
    out += [d / f for f in EXTRA_FILES.get(p["name"], []) if (d / f).exists()]
    return sorted(f for f in set(out) if is_text(f))


def vendored(p):
    d = VENDOR / f"{p['name']}-{p['version']}"
    return sorted(f for f in d.glob("*") if is_text(f)) if d.is_dir() else []


def read(path):
    return Path(path).read_text(encoding="utf-8", errors="replace")


def raw_url(repo, ref, path):
    """The raw-file URL of `path` in a GitHub or GitLab repository at `ref` (a commit id)."""
    m = re.match(r"https?://(github\.com|gitlab\.com)/([^/]+)/([^/#?]+)", repo)
    if not m:
        raise ValueError(f"unsupported repository host: {repo}")
    host, owner, name = m.group(1), m.group(2), m.group(3).removesuffix(".git")
    if host == "github.com":
        return f"https://raw.githubusercontent.com/{owner}/{name}/{ref}/{path}"
    return f"https://gitlab.com/{owner}/{name}/-/raw/{ref}/{path}"


def get(url):
    try:
        with urllib.request.urlopen(url, timeout=30) as r:
            return r.read().decode("utf-8", "replace")
    except Exception:
        return None


# Crates whose own repository has no licence file at the packaged commit. The text comes from the
# project that owns it, and the note says so. Check these when a version changes.
PICO_SDK = "https://raw.githubusercontent.com/raspberrypi/pico-sdk/2.1.1/LICENSE.TXT"
EXTRA = {
    # BSD-3-Clause, Copyright Raspberry Pi: the svd and boot2 sources carry the copyright line; the
    # text is the pico-sdk's.
    "rp-pac": [(PICO_SDK, "LICENSE-BSD3", "BSD-3-Clause text of raspberrypi/pico-sdk 2.1.1 (the SVD files are theirs; they say: Copyright (c) 2024 Raspberry Pi Ltd.)")],
    "rp2040-boot2": [(PICO_SDK, "LICENSE-BSD3", "BSD-3-Clause text of raspberrypi/pico-sdk 2.1.1 (the boot2 sources are theirs; they say: Copyright (c) 2019-2021 Raspberry Pi (Trading) Ltd.)")],
    # The package has no vcs info and the repo has no tags, so this is the default branch.
    "void": [("https://raw.githubusercontent.com/reem/rust-void/master/LICENSE-MIT", "LICENSE-MIT",
              "reem/rust-void default branch (no tag for 1.0.2); the crate declares MIT")],
}


MIT_TEXT = """MIT License

Copyright (c) {holder}

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""

# Crates with no licence file anywhere upstream: what the project itself says, kept verbatim.
INLINE = {
    "dispatch": ("LICENSE-MIT", "NO licence file in the package or in github.com/SSheldon/rust-dispatch. The crate declares MIT "
                 "and names Steven Sheldon as author in Cargo.toml. This is the standard MIT text with that name; "
                 "it is not the author's own file", MIT_TEXT.format(holder="Steven Sheldon")),
    "sha2-const-stable": ("LICENSE-MIT", "The package's LICENSE.md is EMPTY (0 bytes) and its repository github.com/saleemrashid/sha2-const is gone. "
                          "The crate declares MIT OR Apache-2.0 and names its author in Cargo.toml. This is the standard MIT text with that "
                          "name; it is not the author's own file", MIT_TEXT.format(holder="Cavey Cool, Magnetar Fields (the authors named in Cargo.toml), based on sha2-const by Saleem Rashid")),
    "parse_int": ("README-LICENSE.txt", "The project's README, section License (no licence files in gitlab.com/dns2utf8/parse_int)",
                  """## License

This work is distributed under the super-Rust quad-license:

[Apache-2.0]/[MIT]/[BSL-1.0]/[CC0-1.0]

This is equivalent to public domain in jurisdictions that allow it (CC0-1.0).
Otherwise it is compatible with the Rust license, plus the option of the
runtime-exception-containing BSL-1. This means that, outside of public domain
jurisdictions, the source must be distributed along with author attribution and
at least one of the licenses; but in binary form no attribution or license
distribution is required."""),
}


def fetch_extra(p):
    out = VENDOR / f"{p['name']}-{p['version']}"
    out.mkdir(parents=True, exist_ok=True)
    if p["name"] in INLINE:
        name, note, text = INLINE[p["name"]]
        (out / name).write_text(f"[{note}]\n\n{text}")
        return None
    for url, name, note in EXTRA[p["name"]]:
        t = get(url)
        if not t:
            return f"cannot fetch {url}"
        (out / name).write_text(f"[{note}: {url}]\n\n{t}")
    return None


def fetch_one(p):
    if p["name"] in EXTRA or p["name"] in INLINE:
        return fetch_extra(p)
    d = Path(p["manifest_path"]).parent
    vcs = d / ".cargo_vcs_info.json"
    repo = p.get("repository") or p.get("homepage")
    if not repo:
        return f"no repository for {p['name']} {p['version']}"
    sha, sub = None, ""
    if vcs.exists():
        info = json.loads(vcs.read_text())
        sha, sub = info["git"]["sha1"], info.get("path_in_vcs", "")
    # The packaged commit first. Some release commits were never pushed, so the default branch is
    # the second choice, and the file says so.
    v = p["version"]
    refs = ([(sha, "")] if sha else []) + [(t, " (release tag)") for t in (v, f"v{v}", f"{p['name']}-v{v}", f"{p['name']}-{v}")] \
        + [("HEAD", " (default branch: no packaged commit or tag found online)")]
    for ref, note in refs:
        got = {}
        for base in ([sub] if sub else []) + [""]:
            for name in GUESS:
                if name in got:
                    continue
                t = get(raw_url(repo, ref, f"{base}/{name}".lstrip("/")))
                if t and valid(t):
                    got[name] = (t, f"{repo} @ {ref}{note} : {f'{base}/{name}'.lstrip('/')}")
            if got:
                break  # the crate's own directory wins over the repository root
        if got:
            out = VENDOR / f"{p['name']}-{p['version']}"
            shutil.rmtree(out, ignore_errors=True)  # an old file that was only a link must not stay
            out.mkdir(parents=True, exist_ok=True)
            for name, (t, src) in got.items():
                (out / name).write_text(f"[taken from {src}]\n\n{t}")
            return None
    return f"no licence file found upstream for {p['name']} {p['version']} ({repo})"


def main(argv):
    preset, target = "firmware", None
    argv = list(argv)
    while argv and argv[0].startswith("--"):
        if argv[0] == "--preset":
            preset = argv[1]
        elif argv[0] == "--target":
            target = argv[1]
        else:
            print(__doc__); return 2
        del argv[:2]
    if preset not in PRESETS:
        print(__doc__); return 2
    package, features, ptarget, what = PRESETS[preset]
    mode = argv[0] if argv else ""
    pkgs = linked(package, features, target or ptarget)
    if mode == "fetch":
        bad = []
        for p in pkgs:
            if package_files(p) or vendored(p):
                continue
            try:
                err = fetch_one(p)
            except ValueError as e:
                err = str(e)
            if err:
                print("FAIL " + err)
            bad += [err] if err else []
        return 1 if bad else 0
    missing = [f"{p['name']} {p['version']}" for p in pkgs if not (package_files(p) or vendored(p))]
    if mode == "check":
        for m in missing:
            print("no licence text:", m)
        print(f"{len(pkgs)} linked crates, {len(missing)} without a licence text")
        return 1 if missing else 0
    if mode == "write" and len(argv) == 2:
        if missing:
            print("error: no licence text for: " + ", ".join(missing), file=sys.stderr)
            return 1
        w = open(argv[1], "w", encoding="utf-8")
        w.write(f"This {what} is built from p'lisp (MIT OR Apache-2.0).\n"
                f"Keep this file with every copy of the {what}. Both p'lisp licence texts follow, then\n"
                "the licence text of every third-party crate linked into it.\n")
        for name in ("LICENSE-MIT", "LICENSE-APACHE"):
            # The private repo keeps the public root files in the export overlay.
            src = ROOT / "tools/public-export/overlay" / name
            w.write(f"\n===== p'lisp {name} =====\n" + read(src if src.exists() else ROOT / name) + "\n")
        w.write("\n===== The Rust standard library (core, alloc, compiler_builtins) =====\n"
                "Source: https://github.com/rust-lang/rust\n"
                "MIT OR Apache-2.0, Copyright (c) The Rust Project Developers; the licence texts are the p'lisp MIT\n"
                "and Apache texts above, which are the same licences.\n")
        for p in pkgs:
            w.write(f"\n===== {p['name']} {p['version']} ({p.get('license') or 'see text'}) =====\n"
                    f"Source: {p.get('repository') or 'https://crates.io/crates/' + p['name']}\n")
            for f in package_files(p) or vendored(p):
                w.write(f"--- {f.name}\n" + read(f) + "\n")
        return 0
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
