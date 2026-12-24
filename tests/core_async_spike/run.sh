#!/bin/sh
# Usage: [PLISP=path] [FLAGS=--device-limits] tests/core_async_spike/run.sh BODY.clj [args...]
# The macros live in the main file because a loaded file skips host macros (memo, finding F2).
set -e
d=$(cd "$(dirname "$0")" && pwd); body=$1; shift
gen="$d/_gen_$(basename "$body")"
cat "$d/prelude.clj" "$d/go_macro.clj" "$d/$body" > "$gen"
trap 'rm -f "$gen"' EXIT
${PLISP:-plisp} --quiet $FLAGS "$gen" "$@"
