# The Calculator in Clojure: contract (APR2-T0, frozen for APR2 batches 1 and 2)

Plan: `docs/plans/calc-pure-1.md`. Design: `docs/design/clojure-apps.md` §3, §6, §8, §9.1. The
oracle: the Rust Calculator (`calc-core/src/keys.rs`, `editor.rs`, `wheel.rs`;
`calc-device/src/screen.rs` `screen_text`), `docs/CONTRACTS.md` §12.2, §12.3, §12.8, §14.5,
§14.9, §14.10, §15.2, §15.7, §17.2, and `tests/keys/*.toml`. The runner side (the `:eval`
double, `ap:spec`) is `apps/runner/CONTRACT.md` §8 and §9. A lane that must change this file
stops and reports (`workstreams.md` §4.2).

| Lane | Owns | Section |
|---|---|---|
| APR2-T1 | `apps/calc/src/plisp/calc/keys.clj` | §2.1, §3.1, §4.1 |
| APR2-T2 | `apps/runner/doubles/plisp/reader.clj`, now WS-PL's `plisp-ref/src/plisp/reader.clj` (WS-PL-5) | §5 |
| APR2-T3 | `apps/calc/src/plisp/calc/editor.clj` | §2.2, §3.2, §7 |
| APR2-T4 | `apps/calc/src/plisp/calc/session.clj` | §2.3, §6 |
| APR2-T5 | `apps/runner/src/plisp/runner/{eval,spec}.clj`, `core.clj` (the hooks) | runner CONTRACT §8, §9; §4.2 here |
| APR2-T6 | `apps/calc/src/plisp/calc/app.clj`, `apps/calc/test/spec-pending.edn` | §8 |

The transcripts under `apps/calc/test/transcripts/` and the unit tests are T0's; a lane may add
files but does not change a T0 expectation without a report.

## 1. Rules for every namespace

- Pure: no atoms, no I/O, no clock. Time is `(:now cx)` (`clojure-apps.md` §8.3).
- **The model is one map.** Every key is namespaced by its owner (`:keys/…`, `:editor/…`,
  `:session/…`). A namespace reads any key, writes only its own, and returns every other key
  unchanged (test harnesses add `:harness/…` keys).
- **Every ordered collection in the model is a vector** (plan §7): the history, the queue, hint
  vectors. Maps are used only where order does not matter (`:session/vars`).
- Text positions are character indices (Unicode code points; the BMP chars the pad types count 1
  each), `0..(count text)`, as calc-core's `View::cursor`.
- Stubs throw `(ex-info "not implemented: APR2-Tn" {})`; the `initial` maps and the constants
  in the stubs are contract data and are already final.

## 2. The model

### 2.1 Keys (`plisp.calc.keys/initial`)

| Key | Type | Meaning |
|---|---|---|
| `:keys/shift?` | boolean | The SHIFT latch (§12.3 rule 5) |

### 2.2 Editor (`plisp.calc.editor/initial`)

| Key | Type | Meaning (calc-core `Editor` field) |
|---|---|---|
| `:editor/text` | string | The entry (`buffer`), at most `editor/max-entry-chars` = 1024 chars |
| `:editor/cursor` | int | Char index `0..(count text)` (`cursor`) |
| `:editor/undo` | `nil` or `{:text s :cursor n}` | The state before the last DEL, C or AC (`undo`) |
| `:editor/hint` | `nil` or a hint vector (below) | The stored hint (`shown = Sh::Hint(h)`) |
| `:editor/refused?` | boolean | A key was refused at the cap and nothing was edited since (`refused`) |
| `:editor/cue?` | boolean | The last editor intent was ignored with the cue (`cue_until` set). APR2 has no cue timer: the next intent clears it |
| `:editor/rev` | int, from 0 | Incremented by one on each accepted edit (each call of calc-core's `edited()`) |

Hint vectors: `[:start-with-paren]`, `[:extra-close p]` (`p` = char index of the stray `)`),
`[:too-long]`, `[:fractions-need-whole]`, `[:fraction-needs-denominator]`. Their line-2 texts are
`Hint::text`: "start with (", "extra )", "too long", "fractions need whole numbers", "fraction
needs a denominator".

### 2.3 Session (`plisp.calc.session/initial`)

| Key | Type | Meaning (calc-core `Editor` field) |
|---|---|---|
| `:session/history` | vector of entries, oldest first | `history`; at most 50 entries and 8192 bytes (§6.5) |
| `:session/shown` | `nil`, `:result` or `:error` | What line 2 shows of the newest entry (`shown` Result / Error / Nothing) |
| `:session/history-pos` | `nil` or int | The browsed entry while the text is empty (`history_pos`) |
| `:session/replay-pos` | `nil` or int | The entry the last REPLAY recalled (`replay_pos`) |
| `:session/view-mode` | `:exact`, `:decimal` or `:sci` | `view_mode` |
| `:session/result-scroll` | int ≥ 0 | `result_scroll` |
| `:session/continue?` | boolean | Continue from answer (and repeat `=`) armed (`continue_ok`) |
| `:session/just-continued?` | boolean | The text is exactly a Continue insertion `(op ans ` (`just_continued`) |
| `:session/pre-continue-shown` | `nil`, `:result` or `:error` | `:session/shown` just before that insertion (`pre_continue_shown`) |
| `:session/vars` | `{:ans s :m-nonzero? b}` | What the evaluator says of the session: `(:eval cx)`, and `:vars` of `[:eval/done …]` (docs/CONTRACTS.md §20.2) |
| `:session/next-id` | int, from 1 | The id of the next `[:eval/start …]` |
| `:session/pending` | `nil` or a map (below) | The evaluation in flight |
| `:session/busy?` | boolean | Busy is shown (the evaluation has run `busy-ms` = 250 ms) |
| `:session/queue` | vector of intents | Intents that arrived while an evaluation was pending (§6.7) |

An entry is `{:input s :ok? bool :text s :approx? bool}` (`:approx?` is false for an error; CLC1-T6): the evaluated source, and the printed value (`:ok?`
true) or the error message (false), as the eval service gave them. (calc-core `Entry`.)

`:session/pending` is `{:id n :input s :own-buffer? bool :bind? bool :started-at ms
:cancelling? bool}`.

`ans` for display is `(:ans (:session/vars m))`, or none.

## 3. Intents

### 3.1 Key-level intents (`plisp.calc.keys` → `plisp.calc.session`)

One per keys.rs `Action`, plus the wheel. This is the seam between T1 and T3/T4.

| Intent | From (keys.rs) | Keys |
|---|---|---|
| `[:insert s]` | `Insert(s)` | digits `"0"`…`"9"`, `"."`, `"("`, `")"`, `"ans"`, `"@m"`, `"sqrt "`; SHIFT+ `"-"` `"sq "` `"pow "` `"% "` |
| `[:op s]` | `Operator(s)` | `+ − × ÷` → `"+" "-" "*" "/"` |
| `[:spc]` | `Space` | SPC |
| `[:eval]` | `Eval` | `=` |
| `[:del]` | `Delete` | DEL |
| `[:c]` | `Remove` | C |
| `[:ac]` | `Clear` | SHIFT+C |
| `[:undo]` | `Undo` | SHIFT+DEL |
| `[:m+]` / `[:m-]` / `[:mc]` | `MemAdd` / `MemSub` / `MemClear` | M+ / SHIFT+M+ / SHIFT+MR |
| `[:replay]` | `Replay` | SHIFT+ANS |
| `[:next-view]` | `CycleView` | SHIFT+`=`; also the wheel double click (§15.2 A7) |
| `[:exponent]` | `Exponent` | SHIFT+`.` |
| `[:mute]` | `Mute` | SHIFT+`0`: nothing but the latch; `continue?` is put back. The shell mutes |
| `[:turn n]` | the wheel (`Wheel::Turn`) | `[:wheel/turn n]`, `n` ≠ 0, `+` = toward the top = the old `Ccw` |
| `[:click]` | the wheel (`Wheel::Click`) | `[:wheel/click]` |

- `ShiftLatch` has no intent: the latch lives in `:keys/shift?`. `Off` has no intent: holding C
  is the system's (`clojure-apps.md` §3.4: never delivered to apps); the app sees
  `[:power/sleeping]`, and the wake as `[:app/resume]`.
- `keys/intents` passes every event that is not `[:key …]` or `[:wheel/…]` through unchanged
  as a one-element intent vector; the session handles `:eval/*`, `:timer`, `:power/sleeping`,
  `:app/resume` and ignores the rest. `[:power/sleeping]` and `[:app/resume]` also clear the
  latch (calc-core: off and wake both clear SHIFT). An unknown key keyword gives `[]`.
- The latch is consumed only by `[:key …]` (§12.8 #11): wheel events leave it alone.
- Primary and shifted actions are exactly keys.rs `primary` and `SHIFT_PAIRS` (12 pairs: C, DEL,
  MR, M+, ANS, `=`, `−`, `√`, `×`, `÷`, `.`, `0`). A key with no pair acts primary and clears the
  latch.

### 3.2 Editor intents (`plisp.calc.session` → `plisp.calc.editor/apply`)

| Intent | Does (rules in §7) |
|---|---|
| `[:insert s]` `[:op s]` `[:spc]` `[:exponent]` `[:del]` `[:c]` `[:ac]` `[:undo]` | The key-level intent of the same name, on the text |
| `[:cursor n]` | Move the cursor by `n` (positive = right), clamped to `0..len`. Not an edit |
| `[:jump]` | Cursor to 0 if it is at the end, else to the end. Not an edit |
| `[:set-text s]` | Replace the text, cursor at the end; no undo snapshot. Over the cap: hint `[:too-long]`, nothing else changes |
| `[:recall s]` | As `[:set-text s]`, but first save the undo snapshot if the text is not empty (REPLAY, §12.8 #11) |
| `[:close]` | The `=` preparation: append `)` × depth and check (§7.3). Ready to evaluate iff `(:editor/hint m)` is nil afterwards |
| `[:touch]` | An edit with no text change (calc-core `edited()` alone: clears hint and refusal, bumps `rev`) |

Queries: `(editor/hint m)` (the stored hint, else the live `[:extra-close p]`, else nil) and
`(editor/depth m)`.

### 3.3 Signatures

```clojure
(plisp.calc.keys/intents model event)          ; -> [model intents]
(plisp.calc.editor/apply model intent)         ; -> model
(plisp.calc.editor/hint model)                 ; -> nil | hint vector
(plisp.calc.editor/depth model)                ; -> int
(plisp.calc.session/step model intent-or-event cx) ; -> [model effects]
(plisp.calc.session/subscriptions model)       ; -> {:timer t} | {}
(plisp.calc.app/screen model)                  ; -> [line1 line2]
```

The docstrings in the stubs are part of this contract.

## 4. Key names and the key-token map

### 4.1 Key names (`[:key k]`; WS-PL-3: letter-first, valid EDN)

`plisp.calc.keys/key-names`, in keys.rs `ALL_KEYS` order:

| keys.rs | Keycap (§12.2 token) | Keyword | | keys.rs | Keycap | Keyword |
|---|---|---|---|---|---|---|
| `Shift` | `SHIFT` | `:k/shift` | | `Mul` | `×` | `:k/mul` |
| `C` | `C` | `:k/c` | | `Div` | `÷` | `:k/div` |
| `Del` | `DEL` | `:k/del` | | `Digit(1)`…`(3)` | `1`…`3` | `:k/d1`…`:k/d3` |
| `Mr` | `MR` | `:k/mr` | | `Add` | `+` | `:k/add` |
| `MPlus` | `M+` | `:k/mplus` | | `Sub` | `−` | `:k/sub` |
| `Sqrt` | `√` | `:k/sqrt` | | `Digit(0)` | `0` | `:k/d0` |
| `Digit(7)`…`(9)` | `7`…`9` | `:k/d7`…`:k/d9` | | `Dot` | `.` | `:k/dot` |
| `Open` | `(` | `:k/open` | | `Spc` | `SPC` | `:k/spc` |
| `Close` | `)` | `:k/close` | | `Ans` | `ANS` | `:k/ans` |
| `Digit(4)`…`(6)` | `4`…`6` | `:k/d4`…`:k/d6` | | `Eq` | `=` | `:k/eq` |

If WS-PL answers WS-PL-3 with other names, only this table, `key-names`, the token map and the
transcripts change.

### 4.2 Key-token map (`tests/keys` notation → raw events; `plisp.runner.spec/notation->items`)

Tokens are space-separated. Each is tried in this order (calc-core `parse_notation`, then
`transcript.rs` `parse_steps`):

| Token | Items |
|---|---|
| `AC` | `[:key :k/shift] [:key :k/c]` (§14.10 #9: an alias of `SHIFT C`) |
| `HOLD-C` | `[:spec/hold-c]`: a bridge directive, the system's OFF (runner CONTRACT §9.3) |
| a keycap of §4.1 (`(` `)` `+` `−` `×` `÷` `=` `.` `0`…`9` `SPC` `ANS` `C` `DEL` `MR` `M+` `√` `SHIFT`) | `[:key k]` |
| the ASCII aliases `-` `*` `/` | `[:key :k/sub]`, `:k/mul`, `:k/div` |
| `CW`, `CWn` | `n` × `[:wheel/turn -1 :right]` (§15.7: `CW` = `Turn(-1)`, cursor right / newer) |
| `CCW`, `CCWn` | `n` × `[:wheel/turn 1 :right]` (cursor left / older) |
| `PRESS`, `CLICK` | `[:wheel/click :right]` (§15.7: `PRESS` is an alias of `CLICK`) |
| `DCLICK` | `[:wheel/double-click :right]` |
| `TURN+n`, `TURN-n` (`n` ≠ 0) | one `[:wheel/turn ±n :right]` |
| `L:` or `R:` before a wheel token (`L:CW2`, `R:CLICK`) | that token's items with `:left` or `:right` last; a bare wheel token is the right wheel (CADR-0106 decision 17) |
| `WAIT<ms>` | `[:spec/wait ms]`: time passes (runner CONTRACT §9.3) |
| `SHIFT<keycap or alias>` (`SHIFT.`, `SHIFT−`, `SHIFT×`) | `[:key :k/shift]` then that key |
| a digit run (only digits and `.`: `1000`, `2.49`, `1.50`, `9223372036854775807`) | one `[:key …]` per char, `.` = `:k/dot` |

- **Shell only, out of scope** (`menu.toml`, `power.toml`; APP-3): `LONG`, `RELEASE`,
  `RELEASE+n`, `RELEASE-n`, `BOOT`, `PLUG`, `UNPLUG`, `FULL`, `BATTERY<n>`. They throw
  `{:type :spec/shell-only}`. Any other token throws `{:type :spec/format}`.
- `PRESS` follows the Shell path (A7): a click on a long shown result recalls; it never cycles the
  view. No in-scope case depends on the difference (checked: the four in-scope cases with
  `PRESS`, all in `editing.toml`, have a non-empty entry or browse history).
- The tokens that occur in the in-scope files today: `( ) + − × ÷ = . SPC ANS C DEL MR M+ √
  SHIFT SHIFT. SHIFT− AC HOLD-C CW CW5 CCW CCW2 CCW4 CCW5 PRESS` and digit runs.

## 5. `reader/tokens` (the double: `apps/runner/doubles/plisp/reader.clj`, APR2-T2; adopted by WS-PL as `plisp-ref/src/plisp/reader.clj`, WS-PL-5, 2026-11-20)

`(plisp.reader/tokens src)` → one flat vector `[kind start kind start ...]` (docs/CONTRACTS.md §20.3):
no `:end`, a token ends where the next one starts. The docstring has the exact rules; in short:

- **Total and tiling.** It never throws. The tokens cover `src` with no gap and no overlap:
  first `:start` 0, each `:start` = the previous `:end`, last `:end` = `(count src)`. `""` gives
  `[]`. Offsets are character indices, `:end` exclusive.
- **It does not validate.** `3/`, `1E`, `::a`, `.5` lex (as :number, :number, :keyword, :symbol);
  `read` finds the error.
- **Kinds** (17): `:space` (a run of whitespace and `,`), `:open` `:close` (`(` `)`),
  `:open-vector` `:close-vector`, `:open-map` `:close-map` (`}` also closes a set), `:open-set`
  (`#{`, two chars), `:string` (quotes included; `\` escapes any next char),
  `:unterminated-string` (to the end), `:comment` (`;` to before the newline), `:quote` (`'`),
  `:deref` (`@`), `:invalid` (one char: `#` not before `{`, `\`, `^`, `~`, backtick),
  `:keyword`, `:number`, `:symbol` (words: `:` first → keyword; a digit, or `+`/`-` then a
  digit → number; else symbol).

**Where this differs from WS-PL-5's proposal:** the vector, map and set delimiters are separate
kinds; `:quote`, `:deref`, `:invalid` and `:unterminated-string` are added, so the function is
total and the editor can tell an open string from a closed one; `nil`, `true` and `false` are
`:symbol` (a lexer does not know literals; WS-PL may add `:literal`). WS-PL may rename kinds; the
editor follows.

**The editor's C rule does not use reader tokens.** §14.10 #1 defines a C token as a run of chars
that are not a space or a parenthesis (`[1` is one C token in Rust). T3 keeps that char rule for
parity. T3 uses `reader/tokens` where calc-core uses its `Lex` (strings and comments): the paren
scan, `depth`, the stray `)`, the form count of §7.3.

## 6. Session rules (APR2-T4)

From calc-core `editor.rs` (`action`, `eval_key`, `mem`, `mem_clear`, `run`, `replay`,
`encoder`, `delete`, `remove_token`), §12.3 rules 2–4 and 8–10, §12.8 #3, #9–#11, §14.5 (repeat
`=`), §14.9 #3, §14.10 #3–#5.

### 6.1 Begin, ignore, and the edit reset

- **Begin.** Each key-level intent first takes `continue?`, `just-continued?` and `replay-pos`
  (reads them, sets them to false, false, nil), as calc-core `begin()`.
- **Put back.** They are restored when the editor reports `:editor/cue?` true for the intent (an
  ignored key does not count, calc-core `ignore`), and for display-only intents: `[:next-view]`
  and a `[:turn n]` that scrolls a long result.
  For the display-only intents only `continue?` is put back, as Rust `CycleView` and the
  encoder scroll do (`just-continued?` and `replay-pos` stay cleared). Parity rule: Rust wins.
  The cancel path (`[:c]` or `[:ac]` while an evaluation is pending) does no begin; the next key
  does.
- **Edit reset.** After any editor call that changed `:editor/rev`: `shown` nil,
  `history-pos` nil, `result-scroll` 0 (calc-core `edited()`). After any editor call that leaves
  `:editor/hint` non-nil: `shown` nil, `result-scroll` 0 (a hint replaces the result on line 2).
  The session's own flows set `shown` after these resets (§6.4, §6.5).

### 6.2 Forwarded intents

`[:insert s]`, `[:spc]`, `[:exponent]`, `[:undo]`: forwarded to the editor as they are.

### 6.3 Continue from answer, DEL, C, AC

- `[:op s]`: if `continue?` (begun) and the text is empty: `pre-continue-shown` := `shown`,
  editor `[:set-text "(<s> ans "]`, `just-continued?` true. Else forward `[:op s]`.
- `[:del]`: if `just-continued?` (begun): editor `[:ac]` (it saves the undo snapshot), then
  `shown` := `pre-continue-shown`, `continue?` true. Else forward `[:del]`.
- `[:c]`: if `just-continued?`: as `[:del]` (§14.10 #3). Else if the text is empty: if `shown`,
  the editor's stored hint or `continue?` (begun) is set, do AC; else forward `[:c]` (the editor
  ignores it with the cue). Else forward `[:c]`.
- `[:ac]`: editor `[:ac]` (Continue stays disarmed).

### 6.4 `=`, repeat `=`, M+, M−, MC

- `[:eval]`: (a) text empty, `continue?` (begun) and history not empty: **repeat**. The input is
  the newest entry's `:input`, with `(m+ X)` / `(m- X)` unwrapped to `X` (§14.9 #3; only when the input starts with `(m+ ` or
  `(m- ` and ends with `)`, as Rust); editor
  `[:set-text input]`; start (own-buffer, bind). (b) Text blank: nothing. (c) Else editor
  `[:close]`; if the editor reports the cue, put back; if `(:editor/hint m)` is set, stop; else
  start `(:editor/text m)` (own-buffer, bind).
- `[:m+]` / `[:m-]` (`name` = `"m+"` / `"m-"`): text blank: if the text is empty and `continue?`
  (begun), the entry is `"ans"`, else nothing. Else editor `[:close]` (cue: put back, stop; hint:
  stop) and the entry is the trimmed text. The input is `(str "(" name " " (subs entry 4))` when
  the entry starts with `"(m+ "` or `"(m- "` (never wrap twice, §12.8 #10), else `(str "(" name
  " " entry ")")`. Editor `[:set-text input]`; if that set the hint `[:too-long]`, stop. Start
  (own-buffer, bind).
- `[:mc]`: editor `[:touch]`; start `"(mc)"` with own-buffer false, bind false.
- **Start:** effect `[:eval/start id input opts]` with `id` = `next-id` (then incremented) and
  `opts` = `{}`, or `{:bind? false}` when bind is false; `pending` := `{:id … :input …
  :own-buffer? … :bind? … :started-at (:now cx) :cancelling? false}`; `busy?` false.

### 6.5 Answers

- `[:eval/done id {:printed s :approx? a :vars v}]` for the pending id: push `{:input … :ok? true :text s
  :approx? a}`;
  `vars` := `(merge vars v)`; if own-buffer, editor `[:set-text ""]`; then `shown` :result,
  `history-pos` nil, `result-scroll` 0; `continue?` := bind? and `(= s (:ans v))` (the evaluator may refuse to keep a huge number); `pending` nil, `busy?` false; then
  the queue (§6.7).
- `[:eval/error id {:message s}]`: push `{… :ok? false :text s :approx? false}`; the text is kept; `shown`
  :error; `continue?` false; `pending` nil, `busy?` false; then the queue.
- `[:eval/cancelled id]`: as an error with `:text "cancelled"` (calc-core: `Error::Eval
  ("cancelled")`).
- An answer whose id is not the pending one changes nothing.
- **History cap:** after a push, drop the oldest while there are more than 50 entries, then while
  the sum of the UTF-8 byte lengths of `:input` and `:text` is over 8192 (count them in pure
  Clojure, no interop: `docs/design/clojure-apps.md` §8.3), but never
  the newest (calc-core `trim_history`, `HISTORY_BYTES`). **Not as Rust (CADR-0146):** after the error
  `"out of memory"` the history keeps its newest 10 entries, that error the last, and the save too. The kept entries are copied into a new
  vector, so dropped entries are freed (`subvec` alone keeps them).
- `:session/vars` holds what the service reported. The session never builds `ans` itself: the
  eval service binds `ans`, `*1`–`*3` (`clojure-apps.md` §6, eval notes). `[:eval/set-vars v]`
  is for restoring saved vars at boot (RT-3 / PLAT-3, not APR2); APR2's session emits it never.

### 6.6 Busy

`(subscriptions m)` = `{:timer (+ started-at busy-ms)}` while `pending` and not `busy?`, else
`{}`. `[:timer]` with `pending`, not `busy?` and `(:now cx)` ≥ that time: `busy?` true. Any
other `[:timer]` changes nothing.

### 6.7 While an evaluation is pending

- `[:c]` and `[:ac]`: if not `:cancelling?`, effect `[:eval/cancel id]` and `:cancelling?` true;
  the key is used up (§14.7: the cancelling C is not delivered as a key). If already cancelling,
  nothing.
- Every other key-level intent is appended to `:session/queue`, unchanged, with no effect.
- After an answer is handled, the queue is emptied and its intents are stepped in order, effects
  concatenated. If one of them starts a new evaluation, the rest go back into the queue.

### 6.8 REPLAY, the view, the wheel

- `[:replay]`: history empty: nothing. Else `idx` = `(max 0 (dec replay-pos))` if `replay-pos`
  (begun) was set, else the newest index; editor `[:recall input-of-idx]`; then `replay-pos` :=
  `idx`.
- `[:next-view]`: `view-mode` steps `:exact` → `:decimal` → `:sci` → `:exact`; `result-scroll`
  0; put back. Skipping views that look the same (§14.9 #5) waits for `plisp.calc.result`.
- `[:turn n]` is `|n|` single steps; a step is *older* for `n` > 0 (the old `Ccw`), *newer* for
  `n` < 0 (the old `Cw`):
  - text not empty: editor `[:cursor -1]` (older) or `[:cursor 1]` (newer);
  - text empty, `shown` :result, `history-pos` nil and the newest entry's `:text` longer than
    `result-cols` (21): scroll, older = `result-scroll` − 1 (not below 0), newer = + 1 (not above
    length − 21); put back;
  - else history: `n` = count; nothing if 0; `base` = `n - 1` if `shown` is :result, else `n`.
    Older: `cur` = `history-pos` or `base`; if `cur` > 0, `history-pos` := `cur - 1`. Newer: if
    `history-pos` is set, it becomes nil when `pos + 1` ≥ `base`, else `pos + 1`.
- `[:click]`: text not empty: editor `[:jump]`. Else the pick is `history-pos`, or the newest
  index if `shown` is :result; if there is a pick, editor `[:set-text (:input pick)]`.
- `[:power/sleeping]`, `[:app/resume]`, other events: `[model []]`.

## 7. Editor rules (APR2-T3)

From calc-core `editor.rs` (`action`, `insert`, `num_before`, `delete`, `clear_entry`,
`remove_token`, `close_and_check`, `scan`, `form_count`, `has_dangling_slash`), §12.3 rules
1, 2, 7, §12.8 #16, §14.5, §14.10 #1, #2, #10. T3 ports these functions; where this section and
the Rust differ, the Rust wins and T3 reports it.

### 7.1 Edit, ignore, cue

- An **edit** is where calc-core calls `edited()`: `rev` + 1, hint nil, `refused?` false. A new
  hint, if any, is set after it.
- **Ignore** (calc-core `ignore`): text, cursor and undo unchanged; `cue?` true; with a hint, the
  hint is set. Every other intent sets `cue?` false.
- The number state before the cursor is calc-core `num_before` (`Num::{None, Int, Dot0, Dec,
  Den0, Den, E0, ESign, Exp}`); T3 ports it as is.

### 7.2 Per intent

| Intent | Ignored (cue) when | Else |
|---|---|---|
| `[:insert s]` | state `Den0` and `s` not all digits (hint `[:fraction-needs-denominator]`); `s` = `"."` in a number that has `.`, `/` or `E`; `s` = `"-"` at `ESign` | edit; insert at the cursor; over 1024 chars: refused, hint `[:too-long]`, `refused?` true |
| `[:op s]` | `Den0` (hint as above); `s` = `"/"` at `Den` (no hint); `"/"` at `Dot0 Dec E0 ESign Exp` (hint `[:fractions-need-whole]`) | `"/"` at `Int`: edit, insert `"/"`. Otherwise edit, insert `s` + `" "` |
| `[:spc]` | `Den0` (hint) | edit; insert `" "` unless the cursor is at 0 or after a space or `(` |
| `[:exponent]` | `Den0` (hint); any state but `Int`, `Dec` (no hint) | edit; insert `"E"` |
| `[:del]` | — (cursor 0: nothing at all, no cue) | undo := (text, cursor); remove the char before the cursor; edit |
| `[:c]` | text empty; nothing removable (§14.10 #1: on a space, paren or the end, look back over spaces only; a paren or the start in the way) | undo; remove the token and one space after it; cursor at the token's start; edit |
| `[:ac]` | — | undo if the text is not empty; text "", cursor 0; edit |
| `[:undo]` | — (no snapshot: nothing, no cue) | restore text and cursor, undo nil; edit |
| `[:cursor n]` `[:jump]` | — | move; no edit |
| `[:set-text s]` `[:recall s]` | — | over 1024: hint `[:too-long]` only. Else (`:recall`: undo if not empty) text, cursor at end; edit |
| `[:close]` | text blank: nothing; a dangling fraction `/` (hint `[:fraction-needs-denominator]`) | `refused?`: hint `[:too-long]`, no edit. Else §7.3 |
| `[:touch]` | — | edit |

A C token is a maximal run of chars that are not a space, `(` or `)` (§5, last paragraph).

### 7.3 `[:close]` (calc-core `eval_key` / `close_and_check`)

Edit; then if depth > 0: if `len + depth (+ 1 when the text ends in a comment)` > 1024, hint
`[:too-long]` and stop; else append `"\n"` when it ends in a comment, then `")"` × depth, cursor
at the end. Then a stray `)` → hint `[:extra-close p]`; else more than one top-level form (`(a)b`,
`1 2`; `'` and `@` glue to the next form; `#{`, `{`, `[` delimit one form) → hint
`[:start-with-paren]`.

## 8. The app (APR2-T6)

### 8.1 Wiring (`plisp.calc.app`)

- Manifest (in the stub, final): `:id :plisp/calc`, `:uses #{:eval}`, `:input #{:raw
  :double-click}`, `:store {}`. No `:view` in APR2 (the view is APR3).
- `(init cx)` → `[(merge keys/initial editor/initial session/initial) []]`. Saved state is out
  of scope (RT-3, PLAT-3).
- `(step m ev cx)` → `(keys/intents m ev)`, then `session/step` on each intent in order, the
  model threaded and the effects concatenated.
- `(subscriptions m)` → `(session/subscriptions m)`.

### 8.2 `(screen m)` → `[line1 line2]` (calc-device `screen_text`)

- **Source entry:** when the text is empty, the entry at `history-pos` if set, else the newest
  entry if `shown` is :result or :error; else none.
- **Line 1:** the source entry's `:input`, else the text; then the display spacing: a space after
  each `)` that is followed by a char that is not whitespace and not a paren (§12.8 #1).
- **Line 2**, first match: `(editor/hint m)` is `[:extra-close _]` → "extra )"; the source
  entry → its line-2 text; a stored hint → its text; `shown` :result / :error with a non-empty
  text → the newest entry's line-2 text; else "".
- **Line-2 text of an entry:** `:ok?` → `:text` in `view-mode` (APR2: `:exact` only, the printed
  value as it is; Decimal, Scientific and the hidden BigInt `N` wait for `plisp.calc.result`
  and `num/format`, so those `ap:spec` cases are pending); an error → `:text` with a leading
  `"eval error: "` or `"read error: "` removed and control chars as spaces.
- OFF is the system's: `ap:spec` blanks both lines while the bridge is off (runner CONTRACT
  §9.3), not `screen`.

### 8.3 What `ap:spec` reads

`screen` = line 1, `result` = line 2, `history` = `(count (:session/history m))`.

## 9. Not in APR2

Built since, in CLC1-T6: §11. Still not here: auto-off and power (the shell's, CADR-0117
decision 4), `[:eval/set-vars]` at boot (the evaluator's), the `KeyDown`/`KeyUp` C path (the
system's).

## 10. Tests (APR2-T0, red now)

| Where | What | Red for |
|---|---|---|
| `test/transcripts/keys/k01…k11` | `plisp.calc.harness/keys-app`: raw events → model `{:keys/shift? … :harness/intents …}` | APR2-T1 |
| `test/transcripts/editor/e01…e17` | `editor-app`: editor intents → view (text with `\|` at the cursor, hint, `edited`/`cue`) | APR2-T3 |
| `test/transcripts/session/s01…s15` | `session-app`: key-level intents and hand-fed eval answers → effects, subs, view | APR2-T4, then APR2-T3 (it uses the real editor) |
| `test/plisp/calc/app_test.clj` | `screen` | APR2-T6 (and T3 for `editor/hint`) |
| `apps/runner/test/plisp/reader_test.clj` | `reader/tokens` | APR2-T2 |
| `apps/runner/test/plisp/runner/{eval,spec}_test.clj` | the `:eval` double, `ap:spec` | APR2-T5 |

Each transcript cites its source (a calc-core test, a `tests/keys` case, or a rule) in its
header comment. The harness is `apps/calc/test/plisp/calc/harness.clj`.

## Known limits (APR2 batch-2 review, 2026-11-20)

The keypad types ASCII only, so none of these is reachable from keys. They matter for text that
arrives some other way (a later `Input::Text`, restored history, `[:set-text]` from a test):

1. **Positions.** The editor counts `:editor/cursor` in UTF-16 units (`count`, `subs`); the
   reader double counts code points (§5). They differ only past the Basic Multilingual Plane
   (for example `😀`). Rust uses char indices for both.
2. **Blank text.** `[:close]` treats text as blank with `str/blank?`. Rust uses `trim()`, which
   also strips NBSP and other Unicode spaces.
3. **Form count.** Forms are counted over reader tokens, and the reader's `:space` is calc-core
   `is_sep` (ASCII). Rust `form_count` uses `is_whitespace()`, so vertical tab and NBSP separate
   forms there. This is a reader-contract question (WS-PL-5 question 4), not an editor rule.

The differential fuzz against `calc-host --keys` (6,400 random keypad sequences, no `=`) and
`form_count` against the Rust code (16,334 ASCII strings) gave 0 differences.
4. **Display spacing and the error cleanup** (`plisp.calc.app/screen`). "Atom char" uses
   `str/blank?` (Java `isWhitespace`) where Rust `is_atom_char` uses `char::is_whitespace`, so they
   differ on NBSP and U+001C–U+001F. The keypad cannot type these.

## 11. CLC1-T6: result views, time, saving and the view data

Plan: `docs/plans/clojure-calc-1.md`. The oracle is the Rust Calculator, as before.

- **Result views (`plisp.calc.result`)** port `calc-core/src/views.rs`: Exact, Decimal and
  Scientific, with the BigInt `N` hidden. `:session/result-text` holds line 2's text of the shown or
  browsed result; the session makes it again only when the result or the view mode changes
  (calc-core `sync_text`), and the wheel scrolls by its length. `[:next-view]` skips a view that
  looks the same (§14.9 #5); §6.8's "waits for `plisp.calc.result`" is done.
- **Time (`plisp.calc.clock`)** ports `tick`: the ignored-key cue for 300 ms, a hint wider than
  line 2 scrolling by itself, and Fish (CADR-0111). Fish needs a clock that runs: with `:now` 0 it
  never starts. One `:timer` carries the next moment of the session and the clock.
- **Saving (`plisp.calc.save`)**: `:calc/save` (24576 bytes) holds `{:v 1 :history [[input ok? text
  approx?] …] :text s :cursor n :view mode :shown s :continue? b}`. It is written 2 s after the first result since the last
  save, and at `[:app/suspend]` and `[:power/sleeping]`, each only when it differs from what the
  store holds. An entry over 6000
  characters is not saved, so no save is over its cap. `migrate` gives nothing for anything that is not
  exactly a save. `ans`, `m` and the
  person's vars are not in it: they are the evaluator's (CADR-0117 decision 4).
- **Serial text**: `[:input/text s]` gives the intent `[:type s]`: each character is inserted as it
  is, with none of the key rules; control characters are dropped (calc-core `Input::Text`).
- **The view data**: `(plisp.calc.app/view-data m)` gives the fields of calc-core `editor::View` as
  `:calc/…` keys.
- `screen` (§8.2) shows Fish or the result text before the source entry's own text.

**With `docs/CONTRACTS.md` §20 (CLC1-T0):** the answers give `:vars {:ans s :m-nonzero? b}` and
`:approx?`; `(:eval cx)`, in `init` and every call, gives the same `:vars`; the save also holds which result was showing
and Continue from answer; `:view` gives the map of §20.4. The view is made once a step and kept in the
model (`:app/view`), so it is the same map while nothing changed. `:session/vars` is that `:vars` map,
and every entry has `:approx?`.
