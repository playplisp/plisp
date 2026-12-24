# Example: p'lisp inside a Windows mod DLL

A Rust `cdylib` that a game or mod loader loads. It runs p'lisp (a Clojure dialect) inside the DLL for your mod logic.
Your Rust plugin shell keeps the game bindings. The p'lisp scripts live in plain `.clj` files that the DLL reads from disk.

Status: tested under wine 9.0 on Linux with a small C program standing in for the game, for both
`x86_64-pc-windows-msvc` and `x86_64-pc-windows-gnu`. Not yet tested inside a real game or on real Windows.

## What it shows

- `LoadLibrary` and `GetProcAddress` on 5 C exports: `mod_init`, `mod_load_script`, `mod_tick`, `mod_eval`, `mod_shutdown`.
- A script calls `(game/log "...")`; that runs a C function pointer your loader passed in. This is how Rust or C code exposes
  a native function to a script. Add more with `Plisp::register` (see `mod_init` in `src/lib.rs`).
- A script loads from disk, keeps state in an atom, and `(on-tick dt)` runs once per frame with a double.
- Reload: load a second script and it redefines `on-tick`; the state stays.
- Limits: 1,000,000 steps per call (change `STEP_BUDGET`) and a 64 MB heap (change `HEAP_CAP`). A runaway loop returns code 2 and the instance keeps working. A script
  error returns 1 with the message.
- 70,000 ticks in a row pass; no Rust panic crosses the C boundary; a NULL pointer gives -1.

Return codes are listed at the top of `src/lib.rs`.

## Build it

Start from this folder in a checkout of this repository. It is its own Cargo workspace, so a root `cargo test` does not build it.

```
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin
XWIN_ACCEPT_LICENSE=1 cargo xwin build --release --target x86_64-pc-windows-msvc
```

The DLL is `target/x86_64-pc-windows-msvc/release/plisp_mod_dll.dll` (about 3 MB). `.cargo/config.toml` links the C runtime
statically, so it needs no `VCRUNTIME140.dll`. On Windows with Visual Studio, plain `cargo build --release` should work (not tested).
`bash run.sh` builds the GNU target and runs `host/loader.c` under wine (needs `gcc-mingw-w64-x86-64` and `wine64`).
`cargo test` on Linux runs `tests/native.rs`, the same exports without wine.

## Use it in your own plugin

Copy `src/lib.rs` and `Cargo.toml` into your plugin crate and change the path dependency to a git dependency:

```
plisp-embed = { git = "https://github.com/playplisp/plisp", rev = "<commit>" }
calc-core = { git = "https://github.com/playplisp/plisp", rev = "<commit>", default-features = false }  # for `Metered` (the heap cap)
```

Notes for a real plugin:

- Memory cap: 64 MB (`HEAP_CAP` in `src/lib.rs`). A script that holds more gets code 4 and the instance keeps working. The cap works
  because the plugin installs calc-core's `Metered` allocator as the global allocator (3 lines at the top of `src/lib.rs`); `heap_cap` is
  refused without it. On a desktop host the cap is the only memory limit: the calculator's 216 KB soft limit does not apply to an instance.
  A 100,000-item vector fits; a script that doubles a string until it fills memory returns 4 after about 26 steps. The step budget counts one step per item a builtin handles, so a slow fill stops on steps (code 2) before the 64 MB cap. The cap counts the instance's own allocations, not the rest of your process.
  Memory a host function keeps (a cache, a `Vec` in a closure) counts against the cap too. If it pushes the instance over the cap, every
  call returns 4 until the host frees it or calls `Plisp::set_heap_cap`; `Plisp::error` says so. Keep host state outside calls, or size the cap for it.
- One p'lisp instance belongs to one thread. Call every export from the thread that called `mod_init`.
- `on-tick` is looked up in the namespace the last script left current.
- Do not call `mod_init` or `mod_shutdown` from inside the log callback.
- `plisp-embed` is not on crates.io yet (dry-run publish passes for `calc-core`, `plisp-nrepl`, `plisp-embed`, `plisp-capi`). Use the git dependency until it is published.
- Hosts that are not Rust (C, C++) use `plisp-capi` and `plisp.h`, the same engine behind a C ABI.
