#!/bin/sh
# Boot the QEMU image and check the station comes up: the first frame within LIMIT seconds of the
# kernel starting, one unit run to PASS on the fakes, and its logs exported.
#
#   calc-linux/image/buildroot/qemu-boot-test.sh out/qemu/build/images [LIMIT]
set -eu
IMG="${1:?usage: qemu-boot-test.sh <images-dir> [limit-seconds]}"
LIMIT="${2:-10}"
LOG="$(mktemp)"
START="$(date +%s.%N)"
timeout 180 qemu-system-aarch64 -M virt -cpu cortex-a76 -smp 4 -m 1024 -nographic -no-reboot \
  -kernel "$IMG/Image" \
  -drive file="$IMG/rootfs.ext4",if=none,format=raw,id=hd0,readonly=on -device virtio-blk-device,drive=hd0 \
  -append "root=/dev/vda rootwait ro console=ttyAMA0 quiet plisp.test" | tee "$LOG" || true
END="$(date +%s.%N)"

AT="$(sed -n 's/.*plisp-rig: first frame at \([0-9.]*\) s.*/\1/p' "$LOG" | head -1)"
WALL="$(echo "$END - $START" | bc)"
echo "qemu-boot-test: first frame at ${AT:-none} s after the kernel started; whole run ${WALL} s"
[ -n "$AT" ] || { echo "qemu-boot-test: the station never drew" >&2; exit 1; }
grep -q 'boot test done, status 0' "$LOG" || { echo "qemu-boot-test: the station failed" >&2; exit 1; }
grep -q 'cha_siu_bao' "$LOG" || { echo "qemu-boot-test: no logs exported" >&2; exit 1; }
awk -v a="$AT" -v l="$LIMIT" 'BEGIN { exit !(a <= l) }' || { echo "qemu-boot-test: over ${LIMIT} s" >&2; exit 1; }
echo "qemu-boot-test: ok"
