# @playplisp/plisp

p'lisp is a small Clojure. This package runs it in WebAssembly, in the browser or in Node, inside a sandbox you
control.

Each instance gets a step budget and a heap cap, so a script can't hang your tab or use up its memory. A script
can't reach the page, the network or the file system. It can only call the functions you register for it.

It's the same language that runs on the p'lisp calculator, in the Godot plugin and in TIC-80 carts:
[playplisp.com](https://playplisp.com).

**Status: 0.1, early.** The API may change before 1.0.

## Install

```
npm install @playplisp/plisp
```

Or load it from a CDN, with no build step:

```js
import { open } from 'https://cdn.jsdelivr.net/npm/@playplisp/plisp@0.1/plisp.js';
```

## Use

```js
import { open } from '@playplisp/plisp';

const p = await open({ steps: 1_000_000, heapKb: 256 });

p.eval('(+ 1 2)');                        // 3
p.eval('(map inc [1 2 3])');              // [2, 3, 4]
p.eval('{:total 19 :ok true}');           // { total: 19, ok: true }

// Give scripts a function to call.
const prices = { A12: 7, B7: 12 };
p.register('shop', 'price', (sku) => prices[sku]);
p.eval('(reduce + (map shop/price ["A12" "B7"]))');   // 19

// A runaway script stops at its budget. The instance still works afterwards.
try {
  p.eval('(loop [] (recur))');
} catch (e) {
  console.log(e.status);                  // 'steps'
}
```

### In a page, with script tags

```html
<script type="module" src="https://cdn.jsdelivr.net/npm/@playplisp/plisp@0.1/auto.js"></script>
<script type="application/x-plisp">
  (println "hello from p'lisp")
</script>
```

The tags run in order, in one shared instance. Their output goes to the console. If you want them to call your
own functions, register those first:

```js
(window.plispSetup ||= []).push((p) => p.register('page', 'greet', (name) => alert(`hi ${name}`)));
```

Once the tags have run, `document` fires a `plisp-ready` event. Its `detail` is the instance.

## API

| Call | What it does |
|---|---|
| `await open(options)` | Makes a new instance. Options: `steps` (per call), `heapKb` (up to 256), `print` (gets what `println` prints; the default is `console.log`), `bigint` (integers always come back as BigInt) and `isolate` (described below). A limit of 0, or one you leave out, means no limit |
| `p.eval(src)` | Runs every form in `src` and returns the last value as JS |
| `p.evalEdn(src)` | The same, but returns the value as EDN text, which keeps every kind exact |
| `p.call(name, ...args)` | Calls a p'lisp function by name with JS arguments |
| `p.register(ns, name, fn)` | Lets scripts call `fn` as `(ns/name ...)` |
| `p.stepsUsed`, `p.heapBytes` | What the last call used, and what the instance holds now |
| `p.close()` | Frees the instance |
| `await load(source)` | Compiles the wasm from a URL, bytes or a `WebAssembly.Module`. `open` calls it for you. Use it when `plisp.wasm` isn't next to `plisp.js` |

Errors are thrown as a `PlispError`. Its `status` is `'error'`, `'steps'`, `'nomem'` or `'panic'`. After
`'steps'` or `'nomem'`, the instance keeps working. `'panic'` means something went wrong inside the runtime. That
ends every instance that shares its module, so open a new one. An instance opened with `isolate: true` has a
module of its own, so a fault in another instance can't end it.

### How values cross

| p'lisp | JS |
|---|---|
| `nil`, `true`, `false` | `null`, `true`, `false` |
| integers | numbers. An integer too big for a safe JS number comes back as a `BigInt` |
| strings, keywords | strings. `:total` becomes `"total"`, and object keys go in as keywords |
| vectors, lists, seqs | arrays |
| sets | `Set` |
| maps | plain objects, or a `Map` when a key isn't a string or keyword |
| ratios, decimals, functions | an `Exact` object holding the EDN text (`"1/3"`). `toNumber()` gives the nearest JS number |

p'lisp numbers are exact: `(+ 0.1 0.2)` is `0.3`. A JS number with a fraction goes in as an exact decimal. To keep
every kind exactly as p'lisp has it, use `evalEdn`.

Host functions are synchronous. If you need async work, have the script return what it wants as data, do the work
in JS, then call the script again.

## Limits in 0.1

- `heapKb` goes up to 256. Instances with a cap share one 256 KB budget, the same one the calculator has. An
  instance with no cap has no memory limit, but the step budget still applies.
- A host function's arguments and its answer can each be up to 64 KB, written as EDN.
- About 60 instances can be open at once.
- Errors don't include a line or column yet.

## Size

`plisp.wasm` is 1.4 MB, about 390 KB with brotli and about 490 KB with gzip. That's the whole language, with no
optional parts left out yet. A smaller build is planned.

## Content Security Policy

The page needs `'wasm-unsafe-eval'` in `script-src`. It does not need `'unsafe-eval'`.

## License

MIT. Questions: hello@playplisp.com.
