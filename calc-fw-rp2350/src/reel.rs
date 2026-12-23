//! The demo reel (feature `demo-reel`): the boot picture, then apps in random order, each playing
//! its own demo (CADR-0105, `Shell::set_demo`) for [`PLAY_MS`]. The Calculator has no player, so
//! the reel types [`SUMS`] into it. Every app plays once before any app plays again.
//!
//! [`Reel::tick`] takes the place of `Shell::tick` in the main loop, once a [`FRAME_MS`].
extern crate alloc;

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::vec::Vec;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::motion::{BOOT_NAME_FRAMES, BOOT_PARENS_FRAMES};
use calc_core::services::Services;
use calc_core::shell::{AppFactory, Shell};
use calc_core::wheel::{FRAME_MS, Side};
use calc_core::{Input, Key};

/// The screen the apps are given: the FRANKENPLISP's logical screen.
pub const SCREEN: (i32, i32) = (200, 120);
/// How long the p'lisp picture stays.
pub const TITLE_MS: u64 = 5_000;
/// How long each app plays, from the moment its demo runs.
pub const PLAY_MS: u64 = 10_000;
/// An app whose demo has not started by then is passed over.
pub const START_MS: u64 = 5_000;
/// The time between two keys typed into the Calculator.
const TYPE_MS: u64 = 250;
/// What the reel types into the Calculator; a line end is the `=` key.
const SUMS: &str = "(* 6 7)\n(/ 1 3)\n(sqrt 16)\n(+ 1 2 3 4)\n";
/// The boot frames before the Calculator dithers in: the title holds the last of them.
const TITLE_FRAMES: u8 = BOOT_PARENS_FRAMES + BOOT_NAME_FRAMES - 1;

macro_rules! apps {
    ($($name:ident: $id:literal, $title:literal, $entry:literal, [$($file:literal),+];)+) => {
        $(mod $name {
            use super::*;
            static FILES: &[Cow<'static, str>] =
                &[$(Cow::Borrowed(include_str!(concat!(env!("OUT_DIR"), "/", $file)))),+];
            static SRC: AppSource =
                AppSource::baked(AppId::from_static($id), $title, FILES, $entry, SCREEN);
            pub fn make() -> Box<dyn App> {
                Box::new(ClojureApp::new(&SRC))
            }
        })+
        /// The reel's apps, the Calculator aside.
        pub const APPS: &[(&str, AppFactory)] = &[$(($id, $name::make as AppFactory)),+];
    };
}

apps! {
    snake: "plisp/snake", "Snake", "plisp.snake.app/snake", ["snake_src_plisp_snake_art.clj",
        "snake_src_plisp_snake_input.clj", "snake_src_plisp_snake_rules.clj",
        "snake_src_plisp_snake_view.clj", "snake_src_plisp_snake_app.clj"];
    slipstream: "plisp/slipstream", "Slipstream", "plisp.slipstream/slipstream",
        ["slipstream_src_plisp_slipstream_view3d.clj", "slipstream_src_plisp_slipstream_world.clj",
        "slipstream_src_plisp_slipstream_view.clj", "slipstream_src_plisp_slipstream.clj"];
    paddle: "plisp/paddle", "Paddle", "plisp.paddle/paddle", ["paddle_src_plisp_paddle.clj"];
    snake_mini: "plisp/snake-mini", "Mini Snake", "plisp.snake-mini/snake",
        ["snake-mini_src_plisp_snake_mini.clj"];
    flap: "plisp/flap", "Flap", "plisp.flap/flap-app", ["flap_src_plisp_flap.clj"];
    runner: "plisp/runner", "Runner", "plisp.runner-mini/runner-app",
        ["runner-mini_src_plisp_runner_mini.clj"];
    flameball: "plisp/flameball", "Flameball", "plisp.flameball/flameball",
        ["flameball_src_plisp_flameball.clj"];
    deepdive: "plisp/deepdive", "Deep dive", "plisp.deepdive/deepdive",
        ["deepdive_src_plisp_deepdive.clj"];
    rps: "plisp/rps", "Rock Paper Scissors", "plisp.rps-mini/rps",
        ["rps-mini_src_plisp_rps_mini.clj"];
    tally: "plisp/tally", "Tally", "plisp.tally/tally", ["tally_src_plisp_tally.clj"];
    timer: "plisp/timer", "Timer", "plisp.timer/timer", ["timer_src_plisp_timer.clj"];
    converter: "plisp/converter", "Converter", "plisp.converter/converter",
        ["converter_src_plisp_converter.clj"];
    bits: "plisp/bits", "Bits", "plisp.bits/bits", ["bits_src_plisp_bits.clj"];
    resistor: "plisp/resistor", "Resistor", "plisp.resistor/resistor",
        ["resistor_src_plisp_resistor.clj"];
    plot: "plisp/plot", "Plot", "plisp.plot/plot", ["plot_src_plisp_plot.clj"];
    steps: "plisp/steps", "Steps", "plisp.steps/steps", ["steps_src_plisp_steps.clj"];
    beam: "plisp/beam", "Beam", "plisp.beam/beam", ["beam_src_plisp_beam.clj"];
}

/// What the reel did in a tick, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// This app is loaded in the next tick, which can take seconds.
    Next(AppId),
    /// This app came to the front.
    Show(AppId),
    /// Its demo runs.
    Play(AppId),
    /// It could not be shown, or its demo did not start or failed.
    Skip(AppId),
}

enum Phase {
    Title { frames: u8, until: Option<u64> },
    Loading { id: AppId },
    Starting { id: AppId, by: u64 },
    Playing { id: AppId, until: u64, typed: usize, next_key: u64 },
}

pub struct Reel {
    phase: Phase,
    /// The apps left in this round.
    bag: Vec<AppId>,
    last: Option<AppId>,
    queued: VecDeque<AppId>,
    seed: u32,
    /// A person uses the Calculator: the reel does not type into it any more.
    hands: bool,
}

/// SHIFT C: empties the line and leaves the history.
fn clear_line(shell: &mut Shell, svc: &mut dyn Services) {
    for input in [Input::Key(Key::Shift), Input::KeyUp(Key::Shift), Input::KeyDown(Key::C), Input::KeyUp(Key::C)] {
        shell.input(input, svc);
    }
}

impl Reel {
    /// Registers the apps in `shell`. Call it before `Shell::boot`.
    pub fn new(shell: &mut Shell, seed: u32) -> Self {
        for (id, make) in APPS {
            let ok = shell.register(*make).is_ok();
            debug_assert!(ok, "{id} is not registered");
        }
        Reel {
            phase: Phase::Title { frames: 0, until: None },
            bag: Vec::new(),
            last: None,
            queued: VecDeque::new(),
            seed: seed | 1,
            hands: false,
        }
    }

    /// These apps next, in this order, before the random ones.
    pub fn queue(&mut self, ids: &[&'static str]) {
        self.queued.extend(ids.iter().map(|id| AppId::from_static(id)));
    }

    /// A person has taken the keys: from now on what is in the Calculator is theirs.
    pub fn leave_calculator(&mut self) {
        self.hands = true;
        self.bag.retain(|id| *id != AppId::CALCULATOR);
    }

    /// The next app now, whatever plays.
    pub fn skip(&mut self) -> Event {
        self.next()
    }

    fn rand(&mut self, n: usize) -> usize {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed as usize % n
    }

    fn next(&mut self) -> Event {
        if self.bag.is_empty() {
            self.bag.extend(APPS.iter().map(|a| AppId::from_static(a.0)));
            if !self.hands {
                self.bag.push(AppId::CALCULATOR);
            }
        }
        let mut i = self.rand(self.bag.len());
        if Some(self.bag[i]) == self.last {
            i = (i + 1) % self.bag.len(); // the first of a round is not the last of the one before
        }
        let id = self.queued.pop_front().unwrap_or_else(|| self.bag.swap_remove(i));
        self.last = Some(id);
        self.phase = Phase::Loading { id };
        Event::Next(id)
    }

    fn load(&mut self, id: AppId, shell: &mut Shell, svc: &mut dyn Services) -> Event {
        let shown = shell.show_app(id, Side::Right, svc);
        self.phase = Phase::Starting { id, by: svc.now_ms() + START_MS };
        if shown { Event::Show(id) } else { Event::Skip(id) }
    }

    /// One frame: the shell's own tick, and the reel's step.
    pub fn tick(&mut self, shell: &mut Shell, svc: &mut dyn Services) -> Option<Event> {
        let now = svc.now_ms();
        if let Phase::Title { frames, until } = &mut self.phase {
            let end = *until.get_or_insert(now + TITLE_MS);
            if *frames < TITLE_FRAMES {
                *frames += 1;
                shell.tick(svc);
            }
            return (now >= end).then(|| self.next());
        }
        if let Phase::Loading { id } = self.phase {
            return Some(self.load(id, shell, svc));
        }
        shell.tick(svc);
        let now = svc.now_ms();
        match &mut self.phase {
            Phase::Title { .. } | Phase::Loading { .. } => None,
            Phase::Starting { id, by } => {
                let id = *id;
                let calc = id == AppId::CALCULATOR && shell.current_id() == id;
                if calc || shell.set_demo(true, svc) {
                    if calc {
                        clear_line(shell, svc); // what an earlier start left there
                    }
                    self.phase =
                        Phase::Playing { id, until: now + PLAY_MS, typed: 0, next_key: now + TYPE_MS };
                    return Some(Event::Play(id));
                }
                if now >= *by {
                    self.next();
                    return Some(Event::Skip(id));
                }
                None
            }
            Phase::Playing { id, until, typed, next_key } => {
                let id = *id;
                if now >= *until {
                    // Else the next sum would go behind this one: the line is saved, that it is done is not.
                    if id == AppId::CALCULATOR {
                        clear_line(shell, svc);
                    }
                    return Some(self.next());
                }
                if id != AppId::CALCULATOR {
                    if !shell.demo_on() {
                        self.next();
                        return Some(Event::Skip(id));
                    }
                } else if now >= *next_key
                    && let Some(&c) = SUMS.as_bytes().get(*typed)
                {
                    *typed += 1;
                    *next_key = now + TYPE_MS;
                    let input =
                        if c == b'\n' { Input::Key(Key::Eq) } else { Input::Text(c as char) };
                    shell.input(input, svc);
                }
                None
            }
        }
    }
}

const _: () = assert!(PLAY_MS > START_MS && FRAME_MS < TYPE_MS);

#[cfg(test)]
mod tests {
    use super::*;
    use calc_core::eval_service::Evaluator;
    use calc_core::services::MemoryServices;
    use calc_device::{DisplayCaps, render_shell_status_caps};
    use std::collections::BTreeSet;
    use std::string::{String, ToString};

    use crate::ls027::FrameBuf200x120;

    fn device(seed: u32) -> (Shell, MemoryServices, Reel) {
        let mut svc = MemoryServices::default();
        calc_device::calc_app::bring_over(&mut svc);
        let make = calc_device::calc_app::make;
        let mut shell = Shell::with_calculator(make());
        shell.set_evaluator(
            Evaluator::new(calc_core::Gc::new(|| false), calc_core::Gc::new(|| ())),
            &mut svc,
        );
        shell.set_calculator_factory(make);
        shell.start_calculator(&mut svc);
        let reel = Reel::new(&mut shell, seed);
        shell.boot(&mut svc);
        (shell, svc, reel)
    }

    fn drawn(shell: &Shell) -> FrameBuf200x120 {
        let mut f = FrameBuf200x120::default();
        let caps = DisplayCaps::with_pitch_um(294);
        render_shell_status_caps(&shell.view(), &shell.status(), caps, &mut f).unwrap();
        f
    }

    /// A PBM of the picture, into `REEL_SHOTS` when that names a directory.
    fn shot(name: &str, f: &FrameBuf200x120) {
        let Ok(dir) = std::env::var("REEL_SHOTS") else { return };
        let mut s = String::from("P1\n200 120\n");
        for y in 0..120 {
            for x in 0..200 {
                s.push(if f.page(y / 8)[x] & (1 << (y % 8)) != 0 { '1' } else { '0' });
            }
            s.push('\n');
        }
        std::fs::write(std::format!("{dir}/{}.pbm", name.replace('/', "-")), s).unwrap();
        // The same picture as the panel's own 400 x 240 dots.
        let mut glass = crate::ls027::FrameBuf400x240::default();
        glass.show_doubled(f);
        let mut s = String::from("P1\n400 240\n");
        for y in 0..240 {
            for x in 0..400 {
                s.push(if glass.get(x, y) { '1' } else { '0' });
            }
            s.push('\n');
        }
        std::fs::write(std::format!("{dir}/{}.glass.pbm", name.replace('/', "-")), s).unwrap();
    }

    /// One whole round: the title holds, then every app plays for 10 s, moves its picture, and
    /// none is passed over.
    #[test]
    fn a_round_plays_every_app() {
        let (mut shell, mut svc, mut reel) = device(7);
        let mut played = BTreeSet::new();
        let mut front: Option<(AppId, u64, BTreeSet<u64>, Vec<FrameBuf200x120>)> = None;
        let mut first_show = None;
        for _ in 0..((APPS.len() as u64 + 2) * (PLAY_MS + START_MS) / FRAME_MS) {
            svc.tick(FRAME_MS);
            let ev = reel.tick(&mut shell, &mut svc);
            let now = svc.now_ms();
            match ev {
                Some(Event::Skip(id)) => panic!("{} was passed over", id.0),
                Some(Event::Next(_)) => {
                    first_show.get_or_insert(now);
                    if let Some((was, from, _, seen)) = front.take() {
                        assert!((PLAY_MS..PLAY_MS + 200).contains(&(now - from)), "{}", was.0);
                        assert!(seen.len() >= 5, "{}: {} pictures", was.0, seen.len());
                        shot(was.0, &seen[seen.len() - 1]);
                        assert!(played.insert(was.0.to_string()), "{} twice", was.0);
                        if played.len() == APPS.len() + 1 {
                            break;
                        }
                    }
                }
                Some(Event::Show(id)) => assert_eq!(shell.current_id(), id),
                Some(Event::Play(id)) => front = Some((id, now, BTreeSet::new(), Vec::new())),
                None => {}
            }
            let f = drawn(&shell);
            if first_show.is_none() && now >= 3_000 {
                shot("title", &f);
            }
            if let Some((.., seen)) = front.as_mut()
                && seen.last() != Some(&f)
            {
                seen.push(f);
            }
        }
        assert_eq!(played.len(), APPS.len() + 1, "{played:?}");
        assert!((TITLE_MS..TITLE_MS + 200).contains(&first_show.unwrap()));
    }

    #[test]
    fn the_calculator_starts_with_an_empty_line_and_is_left_to_a_person() {
        let (mut shell, mut svc, mut reel) = device(7);
        let mut sums = 0;
        reel.queue(&["system/calculator", "plisp/tally", "system/calculator", "plisp/tally"]);
        for _ in 0..70_000 / FRAME_MS {
            svc.tick(FRAME_MS);
            if let Some(Event::Play(id)) = reel.tick(&mut shell, &mut svc)
                && id == AppId::CALCULATOR
            {
                let v = shell.calculator_view().unwrap();
                assert_eq!(v.buffer, "");
                assert_eq!(v.history.len(), sums);
                sums += 4;
            }
            if sums == 8 {
                break;
            }
        }
        assert_eq!(sums, 8);
        reel.leave_calculator();
        for _ in 0..3 * APPS.len() {
            assert_ne!(reel.skip(), Event::Next(AppId::CALCULATOR));
        }
    }

    #[test]
    fn the_order_is_random_and_never_repeats_back_to_back() {
        let order = |seed| {
            let (.., mut reel) = device(seed);
            (0..2 * (APPS.len() + 1))
                .map(|_| match reel.skip() {
                    Event::Next(id) => id.0,
                    e => panic!("{e:?}"),
                })
                .collect::<Vec<_>>()
        };
        let (a, b) = (order(1), order(99));
        assert_ne!(a, b);
        assert!(a.windows(2).chain(b.windows(2)).all(|w| w[0] != w[1]));
    }
}
