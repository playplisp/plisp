# Embedding p'lisp in your program

The goal is to make p'lisp embeddable the way Lua is. A program links one small library, hands a
script only the powers it chooses, and sets limits on memory and running time. The pitch is
*Clojure for tiny places: microcontrollers, the browser, and inside your program.*

**Status, 2026-12-02: usable, not yet stable.** There is a Rust library (`plisp-embed`), a C library
with a header (`plisp-capi`, `plisp.h`), a shared nREPL core for live coding (`plisp-nrepl`), and a
wasm package on npm (`@playplisp/plisp`). All of them are in this repository. Game engine plugins
for Godot, Unity, Unreal, TIC-80 and RetroArch are built on them. The C header is at API version 0:
calls may still be added, and it becomes a promise at 1.0. Nothing is on crates.io yet.

## How far from Lua

| What an embedder needs | Lua 5.4 | p'lisp today | Next |
|---|---|---|---|
| Run code from a string | `luaL_dostring` | Yes: `Plisp::eval` in Rust, `plisp_eval` in C, `p.eval` in JS | Line and column in error messages |
| Call a script's function | `lua_call` | Yes: `plisp_call` with handles | Calling back into the same instance from inside a host function |
| Host functions | `lua_register` | Yes, registered by name, one set per instance | |
| Values across the boundary | A virtual stack | Typed handles in frames for nil, booleans, integers, doubles, strings, keywords, symbols, vectors and maps; EDN text for every other kind | |
| Stop a runaway script | An instruction hook | A step budget per call, and an interrupter that is safe to fire from any thread | Interrupt from an editor during a live eval |
| Memory cap | A custom allocator | A heap cap per instance in Rust and npm, with a clean out-of-memory error; the instance stays usable | The C library installs the memory meter itself, so C hosts get the cap too |
| Errors | `longjmp` | Status codes in C, `Result` in Rust, a thrown `PlispError` in JS. Never a jump | |
| Sandbox | Leave libraries out | Nothing reaches files, network, clock or pins unless the host gives it a function | |
| Load modules | `package.searchers` | A loader callback: `require` asks the host for a namespace's source | Library builds per device (below) |
| Live coding | Not built in | nREPL on 127.0.0.1 from C, so CIDER and Calva connect to a running game | Signed remote nREPL from C; MQTT and serial transports |
| C API and header | Yes, stable per minor version | `plisp.h` and `plisp_nrepl.h`, as a static or shared library | 1.0: version macros and a written promise |
| Size | About 250–300 KB (approximate, not checked) | About 1 MB of flash on a microcontroller, about 500 KB gzipped in wasm | Smaller builds (below) |
| Packages | Everywhere | npm; source from this repository | crates.io, a Pico SDK example |
| Stable ABI | Yes | No | 1.0, last |

## Quickstart (Rust)

The language is the `calc-core` crate and the library is `plisp-embed`. Both are `no_std` with
`alloc`, so the same code runs on a desktop, in wasm and on a microcontroller. Until they are on
crates.io, take them from this repository:

```toml
[dependencies]
plisp-embed = { git = "https://github.com/playplisp/plisp" }
```

```rust
use plisp_embed::{Config, Plisp, Status};

fn main() {
    // One instance: 100,000 evaluation steps per call, no heap cap.
    let p = Plisp::open(Config { step_budget: 100_000, heap_cap: 0 }).unwrap();

    // Evaluate Clojure text and read the result back as a typed value.
    let v = p.eval("(reduce + (map inc [1 2 3]))").unwrap();
    println!("{}", p.to_int(v).unwrap()); // 9

    // A host function, callable from scripts as (game/score n).
    p.register("game", "score", Box::new(|p, args| {
        let n = p.to_int(args[0])?;
        p.int(n * 10)
    })).unwrap();
    let v = p.eval("(inc (game/score 4))").unwrap();
    println!("{}", p.print_edn(v).unwrap()); // 41

    // A runaway script stops at its step budget. The instance stays usable.
    assert_eq!(p.eval("(loop [] (recur))").err(), Some(Status::Steps));
    println!("{}", p.error()); // step budget used up

    // Kinds without a typed handle cross as EDN text.
    let v = p.eval("(/ 1 3)").unwrap();
    println!("{}", p.print_edn(v).unwrap()); // 1/3
}
```

Things to know before you rely on it:

- A heap cap needs the memory meter as your program's global allocator. Add
  `calc-core = { git = "https://github.com/playplisp/plisp", default-features = false }` (the
  default features would bring the calculator's apps back in) and write
  `#[global_allocator] static HEAP: calc_core::mem::Metered<std::alloc::System> = calc_core::mem::Metered::new(std::alloc::System);`.
  Without it, `open` refuses a cap rather than ignore it. The npm package installs the meter
  itself. The C library does not yet, so a C host runs with `heap_cap` 0 for now.
- An instance belongs to one thread. Run one per thread if you need more; `p.interrupter()` gives
  the one part you may hand to another thread.
- Handles live until their frame is popped (`frame_push` and `frame_pop`). A stale handle, or one
  from another instance, is refused, never undefined behaviour.

## Quickstart (C)

Build the library with `cargo build --release -p plisp-capi`. It gives `libplisp_capi.a` and a shared
library in `target/release/`. The headers are `plisp-embed/include/plisp.h` and
`plisp-capi/include/plisp_nrepl.h`.

```c
#include "plisp.h"
#include <stdio.h>
#include <string.h>

/* (game/score n) -> n * 10 */
static plisp_status score(plisp *p, const plisp_val *args, size_t n, plisp_val *out, void *ud) {
    int64_t x;
    (void)ud;
    if (n != 1 || plisp_to_int(p, args[0], &x) != PLISP_OK) {
        const char *m = "game/score wants one integer";
        plisp_set_error(p, m, strlen(m));
        return PLISP_ERROR;
    }
    return plisp_int(p, x * 10, out);
}

int main(void) {
    plisp_config cfg = {100000, 0}; /* step budget, heap cap (0 = none) */
    plisp *p = NULL;
    plisp_val v = 0;
    int64_t i = 0;
    const char *src = "(inc (game/score 4))";

    if (plisp_open(&cfg, &p) != PLISP_OK) return 1;
    plisp_register(p, "game", "score", score, NULL);
    if (plisp_eval(p, src, strlen(src), &v) == PLISP_OK && plisp_to_int(p, v, &i) == PLISP_OK)
        printf("%lld\n", (long long)i); /* 41 */
    else
        printf("error: %s\n", plisp_error(p));
    plisp_free(p);
    return 0;
}
```

Link it with `cc example.c -I plisp-embed/include target/release/libplisp_capi.a -lpthread -ldl -lm`.
Every call returns a status (`PLISP_OK` is 0), and `plisp_error(p)` says why the last one failed.
Strings come out by copy into your buffer. `plisp_set_loader` lets `require` ask you for a
namespace's source, so scripts can live in a game's assets or a zip.

**Live coding.** `plisp_nrepl_start(p, 0, &n)` listens on 127.0.0.1 and `plisp_nrepl_port` tells you
the port, which you write to `.nrepl-port` so an editor finds it. Call `plisp_nrepl_poll(n, 0)` once
per frame. Evaluations run on your thread, inside the instance's step budget, between frames.

## JavaScript (npm)

```js
import { open } from '@playplisp/plisp';

const p = await open({ steps: 1_000_000, heapKb: 256 });
p.register('shop', 'price', (sku) => ({ A12: 7, B7: 12 })[sku]);
p.eval('(reduce + (map shop/price ["A12" "B7"]))'); // 19
```

Install with `npm install @playplisp/plisp`, or load it from a CDN with no build step. The package
README has the whole API and how values map to JS: https://www.npmjs.com/package/@playplisp/plisp.
Scripts reach the page only through functions you register; there is no general JS interop, on
purpose. Try it in the browser at https://playplisp.com/try.

## Numbers: exact on the calculator, doubles in engines

p'lisp on the calculator has exact numbers: integers, big integers, ratios and decimals, so
`(+ 0.1 0.2)` is `0.3`. Games want fast floating point instead. Doubles are already in the language
and cross the C API as doubles (`plisp_double`, and `plisp_doubles` for a whole `Vector3` or
`Color` in one call).

**Next:** a number mode per runtime. In engine plugins, `1.5` will read as a double, exactly as
Clojure on the JVM reads it, and `1.5M` will be an exact decimal. The calculator, the `plisp`
command and the npm package stay exact by default. On float-heavy game code we measured fast mode
at about 11 to 41 times faster than exact mode; integer code is unchanged. Until it lands, a host
passes doubles in through the API and scripts compute with them.

**Next: maths for games.** `clojure.math` (`sin`, `cos`, `sqrt`, `atan2` and the rest) is not in
the language yet. The calculator's games use scaled-integer `sin` and `cos` from `plisp.game`.
`clojure.math` comes with the library builds below, as plain Clojure with Rust underneath for
speed, so engine scripts get it without the calculator paying for it.

## Engines and hosts

Each lives in its own repository and uses the libraries above.

| Host | Repository | Where it stands |
|---|---|---|
| Godot | https://github.com/playplisp/plisp-godot | Scripting with editor highlighting and live eval over nREPL into the running game. **Next:** the Godot Asset Library listing, and exported properties and signals typed with data schemas |
| TIC-80 | https://github.com/playplisp/plisp-tic80 | p'lisp as a cart language beside Lua and Fennel. Play the demo in a browser: https://playplisp.github.io/plisp-tic80/ |
| RetroArch | https://github.com/playplisp/plisp-retroarch | A libretro core that plays the calculator's apps and games. Test builds for macOS, Windows, Linux and 64-bit Linux handhelds. **Next:** saves, then RetroArch's own core downloader once it runs well on three kinds of handheld |
| Unity | https://github.com/playplisp/plisp-unity | In progress. Runs in the Unity editor on desktop; save a file while the game plays and the next frame runs the new code. **Next:** live eval from your editor, then an install by Git URL |
| Unreal | https://github.com/playplisp/plisp-unreal | In progress, not yet released. The plugin runs in Unreal Engine 5 in play-in-editor, with script state in the Details panel, events and input. **Next:** its first release |
| Web pages and Node | https://www.npmjs.com/package/@playplisp/plisp | Released, version 0.1 |

## The nREPL core

`plisp-nrepl` is one nREPL implementation that every host shares. It does not own a socket: a host
hands it whole messages through a transport, so TCP, serial, MQTT or an engine's own channel can
carry it. It is built to be safe to leave in a shipped program:

- It is off until the host turns it on, and each start gets a fresh random epoch.
- Every message must be shown genuine. By default, anything that leaves the machine is signed with HMAC-SHA256
  and carries a client id and a sequence number, so a message cannot be replayed or moved to
  another client. A plain token is allowed only on a channel the transport says is secure, and no
  key only when the peer is on the same machine.
- A message that fails the check gets no reply at all. The one exception is a correctly signed
  message that is stale, which gets one signed hint so its sender can recover.
- Sessions belong to the client that made them. An audit hook sees every evaluation and may refuse
  it, and a read-only mode allows only look-ups and an allowlist of evaluations.
- Limits: 64 KiB per message, 4 sessions, 30 minutes idle.

The C header offers the loopback mode today. **Next:** signed remote nREPL from C, MQTT and serial
transports, `println` output streamed to the editor during an evaluation, completions, and
interrupting a running evaluation from the editor.

## Size

Measured 2026-12-01 for a program that makes one instance, evaluates `(+ 1 2)`, stops one runaway
loop and makes a call after it. Release build, size-optimised, link-time optimisation. The raw
numbers: [results.json](../perf/embed/results.json).

| Target | Language only |
|---|---:|
| RP2350 (Cortex-M33), flash | 1.04 MB |
| wasm32, gzipped, before `wasm-opt` | 496 KB |
| x86-64 Windows, stripped | 1.6 MB |
| Heap for one instance at rest | 4.9 KB |

The calculator's 31 built-in apps are a build switch now (`calc-core`'s `apps` feature), and
`plisp-embed` leaves them out. The biggest parts left are the core library, the bytecode VM and its
tables.

## How much RAM

We measured the heap the runtime and real programs need on a 32-bit build. The runtime itself
costs about 4 KB. What decides the heap is the program's own data, and the stack is the bigger
fixed cost. These are the profiles we expect to offer:

| Profile | Heap | Stack | Runs | For example |
|---|---:|---:|---|---|
| Full | 256 KB | up to 128 KB | Everything, the calculator with room to define | RP2350, ESP32-S3 |
| Small | 128 KB | 48 KB | The calculator and all of its games (the three biggest with a smaller error reserve) | RP2040, nRF52840 |
| Slim | 64 KB | 24 KB | A REPL, small programs, about half the games | STM32F4 |
| Micro | 16 KB | 16 KB | A REPL and scripts | Anything with 48 KB of RAM or more |

**Next:** build profiles that set these sizes, starting with an ESP32-S3 port.

## Roadmap

1. **Done:** the Rust library, the C library and headers, the shared nREPL core with its security,
   the npm package, doubles and the module loader.
2. **Next:** the number mode for engines, `clojure.math`, library builds per device (one set of
   p'lisp-compatible modules, and each device takes the part that fits), the nREPL items above,
   and smaller builds with a size check in CI.
3. **Then:** crates.io releases and a Pico SDK example.
4. **1.0, last:** a written promise of no breaking change inside a major version, and version
   macros in the header.

Questions and ideas: hello@playplisp.com.
