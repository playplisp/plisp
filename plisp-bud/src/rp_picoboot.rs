//! Pure-Rust, libusb-free RP2040/RP2350 PICOBOOT v1/v2 & OTP flasher over `nusb`
//! (`docs/design/budding.md` §4.1, §5, §6; CADR-0298; CADR-0215).
//!
//! # Layering
//!
//! - [`PicobootTransport`]: thin USB bulk + vendor-control transport abstraction.
//! - [`NusbTransport`]: production libusb-free implementation over [`nusb`] (builds on
//!   static `aarch64-unknown-linux-musl`, macOS, and Windows).
//! - [`PicobootClient<T>`]: PICOBOOT v1 (RP2040 `2e8a:0003`) & v2 (RP2350 `2e8a:000f`)
//!   wire framing, 32-byte command packets, bidirectional ZLP status handshakes, stall
//!   recovery via `PICOBOOT_IF_CMD_STATUS`, flash erase/write/read, `GET_INFO`, `REBOOT` /
//!   `REBOOT2`, and `OTP_READ` / `OTP_WRITE`.
//! - [`RpPicobootFlasher<T>`]: implements both [`Flasher`] (for `plisp-cli` and `plisp-sbc`)
//!   and [`PicobootOps`] (for `calc-linux`'s factory rig, replacing `picotool`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::format;
use std::string::{String, ToString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::vec::Vec;

use nusb::MaybeFuture;
use nusb::descriptors::TransferType;
use nusb::transfer::{
    Buffer, Bulk, ControlIn, ControlOut, ControlType, Direction, In, Out, Recipient, TransferError,
};

use crate::error::{BudError, BudErrorCode};
use crate::flasher::Flasher;
use crate::types::{
    ChipInfo, Family, PID_RP2040_BOOT, PID_RP2350_BOOT, Progress, ProgressStage, VID_RASPBERRY_PI,
    VerifiedImage, WriteMode,
};
use crate::uf2::{RP_FLASH_BASE, validated_data_blocks};

pub use crate::flasher::{
    OTP_ECC_MAX_VALUE, OTP_RAW_MAX_VALUE, OtpRow, OtpRowSpec, PicobootOps, RP2350_OTP_ROW_COUNT,
};

/// PICOBOOT command header magic (`0x431fd10b`, little-endian).
pub const PICOBOOT_MAGIC: u32 = 0x431f_d10b;
/// Fixed length of every PICOBOOT command packet in bytes.
pub const PICOBOOT_CMD_PACKET_LEN: usize = 32;
/// Fixed length of the `PICOBOOT_IF_CMD_STATUS` vendor control IN response in bytes.
pub const PICOBOOT_CMD_STATUS_LEN: usize = 16;

/// USB interface class for PICOBOOT (`Vendor Specific`).
pub const PICOBOOT_INTERFACE_CLASS: u8 = 0xFF;
/// USB interface subclass for PICOBOOT.
pub const PICOBOOT_INTERFACE_SUBCLASS: u8 = 0x00;
/// USB interface protocol for PICOBOOT.
pub const PICOBOOT_INTERFACE_PROTOCOL: u8 = 0x00;

/// Vendor control OUT request to reset the PICOBOOT interface (`bRequest = 0x41`).
pub const PICOBOOT_IF_RESET: u8 = 0x41;
/// Vendor control IN request to fetch the 16-byte command status (`bRequest = 0x42`).
pub const PICOBOOT_IF_CMD_STATUS: u8 = 0x42;

/// PICOBOOT command IDs (`boot/picoboot.h`). Bit 7 set (`0x80`) indicates a device-to-host IN transfer.
pub const PC_EXCLUSIVE_ACCESS: u8 = 0x01;
pub const PC_REBOOT: u8 = 0x02;
pub const PC_FLASH_ERASE: u8 = 0x03;
pub const PC_READ: u8 = 0x84;
pub const PC_WRITE: u8 = 0x05;
pub const PC_EXIT_XIP: u8 = 0x06;
pub const PC_ENTER_CMD_XIP: u8 = 0x07;
pub const PC_EXEC: u8 = 0x08;
pub const PC_VECTORIZE_FLASH: u8 = 0x09;
/// RP2350 (PICOBOOT v2) reboot command.
pub const PC_REBOOT2: u8 = 0x0a;
/// RP2350 (PICOBOOT v2) system/partition/UF2 info query.
pub const PC_GET_INFO: u8 = 0x8b;
/// RP2350 (PICOBOOT v2) OTP memory read.
pub const PC_OTP_READ: u8 = 0x8c;
/// RP2350 (PICOBOOT v2) OTP memory write.
pub const PC_OTP_WRITE: u8 = 0x0d;

/// `PC_GET_INFO` info type: system information (`rom_get_sys_info`).
pub const PICOBOOT_GET_INFO_SYS: u8 = 0x01;
/// `SYS_INFO` flag: chip identification (`package_sel`, `device_id`, `wafer_id` -> 3 words).
pub const SYS_INFO_CHIP_INFO: u32 = 0x0001;
/// `SYS_INFO` flag: critical boot flags (1 word).
pub const SYS_INFO_CRITICAL: u32 = 0x0002;
/// `SYS_INFO` flag: active CPU architecture (1 word).
pub const SYS_INFO_CPU_INFO: u32 = 0x0004;
/// `SYS_INFO` flag: `FLASH_DEVINFO` (CS0/CS1 sizes and erase support -> 1 word).
pub const SYS_INFO_FLASH_DEV_INFO: u32 = 0x0008;

/// `PC_REBOOT2` flag: normal boot from flash.
pub const REBOOT2_FLAG_REBOOT_TYPE_NORMAL: u32 = 0x0000_0000;
/// `PC_REBOOT2` flag: reboot into BOOTSEL USB loader.
pub const REBOOT2_FLAG_REBOOT_TYPE_BOOTSEL: u32 = 0x0000_0002;
/// `PC_REBOOT2` flag: do not return to caller on success.
pub const REBOOT2_FLAG_NO_RETURN_ON_SUCCESS: u32 = 0x0000_0100;

/// XIP flash base address on RP2040 and RP2350 (`0x1000_0000`).
pub const FLASH_BASE: u32 = RP_FLASH_BASE;
/// Maximum XIP CS0 flash window size (16 MiB, `0x1000_0000..0x1100_0000`).
pub const FLASH_MAX_SIZE: u32 = 0x0100_0000;
/// Flash erase sector alignment and granularity (4 KiB).
pub const FLASH_SECTOR_SIZE: u32 = 4096;
/// Flash program page alignment and granularity (256 bytes).
pub const FLASH_PAGE_SIZE: u32 = 256;
/// Maximum size of one `PC_FLASH_ERASE` chunk (64 KiB = 16 sectors) to keep STOP responsive.
pub const MAX_ERASE_CHUNK_BYTES: u32 = 64 * 1024;
/// Maximum size of one `PC_READ` verification chunk (4 KiB = 16 pages).
pub const VERIFY_READ_CHUNK_BYTES: u32 = 4096;

/// Boot ROM header address (`'M'`, `'u'`, `magic_ver`, `rom_version`).
pub const ROM_HEADER_ADDR: u32 = 0x0000_0010;
/// RP2350 `OTP_DATA_BOOT_FLAGS0` base row (`RBIT-3` across rows `0x048..=0x04a`).
pub const OTP_DATA_BOOT_FLAGS0_ROW: u16 = 0x0048;
/// `OTP_DATA_BOOT_FLAGS0.FLASH_DEVINFO_ENABLE` bit (`1 << 5`).
pub const OTP_DATA_BOOT_FLAGS0_FLASH_DEVINFO_ENABLE_BIT: u32 = 1 << 5;
/// Default delay in milliseconds passed to `PC_REBOOT` / `PC_REBOOT2` so the USB ZLP completes cleanly.
pub const DEFAULT_REBOOT_DELAY_MS: u32 = 50;
/// Default USB transfer timeout for regular PICOBOOT commands.
pub const DEFAULT_TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);
/// Default USB transfer timeout for `PC_FLASH_ERASE` commands.
pub const DEFAULT_ERASE_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum bulk transfer chunk size submitted to `nusb` (multiple of 64 and 512).
const NUSB_BULK_CHUNK_SIZE: usize = 16 * 1024;
/// `PC_GET_INFO` response buffer size (16 `u32` words = 64 bytes, 1 full-speed USB packet).
const GET_INFO_BUF_BYTES: usize = 64;

/// Mode argument for [`PC_EXCLUSIVE_ACCESS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExclusiveAccess {
    NotExclusive = 0,
    Exclusive = 1,
    ExclusiveAndEject = 2,
}

/// PICOBOOT status codes returned in `PICOBOOT_IF_CMD_STATUS` (`boot/picoboot.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PicobootStatusCode {
    Ok,
    UnknownCmd,
    InvalidCmdLength,
    InvalidTransferLength,
    InvalidAddress,
    BadAlignment,
    InterleavedWrite,
    Rebooting,
    UnknownError,
    InvalidState,
    NotPermitted,
    InvalidArg,
    BufferTooSmall,
    PreconditionNotMet,
    ModifiedData,
    InvalidData,
    NotFound,
    UnsupportedModification,
    Other(u32),
}

impl PicobootStatusCode {
    pub const fn from_u32(code: u32) -> Self {
        match code {
            0 => Self::Ok,
            1 => Self::UnknownCmd,
            2 => Self::InvalidCmdLength,
            3 => Self::InvalidTransferLength,
            4 => Self::InvalidAddress,
            5 => Self::BadAlignment,
            6 => Self::InterleavedWrite,
            7 => Self::Rebooting,
            8 => Self::UnknownError,
            9 => Self::InvalidState,
            10 => Self::NotPermitted,
            11 => Self::InvalidArg,
            12 => Self::BufferTooSmall,
            13 => Self::PreconditionNotMet,
            14 => Self::ModifiedData,
            15 => Self::InvalidData,
            16 => Self::NotFound,
            17 => Self::UnsupportedModification,
            other => Self::Other(other),
        }
    }

    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Ok => 0,
            Self::UnknownCmd => 1,
            Self::InvalidCmdLength => 2,
            Self::InvalidTransferLength => 3,
            Self::InvalidAddress => 4,
            Self::BadAlignment => 5,
            Self::InterleavedWrite => 6,
            Self::Rebooting => 7,
            Self::UnknownError => 8,
            Self::InvalidState => 9,
            Self::NotPermitted => 10,
            Self::InvalidArg => 11,
            Self::BufferTooSmall => 12,
            Self::PreconditionNotMet => 13,
            Self::ModifiedData => 14,
            Self::InvalidData => 15,
            Self::NotFound => 16,
            Self::UnsupportedModification => 17,
            Self::Other(c) => c,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Ok => "PICOBOOT_OK",
            Self::UnknownCmd => "PICOBOOT_UNKNOWN_CMD",
            Self::InvalidCmdLength => "PICOBOOT_INVALID_CMD_LENGTH",
            Self::InvalidTransferLength => "PICOBOOT_INVALID_TRANSFER_LENGTH",
            Self::InvalidAddress => "PICOBOOT_INVALID_ADDRESS",
            Self::BadAlignment => "PICOBOOT_BAD_ALIGNMENT",
            Self::InterleavedWrite => "PICOBOOT_INTERLEAVED_WRITE",
            Self::Rebooting => "PICOBOOT_REBOOTING",
            Self::UnknownError => "PICOBOOT_UNKNOWN_ERROR",
            Self::InvalidState => "PICOBOOT_INVALID_STATE",
            Self::NotPermitted => "PICOBOOT_NOT_PERMITTED",
            Self::InvalidArg => "PICOBOOT_INVALID_ARG",
            Self::BufferTooSmall => "PICOBOOT_BUFFER_TOO_SMALL",
            Self::PreconditionNotMet => "PICOBOOT_PRECONDITION_NOT_MET",
            Self::ModifiedData => "PICOBOOT_MODIFIED_DATA",
            Self::InvalidData => "PICOBOOT_INVALID_DATA",
            Self::NotFound => "PICOBOOT_NOT_FOUND",
            Self::UnsupportedModification => "PICOBOOT_UNSUPPORTED_MODIFICATION",
            Self::Other(_) => "PICOBOOT_UNKNOWN_STATUS",
        }
    }
}

impl fmt::Display for PicobootStatusCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name(), self.as_u32())
    }
}

/// Decoded 32-byte PICOBOOT command packet (`struct picoboot_cmd`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PicobootCmd {
    pub token: u32,
    pub cmd_id: u8,
    pub cmd_size: u8,
    pub transfer_length: u32,
    pub args: [u8; 16],
}

impl PicobootCmd {
    /// Construct a new command packet.
    pub const fn new(
        token: u32,
        cmd_id: u8,
        cmd_size: u8,
        transfer_length: u32,
        args: [u8; 16],
    ) -> Self {
        Self {
            token,
            cmd_id,
            cmd_size,
            transfer_length,
            args,
        }
    }

    /// True if this command has a device-to-host IN data phase (bit 7 of `bCmdId` set).
    pub const fn is_in(&self) -> bool {
        (self.cmd_id & 0x80) != 0
    }

    /// Encode this command into its 32-byte little-endian wire representation.
    pub fn encode(&self) -> [u8; PICOBOOT_CMD_PACKET_LEN] {
        let mut buf = [0u8; PICOBOOT_CMD_PACKET_LEN];
        buf[0..4].copy_from_slice(&PICOBOOT_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&self.token.to_le_bytes());
        buf[8] = self.cmd_id;
        buf[9] = self.cmd_size;
        // buf[10..12] = 0 (_unused)
        buf[12..16].copy_from_slice(&self.transfer_length.to_le_bytes());
        buf[16..32].copy_from_slice(&self.args);
        buf
    }

    /// Decode a 32-byte wire packet into a [`PicobootCmd`].
    pub fn decode(bytes: &[u8]) -> Result<Self, BudError> {
        if bytes.len() != PICOBOOT_CMD_PACKET_LEN {
            return Err(BudError::new(
                BudErrorCode::Usb,
                format!(
                    "PICOBOOT command packet must be {} bytes, got {}",
                    PICOBOOT_CMD_PACKET_LEN,
                    bytes.len()
                ),
            ));
        }
        let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if magic != PICOBOOT_MAGIC {
            return Err(BudError::new(
                BudErrorCode::Usb,
                format!("bad PICOBOOT command magic 0x{magic:08x}"),
            ));
        }
        let token = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let cmd_id = bytes[8];
        let cmd_size = bytes[9];
        let transfer_length = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let mut args = [0u8; 16];
        args.copy_from_slice(&bytes[16..32]);
        Ok(Self {
            token,
            cmd_id,
            cmd_size,
            transfer_length,
            args,
        })
    }
}

/// Decoded 16-byte response from `PICOBOOT_IF_CMD_STATUS` (`bRequest = 0x42`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PicobootCmdStatus {
    pub token: u32,
    pub status: PicobootStatusCode,
    pub cmd_id: u8,
    pub in_progress: u8,
}

impl PicobootCmdStatus {
    /// Encode into the 16-byte wire representation (primarily for tests/mocks).
    pub fn encode(&self) -> [u8; PICOBOOT_CMD_STATUS_LEN] {
        let mut buf = [0u8; PICOBOOT_CMD_STATUS_LEN];
        buf[0..4].copy_from_slice(&self.token.to_le_bytes());
        buf[4..8].copy_from_slice(&self.status.as_u32().to_le_bytes());
        buf[8] = self.cmd_id;
        buf[9] = self.in_progress;
        buf
    }

    /// Decode a 16-byte `PICOBOOT_IF_CMD_STATUS` response.
    pub fn decode(bytes: &[u8]) -> Result<Self, BudError> {
        if bytes.len() != PICOBOOT_CMD_STATUS_LEN {
            return Err(BudError::new(
                BudErrorCode::Usb,
                format!(
                    "PICOBOOT cmd_status must be {} bytes, got {}",
                    PICOBOOT_CMD_STATUS_LEN,
                    bytes.len()
                ),
            ));
        }
        let token = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let status_raw = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        Ok(Self {
            token,
            status: PicobootStatusCode::from_u32(status_raw),
            cmd_id: bytes[8],
            in_progress: bytes[9],
        })
    }
}

/// Decoded RP2350 `PC_GET_INFO(PICOBOOT_GET_INFO_SYS)` response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rp2350SysInfo {
    /// Bitmask of `SYS_INFO_*` flags actually populated by the bootrom.
    pub returned_flags: u32,
    /// `PACKAGE_SEL` (`Some(0)` = QFN-80 / RP2350B, `Some(1)` = QFN-60 / RP2350A).
    pub package_sel: Option<u32>,
    /// 64-bit random chip ID (`OTP_DATA_CHIPID0..3`: `(wafer_id << 32) | device_id`).
    pub chip_id: Option<u64>,
    /// Raw `FLASH_DEVINFO` register value, if returned.
    pub flash_devinfo: Option<u32>,
    /// Decoded CS0 flash capacity in bytes (`4096 << cs0_size`).
    pub flash_bytes: Option<u64>,
    /// Decoded CS1 flash/PSRAM capacity in bytes (`4096 << cs1_size`, `Some(0)` when absent).
    pub cs1_bytes: Option<u64>,
}

/// Decode a 4-bit RP2350 `FLASH_DEVINFO` `CS0_SIZE` / `CS1_SIZE` field into bytes.
///
/// `0` means no device (`None`); `1..=12` maps to `4096 << code` (8 KiB through 16 MiB);
/// reserved codes `13..=15` return `None`.
pub const fn decode_flash_devinfo_size(code: u8) -> Option<u64> {
    match code {
        1..=12 => Some(4096u64 << code),
        _ => None,
    }
}

/// Format an RP2350 64-bit chip ID matching `picotool info -d` (`0x...`, 16 lowercase hex digits).
pub fn format_chip_id(chip_id: u64) -> String {
    format!("0x{chip_id:016x}")
}

/// Format an RP2040 / RP2350 boot ROM version byte (at `0x0000_0013`) as a human-readable revision.
pub fn format_rom_revision(family: Family, rom_version: u8) -> String {
    match (family, rom_version) {
        (Family::Rp2040, 1) => "B0".to_string(),
        (Family::Rp2040, 2) => "B1".to_string(),
        (Family::Rp2040, 3) => "B2".to_string(),
        (Family::Rp2350, 1) => "A1".to_string(),
        (Family::Rp2350, 2) => "A2".to_string(),
        (Family::Rp2350, 3) => "A3".to_string(),
        (Family::Rp2350, 4) => "A4".to_string(),
        (_, v) => format!("v{v}"),
    }
}

/// Parse little-endian `u32` words returned by `PC_GET_INFO(PICOBOOT_GET_INFO_SYS)`.
pub fn parse_sys_info_bytes(bytes: &[u8]) -> Result<Rp2350SysInfo, BudError> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(4) {
        return Err(BudError::new(
            BudErrorCode::Usb,
            format!(
                "PICOBOOT GET_INFO_SYS response has invalid length {}",
                bytes.len()
            ),
        ));
    }
    let words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let returned_flags = words[0];
    let mut idx = 1usize;

    let mut package_sel = None;
    let mut chip_id = None;
    let mut flash_devinfo = None;
    let mut flash_bytes = None;
    let mut cs1_bytes = None;

    if returned_flags & SYS_INFO_CHIP_INFO != 0 {
        if idx + 3 > words.len() {
            return Err(BudError::new(
                BudErrorCode::Usb,
                "PICOBOOT GET_INFO_SYS truncated in CHIP_INFO",
            ));
        }
        package_sel = Some(words[idx]);
        let device_id = words[idx + 1] as u64;
        let wafer_id = words[idx + 2] as u64;
        chip_id = Some((wafer_id << 32) | device_id);
        idx += 3;
    }
    if returned_flags & SYS_INFO_CRITICAL != 0 {
        if idx + 1 > words.len() {
            return Err(BudError::new(
                BudErrorCode::Usb,
                "PICOBOOT GET_INFO_SYS truncated in CRITICAL",
            ));
        }
        idx += 1;
    }
    if returned_flags & SYS_INFO_CPU_INFO != 0 {
        if idx + 1 > words.len() {
            return Err(BudError::new(
                BudErrorCode::Usb,
                "PICOBOOT GET_INFO_SYS truncated in CPU_INFO",
            ));
        }
        idx += 1;
    }
    if returned_flags & SYS_INFO_FLASH_DEV_INFO != 0 {
        if idx + 1 > words.len() {
            return Err(BudError::new(
                BudErrorCode::Usb,
                "PICOBOOT GET_INFO_SYS truncated in FLASH_DEV_INFO",
            ));
        }
        let devinfo = words[idx];
        flash_devinfo = Some(devinfo);
        let cs0_code = ((devinfo >> 8) & 0x0f) as u8;
        let cs1_code = ((devinfo >> 12) & 0x0f) as u8;
        flash_bytes = decode_flash_devinfo_size(cs0_code);
        cs1_bytes = if cs1_code == 0 {
            Some(0)
        } else {
            decode_flash_devinfo_size(cs1_code)
        };
    }

    Ok(Rp2350SysInfo {
        returned_flags,
        package_sel,
        chip_id,
        flash_devinfo,
        flash_bytes,
        cs1_bytes,
    })
}

/// Low-level transport error returned by [`PicobootTransport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// Bulk endpoint stalled (PICOBOOT signals command errors via endpoint STALL).
    Stall,
    /// USB device was disconnected or reset.
    Disconnected,
    /// Transfer timed out.
    Timeout,
    /// Other USB / OS transport failure.
    Other(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stall => f.write_str("USB endpoint stalled"),
            Self::Disconnected => f.write_str("USB device disconnected"),
            Self::Timeout => f.write_str("USB transfer timed out"),
            Self::Other(msg) => f.write_str(msg),
        }
    }
}

impl TransportError {
    fn into_bud_error(self, context: &str) -> BudError {
        match self {
            Self::Disconnected => BudError::new(BudErrorCode::Gone, format!("{context}: {self}")),
            _ => BudError::new(BudErrorCode::Usb, format!("{context}: {self}")),
        }
    }
}

/// Abstract USB transport for [`PicobootClient`].
///
/// Implemented by [`NusbTransport`] for real hardware and by mock transports in unit tests.
pub trait PicobootTransport {
    /// Silicon family determined from the USB VID/PID (`2e8a:0003` or `2e8a:000f`).
    fn family(&self) -> Family;

    /// Human-readable USB bus/port address (`usb:<bus>-<port>`), if known.
    fn usb_address(&self) -> Option<&str> {
        None
    }

    /// Cached USB serial number string, if any.
    fn usb_serial(&self) -> Option<&str> {
        None
    }

    /// Write bytes on the Bulk OUT endpoint. An empty slice sends a USB zero-length packet (ZLP).
    fn bulk_out(&mut self, data: &[u8], timeout: Duration) -> Result<(), TransportError>;

    /// Read up to `max_len` bytes from the Bulk IN endpoint.
    /// When `max_len == 0`, reads a single USB packet expecting a zero-length packet (ZLP).
    fn bulk_in(&mut self, max_len: usize, timeout: Duration) -> Result<Vec<u8>, TransportError>;

    /// Send vendor control OUT `PICOBOOT_IF_RESET` (`bRequest = 0x41`).
    fn interface_reset(&mut self, timeout: Duration) -> Result<(), TransportError>;

    /// Send vendor control IN `PICOBOOT_IF_CMD_STATUS` (`bRequest = 0x42`, 16 bytes).
    fn cmd_status(
        &mut self,
        timeout: Duration,
    ) -> Result<[u8; PICOBOOT_CMD_STATUS_LEN], TransportError>;

    /// Clear halt/stall state on the Bulk OUT and Bulk IN endpoints.
    fn clear_halt(&mut self) -> Result<(), TransportError>;
}

// ============================================================================
// USB Discovery & `usb:<bus>-<port>` Selector Resolution
// ============================================================================

/// Map a USB `(VID, PID)` pair to a supported RP PICOBOOT silicon family.
pub const fn family_for_usb_ids(vid: u16, pid: u16) -> Option<Family> {
    match (vid, pid) {
        (VID_RASPBERRY_PI, PID_RP2040_BOOT) => Some(Family::Rp2040),
        (VID_RASPBERRY_PI, PID_RP2350_BOOT) => Some(Family::Rp2350),
        _ => None,
    }
}

/// True if a USB interface descriptor matches PICOBOOT (`class 0xFF, subclass 0x00, protocol 0x00`).
pub const fn is_picoboot_interface(class: u8, subclass: u8, protocol: u8) -> bool {
    class == PICOBOOT_INTERFACE_CLASS
        && subclass == PICOBOOT_INTERFACE_SUBCLASS
        && protocol == PICOBOOT_INTERFACE_PROTOCOL
}

/// Normalize a USB bus identifier for display and matching (`"001"` -> `"1"`, `"00"` -> `"0"`).
fn normalize_bus_id(bus_id: &str) -> String {
    let trimmed = bus_id.trim();
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        let stripped = trimmed.trim_start_matches('0');
        if stripped.is_empty() {
            "0".to_string()
        } else {
            stripped.to_string()
        }
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// Format a canonical `usb:<bus>-<port>` address string (`docs/design/budding.md` §4.1).
pub fn format_usb_address(bus_id: &str, port_chain: &[u8], device_address: u8) -> String {
    let bus = normalize_bus_id(bus_id);
    if port_chain.is_empty() {
        format!("usb:{bus}:{device_address}")
    } else {
        let ports: Vec<String> = port_chain.iter().map(|p| p.to_string()).collect();
        format!("usb:{bus}-{}", ports.join("."))
    }
}

/// Parsed `usb:<bus>-<port>` or `usb:<bus>:<addr>` device selector (`docs/design/budding.md` §4.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsbSelector {
    /// Physical bus and hub port chain (e.g. `usb:1-4.2` -> bus `"1"`, port_chain `[4, 2]`).
    BusPort { bus: String, port_chain: Vec<u8> },
    /// Bus and USB device address (e.g. `usb:1:5` -> bus `"1"`, device_address `5`).
    BusAddr { bus: String, device_address: u8 },
}

/// Parse a `usb:<bus>-<port>` (or `usb:<bus>:<addr>`) selector string.
pub fn parse_usb_selector(selector: &str) -> Option<UsbSelector> {
    let trimmed = selector.trim();
    let rest = if trimmed
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("usb:"))
    {
        &trimmed[4..]
    } else {
        return None;
    };
    if rest.is_empty() {
        return None;
    }

    if let Some((bus_part, port_part)) = rest.split_once('-') {
        let bus = normalize_bus_id(bus_part);
        if bus.is_empty() || port_part.is_empty() {
            return None;
        }
        let mut port_chain = Vec::new();
        for seg in port_part.split('.') {
            if seg.is_empty() {
                return None;
            }
            let p = seg.parse::<u8>().ok()?;
            port_chain.push(p);
        }
        return Some(UsbSelector::BusPort { bus, port_chain });
    }

    if let Some((bus_part, addr_part)) = rest.split_once(':') {
        let bus = normalize_bus_id(bus_part);
        if bus.is_empty() || addr_part.is_empty() {
            return None;
        }
        let device_address = addr_part.parse::<u8>().ok()?;
        return Some(UsbSelector::BusAddr {
            bus,
            device_address,
        });
    }

    None
}

/// Metadata for one discovered RP2040 / RP2350 PICOBOOT USB device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PicobootDeviceInfo {
    pub family: Family,
    pub vendor_id: u16,
    pub product_id: u16,
    pub interface_number: u8,
    pub bus_id: String,
    pub port_chain: Vec<u8>,
    pub device_address: u8,
    /// Canonical `usb:<bus>-<port>` selector string (`budding.md` §4.1).
    pub usb_address: String,
    pub serial_number: Option<String>,
    pub product_string: Option<String>,
}

impl PicobootDeviceInfo {
    /// True if this device matches a `usb:<bus>-<port>` or `usb:<bus>:<addr>` selector.
    pub fn matches_selector(&self, selector: &str) -> bool {
        let Some(parsed) = parse_usb_selector(selector) else {
            return false;
        };
        let my_bus = normalize_bus_id(&self.bus_id);
        match parsed {
            UsbSelector::BusPort { bus, port_chain } => {
                my_bus == bus && self.port_chain == port_chain
            }
            UsbSelector::BusAddr {
                bus,
                device_address,
            } => my_bus == bus && self.device_address == device_address,
        }
    }

    fn from_nusb(dev: &nusb::DeviceInfo) -> Option<Self> {
        let family = family_for_usb_ids(dev.vendor_id(), dev.product_id())?;
        let iface = dev
            .interfaces()
            .find(|i| is_picoboot_interface(i.class(), i.subclass(), i.protocol()))?;

        let bus_id = dev.bus_id().to_string();
        let port_chain = dev.port_chain().to_vec();
        let device_address = dev.device_address();
        let usb_address = format_usb_address(&bus_id, &port_chain, device_address);

        Some(Self {
            family,
            vendor_id: dev.vendor_id(),
            product_id: dev.product_id(),
            interface_number: iface.interface_number(),
            bus_id,
            port_chain,
            device_address,
            usb_address,
            serial_number: dev.serial_number().map(str::to_string),
            product_string: dev.product_string().map(str::to_string),
        })
    }
}

/// Resolve a selector against a pre-discovered slice of [`PicobootDeviceInfo`] (pure, testable).
pub fn resolve_from_list<'a>(
    devices: &'a [PicobootDeviceInfo],
    selector: Option<&str>,
) -> Result<&'a PicobootDeviceInfo, BudError> {
    if let Some(sel) = selector {
        if parse_usb_selector(sel).is_none() {
            return Err(BudError::new(
                BudErrorCode::NotBootsel,
                format!("invalid PICOBOOT USB selector {sel:?}; expected usb:<bus>-<port>"),
            ));
        }
        let matches: Vec<&PicobootDeviceInfo> =
            devices.iter().filter(|d| d.matches_selector(sel)).collect();
        match matches.as_slice() {
            [] => Err(BudError::new(
                BudErrorCode::NotBootsel,
                format!("no PICOBOOT device found at {sel}"),
            )),
            [one] => Ok(one),
            many => Err(BudError::new(
                BudErrorCode::Usb,
                format!("{} PICOBOOT devices matched {sel}", many.len()),
            )),
        }
    } else {
        match devices {
            [] => Err(BudError::new(
                BudErrorCode::NotBootsel,
                "no RP2040/RP2350 PICOBOOT device found",
            )),
            [one] => Ok(one),
            many => {
                let list: Vec<&str> = many.iter().map(|d| d.usb_address.as_str()).collect();
                Err(BudError::new(
                    BudErrorCode::Usb,
                    format!(
                        "multiple PICOBOOT devices found ({}); pass -s usb:<bus>-<port>",
                        list.join(", ")
                    ),
                ))
            }
        }
    }
}

/// Enumerate all connected RP2040 / RP2350 devices exposing a PICOBOOT USB interface
/// (`2e8a:0003` or `2e8a:000f`, interface class `0xFF`, subclass `0x00`, protocol `0x00`).
pub fn discover_devices() -> Result<Vec<PicobootDeviceInfo>, BudError> {
    let iter = nusb::list_devices()
        .wait()
        .map_err(|e| BudError::new(BudErrorCode::Usb, format!("USB enumeration failed: {e}")))?;
    let mut found: Vec<PicobootDeviceInfo> = iter
        .filter_map(|d| PicobootDeviceInfo::from_nusb(&d))
        .collect();
    found.sort_by(|a, b| a.usb_address.cmp(&b.usb_address));
    Ok(found)
}

// ============================================================================
// Production `nusb` Transport (Zero libusb Dependency)
// ============================================================================

/// Pure-Rust USB transport backed by [`nusb`].
pub struct NusbTransport {
    family: Family,
    usb_address: String,
    usb_serial: Option<String>,
    interface_number: u8,
    _device: nusb::Device,
    interface: nusb::Interface,
    ep_out: nusb::Endpoint<Bulk, Out>,
    ep_in: nusb::Endpoint<Bulk, In>,
    in_max_packet_size: usize,
}

impl NusbTransport {
    /// Open a discovered `nusb::DeviceInfo` and claim its PICOBOOT interface.
    pub fn open_device_info(dev_info: &nusb::DeviceInfo) -> Result<Self, BudError> {
        let meta = PicobootDeviceInfo::from_nusb(dev_info).ok_or_else(|| {
            BudError::new(
                BudErrorCode::NotBootsel,
                format!(
                    "USB device {:04x}:{:04x} has no PICOBOOT interface",
                    dev_info.vendor_id(),
                    dev_info.product_id()
                ),
            )
        })?;

        let device = dev_info.open().wait().map_err(|e| {
            BudError::new(
                BudErrorCode::Usb,
                format!("failed to open {}: {e}", meta.usb_address),
            )
        })?;

        #[cfg(not(target_os = "windows"))]
        if device.active_configuration().is_err() {
            let _ = device.set_configuration(1).wait();
        }

        let (ep_out_addr, ep_in_addr) = {
            let cfg = device.active_configuration().map_err(|e| {
                BudError::new(
                    BudErrorCode::Usb,
                    format!("no active USB configuration on {}: {e}", meta.usb_address),
                )
            })?;
            let alt = cfg
                .interface_alt_settings()
                .find(|a| {
                    a.interface_number() == meta.interface_number
                        && is_picoboot_interface(a.class(), a.subclass(), a.protocol())
                })
                .ok_or_else(|| {
                    BudError::new(
                        BudErrorCode::NotBootsel,
                        format!(
                            "PICOBOOT interface {} not found in active configuration on {}",
                            meta.interface_number, meta.usb_address
                        ),
                    )
                })?;

            let mut out_addr = None;
            let mut in_addr = None;
            for ep in alt.endpoints() {
                if ep.transfer_type() == TransferType::Bulk {
                    match ep.direction() {
                        Direction::Out => out_addr = Some(ep.address()),
                        Direction::In => in_addr = Some(ep.address()),
                    }
                }
            }
            match (out_addr, in_addr) {
                (Some(o), Some(i)) => (o, i),
                _ => {
                    return Err(BudError::new(
                        BudErrorCode::Usb,
                        format!(
                            "PICOBOOT interface {} on {} missing Bulk OUT/IN endpoints",
                            meta.interface_number, meta.usb_address
                        ),
                    ));
                }
            }
        };

        let interface = device
            .detach_and_claim_interface(meta.interface_number)
            .wait()
            .map_err(|e| {
                BudError::new(
                    BudErrorCode::Usb,
                    format!(
                        "failed to claim PICOBOOT interface {} on {}: {e}",
                        meta.interface_number, meta.usb_address
                    ),
                )
            })?;

        let ep_out = interface.endpoint::<Bulk, Out>(ep_out_addr).map_err(|e| {
            BudError::new(
                BudErrorCode::Usb,
                format!("failed to open Bulk OUT 0x{ep_out_addr:02x}: {e}"),
            )
        })?;
        let ep_in = interface.endpoint::<Bulk, In>(ep_in_addr).map_err(|e| {
            BudError::new(
                BudErrorCode::Usb,
                format!("failed to open Bulk IN 0x{ep_in_addr:02x}: {e}"),
            )
        })?;
        let in_max_packet_size = ep_in.max_packet_size().max(1);

        Ok(Self {
            family: meta.family,
            usb_address: meta.usb_address,
            usb_serial: meta.serial_number,
            interface_number: meta.interface_number,
            _device: device,
            interface,
            ep_out,
            ep_in,
            in_max_packet_size,
        })
    }

    /// Discover and open a PICOBOOT device, optionally filtered by a `usb:<bus>-<port>` selector.
    pub fn open(selector: Option<&str>) -> Result<Self, BudError> {
        let all: Vec<(PicobootDeviceInfo, nusb::DeviceInfo)> = nusb::list_devices()
            .wait()
            .map_err(|e| BudError::new(BudErrorCode::Usb, format!("USB enumeration failed: {e}")))?
            .filter_map(|d| PicobootDeviceInfo::from_nusb(&d).map(|m| (m, d)))
            .collect();

        let metas: Vec<PicobootDeviceInfo> = all.iter().map(|(m, _)| m.clone()).collect();
        let chosen_addr = resolve_from_list(&metas, selector)?.usb_address.clone();
        let (_, dev_info) = all
            .into_iter()
            .find(|(m, _)| m.usb_address == chosen_addr)
            .ok_or_else(|| {
                BudError::new(
                    BudErrorCode::Gone,
                    format!("PICOBOOT device {chosen_addr} disappeared before open"),
                )
            })?;
        Self::open_device_info(&dev_info)
    }
}

fn map_transfer_error(err: TransferError) -> TransportError {
    match err {
        TransferError::Stall => TransportError::Stall,
        TransferError::Disconnected => TransportError::Disconnected,
        TransferError::Cancelled => TransportError::Timeout,
        other => TransportError::Other(other.to_string()),
    }
}

fn round_up_to_multiple(n: usize, unit: usize) -> usize {
    let unit = unit.max(1);
    let rem = n % unit;
    if rem == 0 { n } else { n + (unit - rem) }
}

impl PicobootTransport for NusbTransport {
    fn family(&self) -> Family {
        self.family
    }

    fn usb_address(&self) -> Option<&str> {
        Some(&self.usb_address)
    }

    fn usb_serial(&self) -> Option<&str> {
        self.usb_serial.as_deref()
    }

    fn bulk_out(&mut self, data: &[u8], timeout: Duration) -> Result<(), TransportError> {
        if data.is_empty() {
            let completion = self.ep_out.transfer_blocking(Buffer::new(0), timeout);
            return completion.status.map_err(map_transfer_error);
        }
        for chunk in data.chunks(NUSB_BULK_CHUNK_SIZE) {
            let completion = self.ep_out.transfer_blocking(Buffer::from(chunk), timeout);
            completion.status.map_err(map_transfer_error)?;
        }
        Ok(())
    }

    fn bulk_in(&mut self, max_len: usize, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        if max_len == 0 {
            // `nusb` 0.2 requires IN `requested_len` to be a nonzero multiple of `max_packet_size`.
            // The device responds with a 0-byte packet, completing immediately with `actual_len == 0`.
            let completion = self
                .ep_in
                .transfer_blocking(Buffer::new(self.in_max_packet_size), timeout);
            completion.status.map_err(map_transfer_error)?;
            return Ok(completion.buffer[..completion.actual_len].to_vec());
        }

        let mut out = Vec::with_capacity(max_len);
        while out.len() < max_len {
            let remaining = max_len - out.len();
            let req_len =
                round_up_to_multiple(remaining.min(NUSB_BULK_CHUNK_SIZE), self.in_max_packet_size);
            let completion = self.ep_in.transfer_blocking(Buffer::new(req_len), timeout);
            completion.status.map_err(map_transfer_error)?;
            let got = completion.actual_len;
            out.extend_from_slice(&completion.buffer[..got]);
            if got < req_len {
                // Short packet or ZLP terminates the USB bulk IN transfer.
                break;
            }
        }
        Ok(out)
    }

    fn interface_reset(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Interface,
                    request: PICOBOOT_IF_RESET,
                    value: 0,
                    index: self.interface_number as u16,
                    data: &[],
                },
                timeout,
            )
            .wait()
            .map_err(map_transfer_error)
    }

    fn cmd_status(
        &mut self,
        timeout: Duration,
    ) -> Result<[u8; PICOBOOT_CMD_STATUS_LEN], TransportError> {
        let data = self
            .interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Interface,
                    request: PICOBOOT_IF_CMD_STATUS,
                    value: 0,
                    index: self.interface_number as u16,
                    length: PICOBOOT_CMD_STATUS_LEN as u16,
                },
                timeout,
            )
            .wait()
            .map_err(map_transfer_error)?;
        if data.len() != PICOBOOT_CMD_STATUS_LEN {
            return Err(TransportError::Other(format!(
                "cmd_status returned {} bytes, expected {}",
                data.len(),
                PICOBOOT_CMD_STATUS_LEN
            )));
        }
        let mut out = [0u8; PICOBOOT_CMD_STATUS_LEN];
        out.copy_from_slice(&data);
        Ok(out)
    }

    fn clear_halt(&mut self) -> Result<(), TransportError> {
        let r_out = self.ep_out.clear_halt().wait();
        let r_in = self.ep_in.clear_halt().wait();
        if let Err(e) = r_out {
            return Err(TransportError::Other(format!("clear_halt OUT failed: {e}")));
        }
        if let Err(e) = r_in {
            return Err(TransportError::Other(format!("clear_halt IN failed: {e}")));
        }
        Ok(())
    }
}

// ============================================================================
// PICOBOOT v1/v2 Protocol Client
// ============================================================================

/// Pure-Rust PICOBOOT v1 (RP2040) / v2 (RP2350) protocol client over any [`PicobootTransport`].
pub struct PicobootClient<T: PicobootTransport> {
    transport: T,
    next_token: u32,
    timeout: Duration,
    erase_timeout: Duration,
}

impl<T: PicobootTransport> PicobootClient<T> {
    /// Wrap a transport in a [`PicobootClient`]. Does not emit USB traffic until commands are called.
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            next_token: 1,
            timeout: DEFAULT_TRANSFER_TIMEOUT,
            erase_timeout: DEFAULT_ERASE_TIMEOUT,
        }
    }

    /// Silicon family of the connected device.
    pub fn family(&self) -> Family {
        self.transport.family()
    }

    /// Borrow the underlying transport.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Mutably borrow the underlying transport.
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Consume the client and return the underlying transport.
    pub fn into_inner(self) -> T {
        self.transport
    }

    /// Configure timeouts for normal commands and flash erases.
    pub fn with_timeouts(mut self, timeout: Duration, erase_timeout: Duration) -> Self {
        self.timeout = timeout;
        self.erase_timeout = erase_timeout;
        self
    }

    fn alloc_token(&mut self) -> u32 {
        let t = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        if self.next_token == 0 {
            self.next_token = 1;
        }
        t
    }

    /// Clear any halted endpoints and issue `PICOBOOT_IF_RESET` (`0x41`).
    pub fn reset_interface(&mut self) -> Result<(), BudError> {
        let _ = self.transport.clear_halt();
        self.transport
            .interface_reset(self.timeout)
            .map_err(|e| e.into_bud_error("PICOBOOT interface reset"))
    }

    /// Read the 16-byte `PICOBOOT_IF_CMD_STATUS` (`0x42`) control response.
    pub fn cmd_status(&mut self) -> Result<PicobootCmdStatus, BudError> {
        let raw = self
            .transport
            .cmd_status(self.timeout)
            .map_err(|e| e.into_bud_error("PICOBOOT cmd_status"))?;
        PicobootCmdStatus::decode(&raw)
    }

    fn recover_stall(&mut self, cmd_id: u8) -> BudError {
        let _ = self.transport.clear_halt();
        let code = if matches!(cmd_id, PC_OTP_READ | PC_OTP_WRITE) {
            BudErrorCode::Otp
        } else {
            BudErrorCode::Usb
        };
        match self.cmd_status() {
            Ok(st) => BudError::new(
                code,
                format!(
                    "PICOBOOT cmd 0x{cmd_id:02x} stalled: {} (token {})",
                    st.status, st.token
                ),
            ),
            Err(status_err) => BudError::new(
                code,
                format!("PICOBOOT cmd 0x{cmd_id:02x} stalled (cmd_status failed: {status_err})"),
            ),
        }
    }

    fn execute(
        &mut self,
        cmd_id: u8,
        cmd_size: u8,
        args: [u8; 16],
        data_out: Option<&[u8]>,
        data_in_len: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, BudError> {
        let is_in = (cmd_id & 0x80) != 0;
        let transfer_length = if is_in {
            u32::try_from(data_in_len).map_err(|_| {
                BudError::new(BudErrorCode::Usb, "PICOBOOT IN transfer length overflow")
            })?
        } else {
            u32::try_from(data_out.map_or(0, |d| d.len())).map_err(|_| {
                BudError::new(BudErrorCode::Usb, "PICOBOOT OUT transfer length overflow")
            })?
        };

        let token = self.alloc_token();
        let cmd = PicobootCmd::new(token, cmd_id, cmd_size, transfer_length, args);
        let pkt = cmd.encode();

        // 1. Command phase (32 bytes on Bulk OUT).
        match self.transport.bulk_out(&pkt, timeout) {
            Ok(()) => {}
            Err(TransportError::Stall) => return Err(self.recover_stall(cmd_id)),
            Err(e) => return Err(e.into_bud_error(&format!("PICOBOOT cmd 0x{cmd_id:02x}"))),
        }

        // 2. Optional data phase.
        let mut received = Vec::new();
        if transfer_length > 0 {
            if is_in {
                match self.transport.bulk_in(data_in_len, timeout) {
                    Ok(buf) => received = buf,
                    Err(TransportError::Stall) => return Err(self.recover_stall(cmd_id)),
                    Err(e) => {
                        return Err(e.into_bud_error(&format!("PICOBOOT cmd 0x{cmd_id:02x} IN")));
                    }
                }
            } else if let Some(payload) = data_out {
                match self.transport.bulk_out(payload, timeout) {
                    Ok(()) => {}
                    Err(TransportError::Stall) => return Err(self.recover_stall(cmd_id)),
                    Err(e) => {
                        return Err(e.into_bud_error(&format!("PICOBOOT cmd 0x{cmd_id:02x} OUT")));
                    }
                }
            }
        }

        // 3. Status ZLP handshake (opposite direction to data phase, or IN when no data phase).
        if is_in {
            match self.transport.bulk_out(&[], timeout) {
                Ok(()) => {}
                Err(TransportError::Stall) => return Err(self.recover_stall(cmd_id)),
                Err(e) => {
                    return Err(e.into_bud_error(&format!("PICOBOOT cmd 0x{cmd_id:02x} OUT ZLP")));
                }
            }
        } else {
            match self.transport.bulk_in(0, timeout) {
                Ok(zlp) => {
                    if !zlp.is_empty() {
                        return Err(BudError::new(
                            BudErrorCode::Usb,
                            format!(
                                "PICOBOOT cmd 0x{cmd_id:02x}: expected status ZLP, got {} bytes",
                                zlp.len()
                            ),
                        ));
                    }
                }
                Err(TransportError::Disconnected) if matches!(cmd_id, PC_REBOOT | PC_REBOOT2) => {
                    // Reboot may drop USB before the ZLP completes if the delay was very short.
                    return Ok(received);
                }
                Err(TransportError::Stall) => return Err(self.recover_stall(cmd_id)),
                Err(e) => {
                    return Err(e.into_bud_error(&format!("PICOBOOT cmd 0x{cmd_id:02x} IN ZLP")));
                }
            }
        }

        Ok(received)
    }

    /// Issue `PC_EXCLUSIVE_ACCESS` (`0x01`).
    pub fn exclusive_access(&mut self, mode: ExclusiveAccess) -> Result<(), BudError> {
        let mut args = [0u8; 16];
        args[0] = mode as u8;
        self.execute(PC_EXCLUSIVE_ACCESS, 1, args, None, 0, self.timeout)?;
        Ok(())
    }

    /// Issue `PC_EXIT_XIP` (`0x06`) so flash erase/write/read operate reliably.
    pub fn exit_xip(&mut self) -> Result<(), BudError> {
        self.execute(PC_EXIT_XIP, 0, [0u8; 16], None, 0, self.timeout)?;
        Ok(())
    }

    /// Issue `PC_ENTER_CMD_XIP` (`0x07`).
    pub fn enter_cmd_xip(&mut self) -> Result<(), BudError> {
        self.execute(PC_ENTER_CMD_XIP, 0, [0u8; 16], None, 0, self.timeout)?;
        Ok(())
    }

    /// Issue `PC_FLASH_ERASE` (`0x03`) for a 4 KiB-aligned flash range.
    pub fn flash_erase(&mut self, addr: u32, size: u32) -> Result<(), BudError> {
        if !(FLASH_BASE..FLASH_BASE + FLASH_MAX_SIZE).contains(&addr) {
            return Err(BudError::new(
                BudErrorCode::BadOffset,
                format!("flash erase address 0x{addr:08x} outside XIP flash"),
            ));
        }
        if size == 0
            || !addr.is_multiple_of(FLASH_SECTOR_SIZE)
            || !size.is_multiple_of(FLASH_SECTOR_SIZE)
        {
            return Err(BudError::new(
                BudErrorCode::BadOffset,
                format!(
                    "flash erase addr=0x{addr:08x} size=0x{size:x} must be 4096-byte aligned and non-zero"
                ),
            ));
        }
        let end = addr.checked_add(size).ok_or_else(|| {
            BudError::new(BudErrorCode::BadOffset, "flash erase range overflows u32")
        })?;
        if end > FLASH_BASE + FLASH_MAX_SIZE {
            return Err(BudError::new(
                BudErrorCode::BadOffset,
                format!("flash erase end 0x{end:08x} exceeds 16 MiB flash window"),
            ));
        }

        let mut args = [0u8; 16];
        args[0..4].copy_from_slice(&addr.to_le_bytes());
        args[4..8].copy_from_slice(&size.to_le_bytes());
        self.execute(PC_FLASH_ERASE, 8, args, None, 0, self.erase_timeout)?;
        Ok(())
    }

    /// Issue `PC_WRITE` (`0x05`) to write flash (must be 256-byte aligned) or RAM.
    pub fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), BudError> {
        if data.is_empty() {
            return Err(BudError::new(
                BudErrorCode::BadSize,
                "PICOBOOT write payload cannot be empty",
            ));
        }
        let size = u32::try_from(data.len())
            .map_err(|_| BudError::new(BudErrorCode::BadSize, "PICOBOOT write length overflow"))?;
        if (FLASH_BASE..FLASH_BASE + FLASH_MAX_SIZE).contains(&addr) {
            if !addr.is_multiple_of(FLASH_PAGE_SIZE) || !size.is_multiple_of(FLASH_PAGE_SIZE) {
                return Err(BudError::new(
                    BudErrorCode::BadOffset,
                    format!(
                        "flash write addr=0x{addr:08x} size=0x{size:x} must be 256-byte aligned"
                    ),
                ));
            }
            let end = addr.checked_add(size).ok_or_else(|| {
                BudError::new(BudErrorCode::BadOffset, "flash write range overflows u32")
            })?;
            if end > FLASH_BASE + FLASH_MAX_SIZE {
                return Err(BudError::new(
                    BudErrorCode::BadOffset,
                    format!("flash write end 0x{end:08x} exceeds 16 MiB flash window"),
                ));
            }
        }

        let mut args = [0u8; 16];
        args[0..4].copy_from_slice(&addr.to_le_bytes());
        args[4..8].copy_from_slice(&size.to_le_bytes());
        self.execute(PC_WRITE, 8, args, Some(data), 0, self.timeout)?;
        Ok(())
    }

    /// Issue `PC_READ` (`0x84`) and verify that all `size` bytes are returned.
    pub fn read(&mut self, addr: u32, size: u32) -> Result<Vec<u8>, BudError> {
        if size == 0 {
            return Err(BudError::new(
                BudErrorCode::BadSize,
                "PICOBOOT read length must be non-zero",
            ));
        }
        let mut args = [0u8; 16];
        args[0..4].copy_from_slice(&addr.to_le_bytes());
        args[4..8].copy_from_slice(&size.to_le_bytes());
        let data = self.execute(PC_READ, 8, args, None, size as usize, self.timeout)?;
        if data.len() != size as usize {
            return Err(BudError::new(
                BudErrorCode::Usb,
                format!(
                    "PICOBOOT read at 0x{addr:08x}: expected {size} bytes, got {}",
                    data.len()
                ),
            ));
        }
        Ok(data)
    }

    /// Issue RP2040 `PC_REBOOT` (`0x02`).
    pub fn reboot(&mut self, pc: u32, sp: u32, delay_ms: u32) -> Result<(), BudError> {
        let mut args = [0u8; 16];
        args[0..4].copy_from_slice(&pc.to_le_bytes());
        args[4..8].copy_from_slice(&sp.to_le_bytes());
        args[8..12].copy_from_slice(&delay_ms.to_le_bytes());
        self.execute(PC_REBOOT, 12, args, None, 0, self.timeout)?;
        Ok(())
    }

    /// Issue RP2350 `PC_REBOOT2` (`0x0a`).
    pub fn reboot2(
        &mut self,
        flags: u32,
        delay_ms: u32,
        param0: u32,
        param1: u32,
    ) -> Result<(), BudError> {
        let mut args = [0u8; 16];
        args[0..4].copy_from_slice(&flags.to_le_bytes());
        args[4..8].copy_from_slice(&delay_ms.to_le_bytes());
        args[8..12].copy_from_slice(&param0.to_le_bytes());
        args[12..16].copy_from_slice(&param1.to_le_bytes());
        self.execute(PC_REBOOT2, 16, args, None, 0, self.timeout)?;
        Ok(())
    }

    /// Reboot into normal flash boot using `PC_REBOOT` on RP2040 or `PC_REBOOT2` on RP2350.
    pub fn reboot_normal(&mut self, delay_ms: u32) -> Result<(), BudError> {
        match self.family() {
            Family::Rp2040 => self.reboot(0, 0, delay_ms),
            Family::Rp2350 => self.reboot2(REBOOT2_FLAG_REBOOT_TYPE_NORMAL, delay_ms, 0, 0),
            other => Err(BudError::new(
                BudErrorCode::WrongChip,
                format!("unsupported PICOBOOT family {other}"),
            )),
        }
    }

    /// Issue RP2350 `PC_GET_INFO` (`0x8b`, `PICOBOOT_GET_INFO_SYS`) with the requested `SYS_INFO_*` flags.
    pub fn get_sys_info(&mut self, flags: u32) -> Result<Rp2350SysInfo, BudError> {
        if self.family() != Family::Rp2350 {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "PC_GET_INFO requires RP2350, connected chip is {}",
                    self.family()
                ),
            ));
        }
        let mut args = [0u8; 16];
        args[0] = PICOBOOT_GET_INFO_SYS;
        args[4..8].copy_from_slice(&flags.to_le_bytes());
        let data = self.execute(
            PC_GET_INFO,
            16,
            args,
            None,
            GET_INFO_BUF_BYTES,
            self.timeout,
        )?;
        parse_sys_info_bytes(&data)
    }

    /// Read the 4-byte boot ROM magic/version header at `0x0000_0010` (`'M'`, `'u'`, `ver_magic`, `rom_version`).
    pub fn read_rom_version(&mut self) -> Result<Option<u8>, BudError> {
        let hdr = self.read(ROM_HEADER_ADDR, 4)?;
        if hdr[0] == b'M' && hdr[1] == b'u' {
            Ok(Some(hdr[3]))
        } else {
            Ok(None)
        }
    }

    /// Issue RP2350 `PC_OTP_READ` (`0x8c`) for `row_count` consecutive OTP rows starting at `start_row`.
    ///
    /// Returns one `u32` per row: 16-bit ECC value when `ecc == true`, or 24-bit raw value when `ecc == false`.
    pub fn otp_read(
        &mut self,
        start_row: u16,
        row_count: u16,
        ecc: bool,
    ) -> Result<Vec<u32>, BudError> {
        if self.family() != Family::Rp2350 {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "OTP read requires RP2350, connected chip is {}",
                    self.family()
                ),
            ));
        }
        if row_count == 0
            || u32::from(start_row) + u32::from(row_count) > u32::from(RP2350_OTP_ROW_COUNT)
        {
            return Err(BudError::new(
                BudErrorCode::Otp,
                format!(
                    "OTP read start=0x{start_row:03x} count={row_count} out of range (max {})",
                    RP2350_OTP_ROW_COUNT
                ),
            ));
        }
        let bytes_per_row: usize = if ecc { 2 } else { 4 };
        let xfer_len = (row_count as usize) * bytes_per_row;
        let mut args = [0u8; 16];
        args[0..2].copy_from_slice(&start_row.to_le_bytes());
        args[2..4].copy_from_slice(&row_count.to_le_bytes());
        args[4] = u8::from(ecc);

        let raw = self.execute(PC_OTP_READ, 5, args, None, xfer_len, self.timeout)?;
        if raw.len() != xfer_len {
            return Err(BudError::new(
                BudErrorCode::Otp,
                format!(
                    "OTP read row 0x{start_row:03x}: expected {xfer_len} bytes, got {}",
                    raw.len()
                ),
            ));
        }
        let mut values = Vec::with_capacity(row_count as usize);
        if ecc {
            for chunk in raw.as_chunks::<2>().0 {
                values.push(u32::from(u16::from_le_bytes(*chunk)));
            }
        } else {
            for chunk in raw.as_chunks::<4>().0 {
                let word = u32::from_le_bytes(*chunk);
                values.push(word & OTP_RAW_MAX_VALUE);
            }
        }
        Ok(values)
    }

    /// Issue RP2350 `PC_OTP_WRITE` (`0x0d`) for consecutive OTP rows starting at `start_row`.
    ///
    /// Validates every row index and value against hardware limits before sending any USB traffic.
    pub fn otp_write(&mut self, start_row: u16, values: &[u32], ecc: bool) -> Result<(), BudError> {
        if self.family() != Family::Rp2350 {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "OTP write requires RP2350, connected chip is {}",
                    self.family()
                ),
            ));
        }
        let row_count = u16::try_from(values.len())
            .map_err(|_| BudError::new(BudErrorCode::Otp, "OTP write row count exceeds u16"))?;
        if row_count == 0
            || u32::from(start_row) + u32::from(row_count) > u32::from(RP2350_OTP_ROW_COUNT)
        {
            return Err(BudError::new(
                BudErrorCode::Otp,
                format!(
                    "OTP write start=0x{start_row:03x} count={row_count} out of range (max {})",
                    RP2350_OTP_ROW_COUNT
                ),
            ));
        }
        let max_val = if ecc {
            OTP_ECC_MAX_VALUE
        } else {
            OTP_RAW_MAX_VALUE
        };
        let mut payload = Vec::with_capacity(values.len() * if ecc { 2 } else { 4 });
        for (i, &val) in values.iter().enumerate() {
            if val > max_val {
                return Err(BudError::new(
                    BudErrorCode::Otp,
                    format!(
                        "OTP row 0x{:03x} value 0x{val:x} exceeds limit 0x{max_val:x}",
                        start_row + i as u16
                    ),
                ));
            }
            if ecc {
                payload.extend_from_slice(&(val as u16).to_le_bytes());
            } else {
                payload.extend_from_slice(&val.to_le_bytes());
            }
        }

        let mut args = [0u8; 16];
        args[0..2].copy_from_slice(&start_row.to_le_bytes());
        args[2..4].copy_from_slice(&row_count.to_le_bytes());
        args[4] = u8::from(ecc);
        self.execute(PC_OTP_WRITE, 5, args, Some(&payload), 0, self.timeout)?;
        Ok(())
    }
}

// ============================================================================
// UF2 -> Sector Erase & 256-Byte Page Write Planning
// ============================================================================

/// Planned flash operations derived from a validated UF2 image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uf2FlashPlan {
    /// 4 KiB-aligned `(start_addr, byte_len)` erase chunks (each `<= MAX_ERASE_CHUNK_BYTES`).
    pub erase_chunks: Vec<(u32, u32)>,
    /// 256-byte aligned pages in ascending address order (unwritten padding bytes filled with `0xFF`).
    pub pages: BTreeMap<u32, [u8; FLASH_PAGE_SIZE as usize]>,
    /// Total bytes to erase.
    pub erase_bytes: u64,
    /// Total bytes to write (`pages.len() * 256`).
    pub write_bytes: u64,
    /// True if a leading RP2350-E10 absolute-family block (`0xe48bff57`) was skipped.
    pub skipped_e10_block: bool,
}

impl Uf2FlashPlan {
    /// Highest XIP address written by this plan (256-byte page aligned).
    pub fn max_end_addr(&self) -> u32 {
        self.pages
            .keys()
            .next_back()
            .map_or(FLASH_BASE, |&addr| addr + FLASH_PAGE_SIZE)
    }
}

fn check_plan_fits_flash(
    plan: &Uf2FlashPlan,
    flash_bytes: Option<u64>,
    family: Family,
) -> Result<(), BudError> {
    // Unknown size: assume the smallest common board (same defaults as `plisp device bud`),
    // so an oversized image is rejected before the erase starts, not after.
    let flash_bytes = flash_bytes.or(match family {
        Family::Rp2040 => Some(2 << 20),
        Family::Rp2350 => Some(4 << 20),
        _ => None,
    });
    if let Some(bytes) = flash_bytes {
        let max_end = u64::from(plan.max_end_addr());
        let flash_end = u64::from(FLASH_BASE) + bytes;
        if max_end > flash_end {
            return Err(BudError::new(
                BudErrorCode::TooLittleFlash,
                format!(
                    "UF2 target end 0x{max_end:08x} exceeds flash size {bytes} bytes (0x{flash_end:08x})"
                ),
            ));
        }
    }
    Ok(())
}

/// Validate a UF2 image for `family` (via `check_uf2`), skip any leading RP2350-E10 block,
/// and build the 4 KiB-aligned sector erase plan and 256-byte page write map.
pub fn plan_uf2_flash(uf2: &[u8], family: Family) -> Result<Uf2FlashPlan, BudError> {
    let (summary, blocks) = validated_data_blocks(uf2, family)?;
    let mut pages: BTreeMap<u32, [u8; FLASH_PAGE_SIZE as usize]> = BTreeMap::new();

    for blk in &blocks {
        if blk.payload.is_empty() {
            continue;
        }
        let start = blk.target_addr;
        let len = blk.payload.len() as u32;
        let end = start.checked_add(len).ok_or_else(|| {
            BudError::new(
                BudErrorCode::BadOffset,
                format!(
                    "UF2 block {} address 0x{start:08x} + {len} overflows u32",
                    blk.block_no
                ),
            )
        })?;
        if start < FLASH_BASE || end > FLASH_BASE + FLASH_MAX_SIZE {
            return Err(BudError::new(
                BudErrorCode::BadOffset,
                format!(
                    "UF2 block {} range 0x{start:08x}..0x{end:08x} outside XIP flash (0x{FLASH_BASE:08x}..0x{:08x})",
                    blk.block_no,
                    FLASH_BASE + FLASH_MAX_SIZE
                ),
            ));
        }

        for (i, &byte) in blk.payload.iter().enumerate() {
            let addr = start + i as u32;
            let page_addr = addr & !(FLASH_PAGE_SIZE - 1);
            let offset = (addr - page_addr) as usize;
            let page = pages
                .entry(page_addr)
                .or_insert([0xFFu8; FLASH_PAGE_SIZE as usize]);
            page[offset] = byte;
        }
    }

    if pages.is_empty() {
        return Err(BudError::new(
            BudErrorCode::BadUf2,
            "UF2 image contains no flash payload bytes",
        ));
    }

    // Collect unique 4 KiB sectors covering every written page, then coalesce into bounded chunks.
    let mut sectors = BTreeSet::new();
    for &page_addr in pages.keys() {
        sectors.insert(page_addr & !(FLASH_SECTOR_SIZE - 1));
    }

    let mut erase_chunks: Vec<(u32, u32)> = Vec::new();
    for sector in sectors {
        if let Some((start, len)) = erase_chunks.last_mut()
            && *start + *len == sector
            && *len + FLASH_SECTOR_SIZE <= MAX_ERASE_CHUNK_BYTES
        {
            *len += FLASH_SECTOR_SIZE;
            continue;
        }
        erase_chunks.push((sector, FLASH_SECTOR_SIZE));
    }

    let erase_bytes: u64 = erase_chunks.iter().map(|&(_, len)| u64::from(len)).sum();
    let write_bytes = (pages.len() as u64) * u64::from(FLASH_PAGE_SIZE);

    Ok(Uf2FlashPlan {
        erase_chunks,
        pages,
        erase_bytes,
        write_bytes,
        skipped_e10_block: summary.has_e10_block,
    })
}

/// Group contiguous 256-byte pages into `(start_addr, expected_bytes)` verification chunks
/// (each at most `VERIFY_READ_CHUNK_BYTES`).
fn contiguous_verify_chunks(
    pages: &BTreeMap<u32, [u8; FLASH_PAGE_SIZE as usize]>,
) -> Vec<(u32, Vec<u8>)> {
    let mut chunks: Vec<(u32, Vec<u8>)> = Vec::new();
    for (&page_addr, data) in pages {
        if let Some((start, buf)) = chunks.last_mut()
            && *start + (buf.len() as u32) == page_addr
            && buf.len() + data.len() <= VERIFY_READ_CHUNK_BYTES as usize
        {
            buf.extend_from_slice(data);
            continue;
        }
        chunks.push((page_addr, data.to_vec()));
    }
    chunks
}

// ============================================================================
// High-Level Flasher & PicobootOps Implementation
// ============================================================================

/// High-level RP2040 / RP2350 PICOBOOT flasher implementing both [`Flasher`] and [`PicobootOps`].
pub struct RpPicobootFlasher<T: PicobootTransport> {
    client: PicobootClient<T>,
    exclusive: bool,
    xip_exited: bool,
    reboot_delay_ms: u32,
    cached_flash_bytes: Option<Option<u64>>,
}

impl RpPicobootFlasher<NusbTransport> {
    /// Discover and open a PICOBOOT device over `nusb`, optionally selecting by `usb:<bus>-<port>`,
    /// and reset the PICOBOOT interface to a clean state.
    pub fn open(selector: Option<&str>) -> Result<Self, BudError> {
        let transport = NusbTransport::open(selector)?;
        let mut flasher = Self::from_transport(transport);
        flasher.client.reset_interface()?;
        Ok(flasher)
    }

    /// Open a specific discovered `nusb::DeviceInfo` and reset its PICOBOOT interface.
    pub fn open_device_info(dev_info: &nusb::DeviceInfo) -> Result<Self, BudError> {
        let transport = NusbTransport::open_device_info(dev_info)?;
        let mut flasher = Self::from_transport(transport);
        flasher.client.reset_interface()?;
        Ok(flasher)
    }
}

impl<T: PicobootTransport> RpPicobootFlasher<T> {
    /// Wrap any [`PicobootTransport`] (such as a mock transport in tests).
    pub fn from_transport(transport: T) -> Self {
        Self::from_client(PicobootClient::new(transport))
    }

    /// Wrap an existing [`PicobootClient`].
    pub fn from_client(client: PicobootClient<T>) -> Self {
        Self {
            client,
            exclusive: false,
            xip_exited: false,
            reboot_delay_ms: DEFAULT_REBOOT_DELAY_MS,
            cached_flash_bytes: None,
        }
    }

    /// Override the reboot delay passed to `PC_REBOOT` / `PC_REBOOT2`.
    pub fn with_reboot_delay_ms(mut self, delay_ms: u32) -> Self {
        self.reboot_delay_ms = delay_ms;
        self
    }

    /// Borrow the underlying [`PicobootClient`].
    pub fn client(&self) -> &PicobootClient<T> {
        &self.client
    }

    /// Mutably borrow the underlying [`PicobootClient`].
    pub fn client_mut(&mut self) -> &mut PicobootClient<T> {
        &mut self.client
    }

    fn query_rp2350_flash_devinfo(&mut self) -> Result<(Rp2350SysInfo, bool), BudError> {
        let sys = self
            .client
            .get_sys_info(SYS_INFO_CHIP_INFO | SYS_INFO_FLASH_DEV_INFO)?;
        // On RP2350, bootrom initializes FLASH_DEVINFO to 16 MiB CS0 / 0 CS1 unless
        // OTP_DATA_BOOT_FLAGS0.FLASH_DEVINFO_ENABLE (bit 5, RBIT-3 at rows 0x48..=0x4a)
        // is fused in OTP. Only report flash/PSRAM sizes when that OTP flag is enabled.
        let flash_devinfo_enabled = match self.client.otp_read(OTP_DATA_BOOT_FLAGS0_ROW, 3, false) {
            Ok(rows) if rows.len() == 3 => {
                let voted = (rows[0] & rows[1]) | (rows[1] & rows[2]) | (rows[0] & rows[2]);
                (voted & OTP_DATA_BOOT_FLAGS0_FLASH_DEVINFO_ENABLE_BIT) != 0
            }
            _ => false,
        };
        Ok((sys, flash_devinfo_enabled))
    }

    /// Consume the flasher and return its [`PicobootClient`].
    pub fn into_client(self) -> PicobootClient<T> {
        self.client
    }

    /// Parse `otp-rows.json` bytes and write + verify the validated RP2350 OTP rows.
    pub fn write_otp_rows_json(
        &mut self,
        json_bytes: &[u8],
        cancel: &AtomicBool,
    ) -> Result<(), BudError> {
        let spec = OtpRowSpec::parse_json(json_bytes)?;
        self.write_otp_rows(&spec, cancel)
    }

    fn check_cancel(cancel: &AtomicBool, stage: &str) -> Result<(), BudError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(BudError::new(
                BudErrorCode::Cancelled,
                format!("PICOBOOT {stage} cancelled"),
            ));
        }
        Ok(())
    }

    fn ensure_exclusive(&mut self) -> Result<(), BudError> {
        if !self.exclusive {
            self.client
                .exclusive_access(ExclusiveAccess::ExclusiveAndEject)?;
            self.exclusive = true;
        }
        Ok(())
    }

    fn ensure_flash_ready(&mut self) -> Result<(), BudError> {
        self.ensure_exclusive()?;
        if !self.xip_exited {
            self.client.exit_xip()?;
            self.xip_exited = true;
        }
        Ok(())
    }

    fn write_plan(
        &mut self,
        plan: &Uf2FlashPlan,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        Self::check_cancel(cancel, "flash")?;
        self.ensure_flash_ready()?;

        // 1. Erase 4 KiB-aligned sectors.
        let mut erased: u64 = 0;
        progress(Progress::new(ProgressStage::Erasing, 0, plan.erase_bytes));
        for &(addr, size) in &plan.erase_chunks {
            Self::check_cancel(cancel, "erase")?;
            self.client.flash_erase(addr, size)?;
            erased += u64::from(size);
            progress(Progress::new(
                ProgressStage::Erasing,
                erased,
                plan.erase_bytes,
            ));
        }

        // 2. Program 256-byte pages.
        let mut written: u64 = 0;
        progress(Progress::new(ProgressStage::Writing, 0, plan.write_bytes));
        for (&page_addr, page_bytes) in &plan.pages {
            Self::check_cancel(cancel, "write")?;
            self.client.write(page_addr, page_bytes)?;
            written += page_bytes.len() as u64;
            progress(Progress::new(
                ProgressStage::Writing,
                written,
                plan.write_bytes,
            ));
        }

        Ok(())
    }

    fn verify_plan(
        &mut self,
        plan: &Uf2FlashPlan,
        cancel: &AtomicBool,
        mut progress: Option<&mut dyn FnMut(Progress)>,
    ) -> Result<(), BudError> {
        Self::check_cancel(cancel, "verify")?;
        self.ensure_flash_ready()?;

        let chunks = contiguous_verify_chunks(&plan.pages);
        let mut verified: u64 = 0;
        if let Some(cb) = progress.as_deref_mut() {
            cb(Progress::new(ProgressStage::Verifying, 0, plan.write_bytes));
        }

        for (start_addr, expected) in &chunks {
            Self::check_cancel(cancel, "verify")?;
            let actual = self.client.read(*start_addr, expected.len() as u32)?;
            if actual != *expected {
                if let Some((offset, (&exp, &got))) = expected
                    .iter()
                    .zip(actual.iter())
                    .enumerate()
                    .find(|(_, (e, g))| e != g)
                {
                    let bad_addr = start_addr + offset as u32;
                    return Err(BudError::new(
                        BudErrorCode::Verify,
                        format!(
                            "flash read-back mismatch at 0x{bad_addr:08x}: expected 0x{exp:02x}, got 0x{got:02x}"
                        ),
                    ));
                }
                return Err(BudError::new(
                    BudErrorCode::Verify,
                    format!(
                        "flash read-back length mismatch at 0x{start_addr:08x}: expected {} bytes, got {}",
                        expected.len(),
                        actual.len()
                    ),
                ));
            }
            verified += expected.len() as u64;
            if let Some(cb) = progress.as_deref_mut() {
                cb(Progress::new(
                    ProgressStage::Verifying,
                    verified,
                    plan.write_bytes,
                ));
            }
        }

        Ok(())
    }
}

impl<T: PicobootTransport> Flasher for RpPicobootFlasher<T> {
    fn family(&self) -> Family {
        self.client.family()
    }

    fn identify(&mut self) -> Result<ChipInfo, BudError> {
        match self.client.family() {
            Family::Rp2350 => {
                let (sys, flash_devinfo_enabled) = self.query_rp2350_flash_devinfo()?;
                // Best-effort ROM version read for stepping string ("A1".."A4").
                let revision = match self.client.read_rom_version() {
                    Ok(Some(v)) => format_rom_revision(Family::Rp2350, v),
                    _ => String::new(),
                };
                let flash_bytes = if flash_devinfo_enabled {
                    sys.flash_bytes
                } else {
                    None
                };
                self.cached_flash_bytes = Some(flash_bytes);
                Ok(ChipInfo {
                    family: Family::Rp2350,
                    revision,
                    chip_id: sys.chip_id.map(format_chip_id),
                    mac: None,
                    flash_bytes,
                    psram_bytes: if flash_devinfo_enabled {
                        sys.cs1_bytes
                    } else {
                        None
                    },
                })
            }
            Family::Rp2040 => {
                let rom_ver = self.client.read_rom_version()?;
                let revision = rom_ver
                    .map(|v| format_rom_revision(Family::Rp2040, v))
                    .unwrap_or_default();
                self.cached_flash_bytes = Some(None);
                Ok(ChipInfo {
                    family: Family::Rp2040,
                    revision,
                    chip_id: None,
                    mac: None,
                    flash_bytes: None,
                    psram_bytes: Some(0),
                })
            }
            other => Err(BudError::new(
                BudErrorCode::WrongChip,
                format!("unsupported PICOBOOT family {other}"),
            )),
        }
    }

    fn write(
        &mut self,
        img: &VerifiedImage,
        _mode: WriteMode,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        let family = self.family();
        if img.chip != family {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "image is for {}, connected PICOBOOT chip is {family}",
                    img.chip
                ),
            ));
        }
        let uf2 = img.uf2_bytes().ok_or_else(|| {
            BudError::new(
                BudErrorCode::BadImage,
                format!("PICOBOOT flasher requires a UF2 image, got {}", img.kind()),
            )
        })?;
        let plan = plan_uf2_flash(uf2, family)?;
        let flash_bytes = match self.cached_flash_bytes {
            Some(cached) => cached,
            None if family == Family::Rp2040 => None,
            None => {
                let (sys, enabled) = self.query_rp2350_flash_devinfo()?;
                let fb = if enabled { sys.flash_bytes } else { None };
                self.cached_flash_bytes = Some(fb);
                fb
            }
        };
        check_plan_fits_flash(&plan, flash_bytes, family)?;
        let never_cancel = AtomicBool::new(false);
        self.write_plan(&plan, &never_cancel, progress)
    }

    fn verify(&mut self, img: &VerifiedImage) -> Result<(), BudError> {
        let family = self.family();
        if img.chip != family {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "image is for {}, connected PICOBOOT chip is {family}",
                    img.chip
                ),
            ));
        }
        let uf2 = img.uf2_bytes().ok_or_else(|| {
            BudError::new(
                BudErrorCode::BadImage,
                format!("PICOBOOT verify requires a UF2 image, got {}", img.kind()),
            )
        })?;
        let plan = plan_uf2_flash(uf2, family)?;
        let never_cancel = AtomicBool::new(false);
        self.verify_plan(&plan, &never_cancel, None)
    }

    fn restart(&mut self) -> Result<(), BudError> {
        self.client.reboot_normal(self.reboot_delay_ms)?;
        self.exclusive = false;
        self.xip_exited = false;
        Ok(())
    }
}

impl<T: PicobootTransport> PicobootOps for RpPicobootFlasher<T> {
    fn chip_id(&mut self) -> Result<ChipInfo, BudError> {
        self.identify()
    }

    fn flash_uf2(
        &mut self,
        uf2: &[u8],
        verify: bool,
        reboot: bool,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<ChipInfo, BudError> {
        Self::check_cancel(cancel, "flash")?;
        let family = self.family();
        let plan = plan_uf2_flash(uf2, family)?;
        let info = self.identify()?;
        check_plan_fits_flash(&plan, info.flash_bytes, family)?;

        self.write_plan(&plan, cancel, progress)?;

        if verify {
            self.verify_plan(&plan, cancel, Some(progress))?;
        }

        if reboot {
            Self::check_cancel(cancel, "reboot")?;
            progress(Progress::new(ProgressStage::Restarting, 0, 1));
            self.restart()?;
            progress(Progress::new(ProgressStage::Restarting, 1, 1));
        }

        Ok(info)
    }

    fn write_otp_rows(&mut self, spec: &OtpRowSpec, cancel: &AtomicBool) -> Result<(), BudError> {
        Self::check_cancel(cancel, "OTP write")?;
        if self.family() != Family::Rp2350 {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "OTP programming requires RP2350, connected chip is {}",
                    self.family()
                ),
            ));
        }
        // Always validate the full spec before touching hardware.
        spec.validate()?;

        self.ensure_exclusive()?;

        for row in &spec.rows {
            Self::check_cancel(cancel, "OTP write")?;
            self.client.otp_write(row.row, &[row.value], row.ecc)?;

            Self::check_cancel(cancel, "OTP verify")?;
            let readback = self.client.otp_read(row.row, 1, row.ecc)?;
            let got = *readback.first().ok_or_else(|| {
                BudError::new(
                    BudErrorCode::Otp,
                    format!("OTP read-back for row 0x{:03x} returned no data", row.row),
                )
            })?;

            let matches = match row.mask {
                Some(mask) => (got & mask) == (row.value & mask),
                None => got == row.value,
            };
            if !matches {
                return Err(BudError::new(
                    BudErrorCode::Verify,
                    format!(
                        "OTP row 0x{:03x} verify mismatch: expected 0x{:x}, got 0x{:x}",
                        row.row, row.value, got
                    ),
                ));
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;

    fn plan_ending_at(offset: u32) -> Uf2FlashPlan {
        let mut pages = BTreeMap::new();
        pages.insert(FLASH_BASE + offset, [0xFF; FLASH_PAGE_SIZE as usize]);
        Uf2FlashPlan {
            erase_chunks: Vec::new(),
            pages,
            erase_bytes: 0,
            write_bytes: u64::from(FLASH_PAGE_SIZE),
            skipped_e10_block: false,
        }
    }

    #[test]
    fn unknown_flash_size_uses_the_family_default() {
        // RP2040 default is 2 MiB: a page at 3 MiB must be refused before any erase.
        let too_big = plan_ending_at(3 << 20);
        assert!(check_plan_fits_flash(&too_big, None, Family::Rp2040).is_err());
        assert!(check_plan_fits_flash(&plan_ending_at(1 << 20), None, Family::Rp2040).is_ok());
        // RP2350 default is 4 MiB.
        assert!(check_plan_fits_flash(&too_big, None, Family::Rp2350).is_ok());
        assert!(check_plan_fits_flash(&plan_ending_at(5 << 20), None, Family::Rp2350).is_err());
    }

    #[test]
    fn a_known_flash_size_wins_over_the_default() {
        let plan = plan_ending_at(3 << 20);
        assert!(check_plan_fits_flash(&plan, Some(16 << 20), Family::Rp2040).is_ok());
        assert!(check_plan_fits_flash(&plan, Some(1 << 20), Family::Rp2350).is_err());
    }
}
