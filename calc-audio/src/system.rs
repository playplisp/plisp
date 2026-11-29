//! The system voice: the key click and the per-key tone, a synth of its own so key sounds never
//! steal a chip voice. Contract: docs/CONTRACTS.md §19.9. Owner: T5 (lane A3).
//!
//! A 32-bit phase accumulator (`step = freq * 2^32 / rate`, integer math) drives a pulse; the
//! amplitude falls linearly over the fade frames at the end. The pulse is bipolar (±amplitude).

use crate::cmd::SystemSound;

/// Centi-Hz, one per key of `keys::ALL_KEYS`, by rows of the keypad (§19.9): white piano keys only
/// (C major, A minor). 1 is C4; the digits and operators above it run two octaves to C6 on ); the
/// bottom row is the five notes below and the function row the six above.
#[rustfmt::skip]
const TONE_CENTI_HZ: [u32; 26] = [
    117_466, 131_851, 139_691, 156_798, 176_000, 197_553, // D6 E6 F6 G6 A6 B6
    69_846, 78_399, 88_000, 98_777, 104_650, // F5 G5 A5 B5 C6
    44_000, 49_388, 52_325, 58_733, 65_926, // A4 B4 C5 D5 E5
    26_163, 29_366, 32_963, 34_923, 39_200, // C4 D4 E4 F4 G4
    16_481, 17_461, 19_600, 22_000, 24_694, // E3 F3 G3 A3 B3
];

const CLICK_CENTI_HZ: u32 = 200_000;
/// 0.5 FS and 0.4 FS of 32 768.
const CLICK_AMP: i32 = 16_384;
const TONE_AMP: i32 = 13_107;
/// Phase at which the pulse falls: half the cycle (square) or a quarter (25 % duty).
const DUTY_50: u32 = 1 << 31;
const DUTY_25: u32 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SystemVoice {
    /// Frames played and frames in all; the sound is over when `pos >= total`.
    pos: u32,
    total: u32,
    /// Frames in the linear decay at the end.
    fade: u32,
    amp: i32,
    phase: u32,
    step: u32,
    duty: u32,
}

impl SystemVoice {
    pub const fn new() -> SystemVoice {
        SystemVoice {
            pos: 0,
            total: 0,
            fade: 1,
            amp: 0,
            phase: 0,
            step: 0,
            duty: DUTY_50,
        }
    }

    /// Start `s`, replacing any sound playing. `false` = rejected (`Tone(k)` with `k > 25`, or a
    /// zero rate); a rejected start leaves the sound playing.
    pub fn start(&mut self, s: SystemSound, out_rate: u32) -> bool {
        if out_rate == 0 {
            return false;
        }
        let (centi, ms, fade_ms, amp, duty) = match s {
            SystemSound::Click => (CLICK_CENTI_HZ, 4, 4, CLICK_AMP, DUTY_50),
            SystemSound::Tone(k) => match TONE_CENTI_HZ.get(usize::from(k)) {
                Some(&c) => (c, 180, 80, TONE_AMP, DUTY_25),
                None => return false,
            },
        };
        let frames = |ms: u32| (u64::from(out_rate) * u64::from(ms) / 1000).max(1) as u32;
        let step = (u64::from(centi) << 32) / (u64::from(out_rate) * 100);
        *self = SystemVoice {
            pos: 0,
            total: frames(ms),
            fade: frames(fade_ms),
            amp,
            phase: 0,
            step: step as u32,
            duty,
        };
        true
    }

    /// True when nothing sounds.
    pub fn idle(&self) -> bool {
        self.pos >= self.total
    }

    pub fn stop(&mut self) {
        self.pos = self.total;
    }

    /// One output frame, mono, ±16 384. (The name is frozen by §19.9; it is not an iterator.)
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> i32 {
        if self.pos >= self.total {
            return 0;
        }
        let left = (self.total - self.pos) as i32;
        let fade = self.fade as i32;
        let level = if left >= fade {
            self.amp
        } else {
            self.amp * left / fade
        };
        let out = if self.phase < self.duty {
            level
        } else {
            -level
        };
        self.phase = self.phase.wrapping_add(self.step);
        self.pos += 1;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `calc_core::keys::ALL_KEYS` has 26 keys (§19.9); this crate does not depend on calc-core.
    const KEYS: u8 = 26;

    fn render(s: SystemSound, rate: u32, n: usize) -> Vec<i32> {
        let mut v = SystemVoice::new();
        assert!(v.start(s, rate));
        (0..n).map(|_| v.next()).collect()
    }

    /// The last index with a non-zero sample, plus one (0 = all silent).
    fn sounding_frames(out: &[i32]) -> usize {
        out.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1)
    }

    #[test]
    fn tone_index_past_the_last_key_is_rejected() {
        let mut s = SystemVoice::new();
        assert!(s.start(SystemSound::Tone(25), 44_100));
        assert!(!s.start(SystemSound::Tone(26), 44_100));
        assert!(s.start(SystemSound::Click, 44_100));
    }

    #[test]
    fn a_rejected_start_leaves_the_playing_sound() {
        let mut s = SystemVoice::new();
        assert!(s.start(SystemSound::Click, 44_100));
        assert!(!s.start(SystemSound::Tone(200), 44_100));
        assert_ne!(s.next(), 0);
    }

    #[test]
    fn t5_red_click_makes_sound() {
        let mut s = SystemVoice::new();
        assert!(s.start(SystemSound::Click, 44_100));
        assert!(
            (0..176).any(|_| s.next() != 0),
            "a 4 ms click is not silent"
        );
    }

    #[test]
    fn click_is_no_longer_than_4_ms() {
        for rate in [8_000u32, 22_050, 44_100, 48_000] {
            let out = render(SystemSound::Click, rate, 4 * rate as usize / 10);
            let limit = (rate * 4 / 1000) as usize; // 4 ms in frames
            let len = sounding_frames(&out);
            assert!(
                len > limit / 2 && len <= limit,
                "rate {rate}: {len} vs {limit}"
            );
            assert!(out[len..].iter().all(|&x| x == 0), "silent after the click");
        }
    }

    #[test]
    fn click_is_a_2khz_square_at_half_full_scale_decaying_linearly() {
        let out = render(SystemSound::Click, 44_100, 176);
        assert_eq!(out[0], 16_384, "starts at 0.5 FS");
        assert!(out.iter().all(|&x| x.abs() <= 16_384));
        // The square flips every 11.025 frames: an edge at 0, ~11, ~22.
        assert!(out[0] > 0 && out[5] > 0 && out[16] < 0 && out[27] > 0);
        // The envelope falls steadily: the peak of each 44-frame quarter drops.
        let peak = |a: usize, b: usize| out[a..b].iter().map(|x| x.abs()).max().unwrap();
        let q = [peak(0, 44), peak(44, 88), peak(88, 132), peak(132, 176)];
        assert!(
            q[0] > q[1] && q[1] > q[2] && q[2] > q[3] && q[3] > 0,
            "{q:?}"
        );
        assert!(out[175].abs() < 400, "ends near zero: {}", out[175]);
    }

    /// Frequency in centi-Hz from rising zero crossings inside `out`; integer math only.
    fn freq_centi(out: &[i32], rate: u32) -> u64 {
        let mut first = None;
        let mut last = 0usize;
        let mut edges = 0u64;
        for i in 1..out.len() {
            if out[i - 1] <= 0 && out[i] > 0 {
                edges += 1;
                first.get_or_insert(i);
                last = i;
            }
        }
        assert!(edges >= 3, "too few cycles: {edges}");
        (edges - 1) * u64::from(rate) * 100 / (last - first.unwrap()) as u64
    }

    /// The white keys' equal-tempered frequencies from A4 = 440 Hz, in centi-Hz, by keypad rows.
    #[rustfmt::skip]
    const WANT_CENTI: [u64; 26] = [
        117_466, 131_851, 139_691, 156_798, 176_000, 197_553, // D6 E6 F6 G6 A6 B6
        69_846, 78_399, 88_000, 98_777, 104_650, // F5 G5 A5 B5 C6
        44_000, 49_388, 52_325, 58_733, 65_926, // A4 B4 C5 D5 E5
        26_163, 29_366, 32_963, 34_923, 39_200, // C4 D4 E4 F4 G4
        16_481, 17_461, 19_600, 22_000, 24_694, // E3 F3 G3 A3 B3
    ];

    /// 1 2 3 + - 4 5 6 x / 7 8 9 ( ) are two octaves of white keys, C4 to C6, with no gap.
    #[test]
    fn one_to_the_closing_paren_is_two_octaves_of_c_major() {
        let run: Vec<u32> = [16, 17, 18, 19, 20, 11, 12, 13, 14, 15, 6, 7, 8, 9, 10]
            .iter()
            .map(|k| TONE_CENTI_HZ[*k])
            .collect();
        let steps = [2, 2, 1, 2, 2, 2, 1, 2, 2, 1, 2, 2, 2, 1];
        for (w, semis) in run.windows(2).zip(steps) {
            let want = f64::from(w[0]) * 2f64.powf(f64::from(semis) / 12.0);
            assert!((f64::from(w[1]) - want).abs() < 2.0, "{w:?}");
        }
        assert_eq!((run[0], run[14]), (26_163, 104_650));
    }

    #[test]
    fn every_key_has_its_pitch() {
        for rate in [44_100u32, 48_000] {
            for k in 0..KEYS {
                let out = render(SystemSound::Tone(k), rate, rate as usize * 95 / 1000);
                let got = freq_centi(&out, rate);
                let want = WANT_CENTI[usize::from(k)];
                // Within 0.3 % (half a semitone is 2.9 %).
                assert!(
                    got.abs_diff(want) * 1000 <= want * 3,
                    "rate {rate} key {k}: want {want} got {got} (centi-Hz)"
                );
            }
        }
    }

    #[test]
    fn tone_is_a_quarter_duty_pulse_for_180_ms_with_an_80_ms_decay() {
        let rate = 44_100u32;
        let out = render(SystemSound::Tone(0), rate, rate as usize / 4);
        let ms = |t: u32| (rate * t / 1000) as usize;
        let len = sounding_frames(&out);
        assert!(len > ms(176) && len <= ms(180), "length {len}");
        assert!(out[len..].iter().all(|&x| x == 0));
        assert!(out.iter().all(|&x| x.abs() <= 13_108), "0.4 FS");
        assert_eq!(out[0], 13_107);
        // Full level until 100 ms, then falling.
        assert!(
            out[..ms(100)]
                .iter()
                .all(|&x| x.abs() == 13_107 || x.abs() == 13_108)
        );
        let peak = |a: usize, b: usize| out[a..b].iter().map(|x| x.abs()).max().unwrap();
        assert!(peak(ms(100), ms(125)) > peak(ms(125), ms(150)));
        assert!(peak(ms(125), ms(150)) > peak(ms(150), len));
        // 25 % duty: high for a quarter of the frames in the full-level part.
        let hi = out[..ms(100)].iter().filter(|&&x| x > 0).count() * 100 / ms(100);
        assert!((23..=27).contains(&hi), "duty {hi} %");
    }

    #[test]
    fn a_new_sound_replaces_the_one_playing_and_stop_is_silence() {
        let mut v = SystemVoice::new();
        assert!(v.start(SystemSound::Tone(0), 44_100));
        for _ in 0..500 {
            v.next();
        }
        assert!(v.start(SystemSound::Click, 44_100));
        assert_eq!(v.next(), 16_384, "the click starts from its own beginning");
        v.stop();
        for _ in 0..50 {
            assert_eq!(v.next(), 0);
        }
        v.stop();
        assert_eq!(SystemVoice::new().next(), 0);
    }

    #[test]
    fn output_stays_within_range_at_any_rate() {
        for rate in [8_000u32, 44_100, 48_000, 96_000] {
            for k in 0..KEYS {
                let out = render(SystemSound::Tone(k), rate, rate as usize / 10);
                assert!(out.iter().all(|&x| x.abs() <= 16_384));
            }
        }
    }
}
