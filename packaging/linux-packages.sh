#!/usr/bin/env bash
# Makes the .deb and .rpm files for one architecture from a built plisp binary, with nfpm.
# Usage: packaging/linux-packages.sh VERSION ARCH BINARY OUTDIR
#   ARCH is amd64, arm64 or armhf. armhf gets a .deb only (Fedora has no 32-bit ARM).
set -euo pipefail
v=$1 arch=$2 bin=$3 out=$4
case "$arch" in
  amd64) nf=amd64 rpm=x86_64 ;;
  arm64) nf=arm64 rpm=aarch64 ;;
  armhf) nf=arm7 rpm= ;;
  *) echo "unknown arch $arch" >&2; exit 2 ;;
esac
# The licence texts of the third-party crates inside the binary travel with it (the licences ask for
# this): tools/third_party_licences.py writes them for this architecture. No file, no package.
case "$arch" in
  amd64) triple=x86_64-unknown-linux-gnu ;;
  arm64) triple=aarch64-unknown-linux-gnu ;;
  armhf) triple=armv7-unknown-linux-gnueabihf ;;
esac
tmp=$(mktemp -d)
if [ -f "$(dirname "$bin")/THIRD-PARTY-LICENSES.txt" ]; then
  # The release archive carries it beside the binary.
  cp "$(dirname "$bin")/THIRD-PARTY-LICENSES.txt" "$tmp/"
else
  here=$(cd "$(dirname "$0")" && pwd)
  tool=
  for t in "$here/../tools/third_party_licences.py" "$here/../../../third_party_licences.py"; do
    [ -f "$t" ] && tool=$t && break
  done
  [ -n "$tool" ] || { echo "third_party_licences.py not found: no package without its notices" >&2; exit 1; }
  python3 -I "$tool" --preset plisp-cli --target "$triple" write "$tmp/THIRD-PARTY-LICENSES.txt"
fi
cat > "$tmp/nfpm.yaml" <<YAML
name: plisp
arch: $nf
platform: linux
version: "$v"
maintainer: "p'lisp <hello@playplisp.com>"
description: "Clojure for a pocket calculator: REPL, scripts and the simulator"
homepage: https://playplisp.com
license: MIT OR Apache-2.0
contents:
  - src: $bin
    dst: /usr/bin/plisp
    file_info:
      mode: 0755
  - src: /usr/bin/plisp
    dst: /usr/bin/plojure
    type: symlink
  - src: LICENSE-MIT
    dst: /usr/share/doc/plisp/LICENSE-MIT
  - src: LICENSE-APACHE
    dst: /usr/share/doc/plisp/LICENSE-APACHE
  - src: $tmp/THIRD-PARTY-LICENSES.txt
    dst: /usr/share/doc/plisp/THIRD-PARTY-LICENSES.txt
YAML
mkdir -p "$out"
nfpm package -f "$tmp/nfpm.yaml" -p deb -t "$out/plisp_$arch.deb"
if [ -n "$rpm" ]; then nfpm package -f "$tmp/nfpm.yaml" -p rpm -t "$out/plisp.$rpm.rpm"; fi
rm -rf "$tmp"
