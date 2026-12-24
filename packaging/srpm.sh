#!/usr/bin/env bash
# Makes the COPR source RPM: the tagged tree plus its vendored crates, and the spec.
# Usage: packaging/srpm.sh VERSION OUTDIR   (run at the repo root, on the tag; needs cargo and rpmbuild)
set -euo pipefail
v=$1 out=$2
top=$(mktemp -d)
mkdir -p "$top"/{SOURCES,SPECS,src}
git archive --prefix="plisp-$v/" HEAD | tar x -C "$top/src"
(cd "$top/src/plisp-$v" && cargo vendor --locked --versioned-dirs vendor >/dev/null)
# The notices of the crates inside the binary go in the package (the licences ask for it). No file, no SRPM.
python3 -I tools/third_party_licences.py --preset plisp-cli --target x86_64-unknown-linux-gnu write "$top/src/plisp-$v/THIRD-PARTY-LICENSES.txt"
tar czf "$top/SOURCES/plisp-$v.tar.gz" -C "$top/src" "plisp-$v"
sed "s/@VERSION@/$v/" packaging/rpm/plisp.spec > "$top/SPECS/plisp.spec"
rpmbuild -bs --define "_topdir $top" "$top/SPECS/plisp.spec"
mkdir -p "$out"
cp "$top"/SRPMS/*.src.rpm "$out/"
rm -rf "$top"
