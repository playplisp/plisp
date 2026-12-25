# plisp-embed

p'lisp as a library: instances with step budgets, heap caps, host functions and typed handles (LIB1).
The C surface is `include/plisp.h` (crate `plisp-capi`).

## Native stack: give eval a thread of at least 1 MB

p'lisp limits recursion by a count of nested evaluations (`MAX_EVAL_DEPTH`), not by the stack it has.
Deep recursion in a script therefore ends in an `Error` ("stack overflow") **as long as the thread has
enough native stack for that many frames**. On a thread with less, the process aborts with a native
stack overflow before the limit is reached. This is the behavior today; the API does not change it.

Measured minimums (x86_64 Linux, the worst of five probes: `(defn f [x] (f (inc x))) (f 0)`,
a 100 000 deep `(map inc ...)` chain, 100 000 nested `(+ 1 ...)` calls, a 100 000 deep `read-string`, and
deep `str` / `=` / `compare` of nested vectors):

| build of plisp-embed | aborts at | works at | recommended |
|---|---|---|---|
| release | 192 KB and below | 224 KB and above | 1 MB (4x margin) |
| debug | 1 MB and below | 2 MB and above | 8 MB |

Notes:
- A Windows main thread has 1 MB: fine for release, not for a debug build. Linux main threads have 8 MB.
- Your own host functions run on the same stack, so add what they need.
- Other targets and compilers may differ. Measure with your build if you go near the numbers.
- Step budgets and heap caps do not help here: they stop work, not stack use.

Run eval on a thread you size yourself:

```rust
use plisp_embed::{Config, Plisp};

const EVAL_STACK: usize = 1 << 20; // 1 MB for a release build; use 8 MB in debug builds

let result = std::thread::Builder::new()
    .stack_size(EVAL_STACK)
    .spawn(|| {
        // An instance is not Send: open it, use it and drop it on this thread.
        let p = Plisp::open(Config { step_budget: 1_000_000, heap_cap: 0 }).unwrap();
        let v = p.eval("(reduce + (range 100))");
        v.and_then(|v| p.to_int(v))
    })
    .unwrap()
    .join()
    .unwrap();
assert_eq!(result, Ok(4950));
```

`heap_cap: 0` means no cap. A non-zero `heap_cap` needs calc-core's `Metered` allocator installed as the global allocator, or `open` returns an error.

From C, create the thread with your platform's stack-size attribute (`pthread_attr_setstacksize`,
`CreateThread` with a stack size) and call `plisp_open`, `plisp_eval` and `plisp_free` on it.
