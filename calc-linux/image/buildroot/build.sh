#!/bin/sh
# Build the rig image, reproducibly: a pinned Buildroot, a stock defconfig for the board, our
# fragments merged over it, and plisp-rig built by cargo as one static aarch64 binary.
#
#   calc-linux/image/buildroot/build.sh cm5  out/cm5    # sdcard.img for the CM5's eMMC
#   calc-linux/image/buildroot/build.sh qemu out/qemu   # Image + rootfs.ext4 for the boot test
#
# Needs: a Linux host with Buildroot's usual packages (build-essential, file, rsync, bc, cpio,
# unzip, wget), rustup with the aarch64-unknown-linux-musl target, and network to fetch sources.
set -eu
BOARD="${1:?usage: build.sh cm5|pi4|qemu <out-dir>}"
OUT="$(realpath -m "${2:?usage: build.sh cm5|pi4|qemu <out-dir>}")"
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../.." && pwd)"

# The pinned Buildroot (an LTS release). Its hash is pinned and checked (BR_SHA256 overrides it).
BR_VERSION=2025.02
BR_SHA256="${BR_SHA256:-f9444c2e3054e0b3d0f555ab8130520bd08cdb95196233672b52b9569d14c97f}"
# The station app on the image: WS-FK's real S1/S2/S3 apps replace the double (WS-FK-1).
APP="${PLISP_RIG_APP:-$REPO/calc-linux/tests/fixtures/s3_double.clj}"
VAR="${PLISP_RIG_VAR:-rig.s3-double/app}"

case "$BOARD" in
  cm5) BASE=raspberrypi5_defconfig ;;
  pi4) BASE=raspberrypi4_64_defconfig ;;
  qemu) BASE=qemu_aarch64_virt_defconfig ;;
  *) echo "build.sh: board is cm5, pi4 or qemu" >&2; exit 2 ;;
esac

mkdir -p "$OUT/dl"
BR="$OUT/buildroot-$BR_VERSION"
if [ ! -d "$BR" ]; then
  TGZ="$OUT/dl/buildroot-$BR_VERSION.tar.gz"
  [ -f "$TGZ" ] || wget -q -O "$TGZ" "https://buildroot.org/downloads/buildroot-$BR_VERSION.tar.gz"
  GOT="$(sha256sum "$TGZ" | cut -d' ' -f1)"
  echo "build.sh: buildroot-$BR_VERSION.tar.gz sha256 $GOT"
  if [ -n "$BR_SHA256" ] && [ "$GOT" != "$BR_SHA256" ]; then
    echo "build.sh: Buildroot tarball hash mismatch" >&2; exit 1
  fi
  tar -xzf "$TGZ" -C "$OUT"
fi

# plisp-rig: static, so the image needs no Rust runtime and no matching libc.
( cd "$REPO" && CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
    cargo build --release --locked -p calc-linux --features hw --bin plisp-rig \
    --target aarch64-unknown-linux-musl )
O="$OUT/build"
mkdir -p "$O/plisp-overlay/usr/bin" "$O/plisp-overlay/etc/plisp-rig"
install -m 0755 "$REPO/target/aarch64-unknown-linux-musl/release/plisp-rig" "$O/plisp-overlay/usr/bin/"
install -m 0644 "$APP" "$O/plisp-overlay/etc/plisp-rig/station.clj"
# WS-FK's error codes, the one source (never a copy in the tree).
install -m 0644 "$REPO/hw/factory/codes.toml" "$O/plisp-overlay/etc/plisp-rig/codes.toml"
printf '%s\n' "$VAR" > "$O/plisp-overlay/etc/plisp-rig/var"
if [ "$BOARD" = pi4 ]; then
  # The bench rig's two USB scripts (WS-RT-25), where the bench tool table runs them.
  mkdir -p "$O/plisp-overlay/usr/local/lib/plisp-rig"
  install -m 0755 "$REPO/calc-linux/image/bench/bench-flash-uf2.sh" "$REPO/hw/factory/station/bench-chip-id.sh" \
    "$O/plisp-overlay/usr/local/lib/plisp-rig/"
fi

cd "$BR"
make O="$O" BR2_EXTERNAL="$HERE" "$BASE"
support/kconfig/merge_config.sh -m -O "$O" "$O/.config" \
  "$HERE/configs/common.fragment" "$HERE/configs/$BOARD.fragment"
make O="$O" olddefconfig
# The bench image needs its drivers built in: an unknown option name is dropped silently, so check.
# The kernel's own .config exists only after the kernel is configured, so the check is after the build.
[ "$BOARD" = pi4 ] && cp "$HERE/board/pi4/linux.fragment" "$O/pi4-wanted-kernel-options"
# Reproducible: no build dates or paths in the image.
grep -q '^BR2_REPRODUCIBLE=y' "$O/.config" || { echo 'BR2_REPRODUCIBLE=y' >> "$O/.config"; make O="$O" olddefconfig; }
make O="$O" BR2_DL_DIR="$OUT/dl" -j"$(nproc)"
if [ "$BOARD" = pi4 ]; then
  KCFG="$(ls -d "$O"/build/linux-*/.config | head -n 1)"
  # What the fragment asks for must be there exactly; the display chain may be a module or built in.
  grep '^CONFIG_' "$O/pi4-wanted-kernel-options" | while read -r want; do
    grep -qx "$want" "$KCFG" || { echo "build.sh: kernel option $want is not set in the built kernel" >&2; exit 1; }
  done
  grep -v '^#' "$HERE/board/pi4/display.options" | while read -r opt; do
    grep -qE "^$opt=(y|m)$" "$KCFG" || { echo "build.sh: kernel option $opt is off in the built kernel" >&2; exit 1; }
  done
  # The modules must be in the image, with their alias table, for `start` to load them.
  ls "$O"/target/lib/modules/*/modules.alias > /dev/null
  for tool in mount readlink awk modprobe; do
    [ -e "$O/target/bin/$tool" ] || [ -e "$O/target/usr/bin/$tool" ] || [ -e "$O/target/sbin/$tool" ] || [ -e "$O/target/usr/sbin/$tool" ] || { echo "build.sh: $tool is not in the image" >&2; exit 1; }
  done
fi
ls -la "$O/images"
(cd "$O/images" && for f in Image rootfs.ext4 sdcard.img; do [ -f "$f" ] && echo "rig-image-hash $(sha256sum "$f")"; done) || true
(cd "$O/plisp-overlay" && find . -type f | sort | xargs sha256sum | sed "s/^/rig-overlay-hash /") || true
# Content hash of the root filesystem tree (names, modes, bytes; no times or owners): holds even when the ext4 container differs.
(cd "$O/target" && tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -cf - . | sha256sum | sed "s/-$/target-tree/; s/^/rig-target-hash /") || true
