//! The engine: the APU on its DMG clock, box-filtered down to the output rate; the pending command
//! ring; Stream B, the system voice, the song player and the mixer. Contract: docs/CONTRACTS.md
//! §19.3. Owner: T6 (lane A4). T0b stub: drops commands, renders silence, counts frames.

use crate::apu::Apu;
use crate::cmd::{At, Command, Timed};
use crate::mixer::Mixer;
use crate::pcm::PcmPlayer;
use crate::song::SongPlayer;
use crate::system::SystemVoice;
use crate::{DMG_CLOCK_HZ, PCM_POOL_BYTES, PENDING_CAP, RATE_MAX, RATE_MIN};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Commands ignored as invalid (§19.4), and songs refused.
    pub rejected: u32,
    /// `push` calls refused because the ring was full.
    pub pending_full: u32,
}

/// A filler for unused ring slots.
const EMPTY: Timed = Timed {
    at: At::Now,
    cmd: Command::SongStop,
};

/// What the box filter needs from the chip: the three calls of §19.5. A private seam, so the tests
/// can count `step` calls without a real voice.
trait Chip {
    fn cycles_to_edge(&self) -> u32;
    fn step(&mut self, cycles: u32);
    fn sample(&self) -> (i32, i32);
}

impl Chip for Apu {
    fn cycles_to_edge(&self) -> u32 {
        Apu::cycles_to_edge(self)
    }
    fn step(&mut self, cycles: u32) {
        Apu::step(self, cycles);
    }
    fn sample(&self) -> (i32, i32) {
        Apu::sample(self)
    }
}

/// Advance `chip` by `cycles` DMG cycles and return the exact average of `sample()` over them
/// (truncated toward zero). It steps edge to edge: the sample is constant until the next edge, so
/// the cost follows the number of edges, not the number of cycles.
fn box_filter<C: Chip>(chip: &mut C, cycles: u32) -> (i32, i32) {
    if cycles == 0 {
        return chip.sample();
    }
    let mut left = cycles;
    let (mut l, mut r) = (0i64, 0i64);
    while left > 0 {
        // `max(1)` guarantees progress even if a voice reports 0.
        let n = chip.cycles_to_edge().clamp(1, left);
        let (sl, sr) = chip.sample();
        l += i64::from(sl) * i64::from(n);
        r += i64::from(sr) * i64::from(n);
        chip.step(n);
        left -= n;
    }
    (
        (l / i64::from(cycles)) as i32,
        (r / i64::from(cycles)) as i32,
    )
}

#[derive(Debug, Clone)]
pub struct Engine {
    rate: u32,
    frame: u64,
    /// `DMG_CLOCK_HZ / rate`, the whole cycles of every frame.
    cycles_whole: u32,
    /// `DMG_CLOCK_HZ % rate`, added to `cycles_acc` each frame.
    cycles_rem: u32,
    /// The fractional-cycle accumulator, `0..rate`; a carry gives one frame an extra cycle.
    cycles_acc: u32,
    apu: Apu,
    mixer: Mixer,
    pcm: PcmPlayer,
    /// Two, so two key tones sound together: a new one takes the one that started first.
    system: [SystemVoice; 2],
    system_next: u8,
    song: SongPlayer,
    /// The pending ring, kept sorted by frame (§19.3); `ring[..pending]` is live and every live
    /// entry is stamped `At::Frame`.
    ring: [Timed; PENDING_CAP],
    pending: usize,
    stats: Stats,
}

/// The frame a ring entry is stamped for (`Now` never reaches the ring).
const fn stamp(t: &Timed) -> u64 {
    match t.at {
        At::Frame(n) => n,
        At::Now => 0,
    }
}

impl Engine {
    /// `rate_hz` is clamped to `RATE_MIN..=RATE_MAX`.
    pub const fn new(rate_hz: u32) -> Engine {
        let rate = if rate_hz < RATE_MIN {
            RATE_MIN
        } else if rate_hz > RATE_MAX {
            RATE_MAX
        } else {
            rate_hz
        };
        Engine {
            rate,
            frame: 0,
            cycles_whole: DMG_CLOCK_HZ / rate,
            cycles_rem: DMG_CLOCK_HZ % rate,
            cycles_acc: 0,
            apu: Apu::new(),
            mixer: Mixer::new(rate),
            pcm: PcmPlayer::new(),
            system: [SystemVoice::new(); 2],
            system_next: 0,
            song: SongPlayer::new(),
            ring: [EMPTY; PENDING_CAP],
            pending: 0,
            stats: Stats {
                rejected: 0,
                pending_full: 0,
            },
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Stereo frames rendered so far.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Queue `t`. `Err(t)` = the ring is full (`Now` data commands never fail, S-213).
    pub fn push(&mut self, t: Timed) -> Result<(), Timed> {
        // S-213: `Now` sample and song data apply at once and never use the ring.
        if t.at == At::Now && matches!(t.cmd, Command::PcmData { .. } | Command::SongData { .. }) {
            self.apply(t.cmd);
            return Ok(());
        }
        if self.pending >= PENDING_CAP {
            self.stats.pending_full = self.stats.pending_full.saturating_add(1);
            return Err(t);
        }
        let at = match t.at {
            At::Now => self.frame,
            At::Frame(n) => n,
        };
        // Stable insert: after every entry with the same or an earlier frame.
        let mut i = self.pending;
        while i > 0 && stamp(&self.ring[i - 1]) > at {
            self.ring[i] = self.ring[i - 1];
            i -= 1;
        }
        self.ring[i] = Timed::at(at, t.cmd);
        self.pending += 1;
        Ok(())
    }

    /// Remove and return the first ring command due at or before `frame`.
    fn next_due(&mut self, frame: u64) -> Option<Command> {
        if self.pending == 0 || stamp(&self.ring[0]) > frame {
            return None;
        }
        let cmd = self.ring[0].cmd;
        self.ring.copy_within(1..self.pending, 0);
        self.pending -= 1;
        Some(cmd)
    }

    fn reject(&mut self) {
        self.stats.rejected = self.stats.rejected.saturating_add(1);
    }

    /// Apply one command now. Invalid input is ignored and counted (§19.4).
    fn apply(&mut self, cmd: Command) {
        let ok = match cmd {
            Command::Reg { addr, value } => {
                self.apu.write(addr, value);
                true
            }
            Command::BusGain { bus, gain } => {
                self.mixer.set_gain(bus, gain.min(0x8000));
                true
            }
            Command::PcmData { offset, len, data } => {
                len <= 16
                    && usize::from(offset) + usize::from(len) <= PCM_POOL_BYTES
                    && self.pcm.load(offset, &data[..usize::from(len)])
            }
            Command::PcmPlay {
                slot,
                start,
                len,
                rate_hz,
                flags,
                gain,
            } => {
                slot <= 1
                    && (1_000..=48_000).contains(&rate_hz)
                    && self
                        .pcm
                        .play(slot, start, len, rate_hz, flags, gain, self.rate)
            }
            Command::PcmStop { slot } => {
                if slot <= 1 {
                    self.pcm.stop(slot);
                }
                slot <= 1
            }
            Command::SongData { offset, len, data } => {
                len <= 16 && self.song.load(offset, &data[..usize::from(len)])
            }
            Command::SongPlay { len } => self.song.play(len, &mut self.apu).is_ok(),
            Command::SfxPlay { len } => self.song.play_sfx(len, &mut self.apu).is_ok(),
            Command::SongStop => {
                self.song.stop(&mut self.apu);
                true
            }
            Command::System(sound) => {
                // A free voice first, else the one that started first.
                let next = usize::from(self.system_next & 1);
                let i = match self.system[next].idle() || !self.system[next ^ 1].idle() {
                    true => next,
                    false => next ^ 1,
                };
                let ok = self.system[i].start(sound, self.rate);
                if ok {
                    self.system_next = (i ^ 1) as u8;
                }
                ok
            }
            Command::SystemStop => {
                self.system.iter_mut().for_each(SystemVoice::stop);
                true
            }
            Command::AllOff => {
                self.song.stop(&mut self.apu);
                self.apu.write(0x26, 0x00);
                self.apu.write(0x26, 0x80);
                self.pcm.stop(0);
                self.pcm.stop(1);
                self.system.iter_mut().for_each(SystemVoice::stop);
                true
            }
            Command::HostMaster { gain } => {
                self.mixer.set_master(gain.min(0x8000));
                true
            }
            Command::HostOutput(o) => {
                self.mixer.set_output(o);
                true
            }
        };
        if !ok {
            self.reject();
        }
    }

    /// Render `out.len() / 2` stereo frames, interleaved L, R.
    pub fn render(&mut self, out: &mut [i16]) {
        let (pairs, rest) = out.as_chunks_mut::<2>();
        for pair in pairs {
            // 1. Ring commands due at this frame (or overdue), in ring order.
            while let Some(cmd) = self.next_due(self.frame) {
                self.apply(cmd);
            }
            // 2. The song player's frame step.
            self.song.frame(&mut self.apu, self.rate);
            // 3. The chip: this frame's cycles, the fractional remainder carried.
            self.cycles_acc += self.cycles_rem;
            let mut cycles = self.cycles_whole;
            if self.cycles_acc >= self.rate {
                self.cycles_acc -= self.rate;
                cycles += 1;
            }
            let chip = box_filter(&mut self.apu, cycles);
            // 4. Streams B and the system voice, then the mixer.
            let pcm = self.pcm.next();
            let sys = self.system[0].next() + self.system[1].next();
            let (l, r) = self.mixer.mix(chip, pcm, sys);
            pair[0] = l;
            pair[1] = r;
            self.frame = self.frame.wrapping_add(1);
        }
        // An odd trailing sample is not a frame.
        if let [last] = rest {
            *last = 0;
        }
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Read-only, for tests and register reads.
    pub fn apu(&self) -> &Apu {
        &self.apu
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::{Bus, Command, Output};

    /// A command the engine itself rejects (slot 2), so `Stats::rejected` shows when it applied.
    const BAD: Command = Command::PcmStop { slot: 2 };

    fn render_frames(e: &mut Engine, n: usize) {
        let mut buf = [0i16; 64];
        let mut left = n;
        while left > 0 {
            let k = left.min(32);
            e.render(&mut buf[..k * 2]);
            left -= k;
        }
    }

    #[test]
    fn engine_fits_the_device_budget() {
        // S-211: about 15 KB; never more than 16 KB. Later lanes keep this green.
        let size = core::mem::size_of::<Engine>();
        println!("size_of::<Engine>() = {size} bytes");
        assert!(size <= 16 * 1024, "Engine is {size} bytes");
    }

    #[test]
    fn new_clamps_the_rate_and_is_const() {
        const E: Engine = Engine::new(1);
        assert_eq!(E.rate(), RATE_MIN);
        assert_eq!(Engine::new(1_000_000).rate(), RATE_MAX);
        assert_eq!(Engine::new(48_000).rate(), 48_000);
    }

    #[test]
    fn render_counts_frames_and_handles_odd_and_empty_buffers() {
        let mut e = Engine::new(44_100);
        let mut buf = [7i16; 513];
        e.render(&mut buf);
        assert_eq!(e.frame(), 256);
        e.render(&mut []);
        assert_eq!(e.frame(), 256);
        e.render(&mut [0i16; 1]);
        assert_eq!(e.frame(), 256, "one sample is not a frame");
    }

    #[test]
    fn frame_advances_by_the_frames_rendered() {
        let mut e = Engine::new(48_000);
        render_frames(&mut e, 100);
        render_frames(&mut e, 23);
        assert_eq!(e.frame(), 123);
    }

    #[test]
    fn the_ring_fills_and_data_bypasses_it() {
        // Engine-only (no other lane's module needs to work): 64 future commands fill the ring,
        // the 65th is refused and counted, and a `Now` data command still goes in (S-213).
        let mut e = Engine::new(44_100);
        for i in 0..PENDING_CAP as u64 {
            assert_eq!(e.push(Timed::at(1_000 + i, Command::SongStop)), Ok(()));
        }
        let extra = Timed::at(5_000, Command::SongStop);
        assert_eq!(e.push(extra), Err(extra));
        assert_eq!(e.stats().pending_full, 1);
        let data = Timed::now(Command::PcmData {
            offset: 0,
            len: 16,
            data: [1; 16],
        });
        assert_eq!(e.push(data), Ok(()));
        assert_eq!(e.stats().pending_full, 1);
        // Data stamped for a frame does use the ring, so it is refused when full.
        let later = Timed::at(9, data.cmd);
        assert_eq!(e.push(later), Err(later));
        assert_eq!(e.stats().pending_full, 2);
        // A full ring frees up as frames pass, and `Now` commands wait for the next frame.
        render_frames(&mut e, 1_100);
        assert_eq!(e.push(Timed::now(Command::SongStop)), Ok(()));
    }

    #[test]
    fn a_now_data_command_applies_at_once_not_at_the_next_frame() {
        let mut e = Engine::new(44_100);
        // Out of the pool: applied (and rejected) inside `push`, before any render.
        let bad = Command::PcmData {
            offset: PCM_POOL_BYTES as u16 - 8,
            len: 16,
            data: [0; 16],
        };
        assert_eq!(e.push(Timed::now(bad)), Ok(()));
        assert_eq!(e.stats().rejected, 1);
        assert_eq!(e.pending, 0, "it never entered the ring");
        let too_long = Command::SongData {
            offset: 0,
            len: 17,
            data: [0; 16],
        };
        assert_eq!(e.push(Timed::now(too_long)), Ok(()));
        assert_eq!(e.stats().rejected, 2);
    }

    #[test]
    fn a_command_applies_at_its_frame_not_before() {
        let mut e = Engine::new(44_100);
        assert_eq!(e.push(Timed::at(10, BAD)), Ok(()));
        render_frames(&mut e, 10); // frames 0..=9
        assert_eq!(e.stats().rejected, 0, "not before frame 10");
        render_frames(&mut e, 1); // frame 10
        assert_eq!(e.stats().rejected, 1, "at the start of frame 10");
    }

    #[test]
    fn a_now_command_applies_at_the_next_frame_rendered() {
        let mut e = Engine::new(44_100);
        render_frames(&mut e, 5);
        assert_eq!(e.push(Timed::now(BAD)), Ok(()));
        assert_eq!(e.stats().rejected, 0, "queued, not applied");
        render_frames(&mut e, 1);
        assert_eq!(e.stats().rejected, 1);
        // `Now` is stamped with `frame()`, the next frame to render.
        assert_eq!(e.push(Timed::now(BAD)), Ok(()));
        assert_eq!(stamp(&e.ring[0]), 6);
    }

    #[test]
    fn a_past_frame_applies_at_the_next_frame_rendered() {
        let mut e = Engine::new(44_100);
        render_frames(&mut e, 50);
        assert_eq!(e.push(Timed::at(3, BAD)), Ok(()));
        render_frames(&mut e, 1);
        assert_eq!(e.stats().rejected, 1);
    }

    #[test]
    fn a_frame_pushed_after_a_later_frame_still_applies_in_frame_order() {
        let mut e = Engine::new(44_100);
        let late = Command::Reg { addr: 1, value: 1 };
        let early = Command::Reg { addr: 2, value: 2 };
        let mid = Command::Reg { addr: 3, value: 3 };
        assert_eq!(e.push(Timed::at(30, late)), Ok(()));
        assert_eq!(e.push(Timed::at(10, early)), Ok(()));
        assert_eq!(e.push(Timed::at(20, mid)), Ok(()));
        assert_eq!(e.push(Timed::at(20, BAD)), Ok(()));
        assert_eq!(e.next_due(9), None);
        assert_eq!(e.next_due(10), Some(early));
        assert_eq!(e.next_due(10), None);
        assert_eq!(e.next_due(25), Some(mid), "same frame: push order (stable)");
        assert_eq!(e.next_due(25), Some(BAD));
        assert_eq!(e.next_due(25), None);
        assert_eq!(e.next_due(30), Some(late));
        assert_eq!(e.next_due(u64::MAX), None);
        assert_eq!(e.pending, 0);
    }

    #[test]
    fn invalid_commands_are_ignored_and_counted() {
        let mut e = Engine::new(44_100);
        let flags = crate::cmd::PcmFlags(0);
        let bad_cmds = [
            Command::PcmStop { slot: 9 },
            Command::PcmPlay {
                slot: 2,
                start: 0,
                len: 4,
                rate_hz: 8_000,
                flags,
                gain: 0x8000,
            },
            Command::PcmPlay {
                slot: 0,
                start: 0,
                len: 4,
                rate_hz: 999,
                flags,
                gain: 0x8000,
            },
            Command::PcmPlay {
                slot: 0,
                start: 0,
                len: 4,
                rate_hz: 48_001,
                flags,
                gain: 0x8000,
            },
            Command::PcmData {
                offset: 0,
                len: 17,
                data: [0; 16],
            },
            Command::SongData {
                offset: 0xFFFF,
                len: 16,
                data: [0; 16],
            },
            Command::System(crate::cmd::SystemSound::Tone(200)),
        ];
        for c in bad_cmds {
            assert_eq!(e.push(Timed::now(c)), Ok(()));
        }
        render_frames(&mut e, 1);
        assert_eq!(e.stats().rejected as usize, bad_cmds.len());
        // Harmless ones are not counted.
        let ok = [
            Command::Reg {
                addr: 0x26,
                value: 0x80,
            },
            Command::BusGain {
                bus: Bus::Chip,
                gain: 0xFFFF,
            },
            Command::HostMaster { gain: 0xFFFF },
            Command::HostOutput(crate::cmd::Output::Headphones),
            Command::SongStop,
            Command::SystemStop,
            Command::AllOff,
        ];
        for c in ok {
            assert_eq!(e.push(Timed::now(c)), Ok(()));
        }
        render_frames(&mut e, 1);
        assert_eq!(e.stats().rejected as usize, bad_cmds.len());
    }

    #[test]
    fn the_same_command_list_renders_bit_identical_output_twice() {
        let run = || {
            let mut e = Engine::new(44_100);
            e.push(Timed::at(
                40,
                Command::Reg {
                    addr: 0x26,
                    value: 0x80,
                },
            ))
            .unwrap();
            e.push(Timed::at(
                7,
                Command::Reg {
                    addr: 0x24,
                    value: 0x77,
                },
            ))
            .unwrap();
            e.push(Timed::now(Command::System(crate::cmd::SystemSound::Click)))
                .unwrap();
            let mut out = [0i16; 2 * 300];
            e.render(&mut out[..2 * 100]);
            e.push(Timed::now(Command::AllOff)).unwrap();
            e.render(&mut out[2 * 100..]);
            out
        };
        assert_eq!(run(), run());
        // The same list split into other buffer sizes gives the same samples.
        let mut e = Engine::new(44_100);
        e.push(Timed::at(
            40,
            Command::Reg {
                addr: 0x26,
                value: 0x80,
            },
        ))
        .unwrap();
        let mut a = [0i16; 2 * 90];
        e.render(&mut a);
        let mut f = Engine::new(44_100);
        f.push(Timed::at(
            40,
            Command::Reg {
                addr: 0x26,
                value: 0x80,
            },
        ))
        .unwrap();
        let mut b = [0i16; 2 * 90];
        for chunk in b.chunks_mut(2 * 9) {
            f.render(chunk);
        }
        assert_eq!(a, b);
    }

    #[test]
    fn cycles_per_frame_carry_their_remainder_and_sum_exactly() {
        // 44 100 Hz: 4 194 304 / 44 100 = 95.1066 cycles per frame.
        let e = Engine::new(44_100);
        assert_eq!(
            (e.cycles_whole, e.cycles_rem),
            (95, 4_194_304 - 95 * 44_100)
        );
        // One second of frames is exactly one second of DMG cycles, at several rates.
        for rate in [8_000u32, 22_050, 44_100, 48_000, 96_000] {
            let (whole, rem) = (DMG_CLOCK_HZ / rate, DMG_CLOCK_HZ % rate);
            let (mut acc, mut total) = (0u32, 0u64);
            for _ in 0..rate {
                acc += rem;
                let mut c = whole;
                if acc >= rate {
                    acc -= rate;
                    c += 1;
                }
                total += u64::from(c);
            }
            assert_eq!(total, u64::from(DMG_CLOCK_HZ), "rate {rate}");
            assert_eq!(acc, 0, "rate {rate}");
        }
    }

    /// A chip double: the sample is the number of whole `edge`-cycle periods elapsed, so the exact
    /// average over a span is easy to compute. Counts its `step` calls.
    struct Ramp {
        edge: u32,
        phase: u32,
        value: i32,
        steps: u32,
        longest: u32,
    }

    impl Chip for Ramp {
        fn cycles_to_edge(&self) -> u32 {
            self.edge - self.phase
        }
        fn step(&mut self, cycles: u32) {
            assert!(
                cycles >= 1 && cycles <= self.cycles_to_edge(),
                "never past an edge"
            );
            self.steps += 1;
            self.longest = self.longest.max(cycles);
            self.phase += cycles;
            if self.phase == self.edge {
                self.phase = 0;
                self.value += 1;
            }
        }
        fn sample(&self) -> (i32, i32) {
            (self.value, -self.value * 2)
        }
    }

    fn ramp(edge: u32) -> Ramp {
        Ramp {
            edge,
            phase: 0,
            value: 0,
            steps: 0,
            longest: 0,
        }
    }

    #[test]
    fn the_box_filter_steps_edge_to_edge() {
        // 100 cycles with an edge every 40: segments of 40, 40, 20, so three `step` calls
        // however many cycles the span has.
        let mut c = ramp(40);
        let avg = box_filter(&mut c, 100);
        assert_eq!(c.steps, 3);
        assert_eq!(c.longest, 40);
        // (0*40 + 1*40 + 2*20) / 100 = 0.8, truncated.
        assert_eq!(avg, (0, -1));
        // A long span with sparse edges costs one step per edge, not per cycle.
        let mut c = ramp(1_000_000);
        box_filter(&mut c, 500_000);
        assert_eq!(c.steps, 1);
    }

    #[test]
    fn the_box_filter_returns_the_exact_average() {
        // Edge every 10 cycles over 40 cycles: values 0,1,2,3 for 10 cycles each = mean 1.5.
        let mut c = ramp(10);
        c.value = 100; // 100,101,102,103: sum 406 over 4 -> 101.5 -> 101; right: -203
        assert_eq!(box_filter(&mut c, 40), (101, -203));
        assert_eq!(c.steps, 4);
        // A span that ends mid-segment carries the phase into the next call.
        let mut c = ramp(10);
        box_filter(&mut c, 15);
        assert_eq!((c.value, c.phase), (1, 5));
        assert_eq!(box_filter(&mut c, 5), (1, -2));
        // A chip that reports 0 cycles to an edge cannot stall the loop.
        struct Stuck(u32);
        impl Chip for Stuck {
            fn cycles_to_edge(&self) -> u32 {
                0
            }
            fn step(&mut self, c: u32) {
                self.0 += c;
            }
            fn sample(&self) -> (i32, i32) {
                (5, 5)
            }
        }
        let mut s = Stuck(0);
        assert_eq!(box_filter(&mut s, 7), (5, 5));
        assert_eq!(s.0, 7);
    }

    #[test]
    fn render_drives_the_apu_clock_by_the_dmg_cycles_of_the_frames() {
        // The stub APU's frame sequencer runs on the engine's cycles: 44 100 frames = 1 second =
        // a whole number of its 8 192-cycle steps, back at step 0 with a full step to go.
        let mut e = Engine::new(44_100);
        let to_first = e.apu().cycles_to_edge();
        assert_eq!(to_first, 8_192);
        render_frames(&mut e, 44_100);
        assert_eq!(e.apu().cycles_to_edge(), 8_192);
        // After 100 frames the sequencer is where 100 frames of cycles put it (9 510 or 9 511).
        let mut e = Engine::new(44_100);
        render_frames(&mut e, 100);
        let spent = 8_192 * 2 - e.apu().cycles_to_edge();
        assert!(spent == 9_510 || spent == 9_511, "spent {spent}");
    }

    // ---- Sample-level timing with the real voices (public API only) ----

    const TOTAL: usize = 400;

    /// Power on, the wave voice at 256 Hz (period 0x700), level 100 %, both sides, playing a table
    /// of 8s and 15s. No sample is 0, so every frame of the note is non-zero before the high-pass
    /// (§19.5 rule 6 maps digital 0 to 0, so a pulse note's low phase would be silent, and a
    /// mute there would not change the output at once).
    fn note() -> Vec<Timed> {
        let reg = |addr, value| Timed::now(Command::Reg { addr, value });
        let mut v = vec![reg(0x26, 0x80), reg(0x24, 0x77), reg(0x25, 0x44)];
        for i in 0..16u8 {
            v.push(reg(0x30 + i, if i % 2 == 0 { 0x8F } else { 0xF8 }));
        }
        v.extend([
            reg(0x1A, 0x80),
            reg(0x1C, 0x20),
            reg(0x1D, 0x00),
            reg(0x1E, 0x87),
        ]);
        v
    }

    /// Render `TOTAL` frames of the note plus `extra`, in buffers of the sizes in `splits`
    /// (the last size repeats).
    fn render_stream(extra: &[Timed], splits: &[usize]) -> Vec<i16> {
        let mut e = Engine::new(44_100);
        for t in note().iter().chain(extra) {
            assert_eq!(e.push(*t), Ok(()));
        }
        let mut out = vec![0i16; TOTAL * 2];
        let mut done = 0;
        let mut k = 0;
        while done < TOTAL {
            let n = splits[k.min(splits.len() - 1)].min(TOTAL - done);
            k += 1;
            let before = e.frame();
            e.render(&mut out[done * 2..(done + n) * 2]);
            assert_eq!(e.frame(), before + n as u64);
            done += n;
        }
        out
    }

    fn first_difference(a: &[i16], b: &[i16]) -> Option<usize> {
        a.chunks(2).zip(b.chunks(2)).position(|(x, y)| x != y)
    }

    /// Every split pattern of interest for a command stamped at frame `n`.
    fn splits_for(n: usize) -> [Vec<usize>; 5] {
        [
            vec![TOTAL],            // one big buffer
            vec![n, TOTAL],         // `n` exactly at a buffer start
            vec![n - 5, 11, TOTAL], // `n` in the middle of a buffer
            vec![1],                // buffers of one frame
            vec![n + 1, TOTAL],     // `n` is the last frame of a buffer
        ]
    }

    /// The command stamped `Frame(n)` is heard from frame `n` exactly: the frames before it match
    /// a render without it, frame `n` is the first that differs, in every buffer split.
    fn check_first_difference_at(n: usize, cmds: &[Command]) {
        let extra: Vec<Timed> = cmds.iter().map(|c| Timed::at(n as u64, *c)).collect();
        let reference = render_stream(&[], &[TOTAL]);
        assert!(
            reference[..n * 2].iter().any(|s| *s != 0),
            "the note is audible before frame {n}"
        );
        let heard = render_stream(&extra, &[TOTAL]);
        assert_eq!(
            first_difference(&reference, &heard),
            Some(n),
            "frame {n} is the first frame that differs"
        );
        assert_eq!(reference[..n * 2], heard[..n * 2]);
        for splits in splits_for(n) {
            assert_eq!(render_stream(&extra, &splits), heard, "splits {splits:?}");
            assert_eq!(render_stream(&[], &splits), reference, "splits {splits:?}");
        }
    }

    #[test]
    fn a_register_write_at_frame_n_is_heard_from_frame_n_exactly_mute() {
        // NR51 = 0: the panning mutes the voice. Commands apply before frame N's box filter.
        for n in [37, 150, 251] {
            check_first_difference_at(
                n,
                &[Command::Reg {
                    addr: 0x25,
                    value: 0x00,
                }],
            );
        }
    }

    #[test]
    fn a_register_write_at_frame_n_is_heard_from_frame_n_exactly_dac_off() {
        // NR30 = 0 turns the DAC off, which silences the voice at once (§19.5 rule 3).
        for n in [60, 211] {
            check_first_difference_at(
                n,
                &[Command::Reg {
                    addr: 0x1A,
                    value: 0x00,
                }],
            );
        }
    }

    #[test]
    fn an_early_or_late_stamp_moves_the_first_difference_with_it() {
        // The shifted expectation: the same command at N-1 or N+1 first differs there instead.
        let mute = Command::Reg {
            addr: 0x25,
            value: 0x00,
        };
        let reference = render_stream(&[], &[TOTAL]);
        for n in [99usize, 100, 101] {
            let heard = render_stream(&[Timed::at(n as u64, mute)], &[TOTAL]);
            assert_eq!(first_difference(&reference, &heard), Some(n));
        }
    }

    #[test]
    fn a_now_command_pushed_between_buffers_is_heard_from_the_next_frame() {
        let reference = render_stream(&[], &[TOTAL]);
        let mut e = Engine::new(44_100);
        for t in note() {
            e.push(t).unwrap();
        }
        let mut out = vec![0i16; TOTAL * 2];
        e.render(&mut out[..2 * 120]);
        e.push(Timed::now(Command::Reg {
            addr: 0x25,
            value: 0x00,
        }))
        .unwrap();
        e.render(&mut out[2 * 120..]);
        assert_eq!(first_difference(&reference, &out), Some(120));
    }

    #[test]
    fn real_voices_render_bit_identical_twice_and_in_any_buffer_split() {
        let extra = [
            Timed::at(
                30,
                Command::Reg {
                    addr: 0x16,
                    value: 0x40,
                },
            ),
            Timed::at(
                30,
                Command::Reg {
                    addr: 0x17,
                    value: 0xA3,
                },
            ),
            Timed::at(
                30,
                Command::Reg {
                    addr: 0x18,
                    value: 0x00,
                },
            ),
            Timed::at(
                30,
                Command::Reg {
                    addr: 0x19,
                    value: 0x86,
                },
            ),
            Timed::at(
                80,
                Command::Reg {
                    addr: 0x11,
                    value: 0x40,
                },
            ),
            Timed::at(
                120,
                Command::Reg {
                    addr: 0x25,
                    value: 0xFF,
                },
            ),
            Timed::at(
                200,
                Command::Reg {
                    addr: 0x21,
                    value: 0xF1,
                },
            ),
            Timed::at(
                200,
                Command::Reg {
                    addr: 0x22,
                    value: 0x33,
                },
            ),
            Timed::at(
                200,
                Command::Reg {
                    addr: 0x23,
                    value: 0x80,
                },
            ),
            // Out of order on purpose: stamped before an earlier push.
            Timed::at(
                10,
                Command::Reg {
                    addr: 0x24,
                    value: 0x44,
                },
            ),
        ];
        let base = render_stream(&extra, &[TOTAL]);
        assert!(base.iter().any(|s| *s != 0));
        assert_eq!(render_stream(&extra, &[TOTAL]), base, "twice");
        for splits in [vec![1], vec![7], vec![64, 3, 129], vec![399, 1], vec![256]] {
            assert_eq!(render_stream(&extra, &splits), base, "splits {splits:?}");
        }
    }

    // ---- CADR-0067 / §19.5 rule 6: a silent voice outputs 0, so no trigger click ----

    /// Power on, full NR50, every voice to both sides, `output`, then all four voices triggered
    /// with their DAC on at volume 0: pulse 1 and 2 and noise with NRx2 = 0x08 (volume 0,
    /// envelope up, pace 0 = hold), the wave voice with wave RAM all 0 at level 100 %.
    fn silent_voices(output: Output) -> Engine {
        let mut e = Engine::new(44_100);
        let mut reg = |addr, value| e.apply(Command::Reg { addr, value });
        reg(0x26, 0x80);
        reg(0x24, 0x77);
        reg(0x25, 0xFF);
        reg(0x11, 0x80);
        reg(0x12, 0x08);
        reg(0x14, 0x86);
        reg(0x16, 0x80);
        reg(0x17, 0x08);
        reg(0x19, 0x86);
        reg(0x1A, 0x80);
        reg(0x1C, 0x20);
        reg(0x1E, 0x86);
        reg(0x21, 0x08);
        reg(0x22, 0x33);
        reg(0x23, 0x80);
        e.apply(Command::HostOutput(output));
        assert_eq!(e.apu().read(0x26) & 0x0F, 0x0F, "all four voices play");
        e
    }

    /// Render `n` frames and assert that every sample is exactly 0.
    fn assert_silent(e: &mut Engine, n: usize, what: &str) {
        let mut out = vec![0i16; n * 2];
        e.render(&mut out);
        if let Some(i) = out.iter().position(|s| *s != 0) {
            panic!("{what}: sample {i} is {} (a step)", out[i]);
        }
    }

    #[test]
    fn a_trigger_at_volume_0_makes_no_step() {
        for output in [Output::Speaker, Output::Headphones] {
            let mut e = silent_voices(output);
            assert_silent(&mut e, 4_410, "trigger at volume 0");
            // A second trigger while the voices play: still no step.
            e.apply(Command::Reg {
                addr: 0x14,
                value: 0x86,
            });
            assert_silent(&mut e, 4_410, "retrigger at volume 0");
        }
    }

    #[test]
    fn stop_voice_on_a_silent_voice_makes_no_step() {
        for output in [Output::Speaker, Output::Headphones] {
            let mut e = silent_voices(output);
            assert_silent(&mut e, 2_205, "before the stop");
            for v in 0..4 {
                e.apu.stop_voice(v);
                assert_silent(&mut e, 2_205, "after stop_voice");
            }
            assert_eq!(e.apu().read(0x26) & 0x0F, 0, "all four stopped");
            // A song note-off takes the same path.
            e.apply(Command::SongStop);
            assert_silent(&mut e, 2_205, "after SongStop");
        }
    }

    #[test]
    fn dac_off_on_a_silent_voice_makes_no_step() {
        for output in [Output::Speaker, Output::Headphones] {
            let mut e = silent_voices(output);
            assert_silent(&mut e, 2_205, "before DAC off");
            for (addr, value) in [(0x12u8, 0x00u8), (0x17, 0x00), (0x1A, 0x00), (0x21, 0x00)] {
                e.apply(Command::Reg { addr, value });
                assert_silent(&mut e, 2_205, "after DAC off");
            }
            assert_eq!(e.apu().read(0x26) & 0x0F, 0, "DAC off disables at once");
            // DAC on again (no trigger) and power off: no step either.
            e.apply(Command::Reg {
                addr: 0x12,
                value: 0x08,
            });
            e.apply(Command::AllOff);
            assert_silent(&mut e, 2_205, "after DAC on and AllOff");
        }
    }
}
