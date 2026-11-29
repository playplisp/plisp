# Rock Paper Scissors on the device (`apps/rps-mini`)

The home page's "Best of five against the calculator. It does not cheat." card, as an app that
calc-sim and the device run today. One file, `src/plisp/rps_mini.clj` (ns `plisp.rps-mini`, app var
`plisp.rps-mini/rps`, id `:plisp/rps`, menu name "Rock Paper Scissors"). It uses no `plisp.game`
macro (`defsprite`, `defsong`, `on-key`), so it needs no expansion row in `calc-sim/build.rs`.

## Why a second RPS

WS-AP's `apps/rps` (CRT1-T6, `apps/rps/CONTRACT.md`) is the tested design, and it runs on the bb
app runner. It cannot run on the device evaluator yet, for four reasons found on 2026-11-22:

| `apps/rps` uses | The device host today | `apps/rps-mini` does |
|---|---|---|
| A vector called as a function, `(art/throws n)` | "not a function": only keywords, maps and sets are callable | `(get throws n)` |
| Semantic input (`[:input/digit d]`, `[:input/select]`) | Raw keys and the wheel only (`:input #{:raw}`) | Reads raw keys and the wheel into the same semantic events (`read-input`) |
| Sprite ids (`:rps/rock`) in `[:sprite …]` | An inline sprite map only (CADR-0075) | Draws each hand with fills, lines and rects |
| `[:sfx :win]` and `[:store/put]` effects | Effects are dropped, and `:saved` is empty | No sound; the won/lost record lasts one session |

The rules are those of `apps/rps/CONTRACT.md` §2 and §4, written again in the device subset: the
calculator's pick is drawn from the seed at the start of each round, before any key (ASK-0047);
first to 3 round wins takes the match; a draw replays the round; a shown round moves on after 1.5 s.
In the choose state the draw list does not depend on the calculator's pick. The layouts follow
§5 in spirit, not its exact coordinates: a panel layout at 128 × 64 (the hands are 20 px shapes,
the result line sits under them) and a text-only layout below 48 px.

When the device can call a vector and take semantic input, `apps/rps` can replace this one.

## Controls

| Input | Does |
|---|---|
| 1, 2, 3 | Throw rock, paper or scissors at once |
| Wheel, or 4 and 6 | Move the highlight |
| Wheel click, or = | Throw the highlighted hand; skip a shown round; start a new match |

## Tests

Not registered yet. A scratch test of `calc-core`'s app host (not committed; calc-core is the app
host lane's) played a full match at 128 × 64 and at 128 × 32, with the timer moving rounds on and a
click starting a new match. The app host lane adds that test with the registration.

- **Hold:** at launch and after `[:app/resume]` the game shows CLICK TO PLAY. The first select only starts
  play (CADR-0091), so closing the instructions throws no hand. CONTRACT.md has no such state.
- **Two players:** `:link`, `message` and `receive` (`docs/design/two-player-games.md`) have no match in
  CONTRACT.md, which is one player against the calculator.

## Screens bigger than 128 × 64 (SCR1-T5, 2026-11-28)

The app has `:screen :stretch`. On a bigger screen, such as the Sharp at 200 × 120, the hands, the fists and the score pips go to
the screen's edges, and the score sits at the bottom. The bubbles, the words and the pickers stay 128 wide in the middle,
and the impact flashes cover the whole screen (`draw`, `mid`, `flash`). The art is kept as rows of packed bits
(`:sprite/bits`, 8 pixels a byte, the left pixel high), the same pixels as the `defsprite` rows it replaced, so the
site's copy `web/public/apps/rps.clj` is about 27.4 KB, under the 32 768-byte install limit (`INSTALL_LIMITS` in
`web/public/js/embed-host.js`).
