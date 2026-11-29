# p'lisp

Clojure for a pocket calculator. This repository holds the language, the `plisp` command, the
simulator and the example apps.

    $ plisp -e '(+ 1 2)'
    3
    $ plisp hello.clj             # run a file
    $ plisp apps/flap/src/plisp/flap.clj   # an app opens the simulator
    $ plisp                       # a REPL
    $ plisp check mygame.clj      # what p'lisp does not support

## Install

Download the archive for your computer from Releases and put `plisp` on your PATH. Or build it, with
a recent stable Rust (on Linux, ALSA headers: `libasound2-dev`):

    cargo install --path plisp-cli --features sim

## What works

p'lisp is a subset of Clojure. It runs no Java, and a program cannot read or write files.
[docs/reference/clojure-support.md](docs/reference/clojure-support.md) lists every function it has.
[docs/DIVERGENCES.md](docs/DIVERGENCES.md) lists where it differs from Clojure on purpose.

## How fast it is

Measured 2026-11-26 on a desktop PC (Intel i7-12700KF, Linux under WSL2): the median of 10 runs after 2
warm-ups. `plisp` runs as installed; `plisp-vm` runs every function on the bytecode VM
(`PLISP_VM=all`), as apps do on the calculator.

Start and memory, for `(println "ok")`:

| | Start, ms | Peak memory, MB |
|---|---:|---:|
| `plisp` | 2.1 | 5.5 |
| `plisp-vm` | 2.0 | 5.6 |
| babashka 1.13 | 11.8 | 64.2 |
| Clojure 1.12 on the JVM 21 | 362.7 | 98.1 |
| ClojureScript 1.12 (`:advanced`, Node 22) | 20.2 | 44.8 |
| nbb 1.6 | 86.8 | 72.4 |

Whole-script time, start included (what you wait for), in ms:

| Program | `plisp` | `plisp-vm` | babashka | JVM | ClojureScript | nbb |
|---|---:|---:|---:|---:|---:|---:|
| fib | 25.9 | 11.0 | 15.1 | 531 | 23.2 | 96.3 |
| loop | 74.3 | 15.5 | 22.3 | 527 | 24.1 | 96.3 |
| seqs | 15.9 | 14.7 | 13.4 | 524 | 28.6 | 102 |
| maps | 29.0 | 27.6 | 13.2 | 527 | 25.9 | 99.5 |
| sort | 5.87 | 3.42 | 13.5 | 523 | 24.6 | 101 |
| strings | 4.16 | 4.16 | 12.7 | 514 | 24.3 | 98.4 |

These are short scripts, so start time counts for a lot. In a long-running program the JVM's JIT
compiler pulls far ahead. p'lisp is built to start fast and fit in a calculator's 256 KB of memory,
not to beat the JVM on long jobs.

## Try it in a browser

https://playplisp.com

## Licence

MIT OR Apache-2.0, as you choose. Questions: hello@playplisp.com
