//! Espressif ROM download flasher (`espflash` + `serialport`, no `libudev`).
//!
//! Promotes the TB-24 ESP32-S3 budding tracer (`docs/plans/tracers/TB-24-bud-esp32s3.md`) into
//! the production [`EspRomFlasher`] backend supporting ESP32-S3, ESP32, and ESP32-C3 under
//! `docs/design/budding.md` §3, §5, §6 (CADR-0298, CADR-0308).
//!
//! # Key invariants (CADR-0298 §3 & TB-24 F1–F4)
//!
//! - **Allow-list discovery (CADR-0298 §3):** Auto-scan touches `303a:1001` (Espressif native
//!   USB Serial/JTAG) ONLY. Generic USB-UART bridges (`1a86:7523` CH340, `1a86:55d4` CH9102,
//!   `10c4:ea60` CP2102) are NEVER auto-scanned and are touched only when explicitly named via
//!   `port_override` (`-s PORT`).
//! - **No reset on open or connect (CADR-0298 §3, WS-FW-16 §4):** Ports are opened with
//!   `preserve_dtr_on_open()`, dropping RTS before DTR, and `espflash` always connects with
//!   `ResetBeforeOperation::NoReset`.
//! - **TB-24-F1 (blank-flash boot loop):** [`peek_blank_loop`] reads the ROM banner and detects
//!   `invalid header: 0xffffffff` without resetting the board.
//! - **TB-24-F2 (watch mode + immediate watchdog disarm):** [`watch_for_rom`] polls every 250 ms
//!   with `NoReset` SYNC, and immediately after SYNC (before stub upload) disarms the ESP32-S3
//!   RTC WDT (`0x6000_80B0` / `0x6000_8098`) and SWD (`0x6000_80B4` / `0x6000_80B8`).
//! - **TB-24-F3 (single-call `write_bins_to_flash`):** `espflash 4.7`'s `write_bins_to_flash`
//!   writes all segments, verifies ROM MD5 per segment, and resets the chip on return
//!   (`ResetAfterOperation::WatchdogReset` on ESP32-S3/ESP32-C3). All segments go in ONE call
//!   (`erase_flash` only for [`WriteMode::EraseAll`]), and subsequent [`Flasher::verify`] /
//!   [`Flasher::restart`] calls succeed idempotently without talking to a restarted board.
//! - **TB-24-F4 (serial normalization + gated safe-mode reset):** [`normalize_serial`] strips `:`
//!   and lowercases (`70:04:1D:CD:2C:A8` == `70041dcd2ca8`), and [`usb_jtag_reset_into_rom`] is
//!   gated behind [`RebudSafeModeConsent`] for explicit `--rebud` safe-mode boards only.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::format;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::string::{String, ToString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use std::vec;
use std::vec::Vec;

use espflash::connection::{Connection, Port, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::{DeviceInfo, Flasher as EspFlasher};
use espflash::image_format::Segment;
use espflash::target::{Chip, ProgressCallbacks};
use serialport::{FlowControl, SerialPort, SerialPortType, UsbPortInfo};
use sha2::{Digest, Sha256};

use crate::error::{BudError, BudErrorCode};
use crate::esp_image::check_esp_segments_layout;
use crate::flasher::Flasher;
use crate::types::{
    ChipInfo, Family, PID_ESP_USB_SERIAL_JTAG, PID_PLISP_BOARD, Progress, ProgressStage,
    VID_ESPRESSIF, VID_PLISP, VerifiedImage, VerifiedPayload, WriteMode,
};

pub use crate::types::normalize_serial;

/// Default ROM download / initial SYNC baud rate.
pub const DEFAULT_BAUD: u32 = 115_200;

/// Default watch-mode polling interval (`TB-24-F2`).
pub const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Default window for [`peek_blank_loop`] (one ESP32-S3 TG0WDT blank-flash loop is ~2.6 s, `TB-24-F1`).
pub const DEFAULT_BLANK_PEEK_TIMEOUT: Duration = Duration::from_millis(3000);

/// ROM banner substring emitted by an ESP32-S3 with blank/erased flash (`TB-24-F1`).
pub const BLANK_LOOP_MARKER: &[u8] = b"invalid header: 0xffffffff";

/// ROM banner substring emitted when the chip is already waiting in serial download mode.
pub const DOWNLOAD_MODE_MARKER: &[u8] = b"waiting for download";

/// WCH USB VID (`1a86`, CH340 / CH9102 generic bridges).
pub const VID_WCH: u16 = 0x1a86;
/// WCH CH340 USB PID (`7523`).
pub const PID_CH340: u16 = 0x7523;
/// WCH CH9102 USB PID (`55d4`).
pub const PID_CH9102: u16 = 0x55d4;
/// Silicon Labs USB VID (`10c4`, CP2102 generic bridge).
pub const VID_SILABS: u16 = 0x10c4;
/// Silicon Labs CP2102 / CP210x USB PID (`ea60`).
pub const PID_CP2102: u16 = 0xea60;

/// Generic USB-UART bridges that require explicit `-s PORT` (`CADR-0298` §3 item 4).
pub const GENERIC_BRIDGE_USB_IDS: &[(u16, u16)] = &[
    (VID_WCH, PID_CH340),
    (VID_WCH, PID_CH9102),
    (VID_SILABS, PID_CP2102),
];

/// ESP32-S3 RTC WDT write-protect register (`TB-24-F2`).
pub const ESP32S3_RTC_WDT_WPROTECT: u32 = 0x6000_80B0;
/// ESP32-S3 RTC WDT config0 register (`TB-24-F2`).
pub const ESP32S3_RTC_WDT_CONFIG0: u32 = 0x6000_8098;
/// ESP32-S3 RTC WDT write-protect unlock key.
pub const ESP32S3_RTC_WDT_WKEY: u32 = 0x50D8_3AA1;

/// ESP32-S3 Super Watchdog (SWD) config register (`TB-24-F2`).
pub const ESP32S3_SWD_CONF: u32 = 0x6000_80B4;
/// ESP32-S3 Super Watchdog write-protect register (`TB-24-F2`).
pub const ESP32S3_SWD_WPROTECT: u32 = 0x6000_80B8;
/// ESP32-S3 Super Watchdog write-protect unlock key.
pub const ESP32S3_SWD_WKEY: u32 = 0x8F1D_312A;
/// `SWD_AUTO_FEED_EN` bit in `RTC_CNTL_SWD_CONF_REG`.
pub const ESP32S3_SWD_AUTO_FEED_BIT: u32 = 1 << 31;

/// ESP32-C3 RTC WDT write-protect register.
pub const ESP32C3_RTC_WDT_WPROTECT: u32 = 0x6000_80A8;
/// ESP32-C3 RTC WDT config0 register.
pub const ESP32C3_RTC_WDT_CONFIG0: u32 = 0x6000_8090;

/// esptool's USB Serial/JTAG RTS/DTR reset sequence (`(rts, dtr, delay_ms)`).
///
/// Only executed when [`RebudSafeModeConsent`] proves an explicit `--rebud` safe-mode board
/// (`TB-24-F4`).
pub const USB_JTAG_RESET_SEQUENCE: &[(bool, bool, u64)] = &[
    (false, false, 100),
    (false, true, 100),
    (true, false, 100),
    (false, false, 0),
];

// ---------------------------------------------------------------------------
// Port discovery & CADR-0298 §3 allow-list filtering
// ---------------------------------------------------------------------------

/// Classification of a host serial port under `CADR-0298` §3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EspPortKind {
    /// Espressif built-in USB Serial/JTAG (`303a:1001`); eligible for automatic ROM discovery.
    NativeUsbSerialJtag,
    /// Generic USB-UART bridge (`1a86:7523`, `1a86:55d4`, `10c4:ea60`); requires explicit `-s PORT`.
    GenericBridge,
    /// Running p'lisp board (`1209:0001`); not in ROM mode, requires `--rebud`.
    PlispBoard,
    /// Any other USB or non-USB serial port; never auto-scanned, only via explicit `-s PORT`.
    Other,
}

/// Metadata for a discovered host serial port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EspPortInfo {
    /// OS device path (e.g. `/dev/ttyACM0`, `/dev/cu.usbmodem1101`, `COM4`).
    pub port_name: String,
    /// USB Vendor ID, when enumerated over USB.
    pub vid: Option<u16>,
    /// USB Product ID, when enumerated over USB.
    pub pid: Option<u16>,
    /// Raw USB serial string reported by the OS (may contain colons / uppercase hex).
    pub serial_number: Option<String>,
    /// Normalized serial (`normalize_serial`: colon-stripped lowercase hex, `TB-24-F4`).
    pub normalized_serial: Option<String>,
    /// USB manufacturer string, if reported.
    pub manufacturer: Option<String>,
    /// USB product string, if reported.
    pub product: Option<String>,
    /// Port classification under `CADR-0298` §3.
    pub kind: EspPortKind,
}

impl EspPortInfo {
    /// Construct port metadata from USB enumeration fields.
    pub fn from_usb(
        port_name: impl Into<String>,
        vid: u16,
        pid: u16,
        serial_number: Option<String>,
        manufacturer: Option<String>,
        product: Option<String>,
    ) -> Self {
        let normalized_serial = serial_number
            .as_deref()
            .map(normalize_serial)
            .filter(|s| !s.is_empty());
        Self {
            port_name: port_name.into(),
            vid: Some(vid),
            pid: Some(pid),
            serial_number,
            normalized_serial,
            manufacturer,
            product,
            kind: classify_usb_id(vid, pid),
        }
    }

    /// Construct port metadata for a non-USB or unenumerated serial path (e.g. symlink `-s`).
    pub fn other(port_name: impl Into<String>) -> Self {
        Self {
            port_name: port_name.into(),
            vid: None,
            pid: None,
            serial_number: None,
            normalized_serial: None,
            manufacturer: None,
            product: None,
            kind: EspPortKind::Other,
        }
    }

    /// True if this port carries a USB serial matching `expected` after [`normalize_serial`] (`TB-24-F4`).
    pub fn matches_serial(&self, expected: &str) -> bool {
        let Some(ref mine) = self.normalized_serial else {
            return false;
        };
        serials_match(mine, expected)
    }

    /// Convert to `serialport::UsbPortInfo` for `espflash::connection::Connection`.
    pub fn to_usb_port_info(&self) -> UsbPortInfo {
        UsbPortInfo {
            vid: self.vid.unwrap_or(0),
            pid: self.pid.unwrap_or(0),
            serial_number: self.serial_number.clone(),
            manufacturer: self.manufacturer.clone(),
            product: self.product.clone(),
        }
    }
}

/// True if `(vid, pid)` is the Espressif native USB Serial/JTAG controller (`303a:1001`).
pub const fn is_allowlisted_rom_id(vid: u16, pid: u16) -> bool {
    vid == VID_ESPRESSIF && pid == PID_ESP_USB_SERIAL_JTAG
}

/// True if `(vid, pid)` is a generic USB-UART bridge (`1a86:7523`, `1a86:55d4`, `10c4:ea60`).
pub const fn is_generic_bridge_id(vid: u16, pid: u16) -> bool {
    matches!(
        (vid, pid),
        (VID_WCH, PID_CH340) | (VID_WCH, PID_CH9102) | (VID_SILABS, PID_CP2102)
    )
}

/// Classify a USB `(vid, pid)` pair under `CADR-0298` §3.
pub const fn classify_usb_id(vid: u16, pid: u16) -> EspPortKind {
    if is_allowlisted_rom_id(vid, pid) {
        EspPortKind::NativeUsbSerialJtag
    } else if is_generic_bridge_id(vid, pid) {
        EspPortKind::GenericBridge
    } else if vid == VID_PLISP && pid == PID_PLISP_BOARD {
        EspPortKind::PlispBoard
    } else {
        EspPortKind::Other
    }
}

/// Compare two USB serial / MAC strings after colon-stripping and lowercasing (`TB-24-F4`).
///
/// Returns `false` if either normalized string is empty.
pub fn serials_match(a: &str, b: &str) -> bool {
    let na = normalize_serial(a);
    let nb = normalize_serial(b);
    !na.is_empty() && na == nb
}

/// Deduplicate macOS `/dev/tty.*` entries when their corresponding `/dev/cu.*` callout device
/// is also present (matching `plisp-cli` serial discovery).
pub fn deduplicate_macos_ports(mut ports: Vec<EspPortInfo>) -> Vec<EspPortInfo> {
    let cu_suffixes: BTreeSet<String> = ports
        .iter()
        .filter_map(|p| p.port_name.strip_prefix("/dev/cu.").map(str::to_string))
        .collect();
    if !cu_suffixes.is_empty() {
        ports.retain(|p| match p.port_name.strip_prefix("/dev/tty.") {
            Some(suffix) => !cu_suffixes.contains(suffix),
            None => true,
        });
    }
    ports
}

/// Filter serial ports for ROM download candidates under `CADR-0298` §3.
///
/// - When `port_override` is `None` (auto-scan): ONLY `303a:1001` ([`EspPortKind::NativeUsbSerialJtag`])
///   ports are returned. Generic bridges (`1a86:7523`, `1a86:55d4`, `10c4:ea60`), p'lisp boards
///   (`1209:0001`), and unknown serial ports are never touched.
/// - When `port_override` is `Some(port)` (`-s PORT`): ONLY the matching port is returned,
///   permitting generic bridges and explicitly named serial ports, while still excluding
///   running p'lisp boards (`1209:0001`, which require the `--rebud` flow rather than ROM SYNC).
pub fn filter_rom_candidates(
    ports: &[EspPortInfo],
    port_override: Option<&str>,
) -> Vec<EspPortInfo> {
    match port_override {
        None => ports
            .iter()
            .filter(|p| p.kind == EspPortKind::NativeUsbSerialJtag)
            .cloned()
            .collect(),
        Some(target) => ports
            .iter()
            .filter(|p| p.port_name == target && p.kind != EspPortKind::PlispBoard)
            .cloned()
            .collect(),
    }
}

/// Enumerate all serial ports on the host using `serialport` (sysfs on Linux without `libudev`,
/// IOKit on macOS, SetupAPI on Windows).
pub fn list_serial_ports() -> Result<Vec<EspPortInfo>, BudError> {
    let raw = serialport::available_ports()
        .map_err(|e| BudError::new(BudErrorCode::Serial, format!("available_ports: {e}")))?;
    let mut ports: Vec<EspPortInfo> = raw
        .into_iter()
        .map(|info| match info.port_type {
            SerialPortType::UsbPort(u) => EspPortInfo::from_usb(
                info.port_name,
                u.vid,
                u.pid,
                u.serial_number,
                u.manufacturer,
                u.product,
            ),
            _ => EspPortInfo::other(info.port_name),
        })
        .collect();
    ports = deduplicate_macos_ports(ports);
    ports.sort_by(|a, b| a.port_name.cmp(&b.port_name));
    Ok(ports)
}

/// Discover candidate ESP ROM serial ports respecting the `CADR-0298` §3 allow-list.
///
/// If `port_override` points to an existing device path (such as a `/dev/serial/by-id/...`
/// symlink) that was not returned verbatim by `serialport::available_ports()`, it is returned
/// as an [`EspPortKind::Other`] candidate so explicit `-s` overrides still work.
pub fn discover_rom_ports(port_override: Option<&str>) -> Result<Vec<EspPortInfo>, BudError> {
    let all = list_serial_ports()?;
    let filtered = filter_rom_candidates(&all, port_override);
    if !filtered.is_empty() {
        return Ok(filtered);
    }
    if let Some(target) = port_override {
        // Do not bypass the PlispBoard guard if the exact port was enumerated as 1209:0001.
        if all
            .iter()
            .any(|p| p.port_name == target && p.kind == EspPortKind::PlispBoard)
        {
            return Ok(Vec::new());
        }
        // Check if target is a symlink resolving to a known enumerated port.
        if let Ok(canon) = std::fs::canonicalize(target) {
            let canon_str = canon.to_string_lossy();
            if let Some(matched) = all.iter().find(|p| p.port_name == canon_str.as_ref()) {
                return if matched.kind == EspPortKind::PlispBoard {
                    Ok(Vec::new())
                } else {
                    Ok(vec![matched.clone()])
                };
            }
        }
        if Path::new(target).exists() {
            return Ok(vec![EspPortInfo::other(target)]);
        }
    }
    Ok(Vec::new())
}

// ---------------------------------------------------------------------------
// TB-24-F1: Blank-flash boot-loop detection
// ---------------------------------------------------------------------------

/// Classification of ESP ROM serial boot log output (`TB-24-F1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootLogStatus {
    /// ROM printed `invalid header: 0xffffffff` (blank/erased flash boot-loop).
    BlankFlashLoop,
    /// ROM printed `waiting for download` (already in serial download mode).
    WaitingForDownload,
    /// Neither marker appeared in the captured output.
    Unknown,
}

/// Inspect raw ROM boot-log bytes for the blank-flash loop (`invalid header: 0xffffffff`) or
/// download-mode (`waiting for download`) markers (`TB-24-F1`).
///
/// When both markers appear in the same capture (for example, a board transitioned from blank
/// boot-loop into download mode while capturing), the latest marker wins.
pub fn classify_boot_log(bytes: &[u8]) -> BootLogStatus {
    let last_blank = rfind_subslice(bytes, BLANK_LOOP_MARKER);
    let last_dl = rfind_subslice(bytes, DOWNLOAD_MODE_MARKER);
    match (last_blank, last_dl) {
        (Some(b), Some(d)) => {
            if d > b {
                BootLogStatus::WaitingForDownload
            } else {
                BootLogStatus::BlankFlashLoop
            }
        }
        (Some(_), None) => BootLogStatus::BlankFlashLoop,
        (None, Some(_)) => BootLogStatus::WaitingForDownload,
        (None, None) => BootLogStatus::Unknown,
    }
}

/// Read from any [`Read`] stream up to `timeout` and classify the ROM boot log (`TB-24-F1`).
///
/// Stops early as soon as [`BLANK_LOOP_MARKER`] or [`DOWNLOAD_MODE_MARKER`] is observed.
pub fn peek_blank_loop_from_reader<R: Read>(
    reader: &mut R,
    timeout: Duration,
) -> Result<BootLogStatus, BudError> {
    let deadline = Instant::now() + timeout;
    let mut captured = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                captured.extend_from_slice(&buf[..n]);
                let status = classify_boot_log(&captured);
                if status != BootLogStatus::Unknown {
                    return Ok(status);
                }
                // Keep a bounded sliding tail in case of a very chatty port.
                if captured.len() > 8192 {
                    let drain_to = captured.len() - 4096;
                    captured.drain(..drain_to);
                }
            }
            Err(e) if e.kind() == ErrorKind::TimedOut || e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => {
                return Err(BudError::new(
                    BudErrorCode::Serial,
                    format!("peek boot log: {e}"),
                ));
            }
        }
        if Instant::now() >= deadline {
            break;
        }
    }
    Ok(classify_boot_log(&captured))
}

/// Passively listen on `port` (with no reset!) for up to `timeout` and classify the ROM boot log.
pub fn peek_boot_log(port: &str, timeout: Duration) -> Result<BootLogStatus, BudError> {
    let mut serial = open_native_no_reset(port, DEFAULT_BAUD, Duration::from_millis(100))?;
    peek_blank_loop_from_reader(&mut serial, timeout)
}

/// True if `port` prints `invalid header: 0xffffffff` within `timeout` (`TB-24-F1`).
///
/// Never toggles DTR/RTS to reset the board (`CADR-0298` §3).
pub fn peek_blank_loop(port: &str, timeout: Duration) -> Result<bool, BudError> {
    Ok(peek_boot_log(port, timeout)? == BootLogStatus::BlankFlashLoop)
}

// ---------------------------------------------------------------------------
// TB-24-F2: Immediate RTC WDT + SWD disarm right after SYNC
// ---------------------------------------------------------------------------

/// Minimal register I/O abstraction so watchdog disarming is unit-testable without hardware.
pub trait RegisterIo {
    fn read_reg(&mut self, addr: u32) -> Result<u32, BudError>;
    fn write_reg(&mut self, addr: u32, value: u32) -> Result<(), BudError>;
}

impl RegisterIo for Connection {
    fn read_reg(&mut self, addr: u32) -> Result<u32, BudError> {
        Connection::read_reg(self, addr).map_err(|e| map_espflash_err("read_reg", e))
    }

    fn write_reg(&mut self, addr: u32, value: u32) -> Result<(), BudError> {
        Connection::write_reg(self, addr, value, None).map_err(|e| map_espflash_err("write_reg", e))
    }
}

/// Immediately disarm the ESP32-S3 RTC WDT (`0x6000_80B0`/`0x6000_8098`) and set the Super
/// Watchdog (`0x6000_80B4`/`0x6000_80B8`) to auto-feed (`TB-24-F2`).
///
/// Must run immediately after ROM SYNC and BEFORE stub upload: a blank ESP32-S3's RTC watchdog
/// can restart the chip in ~2.6 s, which is shorter than SYNC + stub upload.
pub fn disarm_esp32s3_watchdogs<R: RegisterIo>(io: &mut R) -> Result<(), BudError> {
    // 1. Disarm RTC WDT
    io.write_reg(ESP32S3_RTC_WDT_WPROTECT, ESP32S3_RTC_WDT_WKEY)?;
    io.write_reg(ESP32S3_RTC_WDT_CONFIG0, 0)?;
    io.write_reg(ESP32S3_RTC_WDT_WPROTECT, 0)?;

    // 2. Enable SWD auto-feed so Super Watchdog cannot reset mid-stub-upload
    let swd = io.read_reg(ESP32S3_SWD_CONF)?;
    io.write_reg(ESP32S3_SWD_WPROTECT, ESP32S3_SWD_WKEY)?;
    io.write_reg(ESP32S3_SWD_CONF, swd | ESP32S3_SWD_AUTO_FEED_BIT)?;
    io.write_reg(ESP32S3_SWD_WPROTECT, 0)?;
    Ok(())
}

/// Disarm the ESP32-C3 RTC WDT (`0x6000_80A8`/`0x6000_8090`) right after SYNC before stub upload.
pub fn disarm_esp32c3_wdt<R: RegisterIo>(io: &mut R) -> Result<(), BudError> {
    io.write_reg(ESP32C3_RTC_WDT_WPROTECT, ESP32S3_RTC_WDT_WKEY)?;
    io.write_reg(ESP32C3_RTC_WDT_CONFIG0, 0)?;
    io.write_reg(ESP32C3_RTC_WDT_WPROTECT, 0)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Chip & segment helpers (TB-24-F3)
// ---------------------------------------------------------------------------

/// Map an `espflash::target::Chip` to a supported `plisp-bud` [`Family`].
pub fn chip_to_family(chip: Chip) -> Result<Family, BudError> {
    match chip {
        Chip::Esp32 => Ok(Family::Esp32),
        Chip::Esp32s3 => Ok(Family::Esp32s3),
        Chip::Esp32c3 => Ok(Family::Esp32c3),
        other => Err(BudError::new(
            BudErrorCode::WrongChip,
            format!("unsupported ESP chip {other}"),
        )),
    }
}

/// Select the post-flash reset mode for an ESP family.
///
/// ESP32-S3 and ESP32-C3 always use [`ResetAfterOperation::WatchdogReset`] (clearing any forced
/// download boot on USB Serial/JTAG, `docs/design/budding.md` §7). Classic ESP32 has no USB
/// Serial/JTAG controller and `espflash 4.7` returns `UnsupportedFeature` for `WatchdogReset` on
/// `Chip::Esp32`, so classic ESP32 uses [`ResetAfterOperation::HardReset`].
pub const fn reset_after_for_family(family: Family) -> ResetAfterOperation {
    match family {
        Family::Esp32s3 | Family::Esp32c3 => ResetAfterOperation::WatchdogReset,
        Family::Esp32 => ResetAfterOperation::HardReset,
        Family::Rp2040 | Family::Rp2350 => ResetAfterOperation::WatchdogReset,
    }
}

/// Infer embedded PSRAM capacity from `espflash` `DeviceInfo::features` strings.
pub fn parse_psram_from_features(features: &[String]) -> Option<u64> {
    for feat in features {
        let lower = feat.to_ascii_lowercase();
        if lower.contains("no embedded psram") {
            return Some(0);
        }
        if lower.contains("psram") {
            if lower.contains("8mb") {
                return Some(8 << 20);
            }
            if lower.contains("4mb") {
                return Some(4 << 20);
            }
            if lower.contains("2mb") {
                return Some(2 << 20);
            }
            // Embedded PSRAM detected without explicit size (e.g. ESP32-S3 "Embedded PSRAM").
            return Some(2 << 20);
        }
    }
    None
}

/// Convert `espflash::flasher::DeviceInfo` into `plisp-bud`'s [`ChipInfo`].
pub fn device_info_to_chip_info(dev: &DeviceInfo) -> Result<ChipInfo, BudError> {
    let family = chip_to_family(dev.chip)?;
    let revision = dev
        .revision
        .map(|(maj, min)| format!("{maj}.{min}"))
        .unwrap_or_default();
    let mac = dev.mac_address.clone();
    let chip_id = mac
        .as_deref()
        .map(normalize_serial)
        .filter(|s| !s.is_empty());
    let flash_bytes = Some(u64::from(dev.flash_size.size()));
    let psram_bytes = parse_psram_from_features(&dev.features);
    Ok(ChipInfo {
        family,
        revision,
        chip_id,
        mac,
        flash_bytes,
        psram_bytes,
    })
}

/// One validated, offset-ordered flash segment ready for a single `write_bins_to_flash` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSegment<'a> {
    pub offset: u32,
    pub data: Cow<'a, [u8]>,
    pub label: String,
}

/// Validate and order all flash segments of `img` for a single `write_bins_to_flash` call (`TB-24-F3`).
///
/// - Rejects non-ESP images with [`BudErrorCode::WrongChip`].
/// - Enforces 4 KiB alignment, non-overlap, `flash_bytes` ceiling, and `nvs` (`0x9000..0xD000`)
///   preservation when `mode == WriteMode::PartsOnly` (`--rebud`).
/// - Sorts segments in ascending flash offset order for deterministic flashing.
/// - Pads any segment whose length is not a multiple of 4 with `0xFF` bytes (zero-copy
///   [`Cow::Borrowed`] when already 4-byte aligned).
pub fn prepare_write_segments<'a>(
    img: &'a VerifiedImage,
    mode: WriteMode,
    flash_bytes: u64,
) -> Result<Vec<PreparedSegment<'a>>, BudError> {
    if !img.chip.is_esp() {
        return Err(BudError::new(
            BudErrorCode::WrongChip,
            format!("{} is not an ESP family", img.chip),
        ));
    }

    let raw: Vec<(u32, &'a [u8], String)> = match &img.payload {
        VerifiedPayload::EspParts(parts) => parts
            .iter()
            .map(|p| (p.offset, p.data.as_slice(), p.file.clone()))
            .collect(),
        VerifiedPayload::EspMerged {
            file, offset, data, ..
        } => vec![(*offset, data.as_slice(), file.clone())],
        VerifiedPayload::Uf2 { .. } => {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                "UF2 image cannot be flashed by EspRomFlasher",
            ));
        }
    };

    let layout: Vec<(u32, usize)> = raw
        .iter()
        .map(|&(off, data, _)| (off, data.len()))
        .collect();
    let preserve_nvs = mode == WriteMode::PartsOnly;
    check_esp_segments_layout(&layout, flash_bytes, preserve_nvs)?;

    let mut prepared: Vec<PreparedSegment<'a>> = raw
        .into_iter()
        .map(|(offset, bytes, label)| {
            let data = if bytes.len().is_multiple_of(4) {
                Cow::Borrowed(bytes)
            } else {
                let pad = 4 - (bytes.len() % 4);
                let mut owned = Vec::with_capacity(bytes.len() + pad);
                owned.extend_from_slice(bytes);
                owned.extend(std::iter::repeat_n(0xFF, pad));
                Cow::Owned(owned)
            };
            PreparedSegment {
                offset,
                data,
                label,
            }
        })
        .collect();
    prepared.sort_by_key(|s| s.offset);
    Ok(prepared)
}

// ---------------------------------------------------------------------------
// Core Flasher state machine (testable via EspRomDriver without hardware)
// ---------------------------------------------------------------------------

/// Low-level hardware driver abstraction behind [`EspRomFlasher`].
///
/// Production code uses `EspflashDriver` (wrapping `espflash::flasher::Flasher`). Host unit
/// tests plug in a recording mock to verify single-call `write_bins_to_flash`, `EraseAll` vs
/// `PartsOnly`, and idempotent `verify()`/`restart()` behavior with no board connected.
pub trait EspRomDriver {
    fn chip_info(&mut self) -> Result<ChipInfo, BudError>;
    fn erase_flash(&mut self) -> Result<(), BudError>;
    fn write_bins_to_flash(
        &mut self,
        segments: &[PreparedSegment<'_>],
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError>;
    fn checksum_md5(&mut self, offset: u32, len: u32) -> Result<[u8; 16], BudError>;
    fn reset_after(&mut self) -> Result<(), BudError>;
}

/// Hardware-independent state machine implementing [`Flasher`] over any [`EspRomDriver`].
///
/// Encapsulates the `TB-24-F3` invariant: `espflash 4.7`'s `write_bins_to_flash` writes all
/// segments in one call, verifies MD5 per region, and resets the chip on return. `EspRomCore`
/// tracks `verified_and_restarted` and the image fingerprint so subsequent `verify()` and
/// `restart()` calls succeed idempotently without talking to a board that has left the loader.
pub struct EspRomCore<D> {
    family: Family,
    driver: D,
    cached_info: Option<ChipInfo>,
    verified_and_restarted: bool,
    last_written_fingerprint: Option<[u8; 32]>,
}

impl<D> EspRomCore<D> {
    pub fn new(family: Family, driver: D) -> Self {
        Self {
            family,
            driver,
            cached_info: None,
            verified_and_restarted: false,
            last_written_fingerprint: None,
        }
    }

    /// True once `write()` (or `restart()`) has restarted the chip out of ROM download mode.
    pub fn is_verified_and_restarted(&self) -> bool {
        self.verified_and_restarted
    }

    /// Access the underlying driver (primarily for unit tests).
    pub fn driver(&self) -> &D {
        &self.driver
    }
}

impl<D: EspRomDriver> Flasher for EspRomCore<D> {
    fn family(&self) -> Family {
        self.family
    }

    fn identify(&mut self) -> Result<ChipInfo, BudError> {
        if let Some(ref info) = self.cached_info {
            return Ok(info.clone());
        }
        if self.verified_and_restarted {
            return Err(BudError::new(
                BudErrorCode::Gone,
                "board has already left ROM download mode",
            ));
        }
        let info = self.driver.chip_info()?;
        if info.family != self.family {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "ROM reported {} after connecting as {}",
                    info.family, self.family
                ),
            ));
        }
        self.cached_info = Some(info.clone());
        Ok(info)
    }

    fn write(
        &mut self,
        img: &VerifiedImage,
        mode: WriteMode,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        if self.verified_and_restarted {
            return Err(BudError::new(
                BudErrorCode::Gone,
                "board already restarted out of ROM loader after previous write (TB-24-F3)",
            ));
        }
        let info = self.identify()?;
        img.check_chip(&info)?;
        let flash_bytes = info.flash_bytes.ok_or_else(|| {
            BudError::new(
                BudErrorCode::TooLittleFlash,
                "ESP ROM did not report flash capacity",
            )
        })?;
        let segments = prepare_write_segments(img, mode, flash_bytes)?;

        if mode == WriteMode::EraseAll {
            progress(Progress::new(ProgressStage::Erasing, 0, flash_bytes));
            self.driver.erase_flash()?;
            progress(Progress::new(
                ProgressStage::Erasing,
                flash_bytes,
                flash_bytes,
            ));
        }

        // TB-24-F3: ALL segments in ONE write_bins_to_flash call (verifies MD5 per segment
        // and resets the chip on return).
        self.driver.write_bins_to_flash(&segments, progress)?;

        self.verified_and_restarted = true;
        self.last_written_fingerprint = Some(image_fingerprint(img));
        progress(Progress::new(ProgressStage::Restarting, 1, 1));
        Ok(())
    }

    /// Not an independent read-back. The real check is espflash's per-segment MD5 compare inside
    /// `write_bins_to_flash`: `EspFlasher::connect(.., verify = true, ..)` enables it, and a
    /// mismatch fails `write`. This method only confirms the image is the one that was written.
    fn verify(&mut self, img: &VerifiedImage) -> Result<(), BudError> {
        if self.verified_and_restarted {
            return match self.last_written_fingerprint {
                Some(fp) if fp == image_fingerprint(img) => Ok(()),
                Some(_) => Err(BudError::new(
                    BudErrorCode::Verify,
                    "board already restarted after flashing a different image",
                )),
                None => Err(BudError::new(
                    BudErrorCode::Gone,
                    "board has already left ROM download mode",
                )),
            };
        }

        let info = self.identify()?;
        img.check_chip(&info)?;
        let flash_bytes = info.flash_bytes.ok_or_else(|| {
            BudError::new(
                BudErrorCode::TooLittleFlash,
                "ESP ROM did not report flash capacity",
            )
        })?;
        let segments = prepare_write_segments(img, WriteMode::EraseAll, flash_bytes)?;
        for seg in &segments {
            let len = u32::try_from(seg.data.len()).map_err(|_| {
                BudError::new(
                    BudErrorCode::BadSize,
                    format!("{}: length overflow", seg.label),
                )
            })?;
            let expected = md5_digest(&seg.data);
            let actual = self.driver.checksum_md5(seg.offset, len)?;
            if actual != expected {
                return Err(BudError::new(
                    BudErrorCode::Verify,
                    format!("MD5 mismatch for {} at 0x{:08x}", seg.label, seg.offset),
                ));
            }
        }
        Ok(())
    }

    fn restart(&mut self) -> Result<(), BudError> {
        if self.verified_and_restarted {
            return Ok(());
        }
        self.driver.reset_after()?;
        self.verified_and_restarted = true;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Production EspRomFlasher over espflash + serialport
// ---------------------------------------------------------------------------

struct EspflashDriver {
    flasher: EspFlasher,
}

impl EspRomDriver for EspflashDriver {
    fn chip_info(&mut self) -> Result<ChipInfo, BudError> {
        let dev = self
            .flasher
            .device_info()
            .map_err(|e| map_espflash_err("device_info", e))?;
        device_info_to_chip_info(&dev)
    }

    fn erase_flash(&mut self) -> Result<(), BudError> {
        self.flasher
            .erase_flash()
            .map_err(|e| map_espflash_err("erase_flash", e))
    }

    fn write_bins_to_flash(
        &mut self,
        segments: &[PreparedSegment<'_>],
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        let esp_segments: Vec<Segment<'_>> = segments
            .iter()
            .map(|s| Segment {
                addr: s.offset,
                data: Cow::Borrowed(s.data.as_ref()),
            })
            .collect();
        let mut bridge = ProgressBridge::new(segments, progress);
        self.flasher
            .write_bins_to_flash(&esp_segments, &mut bridge)
            .map_err(|e| map_espflash_err("write_bins_to_flash", e))
    }

    fn checksum_md5(&mut self, offset: u32, len: u32) -> Result<[u8; 16], BudError> {
        let digest = self
            .flasher
            .checksum_md5(offset, len)
            .map_err(|e| map_espflash_err("checksum_md5", e))?;
        Ok(digest.to_be_bytes())
    }

    fn reset_after(&mut self) -> Result<(), BudError> {
        let chip = self.flasher.chip();
        self.flasher
            .connection()
            .reset_after(true, chip)
            .map_err(|e| map_espflash_err("reset_after", e))
    }
}

/// Production Espressif ROM download flasher (`espflash` + `serialport`, no `libudev`).
pub struct EspRomFlasher {
    port: EspPortInfo,
    core: EspRomCore<EspflashDriver>,
}

impl EspRomFlasher {
    /// Connect to a board already in ROM download mode on `port`.
    ///
    /// Always opens the port without toggling reset lines (`WS-FW-16` §4) and connects with
    /// [`ResetBeforeOperation::NoReset`] (`CADR-0298` §3). Immediately after SYNC and before
    /// stub upload, disarms the ESP32-S3 RTC WDT & SWD (`TB-24-F2`) or ESP32-C3 RTC WDT.
    pub fn connect_port(port: &EspPortInfo) -> Result<Self, BudError> {
        let serial =
            open_native_no_reset(&port.port_name, DEFAULT_BAUD, Duration::from_millis(100))?;
        let usb_info = port.to_usb_port_info();

        // Phase 1: SYNC with NoReset, detect chip, and disarm watchdogs BEFORE stub upload (TB-24-F2).
        let mut conn = Connection::new(
            serial,
            usb_info.clone(),
            ResetAfterOperation::WatchdogReset,
            ResetBeforeOperation::NoReset,
            DEFAULT_BAUD,
        );
        conn.begin().map_err(|e| {
            BudError::new(
                BudErrorCode::NotRom,
                format!("{}: not in ROM download mode ({e})", port.port_name),
            )
        })?;
        let detected_chip = conn
            .detect_chip(false)
            .map_err(|e| map_espflash_err("detect_chip", e))?;
        let family = chip_to_family(detected_chip)?;

        match family {
            Family::Esp32s3 => disarm_esp32s3_watchdogs(&mut conn)?,
            Family::Esp32c3 => disarm_esp32c3_wdt(&mut conn)?,
            _ => {}
        }

        // Phase 2: Hand the already-synced serial port to espflash with stub + verify enabled.
        let conn = Connection::new(
            conn.into_serial(),
            usb_info,
            reset_after_for_family(family),
            ResetBeforeOperation::NoReset,
            DEFAULT_BAUD,
        );
        let flasher = EspFlasher::connect(conn, true, true, false, Some(detected_chip), None)
            .map_err(|e| map_espflash_err(&port.port_name, e))?;

        Ok(Self {
            port: port.clone(),
            core: EspRomCore::new(family, EspflashDriver { flasher }),
        })
    }

    /// Connect to a board already in ROM download mode at device path `path`.
    ///
    /// Looks up USB metadata via [`list_serial_ports`] so `espflash` knows when the port is
    /// native USB Serial/JTAG (`303a:1001`).
    pub fn connect_path(path: &str) -> Result<Self, BudError> {
        let port = list_serial_ports()
            .ok()
            .and_then(|ports| ports.into_iter().find(|p| p.port_name == path))
            .unwrap_or_else(|| EspPortInfo::other(path));
        Self::connect_port(&port)
    }

    /// The host serial port this flasher is connected to.
    pub fn port(&self) -> &EspPortInfo {
        &self.port
    }

    /// True once `write()` or `restart()` has already restarted the board out of ROM mode.
    pub fn is_verified_and_restarted(&self) -> bool {
        self.core.is_verified_and_restarted()
    }
}

impl Flasher for EspRomFlasher {
    fn family(&self) -> Family {
        self.core.family()
    }

    fn identify(&mut self) -> Result<ChipInfo, BudError> {
        self.core.identify()
    }

    fn write(
        &mut self,
        img: &VerifiedImage,
        mode: WriteMode,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        self.core.write(img, mode, progress)
    }

    fn verify(&mut self, img: &VerifiedImage) -> Result<(), BudError> {
        self.core.verify(img)
    }

    fn restart(&mut self) -> Result<(), BudError> {
        self.core.restart()
    }
}

// ---------------------------------------------------------------------------
// TB-24-F2: Watch-mode polling
// ---------------------------------------------------------------------------

/// Configuration for [`watch_for_rom`] (`TB-24-F2`).
#[derive(Debug, Clone)]
pub struct WatchOptions {
    /// Explicit `-s PORT` override. When `None`, auto-scans `303a:1001` only (`CADR-0298` §3).
    pub port_override: Option<String>,
    /// Optional USB serial / MAC filter (matched after [`normalize_serial`], `TB-24-F4`).
    pub serial_filter: Option<String>,
    /// Maximum time to wait for a board to answer ROM SYNC.
    pub timeout: Duration,
    /// Interval between polls (defaults to [`WATCH_POLL_INTERVAL`] = 250 ms).
    pub poll_interval: Duration,
    /// When `true`, passively peek unseen `303a:1001` ports that miss SYNC to detect a blank
    /// ESP32-S3 boot-loop (`TB-24-F1`) once per port.
    pub peek_blank_on_miss: bool,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            port_override: None,
            serial_filter: None,
            timeout: Duration::from_secs(60),
            poll_interval: WATCH_POLL_INTERVAL,
            peek_blank_on_miss: true,
        }
    }
}

/// Status events emitted while [`watch_for_rom`] polls for a board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// No board answered ROM SYNC on the first poll; now watching.
    Waiting,
    /// Passive boot-log peek detected `invalid header: 0xffffffff` (`TB-24-F1`): the board is
    /// blank and needs BOOT+RESET (it is never reset automatically).
    BlankFlashLoop {
        port: String,
        serial: Option<String>,
    },
    /// A candidate port was present but did not answer ROM SYNC.
    PortNotInRom { port: String },
}

/// Poll candidate ROM ports every 250 ms (`TB-24-F2`) with `NoReset` SYNC until a board enters
/// ROM download mode or `options.timeout` expires.
pub fn watch_for_rom(
    options: &WatchOptions,
    on_event: &mut dyn FnMut(WatchEvent),
) -> Result<EspRomFlasher, BudError> {
    let cancel = AtomicBool::new(false);
    watch_for_rom_cancellable(options, &cancel, on_event)
}

/// Cancellable variant of [`watch_for_rom`].
pub fn watch_for_rom_cancellable(
    options: &WatchOptions,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(WatchEvent),
) -> Result<EspRomFlasher, BudError> {
    let deadline = Instant::now() + options.timeout;
    let poll_interval = if options.poll_interval.is_zero() {
        WATCH_POLL_INTERVAL
    } else {
        options.poll_interval
    };
    let mut told_waiting = false;
    let mut peeked_keys: BTreeSet<String> = BTreeSet::new();

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(BudError::new(
                BudErrorCode::Cancelled,
                "watch_for_rom cancelled",
            ));
        }

        let mut candidates = discover_rom_ports(options.port_override.as_deref())?;
        if let Some(ref want_serial) = options.serial_filter {
            candidates.retain(|p| {
                p.normalized_serial
                    .as_deref()
                    .is_some_and(|s| serials_match(s, want_serial))
            });
        }

        for cand in candidates {
            if cancel.load(Ordering::Relaxed) {
                return Err(BudError::new(
                    BudErrorCode::Cancelled,
                    "watch_for_rom cancelled",
                ));
            }
            if let Ok(flasher) = EspRomFlasher::connect_port(&cand) {
                return Ok(flasher);
            }

            let key = cand
                .normalized_serial
                .clone()
                .unwrap_or_else(|| cand.port_name.clone());
            if options.peek_blank_on_miss
                && cand.kind == EspPortKind::NativeUsbSerialJtag
                && peeked_keys.insert(key)
            {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let peek_win = remaining.min(DEFAULT_BLANK_PEEK_TIMEOUT);
                if !peek_win.is_zero() {
                    match peek_boot_log(&cand.port_name, peek_win) {
                        Ok(BootLogStatus::BlankFlashLoop) => {
                            on_event(WatchEvent::BlankFlashLoop {
                                port: cand.port_name.clone(),
                                serial: cand.normalized_serial.clone(),
                            });
                            continue;
                        }
                        Ok(BootLogStatus::WaitingForDownload) => {
                            if let Ok(flasher) = EspRomFlasher::connect_port(&cand) {
                                return Ok(flasher);
                            }
                        }
                        Ok(BootLogStatus::Unknown) | Err(_) => {}
                    }
                }
            }
            on_event(WatchEvent::PortNotInRom {
                port: cand.port_name.clone(),
            });
        }

        let now = Instant::now();
        if now >= deadline {
            return Err(BudError::new(
                BudErrorCode::NotRom,
                format!(
                    "no ESP board answered ROM SYNC within {} s",
                    options.timeout.as_secs()
                ),
            ));
        }

        if !told_waiting {
            on_event(WatchEvent::Waiting);
            told_waiting = true;
        }

        let sleep_for = poll_interval.min(deadline.saturating_duration_since(now));
        thread::sleep(sleep_for);
    }
}

// ---------------------------------------------------------------------------
// TB-24-F4: Gated USB-Serial/JTAG safe-mode reset (--rebud only)
// ---------------------------------------------------------------------------

/// Explicit consent proof that a `303a:1001` port is a confirmed `--rebud` p'lisp board
/// currently sitting in safe mode (`CADR-0298` §3, `TB-24-F4`).
///
/// Only constructible via [`RebudSafeModeConsent::new`], which enforces all three gates:
/// 1. The user explicitly requested `--rebud`.
/// 2. The board's p'lisp safe-mode identity was confirmed (e.g., via `describe`).
/// 3. The port is an Espressif USB Serial/JTAG port (`303a:1001`), never a generic bridge
///    or unknown device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebudSafeModeConsent {
    port: EspPortInfo,
}

impl RebudSafeModeConsent {
    /// Validate consent preconditions before allowing [`usb_jtag_reset_into_rom`].
    pub fn new(
        port: EspPortInfo,
        rebud_enabled: bool,
        safe_mode_confirmed: bool,
    ) -> Result<Self, BudError> {
        if !rebud_enabled {
            return Err(BudError::new(
                BudErrorCode::NotRom,
                "USB-JTAG reset into ROM is only permitted with explicit --rebud (CADR-0298 §3)",
            ));
        }
        if !safe_mode_confirmed {
            return Err(BudError::new(
                BudErrorCode::NotRom,
                "USB-JTAG reset into ROM requires confirmed p'lisp safe-mode identity (TB-24-F4)",
            ));
        }
        if port.kind != EspPortKind::NativeUsbSerialJtag {
            return Err(BudError::new(
                BudErrorCode::NotRom,
                format!(
                    "{}: USB-JTAG reset is only supported on Espressif USB Serial/JTAG (303a:1001)",
                    port.port_name
                ),
            ));
        }
        Ok(Self { port })
    }

    /// The validated `303a:1001` port.
    pub fn port(&self) -> &EspPortInfo {
        &self.port
    }
}

/// Reset a confirmed `--rebud` p'lisp board out of safe mode into the ESP32-S3 ROM download
/// loader over USB Serial/JTAG RTS/DTR (`TB-24-F4`), then connect with `NoReset` + WDT disarm.
///
/// Never callable without a validated [`RebudSafeModeConsent`].
pub fn usb_jtag_reset_into_rom(
    consent: &RebudSafeModeConsent,
    wait_timeout: Duration,
) -> Result<EspRomFlasher, BudError> {
    let target = consent.port();
    let per_attempt_wait = wait_timeout.max(Duration::from_secs(3));

    for _attempt in 0..2 {
        // Toggle RTS/DTR using esptool's USB-Serial-JTAG download-mode sequence.
        if let Ok(mut port) =
            open_native_no_reset(&target.port_name, DEFAULT_BAUD, Duration::from_millis(100))
        {
            for &(rts, dtr, delay_ms) in USB_JTAG_RESET_SEQUENCE {
                let _ = port.write_request_to_send(rts);
                let _ = port.write_data_terminal_ready(dtr);
                if rts && !dtr {
                    // Windows only propagates DTR updates on RTS writes (esptool workaround).
                    let _ = port.write_request_to_send(true);
                }
                if delay_ms > 0 {
                    thread::sleep(Duration::from_millis(delay_ms));
                }
            }
        }

        // Wait up to 1.5 s for the old USB node to disconnect on re-enumeration.
        let gone_deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < gone_deadline {
            let still_present = list_serial_ports()
                .map(|ps| ps.iter().any(|p| p.port_name == target.port_name))
                .unwrap_or(false);
            if !still_present {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }

        // Wait for the same board (by normalized serial, TB-24-F4) to reappear as 303a:1001.
        let back_deadline = Instant::now() + per_attempt_wait;
        while Instant::now() < back_deadline {
            if let Ok(ports) = discover_rom_ports(None) {
                let matched = ports.into_iter().find(|p| match &target.normalized_serial {
                    Some(ser) => p.matches_serial(ser),
                    None => p.port_name == target.port_name,
                });
                if let Some(reappeared) = matched {
                    // Let udev/OS finish applying permissions to the newly created node.
                    thread::sleep(Duration::from_millis(100));
                    if let Ok(flasher) = EspRomFlasher::connect_port(&reappeared) {
                        return Ok(flasher);
                    }
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    Err(BudError::new(
        BudErrorCode::NotRom,
        format!(
            "{}: USB-JTAG reset did not enter ROM download mode",
            target.port_name
        ),
    ))
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Open a native serial port following `WS-FW-16` §4: preserve DTR on open and drop RTS before
/// DTR so ESP32 auto-reset circuits never pull EN low.
fn open_native_no_reset(path: &str, baud: u32, timeout: Duration) -> Result<Port, BudError> {
    let mut port = serialport::new(path, baud)
        .flow_control(FlowControl::None)
        .timeout(timeout)
        .preserve_dtr_on_open()
        .open_native()
        .map_err(|e| BudError::new(BudErrorCode::Serial, format!("{path}: {e}")))?;
    let _ = port.write_request_to_send(false);
    let _ = port.write_data_terminal_ready(false);
    Ok(port)
}

fn map_espflash_err(context: &str, err: espflash::Error) -> BudError {
    let code = match &err {
        espflash::Error::VerifyFailed | espflash::Error::DigestMismatch(_, _) => {
            BudErrorCode::Verify
        }
        espflash::Error::Cancelled => BudErrorCode::Cancelled,
        espflash::Error::ChipMismatch(_, _)
        | espflash::Error::FirmwareChipMismatch { .. }
        | espflash::Error::ChipDetectError(_) => BudErrorCode::WrongChip,
        espflash::Error::SerialNotFound(_) | espflash::Error::NoSerial => BudErrorCode::Gone,
        _ => BudErrorCode::Serial,
    };
    BudError::new(code, format!("{context}: {err}"))
}

fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

/// Deterministic SHA-256 fingerprint of a [`VerifiedImage`]'s chip and payload bytes, used to
/// check idempotent post-write `verify(img)` calls (`TB-24-F3`).
fn image_fingerprint(img: &VerifiedImage) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(img.chip.as_str().as_bytes());
    h.update([img.kind() as u8]);
    match &img.payload {
        VerifiedPayload::EspParts(parts) => {
            for p in parts {
                h.update(p.offset.to_le_bytes());
                h.update((p.data.len() as u64).to_le_bytes());
                h.update(&p.data);
            }
        }
        VerifiedPayload::EspMerged { offset, data, .. } => {
            h.update(offset.to_le_bytes());
            h.update((data.len() as u64).to_le_bytes());
            h.update(data);
        }
        VerifiedPayload::Uf2 {
            family_id, data, ..
        } => {
            h.update(family_id.to_le_bytes());
            h.update((data.len() as u64).to_le_bytes());
            h.update(data);
        }
    }
    h.finalize().into()
}

struct ProgressBridge<'a, 'b> {
    segments: &'a [PreparedSegment<'a>],
    seg_idx: usize,
    total_bytes: u64,
    completed_bytes: u64,
    cur_seg_bytes: u64,
    cur_chunks: usize,
    cur_label: String,
    cb: &'b mut dyn FnMut(Progress),
}

impl<'a, 'b> ProgressBridge<'a, 'b> {
    fn new(segments: &'a [PreparedSegment<'a>], cb: &'b mut dyn FnMut(Progress)) -> Self {
        let total_bytes = segments.iter().map(|s| s.data.len() as u64).sum();
        Self {
            segments,
            seg_idx: 0,
            total_bytes,
            completed_bytes: 0,
            cur_seg_bytes: 0,
            cur_chunks: 0,
            cur_label: String::new(),
            cb,
        }
    }
}

impl ProgressCallbacks for ProgressBridge<'_, '_> {
    fn init(&mut self, addr: u32, total: usize) {
        let matched = self
            .segments
            .get(self.seg_idx)
            .filter(|s| s.offset == addr)
            .or_else(|| self.segments.iter().find(|s| s.offset == addr));
        if let Some(seg) = matched {
            self.cur_seg_bytes = seg.data.len() as u64;
            self.cur_label = seg.label.clone();
        } else {
            self.cur_seg_bytes = 0;
            self.cur_label = format!("0x{addr:08x}");
        }
        self.cur_chunks = total;
        (self.cb)(
            Progress::new(
                ProgressStage::Writing,
                self.completed_bytes,
                self.total_bytes,
            )
            .with_label(self.cur_label.clone()),
        );
    }

    fn update(&mut self, current: usize) {
        let seg_done = if self.cur_chunks == 0 {
            self.cur_seg_bytes
        } else {
            let clamped = current.min(self.cur_chunks) as u64;
            (self.cur_seg_bytes.saturating_mul(clamped)) / (self.cur_chunks as u64)
        };
        let done = self
            .completed_bytes
            .saturating_add(seg_done)
            .min(self.total_bytes);
        (self.cb)(
            Progress::new(ProgressStage::Writing, done, self.total_bytes)
                .with_label(self.cur_label.clone()),
        );
    }

    fn verifying(&mut self) {
        let done = self
            .completed_bytes
            .saturating_add(self.cur_seg_bytes)
            .min(self.total_bytes);
        (self.cb)(
            Progress::new(ProgressStage::Verifying, done, self.total_bytes)
                .with_label(self.cur_label.clone()),
        );
    }

    fn finish(&mut self, _skipped: bool) {
        self.completed_bytes = self
            .completed_bytes
            .saturating_add(self.cur_seg_bytes)
            .min(self.total_bytes);
        self.seg_idx += 1;
        (self.cb)(
            Progress::new(
                ProgressStage::Writing,
                self.completed_bytes,
                self.total_bytes,
            )
            .with_label(self.cur_label.clone()),
        );
    }
}

/// Pure-Rust RFC 1321 MD5 for pre-write `Flasher::verify` against ESP ROM `FLASH_MD5`.
pub fn md5_digest(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(input.len() + 72);
    msg.extend_from_slice(input);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            let off = i * 4;
            *word =
                u32::from_le_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}
