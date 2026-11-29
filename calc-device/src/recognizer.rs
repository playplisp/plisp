//! The wheel gesture recognizer. Contract: docs/CONTRACTS.md §15.1. Signatures lead-owned (T0);
//! lane M1 implements the bodies and the design's timeline table as tests.
//!
//! Pure `no_std`, clock passed in: `lab` and the tests feed scripted timelines. This is the only
//! code that reads A, B and the wheel switch.
//!
//! # Behaviour decisions (beyond the contract)
//! - **Edge times are backdated.** The switch is debounced by time: a level change commits once it
//!   has been stable `DEBOUNCE_MS`, but the edge is stamped with the time it first appeared. So a
//!   release at 120 ms with no double click gives its `Click` at the step that commits it (125 ms),
//!   and every window (`DOUBLE_CLICK_MS`, `LONG_PRESS_MS`, hold charge) is measured from the true
//!   edge. Timeouts never run past a switch change that is still being debounced.
//! - **Window boundary.** A second press whose edge is strictly before `release + DOUBLE_CLICK_MS`
//!   is a double click; at exactly 300 ms the deferred `Click` fires first.
//! - **`DoubleClick` is emitted on the release of the second press**, so a second press that turns
//!   into a turn or a long press cannot misfire it. If such a second press is cancelled or becomes
//!   a long press, the first press's owed `Click` is delivered first (an app never loses a click).
//! - **Turns while held before the long press are dropped for the rest of that press**, not just the
//!   first one. After `LongPress` they are delivered and summed into `LongPressRelease`. A
//!   cancelled press still becomes a `LongPress` at 600 ms if held (§15.9 rule 4b), without further
//!   hold charge.
//! - **`PressEnd`** is emitted first on every debounced release edge (§15.9 rule 3). Without double
//!   click mode `DoubleClick` is never emitted (rule 4a).
//! - **Bounce keeps the first edge.** A change that bounces back and forth within `DEBOUNCE_MS` is
//!   stamped with its first appearance. Detents seen while the switch is unsettled are queued and
//!   judged against that edge once it settles (before the edge: old state; at or after: new state).
//! - **Known limit:** a worn contact that never stays low (or high) for `DEBOUNCE_MS` is never seen
//!   as a press (or release). Accepted by the lead (CONTRACTS §15.1).
//! - **Clock:** time sums saturate. A clock that goes backwards counts as no time passing: an
//!   internal monotonic clock holds and re-anchors on the new value, so hold, long press and
//!   pending clicks resume instead of freezing.
//! - **Direction:** unchanged from §12.4, clockwise = `+1`.
//! - **Mode flip:** `set_uses_double_click` delivers a pending deferred `Click` at the next
//!   `step`/`poll` (the setter itself returns nothing).
use crate::encoder::Quadrature;
use alloc::vec::Vec;
use calc_core::EncoderEvent;
use calc_core::wheel::{
    DEBOUNCE_MS, DOUBLE_CLICK_MS, FRAME_MS, Gesture, HOLD_CHARGE_FRAMES, HOLD_CHARGE_START_MS,
    LONG_PRESS_MS, Side,
};

/// Most detents held while the switch is unsettled; further ones are summed into the last.
const QUEUE_CAP: usize = 16;

/// Turns raw `(A, B, switch)` levels and time into `Gesture`s.
///
/// Behaviour (M1; see §15.1 for the full list): debounce the switch `DEBOUNCE_MS`; decode
/// full-cycle detents; `PressStart` on the debounced press edge; `HoldCharge(n)` from
/// `HOLD_CHARGE_START_MS`; `LongPress` at `LONG_PRESS_MS` while held; turns while held and before
/// 600 ms give `PressCancel` and no click; after `LongPress` turns still emit `Turn` and are
/// summed into `LongPressRelease { turned }` on release; `Click` on release, or
/// `DOUBLE_CLICK_MS` later if `uses_double_click`; `DoubleClick` if the second press starts in
/// the window; turns are batched until `end_frame`.
#[derive(Debug, Clone, Default)]
pub struct WheelRecognizer {
    uses_double_click: bool,
    pending_turn: i16,
    quad: Quadrature,
    /// Debounced switch state.
    down: bool,
    /// Latest raw switch level.
    raw: bool,
    /// When the raw level last changed (the debounce clock).
    last_flip: u64,
    /// When the pending edge first appeared (its backdated stamp; survives bounce).
    edge_t: u64,
    /// When the raw level last fell back to the debounced level (a bounce in progress).
    back_at: Option<u64>,
    /// Detents seen while the switch is unsettled, judged once it settles.
    queued: Vec<(u64, i16)>,
    /// Internal monotonic clock and the last caller clock value (see `tick`).
    clock: u64,
    last_raw: u64,
    /// Edge time of the current press.
    press_t: u64,
    next_charge: u8,
    long_fired: bool,
    cancelled: bool,
    /// This press began inside a double-click window; the first press's `Click` is owed.
    second: bool,
    /// Deadline at which the deferred `Click` of a released press fires.
    pending_click: Option<u64>,
    /// Net turn since `LongPress` (valid while `long_fired`).
    long_turned: i16,
}

impl WheelRecognizer {
    pub fn new(uses_double_click: bool) -> Self {
        WheelRecognizer {
            uses_double_click,
            ..Self::default()
        }
    }

    /// The foreground app changed (or the menu opened: false). Takes effect for the next press;
    /// a deferred `Click` already waiting is delivered at the next `step`/`poll`.
    pub fn set_uses_double_click(&mut self, yes: bool) {
        if yes != self.uses_double_click && self.pending_click.is_some() {
            self.pending_click = Some(0);
        }
        self.uses_double_click = yes;
    }

    /// One sample of the pins at `now_ms` (monotonic). Returns the gestures that completed at this
    /// instant, except `Turn`, which only `end_frame` returns. `sw_low` = switch closed.
    pub fn step(&mut self, now_ms: u64, a_high: bool, b_high: bool, sw_low: bool) -> Vec<Gesture> {
        let now_ms = self.tick(now_ms);
        let mut out = Vec::new();
        self.advance(now_ms, &mut out);
        let dir = match self.quad.step(a_high, b_high, false) {
            Some(EncoderEvent::Cw) => 1,
            Some(EncoderEvent::Ccw) => -1,
            _ => 0,
        };
        if dir != 0 {
            if self.unsettled(now_ms) {
                // Judged against the switch's backdated edge once it settles.
                if self.queued.len() < QUEUE_CAP {
                    self.queued.push((now_ms, dir));
                } else if let Some(last) = self.queued.last_mut() {
                    // A flapping contact: keep the oldest, sum the rest into the last entry.
                    last.1 = last.1.saturating_add(dir);
                }
            } else {
                self.on_detent(dir, &mut out);
            }
        }
        if sw_low != self.raw {
            self.raw = sw_low;
            if self.raw == self.down {
                self.back_at = Some(now_ms);
            } else {
                let bouncing = self
                    .back_at
                    .is_some_and(|b| now_ms.saturating_sub(b) < DEBOUNCE_MS);
                if !bouncing {
                    self.edge_t = now_ms;
                }
                self.back_at = None;
            }
            self.last_flip = now_ms;
        }
        out
    }

    /// The switch level is not yet trusted: a change is pending or has just bounced.
    fn unsettled(&self, now: u64) -> bool {
        self.raw != self.down
            || self
                .back_at
                .is_some_and(|b| now.saturating_sub(b) < DEBOUNCE_MS)
    }

    /// Run queued detents stamped before `before` (all if `None`), each after the time-outs up to it.
    fn drain(&mut self, before: Option<u64>, out: &mut Vec<Gesture>) {
        let queue = core::mem::take(&mut self.queued);
        let mut rest = Vec::new();
        for (t, dir) in queue {
            if before.is_some_and(|b| t >= b) {
                rest.push((t, dir));
            } else {
                self.timeouts(t, out);
                self.on_detent(dir, out);
            }
        }
        self.queued = rest;
    }

    /// The internal monotonic clock. A caller clock that goes backwards counts as no time passing
    /// (the internal clock holds, and re-anchors on the new value).
    fn tick(&mut self, now_ms: u64) -> u64 {
        self.clock = self
            .clock
            .saturating_add(now_ms.saturating_sub(self.last_raw));
        self.last_raw = now_ms;
        self.clock
    }

    /// Time passing with no pin change: fires hold-charge frames, `LongPress`, and the deferred
    /// `Click` once the double-click window has closed.
    pub fn poll(&mut self, now_ms: u64) -> Vec<Gesture> {
        let now_ms = self.tick(now_ms);
        let mut out = Vec::new();
        self.advance(now_ms, &mut out);
        out
    }

    /// At each display frame: the detents since the last call as one `Gesture::Turn(n)`, `None`
    /// if the net is 0 or nothing turned.
    pub fn end_frame(&mut self) -> Option<Gesture> {
        let n = core::mem::take(&mut self.pending_turn);
        (n != 0).then_some(Gesture::Turn(n))
    }

    /// Commit a settled switch change, then run time-outs, never past an unsettled change.
    fn advance(&mut self, now: u64, out: &mut Vec<Gesture>) {
        if self.raw != self.down {
            self.timeouts(self.edge_t, out);
            if now.saturating_sub(self.last_flip) < DEBOUNCE_MS {
                return;
            }
            let (level, t) = (self.raw, self.edge_t);
            self.drain(Some(t), out);
            self.down = level;
            if level {
                self.on_press(t, out);
            } else {
                self.on_release(t, out);
            }
            self.drain(None, out);
        } else if !self.queued.is_empty() && now.saturating_sub(self.last_flip) >= DEBOUNCE_MS {
            // A bounce that settled back to the same level: the detents stand as they were.
            self.drain(None, out);
        }
        // Never time out past a detent still waiting to be judged.
        let limit = self.queued.first().map_or(now, |q| q.0.min(now));
        self.timeouts(limit, out);
    }

    fn timeouts(&mut self, t: u64, out: &mut Vec<Gesture>) {
        if let Some(deadline) = self.pending_click {
            if t >= deadline {
                self.pending_click = None;
                out.push(Gesture::Click);
            }
        }
        if self.down && !self.long_fired {
            // A cancelled press shows no more hold charge, but the long press still fires.
            while !self.cancelled
                && self.next_charge < HOLD_CHARGE_FRAMES
                && t >= self
                    .press_t
                    .saturating_add(HOLD_CHARGE_START_MS)
                    .saturating_add(FRAME_MS * u64::from(self.next_charge))
            {
                out.push(Gesture::HoldCharge(self.next_charge));
                self.next_charge += 1;
            }
            if t >= self.press_t.saturating_add(LONG_PRESS_MS) {
                self.owed_click(out);
                self.long_fired = true;
                self.long_turned = 0;
                out.push(Gesture::LongPress);
            }
        }
    }

    fn owed_click(&mut self, out: &mut Vec<Gesture>) {
        if core::mem::take(&mut self.second) {
            out.push(Gesture::Click);
        }
    }

    fn on_press(&mut self, t: u64, out: &mut Vec<Gesture>) {
        self.press_t = t;
        self.next_charge = 0;
        self.long_fired = false;
        self.cancelled = false;
        self.second = self.pending_click.take().is_some();
        out.push(Gesture::PressStart);
    }

    fn on_release(&mut self, t: u64, out: &mut Vec<Gesture>) {
        out.push(Gesture::PressEnd);
        if self.long_fired {
            out.push(Gesture::LongPressRelease {
                turned: core::mem::take(&mut self.long_turned),
            });
        } else if self.cancelled {
            // PressCancel already ended the click.
        } else if core::mem::take(&mut self.second) {
            if self.uses_double_click {
                out.push(Gesture::DoubleClick);
            } else {
                // Mode flipped off mid-press: never a DoubleClick; two Clicks.
                out.push(Gesture::Click);
                out.push(Gesture::Click);
            }
        } else if self.uses_double_click {
            self.pending_click = Some(t.saturating_add(DOUBLE_CLICK_MS));
        } else {
            out.push(Gesture::Click);
        }
        self.cancelled = false;
        self.long_fired = false;
    }

    fn on_detent(&mut self, dir: i16, out: &mut Vec<Gesture>) {
        if self.down && !self.long_fired {
            // A turn while the rim is held, before the long press: cancel the click, drop the turn.
            if !self.cancelled {
                self.owed_click(out);
                self.cancelled = true;
                out.push(Gesture::PressCancel);
            }
            return;
        }
        if self.long_fired {
            self.long_turned = self.long_turned.saturating_add(dir);
        }
        self.pending_turn = self.pending_turn.saturating_add(dir);
    }
}

/// The raw levels of one wheel's A and B as a recognizer reads them. The two parts face opposite
/// ways, so for the same thumb movement their raw rotation is opposite: `swap` is the one value per
/// wheel in the board profile that corrects it, and nothing above the pins flips a sign for the side
/// (CADR-0106 decision 2).
pub const fn corrected(swap: bool, a_high: bool, b_high: bool) -> (bool, bool) {
    if swap {
        (b_high, a_high)
    } else {
        (a_high, b_high)
    }
}

/// One recognizer per wheel (CADR-0106 decision 4): each has its own debounce and timers, so a click
/// on each wheel is two clicks and never a double click.
#[derive(Debug, Clone)]
pub struct WheelPair {
    /// Indexed by `Side::index`.
    rec: [WheelRecognizer; 2],
    /// The rim pressed first, until it is let go (CADR-0106 decision 13).
    active: Option<Side>,
}

impl WheelPair {
    pub fn new(uses_double_click: bool) -> Self {
        WheelPair {
            rec: [
                WheelRecognizer::new(uses_double_click),
                WheelRecognizer::new(uses_double_click),
            ],
            active: None,
        }
    }

    /// `WheelRecognizer::set_uses_double_click`, for both wheels.
    pub fn set_uses_double_click(&mut self, yes: bool) {
        for r in &mut self.rec {
            r.set_uses_double_click(yes);
        }
    }

    /// `WheelRecognizer::step` for one wheel; `a_high` and `b_high` are already `corrected`.
    pub fn step(
        &mut self,
        side: Side,
        now_ms: u64,
        a_high: bool,
        b_high: bool,
        sw_low: bool,
    ) -> Vec<Gesture> {
        let g = self.rec[side.index()].step(now_ms, a_high, b_high, sw_low);
        self.follow(side, g)
    }

    /// `WheelRecognizer::poll` for one wheel.
    pub fn poll(&mut self, side: Side, now_ms: u64) -> Vec<Gesture> {
        let g = self.rec[side.index()].poll(now_ms);
        self.follow(side, g)
    }

    /// Whether `side` is the active rim, the only one whose long press counts: a driver that cancels
    /// an evaluation on a long press asks this first (the shell drops the other one by itself).
    pub fn is_active(&self, side: Side) -> bool {
        self.active == Some(side)
    }

    fn follow(&mut self, side: Side, gestures: Vec<Gesture>) -> Vec<Gesture> {
        for g in &gestures {
            match g {
                Gesture::PressStart if self.active.is_none() => self.active = Some(side),
                Gesture::PressEnd if self.active == Some(side) => self.active = None,
                _ => {}
            }
        }
        gestures
    }

    /// The frame ends: each wheel's batched turn, left first, so a transcript is repeatable.
    pub fn end_frame(&mut self) -> impl Iterator<Item = (Gesture, Side)> {
        let turns = Side::ALL.map(|s| (self.rec[s.index()].end_frame(), s));
        turns.into_iter().filter_map(|(g, s)| Some((g?, s)))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    const S11: (bool, bool) = (true, true);
    const S01: (bool, bool) = (false, true);
    const S00: (bool, bool) = (false, false);
    const S10: (bool, bool) = (true, false);
    const CW: [(bool, bool); 4] = [S01, S00, S10, S11];
    const CCW: [(bool, bool); 4] = [S10, S00, S01, S11];

    /// Scripted rig: steps the recognizer every millisecond.
    struct Rig {
        r: WheelRecognizer,
        next: u64,
        sw: bool,
        ab: (bool, bool),
        log: Vec<(u64, Gesture)>,
    }

    impl Rig {
        fn new(dc: bool) -> Self {
            Rig {
                r: WheelRecognizer::new(dc),
                next: 0,
                sw: false,
                ab: S11,
                log: Vec::new(),
            }
        }
        /// Step every ms before `t` (exclusive).
        fn run_until(&mut self, t: u64) {
            while self.next < t {
                let (a, b) = self.ab;
                for g in self.r.step(self.next, a, b, self.sw) {
                    self.log.push((self.next, g));
                }
                self.next += 1;
            }
        }
        /// The switch takes level `sw` at time `t`.
        fn at(&mut self, t: u64, sw: bool) {
            self.run_until(t);
            self.sw = sw;
        }
        /// Step through `t` inclusive.
        fn settle(&mut self, t: u64) {
            self.run_until(t + 1);
        }
        /// A detent starting at `t` (completes at t + 3).
        fn turn(&mut self, t: u64, cycle: [(bool, bool); 4]) {
            self.run_until(t);
            for s in cycle {
                self.ab = s;
                self.run_until(self.next + 1);
            }
        }
        /// Everything but `PressEnd` (tests of PressEnd use `raw_gestures`).
        fn gestures(&self) -> Vec<Gesture> {
            self.raw_gestures()
                .into_iter()
                .filter(|g| *g != Gesture::PressEnd)
                .collect()
        }
        fn raw_gestures(&self) -> Vec<Gesture> {
            self.log.iter().map(|&(_, g)| g).collect()
        }
        fn without_charge(&self) -> Vec<Gesture> {
            self.gestures()
                .into_iter()
                .filter(|g| !matches!(g, Gesture::HoldCharge(_)))
                .collect()
        }
        fn time_of(&self, want: Gesture) -> Vec<u64> {
            self.log
                .iter()
                .filter(|&&(_, g)| g == want)
                .map(|&(t, _)| t)
                .collect()
        }
    }

    use Gesture::*;

    #[test]
    fn click_fires_on_release_without_double_click() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.at(120, false);
        r.settle(500);
        assert_eq!(r.gestures(), [PressStart, Click]);
        let t = r.time_of(Click)[0];
        assert!((120..=125).contains(&t), "click at {t}");
        assert_eq!(r.time_of(PressStart), [5]);
    }

    #[test]
    fn click_waits_out_the_window_with_double_click() {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(120, false);
        r.settle(419);
        assert_eq!(r.gestures(), [PressStart]);
        r.settle(500);
        assert_eq!(r.gestures(), [PressStart, Click]);
        assert_eq!(r.time_of(Click), [420]);
    }

    #[test]
    fn two_presses_in_the_window_are_a_double_click_and_no_click() {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(100, false);
        r.at(250, true);
        r.at(330, false);
        r.settle(1000);
        assert_eq!(r.gestures(), [PressStart, PressStart, DoubleClick]);
    }

    #[test]
    fn held_gives_long_press_at_600_and_nothing_else() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.settle(2000);
        assert_eq!(r.time_of(LongPress), [600]);
        assert_eq!(
            r.without_charge(),
            [PressStart, LongPress],
            "no click while held"
        );
        r.at(2001, false);
        r.settle(3000);
        assert_eq!(
            r.without_charge(),
            [PressStart, LongPress, LongPressRelease { turned: 0 }]
        );
    }

    #[test]
    fn long_press_then_release_gives_no_click_in_double_click_mode() {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(700, false);
        r.settle(2000);
        assert_eq!(
            r.without_charge(),
            [PressStart, LongPress, LongPressRelease { turned: 0 }]
        );
    }

    #[test]
    fn three_ms_chatter_is_one_click() {
        let mut r = Rig::new(false);
        for (t, lvl) in [(0, true), (1, false), (2, true), (3, false), (4, true)] {
            r.at(t, lvl);
        }
        for (t, lvl) in [
            (100, false),
            (101, true),
            (102, false),
            (103, true),
            (104, false),
        ] {
            r.at(t, lvl);
        }
        r.settle(1000);
        assert_eq!(r.gestures(), [PressStart, Click]);
    }

    #[test]
    fn a_blip_shorter_than_the_debounce_is_nothing() {
        let mut r = Rig::new(false);
        r.at(10, true);
        r.at(13, false);
        r.settle(1000);
        assert!(r.gestures().is_empty());
    }

    #[test]
    fn turn_while_held_cancels_the_click() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.turn(200, CW);
        r.at(300, false);
        r.settle(1000);
        assert_eq!(r.without_charge(), [PressStart, PressCancel]);
        assert_eq!(r.r.end_frame(), None, "the turn is not delivered either");
    }

    #[test]
    fn turns_stay_dropped_for_the_rest_of_a_cancelled_press() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.turn(200, CW);
        r.turn(300, CW);
        r.settle(550);
        assert_eq!(r.without_charge(), [PressStart, PressCancel]);
        assert_eq!(r.r.end_frame(), None);
    }

    #[test]
    fn long_press_still_fires_after_a_cancel_and_later_turns_are_delivered() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.turn(200, CW);
        r.settle(1000);
        assert_eq!(r.time_of(LongPress), [600]);
        // No hold charge after the cancel (frame 0 at 150, frame 1 at 200 came before it).
        assert!(r.time_of(HoldCharge(3)).is_empty());
        assert_eq!(r.r.end_frame(), None, "turn before the long press dropped");
        r.turn(1100, CW);
        r.at(1200, false);
        r.settle(1300);
        assert_eq!(r.r.end_frame(), Some(Turn(1)));
        assert_eq!(
            r.without_charge(),
            [
                PressStart,
                PressCancel,
                LongPress,
                LongPressRelease { turned: 1 }
            ]
        );
    }

    #[test]
    fn press_end_comes_first_on_every_release() {
        // Click.
        let mut r = Rig::new(false);
        r.at(0, true);
        r.at(100, false);
        r.settle(300);
        assert_eq!(r.raw_gestures(), [PressStart, PressEnd, Click]);
        // Double click mode: PressEnd at release, Click after the window.
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(100, false);
        r.settle(600);
        assert_eq!(r.raw_gestures(), [PressStart, PressEnd, Click]);
        assert!(r.time_of(PressEnd)[0] < 200 && r.time_of(Click)[0] == 400);
        // Double click.
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(100, false);
        r.at(200, true);
        r.at(300, false);
        r.settle(800);
        assert_eq!(
            r.raw_gestures(),
            [PressStart, PressEnd, PressStart, PressEnd, DoubleClick]
        );
        // Cancelled press.
        let mut r = Rig::new(false);
        r.at(0, true);
        r.turn(10, CW);
        r.at(100, false);
        r.settle(300);
        assert_eq!(r.raw_gestures(), [PressStart, PressCancel, PressEnd]);
        // Long press.
        let mut r = Rig::new(false);
        r.at(0, true);
        r.at(700, false);
        r.settle(900);
        let g = r.raw_gestures();
        assert_eq!(
            &g[g.len() - 2..],
            [PressEnd, LongPressRelease { turned: 0 }]
        );
    }

    #[test]
    fn no_double_click_without_the_mode_two_quick_clicks_are_two_clicks() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.at(50, false);
        r.at(120, true);
        r.at(170, false);
        r.settle(800);
        assert_eq!(r.gestures(), [PressStart, Click, PressStart, Click]);
    }

    #[test]
    fn mode_flipped_off_between_presses_of_a_pair_never_double_clicks() {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(50, false);
        r.at(120, true); // second press, window still open
        r.settle(150);
        r.r.set_uses_double_click(false);
        r.at(200, false);
        r.settle(800);
        assert!(!r.gestures().contains(&DoubleClick));
        assert_eq!(r.gestures().iter().filter(|g| **g == Click).count(), 2);
    }

    #[test]
    fn turn_inside_the_press_debounce_window_cancels_the_click() {
        // Press 10, detent done at 13 (before the press commits at 15), release 300.
        let mut r = Rig::new(false);
        r.at(10, true);
        r.turn(10, CW);
        r.at(300, false);
        r.settle(400);
        assert_eq!(r.gestures(), [PressStart, PressCancel]);
        assert_eq!(r.r.end_frame(), None, "no Turn either");
    }

    #[test]
    fn turn_inside_the_release_debounce_window_is_a_turn_and_the_click_stands() {
        // Press 0, release 300, detent done at 303 (before the release commits at 305).
        let mut r = Rig::new(false);
        r.at(0, true);
        r.run_until(300);
        r.sw = false;
        r.turn(300, CW);
        r.settle(500);
        assert_eq!(r.without_charge(), [PressStart, Click]);
        assert_eq!(r.r.end_frame(), Some(Turn(1)));
    }

    #[test]
    fn bouncing_edge_keeps_its_first_appearance() {
        let mut r = Rig::new(true);
        r.at(0, true);
        for (t, lvl) in [(100, false), (101, true), (102, false)] {
            r.at(t, lvl);
        }
        r.settle(800);
        assert_eq!(r.time_of(Click), [400], "window runs from 100, not 102");
    }

    #[test]
    fn queued_detent_is_judged_before_the_long_press_it_precedes() {
        // Held from 0; contact blip at 597 (back 598); CW detent completes at 599.
        let mut r = WheelRecognizer::new(false);
        let mut got = Vec::new();
        let steps = |t: u64| -> ((bool, bool), bool) {
            match t {
                596 => (S01, true),
                597 => (S00, false),
                598 => (S10, true),
                899 => (S11, true),
                900.. => (S11, false),
                _ => (S11, true),
            }
        };
        for t in 0..1000 {
            let ((a, b), sw) = if t == 599 { (S11, true) } else { steps(t) };
            got.extend(r.step(t, a, b, sw));
        }
        let got: Vec<Gesture> = got
            .into_iter()
            .filter(|g| !matches!(g, HoldCharge(_) | PressEnd))
            .collect();
        assert_eq!(
            got,
            [
                PressStart,
                PressCancel,
                LongPress,
                LongPressRelease { turned: 0 }
            ]
        );
        assert_eq!(r.end_frame(), None);
    }

    #[test]
    fn queue_is_capped_and_nothing_is_lost() {
        let mut r = Rig::new(false);
        for i in 0..30 {
            r.sw = i % 2 == 1; // flaps every 4 ms: never stable for the debounce
            r.turn(r.next, CW);
            assert!(r.r.queued.len() <= QUEUE_CAP);
        }
        r.sw = false;
        r.settle(r.next + 50);
        assert!(r.r.queued.is_empty());
        assert_eq!(r.r.end_frame(), Some(Turn(30)));
    }

    #[test]
    fn counter_clockwise_is_negative() {
        let mut r = Rig::new(false);
        r.turn(0, CCW);
        r.turn(10, CCW);
        r.turn(20, CCW);
        assert_eq!(r.r.end_frame(), Some(Turn(-3)));
    }

    #[test]
    fn huge_clock_values_do_not_overflow() {
        let mut r = WheelRecognizer::new(true);
        r.step(u64::MAX - 10, true, true, true);
        r.poll(u64::MAX - 4);
        r.step(u64::MAX - 3, true, true, false);
        r.poll(u64::MAX);
        r.poll(u64::MAX);
    }

    #[test]
    fn a_clock_that_goes_backwards_counts_as_no_time_and_does_not_freeze() {
        let mut r = WheelRecognizer::new(false);
        r.step(1000, true, true, true);
        assert_eq!(r.poll(1100), vec![PressStart]);
        // Clock jumps back to 10: still 100 ms held.
        assert!(r.poll(10).is_empty());
        let got = r.poll(10 + 500);
        assert_eq!(got.last(), Some(&LongPress), "{got:?}");
        // Pending click across a backwards step.
        let mut r = WheelRecognizer::new(true);
        r.step(5000, true, true, true);
        assert_eq!(r.step(5100, true, true, false), vec![PressStart]);
        assert_eq!(r.poll(5200), vec![PressEnd]);
        assert!(r.poll(0).is_empty());
        assert!(r.poll(150).is_empty());
        assert_eq!(r.poll(200), vec![Click]);
    }

    #[test]
    fn sign_clockwise_is_positive() {
        let mut r = Rig::new(false);
        r.turn(0, CW);
        assert_eq!(r.r.end_frame(), Some(Turn(1)));
        r.turn(10, CCW);
        assert_eq!(r.r.end_frame(), Some(Turn(-1)));
    }

    #[test]
    fn fast_path_long_press_turn_release() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.settle(650);
        r.turn(700, CW);
        r.turn(720, CW);
        r.at(900, false);
        r.settle(1200);
        assert_eq!(
            r.without_charge(),
            [PressStart, LongPress, LongPressRelease { turned: 2 }]
        );
        assert_eq!(r.r.end_frame(), Some(Turn(2)), "turns are delivered live");
    }

    #[test]
    fn long_press_then_turn_back_to_net_zero_releases_zero() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.settle(650);
        r.turn(700, CW);
        r.turn(720, CCW);
        r.at(900, false);
        r.settle(1200);
        assert_eq!(
            r.without_charge(),
            [PressStart, LongPress, LongPressRelease { turned: 0 }]
        );
        assert_eq!(r.r.end_frame(), None);
    }

    #[test]
    fn long_press_negative_turn() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.settle(650);
        r.turn(700, CCW);
        r.at(900, false);
        r.settle(1000);
        assert_eq!(r.gestures().last(), Some(&LongPressRelease { turned: -1 }));
    }

    #[test]
    fn turns_batch_per_frame() {
        let mut r = Rig::new(false);
        r.turn(0, CW);
        r.turn(10, CW);
        r.turn(20, CW);
        r.turn(30, CCW);
        assert_eq!(r.r.end_frame(), Some(Turn(2)));
        assert_eq!(r.r.end_frame(), None);
        r.turn(60, CCW);
        r.turn(70, CCW);
        assert_eq!(r.r.end_frame(), Some(Turn(-2)));
        r.turn(100, CW);
        r.turn(110, CCW);
        assert_eq!(r.r.end_frame(), None, "net 0 gives nothing");
    }

    #[test]
    fn half_detent_that_returns_emits_nothing() {
        let mut r = Rig::new(false);
        for s in [S01, S11, S01, S00, S01, S11] {
            r.ab = s;
            r.run_until(r.next + 1);
        }
        assert_eq!(r.r.end_frame(), None);
        r.turn(20, CW);
        assert_eq!(r.r.end_frame(), Some(Turn(1)));
    }

    #[test]
    fn hold_charge_frames_run_150_to_550_then_stop() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.settle(5000);
        for k in 0..HOLD_CHARGE_FRAMES {
            assert_eq!(
                r.time_of(HoldCharge(k)),
                [150 + 50 * u64::from(k)],
                "frame {k}"
            );
        }
        assert!(r.time_of(HoldCharge(HOLD_CHARGE_FRAMES)).is_empty());
        let charges = r
            .gestures()
            .iter()
            .filter(|g| matches!(g, HoldCharge(_)))
            .count();
        assert_eq!(charges, 9);
        assert_eq!(r.time_of(LongPress), [600]);
    }

    #[test]
    fn a_short_click_never_shows_hold_charge() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.at(140, false);
        r.settle(1000);
        assert_eq!(r.gestures(), [PressStart, Click]);
    }

    fn second_press_at(gap: u64) -> Rig {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(100, false);
        r.at(100 + gap, true);
        r.at(100 + gap + 40, false);
        r.settle(1500);
        r
    }

    #[test]
    fn double_click_window_boundaries() {
        // 299 ms after the release: inside.
        assert_eq!(
            second_press_at(299).gestures(),
            [PressStart, PressStart, DoubleClick]
        );
        // 300 ms: the window has closed, the first Click fires first.
        let r = second_press_at(300);
        assert_eq!(r.time_of(Click)[0], 400);
        assert_eq!(&r.gestures()[..3], [PressStart, Click, PressStart]);
        assert!(!r.gestures().contains(&DoubleClick));
        // 301 ms: likewise.
        let r = second_press_at(301);
        assert_eq!(&r.gestures()[..3], [PressStart, Click, PressStart]);
        assert!(!r.gestures().contains(&DoubleClick));
        // The late second press is itself a plain click, after its own window.
        assert_eq!(r.gestures().iter().filter(|g| **g == Click).count(), 2);
    }

    #[test]
    fn flipping_the_mode_delivers_a_pending_click() {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(100, false);
        r.settle(200);
        assert_eq!(r.gestures(), [PressStart]);
        r.r.set_uses_double_click(false);
        r.settle(210);
        assert_eq!(r.gestures(), [PressStart, Click]);
        assert!(r.time_of(Click)[0] < 400);
        r.settle(1000);
        assert_eq!(r.gestures().iter().filter(|g| **g == Click).count(), 1);
    }

    #[test]
    fn flipping_the_mode_applies_to_the_next_press() {
        let mut r = Rig::new(false);
        r.r.set_uses_double_click(true);
        r.at(0, true);
        r.at(50, false);
        r.settle(200);
        assert_eq!(r.gestures(), [PressStart], "deferred under double click");
        r.settle(400);
        assert_eq!(r.gestures(), [PressStart, Click]);
    }

    #[test]
    fn second_press_cancelled_by_a_turn_still_delivers_the_first_click() {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(100, false);
        r.at(200, true);
        r.turn(250, CW);
        r.at(300, false);
        r.settle(1000);
        assert_eq!(
            r.without_charge(),
            [PressStart, PressStart, Click, PressCancel]
        );
    }

    #[test]
    fn second_press_held_to_long_press_delivers_the_first_click_first() {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(100, false);
        r.at(200, true);
        r.at(1000, false);
        r.settle(1500);
        assert_eq!(
            r.without_charge(),
            [
                PressStart,
                PressStart,
                Click,
                LongPress,
                LongPressRelease { turned: 0 }
            ]
        );
    }

    #[test]
    fn poll_alone_drives_time_outs() {
        let mut r = WheelRecognizer::new(true);
        assert!(r.step(0, true, true, true).is_empty());
        // Press committed by the next call, backdated to 0.
        assert_eq!(r.step(100, true, true, false), vec![PressStart]);
        assert_eq!(r.poll(399), vec![PressEnd]);
        assert_eq!(r.poll(400), vec![Click]);
        assert!(r.poll(401).is_empty());
    }

    #[test]
    fn poll_alone_fires_charge_and_long_press_in_order() {
        let mut r = WheelRecognizer::new(false);
        r.step(0, true, true, true);
        assert_eq!(r.poll(10), vec![PressStart]);
        let got = r.poll(600);
        let mut want: Vec<Gesture> = (0..HOLD_CHARGE_FRAMES).map(HoldCharge).collect();
        want.push(LongPress);
        assert_eq!(got, want);
    }

    #[test]
    fn release_during_debounce_just_before_600_is_a_click_not_a_long_press() {
        let mut r = Rig::new(false);
        r.at(0, true);
        r.at(598, false);
        r.settle(1000);
        assert_eq!(r.without_charge(), [PressStart, Click]);
    }

    #[test]
    fn turn_without_press_is_unaffected_by_a_pending_click() {
        let mut r = Rig::new(true);
        r.at(0, true);
        r.at(50, false);
        r.turn(100, CW);
        assert_eq!(r.r.end_frame(), Some(Turn(1)));
        r.settle(500);
        assert_eq!(r.gestures(), [PressStart, Click]);
    }

    /// Step one wheel of a pair through `states` and a press from `t`, one sample a millisecond.
    fn pair_at(p: &mut WheelPair, side: Side, t: u64, ab: (bool, bool), sw: bool) -> Vec<Gesture> {
        p.step(side, t, ab.0, ab.1, sw)
    }

    #[test]
    fn a_click_on_each_wheel_is_two_clicks() {
        let mut p = WheelPair::new(true);
        let mut seen = Vec::new();
        for t in 0..1200u64 {
            for (side, from) in [(Side::Left, 100), (Side::Right, 250)] {
                let sw = (from..from + 60).contains(&t);
                for g in pair_at(&mut p, side, t, S11, sw) {
                    if matches!(g, Gesture::Click | Gesture::DoubleClick) {
                        seen.push((g, side));
                    }
                }
            }
        }
        assert_eq!(
            seen,
            [(Gesture::Click, Side::Left), (Gesture::Click, Side::Right)]
        );
    }

    #[test]
    fn turns_are_summed_per_wheel_and_sent_left_first() {
        let mut p = WheelPair::new(false);
        let mut t = 0;
        for ab in [CW, CW].concat() {
            t += 1;
            pair_at(&mut p, Side::Right, t, ab, false);
        }
        for ab in CCW {
            t += 1;
            pair_at(&mut p, Side::Left, t, ab, false);
        }
        let turns: Vec<_> = p.end_frame().collect();
        assert_eq!(
            turns,
            [
                (Gesture::Turn(-1), Side::Left),
                (Gesture::Turn(2), Side::Right)
            ]
        );
        assert_eq!(p.end_frame().count(), 0);
    }

    #[test]
    fn the_first_rim_pressed_is_the_active_one() {
        let mut p = WheelPair::new(false);
        let mut seen = Vec::new();
        for t in 0..1500u64 {
            for (side, from, to) in [(Side::Left, 100, 900), (Side::Right, 200, 1400)] {
                let sw = (from..to).contains(&t);
                if pair_at(&mut p, side, t, S11, sw).contains(&Gesture::LongPress) {
                    seen.push((side, p.is_active(side)));
                }
            }
        }
        assert_eq!(seen, [(Side::Left, true), (Side::Right, false)]);
        assert!(Side::ALL.iter().all(|s| !p.is_active(*s)));
    }

    #[test]
    fn a_swapped_wheel_turns_the_same_way() {
        // The same thumb movement: the other part's raw rotation is opposite.
        let mut p = WheelPair::new(false);
        for (t, (plain, flipped)) in CW.into_iter().zip(CCW).enumerate() {
            let t = t as u64 + 1;
            let r = corrected(false, plain.0, plain.1);
            let l = corrected(true, flipped.0, flipped.1);
            pair_at(&mut p, Side::Right, t, r, false);
            pair_at(&mut p, Side::Left, t, l, false);
        }
        let turns: Vec<_> = p.end_frame().map(|(g, _)| g).collect();
        assert_eq!(turns, [Gesture::Turn(1), Gesture::Turn(1)]);
    }
}
