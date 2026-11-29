# Third-party `.cljc` libraries (test fixtures)

Real Clojure libraries, kept here so `calc-core/tests/cljc_libs.rs` can load them and
check their functions against Babashka (CADR-0170; the maintainer allowed EPL fixtures on
2026-11-26). They are test files only: nothing here is built into the calculator, the simulator
or the site.

| File | Source | Commit | License |
|---|---|---|---|
| `medley_core.cljc` | [weavejester/medley](https://github.com/weavejester/medley) `src/medley/core.cljc` | `5dd8b6848be90c73312b09baeee693a53536e719` | Eclipse Public License 1.0 or later. Copyright © James Reeves |

Each file is distributed under its own license, not this repository's. The EPL text, as medley ships it, is in `LICENSE-EPL-1.0.txt`; also at
<https://www.eclipse.org/legal/epl-v10.html>.

**Local changes.** `medley_core.cljc` has two added `:plisp` reader branches, each marked
`;; p'lisp local change`: in `editable?` and in `map-entry`. Their `:default` branches name JVM
classes, which p'lisp does not have (CADR-0170). Nothing else differs from the commit above.
