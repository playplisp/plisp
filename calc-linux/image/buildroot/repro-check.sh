#!/bin/sh
# Reproducibility eval: build the QEMU image twice in two directories (delete the work dir first for a cold run) and compare hashes.
#
#   calc-linux/image/buildroot/repro-check.sh [work-dir]   # default out/repro
#
# Pass = Image and rootfs.ext4 hash the same in both builds. Fail = prints the differing files; run
# diffoscope on them. Both builds share one download cache, so the check is about the build, not the
# network. Known sources of difference are listed in docs/workstreams/WS-FK/rig-kit-spof.md (section
# "Image reproducibility").
set -eu
HERE="$(cd "$(dirname "$0")" && pwd)"
W="$(realpath -m "${1:-out/repro}")"
mkdir -p "$W/a" "$W/b" "$W/dl"
for x in a b; do
  # Same download cache; separate Buildroot trees and output dirs.
  mkdir -p "$W/$x"; [ -e "$W/$x/dl" ] || ln -s "$W/dl" "$W/$x/dl"
  LIMIT=30 "$HERE/rig-image.sh" "$W/$x" > "$W/$x.log" 2>&1 || { tail -n 40 "$W/$x.log"; echo "repro-check: build $x failed" >&2; exit 1; }
done
# Gate: the root tree's content hash (printed by build.sh) must match. Image hashes are reported too.
ta="$(grep -h rig-target-hash "$W/a.log" | head -1)"; tb="$(grep -h rig-target-hash "$W/b.log" | head -1)"
[ -n "$ta" ] && [ "$ta" = "$tb" ] || { echo "repro-check: root tree content differs ($ta vs $tb)" >&2; exit 1; }
echo "repro-check: root tree content identical: $ta"
if diff -u "$W/a/SHA256SUMS.images" "$W/b/SHA256SUMS.images"; then
  echo "repro-check: ok, two builds give the same hashes"; cat "$W/a/SHA256SUMS.images"
else
  echo "repro-check: tree is identical but image files differ (ext4 container); try: diffoscope $W/a/build/images/rootfs.ext4 $W/b/build/images/rootfs.ext4" >&2
  exit 2
fi
