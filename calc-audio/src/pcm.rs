//! Stream B: two PCM slots (A = 0, B = 1) that play signed 8-bit samples from one shared pool,
//! resampled with a 16.16 phase step and linear interpolation. Contract: docs/CONTRACTS.md §19.8.
//! Owner: T5 (lane A3).
//!
//! Resampling: `step = round(rate_hz * 65536 / out_rate)`, the sample index advances by `step` per
//! output frame, and the output is `s0 * 256 + (s1 - s0) * frac8` (`frac8` = the top 8 bits of the
//! fraction), all in `i32`. A one-shot ends when the index reaches `len`, so it lasts about
//! `len * out_rate / rate_hz` frames (the rounding of `step` adds at most a few frames); its last
//! sample holds for the last half-step. A loop's last sample interpolates toward the first, and the
//! index wraps by `len`. No floats, no allocation: `next` only reads the pool.

use crate::PCM_POOL_BYTES;
use crate::cmd::PcmFlags;

/// One slot's playback state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Slot {
    on: bool,
    looped: bool,
    left: bool,
    right: bool,
    gain: u16,
    start: u16,
    len: u16,
    /// The 16.16 sample step per output frame.
    step: u32,
    /// The 16.16 position inside `[0, len)`.
    pos: u32,
}

impl Slot {
    const fn off() -> Slot {
        Slot {
            on: false,
            looped: false,
            left: false,
            right: false,
            gain: 0,
            start: 0,
            len: 0,
            step: 0,
            pos: 0,
        }
    }

    /// One frame of this slot after gain (−32 768..=32 512), then advance.
    fn tick(&mut self, pool: &[u8; PCM_POOL_BYTES]) -> i32 {
        if !self.on {
            return 0;
        }
        let at = usize::from(self.start);
        let idx = (self.pos >> 16) as usize;
        let frac = ((self.pos >> 8) & 0xFF) as i32;
        let s0 = i32::from(pool[at + idx] as i8);
        let s1 = if idx + 1 < usize::from(self.len) {
            i32::from(pool[at + idx + 1] as i8)
        } else if self.looped {
            i32::from(pool[at] as i8)
        } else {
            s0
        };
        let x = s0 * 256 + (s1 - s0) * frac;
        let end = u32::from(self.len) << 16;
        self.pos += self.step;
        if self.pos >= end {
            if self.looped {
                self.pos %= end;
            } else {
                self.on = false;
            }
        }
        ((i64::from(x) * i64::from(self.gain)) >> 15) as i32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmPlayer {
    pool: [u8; PCM_POOL_BYTES],
    slots: [Slot; 2],
}

impl Default for PcmPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl PcmPlayer {
    pub const fn new() -> PcmPlayer {
        PcmPlayer {
            pool: [0; PCM_POOL_BYTES],
            slots: [Slot::off(); 2],
        }
    }

    /// Copy `data` into the pool at `offset`. `false` = it would pass the pool end; nothing written.
    pub fn load(&mut self, offset: u16, data: &[u8]) -> bool {
        let start = usize::from(offset);
        match start.checked_add(data.len()) {
            Some(end) if end <= PCM_POOL_BYTES => {
                self.pool[start..end].copy_from_slice(data);
                true
            }
            _ => false,
        }
    }

    /// Start `slot` on `[start, start + len)` at `rate_hz`, resampled to `out_rate`. `false` =
    /// refused (a bad slot, an empty range or one past the pool, a rate outside 1 000..=48 000);
    /// a refused play leaves the slot as it was.
    #[allow(clippy::too_many_arguments)]
    pub fn play(
        &mut self,
        slot: u8,
        start: u16,
        len: u16,
        rate_hz: u16,
        flags: PcmFlags,
        gain: u16,
        out_rate: u32,
    ) -> bool {
        if slot > 1
            || len == 0
            || usize::from(start) + usize::from(len) > PCM_POOL_BYTES
            || !(1_000..=48_000).contains(&rate_hz)
            || out_rate == 0
        {
            return false;
        }
        let step = ((u64::from(rate_hz) << 16) + u64::from(out_rate) / 2) / u64::from(out_rate);
        self.slots[usize::from(slot)] = Slot {
            on: true,
            looped: flags.looped(),
            left: flags.left(),
            right: flags.right(),
            gain: gain.min(0x8000),
            start,
            len,
            step: (step as u32).max(1),
            pos: 0,
        };
        true
    }

    pub fn stop(&mut self, slot: u8) {
        if let Some(s) = self.slots.get_mut(usize::from(slot)) {
            s.on = false;
        }
    }

    /// One output frame of the PCM bus: A + B per side, after slot gains (−65 536..=65 024).
    /// (The name is frozen by §19.8; it is not an iterator.)
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> (i32, i32) {
        let (mut l, mut r) = (0, 0);
        for s in &mut self.slots {
            let (left, right) = (s.left, s.right);
            let x = s.tick(&self.pool);
            if left {
                l += x;
            }
            if right {
                r += x;
            }
        }
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: u16 = 0x8000;

    fn loaded(data: &[u8]) -> PcmPlayer {
        let mut p = PcmPlayer::new();
        assert!(p.load(0, data));
        p
    }

    /// Frames until the bus goes silent (limit 100 000).
    fn frames_playing(p: &mut PcmPlayer) -> u32 {
        let mut n = 0;
        while n < 100_000 && p.next() != (0, 0) {
            n += 1;
        }
        n
    }

    #[test]
    fn t5_red_a_loaded_sample_plays() {
        let mut p = PcmPlayer::new();
        assert!(p.load(0, &[127; 16]));
        assert!(p.play(0, 0, 16, 8_000, PcmFlags(0), 0x8000, 8_000));
        assert_eq!(p.next(), (127 * 256, 127 * 256));
    }

    #[test]
    fn one_shot_length_matches_len_times_out_over_rate() {
        // The firmware's busy rule: len * 44100 / rate_hz frames (calc-fw-rp2350 audio.rs).
        for (out, rate, len) in [
            (44_100u32, 8_000u16, 384u16),
            (48_000, 8_000, 384),
            (44_100, 22_050, 1_000),
            (48_000, 11_025, 777),
            (44_100, 44_100, 200),
            (44_100, 1_000, 50),
        ] {
            let mut p = loaded(&[100; 1_000]);
            assert!(p.play(0, 0, len, rate, PcmFlags(0), FS, out));
            let want = u64::from(len) * u64::from(out) / u64::from(rate);
            let got = u64::from(frames_playing(&mut p));
            assert!(
                got.abs_diff(want) <= 3,
                "out {out} rate {rate} len {len}: want {want} got {got}"
            );
            assert_eq!(p.next(), (0, 0), "silent after the end");
        }
    }

    #[test]
    fn one_shot_at_the_engine_rate_is_exact() {
        let mut p = loaded(&[100; 64]);
        assert!(p.play(1, 0, 64, 44_100, PcmFlags(0), FS, 44_100));
        assert_eq!(frames_playing(&mut p), 64);
    }

    #[test]
    fn loop_wraps_to_start() {
        let mut p = loaded(&[1, 2, 3, 4]);
        assert!(p.play(0, 0, 4, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        let got: [i32; 10] = core::array::from_fn(|_| p.next().0);
        let want = [1, 2, 3, 4, 1, 2, 3, 4, 1, 2].map(|v| v * 256);
        assert_eq!(got, want);
    }

    #[test]
    fn loop_wraps_inside_a_sub_range_with_resampling() {
        let mut p = loaded(&[9, 9, 10, 20, 9]);
        assert!(p.play(0, 2, 2, 4_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        // positions 0, .5, 1, 1.5, 0 ... between 10 and 20, the last half-step wraps to 10.
        let got: [i32; 6] = core::array::from_fn(|_| p.next().0);
        assert_eq!(got, [2560, 3840, 5120, 3840, 2560, 3840]);
        for _ in 0..10_000 {
            assert_ne!(p.next(), (0, 0));
        }
    }

    #[test]
    fn linear_interpolation_between_samples() {
        let mut p = loaded(&[0, 100]);
        assert!(p.play(0, 0, 2, 4_000, PcmFlags(0), FS, 8_000));
        let got: [i32; 5] = core::array::from_fn(|_| p.next().0);
        assert_eq!(got, [0, 12_800, 25_600, 25_600, 0]);
    }

    #[test]
    fn negative_samples_and_gain() {
        let mut p = loaded(&[0x80, 0x80]); // -128
        assert!(p.play(0, 0, 2, 8_000, PcmFlags(PcmFlags::LOOP), 0x4000, 8_000));
        assert_eq!(p.next(), (-16_384, -16_384));
        assert!(p.play(0, 0, 2, 8_000, PcmFlags(PcmFlags::LOOP), 0xFFFF, 8_000));
        // Gain above unity (0x8000) is clamped to unity (§19.8 bus range).
        assert_eq!(p.next().0, -32_768);
    }

    #[test]
    fn gain_above_unity_keeps_the_bus_in_the_contract_range() {
        let mut p = loaded(&[0x80, 0x7F]); // -128, 127
        for (start, lo, hi) in [(0u16, -65_536, -65_536), (1, 65_024, 65_024)] {
            for slot in 0..2 {
                assert!(p.play(
                    slot,
                    start,
                    1,
                    8_000,
                    PcmFlags(PcmFlags::LOOP),
                    0xFFFF,
                    8_000
                ));
            }
            let (l, r) = p.next();
            assert!((-65_536..=65_024).contains(&l) && (-65_536..=65_024).contains(&r));
            assert_eq!((l, r), (lo, hi));
        }
    }

    #[test]
    fn stop_is_silence_and_restart_works() {
        let mut p = loaded(&[50; 8]);
        assert!(p.play(0, 0, 8, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert_ne!(p.next(), (0, 0));
        p.stop(0);
        for _ in 0..20 {
            assert_eq!(p.next(), (0, 0));
        }
        p.stop(0);
        p.stop(7); // a bad slot is ignored
        assert!(p.play(0, 0, 8, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert_ne!(p.next(), (0, 0));
    }

    #[test]
    fn a_new_play_on_a_busy_slot_restarts_it() {
        let mut p = loaded(&[1, 2, 3, 4]);
        assert!(p.play(0, 0, 4, 8_000, PcmFlags(0), FS, 8_000));
        p.next();
        p.next();
        assert!(p.play(0, 0, 4, 8_000, PcmFlags(0), FS, 8_000));
        assert_eq!(p.next().0, 256);
    }

    #[test]
    fn slots_sum_and_route_by_flags() {
        let mut p = loaded(&[10, 10, 20, 20]);
        assert!(p.play(
            0,
            0,
            2,
            8_000,
            PcmFlags(PcmFlags::LOOP | PcmFlags::LEFT),
            FS,
            8_000
        ));
        assert!(p.play(
            1,
            2,
            2,
            8_000,
            PcmFlags(PcmFlags::LOOP | PcmFlags::RIGHT),
            FS,
            8_000
        ));
        assert_eq!(p.next(), (2_560, 5_120));
        assert!(p.play(1, 2, 2, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert_eq!(p.next(), (2_560 + 5_120, 5_120));
        p.stop(0);
        assert_eq!(p.next(), (5_120, 5_120));
    }

    #[test]
    fn bus_extremes_stay_in_range() {
        let mut p = loaded(&[0x7F, 0x80]);
        assert!(p.play(0, 0, 1, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert!(p.play(1, 0, 1, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert_eq!(p.next(), (2 * 127 * 256, 2 * 127 * 256));
        assert!(p.play(0, 1, 1, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert!(p.play(1, 1, 1, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert_eq!(p.next(), (-65_536, -65_536));
    }

    #[test]
    fn a_load_past_the_pool_end_is_refused() {
        let mut p = PcmPlayer::new();
        let end = PCM_POOL_BYTES as u16;
        assert!(!p.load(end - 3, &[9; 4]));
        assert!(!p.load(u16::MAX, &[9; 2]));
        assert!(!p.load(end, &[9]));
        // Nothing was written.
        assert!(p.play(0, end - 4, 4, 8_000, PcmFlags(0), FS, 8_000));
        assert_eq!(p.next(), (0, 0));
        // A load that ends exactly at the pool end is accepted, and so is an empty one.
        assert!(p.load(end - 4, &[9; 4]));
        assert!(p.load(end, &[]));
        assert!(p.play(0, end - 4, 4, 8_000, PcmFlags(0), FS, 8_000));
        assert_eq!(p.next(), (9 * 256, 9 * 256));
    }

    #[test]
    fn a_bad_play_is_refused() {
        let mut p = loaded(&[1; 16]);
        let end = PCM_POOL_BYTES as u16;
        assert!(!p.play(2, 0, 4, 8_000, PcmFlags(0), FS, 8_000), "bad slot");
        assert!(
            !p.play(0, end - 3, 4, 8_000, PcmFlags(0), FS, 8_000),
            "past the end"
        );
        assert!(!p.play(0, u16::MAX, u16::MAX, 8_000, PcmFlags(0), FS, 8_000));
        assert!(!p.play(0, 0, 0, 8_000, PcmFlags(0), FS, 8_000), "empty");
        assert!(!p.play(0, 0, 4, 999, PcmFlags(0), FS, 8_000), "rate low");
        assert!(
            !p.play(0, 0, 4, 48_001, PcmFlags(0), FS, 8_000),
            "rate high"
        );
        assert!(!p.play(0, 0, 4, 8_000, PcmFlags(0), FS, 0), "no out rate");
        assert_eq!(p.next(), (0, 0));
        assert!(p.play(0, 0, 4, 1_000, PcmFlags(0), FS, 48_000));
        assert!(p.play(0, 0, 4, 48_000, PcmFlags(0), FS, 48_000));
    }

    #[test]
    fn a_refused_play_keeps_the_playing_slot() {
        let mut p = loaded(&[5; 16]);
        assert!(p.play(0, 0, 16, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert!(!p.play(0, 0, 16, 5, PcmFlags(0), FS, 8_000));
        assert_ne!(p.next(), (0, 0));
    }

    #[test]
    fn a_play_sees_the_pool_at_play_time_and_loads_do_not_stop_it() {
        let mut p = loaded(&[10; 4]);
        assert!(p.play(0, 0, 4, 8_000, PcmFlags(PcmFlags::LOOP), FS, 8_000));
        assert!(p.load(0, &[20; 4]));
        assert_eq!(p.next().0, 20 * 256);
    }
}
