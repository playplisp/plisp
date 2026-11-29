# Snake: contract (CRT1-T0, frozen for CRT1-T4)

Plan: `docs/plans/cartridges-1.md` (CRT1-T4). Design: `docs/design/clojure-apps.md` §10 (Snake),
§3 (the app contract), §5 (draw lists), §8 (conventions); the pitch in `web/public/js/data.js`
`CARTS` ("Turn with the wheel or ( and )"). Runner: `apps/runner/CONTRACT.md` (§10 the store
double, §11 `rand` and `hash`). A lane that must change this file stops and reports
(`workstreams.md` §4.2). The transcripts under `apps/snake/test/transcripts/` and the unit tests
are T0's; T4 may add files but does not change a T0 expectation without a report.

| Lane | Owns |
|---|---|
| CRT1-T4 | `apps/snake/src/plisp/snake/{rules,input,view,app}.clj` (`art.clj` is T0's data; T4 may add to it) |

Changes from `docs/design/clojure-apps.md` §10:

- For 128×64 (CADR-0046): cells of 4 px, a board of 32×15 under a 4 px score line (§10 gives 32×7
  for 128×32, which still holds).
- **The snake wraps (ASK-0049, the maintainer, 2026-11-20: "Snake wraps").** The head leaves one edge
  and comes in at the opposite edge, on the same row or column; only the snake's own body kills.
  This supersedes §10's line "Walls kill (classic). Wrap-around as an option is open". The
  coordinator files the WS-PL contract request that changes §10.

Everything else is §10's.

## 1. Manifest

```clojure
{:id :plisp/snake :name "Snake" :version 1 :min-fw "1.0"
 :requires #{:display/at-least-128x32}
 :uses #{:sound} :input #{:raw} :store {:snake/save 64}}
```

Raw input, no `:double-click`, so clicks arrive on release with no delay (§10). `:sound` is used
only when `(get-in cx [:caps :sound])` is truthy (CADR-0049: `:caps` is a map).

## 2. The model (one map)

| Key | Type | Meaning |
|---|---|---|
| `:state` | `:ready` `:playing` `:paused` `:dead` | |
| `:board` | `[cols rows]` | From `(rules/board (:screen cx))` at `init`; never a constant (§5) |
| `:body` | vector of `[x y]`, head first | Cells, `0 ≤ x < cols`, `0 ≤ y < rows` |
| `:occupied` | set of `[x y]` | Exactly `(set body)`; keeps collision checks O(1) (§10) |
| `:dir` | `:n` `:e` `:s` `:w` | Heading; `:n` is toward y = 0 |
| `:turns` | vector, at most 2 | Queued turns: `:left` `:right` (relative) or `:n` `:e` `:s` `:w` (absolute) |
| `:food` | `[x y]` or `nil` | `nil` only when no cell is free |
| `:seed` | integer | The `rand` state (runner CONTRACT §11.1) |
| `:score` | integer ≥ 0 | Food eaten in this game |
| `:best` | integer ≥ 0 | The best score, from the save |
| `:next-step-at` | ms or `nil` | When the next move is due; `nil` unless `:playing` |
| `:flash` | 0–4 | Frames of death dither left |

No other key. Ordered collections are vectors.

## 3. Events (raw input, `docs/design/clojure-apps.md` §3.4)

`plisp.snake.input/intents` maps each event to intents:

| Event | Intent(s) |
|---|---|
| `[:wheel/turn n]`, `n > 0` | `n` × `[:turn :left]` (one detent = one 90° turn; toward the top = left, §10) |
| `[:wheel/turn n]`, `n < 0` | `|n|` × `[:turn :right]` |
| `[:key :k/open]` / `[:key :k/close]` | `[:turn :left]` / `[:turn :right]` (the pitch: "( and )") |
| `[:key :k/d8]` `:k/d4` `:k/d6` `:k/d2` | `[:turn :n]` `[:turn :w]` `[:turn :e]` `[:turn :s]` (§10: digits steer absolutely) |
| `[:wheel/click]` | `[:click]` |
| any other event | itself |

The app handles: `[:turn t]` (§4.2), `[:click]`, `[:frame]`, `[:app/resume]`, `[:app/suspend]`,
`[:power/sleeping]`. Every other event and key returns `[m []]` (`[:store/refused …]` included:
Snake does nothing extra, CADR-0058 Decision 6).

## 4. Rules

### 4.1 A new game

`(rules/new-game [cols rows] best seed)`: `:state :ready`; head at `[(quot cols 2) (quot rows 2)]`,
heading `:e`, body of 3 to the west: 128×64 → `[[16 7] [15 7] [14 7]]`; 128×32 →
`[[16 3] [15 3] [14 3]]`. `:turns []`, `:score 0`, `:flash 0`, `:next-step-at nil`, food placed
from `seed` (§4.5). `init` uses `seed = (rules/digest->seed (hash/digest (:now cx)))` (§10: "a new
game's seed is `(hash/digest now)`"); so does a new game after death.

### 4.2 Clicks and turns

| State | `[:click]` | `[:turn t]` |
|---|---|---|
| `:ready` | → `:playing`, `:next-step-at` = now + `(period 0)` = now + 200 | ignored |
| `:playing` | → `:paused`, `:next-step-at nil` (turns kept) | appended to `:turns` unless it holds 2 (then dropped) |
| `:paused` | → `:playing`, `:next-step-at` = now + `(period score)` | ignored |
| `:dead` | a new game (§4.1) in `:ready`, `:best` kept | ignored |

The turn buffer (§10): at most 2 queued; `[:wheel/turn 2]` queues two, so a double turn inside one
step makes a U-turn over two steps. A turn is resolved when its move runs (§4.4), against `:dir`
at that time.

### 4.3 Time

- Speed = `(min 10 (+ 5 (quot score 5)))` steps/s; `(period score)` = `(quot 1000 speed)` ms:
  200, 166, 142, 125, 111, 100.
- On `[:frame]` with `now = (:now cx)` while `:playing`: up to 2 times, if `now ≥ :next-step-at`,
  run one move (§4.4) and, if still `:playing`, add `(period score)` (the score after the move) to
  `:next-step-at`. After that, if still `:playing` and `now ≥ :next-step-at`, set `:next-step-at` =
  now + `(period score)` (no backlog: §10 "catching up at most 2 steps per frame").
- On `[:frame]` while `:dead`: `:flash` = `(max 0 (dec flash))`. Other states: no change.

### 4.4 One move (`rules/move`)

1. If `:turns` is not empty, pop the first. `:left` turns counter-clockwise (`:e`→`:n`→`:w`→`:s`→
   `:e`), `:right` clockwise. An absolute direction sets `:dir` unless it is the opposite of `:dir`
   (then it is dropped; the same direction changes nothing).
2. The new head is the old head plus `:dir` (`:n` = y − 1, `:s` = y + 1, `:e` = x + 1, `:w` = x − 1),
   **wrapped** onto the board (ASK-0049): x `mod` cols, y `mod` rows. So `[31 7]` heading `:e` goes
   to `[0 7]`, `[5 0]` heading `:n` to `[5 14]` (128×64).
3. **Death:** the new head is in `:occupied` and is not the tail cell (the tail moves away on this
   move; food is never on the body, so a move onto the tail never eats). The edges never kill
   (ASK-0049). Then
   `:state :dead`, `:flash 4`, `:next-step-at nil`, the body unchanged, `:best` = `(max best score)`.
   Result `:die`.
4. **Eat:** the new head is `:food`: the head is added, the tail stays, `:score` + 1, then
   `place-food`. Result `:eat`.
5. Else the head is added and the tail removed. Result `nil`.

**Edges (ASK-0049).** The plan (§4 item 4) recommended walls that kill; the maintainer chose wrap.
The transcripts `s07` (one wrap at each of the 4 edges) and `s16` (the body wraps, the head then runs
into it) pin it.

### 4.5 Food (`rules/place-food`)

Free cells = the board's cells not in `:occupied`, in row-major order (all of row 0 by x, then
row 1 …). None free: `:food nil`, `:seed` unchanged. Else `[i s'] = (rand/int seed (count free))`,
`:food` = `(nth free i)`, `:seed` = `s'`. It runs in `new-game` and after each eat.

### 4.6 Lifecycle

- `[:app/resume]`: `:playing` → `:paused` (§3.3 example). Else no change.
- `[:app/suspend]` and `[:power/sleeping]`: `:playing` → `:paused`; effect
  `[:store/put :snake/save (->save m)]` in every state.

## 5. Layout (`plisp.snake.view/draw`, size from `screen`)

The board's origin is `(0, 4)`: x = `4·cx`, y = `4 + 4·cy`. `cols = (quot w 4)`,
`rows = (quot (- h 4) 4)`; leftover pixels (when w or h − 4 is not a multiple of 4) are blank at the
right and the bottom. At 128×64: the score line is y 0–3, the board 32×15 is y 4–63. At 128×32:
the board 32×7 is y 4–31.

The draw list, in this order:

1. `[:clear]`.
2. `[:text 0 0 (str score) {:font :tiny}]` and `[:text (dec w) 0 (str "HI " best) {:font :tiny :align :right}]`
   (`art/score-font`; the font name is a placeholder until WS-PL's font list).
3. Food, when not nil: `[:rect X Y 3 3]`.
4. Each body cell, head first: `[:fill X Y 3 3]` (a 1 px gap between cells).
5. While `:dead` and `:flash` > 0: `[:dither 0 4 (* 4 cols) (* 4 rows) 8]` (§10: "a 4-frame dither
   flash on death"; level 8 = 50 %).
6. The state's message lines (`art/messages`; none while `:playing`), centred:
   `[:text (quot w 2) Y line {:font :lcd5x7 :align :center}]`, the first line at
   `Y = 4 + (quot (* 4 rows) 2) - 8`, the next 9 px lower.

Every command lies inside the screen. The draw list passes `check-draw-list` at 128×64 and 128×32
(the board full: at most 32 × 15 + 6 commands, under 512).

## 6. Effects and subscriptions

- `[:sfx :eat]` on each eat, `[:sfx :die]` on death, only when `(get-in cx [:caps :sound])`.
- On death with `score > best` (the old best): `[:store/put :snake/save {:v 1 :best score}]` (§10:
  "written on a new best").
- Effect order inside one call: the `:sfx` effects in the order of the moves, then the
  `:store/put`.
- `:subs`: `{:frames 20}` while `:playing`, or while `:dead` with `:flash` > 0; else
  `{:frames 0}`.

## 7. Save

`:snake/save` = `{:v 1 :best n}` (§10), at most 64 bytes. `->save` = `{:v 1 :best (:best m)}`.
`migrate`: a map with `:v 1` and a non-negative integer `:best` is kept; anything else (no save,
another version, a bad value) is `{:v 1 :best 0}`, and never throws. The save holds no
collection, so it needs no cap.

## 8. Tests

- **The harness** `plisp.snake.harness/probe-app`: the real app, plus `[:harness/merge m]` and
  `[:harness/assoc-in path v]` events, with a probe view: four lines
  `"st <state> sc <score> best <best> len <n>"`, `"head <x>,<y> dir <d> turns <t …|->"`,
  `"board <c>x<r> next <ms|->"`, `"food <ok|bad|-> flash <n> fits <yes|no>"` (`ok`: on the board
  and not on the body; `fits`: every command of the real view lies inside the screen). Transcripts
  set `:food` with `[:harness/merge …]` so that no expectation depends on a digest.
- **Transcripts** (`apps/snake/test/transcripts/`): s01–s16, each citing its source. `s15` runs at
  128×32; `s14` runs the real app (draw checks on every step).
- **Unit tests:** `plisp.snake.rules-test` (`board`, `period`, `place-food`, `migrate`, and the
  §10 properties over random event sequences: body length = 3 + score; no cell twice, and
  `:occupied` = the body's set; the head on the board while not `:dead`, which wrapping keeps
  true) and
  `plisp.snake.view-test` (§5 commands; `check-draw-list` at both sizes).
