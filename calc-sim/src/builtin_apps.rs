//! The Clojure apps baked into calc-sim (CADR-0066 Decision 6: source by `include_str!` until
//! DG-6), and the slots for apps a host installs at run time (the embed's `install`, minor 6).
//! Each is a `calc_core::clojure_app::AppSource`; the shell launches it on demand.
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::shell::AppFactory;
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

/// Snake (WS-AP's `apps/snake`), in load order: each file's requires come first.
pub static SNAKE_FILES: [&str; 5] = [
    include_str!("../../apps/snake/src/plisp/snake/art.clj"),
    include_str!("../../apps/snake/src/plisp/snake/input.clj"),
    include_str!("../../apps/snake/src/plisp/snake/rules.clj"),
    include_str!("../../apps/snake/src/plisp/snake/view.clj"),
    include_str!("../../apps/snake/src/plisp/snake/app.clj"),
];

/// The same files as the source wants them (a `static`, so a built-in costs no heap).
static SNAKE_SRC_FILES: [Cow<'static, str>; 5] = [
    Cow::Borrowed(SNAKE_FILES[0]),
    Cow::Borrowed(SNAKE_FILES[1]),
    Cow::Borrowed(SNAKE_FILES[2]),
    Cow::Borrowed(SNAKE_FILES[3]),
    Cow::Borrowed(SNAKE_FILES[4]),
];

/// The screen the baked sources name: the frame the code draws (panel.json `frame`, 128 x 64 until
/// SCR1-T9). A sim on the panel's own screen ([`set_screen`]) launches them on that one instead.
pub const SCREEN: (i32, i32) = (crate::panel::FRAME.0 as i32, crate::panel::FRAME.1 as i32);

thread_local! {
    /// The screen this thread's sim gives apps now (SCR1-T6): [`SCREEN`], or the panel's logical one.
    static NOW: std::cell::Cell<(i32, i32)> = const { std::cell::Cell::new(SCREEN) };
}

/// The screen apps launched now get (`AppSource::screen`).
pub fn screen() -> (i32, i32) {
    NOW.with(|c| c.get())
}

/// Give apps launched from now on `screen` (the sim's panel switch). Apps already installed keep
/// the screen they were installed with.
pub fn set_screen(screen: (i32, i32)) {
    NOW.with(|c| c.set(screen));
}

/// A baked app on the screen of the moment: its own `static` (no heap) on [`SCREEN`], else a copy
/// that names the other screen (its files stay borrowed).
fn launch(src: &'static AppSource) -> Box<dyn App> {
    let now = screen();
    if now == src.screen {
        Box::new(ClojureApp::new(src))
    } else {
        Box::new(ClojureApp::installed(Rc::new(AppSource {
            screen: now,
            ..src.clone()
        })))
    }
}

pub static SNAKE: AppSource = AppSource::baked(
    AppId::from_static("plisp/snake"),
    "Snake",
    &SNAKE_SRC_FILES,
    "plisp.snake.app/snake",
    SCREEN,
);

/// The shell's factory for Snake (cheap: the source is read at the first launch).
pub fn make_snake() -> Box<dyn App> {
    launch(&SNAKE)
}

/// Paddle (`apps/paddle`), the first app on the plisp.game helpers. `build.rs` expanded its
/// `defsprite` (CADR-0074).
pub static PADDLE_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/paddle.clj"));
static PADDLE_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(PADDLE_FILE)];

pub static PADDLE: AppSource = AppSource::baked(
    AppId::from_static("plisp/paddle"),
    "Paddle",
    &PADDLE_SRC_FILES,
    "plisp.paddle/paddle",
    SCREEN,
);

/// The shell's factory for Paddle.
pub fn make_paddle() -> Box<dyn App> {
    launch(&PADDLE)
}

/// Mini Snake (`apps/snake-mini`, `docs/design/game-macros.md` §7): the 60-line Snake on the
/// plisp.game helpers and macros. Its macros were expanded by the package build (`build.rs`,
/// CADR-0074), so this is the plain source the device evaluator reads.
pub static MINI_SNAKE_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/snake_mini.clj"));
static MINI_SNAKE_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(MINI_SNAKE_FILE)];

pub static MINI_SNAKE: AppSource = AppSource::baked(
    AppId::from_static("plisp/snake-mini"),
    "Mini Snake",
    &MINI_SNAKE_SRC_FILES,
    "plisp.snake-mini/snake",
    SCREEN,
);

/// The shell's factory for Mini Snake.
pub fn make_mini_snake() -> Box<dyn App> {
    launch(&MINI_SNAKE)
}

/// Flap (`apps/flap`), the flappy-style game; its bird sprite expanded by the build.
pub static FLAP_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/flap.clj"));
static FLAP_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(FLAP_FILE)];

pub static FLAP: AppSource = AppSource::baked(
    AppId::from_static("plisp/flap"),
    "Flap",
    &FLAP_SRC_FILES,
    "plisp.flap/flap-app",
    SCREEN,
);

/// The shell's factory for Flap.
pub fn make_flap() -> Box<dyn App> {
    launch(&FLAP)
}

/// Runner (`apps/runner-mini`, the design lane's; no macros): the home page's Runner cart.
pub static RUNNER_FILE: &str = include_str!("../../apps/runner-mini/src/plisp/runner_mini.clj");
static RUNNER_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(RUNNER_FILE)];

pub static RUNNER: AppSource = AppSource::baked(
    AppId::from_static("plisp/runner"),
    "Runner",
    &RUNNER_SRC_FILES,
    "plisp.runner-mini/runner-app",
    SCREEN,
);

/// The shell's factory for Runner.
pub fn make_runner() -> Box<dyn App> {
    launch(&RUNNER)
}

/// Flameball (`apps/flameball`, the design lane's; no macros).
pub static FLAMEBALL_FILE: &str = include_str!("../../apps/flameball/src/plisp/flameball.clj");
static FLAMEBALL_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(FLAMEBALL_FILE)];

pub static FLAMEBALL: AppSource = AppSource::baked(
    AppId::from_static("plisp/flameball"),
    "Flameball",
    &FLAMEBALL_SRC_FILES,
    "plisp.flameball/flameball",
    SCREEN,
);

/// The shell's factory for Flameball.
pub fn make_flameball() -> Box<dyn App> {
    launch(&FLAMEBALL)
}

/// Deep dive (`apps/deepdive`): the first-person cave, on plisp.game's raycaster (g/raycast).
pub static DEEPDIVE_FILE: &str = include_str!("../../apps/deepdive/src/plisp/deepdive.clj");
static DEEPDIVE_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(DEEPDIVE_FILE)];

pub static DEEPDIVE: AppSource = AppSource::baked(
    AppId::from_static("plisp/deepdive"),
    "Deep dive",
    &DEEPDIVE_SRC_FILES,
    "plisp.deepdive/deepdive",
    SCREEN,
);

/// The shell's factory for Deep dive.
pub fn make_deepdive() -> Box<dyn App> {
    launch(&DEEPDIVE)
}

/// Slipstream (`apps/slipstream`): the pseudo-3D block field. Four files (the pseudo-3D helpers,
/// the world, the frame, the game), with its own loop and no plisp.game: on plisp.game, in one
/// file, it did not fit the device heap (the embed e2e test `open plisp/slipstream flies`).
pub static SLIPSTREAM_FILES: [&str; 4] = [
    include_str!("../../apps/slipstream/src/plisp/slipstream/view3d.clj"),
    include_str!("../../apps/slipstream/src/plisp/slipstream/world.clj"),
    include_str!("../../apps/slipstream/src/plisp/slipstream/view.clj"),
    include_str!("../../apps/slipstream/src/plisp/slipstream.clj"),
];
static SLIPSTREAM_SRC_FILES: [Cow<'static, str>; 4] = [
    Cow::Borrowed(SLIPSTREAM_FILES[0]),
    Cow::Borrowed(SLIPSTREAM_FILES[1]),
    Cow::Borrowed(SLIPSTREAM_FILES[2]),
    Cow::Borrowed(SLIPSTREAM_FILES[3]),
];

pub static SLIPSTREAM: AppSource = AppSource::baked(
    AppId::from_static("plisp/slipstream"),
    "Slipstream",
    &SLIPSTREAM_SRC_FILES,
    "plisp.slipstream/slipstream",
    SCREEN,
);

/// The shell's factory for Slipstream.
pub fn make_slipstream() -> Box<dyn App> {
    launch(&SLIPSTREAM)
}

/// Rock Paper Scissors (`apps/rps-mini`), its `defsprite`s expanded by `build.rs`.
pub static RPS_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/rps_mini.clj"));
static RPS_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(RPS_FILE)];

pub static RPS: AppSource = AppSource::baked(
    AppId::from_static("plisp/rps"),
    "Rock Paper Scissors",
    &RPS_SRC_FILES,
    "plisp.rps-mini/rps",
    SCREEN,
);

/// The shell's factory for Rock Paper Scissors.
pub fn make_rps() -> Box<dyn App> {
    launch(&RPS)
}

/// Tally (`apps/tally`), a desk utility.
pub static TALLY_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/tally.clj"));
static TALLY_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(TALLY_FILE)];

pub static TALLY: AppSource = AppSource::baked(
    AppId::from_static("plisp/tally"),
    "Tally",
    &TALLY_SRC_FILES,
    "plisp.tally/tally",
    SCREEN,
);

/// The shell's factory for Tally.
pub fn make_tally() -> Box<dyn App> {
    launch(&TALLY)
}

/// Timer (`apps/timer`), a desk utility.
pub static TIMER_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/timer.clj"));
static TIMER_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(TIMER_FILE)];

pub static TIMER: AppSource = AppSource::baked(
    AppId::from_static("plisp/timer"),
    "Timer",
    &TIMER_SRC_FILES,
    "plisp.timer/timer",
    SCREEN,
);

/// The shell's factory for Timer.
pub fn make_timer() -> Box<dyn App> {
    launch(&TIMER)
}

/// Converter (`apps/converter`), a desk utility.
pub static CONVERTER_FILE: &str = include_str!("../../apps/converter/src/plisp/converter.clj");
static CONVERTER_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(CONVERTER_FILE)];

pub static CONVERTER: AppSource = AppSource::baked(
    AppId::from_static("plisp/converter"),
    "Converter",
    &CONVERTER_SRC_FILES,
    "plisp.converter/converter",
    SCREEN,
);

/// The shell's factory for Converter.
pub fn make_converter() -> Box<dyn App> {
    launch(&CONVERTER)
}

/// Bits (`apps/bits`), a desk utility.
pub static BITS_FILE: &str = include_str!("../../apps/bits/src/plisp/bits.clj");
static BITS_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(BITS_FILE)];

pub static BITS: AppSource = AppSource::baked(
    AppId::from_static("plisp/bits"),
    "Bits",
    &BITS_SRC_FILES,
    "plisp.bits/bits",
    SCREEN,
);

/// The shell's factory for Bits.
pub fn make_bits() -> Box<dyn App> {
    launch(&BITS)
}

/// Resistor (`apps/resistor`), a desk utility.
pub static RESISTOR_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/resistor.clj"));
static RESISTOR_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(RESISTOR_FILE)];

pub static RESISTOR: AppSource = AppSource::baked(
    AppId::from_static("plisp/resistor"),
    "Resistor",
    &RESISTOR_SRC_FILES,
    "plisp.resistor/resistor",
    SCREEN,
);

/// The shell's factory for Resistor.
pub fn make_resistor() -> Box<dyn App> {
    launch(&RESISTOR)
}

/// Plot (`apps/plot`), a graphing utility (WS-CL-22).
pub static PLOT_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/plot.clj"));
static PLOT_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(PLOT_FILE)];

pub static PLOT: AppSource = AppSource::baked(
    AppId::from_static("plisp/plot"),
    "Plot",
    &PLOT_SRC_FILES,
    "plisp.plot/plot",
    SCREEN,
);

/// The shell's factory for Plot.
pub fn make_plot() -> Box<dyn App> {
    launch(&PLOT)
}

/// Steps (`apps/steps`), a step sequencer (WS-CL-23).
pub static STEPS_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/steps.clj"));
static STEPS_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(STEPS_FILE)];

pub static STEPS: AppSource = AppSource::baked(
    AppId::from_static("plisp/steps"),
    "Steps",
    &STEPS_SRC_FILES,
    "plisp.steps/steps",
    SCREEN,
);

/// The shell's factory for Steps.
pub fn make_steps() -> Box<dyn App> {
    launch(&STEPS)
}

/// Beam (`apps/beam`), a beam calculator utility (WS-CL-26). It lays out for any screen (`:screen :stretch`).
pub static BEAM_FILE: &str = include_str!(concat!(env!("OUT_DIR"), "/beam.clj"));
static BEAM_SRC_FILES: [Cow<'static, str>; 1] = [Cow::Borrowed(BEAM_FILE)];

pub static BEAM: AppSource = AppSource::baked(
    AppId::from_static("plisp/beam"),
    "Beam",
    &BEAM_SRC_FILES,
    "plisp.beam/beam",
    SCREEN,
);

/// The shell's factory for Beam.
pub fn make_beam() -> Box<dyn App> {
    launch(&BEAM)
}

/// The apps in the simulator's menu from the start, in menu order, with their ids: the home page's
/// cartridges (CADR-0092 rule 4). The site installs any other app from its source when a person
/// taps it. A solo install (embed API minor 7) takes these out of the menu; `reset` puts them back.
/// Plot is in every simulator too (the maintainer, 2026-11-25: "install the graph app as a default app so
/// it's in every simulator"; WS-CL-22), and Steps (WS-CL-23).
pub const BUILTINS: [(&str, AppFactory); 6] = [
    ("plisp/snake", make_snake),
    ("plisp/slipstream", make_slipstream),
    ("plisp/flap", make_flap),
    ("plisp/plot", make_plot),
    ("plisp/steps", make_steps),
    ("plisp/beam", make_beam),
];

// ---- installed apps ----------------------------------------------------------------------------

/// At most this many installed apps; installing one more replaces the oldest.
pub const MAX_USER_APPS: usize = 4;
/// At most this many distinct installed ids per page (see [`intern`]).
pub const MAX_USER_IDS: usize = 64;

/// One installed app: its source and when it was installed (for "replace the oldest").
struct Slot {
    src: Rc<AppSource>,
    seq: u64,
}

thread_local! {
    static SLOTS: RefCell<[Option<Slot>; MAX_USER_APPS]> = const { RefCell::new([None, None, None, None]) };
    static SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static IDS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// The shell registers apps as plain `fn` factories (`AppFactory`, CONTRACTS §15) and `AppId`
/// holds a `&'static str`, until CADR-0066's `AppSpec` and inline `AppId` land. So an installed
/// app lives in one of a fixed set of slots, each with its own factory that reads the slot. The
/// slots are per thread: calc-sim has one device per page (the wasm) and per test thread.
fn make_slot<const N: usize>() -> Box<dyn App> {
    let src = SLOTS.with(|s| s.borrow()[N].as_ref().map(|s| s.src.clone()));
    Box::new(ClojureApp::installed(src.expect(
        "a slot's factory is registered only while the slot is full",
    )))
}

/// The factory of each slot.
pub const SLOT_FACTORIES: [AppFactory; MAX_USER_APPS] = [
    make_slot::<0>,
    make_slot::<1>,
    make_slot::<2>,
    make_slot::<3>,
];

/// An `AppId` for an installed id. `AppId` holds a `&'static str`, so each distinct id is leaked
/// once and reused after; [`MAX_USER_IDS`] bounds the leak. `None` past the bound.
pub fn intern(id: &str) -> Option<AppId> {
    IDS.with(|ids| {
        let mut ids = ids.borrow_mut();
        if let Some(s) = ids.iter().find(|s| **s == id) {
            return Some(AppId::from_static(s));
        }
        if ids.len() >= MAX_USER_IDS {
            return None;
        }
        let s: &'static str = Box::leak(id.to_string().into_boxed_str());
        ids.push(s);
        Some(AppId::from_static(s))
    })
}

/// Where an install of `id` goes: the slot that holds `id`, else a free slot, else the oldest.
/// Returns the slot and the id it holds now, which the caller unregisters **before**
/// [`fill_slot`] (the shell must not keep a factory whose slot changed under it).
pub fn choose_slot(id: AppId) -> (usize, Option<AppId>) {
    SLOTS.with(|slots| {
        let slots = slots.borrow();
        let n = slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.src.id == id))
            .or_else(|| slots.iter().position(Option::is_none))
            .unwrap_or_else(|| {
                (0..MAX_USER_APPS)
                    .min_by_key(|&i| slots[i].as_ref().map_or(0, |s| s.seq))
                    .unwrap_or(0)
            });
        (n, slots[n].as_ref().map(|s| s.src.id))
    })
}

/// Put `src` in slot `n` (after its old app was unregistered).
pub fn fill_slot(n: usize, src: AppSource) {
    let seq = SEQ.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    SLOTS.with(|slots| {
        slots.borrow_mut()[n] = Some(Slot {
            src: Rc::new(src),
            seq,
        })
    });
}

/// The ids in the slots (the caller unregisters them, then calls [`clear_slots`]).
pub fn slot_ids() -> Vec<AppId> {
    SLOTS.with(|slots| {
        slots
            .borrow()
            .iter()
            .filter_map(|s| s.as_ref().map(|s| s.src.id))
            .collect()
    })
}

/// Empty every slot but the one that holds `id` (a solo install; the caller unregistered the rest).
pub fn keep_only_slot(id: &str) {
    SLOTS.with(|slots| {
        slots.borrow_mut().iter_mut().for_each(|s| {
            if s.as_ref().is_some_and(|x| x.src.id.as_str() != id) {
                *s = None;
            }
        })
    });
}

/// Empty every slot.
pub fn clear_slots() {
    SLOTS.with(|slots| slots.borrow_mut().iter_mut().for_each(|s| *s = None));
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc_core::MemoryServices;
    use calc_core::view::{AppView, DrawCmd};

    /// Every baked app loads, starts and draws something other than APP ERROR, and a few
    /// seconds of frames and keys never break it. A new baked app joins this list.
    #[test]
    fn every_baked_app_starts_and_runs() {
        let apps: [(&str, fn() -> Box<dyn App>); 17] = [
            ("plisp/snake", make_snake),
            ("plisp/paddle", make_paddle),
            ("plisp/snake-mini", make_mini_snake),
            ("plisp/flap", make_flap),
            ("plisp/runner", make_runner),
            ("plisp/flameball", make_flameball),
            ("plisp/slipstream", make_slipstream),
            ("plisp/deepdive", make_deepdive),
            ("plisp/rps", make_rps),
            ("plisp/tally", make_tally),
            ("plisp/timer", make_timer),
            ("plisp/converter", make_converter),
            ("plisp/bits", make_bits),
            ("plisp/resistor", make_resistor),
            ("plisp/plot", make_plot),
            ("plisp/steps", make_steps),
            ("plisp/beam", make_beam),
        ];
        for (id, make) in apps {
            let mut svc = MemoryServices::default();
            let mut app = make();
            assert_eq!(app.id().as_str(), id);
            app.on_resume(&mut svc);
            let error = |app: &dyn App| match app.view() {
                AppView::Draw(cmds) => cmds
                    .iter()
                    .any(|c| matches!(c, DrawCmd::Text { text, .. } if text == "APP ERROR")),
                _ => true,
            };
            assert!(!error(app.as_ref()), "{id} failed to start");
            app.on_wheel(calc_core::wheel::Wheel::Click, calc_core::wheel::Side::Right, &mut svc);
            for i in 0..60 {
                if i % 7 == 0 {
                    app.on_key(calc_core::Input::Key(calc_core::Key::Digit(8)), &mut svc);
                    app.on_key(calc_core::Input::KeyUp(calc_core::Key::Digit(8)), &mut svc);
                }
                svc.tick(50);
                app.tick(&mut svc);
            }
            assert!(!error(app.as_ref()), "{id} failed while running");
            app.on_sleep(&mut svc);
            app.on_wake(&mut svc);
            assert!(!error(app.as_ref()), "{id} failed at off or on");
        }
    }

    /// CADR-0114 decision 7: in an app that declares its keys, a key that is not declared changes
    /// nothing while it plays, so a list cannot go stale unseen. C and SHIFT are the host's.
    #[test]
    fn a_key_that_is_not_declared_does_nothing() {
        use calc_core::{Input, Key, clojure_app::ClojureApp, keys::ALL_KEYS, wheel};
        for src in [
            &SNAKE, &PADDLE, &MINI_SNAKE, &FLAP, &RUNNER, &FLAMEBALL, &SLIPSTREAM, &DEEPDIVE, &RPS,
            &TALLY, &TIMER, &CONVERTER, &BITS, &RESISTOR, &PLOT, &STEPS, &BEAM,
        ] {
            let mut svc = MemoryServices::default();
            let mut app = ClojureApp::new(src);
            app.on_resume(&mut svc);
            let Some(keys) = app.declared_keys() else {
                continue;
            };
            app.on_wheel(wheel::Wheel::Click, wheel::Side::Right, &mut svc);
            svc.tick(50);
            app.tick(&mut svc);
            let others = || {
                let free = |k: &Key| keys.has_key(*k) || matches!(k, Key::C | Key::Shift);
                ALL_KEYS.into_iter().filter(move |k| !free(k))
            };
            // Any key ends a wait for the first one.
            if let Some(k) = others().next() {
                app.on_key(Input::Key(k), &mut svc);
                app.on_key(Input::KeyUp(k), &mut svc);
            }
            for k in others() {
                let was = app.model().cloned();
                app.on_key(Input::Key(k), &mut svc);
                app.on_key(Input::KeyUp(k), &mut svc);
                assert!(app.model().cloned() == was, "{}: {k:?} is not declared", src.id.as_str());
            }
        }
    }

    /// A scripted dive, the same for the budget and the clip: start, then hold 8 with turns
    /// left and right, and a sonar ping every 2.5 s. `at` is the tick number.
    fn dive_script(at: u32) -> &'static [(bool, calc_core::Key)] {
        use calc_core::Key::Digit;
        match at % 100 {
            0 => &[(true, Digit(8)), (true, Digit(5)), (false, Digit(5))],
            30 => &[(true, Digit(6))],
            42 => &[(false, Digit(6))],
            50 => &[(true, Digit(5)), (false, Digit(5))],
            70 => &[(true, Digit(4))],
            84 => &[(false, Digit(4))],
            _ => &[],
        }
    }

    /// The clip's script: ping down the long view from the start, glide ahead along it and
    /// ping again, look left and right with a ping each way, glide on.
    fn clip_script(at: u32) -> &'static [(bool, calc_core::Key)] {
        use calc_core::Key::Digit;
        const PING: &[(bool, calc_core::Key)] = &[(true, Digit(5)), (false, Digit(5))];
        match at {
            2 | 56 | 104 | 146 | 186 => PING,
            30 | 160 => &[(true, Digit(8))],
            48 | 168 => &[(false, Digit(8))],
            84 => &[(true, Digit(4))],
            94 => &[(false, Digit(4))],
            116 => &[(true, Digit(2))],
            124 => &[(false, Digit(2)), (true, Digit(4))],
            136 => &[(false, Digit(4))],
            _ => &[],
        }
    }

    /// Deep dive's frame cost in eval steps against the device budget (about 10,000 steps a
    /// 50 ms frame for `tick` and `draw` together, TB-04), as `slipstream_fits_a_device_frame`
    /// counts them: on an environment loaded as the host loads an app, one poll each 256 steps.
    /// The raycaster is Rust (plisp.ray/cast) and costs one step a column.
    #[test]
    fn deepdive_fits_a_device_frame() {
        use calc_core::{Env, Form, Gc, eval, read};
        use std::cell::Cell;
        let env = Env::with_prelude();
        let polls = Rc::new(Cell::new(0u32));
        let p = polls.clone();
        let cancel: calc_core::env::CancelHook = Gc::new(move || {
            p.set(p.get() + 1);
            false
        });
        env.set_hooks(cancel, Gc::new(|| {}));
        let run = |text: &str| {
            let v = read(text).unwrap_or_else(|e| panic!("read {text}: {e:?}"));
            polls.set(0);
            let out = eval(&v, &env).unwrap_or_else(|e| panic!("{text}: {e}"));
            (polls.get() * 256, out)
        };
        for text in [
            calc_core::clojure_app::PRELUDE,
            calc_core::clojure_app::GAME,
            calc_core::clojure_app::VIEW, // plisp.view (SCR1): the host loads it for an app that names it
            DEEPDIVE_FILE,
        ] {
            let text = text.replace("^:private", "");
            let Ok(Form::List(all)) = read(&format!(
                "(do {text}
)"
            )) else {
                panic!("read")
            };
            for f in all.into_iter().skip(1) {
                let Form::List(mut v) = f else { continue };
                let head = match v.first() {
                    Some(Form::Symbol(h)) => h.as_str().to_string(),
                    _ => String::new(),
                };
                if head == "defapp" {
                    continue;
                }
                if head == "def" && v.len() == 4 && matches!(v[2], Form::Str(_)) {
                    v = {
                        let mut w = core::mem::take(&mut v).into_vec();
                        w.remove(2);
                        w.into()
                    };
                }
                eval(&Form::List(v), &env).expect("loads");
                if head == "ns" {
                    for shim in ["map-indexed", "mapv", "butlast"] {
                        if let Ok(f) = read(&format!("(def {shim} plisp.host/{shim})")) {
                            let _ = eval(&f, &env);
                        }
                    }
                }
            }
        }
        run("(def screen {:w 128 :h 64})");
        let (start, _) = run(
            "(def m (assoc (plisp.deepdive/new-run {:screen screen :seed 7 :best 0}) :state :playing))",
        );
        let names = |k: calc_core::Key| match k {
            calc_core::Key::Digit(8) => ":fwd",
            calc_core::Key::Digit(4) => ":tl",
            calc_core::Key::Digit(6) => ":tr",
            _ => ":ping",
        };
        let (mut worst_tick, mut worst_draw, mut worst_cmds) = (0, 0, 0);
        let (mut worst_dive, mut dives) = (0, 0);
        for i in 0..1200u32 {
            for &(down, k) in dive_script(i) {
                if down {
                    run(&format!("(def m (plisp.deepdive/keys-in m {}))", names(k)));
                } else if k != calc_core::Key::Digit(5) {
                    run(&format!("(def m (assoc m {} false))", names(k)));
                }
            }
            // The air never runs out here; every 100 ticks the sub is put on the hatch (the last
            // thing), so the run dives 12 caves deep and each new cave is measured.
            run("(def m (assoc m :air 900))");
            if i % 100 == 99 {
                run("(def m (let [h (last (:things m))] (assoc m :x (first h) :y (second h))))");
            }
            let before = calc_core::print(&run("(:level m)").1);
            let (t, _) = run("(def m (plisp.deepdive/tick m))");
            let (d, cmds) = run("(count (plisp.deepdive/draw m screen))");
            // The tick that takes the hatch makes the next cave: one long step, measured apart.
            if calc_core::print(&run("(:level m)").1) != before {
                worst_dive = worst_dive.max(t);
                dives += 1;
                continue;
            }
            let cmds = match cmds {
                calc_core::Value::Int(n) => n,
                _ => 0,
            };
            worst_tick = worst_tick.max(t);
            worst_draw = worst_draw.max(d);
            worst_cmds = worst_cmds.max(cmds);
        }
        let level = calc_core::print(&run("(:level m)").1);
        eprintln!(
            "deepdive: start {start} steps, worst tick {worst_tick}, worst draw {worst_draw},              worst draw list {worst_cmds} commands, {dives} dives (worst {worst_dive} steps),              dive {level} at the end"
        );
        assert!(dives >= 10, "the run dives deep: {dives} dives");
        // A new cave is one pause under a second on the device (about 200,000 steps a second).
        assert!(
            start.max(worst_dive) <= 150_000,
            "a new cave: {}",
            start.max(worst_dive)
        );
        assert!(worst_cmds < calc_core::clojure_app::MAX_DRAW_CMDS as i64);
        assert!(
            worst_tick + worst_draw <= 10_000,
            "a frame must fit 10,000 steps: tick {worst_tick} + draw {worst_draw}"
        );
    }

    /// Writes the scripted dive as 1-bit frames (PBM, 20 a second) to `DEEPDIVE_CLIP_DIR`, for
    /// a preview clip: `DEEPDIVE_CLIP_DIR=<dir> cargo test -p calc-sim deepdive_clip -- --ignored`.
    #[test]
    #[ignore]
    fn deepdive_clip() {
        use calc_core::view::{ShellView, StatusView};
        let dir = std::env::var("DEEPDIVE_CLIP_DIR").expect("set DEEPDIVE_CLIP_DIR");
        std::fs::create_dir_all(&dir).unwrap();
        let frames: u32 = std::env::var("DEEPDIVE_CLIP_FRAMES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(240);
        let mut svc = MemoryServices::default();
        let mut app = make_deepdive();
        app.on_resume(&mut svc);
        app.on_wheel(calc_core::wheel::Wheel::Click, calc_core::wheel::Side::Right, &mut svc);
        for i in 0..frames {
            for &(down, k) in clip_script(i) {
                let input = if down {
                    calc_core::Input::Key(k)
                } else {
                    calc_core::Input::KeyUp(k)
                };
                app.on_key(input, &mut svc);
            }
            svc.tick(50);
            app.tick(&mut svc);
            let mut fb = crate::fb::FrameBuffer::new(128, 64);
            let view = ShellView::App {
                view: app.view(),
                hold_charge: None,
                press_sink: 0,
            };
            let caps = crate::panel::PanelProfile::default().caps();
            let _ =
                calc_device::render_shell_status_caps(&view, &StatusView::default(), caps, &mut fb);
            let mut out = String::from(
                "P1
128 64
",
            );
            for y in 0..64 {
                for x in 0..128 {
                    out.push(if fb.lit(x, y) { '1' } else { '0' });
                    out.push(' ');
                }
                out.push('\n');
            }
            std::fs::write(format!("{dir}/f{i:04}.pbm"), out).unwrap();
        }
    }

    /// The sub is never born in rock: on many seeds, 40 ticks with 8 held move it (a review of
    /// DDT1 found a third of caves where the start cell stayed solid and the sub could only turn).
    #[test]
    fn deepdive_sub_can_move_from_the_start() {
        for seed in 0..40 {
            let mut svc = MemoryServices::default();
            let src = format!(
                "{DEEPDIVE_FILE}
(def probe (let [m0 (assoc (new-run {{:screen {{:w 128 :h 64}} :seed {seed} :best 0}}) :state :playing)
  m (loop [i 0 m (keys-in m0 :fwd)] (if (= i 40) m (recur (inc i) (tick m))))]
  [(:x m0) (:y m0) (:x m) (:y m)]))"
            );
            let _ = &mut svc;
            let env = calc_core::Env::with_prelude();
            for text in [
                calc_core::clojure_app::PRELUDE,
                calc_core::clojure_app::GAME,
                calc_core::clojure_app::VIEW,
                &src,
            ] {
                let text = text.replace("^:private", "");
                let Ok(calc_core::Form::List(all)) = calc_core::read(&format!(
                    "(do {text}
)"
                )) else {
                    panic!("read")
                };
                for f in all.into_iter().skip(1) {
                    let calc_core::Form::List(mut v) = f else {
                        continue;
                    };
                    let head = match v.first() {
                        Some(calc_core::Form::Symbol(h)) => h.as_str().to_string(),
                        _ => String::new(),
                    };
                    if head == "defapp" {
                        continue;
                    }
                    if head == "def" && v.len() == 4 && matches!(v[2], calc_core::Form::Str(_)) {
                        v = {
                            let mut w = core::mem::take(&mut v).into_vec();
                            w.remove(2);
                            w.into()
                        };
                    }
                    calc_core::eval(&calc_core::Form::List(v), &env).expect("loads");
                }
            }
            let out = calc_core::print(
                &calc_core::eval(&calc_core::read("plisp.deepdive/probe").unwrap(), &env).unwrap(),
            );
            let n: Vec<i64> = out
                .trim_matches(|c| c == '[' || c == ']')
                .split_whitespace()
                .map(|x| x.parse().unwrap())
                .collect();
            assert!(
                (n[2] - n[0]).abs() + (n[3] - n[1]).abs() > 64,
                "seed {seed}: the sub did not move ({out})"
            );
        }
    }

    /// the maintainer, 2026-11-22: Slipstream "seems to drop inputs when you are adjusting with rapid
    /// taps". Letting go of one key cleared its whole side, so rolling taps on one side (4 down,
    /// 5 down, 4 up) lost the steering while 5 was still held. The run keeps the set of held keys.
    #[test]
    fn slipstream_keeps_steering_while_any_key_on_that_side_is_held() {
        use calc_core::{Input, Key};
        let mut svc = MemoryServices::default();
        let mut app = calc_core::clojure_app::ClojureApp::new(&SLIPSTREAM);
        app.on_resume(&mut svc);
        app.on_wheel(calc_core::wheel::Wheel::Click, calc_core::wheel::Side::Right, &mut svc); // fly
        let sides = |app: &mut calc_core::clojure_app::ClojureApp, svc: &mut MemoryServices| {
            app.live_eval(
                "(ns plisp.slipstream) (defn draw [m s] [[:text 0 0 (str (:l m) \" \" (:r m))]])",
                svc,
            )
            .expect("the probe evaluates");
            match app.view() {
                AppView::Draw(cmds) => cmds
                    .iter()
                    .find_map(|c| match c {
                        DrawCmd::Text { text, .. } => Some(text.clone()),
                        _ => None,
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            }
        };
        // Left side: 4 and 5. Right side: × (the multiply key).
        app.on_key(Input::Key(Key::Digit(4)), &mut svc);
        app.on_key(Input::Key(Key::Digit(5)), &mut svc);
        app.on_key(Input::KeyUp(Key::Digit(4)), &mut svc);
        assert_eq!(sides(&mut app, &mut svc), "true false", "5 is still held");
        app.on_key(Input::Key(Key::Mul), &mut svc);
        app.on_key(Input::KeyUp(Key::Digit(5)), &mut svc);
        assert_eq!(sides(&mut app, &mut svc), "false true", "only × is held");
        // A middle-column key let go clears nothing (it used to let go of both sides).
        app.on_key(Input::Key(Key::Digit(6)), &mut svc);
        app.on_key(Input::KeyUp(Key::Digit(6)), &mut svc);
        assert_eq!(
            sides(&mut app, &mut svc),
            "false true",
            "the middle key changes nothing"
        );
        app.on_key(Input::KeyUp(Key::Mul), &mut svc);
        assert_eq!(sides(&mut app, &mut svc), "false false");
    }

    /// the maintainer, 2026-11-22, again: "Slipstreams responsiveness breaks with rapid adjustment
    /// taps left or right". A tap whose press and release fell between two frames steered for no
    /// frame; holding right and tapping left steered straight (both sides cancelled). Now a tap
    /// steers the next tick, and with both sides down the side pressed last wins.
    #[test]
    fn slipstream_steers_on_a_quick_tap_and_the_newest_side_wins() {
        use calc_core::{Input, Key};
        let mut svc = MemoryServices::default();
        let mut app = calc_core::clojure_app::ClojureApp::new(&SLIPSTREAM);
        app.on_resume(&mut svc);
        app.on_wheel(calc_core::wheel::Wheel::Click, calc_core::wheel::Side::Right, &mut svc); // fly
        let dir = |app: &mut calc_core::clojure_app::ClojureApp, svc: &mut MemoryServices| {
            app.live_eval(
                "(ns plisp.slipstream) (defn draw [m s] [[:text 0 0 (str (steer-dir m))]])",
                svc,
            )
            .expect("the probe evaluates");
            match app.view() {
                AppView::Draw(cmds) => cmds
                    .iter()
                    .find_map(|c| match c {
                        DrawCmd::Text { text, .. } => Some(text.clone()),
                        _ => None,
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            }
        };
        // A tap on the left (4) with no frame between its press and release still steers left.
        app.on_key(Input::Key(Key::Digit(4)), &mut svc);
        app.on_key(Input::KeyUp(Key::Digit(4)), &mut svc);
        assert_eq!(dir(&mut app, &mut svc), "-1", "a quick tap steers");
        // Hold × (right), tap 4 (left): left while 4 is down, right again once it is let go.
        app.on_key(Input::Key(Key::Mul), &mut svc);
        assert_eq!(dir(&mut app, &mut svc), "1");
        app.on_key(Input::Key(Key::Digit(4)), &mut svc);
        assert_eq!(dir(&mut app, &mut svc), "-1", "the side pressed last wins");
        app.on_key(Input::KeyUp(Key::Digit(4)), &mut svc);
        assert_eq!(dir(&mut app, &mut svc), "1", "× is still held");
    }

    /// Slipstream's frame cost in eval steps, against the device budget: the RP2350 runs about
    /// 200,000 eval steps a second (TB-04: about 700 instructions a step at 150 MHz), so a 50 ms
    /// frame has about 10,000 steps for `tick` and `draw` together. Ninety seconds of flight with
    /// the steering swept left and right, through six hourglasses to stage 7, where the field is
    /// densest. The steps are counted the way the host's budget counts them (one poll each 256
    /// steps), on an environment loaded as the host loads an app.
    #[test]
    fn slipstream_fits_a_device_frame() {
        use calc_core::{Env, Form, Gc, eval, read};
        use std::cell::Cell;
        let env = Env::with_prelude();
        let polls = Rc::new(Cell::new(0u32));
        let p = polls.clone();
        let cancel: calc_core::env::CancelHook = Gc::new(move || {
            p.set(p.get() + 1);
            false
        });
        env.set_hooks(cancel, Gc::new(|| {}));
        let run = |text: &str| {
            let v = read(text).unwrap_or_else(|e| panic!("read {text}: {e:?}"));
            polls.set(0);
            let out = eval(&v, &env).unwrap_or_else(|e| panic!("{text}: {e}"));
            (polls.get() * 256, out)
        };
        // As `clojure_app::load` does: each top-level form, a def's docstring dropped, the
        // `defapp` skipped (the handlers are called by name below), the shims referred.
        // (Slipstream does not name plisp.game, so the host does not load it.)
        for text in [
            calc_core::clojure_app::PRELUDE,
            calc_core::clojure_app::VIEW, // plisp.view (SCR1)
            SLIPSTREAM_FILES[0],
            SLIPSTREAM_FILES[1],
            SLIPSTREAM_FILES[2],
            SLIPSTREAM_FILES[3],
        ] {
            let text = text.replace("^:private", "");
            let Ok(Form::List(all)) = read(&format!("(do {text}\n)")) else {
                panic!("read")
            };
            for f in all.into_iter().skip(1) {
                let Form::List(mut v) = f else { continue };
                let head = match v.first() {
                    Some(Form::Symbol(h)) => h.as_str().to_string(),
                    _ => String::new(),
                };
                if head == "defapp" {
                    continue;
                }
                if head == "def" && v.len() == 4 && matches!(v[2], Form::Str(_)) {
                    v = {
                        let mut w = core::mem::take(&mut v).into_vec();
                        w.remove(2);
                        w.into()
                    };
                }
                eval(&Form::List(v), &env).expect("loads");
                if head == "ns" {
                    for shim in ["map-indexed", "mapv", "butlast"] {
                        // (not in plisp.host itself, which is read before they exist)
                        if let Ok(f) = read(&format!("(def {shim} plisp.host/{shim})")) {
                            let _ = eval(&f, &env);
                        }
                    }
                }
            }
        }
        run("(def screen {:w 128 :h 64})");
        run("(def m (plisp.slipstream/new-run screen 7 :playing))");
        let (mut worst_tick, mut worst_draw, mut worst_cmds) = (0, 0, 0);
        let mut stage = String::new();
        for i in 0..1800 {
            // Sweep the steering: hold right, let go, hold left, let go.
            let input = match i % 80 {
                0 => Some(":right"),
                20 => Some(":right-up"),
                40 => Some(":left"),
                60 => Some(":left-up"),
                _ => None,
            };
            if let Some(input) = input {
                run(&format!("(def m (plisp.slipstream/steer m {input}))"));
            }
            // Crashes are ignored here (tick flies on), so the run reaches the hourglass.
            let (t, _) = run("(def m (plisp.slipstream/tick m))");
            let (d, cmds) = run("(count (plisp.slipstream.view/draw m screen))");
            let cmds = match cmds {
                calc_core::Value::Int(n) => n,
                _ => 0,
            };
            worst_tick = worst_tick.max(t);
            worst_draw = worst_draw.max(d);
            worst_cmds = worst_cmds.max(cmds);
            stage = calc_core::print(&run("(:level m)").1);
        }
        eprintln!(
            "slipstream: worst tick {worst_tick} steps, worst draw {worst_draw} steps, \
             worst draw list {worst_cmds} commands, stage {stage} at the end"
        );
        let stage: i64 = stage.parse().unwrap_or(0);
        assert!(
            stage >= 6,
            "90 s pass at least five hourglasses (stage {stage})"
        );
        assert!(worst_cmds < calc_core::clojure_app::MAX_DRAW_CMDS as i64);
        assert!(
            worst_tick + worst_draw <= 10_000,
            "a frame must fit 10,000 steps: tick {worst_tick} + draw {worst_draw}"
        );
    }
}
