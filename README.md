# p'lisp

Clojure for a pocket calculator. This repository holds the language, the `plisp` command, the
simulator, the example apps and the firmware (not yet run on a board).

    $ plisp -e '(+ 1 2)'
    3
    $ plisp hello.clj             # run a file
    $ plisp apps/flap/src/plisp/flap.clj   # an app opens the simulator
    $ plisp                       # a REPL
    $ plisp check mygame.clj      # what p'lisp does not support

## Install

**macOS** (and Linux) with [Homebrew](https://brew.sh):

    brew install playplisp/tap/plisp

**Debian, Ubuntu and Raspberry Pi OS** (amd64, arm64, 32-bit armhf): add the p'lisp apt repository once,
then apt installs and updates `plisp`:

    curl -fsSL https://playplisp.github.io/plisp/apt/plisp.gpg | sudo tee /usr/share/keyrings/plisp.gpg >/dev/null
    echo "deb [signed-by=/usr/share/keyrings/plisp.gpg] https://playplisp.github.io/plisp/apt stable main" | sudo tee /etc/apt/sources.list.d/plisp.list
    sudo apt update && sudo apt install plisp

**Fedora, Red Hat, Rocky and Alma Linux**:

    sudo dnf copr enable playplisp/plisp
    sudo dnf install plisp

**Windows** with [Chocolatey](https://chocolatey.org) or [Scoop](https://scoop.sh):

    choco install plisp
    scoop install https://github.com/playplisp/plisp/releases/latest/download/plisp.json

**JavaScript** (browsers and Node), the wasm runtime from [npm](https://www.npmjs.com/package/@playplisp/plisp):

    npm i @playplisp/plisp

**By hand:** every [release](https://github.com/playplisp/plisp/releases/latest) has archives for macOS
(Apple silicon, Intel), Linux (x64, arm64, armhf) and Windows (x64), plus `.deb` and `.rpm` files. Unpack
one and put `plisp` on your PATH. Anywhere else, build it with a recent stable Rust:

    cargo install --path plisp-cli --features sim

Then `plisp` opens a REPL, `plisp game.clj` runs a program, and `plisp sim` opens the calculator.

## Use p'lisp in…

p'lisp also runs inside other programs. If you came for one of these, it lives in its own repository:

- **Godot**: [plisp-godot](https://github.com/playplisp/plisp-godot), scripting with a live nREPL into the
  running game.
- **Unity**: [plisp-unity](https://github.com/playplisp/plisp-unity), p'lisp scripting for Unity.
- **TIC-80**: [plisp-tic80](https://github.com/playplisp/plisp-tic80), the fantasy console with p'lisp as a
  cart language.
- **RetroArch**: [plisp-retroarch](https://github.com/playplisp/plisp-retroarch), run calculator apps from
  [playplisp.com](https://playplisp.com) on your RetroArch setup.
- **A web page or a Node program**: [@playplisp/plisp](https://www.npmjs.com/package/@playplisp/plisp) on
  npm, or try it now at [playplisp.com](https://playplisp.com).
- **Your own program**: see [Embed it in your program](#embed-it-in-your-program) below.

## Firmware (not yet run on a real board)

`calc-fw-rp2350/` is the calculator's firmware for the RP2350. It builds and its host tests pass,
but **no board exists yet**: none of it has run on silicon, so expect it to change once it does.
The board it is written for is in [`hw/calc-board/`](hw/calc-board): see [The board](#the-board).

    rustup target add thumbv8m.main-none-eabihf
    cargo install flip-link            # and a C cross-compiler: arm-none-eabi-gcc, with libclang
    cargo build --release -p calc-fw-rp2350 --target thumbv8m.main-none-eabihf \
      --no-default-features --features rp235xb
    cargo test -p calc-fw-rp2350 --lib # the target-free parts, on your computer

## The board

`hw/calc-board/` holds the calculator's board, revision 3: KiCad 10 files (board, schematic, project),
the netlist, the bill of materials and the fabrication files. RP2350B, 4 layers, 80 x 116 mm. It is
under review before its first order, so no revision 3 board has been made yet. The board files are
under the [CERN Open Hardware Licence v2, Permissive](hw/calc-board/LICENSE) (CERN-OHL-P-2.0); the
software in this repository stays MIT OR Apache-2.0.

## Factory rigs and test kit

Every unit is tested on rigs that run p'lisp too:

- `calc-linux/` hosts p'lisp on a Raspberry Pi CM5 rig. `cargo test -p calc-linux` runs every station
  with no rig attached. `calc-linux/image/` builds the rig's read-only Buildroot image.
- `calc-linux-wasm/` runs the same station apps in a browser.
- `hw/factory/codes.toml` lists every fault code a rig can show; `codes.py` prints the tables.
- `hw/factory/pack/` is the source of the factory's assembly and inspection guide, and
  `hw/factory/rigs/rig-parts.json` lists what a rig set is built from.

The calculator's own board is in [`hw/calc-board/`](hw/calc-board) ([The board](#the-board)).

## What works

p'lisp is a subset of Clojure. It runs no Java, and a program cannot read or write files.
[docs/reference/clojure-support.md](docs/reference/clojure-support.md) lists every function it has.
[docs/DIVERGENCES.md](docs/DIVERGENCES.md) lists where it differs from Clojure on purpose.

## Embed it in your program

The goal is for p'lisp to embed the way Lua does: link one small library, give a script only the
powers you choose, and cap its memory and steps. There is a Rust library (`plisp-embed`), a C library
with `plisp.h` (`plisp-capi`), a shared nREPL core for live coding (`plisp-nrepl`), and the npm
package. It works today but is not yet stable. [docs/reference/embedding.md](docs/reference/embedding.md)
has the status against Lua, quickstarts in Rust, C and JS, the sizes measured so far and the roadmap.

## How fast it is

<!-- bench:start (generated by bench_readme.py) -->

Measured 2026-12-01 on a desktop PC (Intel i7-12700KF, Linux under WSL2): the median of 10 runs after 2
warm-ups. `plisp` runs as installed; `plisp-vm` runs every function on the bytecode VM
(`PLISP_VM=all`), as apps do on the calculator.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/start-dark.svg">
  <img src="docs/bench/start-light.svg" alt="Start time: p'lisp is fastest, the JVM slowest" width="640">
</picture>

Start and memory, for `(println "ok")`:

| | Start, ms | Peak memory, MB |
|---|---:|---:|
| `plisp` | 2.2 | 7.0 |
| `plisp-vm` | 2.2 | 6.9 |
| babashka 1.13 | 11.4 | 63.4 |
| Clojure 1.12 on the JVM 21 | 352.1 | 97.8 |
| ClojureScript 1.12 (`:advanced`, Node 22) | 19.9 | 44.8 |
| nbb 1.6 | 84.3 | 72.3 |

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/script-dark.svg">
  <img src="docs/bench/script-light.svg" alt="Whole-script time per program, start included" width="640">
</picture>

Whole-script time, start included (what you wait for), in ms:

| Program | `plisp` | `plisp-vm` | babashka | JVM | ClojureScript | nbb |
|---|---:|---:|---:|---:|---:|---:|
| fib | 26.0 | 14.1 | 15.3 | 524 | 22.3 | 93.9 |
| loop | 71.9 | 16.0 | 21.6 | 504 | 24.0 | 98.1 |
| seqs | 6.42 | 5.41 | 12.9 | 510 | 29.0 | 104 |
| maps | 4.43 | 3.33 | 12.6 | 517 | 26.1 | 99.5 |
| sort | 5.81 | 3.68 | 12.9 | 529 | 24.1 | 99.0 |
| strings | 3.01 | 3.09 | 12.3 | 499 | 23.6 | 93.4 |

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/warm-dark.svg">
  <img src="docs/bench/warm-light.svg" alt="Time for one more repeat in a warm process, per program" width="640">
</picture>

Warm: the time for one more repeat once the same process has already run it many times (K repeats,
353 to 16,641 for the JIT stacks), in ms. This is where a warm JVM shows its speed:

| Program | `plisp` | `plisp-vm` | babashka | JVM | ClojureScript | nbb |
|---|---:|---:|---:|---:|---:|---:|
| fib | 23.4 | 11.5 | 2.41 | 0.098 | 0.54 | 0.35 |
| loop | 70.1 | 13.6 | 7.75 | 0.33 | 1.38 | 2.45 |
| seqs | 4.19 | 3.00 | 0.47 | 0.21 | 0.48 | 0.77 |
| maps | 1.82 | 0.97 | 0.35 | 0.2 | 0.32 | 0.4 |
| sort | 3.38 | 1.19 | 0.75 | 0.2 | 0.36 | 0.45 |
| strings | 0.65 | 0.64 | 0.094 | 0.082 | 0.096 | 0.16 |

### On a Raspberry Pi 4

A Raspberry Pi 4 Model B (4× Cortex-A72 at 1.5 GHz, Linux), measured 2026-12-01 the same way,
next to the small interpreters an embedder would also consider.

- **A key press** on the calculator's own code costs 0.0068 ms (2,000 sums of 3 keys in 44.0 ms).
- **A factory test station app** (`calc-linux`) ticking every 20 ms for 8 s uses 0.42% of one core.

Start and memory, for one line of output:

| | `plisp` | `plisp-vm` | Lua 5.4 | MicroPython | LuaJIT |
|---|---:|---:|---:|---:|---:|
| Start, ms | 3.46 | 3.40 | 3.14 | 3.31 | 3.27 |
| Peak memory, MB | 3.5 | 3.5 | 1.5 | 1.6 | 1.9 |

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/pi-warm-dark.svg">
  <img src="docs/bench/pi-warm-light.svg" alt="Time for one more repeat on a Raspberry Pi 4, per program" width="640">
</picture>

Per repeat, warm, in ms (lower is faster):

| Program | `plisp` | `plisp-vm` | Lua 5.4 | MicroPython | LuaJIT |
|---|---:|---:|---:|---:|---:|
| fib | 335 | 103 | 4.51 | 18.7 | 0.69 |
| loop | 714 | 99.2 | 4.41 | 22.7 | 1.82 |
| seqs | 35.3 | 23.1 | 0.94 | 5.40 | 0.14 |
| maps | 20.1 | 9.80 | 0.17 | 1.54 | 0.023 |
| sort | 36.1 | 9.42 | 1.85 | 1.94 | 1.32 |
| strings | 6.04 | 6.03 | 2.36 | 7.28 | 0.46 |

p'lisp starts as fast as the others, and a key press or a test station's tick is far below what anyone
would notice. On long loops its interpreter is slower than MicroPython's and Lua's: it is built to run
Clojure in a calculator's 256 KB, not to win loops. The Lua versions of seqs and maps are plain loops,
which favour Lua; LuaJIT is a JIT compiler, shown for scale. p'lisp's memory is a static build's.

For a short script, start time counts for a lot, and that is where p'lisp does well. In a long-running
program the JVM's JIT compiler pulls far ahead, as the warm table shows. p'lisp is an interpreter built to start
fast and fit in a calculator's 256 KB of memory, not to beat the JVM on long jobs.

<!-- bench:end -->

## Try it in a browser

https://playplisp.com

## Support

p'lisp is free and open source. If you'd like to help it grow, you can chip in on
[Ko-fi](https://ko-fi.com/playplisp).

## Licence

MIT OR Apache-2.0, as you choose. Questions: hello@playplisp.com
