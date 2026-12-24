#!/bin/sh
# PLI-95 tracer: parks and resumes (P1) in PLISP_VM=off (tree), unset (default) and all, then P7.
# Usage: PLISP=target/release/plisp tests/core_async_spike/run_all.sh
set -e
d=$(cd "$(dirname "$0")" && pwd)
for mode in off default all; do
  case $mode in default) unset PLISP_VM;; *) export PLISP_VM=$mode;; esac
  echo "== $mode"; "$d/run.sh" tracer_body.clj | tail -1
done
unset PLISP_VM
"$d/expand_check.sh" | tail -1
