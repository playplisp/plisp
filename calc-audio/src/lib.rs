//! The fantasy APU: the four Game Boy DMG voices, Stream B (two PCM slots), the system voice and
//! the mixer, in one integer-only engine. Contract: docs/CONTRACTS.md §19. Design:
//! docs/design/sound-system.md. Lead-owned and frozen (T0b): this file is the module list, the
//! re-exports and the constants. Module owners are in §19.1.
//!
//! Rules (§19.2): no `f32`/`f64`, no allocation, no panics in `render`, deterministic output, and
//! `unsafe` only in `queue.rs`.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]
#![deny(clippy::float_arithmetic)] // §19.2 rule 1

pub mod apu;
pub mod cmd;
pub mod engine;
pub mod mixer;
pub mod pcm;
pub mod queue;
pub mod sfx;
pub mod song;
pub mod system;
pub mod wire;

pub use apu::frame::{FrameEvents, FrameSeq};
pub use apu::{Apu, Channel};
pub use cmd::{At, Bus, Command, Output, PcmFlags, SystemSound, Timed};
pub use engine::{Engine, Stats};
pub use mixer::{Mixer, slider_to_q15};
pub use pcm::PcmPlayer;
pub use queue::Spsc;
pub use song::{SongError, SongPlayer};
pub use system::SystemVoice;
pub use wire::WireError;

/// The DMG master clock. The APU runs on it at every output rate (S-205).
pub const DMG_CLOCK_HZ: u32 = 4_194_304;
/// The device output rate (firmware, §19.13).
pub const RATE_DEVICE: u32 = 44_100;
/// `Engine::new` clamps its rate to `RATE_MIN..=RATE_MAX`.
pub const RATE_MIN: u32 = 8_000;
pub const RATE_MAX: u32 = 96_000;
/// The shared PCM sample pool (both slots read it), in bytes (S-211).
pub const PCM_POOL_BYTES: usize = 8_192;
/// Song memory, in bytes (S-211).
pub const SONG_BYTES: usize = 4_096;
/// Where a sound effect's bytes go in song memory; a song stays under it (§19.10).
pub const SFX_BASE: usize = 3_584;
/// The engine's own pending command ring, in entries (S-211).
pub const PENDING_CAP: usize = 64;
/// The largest wire batch, in bytes (§19.11).
pub const WIRE_BATCH_MAX: usize = 4_096;

#[cfg(test)]
mod tests {
    use super::*;

    // Compile-time: the constants agree with each other.
    const _: () = {
        assert!(RATE_MIN <= RATE_DEVICE && RATE_DEVICE <= RATE_MAX);
        // u16 offsets in PcmData / SongData must reach the whole of each memory.
        assert!(PCM_POOL_BYTES <= u16::MAX as usize + 1);
        assert!(SONG_BYTES <= u16::MAX as usize + 1);
        assert!(PENDING_CAP.is_power_of_two());
    };

    #[test]
    fn timed_is_forty_bytes() {
        // §19.3 sizes the ring from this; a bigger `Command` breaks the 16 KB budget.
        assert_eq!(core::mem::size_of::<Timed>(), 40);
    }
}
