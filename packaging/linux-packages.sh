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
tmp=$(mktemp -d)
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
YAML
mkdir -p "$out"
nfpm package -f "$tmp/nfpm.yaml" -p deb -t "$out/plisp_$arch.deb"
if [ -n "$rpm" ]; then nfpm package -f "$tmp/nfpm.yaml" -p rpm -t "$out/plisp.$rpm.rpm"; fi
rm -rf "$tmp"
