# plisp-ref

WS-PL's Clojure references for the pure services `reader`, `rand` and `hash`
(`docs/design/clojure-apps.md` §3.7, §6, §8.1; `docs/integration-contracts/pl-ap-contract.md` §2).
Owner: WS-PL. They are adopted from WS-AP's doubles in `apps/runner/doubles/plisp/` (answers to
WS-PL-5 and WS-PL-14). Same namespaces and signatures; only the docstrings differ.

- `reader`: Rust's word rule, no `:literal`, code-point offsets, `is_sep` whitespace.
- `rand`: xorshift32, wrapping 32-bit math.
- `hash`: FNV-1a stand-in until DG-5 picks the real hash.

## Run the tests

    bb --config /abs/path/to/plisp-ref/bb.edn test

## Next

- `h1` against the Rust services (the same cases on both) comes with PLAT-2.
- WS-AP's runner may now load `plisp-ref/src` in place of its doubles. That is WS-AP's choice and
  timing.
