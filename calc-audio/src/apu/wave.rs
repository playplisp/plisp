//! The wave voice: 32 4-bit samples, an output level shift, length. Contract: docs/CONTRACTS.md
//! §19.5, §19.6. Owner: T2 (lane A2).
//!
//! Timing: one table step every `2 * (2048 - x)` cycles. A trigger resets the position and the
//! first edge afterwards outputs sample 0 (clean rule 8, S-215). Until that edge the output is 0.

use super::Channel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wave {
    /// Wave RAM, 0x30..=0x3F: 32 samples, high nibble first.
    ram: [u8; 16],
    dac: bool,
    on: bool,
    /// Output level, NR32 bits 5-6: 0 mute, 1 100 %, 2 50 %, 3 25 %.
    level: u8,
    period: u16,
    length: u16,
    length_enable: bool,
    /// Index of the sample last played (0..=31); 31 right after a trigger.
    pos: u8,
    /// The latched sample (0..=15); 0 until the first edge after a trigger.
    sample: u8,
    /// Cycles to the next table step.
    timer: u32,
}

impl Wave {
    pub const fn new() -> Wave {
        Wave {
            ram: [0; 16],
            dac: false,
            on: false,
            level: 0,
            period: 0,
            length: 0,
            length_enable: false,
            pos: 31,
            sample: 0,
            timer: 0,
        }
    }

    /// Write wave RAM byte `i` (0..=15, address 0x30 + i). Always allowed (clean rule 1).
    pub fn write_ram(&mut self, i: u8, v: u8) {
        self.ram[(i & 0x0F) as usize] = v;
    }

    /// Read wave RAM byte `i` (0..=15). Always allowed (clean rule 1).
    pub fn read_ram(&self, i: u8) -> u8 {
        self.ram[(i & 0x0F) as usize]
    }

    fn reload(&self) -> u32 {
        2 * (2048 - u32::from(self.period))
    }

    fn table(&self, pos: u8) -> u8 {
        let b = self.ram[((pos & 31) >> 1) as usize];
        if pos & 1 == 0 { b >> 4 } else { b & 0x0F }
    }
}

impl Default for Wave {
    fn default() -> Self {
        Self::new()
    }
}

impl Channel for Wave {
    fn write(&mut self, reg: u8, value: u8) {
        match reg {
            0 => {
                self.dac = value & 0x80 != 0;
                if !self.dac {
                    self.on = false;
                }
            }
            1 => self.length = 256 - u16::from(value),
            2 => self.level = (value >> 5) & 3,
            3 => self.period = (self.period & 0x700) | u16::from(value),
            4 => {
                self.period = (self.period & 0x0FF) | (u16::from(value & 7) << 8);
                self.length_enable = value & 0x40 != 0;
                if value & 0x80 != 0 {
                    if self.length == 0 {
                        self.length = 256;
                    }
                    self.pos = 31;
                    self.sample = 0;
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

    fn step(&mut self, cycles: u32) {
        if !self.on {
            return;
        }
        let mut left = cycles;
        while left > 0 {
            if left >= self.timer {
                left -= self.timer;
                self.pos = (self.pos + 1) & 31;
                self.sample = self.table(self.pos);
                self.timer = self.reload();
            } else {
                self.timer -= left;
                left = 0;
            }
        }
    }

    fn cycles_to_edge(&self) -> u32 {
        if self.on { self.timer } else { u32::MAX }
    }

    fn digital(&self) -> u8 {
        if !self.on {
            return 0;
        }
        match self.level {
            0 => 0,
            1 => self.sample,
            2 => self.sample >> 1,
            _ => self.sample >> 2,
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

    fn playing(level_reg: u8, period: u16) -> Wave {
        let mut w = Wave::new();
        for i in 0..16u8 {
            // samples 2i and 2i+1 are 2i mod 16 and (2i+1) mod 16
            w.write_ram(i, ((2 * i) & 15) << 4 | ((2 * i + 1) & 15));
        }
        w.write(0, 0x80);
        w.write(2, level_reg);
        w.write(3, (period & 0xFF) as u8);
        w.write(4, 0x80 | (period >> 8) as u8);
        w
    }

    #[test]
    fn wave_ram_round_trips() {
        let mut w = Wave::new();
        for i in 0..16 {
            w.write_ram(i, i * 0x11);
        }
        for i in 0..16 {
            assert_eq!(w.read_ram(i), i * 0x11);
        }
    }

    #[test]
    fn t2_red_wave_plays_its_first_sample() {
        let mut w = Wave::new();
        w.write_ram(0, 0xF0);
        w.write(0, 0x80); // NR30: DAC on
        w.write(2, 0x20); // NR32: level 100 %
        w.write(4, 0x80); // NR34: trigger
        assert!(w.enabled());
        let to = w.cycles_to_edge();
        w.step(to);
        assert_eq!(w.digital(), 0x0F);
    }

    #[test]
    fn table_plays_in_order_at_the_set_period() {
        let x = 2048 - 5; // 10 cycles per step
        let mut w = playing(0x20, x);
        assert_eq!(w.digital(), 0);
        for n in 0..70u32 {
            assert_eq!(w.cycles_to_edge(), 10);
            w.step(9);
            assert_eq!(w.cycles_to_edge(), 1);
            w.step(1);
            assert_eq!(w.digital(), (n & 15) as u8, "sample {n}");
        }
    }

    #[test]
    fn big_step_equals_small_steps() {
        let mut a = playing(0x20, 2000);
        let mut b = a;
        a.step(96 * 7);
        for _ in 0..96 * 7 {
            b.step(1);
        }
        assert_eq!(a, b);
    }

    #[test]
    fn output_levels() {
        for (reg, shift, mute) in [
            (0x00u8, 0, true),
            (0x20, 0, false),
            (0x40, 1, false),
            (0x60, 2, false),
        ] {
            let mut w = playing(reg, 2047);
            for _ in 0..8 {
                let to = w.cycles_to_edge();
                w.step(to);
            }
            // 8 edges played: sample 7 = 7
            let want = if mute { 0 } else { 7 >> shift };
            assert_eq!(w.digital(), want, "NR32 {reg:#x}");
        }
    }

    #[test]
    fn dac_off_blocks_trigger_and_stops_voice() {
        let mut w = Wave::new();
        w.write(4, 0x80);
        assert!(!w.enabled() && !w.dac_on());
        w.write(0, 0x80);
        w.write(4, 0x80);
        assert!(w.enabled());
        w.write(0, 0x00);
        assert!(!w.enabled());
        assert_eq!(w.cycles_to_edge(), u32::MAX);
        assert_eq!(w.digital(), 0);
    }

    #[test]
    fn length_counts_256_minus_v() {
        let mut w = Wave::new();
        w.write(0, 0x80);
        w.write(1, 254); // 2 clocks
        w.write(4, 0xC0);
        w.clock_length();
        assert!(w.enabled());
        w.clock_length();
        assert!(!w.enabled());
    }

    #[test]
    fn length_zero_reloads_256_and_disabled_length_never_stops() {
        let mut w = Wave::new();
        w.write(0, 0x80);
        w.write(4, 0xC0); // length 0 -> 256
        for _ in 0..255 {
            w.clock_length();
        }
        assert!(w.enabled());
        w.clock_length();
        assert!(!w.enabled());
        w.write(1, 0);
        w.write(4, 0x80); // length enable off
        for _ in 0..600 {
            w.clock_length();
        }
        assert!(w.enabled());
    }

    #[test]
    fn retrigger_restarts_at_sample_zero() {
        let mut w = playing(0x20, 2047);
        for _ in 0..5 {
            let to = w.cycles_to_edge();
            w.step(to);
        }
        w.write(4, 0x80 | 7);
        assert_eq!(w.digital(), 0);
        let to = w.cycles_to_edge();
        w.step(to);
        assert_eq!(w.digital(), 0);
        let to = w.cycles_to_edge();
        w.step(to);
        assert_eq!(w.digital(), 1);
    }

    #[test]
    fn disable_keeps_dac() {
        let mut w = playing(0x20, 100);
        w.disable();
        assert!(!w.enabled() && w.dac_on());
    }
}
