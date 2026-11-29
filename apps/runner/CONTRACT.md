# The bb app runner: contract (APR1-T0, frozen for APR1 batches 1 and 2)

Plan: `docs/plans/app-runner-1.md`. Design: `docs/design/clojure-apps.md` §3, §5;
`docs/design/workstream-harnesses.md` §6.1. A lane that must change this file stops and reports
(`workstreams.md` §4.2).

## 1. Commands

All commands run from the repo root.

| Command | Does |
|---|---|
| `bb --config apps/bb.edn ap:test` | The gate: unit tests, every transcript under `apps/*/test/transcripts/` and `apps/runner/test/transcripts/`, negative fixtures included. Exit 0 if all pass |
| `bb --config apps/bb.edn ap:run <file.edn>...` | Run the named transcripts; print a report; exit 0 if all pass, 1 if one fails, 2 on a usage or transcript-format error |
| `bb --config apps/bb.edn ap:run --bless <file.edn>` | Run, then write the file back with each step's `:expect` set to the actual result (comments in the file are lost) |
| `bb --config apps/bb.edn ap:required` | Write `apps/runner/functions/required.edn` from `apps/*/src` (APR1-T3) |

APR2 adds `bb --config apps/bb.edn ap:spec` (§9) and the `:eval` double (§8); both extend this
contract and change nothing in §1–§7. CRT1 (`docs/plans/cartridges-1.md`) adds the store double
(§10, on only for a transcript with a top-level `:store`) and the `rand` and `hash` doubles
(§11); they change nothing in §1–§9.

## 2. Transcript

One EDN map per file.

| Key | Required | Value |
|---|---|---|
| `:app` | yes | Fully qualified symbol of the var `defapp` defined, e.g. `plisp.counter.app/counter`. Unit tests may pass the app map itself instead of a symbol |
| `:paths` | yes | Source directories, relative to the repo root, added to the classpath |
| `:cx` | no | Merged over the default `cx` (§3). Its `:caps`, if present, must be a map (CADR-0049 rule 3), else `:transcript/format` |
| `:timeout-ms` | no | Per handler call; default 2000 (`clojure-apps.md` §4: hung after 2 s) |
| `:steps` | yes | Vector of steps (below) |

A step has exactly one of `:init`, `:event` or `:alarm`.

| Step | Calls | Records |
|---|---|---|
| `{:init {}}` | `(init cx)` | `:model` `:effects` `:subs` `:view` |
| `{:event ev}` | `(update model ev cx)` | `:model` `:effects` `:subs` `:view` |
| `{:alarm {}}` | `(on-alarm saved cx)`, `saved` = `(:saved cx)` | `:saved` `:effects` (headless: no `:subs`, no `:view`, model unchanged) |

- `:cx` on a step is merged (shallow `merge`) into the running `cx` before the call, and stays
  for later steps.
- `:saved` is passed in `cx` to `init` and `on-alarm` only. The runner removes it for `update`
  (`clojure-apps.md` §3.2).
- `:subs` is `((:subs app) model)` after the call, or `{}` if the app has no `:subs`.
- `:view` is `((:view app) model (:screen cx))` after the call, or `nil` if the app has no
  `:view`.
- The first step must be `:init` or `:alarm`. An `:event` step before any `:init` is a
  transcript-format error.
- **One transcript per file, read with `clojure.edn`.** Text after the map is a
  transcript-format error. `--bless` writes plain EDN (`*print-namespace-maps*` false).
- **Isolation.** `ap:run` and `ap:test` run each transcript file in a fresh `bb` process, so
  one transcript's `:paths` and loaded namespaces never reach another.
- **Classpath.** The runner adds `:paths`, `apps/runner/doubles`, and `plisp-ref/src` when that
  directory exists (WS-PL's references, `docs/design/clojure-apps.md` §3.7).
- **The child's exit code and result marker.** The child ends its output with a newline and
  the line `@@APR1-RESULT <nonce> <code> <file>`. `<nonce>` is a random value the parent gives
  the child on stdin, so app code cannot print a valid marker. A file passes only if the child
  exits 0 and its marker with the right nonce says 0 (under `--bless`, a FAIL report with exit 0 is fine). Any other exit code,
  or no marker, is a failure, and the runner prints the file and the code. The parent hides the
  marker line.
- **The subset lint** runs once per `ap:run` or `ap:test` invocation, over the union of the
  files' `:paths`. It only warns until WS-INT-3 is answered.
- **The bb executable** is `$BB` if set, else the running interpreter (its command path from
  `java.lang.ProcessHandle`, which works on Linux, macOS and Windows), else `bb` from `PATH`. A
  bb that cannot start is exit 2 for that file.
- **Paths** in `:paths` and the runner's own directories (`apps/runner/doubles`, `plisp-ref/src`)
  resolve against the repo root, never the cwd; an absolute path stays as it is.
- **Load is timed.** Loading the app namespace runs under `:timeout-ms` too (`:app/hung`).
- **Everything a handler returns is realized** (fully printed) inside the timed call, so lazy
  work counts toward `:timeout-ms` and an infinite value is `:app/hung`, never a hung runner.
- **Transcripts are EDN** (`clojure.edn`). A keyword whose name starts with a digit (`:k/7`)
  is not valid EDN, so fixtures name keys `:k/d7`. The real keymap keywords are WS-PL's
  (`docs/design/clojure-apps.md` §3.4 calls `:k/7` illustrative); they must be valid EDN.
- **Transcript-format errors** (no `:app`, no `:paths` vector, no or empty `:steps`, a step
  with zero or two of `:init`/`:event`/`:alarm`, an `:event` before any `:init` step even if an
  `:alarm` step came first, an `:expect` or step `:cx` that is not a map, a `:timeout-ms` that is
  not a positive integer) make `read-transcript` and
  `run-transcript` throw `ex-info` with `{:type :transcript/format}`. They are not app errors.
- A hung handler's thread cannot be stopped on JDK 25 (`Thread.stop` is gone). The runner runs
  each handler call on a daemon thread, reports `:app/hung` after `:timeout-ms`, abandons the
  thread and goes on. The abandoned thread uses a core until the process exits.

`:expect` on a step is a map with any of `:model :effects :subs :view :saved :error`. Each
present key is compared with `=` against the actual value. A key that is absent is not compared.

## 3. Default `cx`

```clojure
{:now 0 :wall nil :wall-gap? false :saved {}
 :screen {:w 128 :h 64 :depth 1 :layout :tiny}          ; CADR-0046
 :caps {} :prefs {} :device {}
 :power {:source :usb :charging? false :level nil}
 :sound {:volume 50 :output :speaker}
 :services 4}
```

## 4. App errors

An app error stops the transcript, as on the device. Later steps are reported as skipped and do
not count as failures. A step whose `:expect` has `:error k` passes if the actual error kind is
`k`; it fails on any other kind or on no error. A step without `:expect :error` fails on any
error.

The actual value for an error step is `{:error <kind> :message <string>}`; only `:error` is
compared, even if `:expect` also names `:message`. `report` prints the actual `:message`
for every error step. Other keys in that step's `:expect` (`:model` …) are compared against the absent
actual and fail, so an error step expects `:error` only.

- An app with no handler for a step (no `:on-alarm` for an `:alarm` step) is `:app/crash`.
- `on-alarm`'s returned saved map is recorded, not written back into the running `cx`.
- `--bless` exits 0 after it writes the file, or 2 on a transcript-format error.

| Kind | When | Checked by |
|---|---|---|
| `:app/crash` | A handler threw | `core` (APR1-T1) |
| `:app/hung` | A handler ran past `:timeout-ms` | `core` (APR1-T1) |
| `:app/bad-return` | `init`, `update` or `on-alarm` did not return a 2-vector whose second item is a vector | `core` (APR1-T1) |
| `:load/failed` | The app namespace did not load, or `:app` does not resolve to a map | `core` (APR1-T1) |
| `:load/missing-ref` | The app requires a `plisp.*` namespace that is not on the classpath (a `plisp-ref/` function WS-PL has not built). A missing namespace in the app's own package (the first two segments of the app's namespace, `plisp.<app>.*`) is `:load/failed`; the `plisp-ref/` references (`plisp.gfx`, `plisp.num` …) never sit inside an app's package | `core` (APR1-T1) |
| `:effect/malformed` | An effect is not a vector with a keyword first, or `:store/put` (2 arguments), `:store/delete` (1) or `:link/send` (1) has the wrong number of arguments | `checks` (APR1-T2) |
| `:effect/unknown` | The effect kind is not in `clojure-apps.md` §3.6 | `checks` (APR1-T2) |
| `:effect/not-allowed` | The manifest does not allow the kind (§5 below) | `checks` (APR1-T2) |
| `:effect/limit` | `:store/put` value over the key's byte cap, or `:link/send` over 512 bytes (`pr-str`, UTF-8) | `checks` (APR1-T2) |
| `:subs/bad` | The value is not a map (`nil` included), `:frames` not an integer 0–20, `:timer` not `nil` or an integer, `:link` not `nil` or a keyword (`false` is bad), or another key | `checks` (APR1-T2) |
| `:draw/not-a-list` | `view` returned something other than a vector | `checks` (APR1-T2) |
| `:draw/unknown-command` | A command head is not one of §5's | `checks` (APR1-T2) |
| `:draw/bad-args` | Wrong arity, a non-integer coordinate, an unknown `:ink`, a dither level outside 0–16 | `checks` (APR1-T2) |
| `:draw/limit` | Over 512 commands (group nodes not counted), a text over 64 characters, or groups nested more than 4 deep | `checks` (APR1-T2) |

## 5. Manifest rules for effects (`clojure-apps.md` §3.6)

| Effect kinds | Allowed when |
|---|---|
| `:store/put` `:store/delete` | The key is in `(:store manifest)` |
| `:alarm/set` `:alarm/clear` | `:alarm` in `:uses` |
| `:badge/set` `:badge/clear` | `:badge` in `:uses` |
| `:sfx` `:chip/note` `:chip/off` `:chip/song` `:chip/wave!` `:sound/play` `:sound/stop` | `:sound` in `:uses` |
| `:link/send` | `:link` in `:uses` |
| `:eval/start` `:eval/cancel` `:eval/set-vars` | `:eval` in `:uses` |
| `:clock/set-wall` | `:clock/set` in `:uses` |
| `:log` | Always |
| `:app/launch` `:app/return` `:app/end` `:prefs/set` `:power/off` `:input/overlay` | `:system` in `:uses` |

`:requires` is not checked (installer only). A malformed manifest never throws: `:uses` is
read as a set of whatever collection it is (`nil` = empty), and a `:store` that is not a map, or
a cap that is not a positive integer, allows no key.

## 6. Draw commands (`clojure-apps.md` §5)

Each may end with one options map; `:ink` in it is `:black`, `:white` or `:xor`.

| Command | Positional arguments |
|---|---|
| `[:clear]` | none, or one of `:white` `:black` |
| `[:rect x y w h]` `[:fill x y w h]` `[:invert x y w h]` | four integers |
| `[:line x0 y0 x1 y1]` | four integers |
| `[:text x y s]` | two integers, a string of at most 64 characters (Unicode code points, not UTF-16 units) |
| `[:sprite id x y]` | a keyword, two integers |
| `[:dither x y w h level]` | five integers; level 0–16 |
| `[:group opts & cmds]` | an options map (`:at [dx dy]`, `:clip [x y w h]`, integers), then commands |

## 7. Namespaces and functions

| Function | Returns | Task |
|---|---|---|
| `plisp.runner.core/default-cx` | The map in §3 | T0 |
| `(plisp.runner.core/read-transcript file)` | The transcript map, or throws `ex-info` with `{:type :transcript/format}` (a missing or unreadable file too) | T1 |
| `(plisp.runner.core/run-transcript t)` | `{:pass? bool :steps [{:index i :step step :actual map :status :pass\|:fail\|:skipped :diff {k {:expected e :actual a}}}]}` | T1 |
| `(plisp.runner.core/report result)` | A string, human-readable; for each failed step: index, key, expected and actual, pretty-printed | T1 |
| `(plisp.runner.core/-main & args)` | Returns the exit code (§1) as an integer; does not call `System/exit` (the `bb.edn` task does) | T1 |
| `(plisp.runner.checks/check-effects manifest effects)` | `nil`, or `{:error kind :message s}` for the first bad effect | T2 |
| `(plisp.runner.checks/check-subs subs)` | `nil`, or an error map | T2 |
| `(plisp.runner.checks/check-draw-list cmds)` | `nil`, or an error map | T2 |
| `(plisp.runner.lint/required-functions dirs)` | Sorted vector of fully qualified symbols (`clojure.core/map`, `clojure.string/join`) that the `.clj` files under `dirs` use, special forms as bare symbols (`if`, `let*`) | T3 |
| `(plisp.runner.lint/subset-lint required supported)` | `{:missing [syms] :warn? bool}`; `supported` `nil` means WS-RT's list is absent: `:warn? true` | T3 |

Function lists live in `apps/runner/functions/` until WS-INT rules on `rt-ap-contract.md` Q1:
`required.edn` (WS-AP writes it) and `supported.edn` (WS-RT's, absent today). Both are
`{:vars [sym ...]}`.

## 8. The `:eval` double (APR2-T0, frozen for APR2; implemented by APR2-T5)

A double of WS-PL's `eval` service (`docs/design/clojure-apps.md` §6; `pl-ap-contract.md` §4),
answered by `tools/oracle.bb` (WS-RT's, used as it is) run as a command. Plan:
`docs/plans/calc-pure-1.md` §3. Code: `plisp.runner.eval` (stub docstrings are part of this
contract). The Calculator side: `apps/calc/CONTRACT.md` §6.

**No sandbox: trusted input only** (Windows bounce review, 2026-11-20). The oracle evaluates the
source with full bb rights (files, processes). The double is for transcripts and key scripts in
this repo, never for untrusted source.

**Arguments survive the platform shell.** Windows `bb.exe` glob-expands an argument such as `*1`
or `a?b` into file names, even when Java quotes it (a build machine, three merge-gate bounces). So an
argument is trimmed, and if it is then a single bare token with `*` or `?`, it is sent as
`(do <token>)` (`oracle-arg`): a pattern that starts with `(` matches no file name in the repo,
and `(do *1)` has the same value as `*1`. Whitespace does not protect an argument. A
multi-form source with a glob char (already a `trailing input` error) is sent as it is and may
still glob on Windows until WS-RT-8. Forms that start with `(` are sent unchanged, so their error
positions do not move. The clean fix is WS-RT-8 (a stdin or file mode in `tools/oracle.bb`).

### 8.1 Turning it on

A transcript may have `:eval`: `:manual` (the default: APR1 behaviour, `:eval/*` effects are
only checked and recorded; the transcript feeds answers itself as `:event` steps) or `:oracle`
(this section). Any other value is a transcript-format error.

### 8.2 State

The double keeps `{:vars {sym printed-string}}`, starting `{:vars {}}` (`new-double`). Only the
symbols of `var-order`, `[ans *1 *2 *3 m]`, are kept; values are the printed strings the oracle
gives (a value in a set-vars that is not a string is `pr-str`'d).

### 8.3 `[:eval/start id src opts]`

1. Args = `(definitions vars)`, then `src`, then `"@m"` (`oracle-args`). `definitions` gives, in
   `var-order`, `(def ans '<v>)`, `(def *1 '<v>)` … and `(reset! m '<v>)` (the printed value, quoted, so a
   list or a symbol binds as itself; a plain number literal is not quoted, which gives the same
   value); a value that is an
   integer with a BigInt `N` suffix loses the `N` (the oracle rejects `N` literals; the value is
   the same).
2. Run `<bb> tools/oracle.bb ARGS...` from the repo root (`<bb>` as in §2, "The bb executable"),
   with the transcript's `:timeout-ms` (default 2000). Past it, the process is destroyed and the
   step ends with `:eval/double`.
   The output is one line per arg. Exit 2 (prelude failure), or a line count other than
   `(count args)`, is a double failure: the step ends with the error kind `:eval/double` and the
   output as its message (it stops the transcript like an app error, but it is the harness's).
3. `answer`: the line at index `(count definitions)` is the result, the last line is `@m`. A
   definition line that is `!! …` is ignored (that var stays unbound for this run).
   - Result `!! <message>` → event `[:eval/error id {:message <message>}]`; vars: `m` := the
     `@m` line unless it is `!! …`; nothing else changes.
   - Else → `printed` = the line. Unless `(:bind? opts)` is false: `*3` := old `*2`, `*2` := old
     `*1` (only those present), `*1` := `printed`, `ans` := `printed`. `m` := the `@m` line
     unless it is `!! …` (then `m` keeps its value).
     Event `[:eval/done id {:printed printed :vars <all recorded vars after the update>}]`.
   - The double never gives `:value` (it cannot rebuild values from text) nor `:kind`. Apps read
     `:printed` and `:message` only in APR2.
4. `opts` keys the double reads: `:bind?` (default true). `:bind? false` is APR2's addition to
   the service (MC never binds `ans`, CONTRACTS.md §12.8 #10); filed as an open question with
   WS-PL in the APR2-T0 report.

### 8.4 `[:eval/set-vars vars]`

`vars` := `(select-keys vars var-order)`, values as strings. No event. It replaces the recorded
vars (the next start defines exactly these).

### 8.5 `[:eval/cancel id]`

No event: the double answers at once, so a cancel always comes after the answer. To test cancel,
busy and stale answers, use `:eval :manual` and feed `[:eval/cancelled id]` yourself.

### 8.6 Order

The effects of a step are handled in their vector order (a set-vars before a start in the same
vector applies to it). Each answer event is queued. After the step is recorded (and its `:expect`
compared), the queued events are delivered one at a time as **synthetic steps** `{:event ev}`
with the running `cx`, in order, **before the transcript's next step**. A synthetic step's own
`:eval/*` effects are handled the same way (first in, first out). More than 16 synthetic steps
after one transcript step is `:eval/double` ("eval loop").

### 8.7 Result shape

`run-transcript`'s `:steps` gets an entry for each synthetic step right after its parent:
`{:index i :synthetic n :step {:event ev} :actual … :status …}`, where `i` is the parent's index
and `n` counts from 1. Non-synthetic entries have no `:synthetic` key. A synthetic step has no
`:expect` of its own; it is `:pass` unless it ends in an error (then as §4: the run stops). The
report names it `step i.n`.

### 8.8 Expecting it: `:expect-eval`

A step may have `:expect-eval`, a map with any of `:events :model :effects :subs :view`:
`:events` is compared with `=` against the vector of synthetic events delivered after this step
(`[]` if none); the other keys against the last synthetic step's actual (absent if none). A
mismatch fails the parent step, with diff keys `:eval/events`, `:eval/model`, `:eval/effects`,
`:eval/subs`, `:eval/view`. `--bless` writes `:expect-eval` for every step that had synthetic
steps. `:expect-eval` on a transcript without `:eval :oracle` is a transcript-format error.

### 8.9 Functions (`plisp.runner.eval`)

| Function | Returns |
|---|---|
| `var-order` | `'[ans *1 *2 *3 m]` (data) |
| `(new-double)` | `{:vars {}}` |
| `(definitions vars)` | Vector of form strings (§8.3 step 1) |
| `(oracle-args vars src)` | `(conj (definitions vars) src "@m")` |
| `(run-oracle args)` | Vector of output lines; throws `{:type :eval/double}` (§8.3 step 2) |
| `(answer state start-effect lines)` | `[state' event]`, pure (§8.3 step 3) |
| `(handle state effect)` | `[state' events]` (§8.3–§8.5) |

**The calculator's own functions and words (CLC1-T6).** When the source names `sq`, `sqrt`, `pow` or
`%`, the double defines them first (`calc-builtins`, one form): the oracle has none. They are enough
for `tests/keys`, not a second implementation. The message "Divide by zero" becomes "÷ by zero",
calc-core's words. A root that is not exact gives `:approx? true` in the done map, anything else `:approx? false`.
The event's `:vars` is `{:ans s :m-nonzero? b}` (`report-vars`, docs/CONTRACTS.md §20.2), not the recorded
vars; `ap:spec` gives the same map as `(:eval cx)`. A `:view` that returns a map is checked as a
Calculator view (`checks/check-calc-view`, docs/CONTRACTS.md §20.4). Everything else
about errors and decimals is the oracle's: for example, a decimal division that does not end is an
error there and a ratio in calc-core.

`plisp.runner.core` calls `handle` from `run-steps` when `(:eval t)` is `:oracle`; that hook and
the `:eval`/`:expect-eval` validation are APR2-T5's only changes to `core.clj`.

## 9. `ap:spec` (APR2-T0, frozen for APR2; implemented by APR2-T5)

`bb --config apps/bb.edn ap:spec [--verbose] [file.toml ...]`: the Rust Calculator's key scripts
run through the Clojure Calculator. Code: `plisp.runner.spec` (stub docstrings are part of this
contract). The token map and what the app provides: `apps/calc/CONTRACT.md` §4.2, §8.

### 9.1 Scope

- Files: the named ones, else every `tests/keys/*.toml`, sorted by name (WS-INT's; read only).
- `menu.toml` and `power.toml` are shell cases (APP-3): each of their cases is reported pending
  `:shell-only` and is not run.
- Every other case is run. Today that is 319 cases in 6 files (continue 39, editing 70, forms 20,
  memory 50, rev5 105, spacing 35); 146 of them have no `=` key.

### 9.2 The TOML subset (`parse-keys-toml`)

Blank lines; `#` comments (whole line, or after a value); the headers `[[case]]`,
`[[session]]`, `[[session.case]]`; `key = value` with a basic string (`"…"`, escapes `\"`
`\\` `\n` `\t` `\uXXXX`), a literal string (`'…'`), an integer or `true`/`false`. Case keys:
`name`, `keys` (both required), `screen`, `result`, `history`, `pending`,
`power_cycle_before` (→ `:power-cycle-before`). A session has `name` only. Anything else (another
header or key, a `[[session.case]]` outside a session, a missing `name` or `keys`) is
`{:type :spec/format}`.

### 9.3 A case as a run

- **Ids:** a top-level case's id is its `name`; a session case's id is `<session>/<case>`.
- A top-level case is one fresh run: the app's `init` with the default `cx` (§3), then the
  case's items. A session is one run: `init` once, then each case's items in order, the model and
  the bridge state carried on.
- **Driving:** through the same checks as a transcript (`checks/check-effects`, `check-subs`,
  the timeout), with the `:eval :oracle` double (§8). `ap:spec` may build one transcript per
  run for `run-transcript`, or its own loop over the same functions; either way each case's
  fields are read after its last item and that item's synthetic eval steps.
- **The bridge** (the system around the app; state `{:off? false :now 0}`):
  - `[:spec/hold-c]`: off → deliver `[:app/resume]`, `:off?` false (a hold that wakes only
    wakes). On → deliver `[:power/sleeping]`, `:off?` true.
  - `[:spec/wait ms]`: `:now` += ms (the `cx` of later steps); then, if the app's last `:subs`
    has a `:timer` ≤ `:now`, deliver `[:timer]`.
  - Any other item while `:off?`: deliver `[:app/resume]` instead of it, `:off?` false (§14.10
    #6: any key only wakes).
  - Otherwise deliver the item as an `:event`.
- **`power_cycle_before` (CLC1-T6):** before the case's items, unless the bridge is off already,
  the app gets `[:power/sleeping]`; its model goes; `:init` runs with the `:store/put` values of the
  run as `:saved`, and the time starts at 0. The eval double keeps its vars, as the evaluator's
  environment outlives the app (CADR-0117 decision 4). No case is pending `:needs-persistence` now.

### 9.4 Fields and verdicts (`judge`)

- Actual: `screen` = `(first (plisp.calc.app/screen model))`, `result` = its second line,
  `history` = `(count (:session/history model))`; while the bridge is `:off?`, screen and result
  are `""`.
- Only the fields the case names are compared, with `=`. **Pass:** every named field matches and
  the run had no error. **Fail:** otherwise, unless the pending rule below applies.
- An app error stops the run: that case gets `{:error …}` as its actual; the rest of the session
  is not run and each of its cases fails with "not run: app error in <id>".

### 9.5 Pending

A case is pending **only** with a reason from the fixed list `pending-reasons`:

| Reason | Given by | Relaxes |
|---|---|---|
| `:needs-result-views` | the table | `result` only (Decimal or Scientific view, SHIFT `=`, DCLICK) |
| `:needs-num-format` | the table | `result` only (hidden BigInt `N`; any printing the oracle does differently) |
| `:needs-error-text` | the table | `result` only (calc-core error texts: "÷ by zero", "too big", "sqrt of a negative number" …) |
| `:needs-calc-builtins` | the table | `result` only (`% sq pow sqrt`: the oracle lacks them, DIVERGENCES) |
| `:pending-in-rust` | a TOML `pending = "…"` on the case | `result` only (§12.7) |
| `:needs-persistence` | ap:spec, from `power_cycle_before` | not run |
| `:system-off` | the table | every field (a rule the system now owns, e.g. `shift-hold-c-is-ac-not-off`) |
| `:blocked-by` | ap:spec, in a session | every field (below) |
| `:shell-only` | ap:spec, by file | not run |

**A blocked case shows its hidden diff.** A case pending `:blocked-by` is not counted as a
failure, but the report prints any field mismatch it hides, so no failure is invisible.

**A case compares at least one field.** A case with none of `screen`, `result` or `history` is a
`:spec/format` error.

**An app error is never pending** (batch-1 review, 2026-11-20). If the actual has `:error`
(`:app/crash`, `:app/hung`, an effect or draw-list error), the case is `:fail` whatever its
reason, and it never starts or joins a `:blocked-by` block. A reason relaxes field mismatches
only. A block starts only from a case that is pending for a field mismatch.

- **The table** is `apps/calc/test/spec-pending.edn`: an EDN map, case id → reason (APR2-T6
  fills it). `read-pending` accepts only `table-reasons`; an unknown reason, a reason ap:spec
  gives itself, or an id that names no in-scope case is a format error (exit 2).
- **Verdict with a reason:** if every named field matches, the case is `:pass` and `:stale?`
  true (listed, so the table can shrink; the exit code does not change). Otherwise, if every
  mismatched field is relaxed by the reason, `:pending`; else `:fail` (a wrong screen is a fail
  even under a result-only reason, §12.8 #15).
- **`:blocked-by`** (§12.8 #15): in a session, after a case that ends `:pending` with a
  `result`-relaxed mismatch, every later case that would fail is pending `:blocked-by` with the
  blocking id. The block ends at a case whose keys start with `AC` (that case and the ones after
  it are judged normally), and a pending case whose keys end in `SHIFT MR` never starts a block.

### 9.6 Output and exit

- Per case (with `--verbose`, or always for fail, pending and stale): `PASS|FAIL|PENDING <file>
  <id> [<reason>]`, then for a fail or pending each compared field as `  <field> expected <e>
  actual <a>`.
- Then `pending by reason: <reason> <n>, …` and the last line
  `ap:spec: <p> pass, <f> fail, <n> pending (<total> cases, <s> stale)`.
- Exit 0 when nothing fails (pending is fine); 1 when a case fails; 2 on a usage error, a TOML
  format error, an unknown token in an in-scope file, a bad pending table, or an app that does not
  load.

### 9.7 Functions (`plisp.runner.spec`)

| Function | Returns |
|---|---|
| `result-only-reasons`, `all-field-reasons`, `pending-reasons`, `table-reasons` | Sets (data) |
| `(parse-keys-toml text)` | Vector of units `{:name :session? :cases}` (§9.2) |
| `(notation->items s)` | Vector of raw events and `[:spec/hold-c]`, `[:spec/wait ms]` (`apps/calc/CONTRACT.md` §4.2) |
| `(read-pending file)` | Map id → reason; `{}` for a missing file |
| `(judge case actual reason)` | `{:status :diff :stale?}` (§9.4, §9.5) |
| `(run-spec opts)` | `{:cases [...] :counts {:pass :fail :pending}}` |
| `(report result)` | String (§9.6) |
| `(-main & args)` | Exit code; does not call `System/exit` |

## 10. The store double (CRT1-T0, frozen for CRT1; implemented by CRT1-T2)

A double of WS-PL's `store` service with CADR-0058's refusal rules (accepted, ASK-0037). Plan:
`docs/plans/cartridges-1.md` §3. Code: `plisp.runner.store` (pure; the stub docstrings are part
of this contract) and the hooks in `plisp.runner.core` (`run-steps`, validation, `--bless`),
which are CRT1-T2's only changes to `core.clj`. Fixture: `apps/runner/test-apps/saver`
(`plisp.saver.app/saver`, which ignores the refusal, and `saver-react`, which records it).
Transcripts: `apps/runner/test/transcripts/store/` (CRT1-T2); unit tests: `plisp.runner.store-test`.
Where this section is silent, CRT1-T2's choices hold: a non-map `:saved` from `on-alarm` is
`:app/bad-return`; `:store {:refuse x}` with an `x` that is not a boolean or a keyword is a
transcript-format error; held events have their own cap of 16; an `:evict` first step does
nothing. Only an `:evict` step's control can refuse the last retry, and `:alarm` ends a live
model (a deliberate narrowing of CADR-0058 for the double, which avoids WS-PL's open rule on an
alarm during a resident model).

### 10.1 Turning it on

A transcript turns the double on with a top-level `:store`: a map, key → EDN value, the store's
committed contents before the first step (`{}` for an empty store). Without `:store`, nothing in
this section applies, and the runner behaves as in §2–§9 (every APR1 and APR2 transcript is
unchanged). With `:store`:

- `:saved` in the transcript's `:cx` or in a step's `:cx` is a transcript-format error: the
  double gives `:saved` (§10.7).
- `:store` on a step, `{:evict {}}` steps and `:expect-store` are allowed. Without the double,
  each of them is a transcript-format error.
- A step has exactly one of `:init`, `:event`, `:alarm` or `:evict`.
- **An `:event` step needs a live model:** after an `:evict` or an `:alarm` step (both end the
  model, §10.6), the next `:event` needs an `:init` step first, else a transcript-format error.

### 10.2 State and terms

- An **entry** is `[:store/put k v]` or `[:store/delete k]`. A **transaction** is a vector of
  entries, at most one per key.
- The double's state is `{:store {k v} :carried tx :held [event …]}` (`new-store`): the
  committed store, the **carried writes** (CADR-0058 Decision 4) and the **held** app events
  (§10.5).
- A **control** is a step's `:store` map: `{:refuse true}` (reason `:refused`, `default-reason`)
  or `{:refuse r}` with `r` a keyword (reason `r`). The real reasons are a closed list that
  WS-PL names (CADR-0054 decision 3); the double takes any keyword.

### 10.3 Which calls make a transaction

For each handler call of a live model (an `:init` step, an `:event` step, and every synthetic
step, §10.9):

1. The call's own transaction is its `:store/put` and `:store/delete` effects, in their order,
   one entry per key (a later effect for the same key replaces the earlier entry in its place)
   (`call-tx`). Effects are checked first (§4, §5): an effect error stops the transcript and no
   transaction runs.
2. Not empty: the transaction tried is the carried writes, then the call's entries, an entry
   for a key already present replacing it in place (`merge-tx`).
3. Empty, the event is `[:app/suspend]` or `[:power/sleeping]`, and the carry is not empty: a
   **retry**: the carried writes alone.
4. Otherwise: no transaction. A control on that step does nothing.

### 10.4 Commit or refuse

- **No control** (or `{:refuse false}`): the transaction commits: `:store/put` assocs,
  `:store/delete` dissocs (`commit`); the carry becomes `[]`.
- **A control that refuses:** the store does not change; the carry becomes the transaction
  tried; the step records `:refused [keys reason]` and the shell event
  `[:sys/store-refused app-id keys reason]` in `:notices` (`app-id` is the manifest `:id`).
  `keys` is `(tx-keys tried)`: the carried keys first in their order, then the call's new keys
  in effect order (CADR-0058 Decision 1).
- For a refused handler call that is **not a retry**, the app gets `[:store/refused keys
  reason]`: as the first synthetic step after this step (§10.9), or, when the call's event was
  `[:app/suspend]` or `[:power/sleeping]`, held (§10.5). A refused retry gives the shell event
  only (CADR-0058 Decision 1).
- A control applies to the step's own call only. Synthetic steps never get a control: their
  transactions commit.

### 10.5 Held events

An app event from a refusal at `[:app/suspend]` or `[:power/sleeping]` is appended to `:held`
(CADR-0058 Decision 5). Before the next transcript step whose event is `[:app/resume]`, the
runner delivers the held events in order as synthetic steps (`take-held`), then runs the step.
Held events are dropped when the model ends (§10.6).

### 10.6 The model ends

The model ends at an `{:evict {}}` step, at an `:alarm` step, and at an `:init` step when a
model is live (CADR-0058 Consequences: "keeps carried writes until the transcript's model ends
(a new `:init` step, or an `:alarm` step)"). The double does not run `on-alarm` beside a live
model, because that rule is open with WS-PL (CADR-0058 Decision 4, "Open rule for WS-PL").
`end-model`:

1. The held events are dropped.
2. If the carry is not empty: the **last retry**, the carried writes alone. Only an `:evict`
   step's control can refuse it: then the writes are dropped and the step records the notice
   (the shell's "Changes lost"). At `:init` and `:alarm` steps it commits.
3. The carry is `[]` either way, and there is no model until the next `:init`.

An `:evict` step calls no handler. It records `:store`, `:carried` and `:notices` only. It
stands for "the app was evicted": the transcript sends `[:app/suspend]` before it as an `:event`
step if the app should see one (`docs/design/clojure-apps.md` §4).

### 10.7 `:saved`

For `:init` and `:alarm` steps, `(:saved cx)` is `(select-keys store (keys (:store manifest)))`
(`saved`), read after §10.6. An `:event` step still gets no `:saved` (§2).

### 10.8 `on-alarm`

The transaction of an `:alarm` step is the difference between the `:saved` passed in and the
saved map returned (`alarm-tx`): `:store/put` for each key whose value is new or changed,
`:store/delete` for each key that is gone, ordered by `(pr-str k)` (the real order is WS-PL's,
CADR-0058 Decision 1). Its keys are checked as `:store/put` effects (§4, §5): an undeclared key
is `:effect/not-allowed`, a value over its cap `:effect/limit`. Not refused: it commits.
Refused: it is dropped at once (store and carry unchanged), the step records `:refused` and one
notice, and there is never an app event (CADR-0058 Decision 4, "A headless alarm").

### 10.9 Records and synthetic steps

- With the double on, every step's actual (and every synthetic step's) also has `:store` (the
  committed store after that call), `:carried`, `:notices` (a vector, `[]` if none) and, when
  that call's transaction was refused, `:refused [keys reason]`. A key that is absent compares as
  `nil`, so `:expect {:refused nil}` says "not refused". `:expect` may name any of them.
- **Synthetic store steps** follow §8.6–§8.7: `{:event [:store/refused keys reason]}` entries
  with `:synthetic n` after their parent. After one step, the store event comes first, then the
  `:eval` answers (CADR-0058 Decision 1: "before any other event"). Held events delivered before
  a step (§10.5) are entries with `:synthetic n` and `:before true`, listed before that step's
  own entry; the report names them `step i.-n`. Store and eval synthetic steps share the cap of
  16 after one step.
- **`:expect-store`** on a step: a map with any of `:events` (the store events delivered after
  this step, `[]` if none), `:before` (the held events delivered before it, `[]` if none), and
  `:model :effects :subs :view :store :carried :refused :notices`, compared against the last
  synthetic step after this step (absent if none). Diff keys `:store/events`, `:store/before`,
  `:store/model` …. `--bless` writes `:expect-store` for each step that had store synthetic
  steps.

### 10.10 Functions (`plisp.runner.store`)

| Function | Returns |
|---|---|
| `default-reason` | `:refused` (data) |
| `(new-store contents)` | `{:store contents :carried [] :held []}` |
| `(reason control)` | The reason keyword, or nil (§10.2, §10.4) |
| `(call-tx effects)` | The call's entries (§10.3 step 1) |
| `(merge-tx carried tx)` | The transaction tried (§10.3 step 2) |
| `(tx-keys tx)` | Its keys, in order |
| `(commit store tx)` | The store map after `tx` |
| `(saved state manifest)` | `:saved` (§10.7) |
| `(alarm-tx saved-in saved-out)` | §10.8 |
| `(handle-call state call)` | `{:state :refused :notices :deliver}` (§10.3–§10.5) |
| `(end-model state app-id control)` | `{:state :notices}` (§10.6) |
| `(handle-alarm state alarm)` | `{:state :refused :notices}` (§10.8) |
| `(take-held state)` | `[state' events]` (§10.5) |

## 11. The `rand` and `hash` doubles (CRT1-T0, frozen for CRT1; implemented by CRT1-T1)

**Now WS-PL's references** (2026-11-20, WS-PL-14 accepted): `plisp-ref/src/plisp/{rand,hash}.clj`,
adopted with the same namespaces and signatures. The WS-AP doubles are deleted, and the runner
puts `plisp-ref/src` on the classpath (§2; `apps/bb.edn`). The rules below describe the
references as adopted; WS-PL owns them now, and a change to them is WS-PL's.

Doubles of WS-PL's PLAT-2 pure services (`docs/design/clojure-apps.md` §3.7, §6: "wrapping
32-bit math"), on the pattern of `reader/tokens` (ASK-0025 option A): `apps/runner/doubles/plisp/
rand.clj` and `hash.clj` (the stub docstrings are part of this contract; red unit tests
`plisp.rand-test`, `plisp.hash-test`). The runner puts `apps/runner/doubles` on every
transcript's classpath (§2). **When WS-PL lands `plisp-ref/src/plisp/{rand,hash}.clj`, delete
these files** (the reference then loads instead) and run the gate again: the transcripts must
pass on the real references (`docs/plans/cartridges-1.md` §3). The contract request to WS-PL
asks it to adopt §11.1 as the `rand` reference, and says that `hash` is a stand-in (§11.2).

Apps require them as `[plisp.rand :as rand]` and `[plisp.hash :as hash]`.

### 11.1 `rand`: xorshift32

- **`(rand/next seed)` → `[n seed']`.** `seed` is any integer, a BigInt included (a seed that is
  not an integer, such as `3/2`, `1.5` or `nil`, throws `{:type :rand/bad-seed}`; CRT1-T8); it is
  reduced to its low 32 bits, and 0 becomes `zero-seed` (`0x9E3779B9`; 0 is xorshift's fixed
  point). Then Marsaglia's xorshift32 with the triple (13, 17, 5): `x ^= x << 13; x ^= x >>> 17;
  x ^= x << 5`, each shift-left masked to 32 bits. `n` = `seed'` = the new `x`, in
  `1 .. 2^32 − 1`. Example: `(rand/next 2463534242)` = `[723471715 723471715]`.
- **`(rand/int seed bound)` → `[n seed']`**, `n` uniform in `0 .. bound − 1`, with rejection so
  there is no modulo bias: `range` = 2^32 − 1, `limit` = `range − (range mod bound)`; draw
  `[x s'] = (rand/next s)`, `u = x − 1`; return `[(mod u bound) s']` if `u < limit`, else draw
  again from `s'`. `bound` must be an integer `1 .. 2^32 − 1`; else `ex-info` with
  `{:type :rand/bad-bound}`. Example: `(rand/int 1 3)` = `[2 270369]`.
- Why xorshift32: one 32-bit word of state (it fits the save formats, `{:seed n}`), three shifts
  and three XORs (cheap in Rust and exact in p'lisp's integers, no 64-bit multiply as PCG32
  needs), and a published test value. Its weaknesses (low linear complexity) do not matter for
  games.
- **Seeds from a digest.** An app makes a seed from `(hash/digest x)` as its first 4 bytes,
  big-endian (`digest->seed` in each app's rules; a 0 needs no care, `rand/next` maps it).

### 11.2 `hash`: a stand-in

- **`(hash/digest bytes)` → a vector of 32 integers 0–255.** `bytes` is a string (its UTF-8
  bytes), an integer `0 .. 2^63 − 1` (its 8 bytes, big-endian: for example `(:now cx)`), or a
  sequential collection of integers 0–255. Anything else: `ex-info` with
  `{:type :hash/bad-input}`.
- **The double is not the real function.** The real `hash/digest` is CADR-0013's package hash,
  SHA-256 or BLAKE3, still open (D-013, external; `docs/design/clojure-apps.md` §13). The double
  is FNV-1a 32-bit in 8 lanes (lane `i` hashes the bytes followed by the byte `i`; the digest is
  the 8 results, 4 bytes each, big-endian). It has the real output's shape, and it is neither
  candidate, so nothing passes by accident.
- **No app test depends on a digest value.** A transcript that needs a known seed sets it through
  the app's test harness (`[:harness/assoc-in [:seed] n]`, each app's CONTRACT.md); a unit test
  that needs a digest computes it with `hash/digest` in the test. Only `plisp.hash-test` pins
  the double's values, and it is re-blessed when the real reference lands.
