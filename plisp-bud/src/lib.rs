//! `plisp-bud`: p'lisp board budding & flashing library (`docs/design/budding.md`, CADR-0298).
//!
//! The core verification modules ([`error`], [`types`], [`flasher`], [`minisign`], [`manifest`],
//! [`uf2`], [`esp_image`]) compile under `#![no_std]` + `alloc` (`--no-default-features`) so
//! `calc-wasm` and embedded tools can share the exact same checks as `plisp-cli`, `plisp-sbc`,
//! and `calc-linux`.
//!
//! Host flashing backends live behind Cargo feature gates:
//! - `esp`: Espressif ROM download / stub flasher (`espflash` + `serialport`, no `libudev`).
//! - `picoboot`: Pure-Rust libusb-free RP2040/RP2350 PICOBOOT + OTP (`nusb`).
//! - `drive`: RP2040/RP2350 BOOTSEL mass-storage `INFO_UF2.TXT` discovery & UF2 writer.
//! - `std`: Local filesystem helpers and hardware test doubles ([`fakes`]).

#![no_std]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod error;
pub mod esp_image;
pub mod flasher;
pub mod manifest;
pub mod minisign;
pub mod types;
pub mod uf2;

#[cfg(feature = "esp")]
pub mod esp_rom;
#[cfg(feature = "std")]
pub mod fakes;
#[cfg(feature = "drive")]
pub mod rp_drive;
#[cfg(feature = "picoboot")]
pub mod rp_picoboot;

pub use error::{BudError, BudErrorCode, BudResult};
pub use flasher::{Flasher, OtpRow, OtpRowSpec, PicobootOps};
pub use minisign::RELEASE_KEYS;
pub use types::{
    ChipInfo, DEFAULT_KIND_ORDER, Family, ImageKind, Progress, ProgressStage, PsramRequirement,
    VerifiedImage, VerifiedPayload, VerifiedSegment, WriteMode, normalize_serial,
};
