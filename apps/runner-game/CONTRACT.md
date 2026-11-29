# Runner: contract (CRT1-T0, frozen for CRT1-T5)

Plan: `docs/plans/cartridges-1.md` (CRT1-T5; ASK-0046 is answered on `main`).
Design: `docs/workstreams/WS-AP/runner-design.md` (from the pitch "Jump the cacti … Press any key to
hop", `web/public/js/data.js` `CARTS`). The app contract: `docs/design/clojure-apps.md` §3, §5,
§8. Runner: `apps/runner/CONTRACT.md` (§11 `rand`, `hash`). A lane that must change this file
stops and reports (`workstreams.md` §4.2). The transcripts and unit tests are T0's.

**The namespace is `plisp.runner-game`** (files `apps/runner-game/src/plisp/runner_game/`), so it
does not clash with `plisp.runner`, the bb app runner. The app's id stays `:plisp/runner`.

| Lane | Owns |
|---|---|
| CRT1-T5 | `apps/runner-game/src/plisp/runner_game/{rules,view,app}.clj` (`art.clj` is T0's data) |

**ASK-0046 is answered** (option (a), as the plan recommended, §4 item 1: a full-screen
side-scroller, the ground about 12 px above the bottom, the score top right, 2 cactus sizes, speed
rising with the score, no birds). The choices that come from that answer cite (ASK-0046).

## 1. Manifest

```clojure
{:id :plisp/runner :name "Runner" :screen :stretch :version 1 :min-fw "1.0"
 :requires #{:display/at-least-128x32}
 :uses #{:sound} :input #{:raw} :store {:runner/save 64}}
```

Raw input: "Press any key to hop" needs every key (`docs/design/clojure-apps.md` §3.4; semantic
input gives only digits, select and back).

## 2. The model (one map)

| Key | Type | Meaning |
|---|---|---|
| `:state` | `:ready` `:running` `:paused` `:dead` | |
| `:w` | int | Screen width, from `:screen` at init |
| `:ground` | int | The ground line's y: `h − 12` when `h ≥ 48`, else `h − 4` (ASK-0046) |
| `:y` | int ≥ 0 | The runner's height above the ground, sub-pixels (1/16 px) |
| `:vy` | int | Vertical speed, sub/tick (+ = up) |
| `:dist` | int ≥ 0 | Distance run, sub-pixels |
| `:speed` | int | Scroll speed, sub/tick: `(rules/speed score)` |
| `:score` | int ≥ 0 | `(quot dist 64)` |
| `:best` | int ≥ 0 | From the save |
| `:cacti` | vector of `{:x sub :kind :small\|:large}` | Left to right; `:x` = the left edge, sub-pixels |
| `:gap` | int | Sub-pixels of scroll left before the next cactus enters |
| `:seed` | int | The `rand` state |
| `:tick` | int ≥ 0 | Ticks in this run (the run animation) |
| `:next-tick-at` | ms or `nil` | `nil` unless `:running` |
| `:dead-at` | ms or `nil` | When the run ended |

No other key. All numbers are exact integers: no floats, no ratios (`docs/design/clojure-apps.md`
§8.3; use `quot`).

## 3. Events (raw input)

| Event | `:ready` | `:running` | `:paused` | `:dead` |
|---|---|---|---|---|
| `[:key k]` (any `k`), `[:wheel/click]`: a **hop key** | → `:running`, hop, `:next-tick-at` now + 50 | hop if on the ground, else nothing | → `:running`, no hop, `:next-tick-at` now + 50 | if now ≥ `:dead-at` + 500: a new run in `:running` (no hop), `:next-tick-at` now + 50; else nothing |
| `[:frame]` | — | `advance` (§4.2) | — | — |
| `[:app/resume]` | — | → `:paused` | — | — |
| `[:app/suspend]`, `[:power/sleeping]` | save | → `:paused`, save | save | save |

`[:wheel/turn n]` and every other event return `[m []]` (`[:store/refused …]` included). A new run
(`new-run`) keeps `:best`, takes a new seed `(digest->seed (hash/digest now))`, and resets
everything else (§4.1).

## 4. Rules (`plisp.runner-game.rules`)

### 4.1 A new run

`:y 0 :vy 0 :dist 0 :score 0 :speed 32 :cacti [] :gap 512 :tick 0 :next-tick-at nil :dead-at nil`,
`:w` and `:ground` from the screen.

### 4.2 Time

On `[:frame]` with `now` while `:running`: up to 2 times, if `now ≥ :next-tick-at`, run one tick
and, if still `:running`, add 50 to `:next-tick-at`. After that, if still `:running` and `now ≥
:next-tick-at`, set it to now + 50 (no backlog).

### 4.3 One tick (`rules/tick`), in this order

1. **Hop physics**, when airborne (`:y` > 0 or `:vy` > 0): `y += vy`, then `vy −= 16`; if `y ≤ 0`
   then `y := 0`, `vy := 0`. A hop (`rules/hop`) sets `vy := 96` when `y = 0` and `vy = 0`.
2. **Cacti:** each `:x −= speed`; a cactus with `:x < 0` is removed.
3. **Distance:** `dist += speed`; `score := (quot dist 64)`; `speed := (rules/speed score)`
   = `(min 64 (+ 32 (* 2 (quot score 50))))` (ASK-0046).
4. **Spawn:** `gap −= speed` (the speed used in step 2); if `gap ≤ 0`:
   `[k s1] = (rand/int seed 2)`, `[g s2] = (rand/int s1 11)`; append `{:x (* 16 w) :kind (if (= k 0)
   :small :large)}`; `gap += (* 16 (+ 56 (* 4 g)))`; `seed := s2`.
5. `tick += 1`.
6. **Touch** (§4.4) with any cactus: `:state :dead`, `:next-tick-at nil`, `:dead-at` = the frame's
   now, `:best` = `(max best score)`. Result `:die`.

### 4.4 Touch (`rules/touching?`)

In sub-pixels: the runner's box is x `[208, 336)` (px 13–20); a cactus's is `[x, x + 16·cw)`;
they touch when `x < 336`, `x + 16·cw > 208` and `y < 16·ch` (`[cw ch]` = 6×10 small, 8×14 large
(ASK-0046)).

## 5. Layout (`plisp.runner-game.view/draw`, size from `screen`)

In this order:

1. `[:clear]`.
2. The ground: `[:line 0 ground (dec w) ground]`.
3. Each cactus with `(quot x 16) < w`: `[:sprite id (quot x 16) (- ground ch)]`, `id` from
   `art/cactus-sprite`.
4. The runner: `[:sprite id 12 (max 0 (- ground 12 (quot y 16)))]`; `id` = `:runner/dead` when
   `:dead`, `:runner/hop` when `y > 0`, else `:runner/run-0` or `:runner/run-1` by
   `(mod (quot tick 4) 2)`.
5. The score, top right (ASK-0046): `[:text (dec w) 1 s {:font :lcd5x7 :align :right}]`, `s` =
   the score as 5 digits with leading zeros (`"00034"`; more digits when it is larger).
6. The best, top left: `[:text 0 1 (str "HI " best5) {:font :lcd5x7}]`.
7. The state's message (`art/messages`), centred: `[:text (quot w 2) (- (quot ground 2) 4) msg
   {:font :lcd5x7 :align :center}]`.

Every command lies inside the screen (`max 0` clamps the hop peak on 128×32). The draw list passes
`check-draw-list` at 128×64, 128×32, 160×120 and 200×120 (`:screen :stretch`, CADR-0197: the ground, the score and the message follow the screen through `plisp.view`).

## 6. Effects and subscriptions

- `[:sfx :hop]` for each hop (the start hop included), `[:sfx :die]` on death; only when
  `(get-in cx [:caps :sound])`. Order: `:sfx` effects first, then a `:store/put`.
- On death with `score > best` (the old best): `[:store/put :runner/save {:v 1 :best score}]`.
- `[:app/suspend]`, `[:power/sleeping]`: `[:store/put :runner/save (->save m)]`.
- `:subs`: `{:frames 20}` while `:running`, else `{:frames 0}`.

## 7. Save

`:runner/save` = `{:v 1 :best n}`, at most 64 bytes. `migrate` as Snake's: a map with `:v 1` and a
non-negative integer `:best` is kept; anything else is `{:v 1 :best 0}`, never a throw.

## 8. Tests

- **The harness** `plisp.runner-game.harness/probe-app`: the real app plus `[:harness/merge m]`
  and `[:harness/assoc-in path v]`, with a probe view of four lines:
  `"st <state> sc <score> best <best> spd <speed>"`, `"y <y> vy <vy> tick <n> next <ms|->"`,
  `"cacti <s|l><x> …|->"`, `"dist <d> gap <g> ground <y> fits <yes|no>"`.
- **Transcripts** r01–r13. Most set `:gap` high and place cacti by hand, so they do not depend on
  the `rand` double; `r07` pins one spawn from a set seed and is re-blessed if WS-PL replaces
  xorshift32 (runner CONTRACT §11). `r13` runs at 128×32; `r12` runs the real app.
- **Unit tests:** `plisp.runner-game.rules-test` (`speed`, `ground`, `touching?`, the hop arc,
  `migrate`; the property "the score never goes down within a run" over random key and frame
  sequences) and `plisp.runner-game.view-test` (§5 commands; draw checks at both sizes).
