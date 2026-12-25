//! Who has the screen of the demo image (feature `demo-reel`): the demo, the key test, or the person at the keys.
//!
//! The demo plays until a key closes. While the deck has not passed the key test, that shows the test; ENTER held
//! there opens the app menu. Once it has passed (`tested`, which `main` keeps in flash), a key takes over what is on the
//! screen, as on any calculator. The demo comes back when the keys have been still for a while.
use crate::deck::{Closed, Touch};
use crate::keytest::KeyTest;
use crate::mute::StartHold;
use crate::tca8418::KeyEvent;
use calc_core::editor::AUTO_OFF_MS;
use calc_core::wheel::Gesture;

/// The key test stays this long after the last key.
pub const TEST_MS: u64 = 30_000;
/// The person's app stays this long after the last key: a little less than the calculator's own auto-off, so that the
/// demo comes back instead of a dark screen.
pub const HAND_MS: u64 = AUTO_OFF_MS - 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Demo,
    Test,
    Hand,
}

/// What a key or the wheel did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Key(KeyEvent),
    Wheel(Gesture),
}

#[derive(Clone, Debug)]
pub struct Front {
    pub mode: Mode,
    pub test: KeyTest,
    /// The deck has passed the key test, now or before.
    pub tested: bool,
    /// 0 held while the board starts.
    pub start: StartHold,
    until: u64,
}

impl Front {
    pub fn new(tested: bool) -> Self {
        Front { mode: Mode::Demo, test: KeyTest::default(), tested, start: StartHold::default(), until: 0 }
    }

    /// The contacts closed now and since the last call. Returns the new ones, for the log.
    pub fn contacts(&mut self, now_ms: u64, now: Closed, closed: Closed) -> Closed {
        let (now, closed) = self.start.contacts(now_ms, now, closed);
        let new = self.test.update(now_ms, now, closed);
        if new != 0 {
            self.show_test(now_ms);
        }
        new
    }

    /// A test of the wires. True when a touch is new, for the log.
    pub fn wires(&mut self, now_ms: u64, found: impl Iterator<Item = Touch>) -> bool {
        let new = self.test.wires(found);
        if new {
            self.tested = false;
            self.show_test(now_ms);
        }
        new
    }

    fn show_test(&mut self, now_ms: u64) {
        if self.mode == Mode::Test || self.mode == Mode::Demo && !self.tested {
            self.force_test(now_ms);
        }
    }

    /// The key test now, whatever is on the screen.
    pub fn force_test(&mut self, now_ms: u64) {
        self.mode = Mode::Test;
        self.until = now_ms + TEST_MS;
    }

    /// True when the shell gets `act`. Changes to [`Mode::Hand`] when it is the first of the person's.
    pub fn takes(&mut self, now_ms: u64, act: Act) -> bool {
        if let Act::Key(KeyEvent::Down(k) | KeyEvent::Up(k)) = act
            && self.start.keeps(now_ms, k, act == Act::Key(KeyEvent::Down(k)))
        {
            return false;
        }
        let press = !matches!(
            act,
            Act::Key(KeyEvent::Up(_)) | Act::Wheel(Gesture::PressEnd | Gesture::LongPressRelease { .. })
        );
        let takes = match self.mode {
            Mode::Hand => true,
            Mode::Demo => press && self.tested,
            Mode::Test => act == Act::Wheel(Gesture::LongPress),
        };
        if takes {
            self.mode = Mode::Hand;
            self.until = now_ms + HAND_MS;
        }
        takes
    }

    /// Once a frame. True when the demo is to go on, with a new app.
    pub fn frame(&mut self, now_ms: u64, off: bool) -> bool {
        // Off by a long C: it stays off until a key.
        if self.mode == Mode::Demo || now_ms < self.until || self.mode == Mode::Hand && off {
            return false;
        }
        let hand = self.mode == Mode::Hand;
        self.mode = Mode::Demo;
        hand
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deck::{C, DOWN, Deck, ENTER, SCAN_MS, UP};
    use crate::mute::{self, HOLD_MS, STUCK_MS};
    use crate::reel::Reel;
    use calc_core::app::AppId;
    use calc_core::eval_service::Evaluator;
    use calc_core::services::MemoryServices;
    use calc_core::shell::Shell;
    use calc_core::view::SoundToast;
    use calc_core::wheel::{FRAME_MS, Side};
    use calc_device::{DisplayCaps, press_input, release_input, render_shell_status_caps};
    use std::vec::Vec;

    /// The main loop's keys, shell and demo, from raw contacts to the shell.
    struct Board {
        shell: Shell,
        svc: MemoryServices,
        reel: Reel,
        deck: Deck,
        front: Front,
        was: Closed,
        t: u64,
    }

    impl Board {
        fn new(tested: bool) -> Self {
            Self::start(tested, MemoryServices::default())
        }

        /// The board off and on again: what it saved is all that is left.
        fn restart(self) -> Self {
            Self::start(self.front.tested, self.svc)
        }

        fn gain(&mut self) -> u16 {
            mute::gain(self.front.mode, self.shell.is_off(), &mut self.svc)
        }

        fn start(tested: bool, mut svc: MemoryServices) -> Self {
            calc_device::calc_app::bring_over(&mut svc);
            let make = calc_device::calc_app::make;
            let mut shell = Shell::with_calculator(make());
            shell.set_evaluator(Evaluator::new(calc_core::Gc::new(|| false), calc_core::Gc::new(|| ())), &mut svc);
            shell.set_calculator_factory(make);
            shell.start_calculator(&mut svc);
            let reel = Reel::new(&mut shell, 7);
            shell.boot(&mut svc);
            Board { shell, svc, reel, deck: Deck::new(), front: Front::new(tested), was: 0, t: 0 }
        }

        fn hold(&mut self, raw: Closed, ms: u64) {
            for _ in 0..ms / SCAN_MS {
                self.t += SCAN_MS;
                self.svc.tick(SCAN_MS);
                self.deck.set_uses_double_click(self.shell.uses_double_click());
                let (mut keys, mut wheel) = (Vec::new(), Vec::new());
                self.deck.step(self.t, raw, |k| keys.push(k), |g| wheel.push(g));
                if self.t.is_multiple_of(FRAME_MS) {
                    let now = self.deck.closed();
                    self.front.contacts(self.t, now, now & !self.was);
                    self.was = now;
                    if self.front.start.take_mute() {
                        mute::mute(&mut self.shell, &mut self.svc);
                    }
                    if self.front.frame(self.t, self.shell.is_off()) {
                        self.reel.skip();
                    }
                    match self.front.mode {
                        Mode::Demo => {
                            self.reel.tick(&mut self.shell, &mut self.svc);
                        }
                        Mode::Hand => self.shell.tick(&mut self.svc),
                        Mode::Test => {}
                    }
                }
                for k in keys {
                    if self.front.takes(self.t, Act::Key(k)) {
                        let input = match k {
                            KeyEvent::Down(k) => Some(press_input(k)),
                            KeyEvent::Up(k) => release_input(k),
                        };
                        self.shell.input(input.unwrap(), &mut self.svc);
                    }
                }
                for g in wheel {
                    if self.front.takes(self.t, Act::Wheel(g)) {
                        self.shell.gesture(g, Side::Right, &mut self.svc);
                    }
                }
            }
        }

        fn tap(&mut self, contact: u32) {
            self.hold(1 << contact, 80);
            self.hold(0, 400);
        }

        /// From the open menu to `id` with UP and DOWN, then ENTER.
        fn launch(&mut self, id: &'static str) {
            let id = AppId::from_static(id);
            assert!(self.shell.menu_open());
            for _ in 0..40 {
                self.tap(UP);
            }
            for _ in 0..40 {
                if self.shell.focus_id() == id {
                    break;
                }
                self.tap(DOWN);
            }
            assert_eq!(self.shell.focus_id(), id);
            self.tap(ENTER);
            self.hold(0, 1_000);
            assert!(!self.shell.menu_open());
            assert_eq!(self.shell.current_id(), id);
        }

        fn shot(&self, name: &str) -> crate::ls027::FrameBuf200x120 {
            let mut f = crate::ls027::FrameBuf200x120::default();
            let caps = DisplayCaps::with_pitch_um(294);
            render_shell_status_caps(&self.shell.view(), &self.shell.status(), caps, &mut f).unwrap();
            if let Ok(dir) = std::env::var("REEL_SHOTS") {
                let mut s = std::string::String::from("P1\n200 120\n");
                for y in 0..120 {
                    s.extend((0..200).map(|x| if f.get(x, y) { '1' } else { '0' }));
                    s.push('\n');
                }
                std::fs::write(std::format!("{dir}/{name}.pbm"), s).unwrap();
            }
            f
        }
    }

    #[test]
    fn a_new_deck_shows_the_test_and_enter_held_opens_the_menu() {
        let mut b = Board::new(false);
        b.hold(0, 8_000);
        assert_eq!(b.front.mode, Mode::Demo);
        b.tap(7);
        assert_eq!(b.front.mode, Mode::Test);
        assert!(!b.shell.menu_open());
        b.tap(ENTER);
        assert_eq!(b.front.mode, Mode::Test);
        b.hold(1 << ENTER, 1_000);
        b.hold(0, 300);
        assert_eq!(b.front.mode, Mode::Hand);
        assert!(b.shell.menu_open());
        b.shot("hand-menu");
        b.launch("plisp/snake");
    }

    #[test]
    fn the_test_goes_back_to_the_demo() {
        let mut b = Board::new(false);
        b.hold(0, 8_000);
        b.tap(7);
        b.hold(0, TEST_MS + 100);
        assert_eq!(b.front.mode, Mode::Demo);
        assert!(b.shell.demo_on() || b.shell.current_id() == AppId::CALCULATOR);
    }

    #[test]
    fn apps_are_played_by_hand() {
        let mut b = Board::new(true);
        b.hold(0, 8_000);
        b.hold(1 << ENTER, 1_000);
        b.hold(0, 300);
        assert_eq!(b.front.mode, Mode::Hand);
        b.launch("plisp/flap");
        assert!(!b.shell.demo_on());
        let still = b.shot("hand-flap-ready");
        b.tap(ENTER); // start
        b.tap(13);
        b.tap(UP); // every key and the wheel flap
        assert!(b.shot("hand-flap") != still);
        // C leaves the game for the Calculator, or for the app's own first screen and then the Calculator.
        for _ in 0..3 {
            b.tap(C);
        }
        b.hold(1 << ENTER, 1_000);
        b.hold(0, 300);
        b.launch("plisp/paddle");
    }

    /// `(+ 1 2) =`, by its crossings.
    #[test]
    fn a_sum_is_typed_by_hand() {
        let mut b = Board::new(true);
        b.tap(9); // ends the title: the Calculator is in front
        for _ in 0..3 {
            b.tap(C);
        }
        for contact in [9, 21, 26, 18, 26, 19, 10, 28] {
            b.tap(contact);
        }
        assert_eq!(b.front.mode, Mode::Hand);
        let v = b.shell.calculator_view();
        let last = v.and_then(|v| v.history.last().map(|e| e.output_line()));
        b.shot("hand-sum");
        assert!(last.as_deref().is_some_and(|l| l.contains('3')), "{last:?}");
    }

    #[test]
    fn a_tested_deck_takes_over_and_the_demo_comes_back() {
        let mut b = Board::new(true);
        b.hold(0, 8_000);
        b.tap(12);
        assert_eq!(b.front.mode, Mode::Hand);
        assert!(!b.shell.demo_on());
        b.hold(0, HAND_MS - 1_000);
        assert_eq!((b.front.mode, b.shell.is_off()), (Mode::Hand, false));
        b.hold(0, 1_100);
        assert_eq!((b.front.mode, b.shell.is_off()), (Mode::Demo, false));
        b.hold(0, 8_000);
        assert!(b.shell.demo_on() || b.shell.current_id() == AppId::CALCULATOR);
    }

    #[test]
    fn a_long_c_turns_it_off_until_a_key() {
        let mut b = Board::new(true);
        b.tap(9);
        b.hold(1 << C, 2_500);
        b.hold(0, HAND_MS + 5_000);
        assert_eq!((b.front.mode, b.shell.is_off(), b.gain()), (Mode::Hand, true, 0));
        // The host can mute it while it is off, and it stays off.
        mute::toggle(&mut b.shell, &mut b.svc);
        assert!(b.shell.is_off());
        b.tap(12);
        assert_eq!((b.shell.is_off(), b.gain()), (false, 0));
        mute::toggle(&mut b.shell, &mut b.svc);
        assert!(b.gain() > 0);
    }

    /// The contacts of SHIFT and 0.
    const SHIFT: u32 = 0;
    fn zero() -> u32 {
        (0..C).find(|n| crate::deck::key(*n) == Some(calc_core::Key::Digit(0))).unwrap()
    }

    #[test]
    fn the_demo_is_quiet_and_the_person_hears_the_app() {
        let mut b = Board::new(true);
        for _ in 0..60 {
            b.hold(0, 500);
            assert_eq!((b.front.mode, b.gain()), (Mode::Demo, 0));
        }
        b.tap(12);
        assert!(b.gain() > 0);
        b.hold(0, HAND_MS + 1_000);
        assert_eq!((b.front.mode, b.gain()), (Mode::Demo, 0));
    }

    #[test]
    fn shift_and_0_mute_and_a_restart_keeps_it() {
        let shift_0 = |b: &mut Board| {
            b.hold(1 << SHIFT, 80);
            b.hold(1 << SHIFT | 1 << zero(), 80);
            b.hold(0, 400);
        };
        let mut b = Board::new(true);
        b.hold(0, 8_000);
        b.tap(12);
        shift_0(&mut b);
        assert_eq!((b.front.mode, b.gain()), (Mode::Hand, 0));
        let mut b = b.restart();
        b.hold(0, 8_000);
        b.tap(12);
        assert_eq!((b.front.mode, b.gain()), (Mode::Hand, 0));
        shift_0(&mut b);
        assert!(b.gain() > 0);
        let mut b = b.restart();
        b.hold(0, 8_000);
        b.tap(12);
        assert!(b.gain() > 0);
    }

    #[test]
    fn a_0_held_at_the_start_mutes_and_a_restart_keeps_it() {
        // Twice: a board that is muted stays muted.
        let mut b = Board::new(true);
        for _ in 0..2 {
            b.hold(1 << zero(), HOLD_MS + 500);
            assert_eq!(b.front.mode, Mode::Demo);
            b.hold(0, 100);
            assert_eq!(b.front.mode, Mode::Demo);
            assert_eq!(b.shell.status().sound_toast, Some(SoundToast::Muted));
            b.hold(0, 8_000);
            b.tap(12);
            assert_eq!((b.front.mode, b.gain()), (Mode::Hand, 0));
            b = b.restart();
        }
        b.hold(0, 8_000);
        b.tap(12);
        assert_eq!((b.front.mode, b.gain()), (Mode::Hand, 0));
        // The 0 key itself still works.
        b.tap(zero());
        assert!(!b.shell.demo_on());
    }

    #[test]
    fn a_new_deck_can_be_muted_too() {
        let mut b = Board::new(false);
        b.hold(1 << zero(), HOLD_MS + 500);
        b.hold(0, 1_000);
        assert_eq!(b.front.mode, Mode::Demo);
        b.front.mode = Mode::Hand;
        assert_eq!(b.gain(), 0);
    }

    #[test]
    fn a_stuck_0_a_tap_or_a_chord_does_not_mute() {
        for (raw, ms) in [
            (1 << zero(), STUCK_MS + 5_000),
            (1 << zero(), 200),
            (1 << zero() | 1 << 12, HOLD_MS + 500),
        ] {
            let mut b = Board::new(true);
            b.hold(raw, ms);
            b.hold(0, 8_000);
            b.tap(12);
            assert!(b.front.mode == Mode::Hand && b.gain() > 0, "{raw:x} {ms}");
        }
    }

    /// The deck reports a 0 that closes just after the start as a key too: that press is not for the app.
    #[test]
    fn a_0_that_closes_just_after_the_start_is_kept_from_the_app() {
        let mut b = Board::new(true);
        b.hold(0, 200);
        b.hold(1 << zero(), HOLD_MS + 500);
        assert_eq!(b.front.mode, Mode::Demo);
        b.hold(0, 400);
        assert_eq!(b.front.mode, Mode::Demo);
        assert!(!mute::sound_on(&mut b.svc));
    }

    #[test]
    fn a_mute_lets_go_of_shift_and_0() {
        let mut b = Board::new(true);
        b.hold(0, 8_000);
        b.hold(1 << ENTER, 1_000);
        b.hold(0, 300);
        b.launch("plisp/flap");
        mute::toggle(&mut b.shell, &mut b.svc);
        assert!(!mute::sound_on(&mut b.svc));
        b.tap(zero());
        assert!(!mute::sound_on(&mut b.svc), "SHIFT is still down");
    }

    #[test]
    fn a_stuck_0_reaches_the_key_test() {
        let mut b = Board::new(false);
        b.hold(1 << zero(), STUCK_MS - 500);
        assert_eq!(b.front.mode, Mode::Demo);
        b.hold(1 << zero(), 1_000);
        assert_eq!(b.front.mode, Mode::Test);
    }

    #[test]
    fn wires_that_touch_show_the_test() {
        let mut b = Board::new(true);
        let touch = [Touch::Wires(5, 6)];
        assert!(!b.front.wires(0, touch.into_iter()));
        assert!(b.front.wires(0, touch.into_iter()));
        assert_eq!(b.front.mode, Mode::Test);
        // It does not hold the demo up for ever.
        assert!(!b.front.wires(100, touch.into_iter()));
        b.front.frame(TEST_MS + 200, false);
        assert_eq!(b.front.mode, Mode::Demo);
    }

    /// Half the deck wired, a key stuck from the start: the rest works.
    #[test]
    fn a_stuck_key_does_not_play() {
        let mut b = Board::new(true);
        b.hold(1 << 12, 8_000);
        assert_eq!(b.front.mode, Mode::Demo);
    }
}
