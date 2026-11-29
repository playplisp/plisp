//! The mixer: three buses with Q15 gains, the master gain, the output path's high-pass and the soft
//! limiter. Contract: docs/CONTRACTS.md §19.7. Owner: T4 (lane A3). Integer only.
//!
//! Order per side (§19.7): bus gains, sum, master, then the output path's high-pass, then the
//! limiter. The limiter is linear to 24 576, then `knee + 8191 * e / (e + 8192)` for the excess
//! `e` (slope 1 at the knee, never reaches 32 767). The high-pass is `y = a * (y + x - x')` with
//! `a = fs / (fs + 2 pi fc)` in Q30 and the state kept in Q16, so a DC input decays to 0.

use crate::cmd::{Bus, Output};
use crate::{RATE_MAX, RATE_MIN};

const KNEE: i64 = 24_576;
/// Speaker high-pass corner, Hz.
const SPEAKER_HZ: u64 = 300;
/// Headphone DC blocker corner, Hz.
const DC_HZ: u64 = 10;

/// One-pole high-pass state for one signal path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HighPass {
    x_prev: i64,
    /// Output in Q16.
    y: i64,
}

impl HighPass {
    const fn new() -> HighPass {
        HighPass { x_prev: 0, y: 0 }
    }

    /// `a` is Q30. Returns the output in integer units.
    fn step(&mut self, a: i64, x: i64) -> i64 {
        // a = 1 - b with b small, so `v * b` fits i64 where `v * a` would not.
        let v = self.y + ((x - self.x_prev) << 16);
        self.y = v - ((v * ((1 << 30) - a)) >> 30);
        self.x_prev = x;
        (self.y + 0x8000) >> 16
    }
}

/// `fs / (fs + 2 pi fc)` in Q30 (2 pi = 6.283).
const fn coeff(rate_hz: u32, corner_hz: u64) -> i64 {
    let rate = if rate_hz < RATE_MIN {
        RATE_MIN
    } else if rate_hz > RATE_MAX {
        RATE_MAX
    } else {
        rate_hz
    };
    let fs = rate as u64 * 1000;
    ((fs << 30) / (fs + 6283 * corner_hz)) as i64
}

/// The soft limiter: linear to the knee, then a compressing curve below i16 full scale.
fn limit(x: i64) -> i16 {
    let m = x.abs();
    let o = if m <= KNEE {
        m
    } else {
        let e = m - KNEE;
        KNEE + 8191 * e / (e + 8192)
    };
    (if x < 0 { -o } else { o }) as i16
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mixer {
    gains: [u16; 3],
    master: u16,
    output: Output,
    a_speaker: i64,
    a_dc: i64,
    hp: [HighPass; 2],
}

impl Mixer {
    /// All gains 0x8000, master 0x8000, `Speaker`. Filter coefficients are computed here.
    pub const fn new(rate_hz: u32) -> Mixer {
        Mixer {
            gains: [0x8000; 3],
            master: 0x8000,
            output: Output::Speaker,
            a_speaker: coeff(rate_hz, SPEAKER_HZ),
            a_dc: coeff(rate_hz, DC_HZ),
            hp: [HighPass::new(); 2],
        }
    }

    /// Q15, clamped to 0x8000.
    pub fn set_gain(&mut self, bus: Bus, q15: u16) {
        let i = match bus {
            Bus::Chip => 0,
            Bus::Pcm => 1,
            Bus::System => 2,
        };
        self.gains[i] = q15.min(0x8000);
    }

    /// Q15, clamped to 0x8000.
    pub fn set_master(&mut self, q15: u16) {
        self.master = q15.min(0x8000);
    }

    /// Switching the output clears the filter state.
    pub fn set_output(&mut self, o: Output) {
        if o != self.output {
            self.hp = [HighPass::new(); 2];
        }
        self.output = o;
    }

    fn side(&self, chip: i32, pcm: i32, system: i32) -> i64 {
        let g = |v: i32, i: usize| (v as i64 * self.gains[i] as i64) >> 15;
        let sum = g(chip, 0) + g(pcm, 1) + g(system, 2);
        (sum * self.master as i64) >> 15
    }

    /// One output frame. Inputs: chip 0..=61 440, PCM −65 536..=65 024, system ±16 384 (§19.7).
    pub fn mix(&mut self, chip: (i32, i32), pcm: (i32, i32), system: i32) -> (i16, i16) {
        let l = self.side(chip.0, pcm.0, system);
        let r = self.side(chip.1, pcm.1, system);
        match self.output {
            Output::Speaker => {
                let a = self.a_speaker;
                let y = limit(self.hp[0].step(a, (l + r) >> 1));
                (y, y)
            }
            Output::Headphones => {
                let a = self.a_dc;
                let yl = self.hp[0].step(a, l);
                let yr = self.hp[1].step(a, r);
                (limit(yl), limit(yr))
            }
        }
    }
}

/// 32 768 * 10^(-i/10), i = 0..=20: 2 dB steps, 0 to -40 dB.
const DB_TABLE: [i32; 21] = [
    32768, 26029, 20675, 16423, 13045, 10362, 8231, 6538, 5193, 4125, 3277, 2603, 2068, 1642, 1305,
    1036, 823, 654, 519, 413, 328,
];

/// A volume control position to a Q15 gain: 0 = 0 (mute); 1..=1000 = −40 dB..0 dB, dB-linear.
/// A 21-point table at 2 dB steps with linear interpolation between (error under 0.07 dB).
/// Hosts never test the curve (§19.7).
pub fn slider_to_q15(permille: u16) -> u16 {
    if permille == 0 {
        return 0;
    }
    let p = permille.min(1000) as usize;
    // Distance below 0 dB in thousandths of a decade: 2000 = -40 dB.
    let d = (1000 - p) * 2;
    let i = d / 100;
    let f = (d % 100) as i32;
    let (a, b) = (DB_TABLE[i], DB_TABLE[i + 1]);
    (a + (b - a) * f / 100) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    // The chip bus is 0..=61 440 (§19.5 rule 6, CADR-0067); -30 720 stays as a harder low end.
    const FULL: ((i32, i32), (i32, i32), i32) = ((61_440, 61_440), (65_024, 65_024), 16_384);
    const NEG: ((i32, i32), (i32, i32), i32) = ((-30_720, -30_720), (-65_536, -65_536), -16_384);

    fn run(m: &mut Mixer, n: usize, c: (i32, i32)) -> (i16, i16) {
        let mut o = (0, 0);
        for _ in 0..n {
            o = m.mix(c, (0, 0), 0);
        }
        o
    }

    #[test]
    fn slider_ends() {
        assert_eq!(slider_to_q15(0), 0);
        assert_eq!(slider_to_q15(1000), 0x8000);
        assert!(slider_to_q15(1) >= 320 && slider_to_q15(1) <= 340);
        let mut prev = 0;
        for p in 1..=1000 {
            let g = slider_to_q15(p);
            assert!(g >= prev);
            prev = g;
        }
    }

    #[test]
    fn t4_red_unity_gain_passes_a_quiet_signal() {
        let mut m = Mixer::new(44_100);
        m.set_output(Output::Headphones);
        // Let the DC blocker settle on a constant, then step: the step passes at unity.
        for _ in 0..10 {
            m.mix((0, 0), (0, 0), 0);
        }
        let (l, r) = m.mix((1000, -1000), (0, 0), 0);
        assert!((l as i32 - 1000).abs() < 10 && (r as i32 + 1000).abs() < 10);
    }

    #[test]
    fn limiter_linear_below_knee_and_in_range() {
        for x in [-24_576i64, -100, 0, 7, 24_576] {
            assert_eq!(limit(x) as i64, x);
        }
        let mut prev = 0;
        for x in (24_576..300_000i64).step_by(7) {
            let y = limit(x);
            assert!(y >= prev && y > 0);
            prev = y;
            assert_eq!(limit(-x), -y);
        }
        assert!(limit(i32::MAX as i64) < i16::MAX);
        assert!(limit(i32::MIN as i64) > i16::MIN);
    }

    #[test]
    fn four_voices_plus_full_pcm_stay_in_i16() {
        for hp in [Output::Speaker, Output::Headphones] {
            let mut m = Mixer::new(48_000);
            m.set_output(hp);
            for k in 0..400 {
                let (c, p, s) = if (k / 50) % 2 == 0 { FULL } else { NEG };
                let (l, r) = m.mix(c, p, s);
                assert!(l > i16::MIN && r > i16::MIN);
            }
        }
    }

    #[test]
    fn master_zero_is_silence() {
        for hp in [Output::Speaker, Output::Headphones] {
            let mut m = Mixer::new(44_100);
            m.set_output(hp);
            m.set_master(0);
            for _ in 0..100 {
                assert_eq!(m.mix(FULL.0, FULL.1, FULL.2), (0, 0));
            }
        }
    }

    #[test]
    fn bus_gain_zero_mutes_that_bus() {
        let mut m = Mixer::new(44_100);
        m.set_output(Output::Headphones);
        m.set_gain(Bus::Chip, 0);
        m.set_gain(Bus::Pcm, 0);
        m.set_gain(Bus::System, 0);
        assert_eq!(m.mix(FULL.0, FULL.1, FULL.2), (0, 0));
        m.set_gain(Bus::System, 0x8000);
        let (l, _) = m.mix((0, 0), (0, 0), 16_384);
        assert!(l > 16_000);
    }

    #[test]
    fn mono_fold_is_the_mean() {
        let mut a = Mixer::new(44_100);
        let mut b = Mixer::new(44_100);
        for _ in 0..50 {
            let (l, r) = a.mix((1000, 3000), (0, 0), 0);
            assert_eq!(l, r);
            assert_eq!((l, r), b.mix((2000, 2000), (0, 0), 0));
        }
    }

    #[test]
    fn full_scale_buses_at_unity_never_wrap() {
        for rate in [44_100, 48_000] {
            for hp in [Output::Speaker, Output::Headphones] {
                let mut m = Mixer::new(rate);
                m.set_output(hp);
                // Sum 142 848 at unity: the first frame is limited, positive and not wrapped.
                let (l, _) = m.mix(FULL.0, FULL.1, FULL.2);
                assert!(l > 30_000, "{l}");
                // Alternating extremes give the largest high-pass overshoot.
                for k in 0..200 {
                    let (c, p, s) = if k % 2 == 0 { NEG } else { FULL };
                    let (l, r) = m.mix(c, p, s);
                    assert!(l > i16::MIN && r > i16::MIN);
                }
            }
        }
    }

    #[test]
    fn out_of_range_rates_are_clamped_and_never_overflow() {
        for rate in [0, 1, u32::MAX] {
            for hp in [Output::Speaker, Output::Headphones] {
                let mut m = Mixer::new(rate);
                m.set_output(hp);
                for k in 0..50 {
                    let (c, p, s) = if k % 2 == 0 { NEG } else { FULL };
                    let (l, r) = m.mix(c, p, s);
                    assert!(l > i16::MIN && r > i16::MIN);
                }
            }
        }
    }

    #[test]
    fn high_pass_cuts_dc_on_both_outputs() {
        for rate in [44_100u32, 48_000] {
            // Headphones, 10 Hz corner: tau 16 ms; 400 ms is 25 tau.
            let mut m = Mixer::new(rate);
            m.set_output(Output::Headphones);
            let (l, r) = run(&mut m, (rate as usize) * 2 / 5, (10_000, -10_000));
            assert!(l.abs() <= 2 && r.abs() <= 2, "hp {l} {r}");
            // Speaker, 300 Hz corner: tau 0.5 ms; 20 ms is 40 tau.
            let mut m = Mixer::new(rate);
            let (l, r) = run(&mut m, (rate as usize) / 50, (10_000, 10_000));
            assert!(l.abs() <= 2 && r.abs() <= 2, "spk {l} {r}");
        }
    }

    /// 1 kHz sine by an integer resonator; returns (input power, output power) over the tail.
    fn tone_power(rate: u32, out: Output) -> (i64, i64) {
        let (c2, s1): (i64, i64) = if rate == 44_100 {
            (16_217, 2_840)
        } else {
            (16_244, 2_611)
        };
        let mut m = Mixer::new(rate);
        m.set_output(out);
        let (mut s_prev, mut s) = (0i64, s1);
        let (mut pin, mut pout) = (0i64, 0i64);
        for n in 0..8000 {
            let x = s as i32;
            let (y, _) = m.mix((x, x), (0, 0), 0);
            if n >= 4000 {
                pin += (x as i64) * (x as i64) / 16;
                pout += (y as i64) * (y as i64) / 16;
            }
            let next = ((2 * c2 * s) >> 14) - s_prev;
            s_prev = s;
            s = next;
        }
        (pin, pout)
    }

    #[test]
    fn one_khz_passes_within_1_db_on_both_outputs() {
        for rate in [44_100u32, 48_000] {
            for out in [Output::Speaker, Output::Headphones] {
                let (pin, pout) = tone_power(rate, out);
                assert!(pin > 1_000_000);
                assert!(pout * 10_000 >= pin * 7_943, "{rate} {out:?} {pin} {pout}");
                assert!(pout * 10_000 <= pin * 12_589, "{rate} {out:?} {pin} {pout}");
            }
        }
    }
}
