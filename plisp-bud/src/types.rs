//! Core domain types for `plisp-bud` (`#![no_std]` + `alloc`).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::str::FromStr;
use serde::{Deserialize, Serialize};

use crate::error::{BudError, BudErrorCode};

/// Espressif USB VID (`303a`).
pub const VID_ESPRESSIF: u16 = 0x303a;
/// Espressif built-in USB Serial/JTAG controller PID (`1001`, ESP32-S3 / ESP32-C3).
pub const PID_ESP_USB_SERIAL_JTAG: u16 = 0x1001;

/// pid.codes VID used by p'lisp boards (`1209`).
pub const VID_PLISP: u16 = 0x1209;
/// p'lisp board USB PID (`0001`).
pub const PID_PLISP_BOARD: u16 = 0x0001;

/// Raspberry Pi USB VID (`2e8a`).
pub const VID_RASPBERRY_PI: u16 = 0x2e8a;
/// RP2040 BOOTSEL / PICOBOOT PID (`0003`).
pub const PID_RP2040_BOOT: u16 = 0x0003;
/// RP2350 BOOTSEL / PICOBOOT PID (`000f`).
pub const PID_RP2350_BOOT: u16 = 0x000f;

/// Supported child microcontroller families (`docs/design/budding.md` §1, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Rp2040,
    Rp2350,
    Esp32,
    Esp32s3,
    Esp32c3,
}

impl Family {
    /// Canonical lowercase chip identifier used in manifests and CLI output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rp2040 => "rp2040",
            Self::Rp2350 => "rp2350",
            Self::Esp32 => "esp32",
            Self::Esp32s3 => "esp32s3",
            Self::Esp32c3 => "esp32c3",
        }
    }

    /// True for Raspberry Pi RP2040 / RP2350 chips.
    pub const fn is_rp(self) -> bool {
        matches!(self, Self::Rp2040 | Self::Rp2350)
    }

    /// True for Espressif ESP32-family chips.
    pub const fn is_esp(self) -> bool {
        matches!(self, Self::Esp32 | Self::Esp32s3 | Self::Esp32c3)
    }
}

impl fmt::Display for Family {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Family {
    type Err = BudError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "rp2040" => Ok(Self::Rp2040),
            "rp2350" => Ok(Self::Rp2350),
            "esp32" => Ok(Self::Esp32),
            "esp32s3" => Ok(Self::Esp32s3),
            "esp32c3" => Ok(Self::Esp32c3),
            _ => Err(BudError::new(
                BudErrorCode::WrongChip,
                format!("unsupported chip family {s:?}"),
            )),
        }
    }
}

/// Normalize a USB serial or ESP MAC string for identity comparison (TB-24-F4).
///
/// The ESP32-S3 ROM reports USB serial / MAC with colons and uppercase hex
/// (`70:04:1D:CD:2C:A8`), while p'lisp firmware reports lowercase hex without colons
/// (`70041dcd2ca8`). Comparing normalized values matches the same physical board across
/// ROM and firmware re-enumerations.
pub fn normalize_serial(s: &str) -> String {
    s.chars()
        .filter(|&c| c != ':')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Hardware identity reported by a board's ROM loader (`Flasher::identify`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChipInfo {
    /// Silicon family reported by the ROM.
    pub family: Family,
    /// Chip revision string (e.g. `"0.2"`, `"A2"`, `"B2"`), empty when unavailable.
    pub revision: String,
    /// Normalized chip identifier when the ROM provides one (colon-stripped lowercase hex
    /// MAC for ESP, or `0x...` hex chip ID for RP).
    pub chip_id: Option<String>,
    /// Raw MAC address string if reported by the ROM (e.g. `"70:04:1D:CD:2C:A8"`).
    pub mac: Option<String>,
    /// Total flash capacity in bytes, if reported by the ROM.
    pub flash_bytes: Option<u64>,
    /// Total PSRAM capacity in bytes (`Some(0)` when absent, `None` when unknown).
    pub psram_bytes: Option<u64>,
}

impl ChipInfo {
    /// Format a `chipid: ...` line compatible with `calc-linux::hosted::chip_in`.
    pub fn format_chip_id_line(&self) -> Option<String> {
        let id = self.chip_id.as_deref()?;
        if id.is_empty() {
            return None;
        }
        Some(format!("chipid: {id}"))
    }
}

/// Image packaging kind in `plisp-firmware/1` manifests (`docs/design/budding.md` §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImageKind {
    /// Multi-segment ESP image (bootloader, partition table, otadata, recovery, main).
    /// Preferred over `esp-merged` because it never touches `nvs` (`0x9000..0xD000`).
    EspParts,
    /// UF2 image for RP2040 / RP2350 (512-byte blocks).
    Uf2,
    /// Single merged ESP binary at offset 0 (blank boards only; overwrites `nvs`).
    EspMerged,
}

/// Default image-kind preference order, matching `web/public/js/bud/manifest.js`.
///
/// Parts come before merged so `--rebud` never touches `nvs`.
pub const DEFAULT_KIND_ORDER: &[ImageKind] =
    &[ImageKind::EspParts, ImageKind::Uf2, ImageKind::EspMerged];

impl ImageKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EspParts => "esp-parts",
            Self::Uf2 => "uf2",
            Self::EspMerged => "esp-merged",
        }
    }
}

impl fmt::Display for ImageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ImageKind {
    type Err = BudError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "esp-parts" => Ok(Self::EspParts),
            "uf2" => Ok(Self::Uf2),
            "esp-merged" => Ok(Self::EspMerged),
            _ => Err(BudError::new(
                BudErrorCode::BadManifest,
                format!("unknown image kind {s:?}"),
            )),
        }
    }
}

/// PSRAM requirement declared by a manifest image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PsramRequirement {
    Required,
    Optional,
    #[default]
    None,
}

impl PsramRequirement {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::Optional => "optional",
            Self::None => "none",
        }
    }
}

impl fmt::Display for PsramRequirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Controls whether a write erases the entire flash or only the image's own regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriteMode {
    /// Fresh bud (`docs/design/budding.md` §2): erase the whole flash (including `nvs` and store).
    EraseAll,
    /// Re-bud / update (`--rebud`): write only the image's parts, preserving `nvs` and user state.
    PartsOnly,
}

/// Current phase reported in [`Progress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProgressStage {
    Erasing,
    Writing,
    Verifying,
    Restarting,
}

/// Progress update emitted during [`crate::flasher::Flasher::write`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub stage: ProgressStage,
    pub done: u64,
    pub total: u64,
    pub label: Option<String>,
}

impl Progress {
    pub fn new(stage: ProgressStage, done: u64, total: u64) -> Self {
        Self {
            stage,
            done,
            total,
            label: None,
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// One hash- and offset-verified ESP flash segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSegment {
    pub file: String,
    pub offset: u32,
    pub data: Vec<u8>,
    pub sha256: String,
}

/// Payload carried inside a [`VerifiedImage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifiedPayload {
    /// Multi-part ESP image (CADR-0308 layout: bootloader, partitions, otadata, recovery, main).
    EspParts(Vec<VerifiedSegment>),
    /// Single merged ESP binary at offset 0.
    EspMerged {
        file: String,
        offset: u32,
        data: Vec<u8>,
        sha256: String,
    },
    /// Validated UF2 image for RP2040 / RP2350.
    Uf2 {
        file: String,
        family_id: u32,
        blocks: usize,
        data: Vec<u8>,
        sha256: String,
    },
}

/// A firmware image whose structure, hashes, and chip constraints have been verified
/// before any byte is written to hardware (`docs/design/budding.md` §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedImage {
    pub board: String,
    pub chip: Family,
    pub version: Option<String>,
    pub signed: bool,
    pub min_flash: u64,
    pub psram: PsramRequirement,
    pub payload: VerifiedPayload,
}

impl VerifiedImage {
    /// Packaging kind of this verified image.
    pub const fn kind(&self) -> ImageKind {
        match &self.payload {
            VerifiedPayload::EspParts(_) => ImageKind::EspParts,
            VerifiedPayload::EspMerged { .. } => ImageKind::EspMerged,
            VerifiedPayload::Uf2 { .. } => ImageKind::Uf2,
        }
    }

    /// Total payload byte count across all segments or UF2 blocks.
    pub fn total_bytes(&self) -> u64 {
        match &self.payload {
            VerifiedPayload::EspParts(parts) => parts.iter().map(|p| p.data.len() as u64).sum(),
            VerifiedPayload::EspMerged { data, .. } => data.len() as u64,
            VerifiedPayload::Uf2 { data, .. } => data.len() as u64,
        }
    }

    /// Return `(offset, bytes)` segments for ESP images, or `None` for UF2 images.
    pub fn esp_segments(&self) -> Option<Vec<(u32, &[u8])>> {
        match &self.payload {
            VerifiedPayload::EspParts(parts) => Some(
                parts
                    .iter()
                    .map(|p| (p.offset, p.data.as_slice()))
                    .collect(),
            ),
            VerifiedPayload::EspMerged { offset, data, .. } => {
                Some(alloc::vec![(*offset, data.as_slice())])
            }
            VerifiedPayload::Uf2 { .. } => None,
        }
    }

    /// Return raw UF2 bytes for RP images, or `None` for ESP images.
    pub fn uf2_bytes(&self) -> Option<&[u8]> {
        match &self.payload {
            VerifiedPayload::Uf2 { data, .. } => Some(data.as_slice()),
            _ => None,
        }
    }

    /// Check that a detected chip satisfies this image's silicon, flash, and PSRAM requirements.
    pub fn check_chip(&self, info: &ChipInfo) -> Result<(), BudError> {
        if info.family != self.chip {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "{} is for {}, this is {}",
                    self.board, self.chip, info.family
                ),
            ));
        }
        match info.flash_bytes {
            Some(flash) if flash >= self.min_flash => {}
            Some(flash) => {
                return Err(BudError::new(
                    BudErrorCode::TooLittleFlash,
                    format!("{flash} < {}", self.min_flash),
                ));
            }
            None => {
                return Err(BudError::new(
                    BudErrorCode::TooLittleFlash,
                    format!("flash size unknown; image needs {}", self.min_flash),
                ));
            }
        }
        if self.psram == PsramRequirement::Required && info.psram_bytes == Some(0) {
            return Err(BudError::new(BudErrorCode::NeedsPsram, self.board.clone()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_serial_matches_tb24_f4() {
        assert_eq!(normalize_serial("70:04:1D:CD:2C:A8"), "70041dcd2ca8");
        assert_eq!(normalize_serial("70041dcd2ca8"), "70041dcd2ca8");
        assert_eq!(
            normalize_serial("70:04:1D:CD:2C:A8"),
            normalize_serial("70041dcd2ca8")
        );
    }

    #[test]
    fn chip_info_formats_chipid_line() {
        let info = ChipInfo {
            family: Family::Rp2350,
            revision: "A2".into(),
            chip_id: Some("0x123456789abcdef0".into()),
            mac: None,
            flash_bytes: Some(4 << 20),
            psram_bytes: Some(0),
        };
        assert_eq!(
            info.format_chip_id_line().as_deref(),
            Some("chipid: 0x123456789abcdef0")
        );
    }
}
