//! Playability: can a person win? (the maintainer, 2026-11-22: "if the ai can't win, no one can".)
//!
//! Each game runs headless with a bot that plays like a person: it sees the game 0.2 s late (4
//! frames at 20 Hz), it aims with an error, and it presses the keys a player presses. In Flap and
//! Flameball, where what comes is in view long before, the error is in the line and the press. The checks
//! are about the game's numbers, not about the bot: a jump that has a window a person can hit, a
//! device opponent a person can beat sometimes, a ball that gets faster. Run with
//! `-- --nocapture` to see the numbers; `PLAYTEST_SWEEP=1` also sweeps the tuning values.
//! It is in calc-core
//! because CI runs calc-core's tests and not calc-sim's.
use calc_core::app::App;
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::value::Value;
use calc_core::{Input, Key, MemoryServices};
use std::borrow::Cow;
use std::rc::Rc;

/// A game's source as the package build makes it (macros expanded on the host, CADR-0074).
macro_rules! game {
    ($f:ident, $id:literal, $name:literal, $var:literal, $($file:literal),+) => {
        fn $f() -> AppSource {
            let files = [$(include_str!(concat!("../../apps/", $file))),+];
            let files: Vec<Cow<'static, str>> = files
                .into_iter()
                .map(|t| {
                    if calc_core::expand::mentions_macros(t) {
                        Cow::Owned(calc_core::expand::expand_source(t).expect($id))
                    } else {
                        Cow::Borrowed(t)
                    }
                })
                .collect();
            AppSource {
                id: calc_core::app::AppId::from_static($id),
                name: Cow::Borrowed($name),
                files: files.into(),
                app_var: Cow::Borrowed($var),
                screen: (128, 64),
                check_manifest: true,
            }
        }
    };
}
game!(paddle, "plisp/paddle", "Paddle", "plisp.paddle/paddle", "paddle/src/plisp/paddle.clj");
game!(runner, "plisp/runner", "Runner", "plisp.runner-mini/runner-app", "runner-mini/src/plisp/runner_mini.clj");
game!(flap, "plisp/flap", "Flap", "plisp.flap/flap-app", "flap/src/plisp/flap.clj");
game!(flameball, "plisp/flameball", "Flameball", "plisp.flameball/flameball", "flameball/src/plisp/flameball.clj");
game!(mini_snake, "plisp/snake-mini", "Mini Snake", "plisp.snake-mini/snake", "snake-mini/src/plisp/snake_mini.clj");
game!(
    snake, "plisp/snake", "Snake", "plisp.snake.app/snake",
    "snake/src/plisp/snake/art.clj", "snake/src/plisp/snake/input.clj", "snake/src/plisp/snake/rules.clj",
    "snake/src/plisp/snake/view.clj", "snake/src/plisp/snake/app.clj"
);
game!(rps, "plisp/rps", "Rock Paper Scissors", "plisp.rps-mini/rps", "rps-mini/src/plisp/rps_mini.clj");
game!(deepdive, "plisp/deepdive", "Deep dive", "plisp.deepdive/deepdive", "deepdive/src/plisp/deepdive.clj");
game!(
    slipstream, "plisp/slipstream", "Slipstream", "plisp.slipstream/slipstream",
    "slipstream/src/plisp/slipstream/view3d.clj", "slipstream/src/plisp/slipstream/world.clj",
    "slipstream/src/plisp/slipstream/view.clj", "slipstream/src/plisp/slipstream.clj"
);

/// The frames a person's reaction takes (0.2 s at 20 frames a second).
const REACTION_FRAMES: usize = 4;

fn int(m: &Value, k: &str) -> i64 {
    match ClojureApp::get(m, k) {
        Some(Value::Int(n)) => n,
        other => panic!("{k}: {other:?}"),
    }
}

fn kw(m: &Value, k: &str) -> String {
    match ClojureApp::get(m, k) {
        Some(Value::Keyword(s)) => s.to_string(),
        _ => String::new(),
    }
}

/// `src` on another screen, with `extra` source evaluated after its files (a tuning override).
fn variant(src: &AppSource, screen: (i32, i32), extra: &str) -> Rc<AppSource> {
    let mut files: Vec<Cow<'static, str>> = src.files.to_vec();
    if !extra.is_empty() {
        files.push(Cow::Owned(extra.to_string()));
    }
    Rc::new(AppSource {
        id: src.id,
        name: src.name.clone(),
        files: files.into(),
        app_var: src.app_var.clone(),
        screen,
        check_manifest: true,
    })
}

/// A launched app past its instructions screen (CADR-0091), and its services.
fn launch(src: Rc<AppSource>, seed_ms: u64) -> (ClojureApp, MemoryServices) {
    let mut svc = MemoryServices::default();
    svc.tick(seed_ms);
    let mut app = ClojureApp::installed(src);
    app.on_resume(&mut svc);
    assert!(!app.failed(), "{}", app.error_text());
    if app.help_open() {
        app.on_key(Input::Key(Key::C), &mut svc);
    }
    (app, svc)
}

/// A small, fixed pseudo-random sequence (the bot's aim error), so every run is the same.
struct Rng(u64);
impl Rng {
    fn next(&mut self, n: i64) -> i64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n.max(1) as u64) as i64
    }
}

// ---- Runner -------------------------------------------------------------------------------------

/// For one cactus kind at one scroll speed: how many ticks a hop may start in and still clear
/// it. Asks the game itself: its own `new-run`, `hop` and `tick` run on a copy of the model for
/// every start tick.
fn runner_window(app: &ClojureApp, kind: &str, speed: i64) -> i64 {
    (0..80)
        .filter(|&t| {
            let args = vec![Value::keyword(kind), Value::Int(speed), Value::Int(t)];
            match app.call_var("plisp.runner-mini/hop-clears?", args) {
                Ok(Value::Bool(b)) => b,
                other => panic!("hop-clears?: {other:?}"),
            }
        })
        .count() as i64
}

/// The search, in the game's own language, so it uses exactly the game's rules: a run at
/// `speed` (the distance chosen so the score keeps that speed), one cactus far ahead, a hop at
/// tick t: does it clear the cactus?
const RUNNER_WINDOW: &str = "(ns plisp.runner-mini)
(defn hop-clears? [kind spd t]
  (let [score (* 25 (- spd start-speed))
        base (assoc (new-run {:screen {:w 128 :h 64} :seed 1 :best 0})
                    :state :playing :dist (* score sub-per-point) :score score :speed spd
                    :gap 1000000 :cacti [{:x (* sub 120) :kind kind}])
        clears? (fn []
                  (loop [m base i 0]
                    (let [m (if (= i t) (hop m) m)
                          m (tick m)
                          c (first (:cacti m))]
                      (cond
                        (= :dead (:state m)) false
                        (or (nil? c) (< (+ (:x c) (* sub 8)) (* sub box-x0))) true
                        (> i 120) false
                        :else (recur m (inc i))))))]
    (clears?)))";

#[test]
fn runner_every_cactus_leaves_a_hop_window_a_person_can_hit() {
    let src = variant(&runner(), (128, 64), RUNNER_WINDOW);
    let (app, _svc) = launch(src, 1000);
    // 0.15 s at 20 ticks a second (the maintainer, 2026-11-22: "guarantee a 0.15 second window").
    let need = 3;
    let mut worst = i64::MAX;
    for spd in [32, 48, 64] {
        for kind in ["small", "large"] {
            let w = runner_window(&app, kind, spd);
            println!("runner: {kind} cactus at {} px a tick: a {w}-tick window", spd / 16);
            worst = worst.min(w);
        }
    }
    if std::env::var_os("PLAYTEST_SWEEP").is_some() {
        for hop in [96, 104, 112, 120] {
            for g in [12, 14, 16] {
                let extra = format!("{RUNNER_WINDOW}
(def hop-speed {hop}) (def gravity {g})");
                let src = variant(&runner(), (128, 64), &extra);
                let (app, _svc) = launch(src, 1000);
                let mut low = i64::MAX;
                let mut peak = 0;
                for spd in [32, 48, 64] {
                    for kind in ["small", "large"] {
                        low = low.min(runner_window(&app, kind, spd));
                    }
                }
                let (mut v, mut y) = (hop, 0);
                while v > 0 {
                    y += v;
                    v -= g;
                    peak = peak.max(y);
                }
                println!("  sweep hop-speed {hop} gravity {g}: tightest window {low} ticks, peak {} px", peak / 16);
            }
        }
    }
    assert!(worst >= need, "the tightest hop window is {worst} ticks; a person needs {need}");
}

// ---- Paddle -------------------------------------------------------------------------------------

/// Where the ball will cross the bot's paddle line (1/16 px), from a model the bot saw late,
/// bouncing off the top and bottom walls, with the bot's aim error added.
fn paddle_aim(m: &Value, err: i64) -> i64 {
    let (bx, by, vx, vy) = (int(m, "bx"), int(m, "by"), int(m, "vx"), int(m, "vy"));
    let ar = ClojureApp::get(m, "arena").expect("arena");
    let (top, h) = (int(&ar, "y") * 16, int(&ar, "h") * 16);
    let bottom = top + h - 2 * 16;
    if vx >= 0 {
        // Going away: wait in the middle.
        return top + h / 2;
    }
    let steps = (bx - 4 * 16) / -vx;
    let mut y = by + vy * steps;
    // Fold the straight path back into the court at the walls.
    let span = bottom - top;
    if span > 0 {
        let mut k = (y - top).rem_euclid(2 * span);
        if k > span {
            k = 2 * span - k;
        }
        y = top + k;
    }
    y + err
}

/// One Paddle match (to 7 points) with the human-like bot on the left. Returns (bot points,
/// device points, the fastest ball speed seen, in 1/16 px a tick).
fn paddle_match(src: Rc<AppSource>, seed: u64) -> (i64, i64, i64) {
    let (mut app, mut svc) = launch(src, 1000 + seed * 7919);
    let mut rng = Rng(seed);
    click(&mut app, &mut svc); // the title's first click starts nothing
    click(&mut app, &mut svc); // serve
    let mut seen: Vec<Value> = Vec::new();
    let mut held: Option<Key> = None;
    let mut err = 0;
    let mut last_vx = 0;
    let mut fastest = 0;
    for _ in 0..20 * 60 * 4 {
        let m = app.model().expect("running").clone();
        if kw(&m, "state") == "dead" {
            return (int(&m, "you"), int(&m, "cpu"), fastest);
        }
        let vx = int(&m, "vx");
        fastest = fastest.max(vx.abs());
        // A new aim error each time the ball turns toward the bot: up to a third of a paddle.
        if vx < 0 && last_vx >= 0 {
            let ph = int(&m, "ph") * 16;
            err = rng.next(2 * ph / 3 + 1) - ph / 3;
        }
        last_vx = vx;
        seen.push(m);
        if seen.len() > REACTION_FRAMES {
            let late = &seen[seen.len() - 1 - REACTION_FRAMES];
            let aim = paddle_aim(late, err);
            let now = seen.last().expect("a frame");
            let centre = int(now, "py") + int(now, "ph") * 16 / 2;
            let want = if aim < centre - 24 {
                Some(Key::Digit(8))
            } else if aim > centre + 24 {
                Some(Key::Digit(2))
            } else {
                None
            };
            if want != held {
                if let Some(k) = held {
                    app.on_key(Input::KeyUp(k), &mut svc);
                }
                if let Some(k) = want {
                    app.on_key(Input::KeyDown(k), &mut svc);
                }
                held = want;
            }
        }
        svc.tick(50);
        app.tick(&mut svc);
        assert!(!app.failed(), "{}", app.error_text());
    }
    let m = app.model().expect("running");
    (int(m, "you"), int(m, "cpu"), fastest)
}

/// Bot share of points over `n` matches.
fn paddle_share(src: &Rc<AppSource>, n: u64) -> (f64, i64) {
    let (mut you, mut cpu, mut fastest) = (0, 0, 0);
    for seed in 1..=n {
        let (a, b, f) = paddle_match(src.clone(), seed);
        you += a;
        cpu += b;
        fastest = fastest.max(f);
    }
    (you as f64 / (you + cpu).max(1) as f64, fastest)
}

#[test]
fn paddle_a_person_can_win_points_and_the_ball_speeds_up() {
    for screen in [(128, 64), (128, 32)] {
        let src = variant(&paddle(), screen, "");
        let (share, fastest) = paddle_share(&src, 3);
        println!(
            "paddle {}x{}: the bot wins {:.0}% of points; the fastest ball is {} (serve 20)",
            screen.0,
            screen.1,
            share * 100.0,
            fastest
        );
        if std::env::var_os("PLAYTEST_SWEEP").is_some() {
            for err in [2, 3, 4, 5, 6, 8] {
                let src = variant(
                    &paddle(),
                    screen,
                    &format!("(ns plisp.paddle) (def device-err {err})"),
                );
                let (s, _) = paddle_share(&src, 6);
                println!("  sweep device-err {err}: the bot wins {:.0}%", s * 100.0);
            }
        }
        assert!(share >= 0.3, "{screen:?}: the bot wins {:.0}% of points; a person must win some", share * 100.0);
        assert!(share <= 0.8, "{screen:?}: the bot wins {:.0}%: the device must win some", share * 100.0);
        assert!(fastest >= 30, "{screen:?}: the ball never got faster than {fastest} (serve 20)");
    }
}

// ---- leaving the instructions screen --------------------------------------------------------------

/// CADR-0091 item 5: = closes the instructions and resumes the game it paused. Every baked game but
/// Rock Paper Scissors, which has nothing to pause.
#[test]
fn equals_resumes_a_game_paused_by_its_instructions() {
    let mut wrong = Vec::new();
    for src in [snake(), paddle(), mini_snake(), flap(), runner(), flameball(), slipstream(), deepdive()] {
        let src = &src;
        let (mut app, mut svc) = launch(variant(src, (128, 64), ""), 1000);
        click(&mut app, &mut svc);
        let state = |a: &ClojureApp| kw(a.model().expect("running"), "state");
        if state(&app) == "ready" {
            click(&mut app, &mut svc); // Paddle's title asks for one or two players first
        }
        assert_eq!(state(&app), "playing", "{}", src.name);
        app.on_key(Input::KeyDown(Key::Shift), &mut svc);
        app.on_key(Input::KeyUp(Key::Shift), &mut svc);
        app.on_key(Input::Key(Key::C), &mut svc);
        assert!(app.help_open(), "{}", src.name);
        app.on_key(Input::KeyDown(Key::Eq), &mut svc);
        app.on_key(Input::KeyUp(Key::Eq), &mut svc);
        if state(&app) != "playing" {
            wrong.push(format!("{}: {}", src.name, state(&app)));
        }
    }
    assert!(wrong.is_empty(), "= did not resume: {wrong:?}");
}

// ---- reading a model ------------------------------------------------------------------------------

fn items(v: &Value) -> Vec<Value> {
    match v {
        Value::Vector(s) | Value::List(s) => s.items().to_vec(),
        other => panic!("a vector: {other:?}"),
    }
}

fn ints(v: &Value) -> Vec<i64> {
    items(v)
        .iter()
        .map(|v| match v {
            Value::Int(n) => *n,
            other => panic!("an int: {other:?}"),
        })
        .collect()
}

fn field(m: &Value, k: &str) -> Value {
    ClojureApp::get(m, k).unwrap_or(Value::Nil)
}

fn click(app: &mut ClojureApp, svc: &mut MemoryServices) {
    app.on_wheel(calc_core::wheel::Wheel::Click, calc_core::wheel::Side::Right, svc);
}

fn tap(app: &mut ClojureApp, svc: &mut MemoryServices, k: Key) {
    app.on_key(Input::KeyDown(k), svc);
    app.on_key(Input::KeyUp(k), svc);
}

fn frame(app: &mut ClojureApp, svc: &mut MemoryServices) {
    svc.tick(50);
    app.tick(svc);
    assert!(!app.failed(), "{}", app.error_text());
}

/// Hold `want` and nothing else.
fn hold(app: &mut ClojureApp, svc: &mut MemoryServices, held: &mut Option<Key>, want: Option<Key>) {
    if want != *held {
        if let Some(k) = *held {
            app.on_key(Input::KeyUp(k), svc);
        }
        if let Some(k) = want {
            app.on_key(Input::KeyDown(k), svc);
        }
        *held = want;
    }
}

// ---- Rock Paper Scissors --------------------------------------------------------------------------

/// = closes the instructions without picking anything, at launch and after SHIFT C. The game opens
/// on the hand picker (light or dark); the next = picks the hand, the one after throws. A digit
/// picks or throws at once.
#[test]
fn rps_leaving_the_instructions_throws_no_hand() {
    let mut svc = MemoryServices::default();
    let mut app = ClojureApp::installed(variant(&rps(), (128, 64), ""));
    app.on_resume(&mut svc);
    assert!(!app.failed() && app.help_open(), "{}", app.error_text());
    let state = |a: &ClojureApp| kw(a.model().expect("running"), "state");
    tap(&mut app, &mut svc, Key::Eq);
    assert!(!app.help_open());
    assert_eq!(state(&app), "hand", "at launch");
    tap(&mut app, &mut svc, Key::Shift);
    app.on_key(Input::Key(Key::C), &mut svc);
    assert!(app.help_open());
    tap(&mut app, &mut svc, Key::Eq);
    assert_eq!(state(&app), "hand", "after SHIFT C");
    tap(&mut app, &mut svc, Key::Eq);
    assert_eq!(state(&app), "choose", "the next = picks the hand");
    tap(&mut app, &mut svc, Key::Eq);
    assert_eq!(state(&app), "reveal", "the next = throws");
    let (mut app, mut svc) = launch(variant(&rps(), (128, 64), ""), 1000);
    tap(&mut app, &mut svc, Key::Digit(2));
    assert_eq!(state(&app), "choose", "a digit picks the hand at once");
    tap(&mut app, &mut svc, Key::Digit(2));
    assert_eq!(state(&app), "reveal", "a digit throws at once");
}

/// Neither hand comes first: the picker's order is random per launch, a first launch selects
/// whichever is shown first, and 1 and 2 pick what is shown in each place.
#[test]
fn rps_hand_order_is_random() {
    let mut firsts = std::collections::BTreeSet::new();
    for seed in 0..12 {
        let (mut app, mut svc) = launch(variant(&rps(), (128, 64), ""), 1000 + seed * 37);
        let m = app.model().expect("running");
        let order: Vec<String> = items(&field(m, "order"))
            .iter()
            .map(|v| match v {
                Value::Keyword(s) => s.to_string(),
                other => panic!("a hand: {other:?}"),
            })
            .collect();
        assert_eq!(order.len(), 2);
        assert_ne!(order[0], order[1]);
        assert_eq!(kw(m, "hand"), order[0], "a first launch selects the first hand shown");
        tap(&mut app, &mut svc, Key::Digit(2));
        assert_eq!(kw(app.model().expect("running"), "hand"), order[1], "2 picks the second hand shown");
        firsts.insert(order[0].clone());
    }
    assert_eq!(firsts.len(), 2, "both hands come first sometimes");
}

// ---- Flap ---------------------------------------------------------------------------------------

/// One flight: a flap when the bird is about to drop below a line above the bottom of the next
/// gap (the line that leaves as much room above the flap as below it), with an error of `px` in
/// the line, pressed up to `late` frames late. The gap and the flap are asked of the game. Returns
/// the score.
fn flap_flight(src: Rc<AppSource>, seed: u64, px: i64, late: i64) -> i64 {
    let (mut app, mut svc) = launch(src, 1000 + seed * 7919);
    click(&mut app, &mut svc);
    let mut rng = Rng(seed);
    let m = app.model().expect("running").clone();
    let gap = match app.call_var("plisp.flap/gap-of", vec![field(&m, "arena")]) {
        Ok(Value::Int(n)) => n,
        other => panic!("gap-of: {other:?}"),
    };
    let up = int(&app.call_var("plisp.flap/flap", vec![m, Value::keyword("flap")]).expect("flap"), "vy");
    // Gravity is 4 (1/16 px a tick a tick).
    let rise = up * up / 128;
    let (mut due, mut err) = (None, 0);
    for _ in 0..20 * 60 {
        let m = app.model().expect("running").clone();
        if kw(&m, "state") == "dead" {
            break;
        }
        let pipe = items(&field(&m, "pipes")).into_iter().find(|p| int(p, "x") / 16 + 8 >= 24);
        let ar = field(&m, "arena");
        let low = pipe.map_or(int(&ar, "y") + int(&ar, "h") / 2 + 8, |p| int(&p, "gap") + gap);
        let room = (gap - 4 - rise).max(0) / 2;
        let ahead = (int(&m, "y") + int(&m, "vy") * 3) / 16 + 4;
        match due {
            None if int(&m, "vy") > 0 && ahead > low - room + err => {
                due = Some(rng.next(late + 1));
                err = rng.next(2 * px + 1) - px;
            }
            Some(0) => {
                tap(&mut app, &mut svc, Key::Digit(5));
                due = None;
            }
            Some(n) => due = Some(n - 1),
            None => {}
        }
        frame(&mut app, &mut svc);
    }
    int(app.model().expect("running"), "score")
}

#[test]
fn flap_a_person_passes_some_pipes_and_not_all() {
    for screen in [(128, 64), (128, 32)] {
        let src = variant(&flap(), screen, "");
        let mut scores: Vec<i64> =
            (1..=7).map(|s| flap_flight(src.clone(), s, 2, 1)).collect();
        scores.sort();
        println!("flap {screen:?}: the bot passes {scores:?} pipes in up to a minute");
        assert!(scores[3] >= 3, "{screen:?}: half the flights pass fewer than 3 pipes: {scores:?}");
        assert!(scores[0] < 40, "{screen:?}: no flight ever ends: {scores:?}");
    }
}

/// The gaps move on every screen: 40 pipes from one seed do not all stand at one height.
#[test]
fn flap_gaps_move() {
    for screen in [(128, 64), (128, 32)] {
        let (app, _svc) = launch(variant(&flap(), screen, ""), 1000);
        let mut m = app.model().expect("running").clone();
        let mut tops = std::collections::BTreeSet::new();
        for _ in 0..40 {
            m = app.call_var("plisp.flap/add-pipe", vec![m, Value::Int(0)]).expect("a pipe");
            tops.insert(int(items(&field(&m, "pipes")).last().expect("a pipe"), "gap"));
        }
        println!("flap {screen:?}: gap tops {tops:?}");
        assert!(tops.len() >= 3, "{screen:?}: the gaps stand at {tops:?}");
    }
}

// ---- Flameball ----------------------------------------------------------------------------------

/// How many ticks of a crossing a swing returns the ball in, at speed `mult`: the game's own
/// `tick` and `swing` on a copy of a match with the ball just sent to the player.
fn swing_window(app: &ClojureApp, mult: i64) -> usize {
    let set = [
        ("phase", Value::keyword("fly")),
        ("from", Value::keyword("cpu")),
        ("p", Value::Int(0)),
        ("mult", Value::Int(mult)),
        ("cool", Value::Int(0)),
    ];
    let mut e = match app.model() {
        Some(Value::Map(d)) => d.entries().to_vec(),
        other => panic!("{other:?}"),
    };
    for (k, v) in set {
        e.retain(|(x, _)| !matches!(x, Value::Keyword(n) if &**n == k));
        e.push((Value::keyword(k), v));
    }
    let mut m = Value::map(e).expect("a map");
    let mut n = 0;
    for _ in 0..60 {
        m = app.call_var("plisp.flameball/tick", vec![m]).expect("tick");
        if kw(&m, "phase") != "fly" {
            break;
        }
        let args = vec![m.clone(), Value::keyword("swing")];
        let s = app.call_var("plisp.flameball/swing", args).expect("swing");
        n += usize::from(int(&s, "rally") > int(&m, "rally"));
    }
    n
}

/// One match: the bot swings for the middle of the window, up to 0.1 s early or late.
fn flameball_match(seed: u64) -> (i64, i64) {
    let (mut app, mut svc) = launch(variant(&flameball(), (128, 64), ""), 1000 + seed * 7919);
    let mut rng = Rng(seed);
    click(&mut app, &mut svc);
    let mut plan = None;
    for _ in 0..20 * 240 {
        let m = app.model().expect("running").clone();
        if kw(&m, "state") == "dead" {
            break;
        }
        let step = 42 * int(&m, "mult") / 1000;
        if kw(&m, "phase") == "fly" && kw(&m, "from") == "cpu" {
            let at = *plan.get_or_insert_with(|| 930 + (rng.next(5) - 2) * step);
            if int(&m, "p") < at && int(&m, "p") + step >= at {
                tap(&mut app, &mut svc, Key::Digit(5));
            }
        } else {
            plan = None;
        }
        frame(&mut app, &mut svc);
    }
    let m = app.model().expect("running");
    (int(m, "you"), int(m, "cpu"))
}

#[test]
fn flameball_a_swing_has_a_window_and_a_person_wins_some_matches() {
    let (mut app, mut svc) = launch(variant(&flameball(), (128, 64), ""), 1000);
    click(&mut app, &mut svc);
    for mult in [1000, 1500, 2000, 2500] {
        let w = swing_window(&app, mult);
        println!("flameball at {mult}: a {w}-tick swing window");
        assert!(w >= 3, "at {mult} a swing has {w} ticks; a person needs 3 (0.15 s)");
    }
    let ends: Vec<(i64, i64)> = (1..=12).map(flameball_match).collect();
    println!("flameball (you, device) hearts: {ends:?}");
    let won = ends.iter().filter(|(you, cpu)| *you > 0 && *cpu <= 0).count();
    assert!((3..=10).contains(&won), "the bot wins {won} of 12: {ends:?}");
}

// ---- Mini Snake ---------------------------------------------------------------------------------

/// One game: the bot steers toward the apple it saw 0.2 s ago, one axis then the other. It knows
/// where its own snake is now, as a player who steers it does.
fn snake_game(seed: u64) -> i64 {
    let (mut app, mut svc) = launch(variant(&mini_snake(), (128, 64), ""), 1000 + seed * 7919);
    click(&mut app, &mut svc);
    let mut seen: Vec<Value> = Vec::new();
    for _ in 0..20 * 120 {
        let m = app.model().expect("running").clone();
        if kw(&m, "state") == "dead" {
            break;
        }
        seen.push(m);
        if seen.len() > REACTION_FRAMES {
            let late = &seen[seen.len() - 1 - REACTION_FRAMES];
            let food = ints(&field(late, "food"));
            let now = &seen[seen.len() - 1];
            let head = ints(&items(&field(now, "body"))[0]);
            let want = if food[0] > head[0] {
                Key::Digit(6)
            } else if food[0] < head[0] {
                Key::Digit(4)
            } else if food[1] > head[1] {
                Key::Digit(2)
            } else {
                Key::Digit(8)
            };
            // The game refuses a straight reverse: turn aside first.
            let want = match (kw(now, "dir").as_str(), want) {
                ("e", Key::Digit(4)) | ("w", Key::Digit(6)) => Key::Digit(2),
                ("n", Key::Digit(2)) | ("s", Key::Digit(8)) => Key::Digit(6),
                (_, k) => k,
            };
            tap(&mut app, &mut svc, want);
        }
        frame(&mut app, &mut svc);
    }
    int(app.model().expect("running"), "score")
}

#[test]
fn mini_snake_a_person_eats_several_apples() {
    let mut scores: Vec<i64> = (1..=5).map(snake_game).collect();
    scores.sort();
    println!("mini snake: scores {scores:?}");
    assert!(scores[2] >= 5, "half the games eat fewer than 5 apples: {scores:?}");
}

// ---- Slipstream ---------------------------------------------------------------------------------

/// One flight: the bot looks at the blocks it saw 0.2 s ago and holds the side whose path stays
/// clear longest. Returns (stage, distance).
fn slipstream_flight(seed: u64) -> (i64, i64) {
    let (mut app, mut svc) = launch(variant(&slipstream(), (128, 64), ""), 1000 + seed * 7919);
    click(&mut app, &mut svc);
    let mut seen: Vec<Value> = Vec::new();
    let mut held = None;
    for _ in 0..20 * 120 {
        let m = app.model().expect("running").clone();
        if kw(&m, "state") == "dead" {
            break;
        }
        seen.push(m);
        if seen.len() > REACTION_FRAMES {
            let blocks: Vec<Vec<i64>> =
                items(&field(&seen[seen.len() - 1 - REACTION_FRAMES], "blocks")).iter().map(ints).collect();
            let now = &seen[seen.len() - 1];
            let (x, sz, speed) = (int(now, "x"), int(now, "z") + 38, int(now, "speed"));
            // How far a path that moves `off` sideways (as fast as the ship can) stays clear,
            // with 4 to spare over the hit distance of 13.
            let clear = |off: i64| {
                blocks
                    .iter()
                    .filter(|b| b[1] + b[2] > sz - 4 && b[1] - sz < 170)
                    .map(|b| {
                        let dist = (b[1] - sz).max(0);
                        let can = dist / speed * (5 * speed / 6);
                        let at = x + off.clamp(-can, can);
                        if (b[0] - at).abs() < 17 { dist } else { 1000 }
                    })
                    .min()
                    .unwrap_or(1000)
            };
            let best = [0, -20, 20, -40, 40, -70, 70, -100, 100]
                .into_iter()
                .max_by_key(|o: &i64| (clear(*o), -o.abs()))
                .expect("a path");
            let want = match best.signum() {
                -1 => Some(Key::Digit(4)),
                1 => Some(Key::Mul),
                _ => None,
            };
            hold(&mut app, &mut svc, &mut held, want);
        }
        frame(&mut app, &mut svc);
    }
    let m = app.model().expect("running");
    (int(m, "level"), int(m, "score"))
}

#[test]
fn slipstream_a_person_gets_past_the_first_neck() {
    let out: Vec<(i64, i64)> = (1..=6).map(slipstream_flight).collect();
    println!("slipstream: (stage, distance) {out:?}");
    let past = out.iter().filter(|(stage, _)| *stage >= 2).count();
    assert!(past >= 3, "the bot passes the first neck in {past} of 6 flights: {out:?}");
}

// ---- Deep dive ----------------------------------------------------------------------------------

/// The cells from the start (2, 2) to the hatch of the cave in `m`, through open water.
fn way_to_hatch(m: &Value) -> Option<usize> {
    let cells = ints(&field(&field(m, "cave"), "cells"));
    let hatch = items(&field(m, "things"))
        .iter()
        .map(items)
        .find(|t| matches!(&t[2], Value::Keyword(k) if &**k == "box"))
        .expect("a hatch");
    let cell = |v: &Value| match v {
        Value::Int(n) => (*n / 256) as usize,
        other => panic!("{other:?}"),
    };
    let goal = cell(&hatch[0]) + cell(&hatch[1]) * 20;
    let mut dist = vec![None; 400];
    let mut q = std::collections::VecDeque::from([42usize]);
    dist[42] = Some(0);
    while let Some(at) = q.pop_front() {
        for k in [at + 1, at - 1, at + 20, at - 20] {
            let (x, y) = (k % 20, k / 20);
            if x > 0 && y > 0 && x < 19 && y < 19 && cells[k] == 0 && dist[k].is_none() {
                dist[k] = dist[at].map(|d: usize| d + 1);
                q.push_back(k);
            }
        }
    }
    dist[goal]
}

#[test]
fn deepdive_every_hatch_can_be_reached_on_half_the_air() {
    let mut worst = 0;
    for seed in 1..=8 {
        let (mut app, mut svc) = launch(variant(&deepdive(), (128, 64), ""), 1000 + seed * 7919);
        click(&mut app, &mut svc);
        let mut m = app.model().expect("running").clone();
        for level in 1..=4 {
            if level > 1 {
                let args = vec![m.clone(), Value::Int(level), field(&m, "seed")];
                m = app.call_var("plisp.deepdive/new-cave", args).expect("a cave");
            }
            let d = way_to_hatch(&m);
            assert!(d.is_some(), "seed {seed} dive {level}: no way to the hatch");
            worst = worst.max(d.unwrap_or(0));
        }
    }
    // 22 of 256 of a cell a tick. Half of the 900 ticks of air is for turning and looking.
    let ticks = worst * 256 / 22;
    println!("deepdive: the longest way to a hatch is {worst} cells, {ticks} of 900 ticks");
    assert!(ticks <= 450, "the way to a hatch takes {ticks} of 900 ticks of air");
}

// ---- the demos (CADR-0105) -----------------------------------------------------------------------

/// Two minutes of a game's demo: how often the game ended, and the longest time it stood still.
fn demo_run(src: AppSource, over: &str) -> (usize, u64) {
    let mut svc = MemoryServices::default();
    svc.tick(1000);
    let mut app = ClojureApp::installed(variant(&src, (128, 64), ""));
    app.on_resume(&mut svc);
    assert!(app.help_open());
    assert!(app.set_demo(true, &mut svc), "{} has a player", src.name);
    assert!(!app.help_open(), "the demo skips the instructions");
    let (mut ends, mut was_over, mut still, mut longest) = (0, false, 0u64, 0u64);
    let mut last = String::new();
    for _ in 0..20 * 120 {
        svc.tick(50);
        app.tick(&mut svc);
        assert!(!app.failed() && app.demo_on(), "{}: {}", src.name, app.error_text());
        let is_over = kw(app.model().expect("running"), "state") == over;
        ends += usize::from(is_over && !was_over);
        was_over = is_over;
        let view = format!("{:?}", app.view());
        still = if view == last { still + 50 } else { 0 };
        longest = longest.max(still);
        last = view;
    }
    (ends, longest)
}

#[test]
fn the_demos_play_lose_and_start_again() {
    let all = [
        (paddle(), "dead", 1),
        (flap(), "dead", 3),
        (rps(), "over", 2),
        (snake(), "dead", 1),
        (mini_snake(), "dead", 1),
        (runner(), "dead", 2),
        (flameball(), "dead", 1),
        (slipstream(), "dead", 1),
        (deepdive(), "dead", 1),
    ];
    for (src, over, at_least) in all {
        let name = src.name.clone();
        let (ends, still) = demo_run(src, over);
        println!("demo {name}: {ends} games in two minutes, still for {still} ms at most");
        assert!(ends >= at_least, "{name}: {ends} games ended");
        assert!(ends <= 30, "{name}: {ends} games ended, too many to follow");
        assert!(still <= 4000, "{name}: nothing moved for {still} ms");
    }
}

/// Deep dive's demo in many caves: it goes places (the sub is not stuck), picks up treasure, and
/// runs out of air. The shared test cannot see a stuck sub, because the air bar always moves.
#[test]
fn the_deepdive_demo_explores_every_cave() {
    let (mut scored, mut ended, mut dived, mut worst) = (0, 0, 0, 0u64);
    for seed in 0..20u64 {
        let mut svc = MemoryServices::default();
        svc.tick(1000 + seed * 7919);
        let mut app = ClojureApp::installed(variant(&deepdive(), (128, 64), ""));
        app.on_resume(&mut svc);
        assert!(app.set_demo(true, &mut svc));
        let (mut home, mut stuck, mut longest, mut best, mut ends, mut level) =
            ((0, 0), 0u64, 0u64, 0, 0, 1);
        let mut was_dead = false;
        for _ in 0..20 * 120 {
            svc.tick(50);
            app.tick(&mut svc);
            assert!(!app.failed() && app.demo_on(), "seed {seed}: {}", app.error_text());
            let m = app.model().expect("running");
            let dead = kw(m, "state") == "dead";
            ends += usize::from(dead && !was_dead);
            was_dead = dead;
            best = best.max(int(m, "score"));
            level = level.max(int(m, "level"));
            let at = (int(m, "x"), int(m, "y"));
            // within half a cell of one place: turning on the spot, or pushing at a wall
            if dead || (at.0 - home.0).abs() > 128 || (at.1 - home.1).abs() > 128 {
                (home, stuck) = (at, 0);
            } else {
                stuck += 50;
            }
            longest = longest.max(stuck);
        }
        println!("deepdive demo {seed}: best {best}, dive {level}, {ends} ends, in one place {longest} ms");
        scored += usize::from(best >= 10);
        ended += usize::from(ends > 0);
        dived += usize::from(level > 1);
        worst = worst.max(longest);
    }
    println!("deepdive demo: {scored} scored, {dived} dived, {ended} ended, of 20; worst {worst} ms");
    assert_eq!(scored, 20, "the demo finds treasure in every cave");
    assert!(dived >= 15, "the demo takes the hatch: {dived} of 20");
    assert!(ended >= 15, "the demo runs out of air: {ended} of 20");
    assert!(worst <= 6000, "the sub stayed in one place for {worst} ms");
}

#[test]
fn a_demo_ends_at_a_persons_input_and_lets_go_of_its_key() {
    let mut svc = MemoryServices::default();
    let mut app = ClojureApp::installed(variant(&paddle(), (128, 64), ""));
    app.on_resume(&mut svc);
    app.set_demo(true, &mut svc);
    for _ in 0..200 {
        frame(&mut app, &mut svc);
        if int(app.model().expect("running"), "pv") != 0 {
            break;
        }
    }
    assert_ne!(int(app.model().expect("running"), "pv"), 0, "the player holds a key");
    app.on_key(Input::KeyUp(Key::Digit(9)), &mut svc);
    assert!(!app.demo_on());
    assert_eq!(int(app.model().expect("running"), "pv"), 0, "the key is let go");
    // The input that ends the demo does nothing else (CADR-0098 decision 2): a click does not
    // pause the game, a key does not move the paddle.
    app.set_demo(true, &mut svc);
    for _ in 0..100 {
        frame(&mut app, &mut svc);
    }
    let state = kw(app.model().expect("running"), "state");
    app.on_key(Input::KeyDown(Key::Digit(8)), &mut svc);
    assert!(!app.demo_on());
    assert_eq!(int(app.model().expect("running"), "pv"), 0);
    app.set_demo(true, &mut svc);
    frame(&mut app, &mut svc);
    app.on_wheel(calc_core::wheel::Wheel::Click, calc_core::wheel::Side::Right, &mut svc);
    assert!(!app.demo_on());
    assert_eq!(kw(app.model().expect("running"), "state"), state);
    // Off, and an app with no player (every game has one, so one is taken out of Deep dive).
    app.set_demo(true, &mut svc);
    assert!(!app.set_demo(false, &mut svc) && !app.demo_on());
    let mut none = deepdive();
    let text = none.files[0].replace("  :demo   demo", "");
    assert_ne!(text, none.files[0], "Deep dive has a player to take out");
    none.files = vec![Cow::Owned(text)].into();
    let (mut app, mut svc) = launch(variant(&none, (128, 64), ""), 1000);
    assert!(!app.set_demo(true, &mut svc) && !app.demo_on());
    // A player that fails ends the demo, not the app.
    let bad = "(ns plisp.paddle) (defn demo [m cx] (nth [] 3))";
    let (mut app, mut svc) = launch(variant(&paddle(), (128, 64), bad), 1000);
    app.set_demo(true, &mut svc);
    for _ in 0..20 {
        frame(&mut app, &mut svc);
    }
    assert!(!app.demo_on() && !app.failed());
}
