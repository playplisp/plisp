//! The engine's commands. Contract: docs/CONTRACTS.md §19.4. Frozen (T0b): every producer (the
//! hosts, the lab, the worklet wire format, the Clojure API of batch 2) speaks these types.
//!
//! A command that names memory past `PCM_POOL_BYTES` / `SONG_BYTES`, a slot other than 0 or 1, a
//! `len` over 16, or a `rate_hz` outside 1 000..=48 000 is ignored by the engine and counts in
//! `Stats::rejected`.

/// When a command takes effect (§19.3): at the next frame rendered, or at the start of frame `n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    Now,
    Frame(u64),
}

/// A command and its time stamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timed {
    pub at: At,
    pub cmd: Command,
}

impl Timed {
    pub const fn now(cmd: Command) -> Timed {
        Timed { at: At::Now, cmd }
    }

    pub const fn at(frame: u64, cmd: Command) -> Timed {
        Timed {
            at: At::Frame(frame),
            cmd,
        }
    }
}

/// The three mixer buses (§19.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Chip,
    Pcm,
    System,
}

/// The output path (§19.7). Host-only (§19.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Output {
    /// Mono fold and a 300 Hz high-pass.
    #[default]
    Speaker,
    /// Stereo and a 10 Hz DC blocker.
    Headphones,
}

/// A sound of the system voice (§19.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemSound {
    Click,
    /// The key tone; the index of the key in `calc_core::keys::ALL_KEYS`, `0..=25`.
    Tone(u8),
}

/// The flags of a `PcmPlay`: bit 0 loop, bit 1 left, bit 2 right (neither L nor R = both).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PcmFlags(pub u8);

impl PcmFlags {
    pub const LOOP: u8 = 1 << 0;
    pub const LEFT: u8 = 1 << 1;
    pub const RIGHT: u8 = 1 << 2;

    pub const fn looped(self) -> bool {
        self.0 & Self::LOOP != 0
    }

    /// Whether the slot plays on the left side (neither L nor R set = both sides).
    pub const fn left(self) -> bool {
        self.0 & (Self::LEFT | Self::RIGHT) == 0 || self.0 & Self::LEFT != 0
    }

    /// Whether the slot plays on the right side (neither L nor R set = both sides).
    pub const fn right(self) -> bool {
        self.0 & (Self::LEFT | Self::RIGHT) == 0 || self.0 & Self::RIGHT != 0
    }
}

/// One engine command (§19.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// An APU register write (§19.5); `addr` is the low byte of `0xFFxx`.
    Reg {
        addr: u8,
        value: u8,
    },
    /// A bus gain, Q15, clamped to `0x8000`.
    BusGain {
        bus: Bus,
        gain: u16,
    },
    /// `len` (at most 16) bytes of i8 samples into the PCM pool at `offset`.
    PcmData {
        offset: u16,
        len: u8,
        data: [u8; 16],
    },
    /// Play `[start, start + len)` of the pool on `slot` (0 = A, 1 = B).
    PcmPlay {
        slot: u8,
        start: u16,
        len: u16,
        rate_hz: u16,
        flags: PcmFlags,
        gain: u16,
    },
    PcmStop {
        slot: u8,
    },
    /// `len` (at most 16) bytes into song memory at `offset`.
    SongData {
        offset: u16,
        len: u8,
        data: [u8; 16],
    },
    /// Decode song memory `[0, len)` and start it (§19.10).
    SongPlay {
        len: u16,
    },
    SongStop,
    /// Decode song memory `[SFX_BASE, SFX_BASE + len)` and play it over the song (§19.10).
    SfxPlay {
        len: u16,
    },
    System(SystemSound),
    SystemStop,
    /// NR52 off then on; PCM, song and system stop.
    AllOff,
    /// Master volume, Q15. Host-only (§19.3).
    HostMaster {
        gain: u16,
    },
    /// The output path. Host-only.
    HostOutput(Output),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_flags_route_both_sides_when_neither_is_set() {
        assert!(PcmFlags(0).left() && PcmFlags(0).right());
        assert!(PcmFlags(PcmFlags::LEFT).left() && !PcmFlags(PcmFlags::LEFT).right());
        assert!(!PcmFlags(PcmFlags::RIGHT).left() && PcmFlags(PcmFlags::RIGHT).right());
        let both = PcmFlags(PcmFlags::LEFT | PcmFlags::RIGHT | PcmFlags::LOOP);
        assert!(both.left() && both.right() && both.looped());
        assert!(!PcmFlags(PcmFlags::LEFT).looped());
    }

    #[test]
    fn timed_constructors() {
        assert_eq!(Timed::now(Command::AllOff).at, At::Now);
        assert_eq!(Timed::at(7, Command::SongStop).at, At::Frame(7));
    }
}
