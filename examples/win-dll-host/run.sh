#!/usr/bin/env bash
# Build the mod DLL for Windows x86_64 (GNU ABI) on Linux and run it under wine with a C loader.
# Needs: rustup target x86_64-pc-windows-gnu, gcc-mingw-w64-x86-64, wine64.
# `env -i` matters: wine 9.0 aborts ("free(): invalid pointer") in some sandboxes with a long environment.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); out=$(mktemp -d)
cargo build --release --target x86_64-pc-windows-gnu --manifest-path "$here/Cargo.toml"
x86_64-w64-mingw32-gcc -O2 -o "$out/loader.exe" "$here/host/loader.c"
cp "$here/target/x86_64-pc-windows-gnu/release/plisp_mod_dll.dll" "$here/scripts/mod.clj" "$here/scripts/mod2.clj" "$out/"
cd "$out"
env -i PATH=/usr/bin:/bin HOME="$HOME" WINEPREFIX="$out/prefix" WINEDEBUG=-all \
  /usr/lib/wine/wine64 loader.exe plisp_mod_dll.dll mod.clj mod2.clj
