//! Signed firmware index & manifest verification (`#![no_std]` + `alloc`).
//!
//! Implements the exact same schema, downgrade guard, image selection, and SHA-256 checks
//! as `web/public/js/bud/manifest.js` (`docs/design/budding.md` §5, CADR-0298, CADR-0309).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{BudError, BudErrorCode};
use crate::minisign::{PublicKey, hex_encode, verify_signed};
use crate::types::{
    DEFAULT_KIND_ORDER, Family, ImageKind, PsramRequirement, VerifiedImage, VerifiedPayload,
    VerifiedSegment,
};
use crate::uf2::{check_uf2, uf2_family_from_name};

/// Expected `format` string for `manifest.json`.
pub const MANIFEST_FORMAT: &str = "plisp-firmware/1";
/// Expected `format` string for `index.json`.
pub const INDEX_FORMAT: &str = "plisp-firmware-index/1";

/// Signed `/firmware/index.json` release index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseIndex {
    pub format: String,
    pub serial: u64,
    pub latest: String,
    pub versions: Vec<String>,
}

/// One part inside an `esp-parts` manifest image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestPart {
    pub file: String,
    pub offset: u32,
    pub size: u64,
    pub sha256: String,
}

impl ManifestPart {
    /// Verify `bytes` against this part's expected size and SHA-256.
    pub fn check_bytes(&self, bytes: &[u8]) -> Result<(), BudError> {
        check_file(&self.file, self.size, &self.sha256, bytes)
    }
}

/// One board image entry inside `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestImage {
    pub board: String,
    pub chip: Family,
    pub kind: ImageKind,
    pub min_flash: u64,
    #[serde(default)]
    pub psram: PsramRequirement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<ManifestPart>,
}

impl ManifestImage {
    /// Verify `bytes` against a single-file (`uf2` or `esp-merged`) manifest entry.
    pub fn check_bytes(&self, bytes: &[u8]) -> Result<(), BudError> {
        let (Some(file), Some(size), Some(sha256)) =
            (self.file.as_deref(), self.size, self.sha256.as_deref())
        else {
            return Err(BudError::new(
                BudErrorCode::BadManifest,
                format!("{} ({}) has no single file entry", self.board, self.kind),
            ));
        };
        check_file(file, size, sha256, bytes)
    }
}

/// Signed `/firmware/<version>/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub images: Vec<ManifestImage>,
}

/// Hardware query passed to [`pick_image`], matching `web/public/js/bud/manifest.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickQuery<'a> {
    pub board: &'a str,
    pub chip: &'a str,
    /// Detected flash capacity in bytes (`None` when unknown -> `too-little-flash`).
    pub flash: Option<u64>,
    /// Detected PSRAM capacity in bytes (`0` when absent).
    pub psram: u64,
}

impl<'a> PickQuery<'a> {
    /// Construct a [`PickQuery`] from a target board name and detected [`crate::types::ChipInfo`].
    pub fn from_chip_info(board: &'a str, info: &crate::types::ChipInfo) -> Self {
        Self {
            board,
            chip: info.family.as_str(),
            flash: info.flash_bytes,
            psram: info.psram_bytes.unwrap_or(u64::MAX),
        }
    }
}

/// Validate a semantic version string matching `/^\d+\.\d+\.\d+(-[a-z0-9.]+)?$/`.
pub fn is_valid_version(s: &str) -> bool {
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (s, None),
    };
    let mut parts = core.split('.');
    let Some(maj) = parts.next() else {
        return false;
    };
    let Some(min) = parts.next() else {
        return false;
    };
    let Some(pat) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    if !digits(maj) || !digits(min) || !digits(pat) {
        return false;
    }
    if let Some(p) = pre
        && (p.is_empty()
            || !p
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.'))
    {
        return false;
    }
    true
}

/// Validate a 64-character lowercase hexadecimal SHA-256 digest (`/^[0-9a-f]{64}$/`).
pub fn is_valid_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validate a board/chip identifier (`/^[a-z0-9][a-z0-9-]{0,40}$/`).
pub fn is_valid_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 41 {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Validate a relative firmware file path (`/^[a-z0-9][a-z0-9._-]{0,80}(\/[a-z0-9][a-z0-9._-]{0,80})?$/`).
pub fn is_valid_file_path(s: &str) -> bool {
    let seg_ok = |seg: &str| {
        let b = seg.as_bytes();
        if b.is_empty() || b.len() > 81 {
            return false;
        }
        if !(b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
            return false;
        }
        b[1..].iter().all(|&c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
    };
    let mut parts = s.split('/');
    let Some(first) = parts.next() else {
        return false;
    };
    if !seg_ok(first) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(second) => parts.next().is_none() && seg_ok(second),
    }
}

fn parse_json_object(bytes: &[u8], what: &str) -> Result<serde_json::Map<String, Value>, BudError> {
    let text =
        core::str::from_utf8(bytes).map_err(|_| BudError::new(BudErrorCode::BadJson, what))?;
    let val: Value =
        serde_json::from_str(text).map_err(|_| BudError::new(BudErrorCode::BadJson, what))?;
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(BudError::new(
            BudErrorCode::BadJson,
            format!("{what}: not an object"),
        )),
    }
}

fn check_part_fields(
    obj: &serde_json::Map<String, Value>,
    where_: &str,
) -> Result<(String, u64, String), BudError> {
    let file = obj
        .get("file")
        .and_then(Value::as_str)
        .filter(|s| is_valid_file_path(s))
        .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, format!("{where_}.file")))?;
    let sha256 = obj
        .get("sha256")
        .and_then(Value::as_str)
        .filter(|s| is_valid_hex64(s))
        .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, format!("{where_}.sha256")))?;
    let size = obj
        .get("size")
        .and_then(Value::as_u64)
        .filter(|&n| n >= 1)
        .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, format!("{where_}.size")))?;
    Ok((String::from(file), size, String::from(sha256)))
}

/// Verify signature, parse, and validate `/firmware/index.json` against `highest_serial`.
///
/// Mirrors `readIndex(bytes, sigText, { keys, highest })` in `web/public/js/bud/manifest.js`.
pub fn read_index(
    bytes: &[u8],
    sig_text: &str,
    keys: &[PublicKey],
    highest_serial: u64,
) -> Result<ReleaseIndex, BudError> {
    verify_signed(bytes, sig_text, keys)?;
    let obj = parse_json_object(bytes, "index")?;

    let format = obj.get("format").and_then(Value::as_str).unwrap_or("");
    if format != INDEX_FORMAT {
        return Err(BudError::new(BudErrorCode::BadFormat, format));
    }

    let serial = obj
        .get("serial")
        .and_then(Value::as_u64)
        .filter(|&n| n >= 1)
        .ok_or_else(|| BudError::new(BudErrorCode::BadIndex, "serial"))?;

    let versions_val = obj
        .get("versions")
        .and_then(Value::as_array)
        .ok_or_else(|| BudError::new(BudErrorCode::BadIndex, "versions"))?;
    let mut versions = Vec::with_capacity(versions_val.len());
    for v in versions_val {
        let Some(s) = v.as_str().filter(|s| is_valid_version(s)) else {
            return Err(BudError::new(BudErrorCode::BadIndex, "versions"));
        };
        versions.push(String::from(s));
    }

    let latest = obj
        .get("latest")
        .and_then(Value::as_str)
        .filter(|l| versions.iter().any(|v| v == l))
        .ok_or_else(|| BudError::new(BudErrorCode::BadIndex, "latest"))?;

    if serial < highest_serial {
        return Err(BudError::new(
            BudErrorCode::Downgrade,
            format!("{serial} < {highest_serial}"),
        ));
    }

    Ok(ReleaseIndex {
        format: String::from(format),
        serial,
        latest: String::from(latest),
        versions,
    })
}

/// Verify signature, parse, and validate `/firmware/<version>/manifest.json`.
///
/// `expected_version` is the version string named by the release index.
/// Mirrors `readManifest(bytes, sigText, { keys, version })` in `web/public/js/bud/manifest.js`.
pub fn read_manifest(
    bytes: &[u8],
    sig_text: &str,
    keys: &[PublicKey],
    expected_version: &str,
) -> Result<Manifest, BudError> {
    if !is_valid_version(expected_version) {
        return Err(BudError::new(
            BudErrorCode::BadManifest,
            "the version the index named is required",
        ));
    }
    verify_signed(bytes, sig_text, keys)?;
    let obj = parse_json_object(bytes, "manifest")?;

    let format = obj.get("format").and_then(Value::as_str).unwrap_or("");
    if format != MANIFEST_FORMAT {
        return Err(BudError::new(BudErrorCode::BadFormat, format));
    }

    let version = obj.get("version").and_then(Value::as_str).unwrap_or("");
    if version != expected_version {
        return Err(BudError::new(
            BudErrorCode::BadManifest,
            format!("version {version} is not {expected_version}"),
        ));
    }

    let date = obj.get("date").and_then(Value::as_str).map(String::from);

    let images_val = obj
        .get("images")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, "images"))?;

    let mut images = Vec::with_capacity(images_val.len());
    for (i, item) in images_val.iter().enumerate() {
        let w = format!("images[{i}]");
        let im = item
            .as_object()
            .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, w.clone()))?;

        let board = im
            .get("board")
            .and_then(Value::as_str)
            .filter(|s| is_valid_name(s))
            .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, format!("{w}.board/chip")))?;
        let chip_str = im
            .get("chip")
            .and_then(Value::as_str)
            .filter(|s| is_valid_name(s))
            .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, format!("{w}.board/chip")))?;
        let chip: Family = chip_str
            .parse()
            .map_err(|_| BudError::new(BudErrorCode::BadManifest, format!("{w}.board/chip")))?;

        let kind_str = im
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, format!("{w}.kind")))?;
        let kind: ImageKind = kind_str
            .parse()
            .map_err(|_| BudError::new(BudErrorCode::BadManifest, format!("{w}.kind")))?;

        let min_flash = im
            .get("min_flash")
            .and_then(Value::as_u64)
            .filter(|&n| n >= 1)
            .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, format!("{w}.min_flash")))?;

        let psram = match kind {
            ImageKind::Uf2 => match im.get("psram") {
                None | Some(Value::Null) => PsramRequirement::None,
                Some(Value::String(s)) => parse_psram(s, &w)?,
                Some(_) => {
                    return Err(BudError::new(
                        BudErrorCode::BadManifest,
                        format!("{w}.psram"),
                    ));
                }
            },
            ImageKind::EspParts | ImageKind::EspMerged => {
                let s = im.get("psram").and_then(Value::as_str).ok_or_else(|| {
                    BudError::new(BudErrorCode::BadManifest, format!("{w}.psram"))
                })?;
                parse_psram(s, &w)?
            }
        };

        match kind {
            ImageKind::EspParts => {
                let parts_val = im
                    .get("parts")
                    .and_then(Value::as_array)
                    .filter(|a| !a.is_empty())
                    .ok_or_else(|| {
                        BudError::new(BudErrorCode::BadManifest, format!("{w}.parts"))
                    })?;
                let mut parts = Vec::with_capacity(parts_val.len());
                for (j, p_val) in parts_val.iter().enumerate() {
                    let pw = format!("{w}.parts[{j}]");
                    let p_obj = p_val
                        .as_object()
                        .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, pw.clone()))?;
                    let (file, size, sha256) = check_part_fields(p_obj, &pw)?;
                    let offset_u64 = p_obj
                        .get("offset")
                        .and_then(Value::as_u64)
                        .filter(|&o| o.is_multiple_of(0x1000))
                        .ok_or_else(|| {
                            BudError::new(BudErrorCode::BadManifest, format!("{pw}.offset"))
                        })?;
                    let offset = u32::try_from(offset_u64).map_err(|_| {
                        BudError::new(BudErrorCode::BadManifest, format!("{pw}.offset"))
                    })?;
                    parts.push(ManifestPart {
                        file,
                        offset,
                        size,
                        sha256,
                    });
                }
                let mut sorted: Vec<(u64, u64)> =
                    parts.iter().map(|p| (p.offset as u64, p.size)).collect();
                sorted.sort_by_key(|&(off, _)| off);
                for pair in sorted.windows(2) {
                    if pair[0].0.saturating_add(pair[0].1) > pair[1].0 {
                        return Err(BudError::new(
                            BudErrorCode::BadManifest,
                            format!("{w}.parts overlap"),
                        ));
                    }
                }
                let last = sorted.last().expect("non-empty parts");
                if last.0.saturating_add(last.1) > min_flash {
                    return Err(BudError::new(
                        BudErrorCode::BadManifest,
                        format!("{w} ends past min_flash"),
                    ));
                }

                images.push(ManifestImage {
                    board: String::from(board),
                    chip,
                    kind,
                    min_flash,
                    psram,
                    family: None,
                    offset: None,
                    file: None,
                    size: None,
                    sha256: None,
                    parts,
                });
            }
            ImageKind::EspMerged | ImageKind::Uf2 => {
                let (file, size, sha256) = check_part_fields(im, &w)?;
                let offset = if kind == ImageKind::EspMerged {
                    match im.get("offset").and_then(Value::as_u64) {
                        Some(0) => Some(0u32),
                        _ => {
                            return Err(BudError::new(
                                BudErrorCode::BadManifest,
                                format!("{w}.offset"),
                            ));
                        }
                    }
                } else {
                    None
                };
                let family = if kind == ImageKind::Uf2 {
                    match im.get("family") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(f)) => {
                            let Some((fam_chip, _)) = uf2_family_from_name(f) else {
                                return Err(BudError::new(
                                    BudErrorCode::BadManifest,
                                    format!("{w}.family"),
                                ));
                            };
                            if fam_chip != chip {
                                return Err(BudError::new(
                                    BudErrorCode::BadManifest,
                                    format!("{w}.family"),
                                ));
                            }
                            Some(f.clone())
                        }
                        Some(_) => {
                            return Err(BudError::new(
                                BudErrorCode::BadManifest,
                                format!("{w}.family"),
                            ));
                        }
                    }
                } else {
                    None
                };

                images.push(ManifestImage {
                    board: String::from(board),
                    chip,
                    kind,
                    min_flash,
                    psram,
                    family,
                    offset,
                    file: Some(file),
                    size: Some(size),
                    sha256: Some(sha256),
                    parts: Vec::new(),
                });
            }
        }
    }

    Ok(Manifest {
        format: String::from(format),
        version: String::from(version),
        date,
        images,
    })
}

fn parse_psram(s: &str, w: &str) -> Result<PsramRequirement, BudError> {
    match s {
        "required" => Ok(PsramRequirement::Required),
        "optional" => Ok(PsramRequirement::Optional),
        "none" => Ok(PsramRequirement::None),
        _ => Err(BudError::new(
            BudErrorCode::BadManifest,
            format!("{w}.psram"),
        )),
    }
}

/// Select the best image for `query` from `manifest`, preferring kinds in `kinds` order
/// (defaults to [`DEFAULT_KIND_ORDER`] when empty).
///
/// Mirrors `pickImage(manifest, query, kinds)` in `web/public/js/bud/manifest.js`.
pub fn pick_image<'a>(
    manifest: &'a Manifest,
    query: &PickQuery<'_>,
    kinds: &[ImageKind],
) -> Result<&'a ManifestImage, BudError> {
    let order = if kinds.is_empty() {
        DEFAULT_KIND_ORDER
    } else {
        kinds
    };
    let for_board: Vec<&ManifestImage> = manifest
        .images
        .iter()
        .filter(|im| im.board == query.board)
        .collect();
    if for_board.is_empty() {
        return Err(BudError::new(BudErrorCode::NoImage, query.board));
    }
    let chosen = order
        .iter()
        .find_map(|&k| for_board.iter().copied().find(|im| im.kind == k))
        .ok_or_else(|| {
            let ks: Vec<&str> = order.iter().map(|k| k.as_str()).collect();
            BudError::new(
                BudErrorCode::NoImage,
                format!("{} as {}", query.board, ks.join("/")),
            )
        })?;

    if chosen.chip.as_str() != query.chip {
        return Err(BudError::new(
            BudErrorCode::WrongChip,
            format!(
                "{} is for {}, this is {}",
                query.board, chosen.chip, query.chip
            ),
        ));
    }

    match query.flash {
        Some(flash) if flash >= chosen.min_flash => {}
        Some(flash) => {
            return Err(BudError::new(
                BudErrorCode::TooLittleFlash,
                format!("{flash} < {}", chosen.min_flash),
            ));
        }
        None => {
            return Err(BudError::new(
                BudErrorCode::TooLittleFlash,
                format!("unknown < {}", chosen.min_flash),
            ));
        }
    }

    if chosen.psram == PsramRequirement::Required && query.psram == 0 {
        return Err(BudError::new(BudErrorCode::NeedsPsram, query.board));
    }

    Ok(chosen)
}

/// Compute the lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

/// Check `bytes` against an expected file `size` and lowercase hex `sha256`.
///
/// Mirrors `checkFile(entry, bytes)` in `web/public/js/bud/manifest.js`.
pub fn check_file(
    file: &str,
    expected_size: u64,
    expected_sha256: &str,
    bytes: &[u8],
) -> Result<(), BudError> {
    if bytes.len() as u64 != expected_size {
        return Err(BudError::new(
            BudErrorCode::BadSize,
            format!("{file}: {} != {expected_size}", bytes.len()),
        ));
    }
    let digest = sha256_hex(bytes);
    if digest != expected_sha256 {
        return Err(BudError::new(BudErrorCode::BadHash, file));
    }
    Ok(())
}

/// Load and fully verify all payload bytes for `image` (size, SHA-256, and UF2 block structure)
/// via a `no_std`-compatible file reader callback, producing a signed [`VerifiedImage`].
pub fn verify_manifest_image<F>(
    manifest: &Manifest,
    image: &ManifestImage,
    mut load_file: F,
) -> Result<VerifiedImage, BudError>
where
    F: FnMut(&str) -> Result<Vec<u8>, BudError>,
{
    let payload = match image.kind {
        ImageKind::EspParts => {
            let mut segs = Vec::with_capacity(image.parts.len());
            for p in &image.parts {
                let data = load_file(&p.file)?;
                p.check_bytes(&data)?;
                segs.push(VerifiedSegment {
                    file: p.file.clone(),
                    offset: p.offset,
                    data,
                    sha256: p.sha256.clone(),
                });
            }
            VerifiedPayload::EspParts(segs)
        }
        ImageKind::EspMerged => {
            let file = image.file.as_deref().ok_or_else(|| {
                BudError::new(BudErrorCode::BadManifest, "esp-merged missing file")
            })?;
            let data = load_file(file)?;
            image.check_bytes(&data)?;
            VerifiedPayload::EspMerged {
                file: String::from(file),
                offset: image.offset.unwrap_or(0),
                data,
                sha256: image.sha256.clone().unwrap_or_default(),
            }
        }
        ImageKind::Uf2 => {
            let file = image
                .file
                .as_deref()
                .ok_or_else(|| BudError::new(BudErrorCode::BadManifest, "uf2 missing file"))?;
            let data = load_file(file)?;
            image.check_bytes(&data)?;
            let summary = if let Some(ref fam_name) = image.family {
                let (fam_chip, expected_fam_id) = crate::uf2::uf2_family_from_name(fam_name)
                    .ok_or_else(|| {
                        BudError::new(
                            BudErrorCode::BadManifest,
                            format!("unsupported UF2 family {fam_name}"),
                        )
                    })?;
                if fam_chip != image.chip {
                    return Err(BudError::new(
                        BudErrorCode::BadManifest,
                        format!("UF2 family {fam_name} does not match chip {}", image.chip),
                    ));
                }
                crate::uf2::check_uf2_for_family(
                    &data,
                    expected_fam_id,
                    image.chip == Family::Rp2350,
                )?
            } else {
                check_uf2(&data, image.chip)?
            };
            VerifiedPayload::Uf2 {
                file: String::from(file),
                family_id: summary.family_id,
                blocks: summary.blocks,
                data,
                sha256: image.sha256.clone().unwrap_or_default(),
            }
        }
    };

    Ok(VerifiedImage {
        board: image.board.clone(),
        chip: image.chip,
        version: Some(manifest.version.clone()),
        signed: true,
        min_flash: image.min_flash,
        psram: image.psram,
        payload,
    })
}

/// Read the highest seen release index serial number from a local file (`0` if absent).
#[cfg(feature = "std")]
pub fn read_highest_serial(path: &std::path::Path) -> Result<u64, BudError> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(0);
            }
            trimmed.parse::<u64>().map_err(|_| {
                BudError::new(
                    BudErrorCode::BadIndex,
                    format!("{}: invalid serial {trimmed:?}", path.display()),
                )
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(BudError::from(e)),
    }
}

/// Persist `serial` if it is strictly greater than the highest serial recorded at `path`.
///
/// Returns the resulting highest serial.
#[cfg(feature = "std")]
pub fn remember_highest_serial(path: &std::path::Path, serial: u64) -> Result<u64, BudError> {
    let current = read_highest_serial(path)?;
    if serial <= current {
        return Ok(current);
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(format!("{serial}\n").as_bytes())?;
        // Flush to disk before the rename, so a power loss cannot leave an empty file
        // (which would read back as serial 0 and reset the anti-downgrade floor).
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(serial)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validators_match_js_regexes() {
        assert!(is_valid_version("0.4.0"));
        assert!(is_valid_version("0.0.1-test"));
        assert!(is_valid_version("1.2.3-rc.1"));
        assert!(!is_valid_version("0.4"));
        assert!(!is_valid_version("0.4.0-RC1"));
        assert!(!is_valid_version("v0.4.0"));

        assert!(is_valid_name("esp32s3-feather"));
        assert!(is_valid_name("pico2"));
        assert!(!is_valid_name("-bad"));
        assert!(!is_valid_name("Bad"));

        assert!(is_valid_file_path("pico2.uf2"));
        assert!(is_valid_file_path("esp32s3-feather/bootloader.bin"));
        assert!(!is_valid_file_path("../secret"));
        assert!(!is_valid_file_path("a/b/c.bin"));
        assert!(!is_valid_file_path("/abs.bin"));
    }

    #[test]
    fn check_file_distinguishes_bad_size_and_bad_hash() {
        let data = b"hello world";
        let hash = sha256_hex(data);
        check_file("a.bin", data.len() as u64, &hash, data).expect("ok");
        assert_eq!(
            check_file("a.bin", 99, &hash, data).unwrap_err().code,
            BudErrorCode::BadSize
        );
        assert_eq!(
            check_file("a.bin", data.len() as u64, &"0".repeat(64), data)
                .unwrap_err()
                .code,
            BudErrorCode::BadHash
        );
    }

    // The signed fixtures are not in the public export (see build.rs).
    #[cfg(has_bud_fixtures)]
    #[test]
    fn verifies_committed_fixture_index_manifest_and_errors() {
        let key = crate::minisign::parse_public_key(include_str!(
            "../../web/test/fixtures/firmware/test-key.pub"
        ))
        .expect("parse test key");
        let keys = [key];

        let idx_bytes = include_bytes!("../../web/test/fixtures/firmware/index.json");
        let idx_sig = include_str!("../../web/test/fixtures/firmware/index.json.sig");
        let ix = read_index(idx_bytes, idx_sig, &keys, 0).expect("index ok");
        assert_eq!(ix.serial, 3);
        assert_eq!(ix.latest, "0.0.1-test");
        read_index(idx_bytes, idx_sig, &keys, 3).expect("same serial ok");
        assert_eq!(
            read_index(idx_bytes, idx_sig, &keys, 4).unwrap_err().code,
            BudErrorCode::Downgrade
        );

        let m_bytes = include_bytes!("../../web/test/fixtures/firmware/0.0.1-test/manifest.json");
        let m_sig = include_str!("../../web/test/fixtures/firmware/0.0.1-test/manifest.json.sig");
        let m = read_manifest(m_bytes, m_sig, &keys, "0.0.1-test").expect("manifest ok");
        assert_eq!(m.images.len(), 6);

        let prehashed = include_str!("../../web/test/fixtures/firmware/bad/manifest.prehashed.sig");
        assert_eq!(
            read_manifest(m_bytes, prehashed, &keys, "0.0.1-test")
                .unwrap_err()
                .code,
            BudErrorCode::Prehashed
        );

        let other = include_str!("../../web/test/fixtures/firmware/bad/manifest.other-key.sig");
        assert_eq!(
            read_manifest(m_bytes, other, &keys, "0.0.1-test")
                .unwrap_err()
                .code,
            BudErrorCode::UnknownKey
        );

        let tampered = include_str!("../../web/test/fixtures/firmware/bad/manifest.tampered.sig");
        assert_eq!(
            read_manifest(m_bytes, tampered, &keys, "0.0.1-test")
                .unwrap_err()
                .code,
            BudErrorCode::BadSignature
        );

        let pico = pick_image(
            &m,
            &PickQuery {
                board: "pico2",
                chip: "rp2350",
                flash: Some(4 << 20),
                psram: 0,
            },
            &[],
        )
        .expect("pick pico2");
        let pico2_bytes = include_bytes!("../../web/test/fixtures/firmware/0.0.1-test/pico2.uf2");
        let verified = verify_manifest_image(&m, pico, |_| Ok(pico2_bytes.to_vec()))
            .expect("verify pico2 uf2");
        assert!(verified.signed);
        assert_eq!(verified.version.as_deref(), Some("0.0.1-test"));
        assert_eq!(
            verified.uf2_bytes().map(|b| b.len()),
            Some(pico2_bytes.len())
        );
    }

    #[cfg(feature = "std")]
    #[test]
    fn highest_serial_file_is_monotonic() {
        let dir =
            std::env::temp_dir().join(format!("plisp-bud-serial-test-{}", std::process::id()));
        let path = dir.join("serial.txt");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read_highest_serial(&path).expect("missing = 0"), 0);
        assert_eq!(remember_highest_serial(&path, 5).expect("write 5"), 5);
        assert_eq!(remember_highest_serial(&path, 3).expect("ignore 3"), 5);
        assert_eq!(read_highest_serial(&path).expect("still 5"), 5);
        assert_eq!(remember_highest_serial(&path, 8).expect("advance to 8"), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
