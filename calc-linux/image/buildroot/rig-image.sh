#!/bin/sh
# One command: build the rig's QEMU image from this repo, boot it, run one unit to PASS, print hashes.
#
#   calc-linux/image/buildroot/rig-image.sh [out-dir]      # default out/rig-image
#
# Eval 9 (rig images rebuild from the repo and boot clean): exit 0 = built, booted, station self-check
# passed. The last lines are the SHA-256 of the files that make the image; repro-check.sh compares them.
set -eu
HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="$(realpath -m "${1:-out/rig-image}")"
"$HERE/build.sh" qemu "$OUT"
"$HERE/qemu-boot-test.sh" "$OUT/build/images" "${LIMIT:-10}" > "$OUT/boot.log" 2>&1 || { tail -n 40 "$OUT/boot.log"; echo "rig-image: boot test failed" >&2; exit 1; }
tail -n 3 "$OUT/boot.log"
( cd "$OUT/build/images" && sha256sum Image rootfs.ext4 | tee "$OUT/SHA256SUMS.images" )
