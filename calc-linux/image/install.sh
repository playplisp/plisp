#!/bin/sh
# Turn a fresh Raspberry Pi OS Lite (arm64) on a CM5's eMMC into a p'lisp factory rig.
# Run once, as root, on the rig, from the image USB stick that ships with the kit:
#
#   sudo sh /media/usb/plisp-rig/install.sh S3
#
# The stick holds this folder: plisp-rig (the arm64 binary), station.clj, pins.edn, codes.toml
# (hw/factory/codes.toml, WS-FK's one source), otp-rows.json,
# images/F.uf2 and the files next to this script. Afterwards the rig boots straight into the station
# app, the root file system is read-only, and only /var/lib/plisp-rig (the logs) is written.
set -eu
ROLE="${1:?usage: install.sh S1|S2|S3|parts}"
HERE="$(cd "$(dirname "$0")" && pwd)"

# Linux tools the station leans on (CADR-0206, CADR-0215).
apt-get update
apt-get install -y --no-install-recommends picotool dosfstools mtools zip

install -m 0755 "$HERE/plisp-rig" /usr/local/bin/plisp-rig
install -d /etc/plisp-rig /var/lib/plisp-rig/images /var/lib/plisp-rig/bundles
install -m 0644 "$HERE/station.clj" "$HERE/pins.edn" "$HERE/codes.toml" /etc/plisp-rig/
[ -f "$HERE/otp-rows.json" ] && install -m 0644 "$HERE/otp-rows.json" /etc/plisp-rig/
install -m 0644 "$HERE"/images/*.uf2 /var/lib/plisp-rig/images/
# The S2 bench rig (WS-RT-25): its two USB scripts; the service runs `plisp-rig --bench`.
# bench-chip-id.sh is WS-FK's (hw/factory/station/); put it on the stick next to this script.
if [ -f "$HERE/bench-flash-uf2.sh" ] && [ -f "$HERE/bench-chip-id.sh" ]; then
  install -d /usr/local/lib/plisp-rig
  install -m 0755 "$HERE/bench-flash-uf2.sh" "$HERE/bench-chip-id.sh" /usr/local/lib/plisp-rig/
fi
echo "$ROLE" > /etc/plisp-rig/role
echo "ROLE=$ROLE" > /etc/plisp-rig/rig.env

install -m 0644 "$HERE/plisp-rig.service" "$HERE/plisp-rig-gadget.service" /etc/systemd/system/
systemctl enable plisp-rig.service plisp-rig-gadget.service
# No login prompt on the panel: the station app is the only thing on it.
systemctl disable getty@tty1.service || true

CONFIG=/boot/firmware/config.txt
grep -q 'plisp-rig' "$CONFIG" || {
  echo '# plisp-rig' >> "$CONFIG"
  grep -v '^#' "$HERE/config.txt" | grep . >> "$CONFIG"
}

# The logs live on their own partition, so a read-only root still keeps them (factory-test.md §5.1).
# The kit's eMMC layout puts it at the third partition, labelled PLISPLOGS.
grep -q PLISPLOGS /etc/fstab || echo 'LABEL=PLISPLOGS /var/lib/plisp-rig ext4 defaults,noatime,data=journal 0 2' >> /etc/fstab

# Read-only root with an overlay: a power cut can never break the system.
raspi-config nonint enable_overlayfs

echo "plisp-rig: installed as $ROLE. Reboot to start the station."
