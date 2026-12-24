//! UF2 image validation and block iteration (`#![no_std]` + `alloc`).
//!
//! Matches `web/public/js/bud/manifest.js` (`checkUf2`) and `docs/design/budding.md` §5:
//! - RP2040 accepts only family `0xe48bff56`.
//! - RP2350 (ARM secure) accepts family `0xe48bff59`, optionally preceded by at most one
//!   leading absolute-family block (`0xe48bff57`, erratum RP2350-E10 workaround) at block 0.
//! - Any block with wrong magic, "not main flash" flag, payload > 476 bytes, or wrong
//!   block index/count fails with [`BudErrorCode::BadUf2`].
//! - Missing family flag, wrong family, late/duplicate E10 block, or no own-family blocks
//!   fails with [`BudErrorCode::BadUf2Family`].

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

use crate::error::{BudError, BudErrorCode};
use crate::minisign::hex_encode;
use crate::types::{Family, PsramRequirement, VerifiedImage, VerifiedPayload};

/// Size of every UF2 block in bytes.
pub const UF2_BLOCK_SIZE: usize = 512;
/// Maximum payload bytes carried by a single UF2 block.
pub const UF2_MAX_PAYLOAD: usize = 476;

/// UF2 header magic 0 (`"UF2\n"`).
pub const UF2_MAGIC_START0: u32 = 0x0a32_4655;
/// UF2 header magic 1.
pub const UF2_MAGIC_START1: u32 = 0x9e5d_5157;
/// UF2 trailing magic at offset 508.
pub const UF2_MAGIC_END: u32 = 0x0ab1_6f30;

/// UF2 flag bit: block is not intended for main flash (refused).
pub const UF2_FLAG_NOT_MAIN_FLASH: u32 = 0x0000_0001;
/// UF2 flag bit: `family_id` field at offset 28 is present (required).
pub const UF2_FLAG_FAMILY_ID_PRESENT: u32 = 0x0000_2000;

/// RP2040 UF2 family ID.
pub const UF2_FAMILY_RP2040: u32 = 0xe48b_ff56;
/// UF2 flag bit: extension tags follow the payload (picotool sets it on the E10 lead block).
pub const UF2_FLAG_EXTENSION_FLAGS_PRESENT: u32 = 0x0000_8000;
/// Extension tag `UF2_EXTENSION_RP2_IGNORE_BLOCK` (pico-sdk `boot/uf2.h`): the boot ROM skips the block.
pub const UF2_EXTENSION_RP2_IGNORE_BLOCK: u32 = 0x9957_e304;
/// Absolute-address UF2 family ID (used for the leading RP2350-E10 workaround block).
pub const UF2_FAMILY_ABSOLUTE: u32 = 0xe48b_ff57;
/// RP2350 ARM-S UF2 family ID.
pub const UF2_FAMILY_RP2350_ARM_S: u32 = 0xe48b_ff59;
/// RP2350 RISC-V UF2 family ID.
pub const UF2_FAMILY_RP2350_RISCV: u32 = 0xe48b_ff5a;

/// XIP flash base address on RP2040 / RP2350.
pub const RP_FLASH_BASE: u32 = 0x1000_0000;

/// Map a manifest `family` string (`"rp2040"`, `"rp2350-arm-s"`, `"rp2350-riscv"`) to
/// its silicon [`Family`] and numeric UF2 family ID.
pub fn uf2_family_from_name(name: &str) -> Option<(Family, u32)> {
    match name {
        "rp2040" => Some((Family::Rp2040, UF2_FAMILY_RP2040)),
        "rp2350-arm-s" => Some((Family::Rp2350, UF2_FAMILY_RP2350_ARM_S)),
        "rp2350-riscv" => Some((Family::Rp2350, UF2_FAMILY_RP2350_RISCV)),
        _ => None,
    }
}

/// Summary returned by [`check_uf2`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uf2Summary {
    /// Total 512-byte UF2 blocks in the file (including any leading E10 block).
    pub blocks: usize,
    /// Number of blocks carrying data for the target chip's own family.
    pub data_blocks: usize,
    /// Matched target family ID (`0xe48bff56`, `0xe48bff59`, or `0xe48bff5a`).
    pub family_id: u32,
    /// True if block 0 was the RP2350-E10 absolute-family workaround block.
    pub has_e10_block: bool,
    /// True if the E10 lead block is numbered into the file (0..n of n), the form we wrote before
    /// picotool's. Fine over PICOBOOT; a drive copy of it never reboots the board.
    pub e10_counted: bool,
}

/// One parsed 512-byte UF2 block borrowing its payload slice from the backing buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uf2Block<'a> {
    pub flags: u32,
    pub target_addr: u32,
    pub payload: &'a [u8],
    pub block_no: u32,
    pub num_blocks: u32,
    pub family_id: u32,
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn detect_rp2350_uf2_family(bytes: &[u8]) -> u32 {
    let n = bytes.len() / UF2_BLOCK_SIZE;
    for i in 0..n {
        let b = &bytes[i * UF2_BLOCK_SIZE..(i + 1) * UF2_BLOCK_SIZE];
        let fam = read_u32_le(b, 28);
        if i == 0 && fam == UF2_FAMILY_ABSOLUTE {
            continue;
        }
        if fam == UF2_FAMILY_RP2350_RISCV {
            return UF2_FAMILY_RP2350_RISCV;
        }
        break;
    }
    UF2_FAMILY_RP2350_ARM_S
}

/// Validate a UF2 image against a target silicon [`Family`].
///
/// Mirrors `checkUf2(bytes, chip)` in `web/public/js/bud/manifest.js` 1:1.
pub fn check_uf2(bytes: &[u8], chip: Family) -> Result<Uf2Summary, BudError> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(UF2_BLOCK_SIZE) {
        return Err(BudError::new(
            BudErrorCode::BadUf2,
            "not whole 512-byte blocks",
        ));
    }
    let (want, allow_e10) = match chip {
        Family::Rp2040 => (UF2_FAMILY_RP2040, false),
        Family::Rp2350 => (detect_rp2350_uf2_family(bytes), true),
        other => {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!("{other} takes no UF2"),
            ));
        }
    };
    check_uf2_for_family(bytes, want, allow_e10)
}

/// Validate a UF2 image against a chip string (matching JS `checkUf2(bytes, chip)`).
pub fn check_uf2_chip_str(bytes: &[u8], chip: &str) -> Result<Uf2Summary, BudError> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(UF2_BLOCK_SIZE) {
        return Err(BudError::new(
            BudErrorCode::BadUf2,
            "not whole 512-byte blocks",
        ));
    }
    let (want, allow_e10) = if chip == "rp2040" {
        (UF2_FAMILY_RP2040, false)
    } else if chip.starts_with("rp2350") {
        (detect_rp2350_uf2_family(bytes), true)
    } else {
        return Err(BudError::new(
            BudErrorCode::WrongChip,
            format!("{chip} takes no UF2"),
        ));
    };
    check_uf2_for_family(bytes, want, allow_e10)
}

/// The RP2350-E10 lead block exactly as picotool's `elf2uf2` writes it (`gen_abs_block` and
/// `check_abs_block`): block 0 of 2, flags 0xa000 (family id + extension flags), 256 bytes of
/// 0xef, and an IGNORE_BLOCK extension tag after the payload.
fn check_e10_lead_block(b: &[u8]) -> Result<(), BudError> {
    let flags = read_u32_le(b, 8);
    let ok = read_u32_le(b, 16) == 256
        && read_u32_le(b, 20) == 0
        && read_u32_le(b, 24) == 2
        && flags & !UF2_FLAG_EXTENSION_FLAGS_PRESENT == UF2_FLAG_FAMILY_ID_PRESENT
        && b[32..32 + 256].iter().all(|&x| x == 0xef)
        && flags & UF2_FLAG_EXTENSION_FLAGS_PRESENT != 0
        && read_u32_le(b, 32 + 256) == UF2_EXTENSION_RP2_IGNORE_BLOCK;
    if ok {
        Ok(())
    } else {
        Err(BudError::new(
            BudErrorCode::BadUf2,
            "block 0 is not a valid RP2350-E10 lead block (want block 0 of 2, flags 0xa000, 256 bytes of 0xef, IGNORE_BLOCK tag)",
        ))
    }
}

/// The error a drive copy gives for a UF2 whose E10 lead block is numbered into the file.
pub fn refuse_counted_e10(summary: &Uf2Summary) -> Result<(), BudError> {
    if summary.e10_counted {
        return Err(BudError::new(
            BudErrorCode::BadUf2,
            "the RP2350-E10 lead block is numbered as part of the image; the boot ROM never \
             sees the last block of a drive copy and never reboots. Rebuild the UF2 with \
             picotool elf2uf2 (lead block 0 of 2, then the image blocks numbered 0 to n-1 of n)",
        ));
    }
    Ok(())
}

/// Validate a UF2 image against an explicit expected UF2 family ID.
pub fn check_uf2_for_family(
    bytes: &[u8],
    want_family: u32,
    allow_leading_e10: bool,
) -> Result<Uf2Summary, BudError> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(UF2_BLOCK_SIZE) {
        return Err(BudError::new(
            BudErrorCode::BadUf2,
            "not whole 512-byte blocks",
        ));
    }

    let n = bytes.len() / UF2_BLOCK_SIZE;
    let mut data_blocks = 0usize;
    let mut has_e10_block = false;
    // 1 once a valid E10 lead block was seen at block 0; the image blocks are numbered after it.
    let mut lead = 0usize;
    let mut numbering_err: Option<BudError> = None;
    let mut e10_counted = false;

    for i in 0..n {
        let o = i * UF2_BLOCK_SIZE;
        let b = &bytes[o..o + UF2_BLOCK_SIZE];

        let magic0 = read_u32_le(b, 0);
        let magic1 = read_u32_le(b, 4);
        let magic_end = read_u32_le(b, 508);
        if magic0 != UF2_MAGIC_START0 || magic1 != UF2_MAGIC_START1 || magic_end != UF2_MAGIC_END {
            return Err(BudError::new(
                BudErrorCode::BadUf2,
                format!("block {i} magic"),
            ));
        }

        let flags = read_u32_le(b, 8);
        if flags & UF2_FLAG_NOT_MAIN_FLASH != 0 {
            return Err(BudError::new(
                BudErrorCode::BadUf2,
                format!("block {i} is not for main flash"),
            ));
        }

        let payload_len = read_u32_le(b, 16) as usize;
        if payload_len > UF2_MAX_PAYLOAD {
            return Err(BudError::new(
                BudErrorCode::BadUf2,
                format!("block {i} payload"),
            ));
        }

        let block_no = read_u32_le(b, 20) as usize;
        let num_blocks = read_u32_le(b, 24) as usize;
        let is_lead = allow_leading_e10
            && i == 0
            && flags & UF2_FLAG_FAMILY_ID_PRESENT != 0
            && read_u32_le(b, 28) == UF2_FAMILY_ABSOLUTE;
        if is_lead {
            // Two forms of the E10 lead block exist. picotool's: block 0 of 2, the image blocks
            // numbered 0..n-1 of n after it. Ours before 12-23: the lead numbered into the file
            // (0..n of n), which the boot ROM mishandles on a drive copy (it never sees the last
            // block and never reboots). The old form stays accepted, strictly, for the PICOBOOT
            // path and old images; the drive path refuses it (`Uf2Summary::e10_counted`).
            let next = bytes.get(UF2_BLOCK_SIZE..2 * UF2_BLOCK_SIZE);
            let old_form = block_no == 0
                && num_blocks == n
                && next.is_some_and(|nb| {
                    read_u32_le(nb, 20) == 1 && read_u32_le(nb, 24) as usize == n
                });
            if old_form {
                e10_counted = true;
            } else if n == 1 {
                // A lone lead block: no image block follows, so "no block for this chip" below.
                lead = 1;
            } else {
                check_e10_lead_block(b)?;
                lead = 1;
            }
        } else if block_no != i - lead || num_blocks != n - lead {
            // Reported after the family checks, as `checkUf2` does in PR 1364's web/public/js/bud/manifest.js.
            numbering_err.get_or_insert_with(|| {
                BudError::new(BudErrorCode::BadUf2, format!("block {i} number or count"))
            });
        }

        if flags & UF2_FLAG_FAMILY_ID_PRESENT == 0 {
            return Err(BudError::new(
                BudErrorCode::BadUf2Family,
                format!("block {i} has no family id"),
            ));
        }

        let fam = read_u32_le(b, 28);
        if fam == want_family {
            data_blocks += 1;
        } else if is_lead {
            has_e10_block = true;
        } else {
            return Err(BudError::new(
                BudErrorCode::BadUf2Family,
                format!("block {i}: 0x{fam:x}"),
            ));
        }
    }

    if let Some(e) = numbering_err {
        return Err(e);
    }
    if data_blocks == 0 {
        return Err(BudError::new(
            BudErrorCode::BadUf2Family,
            "no block for this chip",
        ));
    }

    Ok(Uf2Summary {
        blocks: n,
        data_blocks,
        family_id: want_family,
        has_e10_block,
        e10_counted,
    })
}

/// Detect the target RP silicon family of a UF2 file and validate it.
///
/// Used when flashing an unsigned local `.uf2` file (`--image FILE --unsigned`).
pub fn detect_and_check_uf2(bytes: &[u8]) -> Result<(Family, Uf2Summary), BudError> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(UF2_BLOCK_SIZE) {
        return Err(BudError::new(
            BudErrorCode::BadUf2,
            "not whole 512-byte blocks",
        ));
    }
    let n = bytes.len() / UF2_BLOCK_SIZE;
    for i in 0..n {
        let b = &bytes[i * UF2_BLOCK_SIZE..(i + 1) * UF2_BLOCK_SIZE];
        let magic0 = read_u32_le(b, 0);
        let magic1 = read_u32_le(b, 4);
        let magic_end = read_u32_le(b, 508);
        if magic0 != UF2_MAGIC_START0 || magic1 != UF2_MAGIC_START1 || magic_end != UF2_MAGIC_END {
            return Err(BudError::new(
                BudErrorCode::BadUf2,
                format!("block {i} magic"),
            ));
        }
        let flags = read_u32_le(b, 8);
        if flags & UF2_FLAG_FAMILY_ID_PRESENT == 0 {
            return Err(BudError::new(
                BudErrorCode::BadUf2Family,
                format!("block {i} has no family id"),
            ));
        }
        let fam = read_u32_le(b, 28);
        match fam {
            UF2_FAMILY_ABSOLUTE if i == 0 => continue,
            UF2_FAMILY_RP2040 => {
                let summary = check_uf2_for_family(bytes, UF2_FAMILY_RP2040, false)?;
                return Ok((Family::Rp2040, summary));
            }
            UF2_FAMILY_RP2350_ARM_S => {
                let summary = check_uf2_for_family(bytes, UF2_FAMILY_RP2350_ARM_S, true)?;
                return Ok((Family::Rp2350, summary));
            }
            UF2_FAMILY_RP2350_RISCV => {
                let summary = check_uf2_for_family(bytes, UF2_FAMILY_RP2350_RISCV, true)?;
                return Ok((Family::Rp2350, summary));
            }
            other => {
                return Err(BudError::new(
                    BudErrorCode::BadUf2Family,
                    format!("block {i}: 0x{other:x}"),
                ));
            }
        }
    }
    Err(BudError::new(
        BudErrorCode::BadUf2Family,
        "no block for a supported RP chip",
    ))
}

/// Validate `bytes` for `chip` and return all data blocks belonging to `chip`'s own family
/// (excluding any leading RP2350-E10 absolute-family workaround block).
pub fn validated_data_blocks<'a>(
    bytes: &'a [u8],
    chip: Family,
) -> Result<(Uf2Summary, Vec<Uf2Block<'a>>), BudError> {
    let summary = check_uf2(bytes, chip)?;
    let mut blocks = Vec::with_capacity(summary.data_blocks);
    for i in 0..summary.blocks {
        let o = i * UF2_BLOCK_SIZE;
        let b = &bytes[o..o + UF2_BLOCK_SIZE];
        let family_id = read_u32_le(b, 28);
        if family_id != summary.family_id {
            continue;
        }
        let payload_len = read_u32_le(b, 16) as usize;
        blocks.push(Uf2Block {
            flags: read_u32_le(b, 8),
            target_addr: read_u32_le(b, 12),
            payload: &b[32..32 + payload_len],
            block_no: read_u32_le(b, 20),
            num_blocks: read_u32_le(b, 24),
            family_id,
        });
    }
    Ok((summary, blocks))
}

/// Compute the minimum flash capacity in bytes required to hold all data blocks in a
/// validated UF2 image (accounting for XIP flash offsets above `RP_FLASH_BASE` rather than
/// the 2x UF2 container overhead).
pub fn uf2_required_flash_bytes(bytes: &[u8], family_id: u32) -> u64 {
    let n = bytes.len() / UF2_BLOCK_SIZE;
    let mut max_end_offset = 0u64;
    let mut total_payload = 0u64;
    for i in 0..n {
        let b = &bytes[i * UF2_BLOCK_SIZE..(i + 1) * UF2_BLOCK_SIZE];
        if read_u32_le(b, 28) != family_id {
            continue;
        }
        let target_addr = read_u32_le(b, 12);
        let payload_len = read_u32_le(b, 16) as u64;
        total_payload += payload_len;
        if target_addr >= RP_FLASH_BASE {
            let end_offset = u64::from(target_addr - RP_FLASH_BASE) + payload_len;
            if end_offset > max_end_offset {
                max_end_offset = end_offset;
            }
        }
    }
    max_end_offset.max(total_payload).max(1)
}

/// Build an unsigned [`VerifiedImage`] from a local `.uf2` file after validating its blocks
/// and detecting its RP silicon family (`--image FILE --unsigned`).
pub fn verify_unsigned_uf2(
    board: impl Into<String>,
    file: impl Into<String>,
    data: Vec<u8>,
    min_flash: u64,
) -> Result<VerifiedImage, BudError> {
    let (chip, summary) = detect_and_check_uf2(&data)?;
    let sha256 = hex_encode(&Sha256::digest(&data));
    Ok(VerifiedImage {
        board: board.into(),
        chip,
        version: None,
        signed: false,
        min_flash,
        psram: PsramRequirement::None,
        payload: VerifiedPayload::Uf2 {
            file: file.into(),
            family_id: summary.family_id,
            blocks: summary.blocks,
            data,
            sha256,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn make_uf2(blocks: &[(u32, u32, &[u8])]) -> Vec<u8> {
        let total = blocks.len() as u32;
        let mut out = Vec::with_capacity(blocks.len() * UF2_BLOCK_SIZE);
        for (i, &(fam, addr, payload)) in blocks.iter().enumerate() {
            let mut b = [0u8; UF2_BLOCK_SIZE];
            b[0..4].copy_from_slice(&UF2_MAGIC_START0.to_le_bytes());
            b[4..8].copy_from_slice(&UF2_MAGIC_START1.to_le_bytes());
            b[8..12].copy_from_slice(&UF2_FLAG_FAMILY_ID_PRESENT.to_le_bytes());
            b[12..16].copy_from_slice(&addr.to_le_bytes());
            b[16..20].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            b[20..24].copy_from_slice(&(i as u32).to_le_bytes());
            b[24..28].copy_from_slice(&total.to_le_bytes());
            b[28..32].copy_from_slice(&fam.to_le_bytes());
            b[32..32 + payload.len()].copy_from_slice(payload);
            b[508..512].copy_from_slice(&UF2_MAGIC_END.to_le_bytes());
            out.extend_from_slice(&b);
        }
        out
    }

    /// The E10 lead block byte for byte as picotool `elf2uf2` writes it (`gen_abs_block`, picotool
    /// elf2uf2.cpp): magic, flags 0xa000, target 0x10ffff00, payload 256, block 0 of 2, family
    /// 0xe48bff57, 256 bytes of 0xef, the IGNORE_BLOCK tag, end magic. Written from the C++ source
    /// field by field, not with our own UF2 helpers.
    fn picotool_e10_lead() -> Vec<u8> {
        let mut b = vec![0u8; 512];
        let words: [(usize, u32); 8] = [
            (0, 0x0A32_4655),
            (4, 0x9E5D_5157),
            (8, 0x0000_2000 | 0x0000_8000),
            (12, 0x10ff_ff00),
            (16, 256),
            (20, 0),
            (24, 2),
            (28, 0xe48b_ff57),
        ];
        for (o, w) in words {
            b[o..o + 4].copy_from_slice(&w.to_le_bytes());
        }
        b[32..32 + 256].fill(0xef);
        b[32 + 256..32 + 260].copy_from_slice(&0x9957_e304u32.to_le_bytes());
        b[508..512].copy_from_slice(&0x0AB1_6F30u32.to_le_bytes());
        b
    }

    /// Picotool's body numbering: blocks 0..n-1 of n, the lead block not counted.
    fn picotool_rp2350_uf2(payloads: &[&[u8]]) -> Vec<u8> {
        let mut out = picotool_e10_lead();
        out.extend(make_uf2(
            &payloads
                .iter()
                .enumerate()
                .map(|(i, p)| (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE + 256 * i as u32, *p))
                .collect::<Vec<_>>(),
        ));
        out
    }

    #[test]
    fn accepts_the_picotool_e10_form_and_skips_the_lead_in_data_blocks() {
        let p0 = [0x11u8; 256];
        let p1 = [0x22u8; 256];
        let uf2 = picotool_rp2350_uf2(&[&p0, &p1]);
        let (summary, data) = validated_data_blocks(&uf2, Family::Rp2350).expect("valid rp2350");
        assert_eq!(summary.blocks, 3);
        assert_eq!(summary.data_blocks, 2);
        assert!(summary.has_e10_block);
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].target_addr, RP_FLASH_BASE);
        assert_eq!(data[1].target_addr, RP_FLASH_BASE + 256);

        let (fam, det) = detect_and_check_uf2(&uf2).expect("detect rp2350");
        assert_eq!(fam, Family::Rp2350);
        assert_eq!(det, summary);
    }

    #[test]
    fn still_accepts_the_old_counted_form_strictly_and_flags_it() {
        let e10 = [0xefu8; 256];
        let p0 = [0x11u8; 256];
        let p1 = [0x22u8; 256];
        // The form we wrote before picotool's: all blocks 0..n of n, the lead included.
        let old = make_uf2(&[
            (UF2_FAMILY_ABSOLUTE, 0x10ff_ff00, &e10),
            (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE, &p0),
            (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE + 256, &p1),
        ]);
        let s = check_uf2(&old, Family::Rp2350).expect("old form accepted");
        assert!(s.has_e10_block && s.e10_counted);
        assert_eq!((s.blocks, s.data_blocks), (3, 2));
        let (_, data) = validated_data_blocks(&old, Family::Rp2350).unwrap();
        assert_eq!(data.len(), 2);

        // picotool's form is not flagged.
        let new = picotool_rp2350_uf2(&[&p0, &p1]);
        assert!(!check_uf2(&new, Family::Rp2350).unwrap().e10_counted);

        // Strict: a hole or a duplicate in the old numbering is still refused.
        let mut bad = old.clone();
        bad[2 * UF2_BLOCK_SIZE + 20..2 * UF2_BLOCK_SIZE + 24].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            check_uf2(&bad, Family::Rp2350).unwrap_err().code,
            BudErrorCode::BadUf2
        );
        // And a picotool lead followed by blocks numbered into n+1 is refused.
        let mut mixed = picotool_e10_lead();
        mixed.extend(make_uf2(&[
            (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE, &p0),
            (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE + 256, &p1),
        ]));
        mixed[512 + 24..512 + 28].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(
            check_uf2(&mixed, Family::Rp2350).unwrap_err().code,
            BudErrorCode::BadUf2
        );
    }

    #[test]
    fn refuses_a_malformed_e10_lead_block() {
        let p0 = [0x11u8; 256];
        let good = picotool_rp2350_uf2(&[&p0]);
        // wrong IGNORE tag, a non-0xef payload byte, wrong count
        for (off, val) in [(32 + 256, 0u8), (40, 0x00), (24, 3)] {
            let mut bad = good.clone();
            bad[off] = val;
            assert_eq!(
                check_uf2(&bad, Family::Rp2350).unwrap_err().code,
                BudErrorCode::BadUf2,
                "offset {off}"
            );
        }
    }

    #[test]
    fn rejects_e10_only_and_late_e10_and_esp_chip() {
        let p = [0u8; 256];
        let e10_only = picotool_e10_lead();
        // A lone counted lead (0 of 1) is also "no block for this chip", as before.
        let lone = make_uf2(&[(UF2_FAMILY_ABSOLUTE, 0x10ff_ff00, &p)]);
        assert_eq!(
            check_uf2(&lone, Family::Rp2350).unwrap_err().code,
            BudErrorCode::BadUf2Family
        );
        assert_eq!(
            check_uf2(&e10_only, Family::Rp2350).unwrap_err().code,
            BudErrorCode::BadUf2Family
        );

        let late_e10 = make_uf2(&[
            (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE, &p),
            (UF2_FAMILY_ABSOLUTE, 0x10ff_ff00, &p),
        ]);
        assert_eq!(
            check_uf2(&late_e10, Family::Rp2350).unwrap_err().code,
            BudErrorCode::BadUf2Family
        );

        let rp2040 = make_uf2(&[(UF2_FAMILY_RP2040, RP_FLASH_BASE, &p)]);
        assert_eq!(
            check_uf2(&rp2040, Family::Esp32s3).unwrap_err().code,
            BudErrorCode::WrongChip
        );
        assert_eq!(
            check_uf2(&vec![0u8; 100], Family::Rp2040).unwrap_err().code,
            BudErrorCode::BadUf2
        );
    }
}
