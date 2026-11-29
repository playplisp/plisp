//! The frame sequencer: the 512 Hz clock that drives length, sweep and envelope. Contract:
//! docs/CONTRACTS.md §19.5. Frozen and complete (T0b).
//!
//! One step every 8 192 DMG cycles, steps 0–7 in a loop: length on 0, 2, 4, 6; sweep on 2, 6;
//! envelope on 7. It runs free from `new` (clean semantics: there is no DIV register).

/// DMG cycles per sequencer step (4 194 304 / 512).
pub const CYCLES_PER_STEP: u32 = 8_192;

/// The events of the steps passed in one `FrameSeq::step` call, as bit flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameEvents(pub u8);

impl FrameEvents {
    pub const NONE: FrameEvents = FrameEvents(0);
    pub const LENGTH: FrameEvents = FrameEvents(1 << 0);
    pub const SWEEP: FrameEvents = FrameEvents(1 << 1);
    pub const ENVELOPE: FrameEvents = FrameEvents(1 << 2);

    pub const fn length(self) -> bool {
        self.0 & Self::LENGTH.0 != 0
    }

    pub const fn sweep(self) -> bool {
        self.0 & Self::SWEEP.0 != 0
    }

    pub const fn envelope(self) -> bool {
        self.0 & Self::ENVELOPE.0 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The events of both, as one set.
    pub const fn union(self, other: FrameEvents) -> FrameEvents {
        FrameEvents(self.0 | other.0)
    }

    /// The events that step `n` (0..=7) fires.
    pub const fn of_step(n: u8) -> FrameEvents {
        match n & 7 {
            0 | 4 => Self::LENGTH,
            2 | 6 => Self::LENGTH.union(Self::SWEEP),
            7 => Self::ENVELOPE,
            _ => Self::NONE,
        }
    }
}

impl core::ops::BitOr for FrameEvents {
    type Output = FrameEvents;
    fn bitor(self, rhs: FrameEvents) -> FrameEvents {
        self.union(rhs)
    }
}

impl core::ops::BitOrAssign for FrameEvents {
    fn bitor_assign(&mut self, rhs: FrameEvents) {
        *self = self.union(rhs);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSeq {
    /// The step that fires next, 0..=7.
    next_step: u8,
    /// Cycles until it fires, 1..=CYCLES_PER_STEP.
    remaining: u32,
}

impl Default for FrameSeq {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameSeq {
    /// Step 0 fires after the first 8 192 cycles.
    pub const fn new() -> FrameSeq {
        FrameSeq {
            next_step: 0,
            remaining: CYCLES_PER_STEP,
        }
    }

    /// Cycles until the next step fires, `1..=8 192`.
    pub const fn cycles_to_step(&self) -> u32 {
        self.remaining
    }

    /// The step that fires next, `0..=7`.
    pub const fn next_step(&self) -> u8 {
        self.next_step
    }

    /// Advances `cycles` DMG cycles and returns the events of every step passed, OR-ed. The engine
    /// never passes more than one step per call (it steps to `cycles_to_step` at most), so events
    /// apply in order; a larger `cycles` is still handled.
    pub fn step(&mut self, mut cycles: u32) -> FrameEvents {
        let mut ev = FrameEvents::NONE;
        while cycles >= self.remaining {
            cycles -= self.remaining;
            ev |= FrameEvents::of_step(self.next_step);
            self.next_step = (self.next_step + 1) & 7;
            self.remaining = CYCLES_PER_STEP;
        }
        self.remaining -= cycles;
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_a_full_step_from_step_zero() {
        let f = FrameSeq::new();
        assert_eq!(f.cycles_to_step(), 8_192);
        assert_eq!(f.next_step(), 0);
    }

    #[test]
    fn eight_steps_fire_in_order_with_the_documented_events() {
        let mut f = FrameSeq::new();
        let mut seen = Vec::new();
        for _ in 0..16 {
            let to = f.cycles_to_step();
            assert_eq!(
                f.step(to - 1),
                FrameEvents::NONE,
                "nothing before the boundary"
            );
            assert_eq!(f.cycles_to_step(), 1);
            seen.push(f.step(1));
        }
        let want = [
            FrameEvents::LENGTH,
            FrameEvents::NONE,
            FrameEvents::LENGTH | FrameEvents::SWEEP,
            FrameEvents::NONE,
            FrameEvents::LENGTH,
            FrameEvents::NONE,
            FrameEvents::LENGTH | FrameEvents::SWEEP,
            FrameEvents::ENVELOPE,
        ];
        for (i, e) in seen.iter().enumerate() {
            assert_eq!(*e, want[i % 8], "step {}", i % 8);
        }
    }

    #[test]
    fn rates_per_second() {
        // One second of DMG cycles: 512 steps → length 256 Hz, sweep 128 Hz, envelope 64 Hz.
        let mut f = FrameSeq::new();
        let (mut len, mut sweep, mut env) = (0, 0, 0);
        let mut left = crate::DMG_CLOCK_HZ;
        while left > 0 {
            let n = f.cycles_to_step().min(left);
            let e = f.step(n);
            len += e.length() as u32;
            sweep += e.sweep() as u32;
            env += e.envelope() as u32;
            left -= n;
        }
        assert_eq!((len, sweep, env), (256, 128, 64));
        assert_eq!(
            f.cycles_to_step(),
            8_192,
            "a second is a whole number of steps"
        );
        assert_eq!(f.next_step(), 0);
    }

    #[test]
    fn a_large_step_ors_every_event_passed() {
        let mut f = FrameSeq::new();
        let e = f.step(8 * 8_192);
        assert_eq!(
            e,
            FrameEvents::LENGTH | FrameEvents::SWEEP | FrameEvents::ENVELOPE
        );
        assert_eq!(f.next_step(), 0);
        let mut g = FrameSeq::new();
        g.step(100);
        assert_eq!(g.cycles_to_step(), 8_092);
        assert!(g.step(0).is_empty());
    }
}
