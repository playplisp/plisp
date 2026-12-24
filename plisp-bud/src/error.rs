//! Stable error codes and error type for `plisp-bud`.
//!
//! `BudErrorCode` maps 1:1 to `BudError.code` strings in `web/public/js/bud/manifest.js`
//! so the shared conformance suite (`web/test/fixtures/firmware/vectors.json`) checks both
//! Rust and JavaScript against the exact same codes.

use alloc::string::String;
use core::fmt;
use core::str::FromStr;
use serde::{Deserialize, Serialize};

/// Stable error code matching `web/public/js/bud/manifest.js` `BudError.code` 1:1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BudErrorCode {
    BadKey,
    BadSignature,
    Prehashed,
    UnknownKey,
    BadJson,
    BadFormat,
    BadIndex,
    Downgrade,
    BadManifest,
    NoImage,
    WrongChip,
    TooLittleFlash,
    NeedsPsram,
    BadSize,
    BadHash,
    BadUf2,
    BadUf2Family,
    BadEspImage,
    BadImage,
    BadOffset,
    NotRom,
    NotBootsel,
    Verify,
    Gone,
    Cancelled,
    Io,
    Usb,
    Serial,
    Otp,
}

impl BudErrorCode {
    /// Every error code variant in canonical order.
    pub const ALL: &'static [BudErrorCode] = &[
        Self::BadKey,
        Self::BadSignature,
        Self::Prehashed,
        Self::UnknownKey,
        Self::BadJson,
        Self::BadFormat,
        Self::BadIndex,
        Self::Downgrade,
        Self::BadManifest,
        Self::NoImage,
        Self::WrongChip,
        Self::TooLittleFlash,
        Self::NeedsPsram,
        Self::BadSize,
        Self::BadHash,
        Self::BadUf2,
        Self::BadUf2Family,
        Self::BadEspImage,
        Self::BadImage,
        Self::BadOffset,
        Self::NotRom,
        Self::NotBootsel,
        Self::Verify,
        Self::Gone,
        Self::Cancelled,
        Self::Io,
        Self::Usb,
        Self::Serial,
        Self::Otp,
    ];

    /// Canonical kebab-case code string, matching JS `BudError.code`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BadKey => "bad-key",
            Self::BadSignature => "bad-signature",
            Self::Prehashed => "prehashed",
            Self::UnknownKey => "unknown-key",
            Self::BadJson => "bad-json",
            Self::BadFormat => "bad-format",
            Self::BadIndex => "bad-index",
            Self::Downgrade => "downgrade",
            Self::BadManifest => "bad-manifest",
            Self::NoImage => "no-image",
            Self::WrongChip => "wrong-chip",
            Self::TooLittleFlash => "too-little-flash",
            Self::NeedsPsram => "needs-psram",
            Self::BadSize => "bad-size",
            Self::BadHash => "bad-hash",
            Self::BadUf2 => "bad-uf2",
            Self::BadUf2Family => "bad-uf2-family",
            Self::BadEspImage => "bad-esp-image",
            Self::BadImage => "bad-image",
            Self::BadOffset => "bad-offset",
            Self::NotRom => "not-rom",
            Self::NotBootsel => "not-bootsel",
            Self::Verify => "verify",
            Self::Gone => "gone",
            Self::Cancelled => "cancelled",
            Self::Io => "io",
            Self::Usb => "usb",
            Self::Serial => "serial",
            Self::Otp => "otp",
        }
    }
}

impl fmt::Display for BudErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BudErrorCode {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "bad-key" => Ok(Self::BadKey),
            "bad-signature" => Ok(Self::BadSignature),
            "prehashed" => Ok(Self::Prehashed),
            "unknown-key" => Ok(Self::UnknownKey),
            "bad-json" => Ok(Self::BadJson),
            "bad-format" => Ok(Self::BadFormat),
            "bad-index" => Ok(Self::BadIndex),
            "downgrade" => Ok(Self::Downgrade),
            "bad-manifest" => Ok(Self::BadManifest),
            "no-image" => Ok(Self::NoImage),
            "wrong-chip" => Ok(Self::WrongChip),
            "too-little-flash" => Ok(Self::TooLittleFlash),
            "needs-psram" => Ok(Self::NeedsPsram),
            "bad-size" => Ok(Self::BadSize),
            "bad-hash" => Ok(Self::BadHash),
            "bad-uf2" => Ok(Self::BadUf2),
            "bad-uf2-family" => Ok(Self::BadUf2Family),
            "bad-esp-image" => Ok(Self::BadEspImage),
            "bad-image" => Ok(Self::BadImage),
            "bad-offset" => Ok(Self::BadOffset),
            "not-rom" => Ok(Self::NotRom),
            "not-bootsel" => Ok(Self::NotBootsel),
            "verify" => Ok(Self::Verify),
            "gone" => Ok(Self::Gone),
            "cancelled" => Ok(Self::Cancelled),
            "io" => Ok(Self::Io),
            "usb" => Ok(Self::Usb),
            "serial" => Ok(Self::Serial),
            "otp" => Ok(Self::Otp),
            _ => Err(()),
        }
    }
}

/// Refusal or hardware failure with a stable [`BudErrorCode`] and human-readable detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudError {
    pub code: BudErrorCode,
    pub detail: String,
}

impl BudError {
    /// Construct an error with a code and detail message.
    pub fn new(code: BudErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    /// Construct an error with a code and no extra detail.
    pub const fn from_code(code: BudErrorCode) -> Self {
        Self {
            code,
            detail: String::new(),
        }
    }

    /// The stable error code.
    pub const fn code(&self) -> BudErrorCode {
        self.code
    }

    /// The human-readable detail string (may be empty).
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for BudError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            write!(f, "{}", self.code)
        } else {
            write!(f, "{}: {}", self.code, self.detail)
        }
    }
}

impl core::error::Error for BudError {}

#[cfg(feature = "std")]
impl From<std::io::Error> for BudError {
    fn from(err: std::io::Error) -> Self {
        use alloc::string::ToString;
        Self::new(BudErrorCode::Io, err.to_string())
    }
}

/// Convenience result alias for `plisp-bud`.
pub type BudResult<T> = core::result::Result<T, BudError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_roundtrip_str_and_serde() {
        assert_eq!(BudErrorCode::ALL.len(), 29);
        for &code in BudErrorCode::ALL {
            let s = code.as_str();
            assert_eq!(
                BudErrorCode::from_str(s),
                Ok(code),
                "from_str failed for {s}"
            );
            let json = serde_json::to_string(&code).expect("serialize");
            assert_eq!(json, alloc::format!("\"{s}\""), "serde mismatch for {s}");
            let parsed: BudErrorCode = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(parsed, code);
        }
    }
}
