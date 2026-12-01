# Embedding p'lisp in your program

The goal is to make p'lisp embeddable the way Lua is. A program links one small library, hands a
script only the powers it chooses, and sets limits on memory and running time. The pitch is
*Clojure for tiny places: microcontrollers, the browser, and inside your program.*

**Status, 2026-12-01: early.** A Rust program can embed the language today. A C program has done
it in a test (a throwaway C layer over the language crate, using the same calls as the quickstart
below). There is no C header, no package, and no stable API yet. The library work starts after the
first release. Until then, treat everything below as subject to change.

## How far from Lua

| What an embedder needs | Lua 5.4 | p'lisp today | Next |
|---|---|---|---|
| Run code from a string | `luaL_dostring` | Yes: `calc_core::rep(src, &env)` returns the result as Clojure text | A `Plisp` type with `eval` and `call` |
| Host functions | `lua_register` | Yes, through the native-module call (`plisp.native/call`); one host hook per thread | Register by name, one set per instance |
| Values across the boundary | A virtual stack | Clojure text, or a small binary codec: nil, booleans, integers, strings, keywords, vectors, maps | Handles and frames; EDN text for every other kind |
| Stop a runaway script | An instruction hook | Yes: a cancel hook every 256 steps (`Env::set_hooks`) | A step budget in the config, and an interrupt flag that is safe from any thread |
| Memory cap | A custom allocator | One meter per process, with a clean out-of-memory error | A budget per instance |
| Errors | `longjmp` | Errors come back as `Result` | Return codes in C, never a jump |
| Sandbox | Leave libraries out | Nothing reaches files, network, clock or pins unless the host gives it | The same, plus effects as data |
| C API and header | Yes, stable per minor version | None (a test-only prototype) | A generated `plisp.h` and `libplisp.a` |
| Size | About 250–300 KB (approximate, not checked) | See below: about 3× Lua without the calculator's apps, about 8× as built today | A build switch that leaves the apps out, then the size switches |
| Packages | Everywhere | None; use the source | crates.io, an npm (wasm) package, a Pico SDK example |
| Stable ABI | Yes | No | 1.0, last |

## Quickstart (Rust, today)

The language is the `calc-core` crate in this repository. It is `no_std` with `alloc` (on desktop
targets its memory meter and host slot use `std`), so the same code runs on a desktop, in wasm and
on a microcontroller. Add it as a path dependency on a clone:

```toml
[dependencies]
calc-core = { path = "../plisp/calc-core" }
```

```rust
use calc_core::{env::Env, native, value::Gc, Value};
use std::cell::Cell;

fn main() {
    let env = Env::with_prelude();

    // Evaluate Clojure text; the result comes back printed as Clojure text.
    println!("{}", calc_core::rep("(reduce + (map inc [1 2 3]))", &env).unwrap()); // 9

    // A step limit: the evaluator calls this hook every 256 steps; true stops the script.
    let polls = Gc::new(Cell::new(0u32));
    let p = polls.clone();
    env.set_hooks(Gc::new(move || { p.set(p.get() + 1); p.get() > 400 }), Gc::new(|| {}));
    println!("{:?}", calc_core::rep("(loop [n 0] (recur (inc n)))", &env)); // Err(Eval("cancelled"))

    // A host function. Arguments and the result cross as the native-module codec.
    native::set_host(Some(Gc::new(|module: &str, index: u16, args: &[u8]| {
        if module != "host" || index != 0 {
            return Err(native::NativeFail::Missing);
        }
        let _args = native::decode(args).map_err(|_| native::NativeFail::Crashed)?;
        let mut out = Vec::new();
        native::encode(&Value::Int(42), &mut out).map_err(|_| native::NativeFail::Crashed)?;
        Ok(out)
    })));
    polls.set(0);
    println!("{}", calc_core::rep("(inc (plisp.native/call :host 0 'answer [1 2]))", &env).unwrap()); // 43
}
```

Things to know before you rely on it:

- `Env`, `rep`, `set_hooks` and `native` are the calculator's own API. They will be wrapped by the
  embedding library and may change.
- The step count in the example is the host's own; reset it before each top-level call, as the
  example does. The evaluator resets its internal count by itself.
- The codec carries nil, booleans, integers, strings, keywords, vectors and maps. Ratios, decimals,
  sets and big integers do not cross yet; pass them as Clojure text with `rep` and the printer.
- An instance belongs to one thread. Run one per thread if you need more.
- p'lisp has exact numbers only: integers, big integers, ratios and decimals, no binary floats.
  `(+ 0.1 0.2)` is `0.3`.

What the language supports: [clojure-support.md](clojure-support.md). Where it differs from
Clojure on purpose: [DIVERGENCES.md](../DIVERGENCES.md).

## Size

Measured 2026-11-30 for a program that makes one instance, evaluates `(+ 1 2)`, calls one host
function and frees it. Release build, size-optimised, link-time optimisation, stripped. The raw
numbers: [results.json](../perf/embed/results.json).

| Target | As it builds today | Without the calculator's apps |
|---|---:|---:|
| RP2350 (Cortex-M33), flash | 2.29 MB | 903 KB |
| wasm32, gzipped, before `wasm-opt` | 684 KB | 432 KB |
| x86-64 Linux, stripped | 5.6 MB | 1.7 MB |
| Heap for one instance at rest | | 3.7 KB |

Today every build carries the calculator's 31 built-in apps as code images, because the evaluator
looks them up. The first library task is a build switch that leaves them out. After that, the
biggest parts are the core library, the bytecode VM and its tables. The plan is to make those
optional before we publish a size claim. An instance is cheap: the standard library's code sits in
static images, so a new instance needs only a few kilobytes of heap.

## Roadmap

Each stage ships on its own. None has started; they follow the first release.

1. **The Rust library.** A `Plisp` instance with `eval`, `call`, host functions registered by
   name, vars, and limits set at birth: heap bytes, stack depth, steps. A build of the language
   without the calculator. A size check in CI.
2. **The C API.** A generated `plisp.h` and `libplisp.a`; values as handles in frames; return
   codes; the C example as a test.
3. **Reach.** An npm package for the browser, a Pico SDK example for microcontrollers, and a page
   on playplisp.com.
4. **1.0.** A written promise of no breaking change inside a major version, version macros in the
   header, a release on crates.io.

Questions and ideas: hello@playplisp.com.
