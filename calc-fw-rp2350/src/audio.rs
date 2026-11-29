//! Firmware sound: PIO I2S to a MAX98357A and the engine on core 1 (docs/CONTRACTS.md §7.4, §19.3,
//! §19.4, §19.13; S-208). Owned by lane F (SND1-T12). The module builds on the host too (for
//! `cargo test -p calc-fw-rp2350 --lib`); everything that uses embassy-rp or `pio` must be
//! `#[cfg(target_os = "none")]`, because those are device-only dependencies.
//!
//! SND1-T0c stub: no driver, no PIO program, no pin is driven, nothing calls this module. It holds
//! the frozen numbers of §19.13 and the two statics that prove the engine and the command ring are
//! `const`-constructible in place on this target. SND1-T12 writes the PIO I2S program
//! (`pio::pio_asm!`, or `embassy_rp::pio_programs::i2s`), the DMA double buffer, the core-1 loop
//! and the `sound-selftest` boot tone (cargo feature of this crate).
use calc_audio::{Engine, RATE_DEVICE, Spsc, Timed};
use static_cell::ConstStaticCell;
// The PIO program crate SND1-T0c added (Cargo warns on an unused one); SND1-T12 uses `pio_asm!`.
#[cfg(target_os = "none")]
use pio as _;

/// I2S bit clock, PIO side-set base (§19.13).
pub const PIN_BCLK: u8 = 20;
/// I2S word select, side-set base + 1 (§19.13).
pub const PIN_LRCLK: u8 = 21;
/// I2S data, the PIO out pin (§19.13).
pub const PIN_DIN: u8 = 22;
/// Amp SD / mute: reserved, not driven in batch 1 (§19.13). When sound is built, it is held low
/// while the `sound` preference is off: there is no volume slider to cut the amp (CADR-0157).
pub const PIN_AMP_SD_RESERVED: u8 = 27;

/// Output rate of the engine on core 1.
pub const RATE_HZ: u32 = RATE_DEVICE;
/// Stereo frames per DMA buffer; there are two (§19.13). One frame is one 32-bit word, left in
/// the high half.
pub const BUFFER_FRAMES: usize = 256;
/// Capacity of the core 0 → core 1 command ring (§19.3, §19.13).
pub const COMMAND_RING: usize = 64;

/// The engine, placed in RAM at build time (§19.3: never on the core-1 stack). Core 1 takes it
/// once with `ENGINE.take()`.
pub static ENGINE: ConstStaticCell<Engine> = ConstStaticCell::new(Engine::new(RATE_HZ));

/// Core 0 pushes, core 1 pops (exactly one producer and one consumer).
pub static COMMANDS: Spsc<Timed, COMMAND_RING> = Spsc::new();
