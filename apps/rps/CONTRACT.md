# Rock Paper Scissors: contract (CRT1-T0, frozen for CRT1-T6)

Plan: `docs/plans/cartridges-1.md` (CRT1-T6; ASK-0047 is answered on `main`).
Design: `docs/workstreams/WS-AP/rps-design.md` (from the pitch "Best of five against the
calculator. It does not cheat.", `web/public/js/data.js` `CARTS`). The app contract:
`docs/design/clojure-apps.md` §3, §5, §8. Runner: `apps/runner/CONTRACT.md` (§11 `rand`). A lane
that must change this file stops and reports (`workstreams.md` §4.2). The transcripts and unit
tests are T0's.

| Lane | Owns |
|---|---|
| CRT1-T6 | `apps/rps/src/plisp/rps/{rules,view,app}.clj` (`art.clj` is T0's data) |

**ASK-0047 is answered** (option A, as the plan recommended, §4 item 2: the pick comes from the
seed in the model at the start of each round, before any key; no commitment code on screen). The
choices that come from that answer cite (ASK-0047).

## 1. Manifest

```clojure
{:id :plisp/rps :name "Rock Paper Scissors" :version 1 :min-fw "1.0"
 :requires #{:display/at-least-128x32 :input/select}
 :uses #{:sound} :store {:rps/save 64}}
```

No `:input`: **semantic input** (`docs/design/clojure-apps.md` §3.4): digits for the numbered
choices, the wheel for the highlight, select to throw.

## 2. The model (one map)

| Key | Type | Meaning |
|---|---|---|
| `:state` | `:choose` `:reveal` `:over` | |
| `:round` | int ≥ 1 | Decisive rounds played + 1 (a draw does not count) |
| `:you` / `:calc` | int 0–3 | Round wins in this match |
| `:calc-pick` | `:rock` `:paper` `:scissors` | **Drawn at the round's start, before any key** (ASK-0047) |
| `:pick` | a throw or `nil` | The player's throw this round |
| `:result` | `:win` `:lose` `:tie` or `nil` | This round's result, for the player |
| `:cursor` | 0–2 | The highlighted choice (0 rock, 1 paper, 2 scissors) |
| `:seed` | int | The `rand` state |
| `:reveal-until` | ms or `nil` | When a shown round moves on; `nil` unless `:reveal` |
| `:record` | `{:won n :lost n}` | Matches won and lost, from the save |

No other key.

## 3. Events (semantic input)

| Event | `:choose` | `:reveal` | `:over` |
|---|---|---|---|
| `[:input/digit d]`, d 1–3 | `throw-hand` `(art/throws (dec d))` | `next-round` | — |
| `[:input/digit d]`, other d | — | — | — |
| `[:input/next n]` / `[:input/prev n]` | cursor + n / − n, clamped 0–2 | — | — |
| `[:input/select]` | `throw-hand` the cursor's throw | `next-round` | a new match (`new-match` with the record and the running `:seed`) |
| `[:timer]` | — | `next-round` when now ≥ `:reveal-until` | — |

Every other event (`[:input/back]`, `[:input/home]`, lifecycle, `[:store/refused …]`) returns
`[m []]`. "—" is `[m []]`.

## 4. Rules (`plisp.rps.rules`)

### 4.1 A round starts

`start-round`: `[n s'] = (rand/int seed 3)`; `:calc-pick (art/throws n)`; `:seed s'`;
`:state :choose`, `:pick nil`, `:result nil`, `:reveal-until nil` (ASK-0047). `new-match`:
`:round 1 :you 0 :calc 0 :cursor 0`, then `start-round`. `init`: the record from the save, the
seed `(digest->seed (hash/digest (:now cx)))`. **No other code draws from the seed**, so the
calculator's picks are a function of the seed alone.

### 4.2 A throw

`throw-hand m t now` (only in `:choose`): `:pick t`; `:result (outcome t calc-pick)` (rock beats
scissors, scissors beats paper, paper beats rock); `:win` → `:you` + 1, `:lose` → `:calc` + 1;
`:state :reveal`; `:reveal-until` now + 1500. It never reads or changes `:calc-pick` or `:seed`.

### 4.3 After a shown round

`next-round` (only in `:reveal`): if `:you` or `:calc` is 3: `:state :over`, `:reveal-until nil`,
`:record` `:won` + 1 or `:lost` + 1, and the save (§6). Else: `:round` + 1 unless the result was
`:tie`, then `start-round`.

## 5. Layout (`plisp.rps.view/draw`, size from `screen`)

**Panel layout (h ≥ 48).** The coordinates below are those at 128×64. The app says `:screen :stretch`
(CADR-0197, SCR1-T5) and places each thing with `plisp.view` from the screen it gets, so at 160×120 and 200×120:
the right-hand score at `w - 1`; YOU and CALC at `w/4` and `3w/4`; the 24 px hands at `w/4 - 12` and `3w/4 - 12`,
centred between top and bottom (`y = (h - 24)/2`), with "?" and the result 8 px lower; three boxes
`(w - 8)/3` wide with 2 px gaps along the bottom (`y = h - 13`), centred on any remainder, the icon in the
middle of each; the match end's three lines from `h/2 - 12`, 12 px apart, at `w/2`. At 128×64 every number is the
one below.


1. `[:clear]`; `[:text 0 0 (str "ROUND " round) {:font :lcd5x7}]`;
   `[:text (dec w) 0 (str you "-" calc) {:font :lcd5x7 :align :right}]`; `[:line 0 9 (dec w) 9]`.
2. `:choose` and `:reveal`: `[:text 32 11 "YOU" {:font :lcd5x7 :align :center}]`,
   `[:text 96 11 "CALC" {:font :lcd5x7 :align :center}]` (x = w/4 and 3w/4).
3. `:choose`: `[:text 96 28 "?" {:font :lcd5x7 :align :center}]`. **In `:choose` the draw list
   does not depend on `:calc-pick`**: it is the same for each of the three picks. `:reveal`: `[:sprite (art/sprite pick) 20 20]`,
   `[:sprite (art/sprite calc-pick) 84 20]`, `[:text 64 28 (art/result-text result) {:font :lcd5x7
   :align :center}]`.
4. `:choose` and `:reveal`: three boxes at x = 2, 44, 86: `[:rect x 51 40 12]`,
   `[:text (+ x 4) 53 (str (inc i)) {:font :lcd5x7}]`, `[:sprite (art/icon t) (+ x 16) 52]`; in
   `:choose`, `[:invert x 51 40 12]` on the cursor's box.
5. `:over`: `[:text 64 20 s {:font :lcd5x7 :align :center}]` with s = `"YOU WIN 3-1"` or
   `"CALC WINS 1-3"` (the match score); `[:text 64 32 (str "W " won " L " lost) …]`;
   `[:text 64 44 "click for a new match" …]`.

**Tiny layout (h < 48; 128×32):** text only, at most 21 characters a line, at y 0, 11 and 22:
`(str "R" round " " you "-" calc)`; then `:choose`: `(str "CALC ? YOU " (label cursor))` and
`"1 ROCK 2 PAPER 3 SCIS"`; `:reveal`: `(str "YOU " (label pick))` and `(str "CALC " (label
calc-pick))`; `:over`: the result line and `(str "W " won " L " lost)`. `label` is `art/label`;
`"SCISSORS"` fits on every line it is used. In `:choose` the draw list does not depend on `:calc-pick`.

Every command lies inside the screen; the draw list passes `check-draw-list` at both sizes.

## 6. Effects and subscriptions

- On each throw, if `(get-in cx [:caps :sound])`: `[:sfx :win]`, `[:sfx :lose]` or `[:sfx :tie]`.
- When a match ends (`next-round` → `:over`): `[:store/put :rps/save (->save m)]`.
- `:subs`: `{:frames 0 :timer (:reveal-until m)}`.

## 7. Save

`:rps/save` = `{:v 1 :won n :lost n}`, at most 64 bytes. `migrate`: a map with `:v 1` and
non-negative integers `:won` and `:lost` is kept; anything else is `{:v 1 :won 0 :lost 0}`, never
a throw.

## 8. Tests

- **The property (plan §6): the calculator's pick does not depend on the player's key.** From any
  model in `:choose`, every throw leaves `:calc-pick` and `:seed` unchanged; and two players who
  start from the same seed and press different keys see the same sequence of calculator picks
  (`plisp.rps.rules-test`).
- **The harness** `plisp.rps.harness/probe-app`: the real app plus `[:harness/merge m]` and
  `[:harness/assoc-in path v]`; the probe view: `"st <state> round <n> you <y> calc <c>"`,
  `"pick <t|-> calc-pick <t> result <r|->"`, `"cursor <i> until <ms|->"`,
  `"record <won>-<lost> fits <yes|no>"`.
- **Transcripts** p01–p11. Transcripts that let the seed draw a pick set `:seed 12345` and pin
  xorshift32's draws (1, 2, 0, 1 …: paper, scissors, rock, paper …; runner CONTRACT §11.1), so
  they are re-blessed if WS-PL replaces the generator. `p11` runs at 128×32; `p10` runs the real
  app.
- **Unit tests** `plisp.rps.view-test`: §5 commands, "in `:choose` the draw list is the same for every `:calc-pick`", draw checks at
  both sizes.
