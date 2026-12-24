//! Frozen hardware flasher and PICOBOOT/OTP contracts (`docs/design/budding.md` §6).
//!
//! All flashing backends (`esp_rom`, `rp_picoboot`, `rp_drive`, and test `fakes`) implement
//! [`Flasher`]. Pure-Rust PICOBOOT and `calc-linux`'s factory rig additionally share
//! [`PicobootOps`], [`OtpRowSpec`], and [`OtpRow`].

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::vec::Vec;
use core::sync::atomic::AtomicBool;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{BudError, BudErrorCode};
use crate::types::{ChipInfo, Family, Progress, VerifiedImage, WriteMode};

/// Maximum number of OTP rows on RP2350 (rows `0x000..=0xFFF`).
pub const RP2350_OTP_ROW_COUNT: u16 = 4096;
/// Maximum 16-bit payload value for an ECC-protected RP2350 OTP row.
pub const OTP_ECC_MAX_VALUE: u32 = 0xFFFF;
/// Maximum 24-bit payload value for a raw (non-ECC) RP2350 OTP row.
pub const OTP_RAW_MAX_VALUE: u32 = 0x00FF_FFFF;

/// Unified flasher contract implemented by every chip backend (`docs/design/budding.md` §6).
///
/// **TB-24-F3 note:** `espflash 4.7`'s `write_bins_to_flash` writes all segments, checks
/// ROM MD5 per segment, and resets the chip on return. `EspRomFlasher` records that state
/// internally so subsequent `verify()` and `restart()` calls succeed idempotently without
/// talking to a board that has already left the loader.
pub trait Flasher {
    /// Silicon family handled by this flasher instance.
    fn family(&self) -> Family;

    /// Query the connected chip's ROM loader for silicon identity, revision, ID, flash, and PSRAM.
    fn identify(&mut self) -> Result<ChipInfo, BudError>;

    /// Write a verified firmware image to the board.
    fn write(
        &mut self,
        img: &VerifiedImage,
        mode: WriteMode,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError>;

    /// Verify the previously written image (ROM MD5, PICOBOOT read-back, or no-op for drive).
    fn verify(&mut self, img: &VerifiedImage) -> Result<(), BudError>;

    /// Restart the chip out of boot mode (clearing any forced download boot on ESP32-S3).
    fn restart(&mut self) -> Result<(), BudError>;
}

/// One validated RP2350 OTP row entry (`picotool otp load` JSON schema).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtpRow {
    /// OTP row index (`0..4096`).
    pub row: u16,
    /// Value to program: 16-bit when `ecc == true`, 24-bit when `ecc == false`.
    pub value: u32,
    /// When `true` (default), program via ECC-protected mode (16-bit value + hardware ECC).
    /// When `false`, program raw 24-bit row data.
    pub ecc: bool,
    /// Optional bitmask restricting which bits may be set (`value & !mask == 0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<u32>,
}

impl OtpRow {
    /// Validate row index, value range, and optional mask against RP2350 OTP hardware limits.
    pub fn validate(&self) -> Result<(), BudError> {
        if self.row >= RP2350_OTP_ROW_COUNT {
            return Err(BudError::new(
                BudErrorCode::Otp,
                format!(
                    "OTP row 0x{:03x} ({}) out of range (max {})",
                    self.row,
                    self.row,
                    RP2350_OTP_ROW_COUNT - 1
                ),
            ));
        }
        let max_val = if self.ecc {
            OTP_ECC_MAX_VALUE
        } else {
            OTP_RAW_MAX_VALUE
        };
        if self.value > max_val {
            return Err(BudError::new(
                BudErrorCode::Otp,
                format!(
                    "OTP row 0x{:03x} value 0x{:x} exceeds {} limit 0x{:x}",
                    self.row,
                    self.value,
                    if self.ecc { "16-bit ECC" } else { "24-bit raw" },
                    max_val
                ),
            ));
        }
        if let Some(mask) = self.mask {
            if mask == 0 || mask > max_val {
                return Err(BudError::new(
                    BudErrorCode::Otp,
                    format!(
                        "OTP row 0x{:03x} mask 0x{:x} out of range (1..=0x{:x})",
                        self.row, mask, max_val
                    ),
                ));
            }
            if self.value & !mask != 0 {
                return Err(BudError::new(
                    BudErrorCode::Otp,
                    format!(
                        "OTP row 0x{:03x} value 0x{:x} sets bits outside mask 0x{:x}",
                        self.row, self.value, mask
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// Validated set of RP2350 OTP rows loaded from `otp-rows.json`.
///
/// This is p'lisp's own numeric-row format. It is NOT picotool's `otp load` schema
/// (`json/schemas/otp-schema.json`): that one is an object keyed by register names or
/// `"<row>:<n>"` strings, and resolving the names needs picotool's register table. A document in
/// that shape is refused (an OTP write cannot be undone, so we never guess what a key means).
///
/// Accepts:
/// - `{"rows": [ ... ]}`
/// - `{"data": [ ... ]}` (alias of `rows`)
/// - `[ ... ]` (top-level array of row objects)
///
/// Each row object accepts decimal integers or `"0x..."` hex strings for `row`, `value`, and
/// optional `mask`, plus optional `ecc: bool` / `raw: bool` (defaults to ECC mode).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtpRowSpec {
    pub rows: Vec<OtpRow>,
}

impl OtpRowSpec {
    /// Parse and validate a `picotool otp load` JSON document.
    pub fn parse_json(bytes: &[u8]) -> Result<Self, BudError> {
        let text = core::str::from_utf8(bytes)
            .map_err(|_| BudError::new(BudErrorCode::BadJson, "otp-rows.json: invalid utf-8"))?;
        let root: Value = serde_json::from_str(text)
            .map_err(|e| BudError::new(BudErrorCode::BadJson, format!("otp-rows.json: {e}")))?;

        let arr = match &root {
            Value::Array(items) => items,
            Value::Object(map) => {
                let list = map.get("rows").or_else(|| map.get("data")).ok_or_else(|| {
                    BudError::new(
                        BudErrorCode::Otp,
                        "otp-rows.json: missing 'rows' or 'data' (picotool's register-name JSON schema is not supported; list numeric rows)",
                    )
                })?;
                list.as_array().ok_or_else(|| {
                    BudError::new(BudErrorCode::Otp, "otp-rows.json: rows must be an array")
                })?
            }
            _ => {
                return Err(BudError::new(
                    BudErrorCode::BadJson,
                    "otp-rows.json: expected object or array",
                ));
            }
        };

        let mut rows = Vec::with_capacity(arr.len());
        for (idx, item) in arr.iter().enumerate() {
            let obj = item.as_object().ok_or_else(|| {
                BudError::new(BudErrorCode::Otp, format!("rows[{idx}]: expected object"))
            })?;

            let row_u64 = parse_u64_field(obj.get("row"), &format!("rows[{idx}].row"))?;
            let row = u16::try_from(row_u64).map_err(|_| {
                BudError::new(
                    BudErrorCode::Otp,
                    format!("rows[{idx}].row: {row_u64} out of range"),
                )
            })?;

            let value_u64 = parse_u64_field(obj.get("value"), &format!("rows[{idx}].value"))?;
            let value = u32::try_from(value_u64).map_err(|_| {
                BudError::new(
                    BudErrorCode::Otp,
                    format!("rows[{idx}].value: {value_u64} out of range"),
                )
            })?;

            let ecc_opt = match obj.get("ecc") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => {
                    return Err(BudError::new(
                        BudErrorCode::Otp,
                        format!("rows[{idx}].ecc: expected bool"),
                    ));
                }
            };
            let raw_opt = match obj.get("raw") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => {
                    return Err(BudError::new(
                        BudErrorCode::Otp,
                        format!("rows[{idx}].raw: expected bool"),
                    ));
                }
            };
            let ecc = match (ecc_opt, raw_opt) {
                (Some(e), Some(r)) if e == r => {
                    return Err(BudError::new(
                        BudErrorCode::Otp,
                        format!("rows[{idx}]: conflicting ecc={e} and raw={r}"),
                    ));
                }
                (Some(e), _) => e,
                (None, Some(r)) => !r,
                (None, None) => true,
            };

            let mask = match obj.get("mask") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let m = parse_u64_value(v, &format!("rows[{idx}].mask"))?;
                    Some(u32::try_from(m).map_err(|_| {
                        BudError::new(
                            BudErrorCode::Otp,
                            format!("rows[{idx}].mask: {m} out of range"),
                        )
                    })?)
                }
            };

            rows.push(OtpRow {
                row,
                value,
                ecc,
                mask,
            });
        }

        let spec = Self { rows };
        spec.validate()?;
        Ok(spec)
    }

    /// Validate all rows: non-empty, valid bounds/masks, and no duplicate row indices.
    pub fn validate(&self) -> Result<(), BudError> {
        if self.rows.is_empty() {
            return Err(BudError::new(
                BudErrorCode::Otp,
                "OTP row spec must contain at least one row",
            ));
        }
        let mut seen = BTreeSet::new();
        for row in &self.rows {
            row.validate()?;
            if !seen.insert(row.row) {
                return Err(BudError::new(
                    BudErrorCode::Otp,
                    format!("duplicate OTP row 0x{:03x}", row.row),
                ));
            }
        }
        Ok(())
    }
}

fn parse_u64_field(v: Option<&Value>, where_: &str) -> Result<u64, BudError> {
    let v = v.ok_or_else(|| BudError::new(BudErrorCode::Otp, format!("{where_}: missing")))?;
    parse_u64_value(v, where_)
}

fn parse_u64_value(v: &Value, where_: &str) -> Result<u64, BudError> {
    match v {
        Value::Number(n) => n.as_u64().ok_or_else(|| {
            BudError::new(
                BudErrorCode::Otp,
                format!("{where_}: expected non-negative integer"),
            )
        }),
        Value::String(s) => {
            let trimmed = s.trim();
            if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u64::from_str_radix(hex, 16).map_err(|_| {
                    BudError::new(BudErrorCode::Otp, format!("{where_}: invalid hex {s:?}"))
                })
            } else {
                trimmed.parse::<u64>().map_err(|_| {
                    BudError::new(
                        BudErrorCode::Otp,
                        format!("{where_}: invalid integer {s:?}"),
                    )
                })
            }
        }
        _ => Err(BudError::new(
            BudErrorCode::Otp,
            format!("{where_}: expected integer or hex string"),
        )),
    }
}

/// High-level PICOBOOT operations shared between `plisp-bud::rp_picoboot` and `calc-linux`.
///
/// Operations accept a cooperative [`AtomicBool`] cancellation flag so `calc-linux`'s
/// `Pending::kill` (rig STOP button) can abort in-flight transfers cleanly.
pub trait PicobootOps {
    /// Query the connected RP2040 / RP2350 over PICOBOOT for its chip identity and ID.
    fn chip_id(&mut self) -> Result<ChipInfo, BudError>;

    /// Validate and flash a UF2 image over PICOBOOT, optionally verifying flash read-back
    /// and rebooting into the newly flashed firmware.
    ///
    /// Returns the board's [`ChipInfo`] (read before reboot so callers like `calc-linux`
    /// can record the flashed `chipid`). Checks `cancel` between operations and returns
    /// [`BudErrorCode::Cancelled`] if set.
    fn flash_uf2(
        &mut self,
        uf2: &[u8],
        verify: bool,
        reboot: bool,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<ChipInfo, BudError>;

    /// Write validated RP2350 OTP rows over PICOBOOT.
    ///
    /// Checks `cancel` before and between row writes and returns [`BudErrorCode::Cancelled`]
    /// if set. Always calls `spec.validate()` before issuing any hardware write.
    fn write_otp_rows(&mut self, spec: &OtpRowSpec, cancel: &AtomicBool) -> Result<(), BudError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otp_row_spec_parses_decimal_and_hex() {
        let json = br#"{
            "rows": [
                {"row": 64, "value": 4660, "ecc": true},
                {"row": "0x0041", "value": "0x00abcdef", "raw": true},
                {"row": "0x42", "value": "0x0003", "mask": "0x000f"}
            ]
        }"#;
        let spec = OtpRowSpec::parse_json(json).expect("valid otp spec");
        assert_eq!(spec.rows.len(), 3);
        assert_eq!(
            spec.rows[0],
            OtpRow {
                row: 64,
                value: 0x1234,
                ecc: true,
                mask: None
            }
        );
        assert_eq!(
            spec.rows[1],
            OtpRow {
                row: 0x41,
                value: 0x00ab_cdef,
                ecc: false,
                mask: None
            }
        );
        assert_eq!(
            spec.rows[2],
            OtpRow {
                row: 0x42,
                value: 0x0003,
                ecc: true,
                mask: Some(0x000f)
            }
        );
    }

    #[test]
    fn otp_row_spec_accepts_picotool_data_key_and_top_level_array() {
        let data_json = br#"{"data": [{"row": "0x0050", "value": "0x1234"}]}"#;
        let spec = OtpRowSpec::parse_json(data_json).expect("data key");
        assert_eq!(spec.rows[0].row, 0x50);
        assert!(spec.rows[0].ecc);

        let arr_json = br#"[{"row": 100, "value": 1}]"#;
        let spec2 = OtpRowSpec::parse_json(arr_json).expect("array");
        assert_eq!(spec2.rows[0].row, 100);
    }

    #[test]
    fn otp_row_spec_rejects_invalid_rows() {
        // Out of range row
        let e = OtpRowSpec::parse_json(br#"{"rows": [{"row": 4096, "value": 1}]}"#).unwrap_err();
        assert_eq!(e.code, BudErrorCode::Otp);

        // Value > 16-bit in ECC mode
        let e =
            OtpRowSpec::parse_json(br#"{"rows": [{"row": 64, "value": "0x10000"}]}"#).unwrap_err();
        assert_eq!(e.code, BudErrorCode::Otp);

        // Value > 24-bit in raw mode
        let e = OtpRowSpec::parse_json(
            br#"{"rows": [{"row": 64, "value": "0x1000000", "raw": true}]}"#,
        )
        .unwrap_err();
        assert_eq!(e.code, BudErrorCode::Otp);

        // Conflicting ecc & raw
        let e = OtpRowSpec::parse_json(
            br#"{"rows": [{"row": 64, "value": 1, "ecc": true, "raw": true}]}"#,
        )
        .unwrap_err();
        assert_eq!(e.code, BudErrorCode::Otp);

        // Bits outside mask
        let e = OtpRowSpec::parse_json(
            br#"{"rows": [{"row": 64, "value": "0x0010", "mask": "0x000f"}]}"#,
        )
        .unwrap_err();
        assert_eq!(e.code, BudErrorCode::Otp);

        // Duplicate rows
        let e = OtpRowSpec::parse_json(
            br#"{"rows": [{"row": 64, "value": 1}, {"row": 64, "value": 2}]}"#,
        )
        .unwrap_err();
        assert_eq!(e.code, BudErrorCode::Otp);

        // Empty rows
        let e = OtpRowSpec::parse_json(br#"{"rows": []}"#).unwrap_err();
        assert_eq!(e.code, BudErrorCode::Otp);
    }
}
