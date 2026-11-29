//! Rotary encoder state machine. Contract: docs/CONTRACTS.md §12.4. Lane A.
//!
//! # Wiring and direction
//! EC11-style encoder, A and B pulled up, detent at A = B = 1. Levels are written `AB`.
//! **Clockwise = A leads B**: the cycle from the detent is `11 -> 01 -> 00 -> 10 -> 11`
//! (A falls first). Counter-clockwise is the reverse: `11 -> 10 -> 00 -> 01 -> 11`.
//!
//! # Detent rule
//! Each scan the (A, B) pair is compared with the previous pair. A one-bit change is a valid
//! Gray-code transition and adds +1 (clockwise table) or -1 (counter-clockwise table) to an
//! accumulator, clamped to +-8. A two-bit change is a glitch (the encoder is sampled every 1 ms,
//! far faster than a hand can skip a state): it is ignored, but the pair is remembered. Only
//! when the pair is back at the detent `11` does the accumulator decide: `>= 4` emits `Cw`,
//! `<= -4` emits `Ccw`; it is cleared either way. So a full detent is 4 valid transitions in one
//! direction ending at 11; contact bounce adds +1 then -1 and cancels; a reversal half way
//! cancels what it had gathered and emits nothing.
//!
//! The push switch is debounced like a key: it must read the same for the debounce count
//! (`DEBOUNCE_SCANS` by default) of consecutive scans to change state, and `Press` is emitted on
//! the press edge only.
use crate::keypad::DEBOUNCE_SCANS;
use calc_core::EncoderEvent;
use embedded_hal::digital::InputPin;

/// The detent position: A = B = 1.
const DETENT: u8 = 0b11;

/// `+1` for a valid clockwise transition (A leads B), `-1` for counter-clockwise, `0` for no
/// change or a two-bit jump (ignored). Index: `prev << 2 | cur`, pair = `A << 1 | B`.
const TRANSITION: [i8; 16] = [
    //          cur: 00  01  10  11
    /* prev 00 */ 0, -1, 1, 0, /* prev 01 */ 1, 0, 0,
    -1, /* prev 10 */ -1, 0, 0, 1, /* prev 11 */ 0, 1, -1, 0,
];

/// Pure quadrature decoder + switch debounce, fed raw levels once per scan.
#[derive(Debug, Clone)]
pub struct Quadrature {
    prev: u8,
    acc: i8,
    sw_debounce: u8,
    sw_down: bool,
    sw_count: u8,
    /// A press that coincided with a rotation event; delivered on the next step.
    queued: Option<EncoderEvent>,
}

impl Default for Quadrature {
    fn default() -> Self {
        Quadrature {
            prev: DETENT,
            acc: 0,
            sw_debounce: DEBOUNCE_SCANS,
            sw_down: false,
            sw_count: 0,
            queued: None,
        }
    }
}

impl Quadrature {
    pub fn new() -> Self {
        Self::default()
    }

    /// As `new`, with the switch debounced over `scans` scans (for a faster sample rate).
    pub fn with_sw_debounce(scans: u8) -> Self {
        Quadrature {
            sw_debounce: scans.max(1),
            ..Self::default()
        }
    }

    /// One scan's raw levels. Emits `Cw`/`Ccw` once per detent and `Press` on the debounced press edge.
    /// If a rotation and a press complete on the same scan, the rotation is returned and the
    /// press follows on the next step.
    pub fn step(&mut self, a_high: bool, b_high: bool, sw_low: bool) -> Option<EncoderEvent> {
        let cur = (a_high as u8) << 1 | b_high as u8;
        self.acc = (self.acc + TRANSITION[(self.prev << 2 | cur) as usize]).clamp(-8, 8);
        self.prev = cur;
        let mut rotation = None;
        if cur == DETENT {
            if self.acc >= 4 {
                rotation = Some(EncoderEvent::Cw);
            } else if self.acc <= -4 {
                rotation = Some(EncoderEvent::Ccw);
            }
            self.acc = 0;
        }

        let mut press = None;
        if sw_low == self.sw_down {
            self.sw_count = 0;
        } else {
            self.sw_count += 1;
            if self.sw_count >= self.sw_debounce {
                self.sw_count = 0;
                self.sw_down = sw_low;
                if sw_low {
                    press = Some(EncoderEvent::Press);
                }
            }
        }

        let new = rotation.or(press);
        let later = if rotation.is_some() { press } else { None };
        match self.queued.take() {
            Some(q) => {
                self.queued = new;
                Some(q)
            }
            None => {
                self.queued = later;
                new
            }
        }
    }
}

/// The encoder on three input pins (pull-ups).
pub struct Encoder<A, B, S> {
    a: A,
    b: B,
    sw: S,
    q: Quadrature,
}

impl<A: InputPin, B: InputPin, S: InputPin> Encoder<A, B, S> {
    pub fn new(a: A, b: B, sw: S) -> Self {
        Encoder {
            a,
            b,
            sw,
            q: Quadrature::new(),
        }
    }

    /// As `new`, polled faster than `SCAN_PERIOD_MS`: the switch debounces over `sw_scans` polls.
    pub fn with_sw_debounce(a: A, b: B, sw: S, sw_scans: u8) -> Self {
        Encoder {
            a,
            b,
            sw,
            q: Quadrature::with_sw_debounce(sw_scans),
        }
    }

    /// Call once per `SCAN_PERIOD_MS`. Pin errors read as idle (A, B high; switch up).
    pub fn poll(&mut self) -> Option<EncoderEvent> {
        let a = self.a.is_high().unwrap_or(true);
        let b = self.b.is_high().unwrap_or(true);
        let sw = self.sw.is_low().unwrap_or(false);
        self.q.step(a, b, sw)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use embedded_hal::digital::{Error, ErrorKind, ErrorType};
    use std::cell::Cell;
    use std::rc::Rc;
    use std::vec;
    use std::vec::Vec;

    use EncoderEvent::{Ccw, Cw, Press};

    // Pair states as (A, B) levels.
    const S11: (bool, bool) = (true, true);
    const S01: (bool, bool) = (false, true);
    const S00: (bool, bool) = (false, false);
    const S10: (bool, bool) = (true, false);

    const CW_CYCLE: [(bool, bool); 4] = [S01, S00, S10, S11];
    const CCW_CYCLE: [(bool, bool); 4] = [S10, S00, S01, S11];

    fn feed(q: &mut Quadrature, states: &[(bool, bool)]) -> Vec<EncoderEvent> {
        states
            .iter()
            .filter_map(|&(a, b)| q.step(a, b, false))
            .collect()
    }

    fn rep(cycle: &[(bool, bool)], n: usize) -> Vec<(bool, bool)> {
        (0..n).flat_map(|_| cycle.iter().copied()).collect()
    }

    #[test]
    fn clean_cw_detent() {
        let mut q = Quadrature::new();
        assert_eq!(feed(&mut q, &CW_CYCLE), [Cw]);
    }

    #[test]
    fn clean_ccw_detent() {
        let mut q = Quadrature::new();
        assert_eq!(feed(&mut q, &CCW_CYCLE), [Ccw]);
    }

    #[test]
    fn emits_on_the_detent_not_before() {
        let mut q = Quadrature::new();
        assert!(feed(&mut q, &CW_CYCLE[..3]).is_empty());
        assert_eq!(feed(&mut q, &CW_CYCLE[3..]), [Cw]);
    }

    #[test]
    fn several_detents() {
        let mut q = Quadrature::new();
        assert_eq!(feed(&mut q, &rep(&CW_CYCLE, 3)), [Cw, Cw, Cw]);
        assert_eq!(feed(&mut q, &rep(&CCW_CYCLE, 2)), [Ccw, Ccw]);
    }

    #[test]
    fn holding_a_level_emits_nothing_more() {
        let mut q = Quadrature::new();
        let mut states = CW_CYCLE.to_vec();
        for _ in 0..10 {
            states.push(S11);
        }
        assert_eq!(feed(&mut q, &states), [Cw]);
    }

    #[test]
    fn bounce_on_every_edge_still_one_detent() {
        // Each edge is followed by a flutter back and forth before it settles.
        for cycle in [CW_CYCLE, CCW_CYCLE] {
            let mut states = Vec::new();
            let mut last = S11;
            for next in cycle {
                states.extend([next, last, next, last, next]);
                last = next;
            }
            let mut q = Quadrature::new();
            let want = if cycle == CW_CYCLE { Cw } else { Ccw };
            assert_eq!(feed(&mut q, &states), [want], "cycle {cycle:?}");
        }
    }

    #[test]
    fn a_toggling_at_rest_emits_nothing() {
        let mut q = Quadrature::new();
        let states = rep(&[S01, S11], 10);
        assert!(feed(&mut q, &states).is_empty());
        // ... and a following real detent is still exactly one event.
        assert_eq!(feed(&mut q, &CW_CYCLE), [Cw]);
    }

    #[test]
    fn bounce_after_the_detent_does_not_double_count() {
        let mut q = Quadrature::new();
        let mut states = CW_CYCLE.to_vec();
        states.extend([S10, S11, S10, S11]); // last edge chatters
        assert_eq!(feed(&mut q, &states), [Cw]);
    }

    #[test]
    fn reversal_half_way_emits_nothing() {
        let mut q = Quadrature::new();
        // CW two steps, then back to the detent the way it came.
        assert!(feed(&mut q, &[S01, S00, S01, S11]).is_empty());
        // The decoder is clean afterwards.
        assert_eq!(feed(&mut q, &CCW_CYCLE), [Ccw]);
    }

    #[test]
    fn reversal_then_full_turn_is_one_event() {
        let mut q = Quadrature::new();
        // CW one step, back, then a clean CCW detent.
        let mut states = vec![S01, S11];
        states.extend(CCW_CYCLE);
        assert_eq!(feed(&mut q, &states), [Ccw]);
    }

    #[test]
    fn reversal_three_quarters_through() {
        let mut q = Quadrature::new();
        // CW to 10 (3 transitions), back to 00, 01, 11.
        assert!(feed(&mut q, &[S01, S00, S10, S00, S01, S11]).is_empty());
    }

    #[test]
    fn two_bit_jumps_are_ignored() {
        let mut q = Quadrature::new();
        // 11 -> 00 and 00 -> 11 are two-bit jumps.
        assert!(feed(&mut q, &[S00, S11, S00, S11]).is_empty());
    }

    #[test]
    fn missed_sample_resynchronises_without_a_spurious_event() {
        let mut q = Quadrature::new();
        // CW detent with the 01 sample missed: 11 -> 00 (invalid), 10, 11 gather only +2.
        assert!(feed(&mut q, &[S00, S10, S11]).is_empty());
        // The next clean detent works.
        assert_eq!(feed(&mut q, &CW_CYCLE), [Cw]);
    }

    #[test]
    fn half_turn_with_a_missed_sample_then_snap_back_emits_nothing() {
        let mut q = Quadrature::new();
        assert!(feed(&mut q, &[S01, S00, S11]).is_empty());
        assert!(feed(&mut q, &[S10, S00, S11]).is_empty());
    }

    #[test]
    fn glitch_at_rest_right_after_a_detent_emits_nothing_more() {
        let mut q = Quadrature::new();
        let mut states = CW_CYCLE.to_vec();
        states.extend([S00, S11]); // two-bit glitch straight after the detent
        assert_eq!(feed(&mut q, &states), [Cw]);
    }

    #[test]
    fn spinning_without_ever_sampling_the_detent_does_not_overflow() {
        let mut q = Quadrature::new();
        let got = feed(&mut q, &rep(&[S01, S00, S10], 300));
        assert!(got.is_empty(), "never at 11, so never a detent: {got:?}");
    }

    /// Sample a wheel turning at `v` quarter-steps per scan for `total` quarter-steps.
    /// Returns (events in the right direction, events in the wrong direction, true detents).
    fn sweep(v: f64, cw: bool, total: usize) -> (usize, usize, usize) {
        let cycle = if cw {
            [S11, S01, S00, S10]
        } else {
            [S11, S10, S00, S01]
        };
        let mut q = Quadrature::new();
        let (mut right, mut wrong) = (0, 0);
        let mut n = 0u32;
        loop {
            n += 1;
            let k = (n as f64 * v) as usize;
            if k > total {
                break;
            }
            let (a, b) = cycle[k % 4];
            match q.step(a, b, false) {
                Some(Cw) if cw => right += 1,
                Some(Ccw) if !cw => right += 1,
                Some(_) => wrong += 1,
                None => {}
            }
        }
        (right, wrong, total / 4)
    }

    #[test]
    fn sweep_speed_never_counts_backwards_and_counts_what_it_can() {
        let mut v = 0.5;
        while v < 1.05 {
            for cw in [true, false] {
                let (right, wrong, truth) = sweep(v, cw, 400);
                let curve = std::format!("v={v:.1} cw={cw}: counted {right}/{truth} wrong {wrong}");
                std::eprintln!("{curve}");
                assert_eq!(wrong, 0, "{curve}");
                // Exact: every detent counted once, none extra (the last, partial one excepted).
                assert_eq!(right, truth, "{curve}");
            }
            v += 0.1;
        }
    }

    fn run_sw(q: &mut Quadrature, sw_low: bool, n: usize) -> Vec<EncoderEvent> {
        (0..n).filter_map(|_| q.step(true, true, sw_low)).collect()
    }

    const N: usize = DEBOUNCE_SCANS as usize;

    #[test]
    fn switch_press_once_release_nothing() {
        let mut q = Quadrature::new();
        assert_eq!(run_sw(&mut q, true, N + 10), [Press]);
        assert!(run_sw(&mut q, false, N + 10).is_empty());
    }

    #[test]
    fn switch_press_emits_on_the_debounced_scan() {
        let mut q = Quadrature::new();
        assert!(run_sw(&mut q, true, N - 1).is_empty());
        assert_eq!(run_sw(&mut q, true, 1), [Press]);
    }

    #[test]
    fn short_switch_press_is_ignored() {
        let mut q = Quadrature::new();
        assert!(run_sw(&mut q, true, N - 1).is_empty());
        assert!(run_sw(&mut q, false, N + 2).is_empty());
    }

    #[test]
    fn switch_bounce_is_one_press() {
        let mut q = Quadrature::new();
        let mut got = Vec::new();
        got.extend(run_sw(&mut q, true, N));
        for _ in 0..5 {
            got.extend(run_sw(&mut q, false, N - 1));
            got.extend(run_sw(&mut q, true, N - 1));
        }
        got.extend(run_sw(&mut q, true, 10));
        assert_eq!(got, [Press]);
    }

    #[test]
    fn switch_twice_repeats_after_release() {
        let mut q = Quadrature::new();
        let mut got = Vec::new();
        for _ in 0..2 {
            got.extend(run_sw(&mut q, true, N + 1));
            got.extend(run_sw(&mut q, false, N + 1));
        }
        assert_eq!(got, [Press, Press]);
    }

    #[test]
    fn press_while_rotating_gives_both_events() {
        let mut q = Quadrature::new();
        let mut got = Vec::new();
        // Two CW detents; the switch goes down after the first scan and stays down.
        for (i, &(a, b)) in rep(&CW_CYCLE, 2).iter().enumerate() {
            got.extend(q.step(a, b, i >= 1));
        }
        assert_eq!(got, [Cw, Press, Cw]);
    }

    #[test]
    fn rotation_and_press_on_the_same_scan_are_both_delivered() {
        let mut q = Quadrature::new();
        let mut states = vec![(S01, false)];
        states.extend((0..N - 2).map(|_| (S00, true)));
        states.push((S10, true));
        states.push((S11, true)); // Nth low scan and the detent together
        let mut got = Vec::new();
        for ((a, b), sw) in states {
            got.extend(q.step(a, b, sw));
        }
        got.extend(run_sw(&mut q, true, 3));
        assert_eq!(got, [Cw, Press]);
    }

    // ---- Encoder over embedded-hal pins ----

    struct Levels {
        a: Cell<bool>,
        b: Cell<bool>,
        sw_low: Cell<bool>,
        fail: Cell<bool>,
    }
    #[derive(Debug)]
    struct PinErr;
    impl Error for PinErr {
        fn kind(&self) -> ErrorKind {
            ErrorKind::Other
        }
    }
    struct Pin(Rc<Levels>, u8);
    impl ErrorType for Pin {
        type Error = PinErr;
    }
    impl InputPin for Pin {
        fn is_high(&mut self) -> Result<bool, PinErr> {
            self.is_low().map(|l| !l)
        }
        fn is_low(&mut self) -> Result<bool, PinErr> {
            if self.0.fail.get() {
                return Err(PinErr);
            }
            Ok(match self.1 {
                0 => !self.0.a.get(),
                1 => !self.0.b.get(),
                _ => self.0.sw_low.get(),
            })
        }
    }
    fn rig() -> (Rc<Levels>, Encoder<Pin, Pin, Pin>) {
        let l = Rc::new(Levels {
            a: Cell::new(true),
            b: Cell::new(true),
            sw_low: Cell::new(false),
            fail: Cell::new(false),
        });
        (
            l.clone(),
            Encoder::new(Pin(l.clone(), 0), Pin(l.clone(), 1), Pin(l, 2)),
        )
    }

    #[test]
    fn encoder_over_pins_decodes_a_detent_and_a_press() {
        let (l, mut e) = rig();
        let mut got = Vec::new();
        for (a, b) in CW_CYCLE {
            l.a.set(a);
            l.b.set(b);
            got.extend(e.poll());
        }
        l.sw_low.set(true);
        for _ in 0..N + 2 {
            got.extend(e.poll());
        }
        assert_eq!(got, [Cw, Press]);
    }

    #[test]
    fn encoder_pin_errors_read_as_idle() {
        let (l, mut e) = rig();
        l.fail.set(true);
        l.a.set(false);
        l.sw_low.set(true);
        for _ in 0..N + 5 {
            assert_eq!(e.poll(), None);
        }
    }
}
