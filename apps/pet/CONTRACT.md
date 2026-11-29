# Pocket Pet: contract (CRT1-T0, frozen for CRT1-T3 and CRT1-T7)

Plan: `docs/plans/cartridges-1.md` (CRT1-T3 the rules, batch 1; CRT1-T7 the menu, view, time and
app, batch 2). Design: `docs/workstreams/WS-AP/pet-app-mvp.md` (all of it), with the changes in
`docs/design/clojure-apps.md` §11; the app contract `docs/design/clojure-apps.md` §3, §5, §8; the
pitch "Feed it, clean up after it, and keep it alive between sums." (`web/public/js/data.js`
`CARTS`). Runner: `apps/runner/CONTRACT.md` (§10 the store double, §11 `rand`, `hash`). A lane
that must change this file stops and reports (`workstreams.md` §4.2). The transcripts and unit
tests are T0's.

| Lane | Owns | Sections |
|---|---|---|
| CRT1-T3 | `apps/pet/src/plisp/pet/rules.clj` | §2.1, §3 |
| CRT1-T7 | `apps/pet/src/plisp/pet/{menu,view,app}.clj` | §2.2, §4–§7 |

`art.clj` is T0's data (names, sprite ids, labels); a lane may add to it.

**Scope (ASK-0048, answered as the plan recommended):** the Pet build plan's steps 2–4: the rules
(model, `advance`, actions, death), the menu and the view, and time (`alarm`, `badge`, headless
`on-alarm`). Not the Peek mini-game (Play ▸ Peek is a dim row), not visits (Friends is a dim row;
later, with the link cable), placeholder art, the name "Pocket Pet". Also not in CRT1: furniture and the Room
menu, treats and toys, asking the user for the hour (`[:clock/set-wall]`); without a wall clock the
pet never sleeps (§3.4).

The design is for 160×68. On 128×64 (CADR-0046) the room is 72 px wide and the panel 56 px (§5):
the same rule, room width = w − 56, gives the design's 104 px at 160.

## 1. Manifest

```clojure
{:id :plisp/pet :name "Pocket Pet" :version 1 :min-fw "1.0"
 :requires #{:display/at-least-128x32 :input/select}
 :uses #{:alarm :badge :sound} :store {:pet/save 4096}}
```

No `:input`: semantic input (pet-app-mvp.md: "Pet does not use double click"). No `:link` (visits
come later, with the link cable).

## 2. The model

### 2.1 The pet (`plisp.pet.rules`; T3)

One map. **Exactly these keys** (T3 adds none without a report: the save is this map, and the T7
transcripts start from a literal of it, §8). Times are monotonic ms; "awake ms" counts only time
the pet is hatched, alive and awake.

| Key | Type | Meaning |
|---|---|---|
| `:t` | ms | The time the pet is advanced to |
| `:stage` | `:egg` `:baby` `:child` `:adult` `:dead` | |
| `:species` | `:mote` `:pip` | `(art/species (first (rand/int seed 2)))` at `new-egg` |
| `:name` | string or `nil` | `(art/names (first (rand/int seed 64)))` at the hatch; `nil` for an egg |
| `:form` | `nil` `:bright` `:scruffy` | Set when it becomes an adult |
| `:generation` | int ≥ 1 | |
| `:laid-at` / `:born` | ms / ms or `nil` | When the egg was laid / hatched |
| `:seed` | int | The `rand` state |
| `:hunger` `:happy` | 0–4 | Hearts. An egg has 4 and 4 |
| `:hunger-drain` `:happy-drain` | int | Drain left before the next drop (§3.3) |
| `:hunger-zero` `:happy-zero` | awake ms or `nil` | Time at 0; `nil` while the meter is above 0 |
| `:hunger-noted?` `:happy-noted?` | boolean | This spell at 0 already counted as a mistake |
| `:poops` | vector of awake ms, oldest first, at most 4 | How long each poop on the floor has lain |
| `:poops-noted` | int | How many of the oldest poops already counted as a mistake |
| `:poop-due` | vector of awake ms, ascending, at most 4 | Time left before each coming poop lands. A meal or snack that would add a fifth adds nothing (plan owner, 2026-11-20: keeps the save bounded) |
| `:sick?` / `:sick-for` | boolean / awake ms or `nil` | |
| `:snacks` | `[day n]` | Snacks on day `day` of its life (`(quot (- t born) day-ms)`) |
| `:mistakes` / `:young-mistakes` | int | Care mistakes; those made as a baby or child |
| `:lights?` `:asleep?` `:night-noted?` | boolean | Lights on; asleep; tonight's lights mistake counted |
| `:wall-offset` | ms or `nil` | Wall ms − monotonic ms; `nil` while the wall clock is unknown |
| `:bedtime` `:waketime` | minutes after midnight | 1260 (21:00) and 420 (07:00) by default |
| `:cause` / `:died-at` | `nil` `:hunger` `:sickness` `:old-age` / ms or `nil` | |
| `:memorial` | vector, at most 32 | `{:name :species :form :days :generation :cause}` per dead pet, oldest first |

### 2.2 The app model (`plisp.pet.app`; T7)

`{:pet p :menu {:path [] :cursor 0 :screen nil} :alarm-at ms|nil :badge kw|nil :idle-at ms|nil
:anim-until ms|nil :frame n}`. `:menu :path` is `[]` (the root) or `[i]` (the open root row);
`:screen` is `nil`, `:status`, `:memorial` or `:bedtime`. `:alarm-at` and `:badge` are what the app
last sent to the host. `:frame` counts `[:frame]` events (the idle bob). Test harnesses add
`:harness/…` keys.

## 3. Rules (`plisp.pet.rules`, T3)

The constants are in the stub (`egg-ms` 2 min, `baby-ms` 1 h, `hunger-ms` 75 min, `happy-ms`
60 min, `poop-ms` 90 min, `zero-mistake-ms` 15 min, `poop-mistake-ms` 60 min, `lights-mistake-ms`
30 min, `neglect-ms` 12 h, `max-poops` 4, `sick-poops` 3, `max-snacks` 4, `bright-mistakes` 3,
`memorial-cap` 32). Source rows: pet-app-mvp.md "Pet rules" and "Life stages".

### 3.1 A new egg

`(new-egg prev seed now)`: `[n s] = (rand/int seed 2)`; species `(art/species n)`, `:seed s`;
`:stage :egg`, `:t` and `:laid-at` now; hunger and happy 4, drains full (`hunger-ms`,
`happy-ms`); no poops, well, lights on, awake; `:generation` = `prev`'s + 1, or 1; `:memorial`,
`:bedtime`, `:waketime`, `:wall-offset` from `prev` (or `[]`, 1260, 420, `nil`).

### 3.2 `advance`: catch-up from event to event

`(advance p now)` never steps through time: it finds the next event, consumes the time up to it
(§3.3), applies every event due at that moment (in the order of §3.5), and repeats; past the last
event before `now` it consumes the rest. A `now` ≤ `:t` returns `p` with no change. **The
property:** `(advance (advance p t1) t2)` = `(advance p t2)` for `(:t p)` ≤ t1 ≤ t2 (plan §6;
pet-app-mvp.md "Testing"). Integer ms only; no ratios.

### 3.3 Consuming time

Over `dt` ms, only while the pet is hatched, alive and awake: each meter above 0 has its drain
lowered by `rate × dt`, where `rate` = 2 for a baby or a sick pet, else 1 ("Meters drop twice as
fast"; "a sick pet's meters drop twice as fast"); each meter at 0 adds `dt` to its `-zero`; each
poop's age and `:sick-for` grow by `dt`; each `:poop-due` shrinks by `dt`. Asleep, an egg, or dead:
nothing but `:t` moves. A drop happens when a drain reaches ≤ 0: the meter loses one heart and
the drain grows by its period (the overshoot carries, so the split of time never matters); a
meter that reaches 0 starts its `-zero` at 0 and clears its `-noted?`.

### 3.4 Sleep and the wall clock

Only with a `:wall-offset`: the time of day at `t` is `(mod (+ t offset) day-ms)`. The pet is
asleep from `:bedtime` to `:waketime` (across midnight). At the bedtime it falls asleep; at the
wake time it wakes, the lights come on by themselves and `:night-noted?` clears. With the lights
still on `lights-mistake-ms` after the bedtime: one mistake (once a night). Without a wall clock it
never sleeps (CRT1 does not ask for the hour). `(set-wall p wall now)` advances to `now`, sets the
offset, and applies the sleep state for that time at once. The design's "Turn them off within 30
min of bedtime" is that rule; "on again in the morning is automatic" is the wake.

### 3.5 Events, in the order applied at one moment

1. Hatch (egg, `laid-at + egg-ms`): `:baby`, `:born` = t, the name drawn, drains full.
2. Baby → child at `born + baby-ms`; child → adult at `born + day-ms`, `:form` `:bright` when
   `:young-mistakes` ≤ 3, else `:scruffy`.
3. Old age: an adult dies at `born + (life-days − 1) × day-ms`, `life-days` = `(max 8 (- 20 (quot
   mistakes 2)))` ("lives to day 20 minus one day for every two care mistakes, never less than day
   8"). CRT1 makes it die at that moment, asleep or not (the farewell is the view's).
4. Wake or fall asleep (§3.4); then the lights mistake.
5. Meter drops (§3.3).
6. A meter at 0 for `zero-mistake-ms`: one mistake for that spell.
7. Poops land (each `:poop-due` ≤ 0): added unless 4 are on the floor; with 3 or more on the
   floor, the pet falls sick (`:sick-for` 0).
8. A poop on the floor for `poop-mistake-ms`: one mistake per poop.
9. Death: hunger at 0 for `neglect-ms` (`:hunger`), or sick for `neglect-ms` (`:sickness`).

A mistake also counts in `:young-mistakes` while the pet is a baby or a child. **Death** sets
`:stage :dead`, `:cause`, `:died-at` = t, and appends `{:name :species :form :days :generation
:cause}` to `:memorial` (`:days` = `(inc (quot (- t born) day-ms))`), dropping the oldest past 32. A
dead pet never changes again (only `:t` moves).

### 3.6 A gap counts as sleep

`(sleep-through p now)` (when `(:wall-gap? cx)`, `docs/design/clojure-apps.md` §3.2): `:t` = now,
`:laid-at`, `:born` and `:died-at` move by the gap, so nothing ages, drains or dies; `:wall-offset
nil` (the clock was lost); `:asleep? false`. ("Unknown time never hurts the pet".)

### 3.7 Actions (`act p action now`, after `(advance p now)`)

Only a hatched, living pet acts; while asleep, only `:lights`. Anything else: the advanced pet.

| Action | Does |
|---|---|
| `:meal` | Hunger + 1 (at most 4); `:hunger-zero nil`; a poop due in `poop-ms` |
| `:snack` | Happy + 1 (at most 4); `:happy-zero nil`; a poop due; the day's snack count + 1; the 5th in a day makes it sick (a stomachache) |
| `:clean` | `:poops []`, `:poops-noted 0` (sickness stays) |
| `:medicine` | Cures (`:sick? false`, `:sick-for nil`) when sick |
| `:lights` | Toggles `:lights?` |

`set-bedtime` sets `:bedtime`. `:new-egg` is the app's (`new-egg` with the dead pet).

### 3.8 Needs, calls and mood

- `(needs p)`: in this order, `:sick` (sick), `:hungry` (hunger 0), `:unhappy` (happy 0), `:poop`
  (a poop on the floor), `:lights` (asleep with the lights on). `[]` for an egg or the dead.
- `(next-call-at p)`: the earliest time after `:t` at which `needs` gains a need it does not have
  now ("the earliest moment a meter hits 0, a poop lands, bedtime arrives"), found by the same
  event loop; `nil` when none comes within 30 days or the pet is dead. An egg's call counts from
  its hatch. The literal child of §8: 10920000.
- `(mood p)`: `:sad` with a need, `:happy` with both meters ≥ 3, else `:ok`.

## 4. The menu (`plisp.pet.menu`, T7)

### 4.1 The tree (`tree pet`), rebuilt from the pet each time

A row is `{:id :label :enabled?}` plus one of `:children` (a branch), `:do` (an action) or `:open`
(a screen). The normal root:

| Row | Kind | Enabled |
|---|---|---|
| Feed ▸ Meal (`:do :meal`), Snack (`:do :snack`) | branch | awake (its leaves too) |
| Play ▸ Peek | branch; Peek has no `:do` | Play awake; Peek never (ASK-0048: no Peek) |
| Clean (`:do :clean`) | leaf | awake and a poop on the floor |
| Care ▸ Medicine (`:do :medicine`), Lights off / Lights on (`:do :lights`) | branch | Care and Lights always; Medicine awake and sick |
| Friends | branch, no children | never (visits come later) |
| Info ▸ Status, Memorial, Bedtime (`:open :status` …) | branch | always |

Dead: Memorial (`:open :memorial`), New egg (`:do :new-egg`). Egg: no rows. Labels are
`art/labels`. `(rows tree path)`: the root rows, or `menu/back` and the branch's children.

### 4.2 Navigation (`nav menu tree pet intent`) → `[menu' action]`

| Intent (from the event) | Does |
|---|---|
| `[:next n]` / `[:prev n]` (`[:input/next n]` …) | Cursor ± n, clamped to the rows (no wrap: "lists stop at their ends") |
| `[:select]` (`[:input/select]`) | On Back: to the root, the cursor on that branch. On an enabled branch: open it, the cursor on row 1 (the first after Back), or on Lights (row 2) for Care while asleep ("Asleep: Care opens on Lights"). On an enabled `:open` row: that screen. On an enabled `:do` row: the action; the cursor stays. A dim row: nothing |
| `[:back]` (`[:input/back]`, C) | Close a screen; else from a submenu to the root, the cursor on the branch; at the root nothing |
| `[:home]` (`[:input/home]`, AC) | The root, cursor 0, no screen |
| `[:digit d]` (`[:input/digit d]`, 1–5) | The visible row d (the window is 5 rows from `(top cursor)` = `(max 0 (- cursor 4))`): the cursor there, then select |
| `[:idle needs]` (the app's 10 s timer) | The root, no screen, the cursor on the row `urgent` names for the first need (`:sick` and `:lights` → Care, `:hungry` and `:unhappy` → Feed, `:poop` → Clean), else 0 |

While a screen is open, only `[:select]` and `[:back]` (close) and `[:home]` act; in the Bedtime
screen the app turns `[:input/next n]` / `[:input/prev n]` into `:bedtime` ± 60·n minutes (mod
1440) and saves. **When the pet's stage changes** (a hatch, growing up, death, a new egg), the
menu returns to the root, cursor 0, no screen.

## 5. Layout (`plisp.pet.view/draw`, size from `screen`)

### 5.1 The panel layout (h ≥ 48; 128×64)

`rw = w − 56` (the room's width, 72), `px = rw` (the panel's left edge). In this order:

1. `[:clear]`.
2. The status bar (hatched pets): hunger `[:sprite :pet/heart|:pet/heart-empty (* 7 i) 1]`, i 0–3
   (full while `i < hunger`); happy the same at `x = 32 + 7i`; with poops `[:sprite :pet/poop 64 1]`
   and `[:text 72 1 (str n) {:font :lcd5x7}]`; sick `[:sprite :pet/sick 84 1]`; asleep
   `[:sprite :pet/moon 96 1]`.
3. `[:line 0 9 (dec w) 9]`; the floor `[:line 0 58 (dec rw) 58]`.
4. The pet at `x = (quot rw 2) − 8`, y 42: the egg `(art/egg (mod frame 2))`, the dead
   `art/stone`, else `(art/creature species stage form (mod frame 2))`.
5. Poops: `[:sprite :pet/poop (+ 2 (* 9 i)) 50]`.
6. Lights off (hatched): `[:invert 0 10 rw (- h 10)]` ("Lights off inverts the room only").
7. `[:line px 10 px (dec h)]`.
8. The panel. Egg: `[:text (+ px 2) 11 "Egg" f]`, `[:text (+ px 2) 20 "Hatching" f]`,
   `[:rect (+ px 2) 30 52 6]` and, when the progress `p = (quot (* 52 (- t laid-at)) egg-ms)` (0–52)
   is > 0, `[:fill (+ px 2) 30 p 6]`. A screen: its title at y 11 ("Status", "Memorial",
   "Bedtime") and lines at y 20, 29, 38, 47 (Status: the name, `"Day n"`, `"Gen n"`, the mood;
   Memorial: the last 4 entries `"<name> d<days>"`; Bedtime: `"HH:00"`). The menu: the title
   `[:text (+ px 2) 11 t f]` with `t` = `"Pet"` at the root or `"<Feed"` (the breadcrumb); then the
   5 visible rows k = 0–4 at `y = 19 + 9k`: `[:text (+ px 2) (inc y) label f]`, a dim row also
   `[:dither px y 56 9 8]`, the cursor's row `[:invert px y 56 9]`.

`f` is `{:font :lcd5x7}`.

**Any screen (SCR1-T5, CADR-0197).** The app says `:screen :stretch` and the numbers above are those at 128×64. On
any screen the floor is `h − 6` (`(v/y scr :bottom 0 6)`), and on a screen 96 px or taller (`k = 2`, else 1) the pet
is drawn at `{:scale 2}`: at `x = (quot rw 2) − 8k`, `y = floor − 16k`. Poops stay at their own size at
`(+ 2 (* 9 i))`, `floor − 8`, so all four fit left of the pet from 160 wide. The panel stays 56 px wide at the right, with its 5 rows from the top. At 128×64
nothing changes and no `:scale` is written.

### 5.2 The tiny layout (h < 48; 128×32)

The room is full width (pet-app-mvp.md "Other screens"): `[:clear]`; for a hatched pet the status
line `[:text 0 0 s {:font :tiny}]`, `s` = `"H<hunger> J<happy>"` then `" P<n>"` with poops, `" +"`
when sick, `" z"` asleep; the floor `[:line 0 (- h 2) (dec w) (- h 2)]`; the pet at
`x = (quot w 2) − 8`, `y = h − 18`; poops at `(+ 2 (* 9 i))`, `h − 9`; lights off
`[:invert 0 7 w (- h 7)]`; the selected row's label `[:text (dec w) 0 label {:font :tiny :align
:right}]` (the egg: `"Hatching"`). The design's menu that slides in over the room is later.

Every command lies inside the screen; the draw list passes `check-draw-list` at both sizes.

## 6. Time, effects and subscriptions (`plisp.pet.app`, T7)

### 6.1 `init`

`s = (migrate (get-in cx [:saved :pet/save]))`. The pet is `(:pet s)`, or, without a save, `(new-egg
nil (digest->seed (hash/digest now)) now)`. Then **catch-up**: `sleep-through` when `(:wall-gap?
cx)`, else `advance`, to `now`; then `set-wall` when `(:wall cx)` is not nil. The menu at the root.
Effects: `[:store/put :pet/save (->save m)]` for a new egg or when the stage changed; then always
the alarm (`[:alarm/set at]` or `[:alarm/clear]`) and the badge (`[:badge/set g]` or
`[:badge/clear]`), since the host's state is not known.

### 6.2 `update`

1. The pet advances to `now` (for `[:app/resume]`: the catch-up of §6.1).
2. Menu events (§4.2): the navigation; `:idle-at` = now + 10000. An action: `rules/act` (or
   `rules/new-egg` with the dead pet and its `:seed` for `:new-egg`), `:anim-until` = now + 1500,
   and a save.
3. `[:timer]`: when `now ≥ :idle-at`: the idle return (`[:idle (rules/needs pet)]`), `:idle-at nil`.
4. `[:frame]`: `:frame` + 1; `:anim-until nil` once `now ≥ :anim-until`.
5. `[:app/suspend]`: a save. `[:power/sleeping]`: the menu at the root (the resting frame),
   `:idle-at nil`, a save.
6. Every other event (`[:store/refused …]` included): nothing more.
7. **Sync**, after every event: a save when step 2 or 5 asked for one or the stage changed; then
   `na = (next-call-at pet)`: when it differs from `:alarm-at`, `[:alarm/set na]` (or
   `[:alarm/clear]` for nil); then `b = (first (needs pet))`: when it differs from `:badge`,
   `[:badge/set b]` (or `[:badge/clear]`). Effect order: store, alarm, badge.

### 6.3 `on-alarm` (headless, `docs/design/clojure-apps.md` §3.8)

`s = (migrate (:pet/save saved))`; none: `[saved [[:alarm/clear]]]`. Else the pet's catch-up
(§6.1); returns `(assoc saved :pet/save {:v 1 :pet p' :alarm-at na :badge b})` and the effects
`[:alarm/set na]` or `[:alarm/clear]` (always: the alarm that ran is spent), then the badge when
`b` differs from the save's `:badge`, then `[:sfx :chirp]` when a need appeared that the saved pet
did not have, the pet is awake (quiet hours are its sleep) and `(get-in cx [:caps :sound])`. Under
the store double a refused `on-alarm` save is dropped (runner CONTRACT §10.8); the next alarm
starts from the stored pet, which is correct (CADR-0058 Decision 4).

### 6.4 Subscriptions

`{:frames <0|2|20> :timer (:idle-at m)}`: 20 during an action's animation, 0 when the pet is dead
(the stone does not move; clojure-apps.md §11, pet-app-mvp.md: "0, 2 or 20"), else 2 for the idle
bob (pet-app-mvp.md "Rules for the room"). Batch-2 review nit 6.

## 7. Save

`:pet/save` = `{:v 1 :pet <the §2.1 map> :alarm-at ms|nil :badge kw|nil}` (one key, one atomic
write; pet-app-mvp.md "The save"), at most 4096 bytes: the memorial is capped at 32, the poops
and the pending poops at 4, and `->save` CLAMPS the unbounded counters it writes: `:generation`
to 9999, `:mistakes` and `:young-mistakes` to 999, `:snacks` to 99 (CRT1 batch-1 review: with
64-bit worst-case integers the save was 4607 bytes). A save-size test uses that worst case, with
every time a 13-digit ms value and the longest name. `->save` builds it from the model. `migrate`: a map with `:v 1` and a `:pet` map that
is a VALID §2.1 map is kept; anything else is `nil` (a new egg). Valid means: exactly the 34 keys
of §2.1, each with the type and range that table gives (a keyword stage from the stage list,
integers where it says int, booleans, vectors, nil where allowed). A save that `init` or
`on-alarm` could not run is never kept (batch-2 review: `{:v 1 :pet {:stage :adult}}` crashed
every launch and every alarm). `migrate` and `->save` never throw, on any input. **And the converse:** every save the app
itself writes passes `migrate` (`(migrate (->save m))` is non-nil for every model the app
produces). The ranges in the validator come from what the rules produce, not from the design's
typical values: for example a drain can be 0 or below (§3.3, "the overshoot carries"). The tests
carry this as a seeded round-trip property over models that reach every stage, asleep and awake
(batch-2 re-review: a too-strict validator turned a generation-25 pet into a new egg).

## 8. Tests

- **T3:** `plisp.pet.rules-test`: the egg and the hatch, the drains (baby ×2, child ×1), meals,
  snacks, the stomachache, poops and sickness, care mistakes, the three deaths, the memorial and the
  next generation, sleep and the lights rule, the gap, `next-call-at`, `needs`, `mood`, and the
  **property** "advance to t1 then t2 = advance straight to t2" (test.check, with random actions and
  wall clocks).
- **T7:** `plisp.pet.menu-test`, `plisp.pet.view-test` (§5 commands; draw checks at both sizes),
  `plisp.pet.app-test` (the save, `migrate`, the 4096-byte cap), and the transcripts pt01–pt15.
- **The literal child** "Scoot": the pet `(advance (new-egg nil 777 0) 7200000)` written out in the
  transcripts' `:saved` (hatched at 120000; at t 7200000: hunger 2, happy 2, drains 2820000 and
  120000). The T7 transcripts start from it, so they need no digest.
- **The harness** `plisp.pet.harness/probe-app`: the real app plus `[:harness/merge m]` and
  `[:harness/assoc-in path v]`, a one-line summary of each step's effects (`:harness/fx`: `save`,
  `alarm <ms>`, `alarm-clear`, `badge <g>`, `badge-clear`, `sfx <id>`), and a probe view of five
  lines: `"st <stage> h <hunger> j <happy> p <poops> sick <y|n> m <mistakes>"`, `"menu <root|<Label>
  @<cursor label> scr <screen|->"`, `"alarm <ms|-> badge <g|-> idle <ms|->"`, `"fx <summary>"`,
  `"t <t> gen <n> bed <minutes> sleep <y|n> lights <y|n> fits <yes|no>"`.
- `pt14` runs at 128×32; `pt15` runs the real app; `pt06` runs `on-alarm` with exact effects.

## Plan-owner answers to CRT1-T3's questions (2026-11-20)

1. **The model has 34 keys**, as the §2.1 table lists ("35" in the T3 brief was wrong).
2. **A new call** in `next-call-at` is a need that appears at that moment, compared with the
   moment before (T3's reading). CRT1-T7 builds on it.
3. **The lights mistake can be immediate** when a wall clock is set, or the pet hatches, more
   than 30 minutes after bedtime with the lights on. Accepted for this milestone; it is listed for
   the art and feel pass.
4. **Pending poops are capped at 4** (the `:poop-due` row above).
5. **Sickness from poops** is checked when a poop lands; **bedtime = wake time** means the pet
   never sleeps. Both accepted.
6. **`act` finishes the moment** (it applies events due at that same moment). Accepted.

## Known limits (CRT1 batch-2 review, 2026-11-20)

1. **The 128×32 tiny layout shows no Status, Memorial or Bedtime screen.** It shows the selected
   row's label only (§5.2). Turning the wheel in Bedtime changes the hour with no feedback there.
   The 128×64 layout, the milestone's target (CADR-0046), shows every screen.
2. **"Lamp off" / "Lamp on"** stand in for the design's "Lights off" / "Lights on" in the panel,
   because the long labels do not fit 56 px; the menu tree keeps the long labels.

