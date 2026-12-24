#!/bin/sh
# Flash one UF2 to the one RP2350 BOOTSEL board whose USB serial equals <chip>. No picotool, no `-f`.
#   bench-flash-uf2.sh <chip> <file.uf2>
# Prints `chipid: <chip>` on success. Exits 1 and writes nothing to any board when the id is not a
# plain hex id, the file is missing, the board is gone or swapped, or no serial port appears.
# SYSFS, SYSBLOCK, SYSTTY, MOUNTS, BOOTDIR, DEVDIR, MOUNTCMD and UNIT_LINK override the real paths for the tests.
SYSFS="${SYSFS:-/sys/bus/usb/devices}"
SYSBLOCK="${SYSBLOCK:-/sys/class/block}"
MOUNTS="${MOUNTS:-/proc/mounts}"
UNIT_LINK="${UNIT_LINK:-/run/plisp-rig/unit}"
SYSTTY="${SYSTTY:-/sys/class/tty}"
WAIT="${WAIT:-20}"
BOOTDIR="${BOOTDIR:-/run/plisp-rig/boot}"
DEVDIR="${DEVDIR:-/dev}"
MOUNTCMD="${MOUNTCMD:-mount -t vfat -o rw,sync}"
chip="$1"; uf2="$2"
rm -f "$UNIT_LINK"
case "$chip" in ''|*[!0-9A-Fa-f]*) echo "bad chip id" >&2; exit 1;; esac
[ "${#chip}" = 16 ] || { echo "chip id is 16 hex digits" >&2; exit 1; }
[ -r "$uf2" ] || { echo "no image $uf2" >&2; exit 1; }
# Refuse the old RP2350-E10 form before touching any board: the lead block (absolute family
# 0xe48bff57) numbered into the file (block 0 of n, then block 1 of n). The boot ROM never sees the
# last block of a drive copy of that and never reboots. picotool's form is block 0 of 2, then 0 of n-1.
if [ "$(wc -c < "$uf2")" -ge 1024 ]; then
  w() { od -An -tu4 -v -j "$1" -N4 "$uf2" | tr -d ' '; }
  blocks=$(( $(wc -c < "$uf2") / 512 ))
  if [ "$(w 28)" = 3834380119 ] && [ "$(w 20)" = 0 ] && [ "$(w 24)" = "$blocks" ] \
     && [ "$(w 532)" = 1 ] && [ "$(w 536)" = "$blocks" ]; then
    echo "old E10 form: the lead block is numbered into the image; rebuild with picotool elf2uf2" >&2; exit 1
  fi
fi
# The board's id, read again from sysfs: exactly one 2e8a:000f device, and it is <chip>.
id_now() {
  n=0; got=""
  for d in "$SYSFS"/*; do
    [ -r "$d/idVendor" ] && [ -r "$d/idProduct" ] || continue
    [ "$(cat "$d/idVendor")" = "2e8a" ] && [ "$(cat "$d/idProduct")" = "000f" ] || continue
    n=$((n + 1)); got="$(tr -d ' \r\n' < "$d/serial" 2>/dev/null)"
  done
  [ "$n" -eq 1 ] && echo "$got"
}
[ "$(id_now)" = "$chip" ] || { echo "board is not $chip" >&2; exit 1; }
# Its drive: the one mounted block device whose USB parent is a 2e8a:000f device with serial <chip>
# (never chosen by volume name: RP2040 and RP2350 label theirs differently, and names can repeat).
drives() {
  while read -r dev mnt rest; do
    case "$dev" in /dev/*) ;; *) continue;; esac
    link="$SYSBLOCK/${dev#/dev/}"
    [ -e "$link" ] || continue
    p="$(readlink -f "$link")"
    while [ -n "$p" ] && [ "$p" != "/" ] && [ "$p" != "." ]; do
      if [ -r "$p/idVendor" ] && [ -r "$p/idProduct" ]; then
        if [ "$(cat "$p/idVendor")" = "2e8a" ] && [ "$(cat "$p/idProduct")" = "000f" ] &&
           [ "$(tr -d ' \r\n' < "$p/serial" 2>/dev/null)" = "$chip" ]; then
          printf '%s\n' "$mnt" | sed 's/\\040/ /g'
        fi
        break
      fi
      p="$(dirname "$p")"
    done
  done < "$MOUNTS"
}
drive="$(drives)"
# No automounter on the rig image: when this board's drive is not mounted, mount it ourselves. The
# device is chosen the same way (its USB parent has serial <chip>), never by volume label.
if [ -z "$drive" ]; then
  for link in "$SYSBLOCK"/*; do
    p="$(readlink -f "$link")"
    while [ -n "$p" ] && [ "$p" != "/" ] && [ "$p" != "." ]; do
      if [ -r "$p/idVendor" ] && [ -r "$p/idProduct" ]; then
        if [ "$(cat "$p/idVendor")" = "2e8a" ] && [ "$(cat "$p/idProduct")" = "000f" ] &&
           [ "$(tr -d ' \r\n' < "$p/serial" 2>/dev/null)" = "$chip" ]; then
          mkdir -p "$BOOTDIR" && $MOUNTCMD "$DEVDIR/$(basename "$link")" "$BOOTDIR" 2>/dev/null && break 2
        fi
        break
      fi
      p="$(dirname "$p")"
    done
  done
  drive="$(drives)"
fi
[ "$(printf '%s\n' "$drive" | grep -c .)" = 1 ] || { echo "no single boot drive for $chip" >&2; exit 1; }
[ "$(id_now)" = "$chip" ] || { echo "board changed before the copy" >&2; exit 1; }
[ -d "$drive" ] || { echo "drive gone" >&2; exit 1; }
# Refuse if anything else is mounted on the same folder: the copy would go to the top mount.
[ "$(awk -v m="$drive" '{gsub(/\\040/," ",$2)} $2==m' "$MOUNTS" | grep -c .)" = 1 ] || { echo "mount point used twice" >&2; exit 1; }
if ! { cp "$uf2" "$drive/" && sync; }; then
  [ "$drive" = "$BOOTDIR" ] && umount -l "$BOOTDIR" 2>/dev/null
  echo "copy failed" >&2; exit 1
fi
# The board reboots into the new image and the drive goes away: let go of the mount.
[ "$drive" = "$BOOTDIR" ] && umount -l "$BOOTDIR" 2>/dev/null
# Wait for the board's serial port, then bind `unit` to it. No udev on the rig image, so there is no
# /dev/serial/by-id: find the tty whose USB parent has serial <chip>, and link /dev/<tty>.
i=0
while [ "$i" -lt "$WAIT" ]; do
  for t in "$SYSTTY"/ttyACM*; do
    [ -e "$t" ] || continue
    p="$(readlink -f "$t")"
    while [ -n "$p" ] && [ "$p" != "/" ] && [ "$p" != "." ]; do
      if [ -r "$p/idVendor" ]; then
        if [ "$(tr -d ' \r\n' < "$p/serial" 2>/dev/null)" = "$chip" ]; then
          mkdir -p "$(dirname "$UNIT_LINK")" && ln -s "$DEVDIR/$(basename "$t")" "$UNIT_LINK" && { echo "chipid: $chip"; exit 0; }
        fi
        break
      fi
      p="$(dirname "$p")"
    done
  done
  i=$((i + 1)); sleep 1
done
echo "no serial port for $chip" >&2
exit 1
