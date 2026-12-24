//! ESP32-family image header checks and `parts.json` schema (`#![no_std]` + `alloc`).
//!
//! Covers:
//! - ESP-IDF image header magic (`0xE9`) and extended-header chip ID verification.
//! - 4 KiB sector alignment, non-overlap, flash-size bounds, and `nvs` (`0x9000..0xD000`)
//!   preservation checks for `--rebud` (`WriteMode::PartsOnly`).
//! - TB-24 `parts.json` directory schema produced by `tools/first-flash.sh` (CADR-0308).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{BudError, BudErrorCode};
use crate::manifest::{check_file, is_valid_file_path, is_valid_hex64};
use crate::minisign::hex_encode;
use crate::types::{Family, PsramRequirement, VerifiedImage, VerifiedPayload, VerifiedSegment};

/// ESP-IDF image header magic byte (`0xE9`).
pub const ESP_IMAGE_MAGIC: u8 = 0xE9;
/// Minimum ESP-IDF image header length (8-byte common header + 16-byte extended header).
pub const ESP_IMAGE_HEADER_LEN: usize = 24;
/// ESP32 SPI flash erase sector size (4 KiB).
pub const ESP_SECTOR_SIZE: u32 = 0x1000;

/// Start offset of the `nvs` partition in the CADR-0308 layout (Wi-Fi, pairing key, name).
pub const ESP_NVS_OFFSET: u32 = 0x9000;
/// Length of the `nvs` partition (`0x9000..0xD000`).
pub const ESP_NVS_LEN: u32 = 0x4000;

/// Standard CADR-0308 ESP32-S3 partition offsets.
pub const ESP32S3_BOOTLOADER_OFFSET: u32 = 0x0000;
pub const ESP32S3_PARTITIONS_OFFSET: u32 = 0x8000;
pub const ESP32S3_OTADATA_OFFSET: u32 = 0xd000;
pub const ESP32S3_RECOVERY_OFFSET: u32 = 0x1_0000;
pub const ESP32S3_MAIN_OFFSET: u32 = 0x5_0000;

/// ESP-IDF extended header chip IDs.
pub const ESP_CHIP_ID_ESP32: u16 = 0x0000;
pub const ESP_CHIP_ID_ESP32C3: u16 = 0x0005;
pub const ESP_CHIP_ID_ESP32S3: u16 = 0x0009;

/// Parsed ESP-IDF binary image header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EspImageHeader {
    pub segment_count: u8,
    pub spi_mode: u8,
    pub spi_speed_size: u8,
    pub entry_addr: u32,
    pub chip_id: u16,
}

impl EspImageHeader {
    /// Map the header's `chip_id` to a supported [`Family`], if recognized.
    pub const fn family(self) -> Option<Family> {
        match self.chip_id {
            ESP_CHIP_ID_ESP32 => Some(Family::Esp32),
            ESP_CHIP_ID_ESP32C3 => Some(Family::Esp32c3),
            ESP_CHIP_ID_ESP32S3 => Some(Family::Esp32s3),
            _ => None,
        }
    }
}

/// Parse an ESP-IDF image header from the start of `bytes`.
pub fn parse_esp_image_header(bytes: &[u8]) -> Result<EspImageHeader, BudError> {
    if bytes.len() < ESP_IMAGE_HEADER_LEN {
        return Err(BudError::new(
            BudErrorCode::BadEspImage,
            format!("image too short ({} bytes)", bytes.len()),
        ));
    }
    if bytes[0] != ESP_IMAGE_MAGIC {
        return Err(BudError::new(
            BudErrorCode::BadEspImage,
            format!("bad ESP image magic 0x{:02x} (expected 0xe9)", bytes[0]),
        ));
    }
    let segment_count = bytes[1];
    if segment_count == 0 || segment_count > 16 {
        return Err(BudError::new(
            BudErrorCode::BadEspImage,
            format!("invalid ESP segment count {segment_count}"),
        ));
    }
    let entry_addr = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let chip_id = u16::from_le_bytes([bytes[12], bytes[13]]);
    Ok(EspImageHeader {
        segment_count,
        spi_mode: bytes[2],
        spi_speed_size: bytes[3],
        entry_addr,
        chip_id,
    })
}

/// Verify an ESP-IDF binary header against `expected_chip`.
///
/// For classic ESP32 merged binaries (which place the bootloader at `0x1000` with `0xFF`
/// padding at `0x0..0x1000`), pass the bootloader slice or use [`check_esp_merged_header`].
pub fn check_esp_image_header(
    bytes: &[u8],
    expected_chip: Family,
) -> Result<EspImageHeader, BudError> {
    if !expected_chip.is_esp() {
        return Err(BudError::new(
            BudErrorCode::WrongChip,
            format!("{expected_chip} is not an ESP chip"),
        ));
    }
    let hdr = parse_esp_image_header(bytes)?;
    if let Some(found) = hdr.family()
        && found != expected_chip
    {
        return Err(BudError::new(
            BudErrorCode::WrongChip,
            format!("ESP image header is for {found}, expected {expected_chip}"),
        ));
    }
    Ok(hdr)
}

/// Check the bootloader header inside a merged ESP binary flashed at offset `0`.
///
/// ESP32-S3 and ESP32-C3 bootloaders live at offset `0x0`; classic ESP32 bootloaders live
/// at offset `0x1000` (with `0xFF` padding in `0x0..0x1000`).
pub fn check_esp_merged_header(
    bytes: &[u8],
    expected_chip: Family,
) -> Result<EspImageHeader, BudError> {
    if !expected_chip.is_esp() {
        return Err(BudError::new(
            BudErrorCode::WrongChip,
            format!("{expected_chip} is not an ESP chip"),
        ));
    }
    let slice = if expected_chip == Family::Esp32
        && bytes.len() >= 0x1000 + ESP_IMAGE_HEADER_LEN
        && bytes[0] == 0xFF
    {
        &bytes[0x1000..]
    } else {
        bytes
    };
    check_esp_image_header(slice, expected_chip)
}

/// True if the byte range `[offset, offset + len)` overlaps the `nvs` partition (`0x9000..0xD000`).
pub const fn overlaps_nvs(offset: u32, len: u64) -> bool {
    let start = offset as u64;
    let end = start.saturating_add(len);
    let nvs_start = ESP_NVS_OFFSET as u64;
    let nvs_end = (ESP_NVS_OFFSET + ESP_NVS_LEN) as u64;
    start < nvs_end && end > nvs_start
}

/// Validate ESP segment offsets, lengths, non-overlap, flash ceiling, and optional NVS protection.
pub fn check_esp_segments_layout(
    segments: &[(u32, usize)],
    flash_limit: u64,
    preserve_nvs: bool,
) -> Result<(), BudError> {
    if segments.is_empty() {
        return Err(BudError::new(
            BudErrorCode::BadEspImage,
            "ESP image has no segments",
        ));
    }
    let mut sorted: Vec<(u32, u64)> = Vec::with_capacity(segments.len());
    for &(offset, len) in segments {
        if len == 0 {
            return Err(BudError::new(
                BudErrorCode::BadEspImage,
                format!("empty ESP segment at 0x{offset:x}"),
            ));
        }
        if !offset.is_multiple_of(ESP_SECTOR_SIZE) {
            return Err(BudError::new(
                BudErrorCode::BadOffset,
                format!("0x{offset:x} is not 4 KiB sector-aligned"),
            ));
        }
        let len_u64 = len as u64;
        if preserve_nvs && overlaps_nvs(offset, len_u64) {
            return Err(BudError::new(
                BudErrorCode::BadOffset,
                format!("segment at 0x{offset:x} ({len} B) overlaps nvs (0x9000..0xd000)"),
            ));
        }
        let end = (offset as u64).checked_add(len_u64).ok_or_else(|| {
            BudError::new(BudErrorCode::BadOffset, format!("0x{offset:x} overflows"))
        })?;
        if end > flash_limit {
            return Err(BudError::new(
                BudErrorCode::TooLittleFlash,
                format!("segment at 0x{offset:x} ends at 0x{end:x} > flash 0x{flash_limit:x}"),
            ));
        }
        sorted.push((offset, len_u64));
    }
    sorted.sort_by_key(|&(off, _)| off);
    for pair in sorted.windows(2) {
        let (off0, len0) = pair[0];
        let (off1, _) = pair[1];
        if (off0 as u64) + len0 > off1 as u64 {
            return Err(BudError::new(
                BudErrorCode::BadEspImage,
                format!("ESP segments overlap at 0x{off0:x} and 0x{off1:x}"),
            ));
        }
    }
    Ok(())
}

/// One entry in a developer `parts.json` directory (`tools/first-flash.sh`, TB-24).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartsFileEntry {
    pub file: String,
    pub offset: u32,
    pub size: u64,
    pub sha256: String,
}

/// Parsed `parts.json` descriptor produced by `tools/first-flash.sh` (TB-24 / CADR-0308).
///
/// Used by `plisp device bud --image <dir> --unsigned` for local developer builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartsFile {
    pub board: String,
    pub chip: Family,
    pub min_flash: u64,
    pub psram: PsramRequirement,
    pub parts: Vec<PartsFileEntry>,
}

impl PartsFile {
    /// Parse and structurally validate `parts.json` bytes (`#![no_std]` + `alloc`).
    pub fn parse_json(bytes: &[u8]) -> Result<Self, BudError> {
        let text = core::str::from_utf8(bytes)
            .map_err(|_| BudError::new(BudErrorCode::BadJson, "parts.json: invalid utf-8"))?;
        let root: Value = serde_json::from_str(text)
            .map_err(|e| BudError::new(BudErrorCode::BadJson, format!("parts.json: {e}")))?;
        let obj = root
            .as_object()
            .ok_or_else(|| BudError::new(BudErrorCode::BadJson, "parts.json: not an object"))?;

        let board = obj
            .get("board")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .into();

        let chip_str = obj
            .get("chip")
            .and_then(Value::as_str)
            .ok_or_else(|| BudError::new(BudErrorCode::BadEspImage, "parts.json: missing chip"))?;
        let chip: Family = chip_str.parse()?;
        if !chip.is_esp() {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!("parts.json chip {chip} is not an ESP family"),
            ));
        }

        let min_flash = match obj.get("min_flash") {
            None | Some(Value::Null) => 4 << 20, // TB-24 default (4 MiB)
            Some(v) => v.as_u64().filter(|&n| n > 0).ok_or_else(|| {
                BudError::new(BudErrorCode::BadEspImage, "parts.json: bad min_flash")
            })?,
        };

        let psram = match obj.get("psram") {
            None | Some(Value::Null) => PsramRequirement::Optional,
            Some(Value::String(s)) => match s.as_str() {
                "required" => PsramRequirement::Required,
                "optional" => PsramRequirement::Optional,
                "none" => PsramRequirement::None,
                _ => {
                    return Err(BudError::new(
                        BudErrorCode::BadEspImage,
                        format!("parts.json: invalid psram {s:?}"),
                    ));
                }
            },
            Some(_) => {
                return Err(BudError::new(
                    BudErrorCode::BadEspImage,
                    "parts.json: psram must be a string",
                ));
            }
        };

        let arr = obj
            .get("parts")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
            .ok_or_else(|| BudError::new(BudErrorCode::BadEspImage, "parts.json: missing parts"))?;

        let mut parts = Vec::with_capacity(arr.len());
        for (i, item) in arr.iter().enumerate() {
            let p = item.as_object().ok_or_else(|| {
                BudError::new(
                    BudErrorCode::BadEspImage,
                    format!("parts[{i}]: expected object"),
                )
            })?;
            let file = p
                .get("file")
                .and_then(Value::as_str)
                .filter(|f| is_valid_file_path(f))
                .ok_or_else(|| {
                    BudError::new(BudErrorCode::BadEspImage, format!("parts[{i}].file"))
                })?;
            let sha256 = p
                .get("sha256")
                .and_then(Value::as_str)
                .filter(|h| is_valid_hex64(h))
                .ok_or_else(|| {
                    BudError::new(BudErrorCode::BadEspImage, format!("parts[{i}].sha256"))
                })?;
            let size = p
                .get("size")
                .and_then(Value::as_u64)
                .filter(|&n| n > 0)
                .ok_or_else(|| {
                    BudError::new(BudErrorCode::BadEspImage, format!("parts[{i}].size"))
                })?;
            let offset = parse_offset_field(p.get("offset"), &format!("parts[{i}].offset"))?;
            parts.push(PartsFileEntry {
                file: file.into(),
                offset,
                size,
                sha256: sha256.into(),
            });
        }

        let layout: Vec<(u32, usize)> = parts
            .iter()
            .map(|p| {
                let len = usize::try_from(p.size).map_err(|_| {
                    BudError::new(BudErrorCode::BadSize, format!("{}: size overflow", p.file))
                })?;
                Ok((p.offset, len))
            })
            .collect::<Result<_, BudError>>()?;
        check_esp_segments_layout(&layout, min_flash, false)?;

        Ok(Self {
            board,
            chip,
            min_flash,
            psram,
            parts,
        })
    }

    /// Load and SHA-256-verify every part via `read_part`, returning an unsigned [`VerifiedImage`].
    pub fn verify_parts<F>(&self, mut read_part: F) -> Result<VerifiedImage, BudError>
    where
        F: FnMut(&str) -> Result<Vec<u8>, BudError>,
    {
        let mut segments = Vec::with_capacity(self.parts.len());
        for p in &self.parts {
            let data = read_part(&p.file)?;
            check_file(&p.file, p.size, &p.sha256, &data)?;
            segments.push(VerifiedSegment {
                file: p.file.clone(),
                offset: p.offset,
                data,
                sha256: p.sha256.clone(),
            });
        }
        Ok(VerifiedImage {
            board: self.board.clone(),
            chip: self.chip,
            version: None,
            signed: false,
            min_flash: self.min_flash,
            psram: self.psram,
            payload: VerifiedPayload::EspParts(segments),
        })
    }
}

/// Build an unsigned [`VerifiedImage`] from a local merged ESP `.bin` file after checking its header.
pub fn verify_unsigned_esp_merged(
    board: impl Into<String>,
    chip: Family,
    file: impl Into<String>,
    data: Vec<u8>,
    min_flash: u64,
    psram: PsramRequirement,
) -> Result<VerifiedImage, BudError> {
    if data.is_empty() {
        return Err(BudError::new(BudErrorCode::BadEspImage, "empty ESP image"));
    }
    check_esp_merged_header(&data, chip)?;
    if data.len() as u64 > min_flash {
        return Err(BudError::new(
            BudErrorCode::TooLittleFlash,
            format!("image {} bytes exceeds min_flash {}", data.len(), min_flash),
        ));
    }
    let sha256 = hex_encode(&Sha256::digest(&data));
    Ok(VerifiedImage {
        board: board.into(),
        chip,
        version: None,
        signed: false,
        min_flash,
        psram,
        payload: VerifiedPayload::EspMerged {
            file: file.into(),
            offset: 0,
            data,
            sha256,
        },
    })
}

fn parse_offset_field(v: Option<&Value>, where_: &str) -> Result<u32, BudError> {
    let v =
        v.ok_or_else(|| BudError::new(BudErrorCode::BadOffset, format!("{where_}: missing")))?;
    let n = match v {
        Value::Number(n) => n.as_u64().ok_or_else(|| {
            BudError::new(
                BudErrorCode::BadOffset,
                format!("{where_}: invalid integer"),
            )
        })?,
        Value::String(s) => {
            let trimmed = s.trim();
            if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u64::from_str_radix(hex, 16).map_err(|_| {
                    BudError::new(BudErrorCode::BadOffset, format!("{where_}: bad hex {s:?}"))
                })?
            } else {
                trimmed.parse::<u64>().map_err(|_| {
                    BudError::new(BudErrorCode::BadOffset, format!("{where_}: bad int {s:?}"))
                })?
            }
        }
        _ => {
            return Err(BudError::new(
                BudErrorCode::BadOffset,
                format!("{where_}: expected integer or hex"),
            ));
        }
    };
    u32::try_from(n).map_err(|_| {
        BudError::new(
            BudErrorCode::BadOffset,
            format!("{where_}: 0x{n:x} overflows u32"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn fake_esp_header(chip_id: u16) -> Vec<u8> {
        let mut b = vec![0u8; 64];
        b[0] = ESP_IMAGE_MAGIC;
        b[1] = 2; // segment count
        b[12..14].copy_from_slice(&chip_id.to_le_bytes());
        b
    }

    #[test]
    fn parses_esp_image_header_and_detects_wrong_chip() {
        let s3 = fake_esp_header(ESP_CHIP_ID_ESP32S3);
        let hdr = check_esp_image_header(&s3, Family::Esp32s3).expect("valid s3 header");
        assert_eq!(hdr.family(), Some(Family::Esp32s3));

        let err = check_esp_image_header(&s3, Family::Esp32c3).unwrap_err();
        assert_eq!(err.code, BudErrorCode::WrongChip);

        let bad_magic = vec![0x00u8; 32];
        assert_eq!(
            parse_esp_image_header(&bad_magic).unwrap_err().code,
            BudErrorCode::BadEspImage
        );
    }

    #[test]
    fn enforces_alignment_overlap_and_nvs_preservation() {
        // CADR-0308 layout never touches nvs (0x9000..0xd000).
        let cadr0308 = [
            (ESP32S3_BOOTLOADER_OFFSET, 0x5000),
            (ESP32S3_PARTITIONS_OFFSET, 0x1000),
            (ESP32S3_OTADATA_OFFSET, 0x2000),
            (ESP32S3_RECOVERY_OFFSET, 0x2_0000),
            (ESP32S3_MAIN_OFFSET, 0x10_0000),
        ];
        check_esp_segments_layout(&cadr0308, 4 << 20, true).expect("CADR-0308 preserves nvs");

        // Touching nvs is rejected when preserve_nvs = true.
        let touches_nvs = [(0x9000, 0x1000)];
        assert_eq!(
            check_esp_segments_layout(&touches_nvs, 4 << 20, true)
                .unwrap_err()
                .code,
            BudErrorCode::BadOffset
        );

        // Unaligned offset rejected.
        assert_eq!(
            check_esp_segments_layout(&[(0x100, 16)], 4 << 20, false)
                .unwrap_err()
                .code,
            BudErrorCode::BadOffset
        );

        // Overlap rejected.
        assert_eq!(
            check_esp_segments_layout(&[(0x0, 0x9000), (0x8000, 0x1000)], 4 << 20, false)
                .unwrap_err()
                .code,
            BudErrorCode::BadEspImage
        );
    }

    #[test]
    fn parts_json_parses_and_verifies_hashes() {
        let data = fake_esp_header(ESP_CHIP_ID_ESP32S3);
        let hash = hex_encode(&Sha256::digest(&data));
        let json = format!(
            r#"{{
                "board": "esp32s3-feather",
                "chip": "esp32s3",
                "parts": [
                    {{"file": "bootloader.bin", "offset": "0x0", "size": {}, "sha256": "{}"}}
                ]
            }}"#,
            data.len(),
            hash
        );
        let pf = PartsFile::parse_json(json.as_bytes()).expect("parse parts.json");
        assert_eq!(pf.board, "esp32s3-feather");
        assert_eq!(pf.chip, Family::Esp32s3);
        assert_eq!(pf.min_flash, 4 << 20);

        let verified = pf
            .verify_parts(|name| {
                assert_eq!(name, "bootloader.bin");
                Ok(data.clone())
            })
            .expect("verify parts");
        assert!(!verified.signed);
        assert_eq!(verified.total_bytes(), data.len() as u64);
    }
}
