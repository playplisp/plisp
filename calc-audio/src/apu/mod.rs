//! The APU: four DMG voices, the frame sequencer and the register layer. Contract:
//! docs/CONTRACTS.md §19.5, §19.6. The `Channel` trait and the `Apu` signatures are frozen (T0b);
//! the `Apu` bodies are T3's (lane A1); the register routing is in `regs.rs`.

pub mod frame;
pub mod noise;
pub mod pulse;
pub mod regs;
pub mod wave;

use frame::FrameSeq;
use noise::Noise;
use pulse::Pulse;
use regs::Regs;
use wave::Wave;

/// One DMG voice (§19.6). The plan's briefs call it "the `Voice` trait".
pub trait Channel {
    /// A write to register `reg` (0..=4 within NRx0..NRx4); bit 7 of NRx4 triggers.
    fn write(&mut self, reg: u8, value: u8);
    fn clock_length(&mut self);
    /// Wave: none.
    fn clock_envelope(&mut self) {}
    /// Pulse 1 only.
    fn clock_sweep(&mut self) {}
    /// Advance the period timer by `cycles` DMG cycles; `cycles <= cycles_to_edge()`.
    fn step(&mut self, cycles: u32);
    /// Cycles until `digital()` can next change; `u32::MAX` if never.
    fn cycles_to_edge(&self) -> u32;
    /// The digital output, `0..=15`; 0 when disabled.
    fn digital(&self) -> u8;
    /// The NR52 status bit.
    fn enabled(&self) -> bool;
    fn dac_on(&self) -> bool;
    /// Stop now (song note-off); the DAC and the registers are kept.
    fn disable(&mut self);
}

#[derive(Debug, Clone)]
pub struct Apu {
    pulse1: Pulse,
    pulse2: Pulse,
    wave: Wave,
    noise: Noise,
    frame: FrameSeq,
    regs: Regs,
}

impl Default for Apu {
    fn default() -> Self {
        Self::new()
    }
}

impl Apu {
    /// Powered off (NR52 = 0), all registers 0, all voices off.
    pub const fn new() -> Apu {
        Apu {
            pulse1: Pulse::new(true),
            pulse2: Pulse::new(false),
            wave: Wave::new(),
            noise: Noise::new(),
            frame: FrameSeq::new(),
            regs: Regs::new(),
        }
    }

    /// A register write; `addr` is the low byte of `0xFFxx` (§19.5).
    pub fn write(&mut self, addr: u8, value: u8) {
        self.reg_write(addr, value);
    }

    /// A register read: the stored value OR the read-back mask; NR52 per §19.5; 0xFF elsewhere.
    pub fn read(&self, addr: u8) -> u8 {
        self.reg_read(addr)
    }

    /// Advance `cycles` DMG cycles, never past `cycles_to_edge()`; clocks the sequencer too.
    pub fn step(&mut self, cycles: u32) {
        self.pulse1.step(cycles);
        self.pulse2.step(cycles);
        self.wave.step(cycles);
        self.noise.step(cycles);
        let ev = self.frame.step(cycles);
        if ev.is_empty() {
            return;
        }
        if ev.length() {
            self.pulse1.clock_length();
            self.pulse2.clock_length();
            self.wave.clock_length();
            self.noise.clock_length();
        }
        if ev.sweep() {
            self.pulse1.clock_sweep();
        }
        if ev.envelope() {
            self.pulse1.clock_envelope();
            self.pulse2.clock_envelope();
            self.noise.clock_envelope();
        }
    }

    /// The minimum over the four voices and `FrameSeq::cycles_to_step`; never 0.
    pub fn cycles_to_edge(&self) -> u32 {
        self.frame
            .cycles_to_step()
            .min(self.pulse1.cycles_to_edge())
            .min(self.pulse2.cycles_to_edge())
            .min(self.wave.cycles_to_edge())
            .min(self.noise.cycles_to_edge())
            .max(1)
    }

    /// Per side: the sum of the routed voices (NR51) × (NR50 level + 1) × 64. 0..=61 440.
    pub fn sample(&self) -> (i32, i32) {
        if !self.regs.powered() {
            return (0, 0);
        }
        let v = [
            Self::level(&self.pulse1),
            Self::level(&self.pulse2),
            Self::level(&self.wave),
            Self::level(&self.noise),
        ];
        let (nr50, nr51) = (self.regs.nr50(), self.regs.nr51());
        let (mut l, mut r) = (0i32, 0i32);
        for (i, d) in v.iter().enumerate() {
            if nr51 & (0x10 << i) != 0 {
                l += d;
            }
            if nr51 & (1 << i) != 0 {
                r += d;
            }
        }
        let lv = i32::from((nr50 >> 4) & 7) + 1;
        let rv = i32::from(nr50 & 7) + 1;
        (l * lv * 64, r * rv * 64)
    }

    /// Clean rule 6 (CADR-0067): `2d` (0..=30) while the voice plays on a live DAC, else 0. A
    /// silent voice (digital 0, stopped, DAC off) gives 0, so starting or stopping it is no step.
    /// While a voice plays this differs from the DMG's centred `2d - 15` only by a constant, which
    /// the output high-pass removes (§19.7).
    fn level(c: &impl Channel) -> i32 {
        if c.enabled() && c.dac_on() {
            2 * i32::from(c.digital())
        } else {
            0
        }
    }

    /// Stop voice `voice` (0..=3: pulse 1, pulse 2, wave, noise) with `Channel::disable`.
    pub fn stop_voice(&mut self, voice: u8) {
        match voice {
            0 => self.pulse1.disable(),
            1 => self.pulse2.disable(),
            2 => self.wave.disable(),
            3 => self.noise.disable(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Apu {
        let mut a = Apu::new();
        a.write(0x26, 0x80);
        a
    }

    /// Wave voice playing a constant 15 at 100 %.
    fn wave_loud(a: &mut Apu) {
        for i in 0..16 {
            a.write(0x30 + i, 0xFF);
        }
        a.write(0x1A, 0x80);
        a.write(0x1C, 0x20);
        a.write(0x1E, 0x80);
        let to = a.cycles_to_edge();
        a.step(to);
    }

    /// Steps edge to edge until the sample is non-zero on either side (bounded).
    fn run_until_sound(a: &mut Apu) {
        for _ in 0..2000 {
            let (l, r) = a.sample();
            if l > 0 || r > 0 {
                return;
            }
            let to = a.cycles_to_edge();
            a.step(to);
        }
        panic!("no sound");
    }

    #[test]
    fn silent_and_steps_the_sequencer() {
        let mut a = Apu::new();
        assert_eq!(a.sample(), (0, 0));
        let to = a.cycles_to_edge();
        assert!(to >= 1);
        a.step(to);
        assert_eq!(a.sample(), (0, 0));
    }

    #[test]
    fn nr52_power_on_reads_back_0xf0() {
        let mut a = Apu::new();
        assert_eq!(a.read(0x26), 0x70);
        a.write(0x26, 0x80);
        assert_eq!(a.read(0x26), 0xF0);
        assert_eq!(a.read(0x10), 0x80, "NR10 reads back with its OR mask");
    }

    const MASKS: [(u8, u8); 23] = [
        (0x10, 0x80),
        (0x11, 0x3F),
        (0x12, 0x00),
        (0x13, 0xFF),
        (0x14, 0xBF),
        (0x15, 0xFF),
        (0x16, 0x3F),
        (0x17, 0x00),
        (0x18, 0xFF),
        (0x19, 0xBF),
        (0x1A, 0x7F),
        (0x1B, 0xFF),
        (0x1C, 0x9F),
        (0x1D, 0xFF),
        (0x1E, 0xBF),
        (0x1F, 0xFF),
        (0x20, 0xFF),
        (0x21, 0x00),
        (0x22, 0x00),
        (0x23, 0xBF),
        (0x24, 0x00),
        (0x25, 0x00),
        (0x26, 0x70),
    ];

    #[test]
    fn every_register_reads_back_value_or_mask() {
        for v in [0x00u8, 0x5A, 0xFF, 0x7F] {
            for (addr, mask) in MASKS {
                if addr == 0x26 || addr == 0x15 || addr == 0x1F {
                    continue;
                }
                let mut a = on();
                a.write(addr, v);
                assert_eq!(a.read(addr), v | mask, "addr {addr:#04x} value {v:#04x}");
            }
        }
        let a = on();
        for addr in [0x15u8, 0x1F, 0x27, 0x2F, 0x40, 0x00, 0xFF] {
            assert_eq!(a.read(addr), 0xFF, "unmapped {addr:#04x}");
        }
        let mut a = on();
        a.write(0x15, 0x55);
        a.write(0x1F, 0x55);
        a.write(0x27, 0x55);
        assert_eq!(a.read(0x15), 0xFF);
        assert_eq!(a.read(0x27), 0xFF);
    }

    #[test]
    fn nr52_only_bit_7_is_writable_and_status_is_exact() {
        let mut a = Apu::new();
        a.write(0x26, 0xFF);
        assert_eq!(a.read(0x26), 0xF0);
        a.write(0x26, 0x0F);
        assert_eq!(a.read(0x26), 0x70);
        let mut a = on();
        a.write(0x17, 0xF0);
        a.write(0x19, 0x80);
        assert_eq!(a.read(0x26), 0xF2);
        wave_loud(&mut a);
        assert_eq!(a.read(0x26), 0xF6);
        a.write(0x21, 0xF0);
        a.write(0x23, 0x80);
        a.write(0x12, 0xF0);
        a.write(0x14, 0x80);
        assert_eq!(a.read(0x26), 0xFF);
        a.write(0x17, 0x00); // DAC off disables at once
        assert_eq!(a.read(0x26), 0xFD);
        a.write(0x1A, 0x00);
        assert_eq!(a.read(0x26), 0xF9);
        a.write(0x21, 0x00);
        assert_eq!(a.read(0x26), 0xF1);
        a.write(0x12, 0x07);
        assert_eq!(
            a.read(0x26),
            0xF0,
            "a DAC-off write disables pulse 1 at once"
        );
    }

    #[test]
    fn trigger_restarts_a_voice() {
        let mut a = on();
        a.write(0x25, 0x11);
        a.write(0x24, 0x77);
        a.write(0x16, 0x3F); // length 1
        a.write(0x17, 0xF0);
        a.write(0x19, 0xC0); // trigger, length enable
        assert_eq!(a.read(0x26) & 2, 2);
        let mut guard = 0;
        while a.read(0x26) & 2 != 0 {
            let to = a.cycles_to_edge();
            a.step(to);
            guard += 1;
            assert!(guard < 100);
        }
        a.write(0x16, 0x3F);
        a.write(0x19, 0xC0);
        assert_eq!(a.read(0x26) & 2, 2, "a trigger restarts the voice");
    }

    #[test]
    fn stop_voice_silences_one_voice_and_keeps_its_dac() {
        let mut a = on();
        for (nr2, nr4) in [(0x12u8, 0x14u8), (0x17, 0x19), (0x21, 0x23)] {
            a.write(nr2, 0xF0);
            a.write(nr4, 0x80);
        }
        wave_loud(&mut a);
        assert_eq!(a.read(0x26) & 0x0F, 0x0F);
        a.stop_voice(2);
        assert_eq!(a.read(0x26) & 0x0F, 0x0B);
        assert!(a.wave.dac_on());
        a.stop_voice(0);
        a.stop_voice(1);
        a.stop_voice(3);
        assert_eq!(a.read(0x26) & 0x0F, 0);
        assert!(a.pulse1.dac_on() && a.pulse2.dac_on() && a.noise.dac_on());
        assert_eq!(a.read(0x12), 0xF0, "registers kept");
        a.stop_voice(9); // out of range: ignored
    }

    #[test]
    fn nr51_routes_each_voice_left_right_or_both() {
        let mut a = on();
        a.write(0x24, 0x77);
        wave_loud(&mut a);
        let full = 30 * 8 * 64;
        a.write(0x25, 0x00);
        assert_eq!(a.sample(), (0, 0));
        a.write(0x25, 0x04);
        assert_eq!(a.sample(), (0, full));
        a.write(0x25, 0x40);
        assert_eq!(a.sample(), (full, 0));
        a.write(0x25, 0x44);
        assert_eq!(a.sample(), (full, full));
        a.write(0x25, 0xBB); // every other voice, silent
        assert_eq!(a.sample(), (0, 0));
        // each other voice on its own bit pair
        let mut b = on();
        b.write(0x24, 0x77);
        b.write(0x12, 0xF0);
        b.write(0x14, 0x80);
        b.write(0x25, 0x10);
        run_until_sound(&mut b);
        assert!(b.sample().0 > 0 && b.sample().1 == 0);
        b.write(0x25, 0x01);
        assert!(b.sample().1 > 0 && b.sample().0 == 0);
        let mut c = on();
        c.write(0x24, 0x77);
        c.write(0x17, 0xF0);
        c.write(0x19, 0x80);
        c.write(0x25, 0x20);
        run_until_sound(&mut c);
        assert!(c.sample().0 > 0 && c.sample().1 == 0);
        let mut d = on();
        d.write(0x24, 0x77);
        d.write(0x21, 0xF0);
        d.write(0x23, 0x80);
        d.write(0x25, 0x08);
        run_until_sound(&mut d);
        assert!(d.sample().1 > 0 && d.sample().0 == 0);
    }

    #[test]
    fn nr50_master_levels_scale_each_side() {
        let mut a = on();
        wave_loud(&mut a);
        a.write(0x25, 0x44);
        a.write(0x24, 0x00);
        assert_eq!(a.sample(), (30 * 64, 30 * 64));
        a.write(0x24, 0x30);
        assert_eq!(a.sample(), (30 * 4 * 64, 30 * 64));
        a.write(0x24, 0x07);
        assert_eq!(a.sample(), (30 * 64, 30 * 8 * 64));
        a.write(0x24, 0xFF); // VIN bits stored, ignored
        assert_eq!(a.sample(), (30 * 8 * 64, 30 * 8 * 64));
    }

    #[test]
    fn a_voice_with_zero_digital_gives_zero() {
        // Rule 6 (CADR-0067): wave RAM all 0, the DAC is on, the voice plays, digital 0 -> 0
        let mut a = on();
        a.write(0x24, 0x77);
        a.write(0x25, 0x44);
        a.write(0x1A, 0x80);
        a.write(0x1C, 0x20);
        a.write(0x1E, 0x80);
        assert_eq!(a.read(0x26) & 4, 4, "the wave voice plays");
        for _ in 0..200 {
            assert_eq!(a.sample(), (0, 0));
            let to = a.cycles_to_edge();
            a.step(to);
        }
    }

    #[test]
    fn the_level_is_2d_and_monotonic() {
        // Rule 6 (CADR-0067): digital d -> 2d, so d = 0 -> 0 and every step up is +2.
        for v in 0u8..=15 {
            let mut a = on();
            a.write(0x24, 0x00);
            a.write(0x25, 0x44);
            for i in 0..16 {
                a.write(0x30 + i, v * 0x11);
            }
            a.write(0x1A, 0x80);
            a.write(0x1C, 0x20);
            a.write(0x1E, 0x80);
            let to = a.cycles_to_edge();
            a.step(to);
            let want = 2 * i32::from(v) * 64;
            assert_eq!(a.sample(), (want, want), "d = {v}");
        }
    }

    #[test]
    fn nr52_off_silences_and_clears() {
        let mut a = on();
        wave_loud(&mut a);
        a.write(0x25, 0xFF);
        a.write(0x24, 0x77);
        a.write(0x12, 0xF3);
        a.write(0x26, 0x00);
        assert_eq!(a.sample(), (0, 0));
        assert_eq!(a.read(0x26), 0x70);
        for (addr, mask) in MASKS {
            assert_eq!(a.read(addr), mask, "cleared {addr:#04x}");
        }
        assert_eq!(a.read(0x35), 0xFF, "wave RAM is kept");
        assert!(!a.wave.dac_on());
        assert_eq!(a.cycles_to_edge(), a.frame.cycles_to_step());
        a.write(0x26, 0x80);
        assert_eq!(a.read(0x12), 0x00);
        assert_eq!(a.read(0x26), 0xF0);
    }

    #[test]
    fn writes_are_ignored_while_off_except_nr52_and_wave_ram() {
        let mut a = Apu::new();
        for (addr, _) in MASKS {
            if addr != 0x26 {
                a.write(addr, 0xFF);
            }
        }
        a.write(0x11, 0x3F);
        for (addr, mask) in MASKS {
            assert_eq!(a.read(addr), mask, "{addr:#04x}");
        }
        for i in 0..16 {
            a.write(0x30 + i, i * 0x11);
        }
        for i in 0..16 {
            assert_eq!(a.read(0x30 + i), i * 0x11);
        }
        a.write(0x26, 0x80);
        assert_eq!(a.read(0x12), 0x00, "the ignored write left nothing behind");
        assert_eq!(a.read(0x26) & 0x0F, 0, "no trigger got through");
    }

    #[test]
    fn wave_ram_is_readable_and_writable_while_the_wave_plays() {
        let mut a = on();
        wave_loud(&mut a);
        a.write(0x30, 0x12);
        assert_eq!(a.read(0x30), 0x12);
        assert_eq!(a.read(0x3F), 0xFF);
        assert_eq!(a.read(0x26) & 4, 4);
    }

    #[test]
    fn envelope_writes_while_playing_change_nothing_until_retrigger() {
        let mut a = on();
        a.write(0x24, 0x00);
        a.write(0x25, 0x11);
        a.write(0x17, 0x80); // volume 8
        a.write(0x19, 0x80);
        a.write(0x17, 0xF0); // while playing
        a.write(0x25, 0x22);
        run_until_sound(&mut a);
        assert_eq!(a.sample().1, 2 * 8 * 64); // rule 6: 2d
        a.write(0x19, 0x80);
        run_until_sound(&mut a);
        assert_eq!(a.sample().1, 2 * 15 * 64);
    }

    /// Steps one cycle at a time, recording `(sample, NR52)` after each.
    fn busy() -> Apu {
        let mut a = on();
        a.write(0x24, 0x77);
        a.write(0x25, 0xFF);
        a.write(0x10, 0x11); // sweep
        a.write(0x11, 0x80 | 60); // length 4
        a.write(0x12, 0xF1);
        a.write(0x13, 0x00);
        a.write(0x14, 0xC7);
        a.write(0x16, 0x40 | 62);
        a.write(0x17, 0xA2);
        a.write(0x18, 0x20);
        a.write(0x19, 0xC6);
        for i in 0..16 {
            a.write(0x30 + i, (i * 0x11) ^ 0x35);
        }
        a.write(0x1A, 0x80);
        a.write(0x1B, 250);
        a.write(0x1C, 0x20);
        a.write(0x1D, 0xF0);
        a.write(0x1E, 0xC7);
        a.write(0x20, 62);
        a.write(0x21, 0xF1);
        a.write(0x22, 0x23);
        a.write(0x23, 0xC0);
        a
    }

    #[test]
    fn cycles_to_edge_never_skips_an_edge() {
        const N: usize = 140_000; // 17 frame-sequencer steps and many voice edges
        let mut reference = busy();
        let mut per_cycle = Vec::with_capacity(N + 1);
        per_cycle.push((reference.sample(), reference.read(0x26)));
        for _ in 0..N {
            reference.step(1);
            per_cycle.push((reference.sample(), reference.read(0x26)));
        }
        let mut a = busy();
        let mut t = 0usize;
        let mut edges = 0;
        while t < N {
            let to = a.cycles_to_edge();
            assert!(to >= 1);
            let n = (to as usize).min(N - t);
            let before = (a.sample(), a.read(0x26));
            assert_eq!(before, per_cycle[t], "state at cycle {t}");
            for (u, got) in per_cycle.iter().enumerate().skip(t).take(n) {
                assert_eq!(*got, before, "changed inside a step at {u} (edge in {to})");
            }
            a.step(n as u32);
            t += n;
            edges += 1;
        }
        assert_eq!((a.sample(), a.read(0x26)), per_cycle[N]);
        assert!(edges > 100);
        let frame_only = {
            let mut f = Apu::new();
            f.write(0x26, 0x80);
            f.cycles_to_edge()
        };
        assert_eq!(frame_only, 8192);
    }
}
