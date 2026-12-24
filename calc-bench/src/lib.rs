//! The runtime benchmark (`docs/plans/runtime-roadmap.md` Chapter 0, CADR-0088). Every baked game
//! is loaded and played under the device's 256 KB meter. Built for `wasm32-unknown-unknown`, its
//! heap sizes are counted with 32-bit pointers as on the RP2350 (the 64-bit host overstates
//! pointer-heavy data). `tools/bench/run.mjs` drives the exports from node, times each load, and
//! appends one record to `docs/perf/runtime-log.jsonl`.
//!
//! The game list mirrors `calc-sim/src/builtin_apps.rs`; a game added there is added here too
//! (the record names every game it measured, so a missing one shows).
use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::mem::{self, Metered};
use calc_core::view::{AppView, DrawCmd};
use calc_core::wheel::Wheel;
use calc_core::{Input, Key};
use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt::Write;

#[cfg(feature = "shadow")]
mod long;

#[cfg(not(feature = "shadow"))]
#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);
#[cfg(feature = "shadow")]
#[global_allocator]
static HEAP: Metered<long::Probe> = Metered::new(long::Probe::new());

/// (id, name, files in load order, app var).
type Game = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
);

pub(crate) const GAMES: &[Game] = &[
    (
        "plisp/snake",
        "Snake",
        &[
            include_str!("../../apps/snake/src/plisp/snake/art.clj"),
            include_str!("../../apps/snake/src/plisp/snake/input.clj"),
            include_str!("../../apps/snake/src/plisp/snake/rules.clj"),
            include_str!("../../apps/snake/src/plisp/snake/view.clj"),
            include_str!("../../apps/snake/src/plisp/snake/app.clj"),
        ],
        "plisp.snake.app/snake",
    ),
    (
        "plisp/paddle",
        "Paddle",
        &[include_str!("../../apps/paddle/src/plisp/paddle.clj")],
        "plisp.paddle/paddle",
    ),
    (
        "plisp/snake-mini",
        "Mini Snake",
        &[include_str!(
            "../../apps/snake-mini/src/plisp/snake_mini.clj"
        )],
        "plisp.snake-mini/snake",
    ),
    (
        "plisp/flap",
        "Flap",
        &[include_str!("../../apps/flap/src/plisp/flap.clj")],
        "plisp.flap/flap-app",
    ),
    (
        "plisp/runner",
        "Runner",
        &[include_str!(
            "../../apps/runner-mini/src/plisp/runner_mini.clj"
        )],
        "plisp.runner-mini/runner-app",
    ),
    (
        "plisp/flameball",
        "Flameball",
        &[include_str!("../../apps/flameball/src/plisp/flameball.clj")],
        "plisp.flameball/flameball",
    ),
    (
        "plisp/deepdive",
        "Deep dive",
        &[include_str!("../../apps/deepdive/src/plisp/deepdive.clj")],
        "plisp.deepdive/deepdive",
    ),
    (
        "plisp/slipstream",
        "Slipstream",
        &[
            include_str!("../../apps/slipstream/src/plisp/slipstream/view3d.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream/world.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream/view.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream.clj"),
        ],
        "plisp.slipstream/slipstream",
    ),
    (
        "plisp/rps",
        "Rock Paper Scissors",
        &[include_str!("../../apps/rps-mini/src/plisp/rps_mini.clj")],
        "plisp.rps-mini/rps",
    ),
    (
        "plisp/tally",
        "Tally",
        &[include_str!("../../apps/tally/src/plisp/tally.clj")],
        "plisp.tally/tally",
    ),
    (
        "plisp/timer",
        "Timer",
        &[include_str!("../../apps/timer/src/plisp/timer.clj")],
        "plisp.timer/timer",
    ),
    (
        "plisp/converter",
        "Converter",
        &[include_str!("../../apps/converter/src/plisp/converter.clj")],
        "plisp.converter/converter",
    ),
    (
        "plisp/bits",
        "Bits",
        &[include_str!("../../apps/bits/src/plisp/bits.clj")],
        "plisp.bits/bits",
    ),
    (
        "plisp/resistor",
        "Resistor",
        &[include_str!("../../apps/resistor/src/plisp/resistor.clj")],
        "plisp.resistor/resistor",
    ),
    (
        "plisp/plot",
        "Plot",
        &[include_str!("../../apps/plot/src/plisp/plot.clj")],
        "plisp.plot/plot",
    ),
    (
        "plisp/steps",
        "Steps",
        &[include_str!("../../apps/steps/src/plisp/steps.clj")],
        "plisp.steps/steps",
    ),
    (
        "plisp/beam",
        "Beam",
        &[include_str!("../../apps/beam/src/plisp/beam.clj")],
        "plisp.beam/beam",
    ),
    (
        "system/calculator",
        "Calculator",
        &[
            include_str!("../../apps/calc/src/plisp/calc/keys.clj"),
            include_str!("../../apps/calc/src/plisp/calc/editor.clj"),
            include_str!("../../apps/calc/src/plisp/calc/result.clj"),
            include_str!("../../apps/calc/src/plisp/calc/session.clj"),
            include_str!("../../apps/calc/src/plisp/calc/clock.clj"),
            include_str!("../../apps/calc/src/plisp/calc/save.clj"),
            include_str!("../../apps/calc/src/plisp/calc/app.clj"),
        ],
        "plisp.calc.app/calc",
    ),
];

/// One game's measurements.
#[derive(Default)]
struct Result {
    live: usize,
    peak: usize,
    /// The loaded app's code in heap bytes (`ClojureApp::code_bytes`): every function a var
    /// holds, prelude and plisp.game included. The part of `live` that code in flash (CADR-0088
    /// F3) can take off the heap.
    code: usize,
    error: Option<String>,
    frames: u32,
    steps_mean: u32,
    steps_max: u32,
    /// The frame (0-based) that took `steps_max`.
    worst_frame: u32,
}

thread_local! {
    static OUT: RefCell<String> = const { RefCell::new(String::new()) };
    static APP: RefCell<Option<(ClojureApp, MemoryServices, Result)>> = const { RefCell::new(None) };
    static SRC: RefCell<Option<(u32, &'static AppSource)>> = const { RefCell::new(None) };
}

/// A game's source, macros expanded as the package build does (CADR-0074), owned and leaked so
/// it lives as long as a baked source would. Built before the measurement starts.
/// Set by `bench_installed`: each file gets a comment at its end, so its text has no code image and
/// the game loads as an app sent over USB does.
static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[unsafe(no_mangle)]
pub extern "C" fn bench_installed(on: u32) {
    INSTALLED.store(on != 0, std::sync::atomic::Ordering::Relaxed);
    calc_core::image::APPS_OFF.store(on != 0, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn source(g: &Game) -> &'static AppSource {
    let files: Vec<Cow<'static, str>> = g
        .2
        .iter()
        .map(|f| {
            if calc_core::expand::mentions_macros(f) {
                Cow::Owned(calc_core::expand::expand_source(f).unwrap_or_else(|_| f.to_string()))
            } else {
                Cow::Borrowed(*f)
            }
        })
        .map(|f: Cow<'static, str>| {
            if INSTALLED.load(std::sync::atomic::Ordering::Relaxed) {
                Cow::Owned(format!("{f}
;; installed
"))
            } else {
                f
            }
        })
        .collect();
    Box::leak(Box::new(AppSource {
        id: AppId::from_static(g.0),
        name: Cow::Borrowed(g.1),
        files: Cow::Owned(files),
        app_var: Cow::Borrowed(g.3),
        screen: (128, 64),
        check_manifest: g.0 != "system/calculator",
    }))
}

pub(crate) fn app_error(app: &ClojureApp) -> Option<String> {
    match app.view() {
        AppView::Draw(cmds) => cmds
            .iter()
            .any(|c| matches!(c, DrawCmd::Text { text, .. } if text == "APP ERROR"))
            .then(|| app.error_text().to_string()),
        // the Calculator draws through the shell renderer (CADR-0117): not an error
        _ => None,
    }
}

/// How many games there are.
#[unsafe(no_mangle)]
pub extern "C" fn bench_count() -> u32 {
    GAMES.len() as u32
}

/// Make game `i`'s source ready (macros expanded on the host, as the package build does), so
/// that `bench_load`, and node's load time, cover only the device's part.
#[unsafe(no_mangle)]
pub extern "C" fn bench_prepare(i: u32) -> u32 {
    let Some(g) = GAMES.get(i as usize) else {
        return 1;
    };
    let src = source(g);
    SRC.with(|s| *s.borrow_mut() = Some((i, src)));
    0
}

/// Load game `i` (index into the list) under the meter: the measurement of live and peak heap
/// starts after its source is ready (`bench_prepare`, or here if it was not called). node times
/// this call (the load time).
#[unsafe(no_mangle)]
pub extern "C" fn bench_load(i: u32) -> u32 {
    let Some(g) = GAMES.get(i as usize) else {
        return 1;
    };
    APP.with(|a| *a.borrow_mut() = None);
    // a stress app may have set it
    calc_core::vm::MODE.store(calc_core::vm::IMAGES, std::sync::atomic::Ordering::Relaxed);
    let src = match SRC.with(|s| *s.borrow()) {
        Some((j, src)) if j == i => src,
        _ => source(g),
    };
    let mut svc = MemoryServices::default();
    let (app, r) = mem::scoped(|| {
        mem::reset_peak();
        let base = mem::in_use();
        let mut app = ClojureApp::new(src);
        app.on_resume(&mut svc);
        let r = Result {
            live: mem::in_use().saturating_sub(base),
            peak: mem::peak().saturating_sub(base),
            error: app_error(&app),
            ..Result::default()
        };
        (app, r)
    });
    let mut r = r;
    r.code = app.code_bytes();
    let failed = r.error.is_some();
    APP.with(|a| *a.borrow_mut() = Some((app, svc, r)));
    u32::from(failed)
}

/// Play the loaded game for `frames` frames of 50 ms: a click starts it, then a key on the top
/// half and one on the bottom half are pressed and let go in turn (steering for every game).
/// Records the mean and the worst eval steps per frame (counted in polls of 256 steps).
#[unsafe(no_mangle)]
pub extern "C" fn bench_play(frames: u32) -> u32 {
    APP.with(|a| {
        let mut a = a.borrow_mut();
        let Some((app, svc, r)) = a.as_mut() else {
            return 1;
        };
        if r.error.is_some() {
            return 1;
        }
        mem::scoped(|| {
            app.on_wheel(Wheel::Click, calc_core::wheel::Side::Right, svc);
            let start = calc_core::clojure_app::eval_polls();
            let mut worst = 0u32;
            let mut worst_frame = 0u32;
            for f in 0..frames {
                let before = calc_core::clojure_app::eval_polls();
                match f % 16 {
                    0 => app.on_key(Input::Key(Key::Digit(8)), svc),
                    4 => app.on_key(Input::KeyUp(Key::Digit(8)), svc),
                    8 => app.on_key(Input::Key(Key::Digit(2)), svc),
                    12 => app.on_key(Input::KeyUp(Key::Digit(2)), svc),
                    _ => {}
                }
                svc.tick(50);
                app.tick(svc);
                let took = calc_core::clojure_app::eval_polls().wrapping_sub(before);
                if took > worst {
                    worst = took;
                    worst_frame = f;
                }
            }
            let total = calc_core::clojure_app::eval_polls().wrapping_sub(start);
            r.frames = frames;
            r.steps_mean = total.saturating_mul(256) / frames.max(1);
            r.steps_max = worst.saturating_mul(256);
            r.worst_frame = worst_frame;
            if r.error.is_none() {
                r.error = app_error(app);
            }
        });
        0
    })
}

/// The loaded game's result as one JSON object; returns its length (read it at `bench_out`).
#[unsafe(no_mangle)]
pub extern "C" fn bench_result(i: u32) -> u32 {
    let g = GAMES.get(i as usize);
    APP.with(|a| {
        let a = a.borrow();
        OUT.with(|o| {
            let mut o = o.borrow_mut();
            o.clear();
            let (Some(g), Some((_, _, r))) = (g, a.as_ref()) else {
                return 0;
            };
            let err = match &r.error {
                Some(e) => format!("\"{}\"", e.replace('\\', "\\\\").replace('"', "'").replace(char::is_control, " ")),
                None => "null".to_string(),
            };
            let _ = write!(
                o,
                "{{\"id\":\"{}\",\"live\":{},\"peak\":{},\"code\":{},\"error\":{},\"frames\":{},\"steps_mean\":{},\"steps_max\":{},\"worst_frame\":{},\"ptr_bytes\":{}}}",
                g.0,
                r.live,
                r.peak,
                r.code,
                err,
                r.frames,
                r.steps_mean,
                r.steps_max,
                r.worst_frame,
                core::mem::size_of::<usize>()
            );
            o.len() as u32
        })
    })
}

/// Where `bench_result` wrote its JSON.
#[unsafe(no_mangle)]
pub extern "C" fn bench_out() -> *const u8 {
    OUT.with(|o| o.borrow().as_ptr())
}

/// Sizes of the core types on this target (32-bit on wasm32, as on the device).
#[unsafe(no_mangle)]
pub extern "C" fn bench_sizes() -> u32 {
    OUT.with(|o| {
        let mut o = o.borrow_mut();
        o.clear();
        let _ = write!(
            o,
            "{{\"form\":{},\"value\":{},\"closure\":{},\"arity\":{},\"frame\":{},\"var\":{}}}",
            core::mem::size_of::<calc_core::Form>(),
            core::mem::size_of::<calc_core::Value>(),
            core::mem::size_of::<calc_core::Closure>(),
            core::mem::size_of::<calc_core::Arity>(),
            core::mem::size_of::<calc_core::Frame>(),
            core::mem::size_of::<calc_core::Var>()
        );
        o.len() as u32
    })
}

// ---- stress apps (tools/bench/stress.mjs) --------------------------------------------------------

/// `n` sprites of 8 x 8 that move and bounce, one `:sprite` command each.
fn sprites(n: u32) -> String {
    format!(
        r#"(ns plisp.stress
  (:require [plisp.app :refer [defapp]] [plisp.game :as g :refer [defsprite]]))
(defsprite ball "..XXXX.." ".XXXXXX." "XX.XXXXX" "XXXXXXXX" "XXXXXXXX" "XXXXXXXX" ".XXXXXX." "..XXXX..")
(defn one [i] {{:x (mod (* i 37) 120) :y (mod (* i 23) 56) :dx (inc (mod i 3)) :dy (inc (mod i 2))}})
(defn new-game [m] {{:state :playing :balls (mapv one (range {n}))}})
(defn move [b]
  (let [x (+ (:x b) (:dx b)) y (+ (:y b) (:dy b))]
    {{:x x :y y
     :dx (if (or (< x 0) (> x 120)) (- (:dx b)) (:dx b))
     :dy (if (or (< y 0) (> y 56)) (- (:dy b)) (:dy b))}}))
(defn tick [m] (update m :balls (fn [bs] (mapv move bs))))
(defn draw [m screen] (mapv (fn [b] [:sprite ball (:x b) (:y b)]) (:balls m)))
(defapp app {{:id :plisp/stress :name "Stress" :version 1 :requires #{{:display/at-least-128x32}} :input #{{:raw}}}}
  :init (g/init new-game {{:title "STRESS"}})
  :update (g/handle {{:start new-game :tick tick :keys (fn [m k] m) :rate 20}})
  :view draw
  :subs g/subscriptions)"#
    )
}

/// Water on a grid of 64 by `rows` in one flat vector of 0 and 1: each drop falls, or slides down
/// to a side, or moves sideways. The view merges runs of water in a row, at most 500 commands.
fn water(rows: u32) -> String {
    format!(
        r#"(ns plisp.stress
  (:require [plisp.app :refer [defapp]] [plisp.game :as g]))
(def w 64)
(def h {rows})
(defn new-game [m]
  {{:state :playing :n 0
   :grid (mapv (fn [i] (if (and (< i (quot (* w h) 2)) (< (mod (* i 7) 10) 6)) 1 0)) (range (* w h)))}})
(defn swap [g a b] (assoc (assoc g a 0) b 1))
(defn drop-one [g i side]
  (let [x (mod i w) below (+ i w) bottom (* w h)]
    (cond
      (>= below bottom) g
      (zero? (nth g below)) (swap g i below)
      :else
      (let [nx (+ x side) in? (and (>= nx 0) (< nx w))]
        (cond
          (not in?) g
          (zero? (nth g (+ below side))) (swap g i (+ below side))
          (zero? (nth g (+ i side))) (swap g i (+ i side))
          :else g)))))
(defn fall [g side]
  (loop [i (dec (* w h)) g g]
    (if (neg? i)
      g
      (recur (dec i) (if (zero? (nth g i)) g (drop-one g i side))))))
(defn tick [m]
  (let [n (inc (:n m))]
    (assoc m :n n :grid (fall (:grid m) (if (even? n) 1 -1)))))
(defn runs [g]
  (loop [i 0 start nil out []]
    (if (or (= i (* w h)) (>= (count out) 500))
      out
      (let [on (= 1 (nth g i)) last? (= (mod i w) (dec w))
            start (if (and on (nil? start)) i start)]
        (if (and start (or last? (not on)))
          (recur (inc i) nil (conj out [:fill (mod start w) (quot start w) (- (if on (inc i) i) start) 1]))
          (recur (inc i) start out))))))
(defn draw [m screen] (runs (:grid m)))
(defapp app {{:id :plisp/stress :name "Stress" :version 1 :requires #{{:display/at-least-128x32}} :input #{{:raw}}}}
  :init (g/init new-game {{:title "STRESS"}})
  :update (g/handle {{:start new-game :tick tick :keys (fn [m k] m) :rate 20}})
  :view draw
  :subs g/subscriptions)"#
    )
}

/// Load stress app `kind` (0 sprites, 1 water) of size `n` under the meter. `mode` is
/// `vm::MODE`: 0 as an installed app (tree evaluator for its own code), 1 as a baked one (VM).
/// Play it with `bench_play`; read it with `bench_result`.
#[unsafe(no_mangle)]
pub extern "C" fn bench_stress(kind: u32, n: u32, mode: u32) -> u32 {
    APP.with(|a| *a.borrow_mut() = None);
    calc_core::vm::MODE.store(mode as u8, std::sync::atomic::Ordering::Relaxed);
    let text = if kind == 0 { sprites(n) } else { water(n) };
    let text = calc_core::expand::expand_source(&text).unwrap_or(text);
    let src: &'static AppSource = Box::leak(Box::new(AppSource {
        id: AppId::from_static("plisp/stress"),
        name: Cow::Borrowed("Stress"),
        files: Cow::Owned(vec![Cow::Owned(text)]),
        app_var: Cow::Borrowed("plisp.stress/app"),
        screen: (128, 64),
        check_manifest: false,
    }));
    let mut svc = MemoryServices::default();
    let (app, r) = mem::scoped(|| {
        mem::reset_peak();
        let base = mem::in_use();
        let mut app = ClojureApp::new(src);
        app.on_resume(&mut svc);
        let r = Result {
            live: mem::in_use().saturating_sub(base),
            peak: mem::peak().saturating_sub(base),
            error: app_error(&app),
            ..Result::default()
        };
        (app, r)
    });
    let failed = r.error.is_some();
    APP.with(|a| *a.borrow_mut() = Some((app, svc, r)));
    u32::from(failed)
}

// ---- the Clojure Calculator with a full heap (CADR-0146) ------------------------------------------

fn snake() -> Box<dyn App> {
    Box::new(ClojureApp::new(source(&GAMES[0])))
}

/// The Calculator in the simulated device: what it uses, how much a person can define, and whether it
/// comes back after a game when the person's data is full. The text is in `bench_out`.
#[unsafe(no_mangle)]
pub extern "C" fn bench_calc() -> u32 {
    use calc_core::app::AppId;
    use calc_core::wheel::Side;
    use calc_device::sim::SimDevice;
    use std::fmt::Write as _;
    let mut out = String::new();
    mem::scoped(|| {
        mem::reset_peak();
        let mut d = SimDevice::with_calculator(
            MemoryServices::default(),
            Some(calc_device::calc_app::make),
        );
        mem::uncounted(|| {
            let _ = writeln!(out, "start: live {} peak {}", mem::in_use(), mem::peak());
        });
        let enter = |d: &mut SimDevice, form: &str| -> String {
            let _ = d.tap_key(Key::Shift);
            let _ = d.tap_key(Key::C);
            for c in form.chars() {
                d.inject(c);
            }
            let _ = d.tap_key(Key::Eq);
            d.advance_ms(50);
            mem::uncounted(|| {
                let v = d.view();
                v.history.last().map(|e| e.output_line()).unwrap_or_default()
            })
        };
        mem::reset_peak();
        for k in [Key::Open, Key::Add, Key::Digit(1), Key::Spc, Key::Digit(2), Key::Close, Key::Eq, Key::Add, Key::Digit(5), Key::Del, Key::C, Key::Shift, Key::C] {
            let _ = d.tap_key(k);
            d.advance_ms(50);
        }
        let _ = enter(&mut d, "(/ 1 3)");
        mem::uncounted(|| {
            let _ = writeln!(out, "in use: live {} peak {}", mem::in_use(), mem::peak());
        });
        let mut n = 0;
        let mut last = String::new();
        while n < 300 {
            n += 1;
            let form = mem::uncounted(|| format!("(def a{n} (pow 2 16000))"));
            last = enter(&mut d, &form);
            d.advance_ms(3000);
            if last.contains("out of memory") || !last.contains(&format!("a{n}")) {
                break;
            }
        }
        mem::uncounted(|| {
            let _ = writeln!(out, "fill: {n} defs, last {last:?}, live {} peak {}", mem::in_use(), mem::peak());
        });
        let one = enter(&mut d, "(+ 1 1)");
        let free = enter(&mut d, "(def a1 nil)");
        let again = enter(&mut d, "(def b1 (pow 2 16000))");
        mem::uncounted(|| {
            let _ = writeln!(out, "after: {one:?} {free:?} {again:?}");
        });
        // Failed entries only grow the history (the review of CADR-0146).
        for k in 0..60 {
            let long = mem::uncounted(|| {
                format!("(def z{k} (do (+ {}) (pow 2 16000)))", "1 2 3 4 5 6 7 8 9 ".repeat(8))
            });
            last = enter(&mut d, &long);
        }
        let one = enter(&mut d, "(+ 1 1)");
        let free = enter(&mut d, "(def a2 nil)");
        let again = enter(&mut d, "(def b1 (pow 2 16000))");
        mem::uncounted(|| {
            let _ = writeln!(
                out,
                "history: last {last:?}, then {one:?} {free:?} {again:?}, live {}",
                mem::in_use()
            );
        });
        let _ = d.register_app(snake);
        for id in [AppId("plisp/snake"), AppId::ABOUT] {
            let shown = d.show_app(id, Side::Right);
            for _ in 0..40 {
                d.advance_ms(50);
            }
            let used = mem::in_use();
            let there = d.shell().calculator_view().is_some();
            if d.shell().current_id() != AppId::CALCULATOR {
                let _ = d.show_app(AppId::CALCULATOR, Side::Right);
            }
            for _ in 0..40 {
                d.advance_ms(50);
            }
            let got = enter(&mut d, "(+ 2 3)");
            mem::uncounted(|| {
                let _ = writeln!(
                    out,
                    "{}: shown {shown}, calculator loaded then {there}, live {used}; back: {got:?}, live {}, overshoots {}",
                    id.as_str(),
                    mem::in_use(),
                    mem::overshoots()
                );
            });
        }
    });
    let n = out.len() as u32;
    OUT.with(|o| *o.borrow_mut() = out);
    n
}

thread_local! {
    static PROGRAM: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Room for a program of `len` bytes (UTF-8) for `bench_program`; the caller writes it there.
#[unsafe(no_mangle)]
pub extern "C" fn bench_program_buf(len: u32) -> *mut u8 {
    PROGRAM.with(|p| {
        let mut p = p.borrow_mut();
        p.clear();
        p.resize(len as usize, 0);
        p.as_mut_ptr()
    })
}

/// One stack-benchmark program (`tools/bench/stacks/programs`) under the calculator's meter, with
/// 32-bit pointers as on the device (`tools/bench/stacks/heap32.mjs`, METHOD.md §8). `vm` 1 runs every
/// function on the VM (`PLISP_VM=all`), 0 on the tree evaluator. `bench_out` gets
/// `heap: prelude <bytes> peak <bytes> budget <bytes>`, then `out of memory` or `error: …` if it
/// did not finish.
#[unsafe(no_mangle)]
pub extern "C" fn bench_program(vm: u32) -> u32 {
    use std::fmt::Write as _;
    let text = PROGRAM.with(|p| String::from_utf8_lossy(&p.borrow()).into_owned());
    calc_core::vm::MODE.store(
        if vm != 0 { calc_core::vm::ALL } else { calc_core::vm::OFF },
        std::sync::atomic::Ordering::Relaxed,
    );
    let mut out = String::new();
    mem::scoped(|| {
        let env = calc_core::Env::with_prelude();
        let base = mem::in_use();
        mem::reset_peak();
        // One form, so the reader reads the whole file; `do` runs each top-level form in turn.
        let r = calc_core::read(&format!("(do\n{text}\n)")).and_then(|f| calc_core::eval(&f, &env));
        let peak = mem::peak();
        mem::uncounted(|| {
            let _ = write!(out, "heap: prelude {base} peak {peak} budget {}", mem::HEAP_BUDGET);
            match r {
                Ok(_) => {}
                Err(calc_core::Error::OutOfMemory) => out.push_str("\nout of memory"),
                Err(e) => {
                    let _ = write!(out, "\nerror: {e:?}");
                }
            }
        });
        drop(env);
    });
    // Leave the default for the other exports of this instance.
    calc_core::vm::MODE.store(calc_core::vm::IMAGES, std::sync::atomic::Ordering::Relaxed);
    let n = out.len() as u32;
    OUT.with(|o| *o.borrow_mut() = out);
    n
}
