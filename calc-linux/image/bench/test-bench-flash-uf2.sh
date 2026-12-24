#!/bin/sh
# Test for bench-flash-uf2.sh on a fake sysfs, block devices, mount table and serial folder.
here="$(cd "$(dirname "$0")" && pwd)"; t="$(mktemp -d)"; fail=0
A=E48BFF57BB2B6A2F; B=1CDAB5496D1FE657
mkdir -p "$t/sys" "$t/blk" "$t/tty"; echo img > "$t/a.uf2"; : > "$t/mounts"
# mk <usb dir> <pid> <serial> <block dev> <mount name>: a USB device with a drive below it.
mk() {
  d="$t/sys/$1"; mkdir -p "$d/host/blk/$4"; echo 2e8a > "$d/idVendor"; echo "$2" > "$d/idProduct"; echo "$3" > "$d/serial"
  ln -s "$d/host/blk/$4" "$t/blk/$4"; mkdir -p "$t/drive/$5"; printf '/dev/%s %s vfat rw 0 0\n' "$4" "$t/drive/$5" >> "$t/mounts"
}
# A mount stand-in: "mounts" the device by adding it to the fake mount table, as `mount` would.
cat > "$t/fakemount" <<'M'
#!/bin/sh
printf '%s %s vfat rw 0 0\n' "$1" "$2" >> "$MOUNTS"
M
chmod +x "$t/fakemount"
# The board after the flash: a running p'lisp device (not BOOTSEL) with a ttyACM port below it.
mkser() {
  rm -rf "$t/tty"/* "$t/sys/1-5"; d="$t/sys/1-5"; mkdir -p "$d/1-5:1.0/tty/ttyACM0"
  echo 1209 > "$d/idVendor"; echo 0001 > "$d/idProduct"; echo "$1" > "$d/serial"
  ln -s "$d/1-5:1.0/tty/ttyACM0" "$t/tty/ttyACM0"
}
run() { BOOTDIR="$t/boot" DEVDIR=/dev MOUNTCMD="$t/fakemount" SYSFS="$t/sys" SYSBLOCK="$t/blk" MOUNTS="$t/mounts" UNIT_LINK="$t/run/unit" SYSTTY="$t/tty" WAIT=1 sh "$here/bench-flash-uf2.sh" "$@"; }
chk() { n="$1"; want="$2"; shift 2; out="$(run "$@" 2>/dev/null)"; rc=$?; [ "$rc" = "$want" ] || { echo "FAIL $n: rc=$rc out=$out"; fail=1; }; }
none() { for f in "$t"/drive/*/a.uf2; do [ -e "$f" ] && { echo "FAIL $1: wrote $f"; fail=1; }; done; }
# uf2 <lead block_no> <lead num> <body block_no> <body num> <file>: an E10 lead block and one body block.
uf2() {
  python3 - "$@" <<'PY'
import struct, sys
ln, lc, bn, bc, path = int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
def blk(no, cnt, fam, addr):
    return struct.pack("<8I", 0x0A324655, 0x9E5D5157, 0x2000, addr, 256, no, cnt, fam) + bytes(476) + struct.pack("<I", 0x0AB16F30)
open(path, "wb").write(blk(ln, lc, 0xE48BFF57, 0x10FFFF00) + blk(bn, bc, 0xE48BFF59, 0x10000000))
PY
}
uf2 0 2 1 2 "$t/old.uf2"      # old form: lead 0 of 2, body 1 of 2
uf2 0 2 0 1 "$t/new.uf2"      # picotool form: lead 0 of 2, body 0 of 1
chk "no board" 1 $A "$t/a.uf2"
mk 1-2 000f $A sda1 RP2350
chk "other id named" 1 $B "$t/a.uf2"; none "other id"
chk "bad id" 1 '$(x)' "$t/a.uf2"
chk "short id" 1 E48B "$t/a.uf2"
chk "no image" 1 $A "$t/none.uf2"
chk "old counted E10 form is refused before any copy" 1 $A "$t/old.uf2"; none "old form"
[ -e "$t/drive/RP2350/old.uf2" ] && { echo "FAIL wrote the old form"; fail=1; }
chk "picotool form is copied (no serial port, so rc 1)" 1 $A "$t/new.uf2"
[ -e "$t/drive/RP2350/new.uf2" ] || { echo "FAIL did not copy the picotool form"; fail=1; }
rm -f "$t/drive/RP2350/new.uf2"
# the same folder mounted twice: refuse
printf '/dev/sdz9 %s vfat rw 0 0\n' "$t/drive/RP2350" >> "$t/mounts"
chk "mount point used twice" 1 $A "$t/a.uf2"; none "double mount"
sed -i '/sdz9/d' "$t/mounts"
mk 1-4 0003 AAAA1111BBBB2222 sdc1 RPI-RP2
chk "rp2040 present: the named board is written, the RP2040 never (no serial port, so rc 1)" 1 $A "$t/a.uf2"
cmp -s "$t/a.uf2" "$t/drive/RP2350/a.uf2" || { echo "FAIL named board not written"; fail=1; }
rm -f "$t/drive/RP2350/a.uf2"
[ -e "$t/drive/RPI-RP2/a.uf2" ] && { echo "FAIL wrote to the RP2040"; fail=1; }
rm -rf "$t/drive/RPI-RP2"; sed -i '/sdc1/d' "$t/mounts"; rm -rf "$t/sys/1-4" "$t/blk/sdc1"
mk 1-3 000f $B sdb1 RP2350
chk "two boards" 1 $A "$t/a.uf2"; none "two boards"
rm -rf "$t/sys/1-3" "$t/blk/sdb1"; sed -i '/sdb1/d' "$t/mounts"; rm -rf "$t/drive/RP2350b"
chk "copied but no serial port" 1 $A "$t/a.uf2"
[ -e "$t/run/unit" ] && { echo "FAIL unit linked with no port"; fail=1; }
mkser $B
chk "a port of another board is not ours" 1 $A "$t/a.uf2"
mkser $A
chk "flashed and bound" 0 $A "$t/a.uf2"
[ -L "$t/run/unit" ] && [ "$(readlink "$t/run/unit")" = "/dev/ttyACM0" ] || { echo "FAIL unit not bound"; fail=1; }
# Not mounted yet: the script mounts the named board's drive itself (by serial, not by label).
: > "$t/mounts"; rm -f "$t/run/unit"; mkser $A
chk "mounts the board it is told to" 0 $A "$t/a.uf2"
grep -q "^/dev/sda1 $t/boot " "$t/mounts" || { echo "FAIL did not mount the named board"; fail=1; }
rm -rf "$t"; [ "$fail" = 0 ] && echo ok
exit $fail
