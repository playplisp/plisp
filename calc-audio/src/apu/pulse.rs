//! The pulse voices: pulse 1 (with sweep) and pulse 2. Contract: docs/CONTRACTS.md §19.5, §19.6.
//! Owner: T1 (lane A1).
//!
//! Clean semantics (§19.5): an envelope write while the voice plays waits for the next trigger,
//! except a write that turns the DAC off; no extra length clock on an NRx4 write; no sweep
//! negate lockout; the envelope is latched at the trigger. A trigger keeps the duty position.

use super::Channel;

/// Duty patterns as in Pan Docs, first step in the top bit (read `>> (7 - pos)`): 12.5 %, 25 %, 50 %, 75 %.
const DUTY: [u8; 4] = [0b0000_0001, 0b1000_0001, 0b1000_0111, 0b0111_1110];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pulse {
    with_sweep: bool,
    /// NR10 (pulse 1): bits 4-6 pace, bit 3 negate, bits 0-2 shift.
    nr10: u8,
    duty: u8,
    /// Length counter, 0..=64.
    length: u8,
    len_enable: bool,
    /// NRx2 as written; applied at the next trigger.
    nr2: u8,
    /// Envelope pace and direction latched at the last trigger (clean semantics, rule 3).
    env_pace: u8,
    env_up: bool,
    /// 11-bit period.
    freq: u16,
    enabled: bool,
    dac: bool,
    /// Cycles until the next duty step, 1..=8 192 while enabled.
    timer: u32,
    pos: u8,
    /// Current envelope volume, 0..=15.
    vol: u8,
    env_timer: u8,
    sweep_timer: u8,
    sweep_on: bool,
    shadow: u16,
}

impl Pulse {
    /// `with_sweep`: pulse 1 (NR10 sweep) or pulse 2.
    pub const fn new(with_sweep: bool) -> Pulse {
        Pulse {
            with_sweep,
            nr10: 0,
            duty: 0,
            length: 0,
            len_enable: false,
            nr2: 0,
            env_pace: 0,
            env_up: false,
            freq: 0,
            enabled: false,
            dac: false,
            timer: 0,
            pos: 0,
            vol: 0,
            env_timer: 0,
            sweep_timer: 0,
            sweep_on: false,
            shadow: 0,
        }
    }

    const fn reload(&self) -> u32 {
        4 * (2048 - self.freq as u32)
    }

    /// The next swept period from the shadow register (no clamp: the caller checks > 2047).
    const fn sweep_calc(&self) -> u16 {
        let delta = self.shadow >> (self.nr10 & 7);
        if self.nr10 & 0x08 != 0 {
            self.shadow - delta
        } else {
            self.shadow + delta
        }
    }

    fn trigger(&mut self) {
        self.enabled = self.dac;
        if self.length == 0 {
            self.length = 64;
        }
        self.timer = self.reload();
        self.vol = self.nr2 >> 4;
        self.env_timer = self.nr2 & 7;
        self.env_pace = self.nr2 & 7;
        self.env_up = self.nr2 & 0x08 != 0;
        if self.with_sweep {
            let pace = (self.nr10 >> 4) & 7;
            let shift = self.nr10 & 7;
            self.shadow = self.freq;
            self.sweep_timer = if pace == 0 { 8 } else { pace };
            self.sweep_on = pace != 0 || shift != 0;
            if shift != 0 && self.sweep_calc() > 2047 {
                self.enabled = false;
            }
        }
    }
}

impl Channel for Pulse {
    fn write(&mut self, reg: u8, value: u8) {
        match reg {
            0 if self.with_sweep => self.nr10 = value,
            1 => {
                self.duty = value >> 6;
                self.length = 64 - (value & 0x3F);
            }
            2 => {
                self.nr2 = value;
                self.dac = value & 0xF8 != 0;
                if !self.dac {
                    self.enabled = false;
                }
            }
            3 => self.freq = (self.freq & 0x700) | value as u16,
            4 => {
                self.freq = (self.freq & 0xFF) | ((value as u16 & 7) << 8);
                self.len_enable = value & 0x40 != 0;
                if value & 0x80 != 0 {
                    self.trigger();
                }
            }
            _ => {}
        }
    }

    fn clock_length(&mut self) {
        if self.len_enable && self.length > 0 {
            self.length -= 1;
            if self.length == 0 {
                self.enabled = false;
            }
        }
    }

    fn clock_envelope(&mut self) {
        let pace = self.env_pace;
        if !self.enabled || pace == 0 {
            return;
        }
        self.env_timer = self.env_timer.saturating_sub(1);
        if self.env_timer == 0 {
            self.env_timer = pace;
            if self.env_up {
                if self.vol < 15 {
                    self.vol += 1;
                }
            } else if self.vol > 0 {
                self.vol -= 1;
            }
        }
    }

    fn clock_sweep(&mut self) {
        if !self.with_sweep || !self.enabled {
            return;
        }
        self.sweep_timer = self.sweep_timer.saturating_sub(1);
        if self.sweep_timer != 0 {
            return;
        }
        let pace = (self.nr10 >> 4) & 7;
        self.sweep_timer = if pace == 0 { 8 } else { pace };
        if self.sweep_on && pace != 0 {
            let new = self.sweep_calc();
            if new > 2047 {
                self.enabled = false;
            } else if self.nr10 & 7 != 0 {
                self.freq = new;
                self.shadow = new;
                if self.sweep_calc() > 2047 {
                    self.enabled = false;
                }
            }
        }
    }

    fn step(&mut self, mut cycles: u32) {
        if !self.enabled {
            return;
        }
        while cycles >= self.timer {
            cycles -= self.timer;
            self.pos = (self.pos + 1) & 7;
            self.timer = self.reload();
        }
        self.timer -= cycles;
    }

    fn cycles_to_edge(&self) -> u32 {
        if self.enabled { self.timer } else { u32::MAX }
    }

    fn digital(&self) -> u8 {
        if self.enabled && (DUTY[self.duty as usize & 3] >> (7 - self.pos)) & 1 != 0 {
            self.vol
        } else {
            0
        }
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn dac_on(&self) -> bool {
        self.dac
    }

    fn disable(&mut self) {
        self.enabled = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pulse 2 voice, triggered: NR21 = `nr21`, NR22 = `nr22`, period `x`, optional length enable.
    fn voice(with_sweep: bool, nr21: u8, nr22: u8, x: u16, len_en: bool) -> Pulse {
        let mut p = Pulse::new(with_sweep);
        p.write(1, nr21);
        p.write(2, nr22);
        p.write(3, (x & 0xFF) as u8);
        p.write(
            4,
            0x80 | ((x >> 8) as u8 & 7) | if len_en { 0x40 } else { 0 },
        );
        p
    }

    /// Runs `cycles` cycles, edge to edge. `f(p, n)` is called before each step of `n` cycles.
    fn run(p: &mut Pulse, cycles: u32, mut f: impl FnMut(&Pulse, u32)) {
        let mut left = cycles;
        while left > 0 {
            let n = p.cycles_to_edge().min(left);
            assert!(n > 0);
            f(p, n);
            p.step(n);
            left -= n;
        }
    }

    /// Cycle numbers of the rising edges (digital 0 to non-zero) over `cycles` cycles.
    fn edges(mut p: Pulse, cycles: u32) -> Vec<u32> {
        let mut t = 0u32;
        let mut last = p.digital();
        let mut out = Vec::new();
        let mut left = cycles;
        while left > 0 {
            let n = p.cycles_to_edge().min(left);
            p.step(n);
            t += n;
            left -= n;
            let d = p.digital();
            if last == 0 && d != 0 {
                out.push(t);
            }
            last = d;
        }
        out
    }

    #[test]
    fn t1_red_trigger_enables_pulse_2() {
        let mut p = Pulse::new(false);
        p.write(2, 0xF0); // NR22: volume 15, DAC on
        p.write(4, 0x80); // NR24: trigger
        assert!(p.dac_on() && p.enabled());
        assert!(p.cycles_to_edge() < u32::MAX);
    }

    #[test]
    fn silent_until_triggered() {
        let mut p = Pulse::new(true);
        assert!(!p.enabled() && !p.dac_on() && p.digital() == 0);
        assert_eq!(p.cycles_to_edge(), u32::MAX);
        p.write(2, 0xF0);
        assert!(p.dac_on() && !p.enabled());
        p.step(1000);
        assert_eq!(p.digital(), 0);
    }

    #[test]
    fn period_from_the_11_bit_frequency_by_zero_crossings() {
        for x in [0u16, 1, 1000, 1536, 1999, 2040, 2047] {
            let period = 32 * (2048 - x as u32);
            let cycles = (period * 12).max(200_000);
            let e = edges(voice(false, 0x80, 0xF0, x, false), cycles);
            assert!(e.len() >= 2, "x = {x}: {} edges", e.len());
            for w in e.windows(2) {
                assert_eq!(w[1] - w[0], period, "x = {x}");
            }
            let want = (cycles - e[0]) / period + 1;
            assert_eq!(e.len() as u32, want, "x = {x}");
        }
    }

    #[test]
    fn period_follows_frequency_writes() {
        let mut p = voice(false, 0x80, 0xF0, 1536, false);
        p.write(3, 0x00);
        p.write(4, 0x05); // x = 0x500 = 1280, no trigger
        assert_eq!(p.freq, 1280);
        let e = edges(p, 32 * 768 * 6);
        assert!(e.windows(2).all(|w| w[1] - w[0] == 32 * 768));
    }

    #[test]
    fn four_duty_ratios() {
        // x = 2000: one period is 32 * 48 = 1536 cycles; ten periods.
        let want_high = [1, 2, 4, 6]; // eighths: 12.5 %, 25 %, 50 %, 75 %
        for (duty, eighths) in want_high.iter().enumerate() {
            let mut p = voice(false, (duty as u8) << 6, 0xF0, 2000, false);
            let (mut high, mut total) = (0u32, 0u32);
            run(&mut p, 1536 * 10, |q, n| {
                total += n;
                if q.digital() != 0 {
                    high += n;
                }
            });
            assert_eq!(total, 15_360);
            assert_eq!(high, 15_360 * eighths / 8, "duty {duty}");
        }
    }

    #[test]
    fn output_level_is_the_envelope_volume() {
        let mut p = voice(false, 0xC0, 0x70, 2000, false); // 75 %, volume 7
        let mut seen = [false; 16];
        run(&mut p, 1536, |q, _| seen[q.digital() as usize] = true);
        assert!(seen[0] && seen[7]);
        assert_eq!(seen.iter().filter(|&&s| s).count(), 2);
    }

    #[test]
    fn envelope_down_at_each_pace() {
        for pace in 1u8..=7 {
            let mut p = voice(false, 0x80, 0x80 | pace, 2000, false);
            assert_eq!(p.vol, 8);
            for step in 1..=8u8 {
                for c in 0..pace {
                    assert_eq!(p.vol, 8 - (step - 1), "pace {pace} step {step} clock {c}");
                    p.clock_envelope();
                }
                assert_eq!(p.vol, 8 - step, "pace {pace}");
            }
            for _ in 0..50 {
                p.clock_envelope();
            }
            assert_eq!(p.vol, 0, "stops at 0");
            assert!(p.enabled(), "volume 0 does not disable the voice");
        }
    }

    #[test]
    fn envelope_up_at_each_pace() {
        for pace in 1u8..=7 {
            let mut p = voice(false, 0x80, 0x08 | pace, 2000, false);
            assert_eq!(p.vol, 0);
            for step in 1..=15u8 {
                for _ in 0..pace {
                    p.clock_envelope();
                }
                assert_eq!(p.vol, step, "pace {pace}");
            }
            for _ in 0..50 {
                p.clock_envelope();
            }
            assert_eq!(p.vol, 15, "stops at 15");
        }
    }

    #[test]
    fn envelope_pace_zero_holds_the_volume() {
        let mut p = voice(false, 0x80, 0xA0, 2000, false);
        for _ in 0..100 {
            p.clock_envelope();
        }
        assert_eq!(p.vol, 10);
    }

    #[test]
    fn envelope_write_while_playing_waits_for_the_trigger() {
        let mut p = voice(false, 0x80, 0x82, 2000, false); // vol 8, down, pace 2
        p.write(2, 0x0F); // up, pace 7, volume 0: no zombie mode, nothing changes now
        assert_eq!(p.vol, 8);
        for _ in 0..2 {
            p.clock_envelope();
        }
        assert_eq!(p.vol, 7, "still down at pace 2");
        for _ in 0..4 {
            p.clock_envelope();
        }
        assert_eq!(p.vol, 5, "two more steps at the old pace");
        p.write(2, 0x08); // pace 0 would stop the envelope if it were read live
        for _ in 0..2 {
            p.clock_envelope();
        }
        assert_eq!(p.vol, 4);
        p.write(4, 0x80);
        assert_eq!(p.vol, 0, "the trigger loads the new initial volume");
        for _ in 0..14 {
            p.clock_envelope();
        }
        assert_eq!(p.vol, 0, "pace 0 now: held");
    }

    #[test]
    fn duty_sequence_is_in_pan_docs_order() {
        // Pan Docs, first step first: 00000001, 10000001, 10000111, 01111110.
        let want = [0b0000_0001u8, 0b1000_0001, 0b1000_0111, 0b0111_1110];
        for (duty, bits) in want.iter().enumerate() {
            let mut p = voice(false, (duty as u8) << 6, 0xF0, 2000, false);
            for step in 0..8 {
                let expect = if (bits >> (7 - step)) & 1 != 0 { 15 } else { 0 };
                assert_eq!(p.digital(), expect, "duty {duty} step {step}");
                p.step(p.cycles_to_edge());
            }
        }
    }

    #[test]
    fn trigger_keeps_the_duty_position() {
        let mut p = voice(false, 0x80, 0xF0, 2000, false);
        for _ in 0..3 {
            p.step(p.cycles_to_edge());
        }
        assert_eq!(p.pos, 3);
        p.write(4, 0x87);
        assert_eq!(p.pos, 3);
        assert_eq!(p.cycles_to_edge(), 4 * 48);
    }

    #[test]
    fn dac_off_write_disables_at_once() {
        let mut p = voice(false, 0x80, 0xF3, 2000, false);
        assert!(p.enabled() && p.dac_on());
        p.write(2, 0x07); // bits 3..=7 all 0
        assert!(!p.enabled() && !p.dac_on());
        assert_eq!(p.digital(), 0);
        p.write(4, 0x80);
        assert!(!p.enabled(), "a trigger with the DAC off does nothing");
        p.write(2, 0x08);
        assert!(p.dac_on() && !p.enabled(), "DAC back on does not restart");
    }

    #[test]
    fn length_counter_cuts_off() {
        let mut p = voice(false, 0x80 | 60, 0xF0, 2000, true); // counter 64 - 60 = 4
        for _ in 0..3 {
            p.clock_length();
            assert!(p.enabled());
        }
        p.clock_length();
        assert!(!p.enabled());
        assert_eq!(p.digital(), 0);
        assert_eq!(p.cycles_to_edge(), u32::MAX);
        assert!(p.dac_on(), "the DAC stays on");
    }

    #[test]
    fn length_not_counted_without_the_enable_bit() {
        let mut p = voice(false, 63, 0xF0, 2000, false); // counter 1
        for _ in 0..10 {
            p.clock_length();
        }
        assert!(p.enabled());
    }

    #[test]
    fn trigger_with_length_zero_reloads_64() {
        let mut p = Pulse::new(false);
        p.write(1, 0x3F); // counter 1
        p.write(2, 0xF0);
        p.write(4, 0xC0);
        p.clock_length();
        assert!(!p.enabled());
        p.write(4, 0xC0); // counter is 0: reload 64
        for _ in 0..63 {
            p.clock_length();
            assert!(p.enabled());
        }
        p.clock_length();
        assert!(!p.enabled());
    }

    #[test]
    fn nr_x4_write_does_not_clock_length() {
        let mut p = Pulse::new(false);
        p.write(1, 0x3F); // counter 1
        p.write(2, 0xF0);
        p.write(4, 0x40); // enable length, no trigger: no extra clock
        p.write(4, 0xC0); // trigger with length enabled: no extra clock
        assert!(p.enabled());
    }

    #[test]
    fn sweep_up() {
        let mut p = voice(true, 0x80, 0xF0, 1000, false);
        p.write(0, 0x13); // pace 1, up, shift 3
        p.write(4, 0x80 | (1000 >> 8) as u8);
        p.clock_sweep();
        assert_eq!(p.freq, 1000 + 125);
        p.clock_sweep();
        assert_eq!(p.freq, 1125 + 140);
        assert!(p.enabled());
    }

    #[test]
    fn sweep_pace_two_waits_two_clocks() {
        let mut p = Pulse::new(true);
        p.write(0, 0x23);
        p.write(2, 0xF0);
        p.write(3, 0xE8);
        p.write(4, 0x83); // x = 0x3E8 = 1000
        p.clock_sweep();
        assert_eq!(p.freq, 1000);
        p.clock_sweep();
        assert_eq!(p.freq, 1125);
    }

    #[test]
    fn sweep_down() {
        let mut p = Pulse::new(true);
        p.write(0, 0x1B); // pace 1, down, shift 3
        p.write(2, 0xF0);
        p.write(3, 0xE8);
        p.write(4, 0x83);
        p.clock_sweep();
        assert_eq!(p.freq, 1000 - 125);
        p.clock_sweep();
        assert_eq!(p.freq, 875 - 109);
        assert!(p.enabled());
    }

    #[test]
    fn sweep_overflow_disables_on_a_clock() {
        let mut p = Pulse::new(true);
        p.write(0, 0x11); // pace 1, up, shift 1
        p.write(2, 0xF0);
        p.write(3, 0x08);
        p.write(4, 0x87); // x = 0x708 = 1800: 1800 + 900 > 2047 at the trigger
        assert!(!p.enabled(), "overflow check at the trigger");
        let mut q = Pulse::new(true);
        q.write(0, 0x11);
        q.write(2, 0xF0);
        q.write(3, 0x00);
        q.write(4, 0x84); // x = 1024: 1024 + 512 fits; then 1536 + 768 does not
        assert!(q.enabled());
        q.clock_sweep();
        assert_eq!(q.freq, 1536);
        assert!(!q.enabled(), "the second calculation overflows");
        assert!(q.dac_on());
    }

    #[test]
    fn sweep_with_shift_zero_or_pace_zero_changes_nothing() {
        let mut p = Pulse::new(true);
        p.write(0, 0x10); // pace 1, shift 0
        p.write(2, 0xF0);
        p.write(3, 0xE8);
        p.write(4, 0x83);
        for _ in 0..8 {
            p.clock_sweep();
        }
        assert_eq!(p.freq, 1000);
        p.write(0, 0x03); // pace 0, shift 3
        p.write(4, 0x83);
        for _ in 0..8 {
            p.clock_sweep();
        }
        assert_eq!((p.freq, p.enabled()), (1000, true));
    }

    #[test]
    fn sweep_negate_then_up_has_no_lockout() {
        let mut p = Pulse::new(true);
        p.write(0, 0x1B);
        p.write(2, 0xF0);
        p.write(3, 0xE8);
        p.write(4, 0x83);
        p.clock_sweep(); // a negate calculation was made
        p.write(0, 0x13); // now up
        p.clock_sweep();
        assert!(p.enabled());
        assert_eq!(p.freq, 875 + 109);
    }

    #[test]
    fn pulse_2_has_no_sweep() {
        let mut p = Pulse::new(false);
        p.write(0, 0x11);
        p.write(2, 0xF0);
        p.write(3, 0x08);
        p.write(4, 0x87);
        assert!(p.enabled());
        for _ in 0..10 {
            p.clock_sweep();
        }
        assert_eq!(p.freq, 0x708);
    }

    #[test]
    fn disable_keeps_dac_and_registers() {
        let mut p = voice(true, 0x80, 0xF0, 1000, false);
        p.disable();
        assert!(!p.enabled() && p.dac_on());
        assert_eq!((p.digital(), p.freq), (0, 1000));
        p.write(4, 0x83);
        assert!(p.enabled());
    }
}
