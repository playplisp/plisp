//! The noise voice: a 15-bit or 7-bit LFSR, divisor and shift, envelope, length. Contract:
//! docs/CONTRACTS.md §19.5, §19.6. Owner: T2 (lane A2).
//!
//! The LFSR shifts every `16 * r * 2^s` cycles (`r = 0` counts as 0.5); `s >= 14` never clocks.
//! Output is the envelope volume while LFSR bit 0 is 0, else 0.

use super::Channel;

/// `timer` value for "never clocks".
const NEVER: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Noise {
    lfsr: u16,
    dac: bool,
    on: bool,
    length: u8,
    length_enable: bool,
    /// NR42 as written.
    nr42: u8,
    /// NR43 as written.
    nr43: u8,
    volume: u8,
    env_timer: u8,
    /// Envelope pace and direction latched at the last trigger (rule 3).
    env_pace: u8,
    env_up: bool,
    /// Cycles to the next LFSR shift, or `NEVER`.
    timer: u32,
}

impl Noise {
    pub const fn new() -> Noise {
        Noise {
            lfsr: 0,
            dac: false,
            on: false,
            length: 0,
            length_enable: false,
            nr42: 0,
            nr43: 0,
            volume: 0,
            env_timer: 0,
            env_pace: 0,
            env_up: false,
            timer: NEVER,
        }
    }

    /// Cycles per LFSR shift for the current NR43, `NEVER` when `s >= 14`.
    fn reload(&self) -> u32 {
        let s = u32::from(self.nr43 >> 4);
        if s >= 14 {
            return NEVER;
        }
        let r = u32::from(self.nr43 & 7);
        let base = if r == 0 { 8 } else { 16 * r };
        base << s
    }

    fn shift(&mut self) {
        let x = (self.lfsr ^ (self.lfsr >> 1)) & 1;
        self.lfsr >>= 1;
        self.lfsr |= x << 14;
        if self.nr43 & 8 != 0 {
            self.lfsr = (self.lfsr & !(1 << 6)) | (x << 6);
        }
    }
}

impl Default for Noise {
    fn default() -> Self {
        Self::new()
    }
}

impl Channel for Noise {
    fn write(&mut self, reg: u8, value: u8) {
        match reg {
            1 => self.length = 64 - (value & 0x3F),
            2 => {
                self.nr42 = value;
                self.dac = value & 0xF8 != 0;
                if !self.dac {
                    self.on = false;
                }
            }
            3 => {
                self.nr43 = value;
                if self.timer == NEVER {
                    self.timer = self.reload();
                }
            }
            4 => {
                self.length_enable = value & 0x40 != 0;
                if value & 0x80 != 0 {
                    if self.length == 0 {
                        self.length = 64;
                    }
                    self.lfsr = 0x7FFF;
                    self.volume = self.nr42 >> 4;
                    self.env_pace = self.nr42 & 7;
                    self.env_up = self.nr42 & 8 != 0;
                    self.env_timer = self.env_pace;
                    self.timer = self.reload();
                    self.on = self.dac;
                }
            }
            _ => {}
        }
    }

    fn clock_length(&mut self) {
        if self.length_enable && self.length > 0 {
            self.length -= 1;
            if self.length == 0 {
                self.on = false;
            }
        }
    }

    fn clock_envelope(&mut self) {
        let pace = self.env_pace;
        if !self.on || pace == 0 {
            return;
        }
        self.env_timer = self.env_timer.saturating_sub(1);
        if self.env_timer == 0 {
            self.env_timer = pace;
            if self.env_up {
                if self.volume < 15 {
                    self.volume += 1;
                }
            } else if self.volume > 0 {
                self.volume -= 1;
            }
        }
    }

    fn step(&mut self, cycles: u32) {
        if !self.on || self.timer == NEVER {
            return;
        }
        let mut left = cycles;
        while left > 0 {
            if left >= self.timer {
                left -= self.timer;
                self.shift();
                self.timer = self.reload();
                if self.timer == NEVER {
                    break;
                }
            } else {
                self.timer -= left;
                left = 0;
            }
        }
    }

    fn cycles_to_edge(&self) -> u32 {
        if self.on { self.timer } else { NEVER }
    }

    fn digital(&self) -> u8 {
        if self.on && self.lfsr & 1 == 0 {
            self.volume
        } else {
            0
        }
    }

    fn enabled(&self) -> bool {
        self.on
    }

    fn dac_on(&self) -> bool {
        self.dac
    }

    fn disable(&mut self) {
        self.on = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started(nr42: u8, nr43: u8) -> Noise {
        let mut n = Noise::new();
        n.write(2, nr42);
        n.write(3, nr43);
        n.write(4, 0x80);
        n
    }

    /// The reference polynomial: new bit = bit0 ^ bit1, into bit 14 (and bit 6 in 7-bit mode).
    fn reference(mut s: u16, narrow: bool) -> u16 {
        let x = (s & 1) ^ ((s >> 1) & 1);
        s >>= 1;
        s = (s & !(1 << 14)) | (x << 14);
        if narrow {
            s = (s & !(1 << 6)) | (x << 6);
        }
        s
    }

    #[test]
    fn t2_red_trigger_enables_noise() {
        let mut n = Noise::new();
        n.write(2, 0xF0);
        n.write(3, 0x00);
        n.write(4, 0x80);
        assert!(n.enabled());
        let to = n.cycles_to_edge();
        assert!(
            to != u32::MAX && to >= 8 && to.is_multiple_of(8),
            "cycles_to_edge = {to}"
        );
    }

    #[test]
    fn first_64_lfsr_states_both_widths() {
        for narrow in [false, true] {
            let mut n = started(0xF0, if narrow { 0x08 } else { 0x00 });
            let mut want = 0x7FFFu16;
            assert_eq!(n.lfsr, want);
            for i in 0..64 {
                let to = n.cycles_to_edge();
                n.step(to);
                want = reference(want, narrow);
                assert_eq!(n.lfsr, want, "narrow={narrow} state {i}");
                assert_eq!(n.digital(), if want & 1 == 0 { 15 } else { 0 });
            }
        }
    }

    /// States after each shift from 0x7FFF, worked from the polynomial (new bit = bit 0 ^ bit 1
    /// into bit 14; in 7-bit mode also into bit 6), as literals.
    const WIDE: [u16; 20] = [
        0x3FFF, 0x1FFF, 0x0FFF, 0x07FF, 0x03FF, 0x01FF, 0x00FF, 0x007F, 0x003F, 0x001F, 0x000F,
        0x0007, 0x0003, 0x0001, 0x4000, 0x2000, 0x1000, 0x0800, 0x0400, 0x0200,
    ];
    const NARROW: [u16; 20] = [
        0x3FBF, 0x1F9F, 0x0F8F, 0x0787, 0x0383, 0x0181, 0x40C0, 0x2020, 0x1010, 0x0808, 0x0404,
        0x0202, 0x4141, 0x60E0, 0x3030, 0x1818, 0x0C0C, 0x0606, 0x4343, 0x21A1,
    ];

    #[test]
    fn literal_lfsr_states_both_widths() {
        for (narrow, table) in [(false, WIDE), (true, NARROW)] {
            let mut n = started(0xF0, if narrow { 0x08 } else { 0x00 });
            for (i, want) in table.iter().enumerate() {
                let to = n.cycles_to_edge();
                n.step(to);
                assert_eq!(n.lfsr, *want, "narrow={narrow} state {i}");
            }
        }
    }

    #[test]
    fn narrow_mode_repeats_within_127_steps() {
        let mut n = started(0xF0, 0x08);
        let first = n.lfsr;
        let mut seen_again = false;
        for _ in 0..127 {
            let to = n.cycles_to_edge();
            n.step(to);
        }
        // after warm-up the 7-bit sequence has period 127 at most
        let snap = n.lfsr;
        for _ in 0..127 {
            let to = n.cycles_to_edge();
            n.step(to);
        }
        if n.lfsr == snap {
            seen_again = true;
        }
        assert!(seen_again, "{first:#x}");
    }

    #[test]
    fn period_from_divisor_and_shift() {
        for s in 0..16u8 {
            for r in 0..8u8 {
                let n = started(0xF0, (s << 4) | r);
                let want = if s >= 14 {
                    u32::MAX
                } else if r == 0 {
                    8 << s
                } else {
                    (16 * u32::from(r)) << s
                };
                assert_eq!(n.cycles_to_edge(), want, "s={s} r={r}");
            }
        }
    }

    #[test]
    fn s14_never_clocks_and_leaves_lfsr() {
        let mut n = started(0xF0, 0xE0);
        n.step(1_000_000);
        assert_eq!(n.lfsr, 0x7FFF);
        // NR43 write while idle re-arms
        n.write(3, 0x00);
        assert_eq!(n.cycles_to_edge(), 8);
    }

    #[test]
    fn big_step_equals_small_steps() {
        let mut a = started(0xF0, 0x23);
        let mut b = a;
        a.step(16 * 3 * 4 * 50);
        for _ in 0..16 * 3 * 4 * 50 {
            b.step(1);
        }
        assert_eq!(a, b);
    }

    #[test]
    fn envelope_down_up_and_pace_zero() {
        let mut n = started(0x32, 0x00); // volume 3, down, pace 2
        n.clock_envelope();
        assert_eq!(n.volume, 3);
        n.clock_envelope();
        assert_eq!(n.volume, 2);
        for _ in 0..20 {
            n.clock_envelope();
        }
        assert_eq!(n.volume, 0);
        let mut u = started(0xD9, 0x00); // volume 13, up, pace 1
        for _ in 0..10 {
            u.clock_envelope();
        }
        assert_eq!(u.volume, 15);
        let mut z = started(0x80, 0x00); // pace 0: static
        for _ in 0..10 {
            z.clock_envelope();
        }
        assert_eq!(z.volume, 8);
    }

    #[test]
    fn envelope_write_while_playing_waits_for_trigger() {
        // Triggered with volume 8, up, pace 1. Writes that would change the result must not
        // matter until the next trigger.
        let mut n = started(0x89, 0x00);
        n.write(2, 0xF0); // volume 15, pace 0 (no envelope) if it applied at once
        assert_eq!(n.volume, 8);
        for _ in 0..3 {
            n.clock_envelope();
        }
        assert_eq!(n.volume, 11, "latched pace 1, up");
        n.write(2, 0x87); // down, pace 7 if it applied at once
        for _ in 0..3 {
            n.clock_envelope();
        }
        assert_eq!(n.volume, 14, "still up, pace 1");
        n.write(4, 0x80);
        assert_eq!(n.volume, 8, "the trigger applies the written NR42");
        n.clock_envelope();
        assert_eq!(n.volume, 8, "now pace 7, down: nothing for 7 clocks");
        for _ in 0..6 {
            n.clock_envelope();
        }
        assert_eq!(n.volume, 7);
    }

    #[test]
    fn dac_off_stops_and_blocks_trigger() {
        let mut n = started(0xF0, 0);
        n.write(2, 0x07); // bits 3-7 zero
        assert!(!n.enabled() && !n.dac_on());
        n.write(4, 0x80);
        assert!(!n.enabled());
        assert_eq!(n.digital(), 0);
        assert_eq!(n.cycles_to_edge(), u32::MAX);
    }

    #[test]
    fn length_counts_64_minus_v() {
        let mut n = Noise::new();
        n.write(2, 0xF0);
        n.write(1, 62); // 2 clocks
        n.write(4, 0xC0);
        n.clock_length();
        assert!(n.enabled());
        n.clock_length();
        assert!(!n.enabled());
    }

    #[test]
    fn length_zero_reloads_64_and_disabled_length_never_stops() {
        let mut n = Noise::new();
        n.write(2, 0xF0);
        n.write(4, 0xC0);
        for _ in 0..63 {
            n.clock_length();
        }
        assert!(n.enabled());
        n.clock_length();
        assert!(!n.enabled());
        n.write(1, 0);
        n.write(4, 0x80);
        for _ in 0..200 {
            n.clock_length();
        }
        assert!(n.enabled());
    }

    #[test]
    fn disable_keeps_dac_and_retrigger_resets_lfsr() {
        let mut n = started(0xF0, 0);
        n.step(8 * 5);
        n.disable();
        assert!(!n.enabled() && n.dac_on());
        n.write(4, 0x80);
        assert!(n.enabled());
        assert_eq!(n.lfsr, 0x7FFF);
    }
}
