//! `plisp device bud`: put p'lisp on a board over a USB cable with consent
//! (`docs/design/budding.md`, CADR-0298, CADR-0308, TB-24 F1–F6).
//!
//! Enforces every CADR-0298 §3 consent invariant:
//! 1. Cable only — never buds `sim`, IP addresses, `.local` hosts, or mDNS boards (exit 2).
//! 2. Generic USB-UART bridges (`CH340`, `CH9102`, `CP2102`) are never opened automatically
//!    and are refused unless explicitly named with `-s PORT` (exit 2).
//! 3. Running p'lisp boards require `--rebud` and explicit user confirmation BEFORE sending
//!    `(board/bootloader!)` (or `(board/boot-mode!)`).
//! 4. Non-terminal without `--yes` exits 2 (via `crate::device::ask`).
//! 5. Multiple candidates are all listed and exit 2 asking for `-s`.
//! 6. The plan prints port/address, chip/rev/id/flash, image/version (or `UNSIGNED IMAGE`),
//!    and the erase/rebud warning; `--dry-run` stops after the plan with exit 0.

use crate::boards::{self, Board, Client};
use crate::device::{BudArgs, SIM};
use plisp_bud::error::{BudError, BudErrorCode};
use plisp_bud::esp_image::{
    PartsFile, overlaps_nvs, parse_esp_image_header, verify_unsigned_esp_merged,
};
use plisp_bud::esp_rom::{
    self, BootLogStatus, DEFAULT_BLANK_PEEK_TIMEOUT, EspPortInfo, EspPortKind, EspRomFlasher,
    RebudSafeModeConsent, WATCH_POLL_INTERVAL, serials_match,
};
use plisp_bud::flasher::Flasher;
use plisp_bud::manifest::{
    Manifest, PickQuery, ReleaseIndex, is_valid_name, pick_image, read_highest_serial, read_index,
    read_manifest, remember_highest_serial, verify_manifest_image,
};
use plisp_bud::minisign::{PublicKey, release_keys};
use plisp_bud::rp_drive::{self, BootselDrive, RpDriveFlasher};
use plisp_bud::rp_picoboot::{self, PicobootDeviceInfo, RpPicobootFlasher};
use plisp_bud::types::{
    ChipInfo, DEFAULT_KIND_ORDER, Family, ImageKind, Progress, ProgressStage, PsramRequirement,
    VerifiedImage, VerifiedPayload, WriteMode, normalize_serial,
};
use plisp_bud::uf2::{
    UF2_MAGIC_START0, UF2_MAGIC_START1, detect_and_check_uf2, uf2_required_flash_bytes,
    verify_unsigned_uf2,
};
use plisp_nrepl::bencode::{Dict, Value};
use std::collections::BTreeSet;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Default watch-mode timeout in seconds (`TB-24-F2`).
pub const DEFAULT_WAIT_SECS: u64 = 60;
const SHORT: Duration = Duration::from_secs(3);
const HANDOVER_TIMEOUT: Duration = Duration::from_secs(15);
const REBUD_BOOT_TIMEOUT: Duration = Duration::from_secs(15);
const HANDOVER_POLL: Duration = Duration::from_millis(200);
const HANDOVER_DESCRIBE_ATTEMPT: Duration = Duration::from_millis(600);
const HIGHEST_SERIAL_FILE: &str = "highest-serial";

/// Entry point for `plisp device bud`.
pub fn bud(serial: Option<&str>, yes: bool, args: &BudArgs) -> i32 {
    let mut host = RealHost;
    bud_with_host(&mut host, serial, yes, args)
}

// ---------------------------------------------------------------------------
// Host abstraction (production RealHost + deterministic MockHost in tests)
// ---------------------------------------------------------------------------

trait BudHost {
    fn home_dir(&self) -> Option<PathBuf>;
    fn release_keys(&self) -> Vec<PublicKey>;
    fn list_serial_ports(&self) -> Result<Vec<EspPortInfo>, BudError>;
    fn discover_picoboot(&self) -> Result<Vec<PicobootDeviceInfo>, BudError>;
    fn discover_drives(&self) -> Vec<BootselDrive>;
    fn inspect_drive(&self, path: &Path) -> Result<BootselDrive, BudError>;
    fn probe_usb_board(&self, port: &str, maker: &'static str) -> Board;
    fn net_boards(&self) -> Vec<Board>;
    fn try_connect_esp_rom(&mut self, port: &EspPortInfo) -> Result<Box<dyn Flasher>, BudError>;
    fn peek_esp_boot_log(
        &mut self,
        port: &str,
        timeout: Duration,
    ) -> Result<BootLogStatus, BudError>;
    fn open_picoboot(&mut self, selector: &str) -> Result<Box<dyn Flasher>, BudError>;
    fn open_drive(&mut self, drive: BootselDrive) -> Result<Box<dyn Flasher>, BudError>;
    fn usb_jtag_reset_into_rom(
        &mut self,
        consent: &RebudSafeModeConsent,
        timeout: Duration,
    ) -> Result<Box<dyn Flasher>, BudError>;
    fn connect_nrepl_serial(&mut self, port: &str) -> Result<Client, String>;
    fn ask(&mut self, question: &str, yes: bool) -> Result<bool, i32>;
    fn out(&mut self, s: &str);
    fn err(&mut self, s: &str);
    fn sleep(&mut self, d: Duration);
    fn now(&self) -> Instant;
    fn interrupted(&self) -> bool;
}

struct RealHost;

impl BudHost for RealHost {
    fn home_dir(&self) -> Option<PathBuf> {
        crate::device::home()
    }

    fn release_keys(&self) -> Vec<PublicKey> {
        release_keys()
    }

    fn list_serial_ports(&self) -> Result<Vec<EspPortInfo>, BudError> {
        esp_rom::list_serial_ports()
    }

    fn discover_picoboot(&self) -> Result<Vec<PicobootDeviceInfo>, BudError> {
        rp_picoboot::discover_devices()
    }

    fn discover_drives(&self) -> Vec<BootselDrive> {
        rp_drive::discover_drives()
    }

    fn inspect_drive(&self, path: &Path) -> Result<BootselDrive, BudError> {
        rp_drive::inspect_drive(path)
    }

    fn probe_usb_board(&self, port: &str, maker: &'static str) -> Board {
        boards::probe_usb(port, maker)
    }

    fn net_boards(&self) -> Vec<Board> {
        boards::net_boards(Duration::from_millis(1200))
    }

    fn try_connect_esp_rom(&mut self, port: &EspPortInfo) -> Result<Box<dyn Flasher>, BudError> {
        EspRomFlasher::connect_port(port).map(|f| Box::new(f) as Box<dyn Flasher>)
    }

    fn peek_esp_boot_log(
        &mut self,
        port: &str,
        timeout: Duration,
    ) -> Result<BootLogStatus, BudError> {
        esp_rom::peek_boot_log(port, timeout)
    }

    fn open_picoboot(&mut self, selector: &str) -> Result<Box<dyn Flasher>, BudError> {
        RpPicobootFlasher::open(Some(selector)).map(|f| Box::new(f) as Box<dyn Flasher>)
    }

    fn open_drive(&mut self, drive: BootselDrive) -> Result<Box<dyn Flasher>, BudError> {
        Ok(Box::new(RpDriveFlasher::from_drive(drive)))
    }

    fn usb_jtag_reset_into_rom(
        &mut self,
        consent: &RebudSafeModeConsent,
        timeout: Duration,
    ) -> Result<Box<dyn Flasher>, BudError> {
        esp_rom::usb_jtag_reset_into_rom(consent, timeout).map(|f| Box::new(f) as Box<dyn Flasher>)
    }

    fn connect_nrepl_serial(&mut self, port: &str) -> Result<Client, String> {
        boards::open_serial(port)
            .map(|io| Client::new(io, None))
            .map_err(|e| format!("can't open {port}: {e}"))
    }

    fn ask(&mut self, question: &str, yes: bool) -> Result<bool, i32> {
        crate::device::ask(question, yes)
    }

    fn out(&mut self, s: &str) {
        crate::out(s);
    }

    fn err(&mut self, s: &str) {
        crate::errln!("{s}");
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn interrupted(&self) -> bool {
        crate::run::INTERRUPT.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// CADR-0298 §3 target classification & port helpers
// ---------------------------------------------------------------------------

/// True if `-s TARGET` explicitly names a network / Wi-Fi / mDNS destination (CADR-0298 §3 item 1).
pub fn is_network_target(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return false;
    }
    // PICOBOOT USB selectors (`usb:1-4.2`, `usb:1:5`) and Windows drive roots (`E:`, `E:\`) are cable targets.
    if rp_picoboot::parse_usb_selector(trimmed).is_some() {
        return false;
    }
    if trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
        && (trimmed.len() == 2 || matches!(trimmed.as_bytes()[2], b'\\' | b'/'))
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("wifi:")
        || lower.starts_with("tcp:")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mdns:")
    {
        return true;
    }
    if trimmed.parse::<IpAddr>().is_ok() || trimmed.parse::<SocketAddr>().is_ok() {
        return true;
    }
    if lower.ends_with(".local") {
        return true;
    }
    if let Some((host, port)) = lower.rsplit_once(':')
        && !host.is_empty()
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && (host.ends_with(".local") || host.parse::<IpAddr>().is_ok())
    {
        return true;
    }
    false
}

/// True if `-s TARGET` explicitly names the host serial port `port_name` (exact path, basename, or symlink).
fn is_explicit_port_match(target: &str, port_name: &str) -> bool {
    if target == port_name {
        return true;
    }
    if port_name.ends_with(&format!("/{target}")) || port_name.ends_with(&format!("\\{target}")) {
        return true;
    }
    if let Ok(canon) = fs::canonicalize(target)
        && canon.to_string_lossy() == port_name
    {
        return true;
    }
    false
}

fn generic_bridge_label(port: &EspPortInfo) -> &'static str {
    match (port.vid, port.pid) {
        (Some(esp_rom::VID_WCH), Some(esp_rom::PID_CH340)) => "CH340",
        (Some(esp_rom::VID_WCH), Some(esp_rom::PID_CH9102)) => "CH9102",
        (Some(esp_rom::VID_SILABS), Some(esp_rom::PID_CP2102)) => "CP2102",
        _ => "generic USB serial",
    }
}

fn usb_maker_label(port: &EspPortInfo) -> Option<&'static str> {
    let (vid, pid) = (port.vid?, port.pid?);
    boards::known_usb(vid, pid)
}

fn infer_family_from_board_or_chip(chip: Option<&str>, board: Option<&str>) -> Option<Family> {
    if let Some(c) = chip {
        let head = c
            .split_whitespace()
            .next()
            .unwrap_or(c)
            .to_ascii_lowercase();
        if let Ok(f) = head.parse::<Family>() {
            return Some(f);
        }
    }
    let b = board?.to_ascii_lowercase();
    if b.starts_with("esp32s3") {
        Some(Family::Esp32s3)
    } else if b.starts_with("esp32c3") {
        Some(Family::Esp32c3)
    } else if b.starts_with("esp32") {
        Some(Family::Esp32)
    } else if b.starts_with("pico2") || b.starts_with("rp2350") || b.starts_with("calc") {
        Some(Family::Rp2350)
    } else if b.starts_with("pico") || b.starts_with("rp2040") {
        Some(Family::Rp2040)
    } else {
        None
    }
}

fn default_rp_flash_bytes(family: Family) -> Option<u64> {
    match family {
        Family::Rp2040 => Some(2 << 20),
        Family::Rp2350 => Some(4 << 20),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Image loading: signed local cache + `--image FILE --unsigned`
// ---------------------------------------------------------------------------

enum ImageSource {
    Unsigned {
        image: VerifiedImage,
        source_path: PathBuf,
    },
    SignedCache {
        index: ReleaseIndex,
        manifest: Manifest,
        release_dir: PathBuf,
        serial_file: PathBuf,
    },
}

struct ResolvedImage {
    image: VerifiedImage,
    source_desc: String,
    signed_date: Option<String>,
    /// Anti-downgrade floor to record, but only after the flash has succeeded.
    pending_serial: Option<(PathBuf, u64)>,
}

fn load_image_source(host: &dyn BudHost, args: &BudArgs) -> Result<ImageSource, (i32, String)> {
    if let Some(img_path) = &args.image {
        let path = PathBuf::from(img_path);
        let image = load_unsigned_image(&path, args.board.as_deref())
            .map_err(|e| (1, format!("{}: {e}", path.display())))?;
        return Ok(ImageSource::Unsigned {
            image,
            source_path: path,
        });
    }

    let cache_dir = host
        .home_dir()
        .map(|h| h.join("firmware"))
        .ok_or_else(|| {
            (
                1,
                "can't find a folder for cached firmware. Set PLISP_HOME or pass --image FILE --unsigned.".into(),
            )
        })?;
    load_signed_cache(
        &cache_dir,
        &host.release_keys(),
        args.offline,
        args.allow_downgrade,
    )
    .map_err(|e| (1, e))
}

fn load_unsigned_image(
    path: &Path,
    board_override: Option<&str>,
) -> Result<VerifiedImage, BudError> {
    if !path.exists() {
        return Err(BudError::new(BudErrorCode::Io, "no such file or directory"));
    }

    // 1. TB-24 `parts.json` directory or direct `parts.json` path.
    if path.is_dir() || path.file_name().is_some_and(|n| n == "parts.json") {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or_else(|| Path::new("."))
        };
        let parts_path = dir.join("parts.json");
        let bytes = fs::read(&parts_path).map_err(|e| {
            BudError::new(
                BudErrorCode::Io,
                format!("read {}: {e}", parts_path.display()),
            )
        })?;
        let pf = PartsFile::parse_json(&bytes)?;
        let mut verified = pf.verify_parts(|rel| {
            let p = dir.join(rel);
            fs::read(&p)
                .map_err(|e| BudError::new(BudErrorCode::Io, format!("read {}: {e}", p.display())))
        })?;
        if let Some(b) = board_override {
            verified.board = b.to_string();
        }
        return Ok(verified);
    }

    // 2. Single file: `.uf2` or merged ESP `.bin`.
    let data = fs::read(path)?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let is_uf2_ext = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("uf2"));
    let has_uf2_magic = data.len() >= 8
        && u32::from_le_bytes([data[0], data[1], data[2], data[3]]) == UF2_MAGIC_START0
        && u32::from_le_bytes([data[4], data[5], data[6], data[7]]) == UF2_MAGIC_START1;

    if is_uf2_ext || has_uf2_magic {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "uf2".into());
        let board = board_override.unwrap_or(&stem);
        let (_, summary) = detect_and_check_uf2(&data)?;
        let min_flash = uf2_required_flash_bytes(&data, summary.family_id);
        return verify_unsigned_uf2(board, file_name, data, min_flash);
    }

    // Merged ESP `.bin`: detect target chip from the ESP-IDF header (offset 0 or 0x1000 for ESP32).
    let header_slice = if data.len() >= 0x1000 + 24 && data[0] == 0xFF {
        &data[0x1000..]
    } else {
        &data[..]
    };
    let hdr = parse_esp_image_header(header_slice)?;
    let chip = hdr.family().ok_or_else(|| {
        BudError::new(
            BudErrorCode::WrongChip,
            format!("unrecognized ESP image chip_id 0x{:04x}", hdr.chip_id),
        )
    })?;
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| chip.as_str().into());
    let board = board_override.unwrap_or(&stem);
    let min_flash = data.len() as u64;
    verify_unsigned_esp_merged(
        board,
        chip,
        file_name,
        data,
        min_flash,
        PsramRequirement::None,
    )
}

fn load_signed_cache(
    cache_dir: &Path,
    keys: &[PublicKey],
    offline: bool,
    allow_downgrade: bool,
) -> Result<ImageSource, String> {
    let index_path = cache_dir.join("index.json");
    let index_sig_path = cache_dir.join("index.json.sig");
    if !index_path.is_file() || !index_sig_path.is_file() {
        let hint = if offline {
            format!(
                "no cached signed firmware in {} (--offline). Put a signed release there or pass --image FILE --unsigned.",
                cache_dir.display()
            )
        } else {
            format!(
                "no cached signed firmware in {} (online firmware downloads are not published yet). Put a signed release there or pass --image FILE --unsigned.",
                cache_dir.display()
            )
        };
        return Err(hint);
    }

    let index_bytes =
        fs::read(&index_path).map_err(|e| format!("can't read {}: {e}", index_path.display()))?;
    let index_sig = fs::read_to_string(&index_sig_path)
        .map_err(|e| format!("can't read {}: {e}", index_sig_path.display()))?;

    let serial_file = cache_dir.join(HIGHEST_SERIAL_FILE);
    let recorded_highest =
        read_highest_serial(&serial_file).map_err(|e| format!("firmware downgrade guard: {e}"))?;
    let floor = if allow_downgrade { 0 } else { recorded_highest };

    let index = read_index(&index_bytes, &index_sig, keys, floor).map_err(|e| {
        if e.code == BudErrorCode::Downgrade {
            format!(
                "cached firmware index serial is older than highest seen ({e}). Pass --allow-downgrade to allow an older release."
            )
        } else {
            format!("signed firmware index rejected ({e})")
        }
    })?;

    let release_dir = cache_dir.join(&index.latest);
    let manifest_path = release_dir.join("manifest.json");
    let manifest_sig_path = release_dir.join("manifest.json.sig");
    let manifest_bytes = fs::read(&manifest_path)
        .map_err(|e| format!("can't read {}: {e}", manifest_path.display()))?;
    let manifest_sig = fs::read_to_string(&manifest_sig_path)
        .map_err(|e| format!("can't read {}: {e}", manifest_sig_path.display()))?;

    let manifest = read_manifest(&manifest_bytes, &manifest_sig, keys, &index.latest)
        .map_err(|e| format!("signed firmware manifest rejected ({e})"))?;

    Ok(ImageSource::SignedCache {
        index,
        manifest,
        release_dir,
        serial_file,
    })
}

fn check_chip_for_bud(img: &VerifiedImage, info: &ChipInfo) -> Result<(), BudError> {
    if info.flash_bytes.is_none() && info.family.is_rp() {
        let mut adjusted = info.clone();
        adjusted.flash_bytes = default_rp_flash_bytes(info.family);
        img.check_chip(&adjusted)
    } else {
        img.check_chip(info)
    }
}

fn resolve_image_for_chip(
    source: &ImageSource,
    chip_info: &ChipInfo,
    board_arg: Option<&str>,
    preferred_board: Option<&str>,
    rebud: bool,
    persist_serial: bool,
) -> Result<ResolvedImage, (i32, String)> {
    match source {
        ImageSource::Unsigned { image, source_path } => {
            if rebud && image.kind() == ImageKind::EspMerged && overlaps_nvs(0, image.total_bytes())
            {
                return Err((
                    1,
                    "--rebud cannot flash a merged .bin that overwrites nvs (0x9000..0xd000); use a parts.json directory or bud without --rebud.".into(),
                ));
            }
            check_chip_for_bud(image, chip_info)
                .map_err(|e| (1, format!("image check failed: {e}")))?;
            Ok(ResolvedImage {
                image: image.clone(),
                source_desc: source_path.display().to_string(),
                signed_date: None,
                pending_serial: None,
            })
        }
        ImageSource::SignedCache {
            index,
            manifest,
            release_dir,
            serial_file,
        } => {
            let board_name =
                pick_board_name(manifest, chip_info.family, board_arg, preferred_board)?;
            let mut query_info = chip_info.clone();
            if query_info.flash_bytes.is_none() && query_info.family.is_rp() {
                query_info.flash_bytes = default_rp_flash_bytes(query_info.family);
            }
            let query = PickQuery::from_chip_info(&board_name, &query_info);
            let kinds: &[ImageKind] = if rebud && chip_info.family.is_esp() {
                &[ImageKind::EspParts]
            } else {
                DEFAULT_KIND_ORDER
            };
            let chosen = pick_image(manifest, &query, kinds).map_err(|e| {
                (
                    1,
                    format!("no matching image in release {}: {e}", manifest.version),
                )
            })?;
            let verified = verify_manifest_image(manifest, chosen, |rel| {
                let p = release_dir.join(rel);
                fs::read(&p).map_err(|e| {
                    BudError::new(BudErrorCode::Io, format!("read {}: {e}", p.display()))
                })
            })
            .map_err(|e| (1, format!("firmware verification failed: {e}")))?;
            check_chip_for_bud(&verified, chip_info)
                .map_err(|e| (1, format!("image check failed: {e}")))?;
            Ok(ResolvedImage {
                image: verified,
                source_desc: release_dir.display().to_string(),
                signed_date: manifest.date.clone(),
                pending_serial: persist_serial.then(|| (serial_file.clone(), index.serial)),
            })
        }
    }
}

fn pick_board_name(
    manifest: &Manifest,
    chip: Family,
    board_arg: Option<&str>,
    preferred_board: Option<&str>,
) -> Result<String, (i32, String)> {
    if let Some(b) = board_arg {
        return Ok(b.to_string());
    }
    let for_chip: Vec<&str> = {
        let mut names = Vec::new();
        for im in &manifest.images {
            if im.chip == chip && !names.contains(&im.board.as_str()) {
                names.push(im.board.as_str());
            }
        }
        names
    };
    if let Some(pref) = preferred_board
        && for_chip.contains(&pref)
    {
        return Ok(pref.to_string());
    }
    let generic = format!("{}-generic", chip.as_str());
    if for_chip.contains(&generic.as_str()) {
        return Ok(generic);
    }
    match for_chip.as_slice() {
        [only] => Ok((*only).to_string()),
        [] => Err((
            1,
            format!("release {} has no image for {chip}", manifest.version),
        )),
        many => Err((
            2,
            format!(
                "release {} has multiple boards for {chip} ({}). Pick one with --board BOARD.",
                manifest.version,
                many.join(", ")
            ),
        )),
    }
}

// ---------------------------------------------------------------------------
// Candidate discovery & watch loop
// ---------------------------------------------------------------------------

enum Candidate {
    EspRom {
        port: EspPortInfo,
        flasher: Box<dyn Flasher>,
    },
    RpPicoboot {
        dev: PicobootDeviceInfo,
    },
    RpDrive {
        drive: BootselDrive,
    },
    RunningPlisp {
        port: EspPortInfo,
        board: Board,
        safe_mode: bool,
    },
}

impl Candidate {
    fn describe_line(&self) -> String {
        match self {
            Candidate::EspRom { port, flasher } => {
                format!(
                    "  {}  {}  in ROM download mode",
                    port.port_name,
                    flasher.family()
                )
            }
            Candidate::RpPicoboot { dev } => {
                format!("  {}  {}  in PICOBOOT mode", dev.usb_address, dev.family)
            }
            Candidate::RpDrive { drive } => {
                format!(
                    "  {}  {}  BOOTSEL drive ({})",
                    drive.path.display(),
                    drive.family(),
                    drive.info.board_id
                )
            }
            Candidate::RunningPlisp {
                port,
                board,
                safe_mode,
            } => {
                let mode = if *safe_mode {
                    "p'lisp safe mode"
                } else {
                    "running p'lisp"
                };
                format!(
                    "  {}  {}  ({})  {mode}",
                    port.port_name,
                    board.name,
                    board.board.as_deref().unwrap_or("?")
                )
            }
        }
    }
}

struct PollSnapshot {
    boot: Vec<Candidate>,
    plisp: Vec<Candidate>,
    generic_bridges: Vec<EspPortInfo>,
    saw_blank_loop: bool,
}

struct PollCache {
    peeked_blank: BTreeSet<String>,
    blank_ports: BTreeSet<String>,
    non_plisp_ports: BTreeSet<String>,
}

impl PollCache {
    fn new() -> Self {
        Self {
            peeked_blank: BTreeSet::new(),
            blank_ports: BTreeSet::new(),
            non_plisp_ports: BTreeSet::new(),
        }
    }
}

fn port_poll_key(port: &EspPortInfo) -> String {
    format!(
        "{}|{}",
        port.port_name,
        port.normalized_serial.as_deref().unwrap_or("")
    )
}

fn normalize_board_serial(s: &str) -> String {
    let norm = normalize_serial(s);
    norm.strip_prefix("0x").unwrap_or(&norm).to_string()
}

fn serials_match_relaxed(a: &str, b: &str) -> bool {
    let na = normalize_board_serial(a);
    let nb = normalize_board_serial(b);
    !na.is_empty() && na == nb
}

#[derive(Default)]
struct PortSnapshot {
    port_names: BTreeSet<String>,
    serials: BTreeSet<String>,
}

fn snapshot_bystander_ports(
    host: &dyn BudHost,
    exclude_port: Option<&str>,
    exclude_serial: Option<&str>,
) -> PortSnapshot {
    let mut snap = PortSnapshot::default();
    let Ok(ports) = host.list_serial_ports() else {
        return snap;
    };
    for p in ports {
        if exclude_port.is_some_and(|ep| is_explicit_port_match(ep, &p.port_name)) {
            continue;
        }
        if exclude_serial.is_some_and(|es| {
            p.normalized_serial
                .as_deref()
                .is_some_and(|ps| serials_match_relaxed(ps, es))
                || p.matches_serial(es)
        }) {
            continue;
        }
        snap.port_names.insert(p.port_name);
        if let Some(ns) = p.normalized_serial {
            snap.serials.insert(normalize_board_serial(&ns));
        }
    }
    snap
}

fn scan_once(
    host: &mut dyn BudHost,
    serial: Option<&str>,
    rebud: bool,
    cache: &mut PollCache,
) -> Result<PollSnapshot, (i32, String)> {
    let mut boot = Vec::new();
    let mut plisp = Vec::new();
    let mut generic_bridges = Vec::new();
    let mut saw_blank_loop = false;

    // 1. Explicit PICOBOOT selector (`-s usb:<bus>-<port>`)
    if let Some(sel) = serial
        && rp_picoboot::parse_usb_selector(sel).is_some()
    {
        let devs = host
            .discover_picoboot()
            .map_err(|e| (1, format!("USB discovery failed: {e}")))?;
        for dev in devs {
            if dev.matches_selector(sel) {
                boot.push(Candidate::RpPicoboot { dev });
            }
        }
        return Ok(PollSnapshot {
            boot,
            plisp,
            generic_bridges,
            saw_blank_loop,
        });
    }

    // 2. Explicit BOOTSEL drive path (`-s /Volumes/RP2350`, `-s E:`, or temp dir)
    if let Some(sel) = serial {
        let p = Path::new(sel);
        if p.is_dir() {
            match host.inspect_drive(p) {
                Ok(drive) => {
                    boot.push(Candidate::RpDrive { drive });
                    return Ok(PollSnapshot {
                        boot,
                        plisp,
                        generic_bridges,
                        saw_blank_loop,
                    });
                }
                Err(e) => {
                    return Err((
                        1,
                        format!("{sel} is not an RP2040/RP2350 BOOTSEL drive ({e})."),
                    ));
                }
            }
        }
    }

    // 3. Serial ports (ESP ROM + running p'lisp USB boards)
    let ports = host
        .list_serial_ports()
        .map_err(|e| (1, format!("serial port scan failed: {e}")))?;

    for port in &ports {
        if port.kind == EspPortKind::GenericBridge {
            let explicitly_named =
                serial.is_some_and(|s| is_explicit_port_match(s, &port.port_name));
            if !explicitly_named {
                generic_bridges.push(port.clone());
                continue;
            }
        }

        if let Some(sel) = serial {
            let port_match = is_explicit_port_match(sel, &port.port_name);
            let serial_match = port.matches_serial(sel);
            // If `-s` names another port path explicitly, skip unrelated serial ports.
            let sel_looks_like_port = sel.starts_with('/')
                || sel.starts_with("COM")
                || sel.starts_with("com")
                || sel.starts_with("tty");
            if sel_looks_like_port && !port_match {
                continue;
            }

            if port_match || serial_match {
                let key = port_poll_key(port);
                if port.kind != EspPortKind::PlispBoard {
                    if let Ok(flasher) = host.try_connect_esp_rom(port) {
                        cache.blank_ports.remove(&key);
                        cache.non_plisp_ports.remove(&key);
                        boot.push(Candidate::EspRom {
                            port: port.clone(),
                            flasher,
                        });
                        continue;
                    }
                    if port.kind == EspPortKind::NativeUsbSerialJtag {
                        if cache.blank_ports.contains(&key) {
                            saw_blank_loop = true;
                            continue;
                        }
                        if cache.peeked_blank.insert(key.clone())
                            && let Ok(BootLogStatus::BlankFlashLoop) =
                                host.peek_esp_boot_log(&port.port_name, DEFAULT_BLANK_PEEK_TIMEOUT)
                        {
                            cache.blank_ports.insert(key);
                            saw_blank_loop = true;
                            host.err(&format!(
                                "{}: blank ESP32-S3 detected (ROM boot loop: invalid header: 0xffffffff). Hold BOOT, tap RESET, then release BOOT.",
                                port.port_name
                            ));
                            continue;
                        }
                    }
                }
                if cache.non_plisp_ports.contains(&key) {
                    continue;
                }
                let maker = usb_maker_label(port).unwrap_or("USB serial");
                let b = host.probe_usb_board(&port.port_name, maker);
                if b.state == "ready" {
                    plisp.push(Candidate::RunningPlisp {
                        port: port.clone(),
                        board: b,
                        safe_mode: port.kind == EspPortKind::NativeUsbSerialJtag,
                    });
                } else {
                    cache.non_plisp_ports.insert(key);
                }
                continue;
            }

            // `-s` might be a p'lisp board name or id (e.g. `feather2`, `70041dcd2ca8`).
            // Only probe non-generic known p'lisp USB ports.
            if let Some(maker) = usb_maker_label(port)
                && !boards::generic(maker)
            {
                let key = port_poll_key(port);
                if cache.non_plisp_ports.contains(&key) {
                    continue;
                }
                let b = host.probe_usb_board(&port.port_name, maker);
                if b.state == "ready"
                    && (b.is(sel) || b.id.as_deref().is_some_and(|id| serials_match(id, sel)))
                {
                    plisp.push(Candidate::RunningPlisp {
                        port: port.clone(),
                        board: b,
                        safe_mode: port.kind == EspPortKind::NativeUsbSerialJtag,
                    });
                } else if b.state != "ready" {
                    cache.non_plisp_ports.insert(key);
                }
            }
            continue;
        }

        // Auto-discovery (`serial == None`):
        // Only `303a:1001` is ever sent ESP ROM SYNC (CADR-0298 §3).
        if port.kind == EspPortKind::NativeUsbSerialJtag {
            let key = port_poll_key(port);
            if let Ok(flasher) = host.try_connect_esp_rom(port) {
                cache.blank_ports.remove(&key);
                cache.non_plisp_ports.remove(&key);
                boot.push(Candidate::EspRom {
                    port: port.clone(),
                    flasher,
                });
                continue;
            }
            if cache.blank_ports.contains(&key) {
                saw_blank_loop = true;
                continue;
            }
            if !rebud && cache.peeked_blank.insert(key.clone()) {
                match host.peek_esp_boot_log(&port.port_name, DEFAULT_BLANK_PEEK_TIMEOUT) {
                    Ok(BootLogStatus::BlankFlashLoop) => {
                        cache.blank_ports.insert(key);
                        saw_blank_loop = true;
                        host.err(&format!(
                            "{}: blank ESP32-S3 detected (ROM boot loop: invalid header: 0xffffffff). Hold BOOT, tap RESET, then release BOOT.",
                            port.port_name
                        ));
                        continue;
                    }
                    Ok(BootLogStatus::WaitingForDownload) => {
                        if let Ok(flasher) = host.try_connect_esp_rom(port) {
                            cache.blank_ports.remove(&key);
                            cache.non_plisp_ports.remove(&key);
                            boot.push(Candidate::EspRom {
                                port: port.clone(),
                                flasher,
                            });
                            continue;
                        }
                    }
                    _ => {}
                }
            }
            if cache.non_plisp_ports.contains(&key) {
                continue;
            }
            let b = host.probe_usb_board(&port.port_name, "Espressif USB serial");
            if b.state == "ready" {
                plisp.push(Candidate::RunningPlisp {
                    port: port.clone(),
                    board: b,
                    safe_mode: true,
                });
            } else {
                cache.non_plisp_ports.insert(key.clone());
                if rebud
                    && cache.peeked_blank.insert(key.clone())
                    && let Ok(BootLogStatus::BlankFlashLoop) =
                        host.peek_esp_boot_log(&port.port_name, DEFAULT_BLANK_PEEK_TIMEOUT)
                {
                    cache.blank_ports.insert(key);
                    saw_blank_loop = true;
                    host.err(&format!(
                        "{}: blank ESP32-S3 detected (ROM boot loop: invalid header: 0xffffffff). Hold BOOT, tap RESET, then release BOOT.",
                        port.port_name
                    ));
                }
            }
            continue;
        }

        if let Some(maker) = usb_maker_label(port)
            && !boards::generic(maker)
        {
            let key = port_poll_key(port);
            if cache.non_plisp_ports.contains(&key) {
                continue;
            }
            let b = host.probe_usb_board(&port.port_name, maker);
            if b.state == "ready" {
                plisp.push(Candidate::RunningPlisp {
                    port: port.clone(),
                    board: b,
                    safe_mode: false,
                });
            } else {
                cache.non_plisp_ports.insert(key);
            }
        }
    }

    // Also allow explicit `-s /dev/serial/by-id/...` symlink not enumerated verbatim by serialport.
    if let Some(sel) = serial
        && boot.is_empty()
        && plisp.is_empty()
        && Path::new(sel).exists()
        && !ports
            .iter()
            .any(|p| is_explicit_port_match(sel, &p.port_name))
    {
        let p = EspPortInfo::other(sel);
        if let Ok(flasher) = host.try_connect_esp_rom(&p) {
            boot.push(Candidate::EspRom { port: p, flasher });
        }
    }

    // 4. RP2040/RP2350 PICOBOOT & BOOTSEL drives (only when `-s` is None)
    if serial.is_none() {
        let mut rp2040_pico = 0usize;
        let mut rp2350_pico = 0usize;
        if let Ok(devs) = host.discover_picoboot() {
            for dev in devs {
                // `docs/design/budding.md` §4.3: RP2040 boot ROM has no Microsoft OS descriptors,
                // so on Windows an RP2040 uses the BOOTSEL drive route.
                if cfg!(target_os = "windows") && dev.family == Family::Rp2040 {
                    continue;
                }
                match dev.family {
                    Family::Rp2040 => rp2040_pico += 1,
                    Family::Rp2350 => rp2350_pico += 1,
                    _ => {}
                }
                boot.push(Candidate::RpPicoboot { dev });
            }
        }
        for drive in host.discover_drives() {
            // One physical RP board in BOOTSEL exposes both PICOBOOT and a mass-storage drive;
            // suppress at most one drive per PICOBOOT device of the same family so a second
            // physical board is still surfaced for CADR-0298 §3 multi-candidate refusal.
            let sup = match drive.family() {
                Family::Rp2040 if rp2040_pico > 0 => {
                    rp2040_pico -= 1;
                    true
                }
                Family::Rp2350 if rp2350_pico > 0 => {
                    rp2350_pico -= 1;
                    true
                }
                _ => false,
            };
            if !sup {
                boot.push(Candidate::RpDrive { drive });
            }
        }
    }

    Ok(PollSnapshot {
        boot,
        plisp,
        generic_bridges,
        saw_blank_loop,
    })
}

fn find_candidate(
    host: &mut dyn BudHost,
    serial: Option<&str>,
    args: &BudArgs,
) -> Result<Candidate, i32> {
    let wait_secs = args.wait_secs.unwrap_or(DEFAULT_WAIT_SECS);
    let deadline = host.now() + Duration::from_secs(wait_secs);
    let mut told_waiting = false;
    let mut told_generic = false;
    let mut checked_net = false;
    let mut poll_cache = PollCache::new();
    let mut ever_saw_blank = false;

    loop {
        if host.interrupted() {
            host.err("Interrupted.");
            return Err(130);
        }

        let snap = match scan_once(host, serial, args.rebud, &mut poll_cache) {
            Ok(s) => s,
            Err((code, msg)) => {
                host.err(&format!("plisp: {msg}"));
                return Err(code);
            }
        };
        ever_saw_blank |= snap.saw_blank_loop;

        if !args.rebud {
            match snap.boot.len() {
                1 => return Ok(snap.boot.into_iter().next().unwrap()),
                n if n > 1 => {
                    host.err(&format!(
                        "plisp: {n} boards in boot mode found. Pick one with -s DEVICE:"
                    ));
                    for c in &snap.boot {
                        host.err(&c.describe_line());
                    }
                    return Err(2);
                }
                _ => {}
            }
            if !snap.plisp.is_empty() && !ever_saw_blank {
                if snap.plisp.len() == 1 {
                    if let Candidate::RunningPlisp { port, board, .. } = &snap.plisp[0] {
                        host.err(&format!(
                            "plisp: {} ({}) is running p'lisp now. Add --rebud to replace its firmware (keeping its name, programs and Wi-Fi), or put a blank board in boot mode.",
                            board.name, port.port_name
                        ));
                    }
                } else {
                    host.err(
                        "plisp: running p'lisp boards found on USB. Add --rebud and -s DEVICE to replace one's firmware:",
                    );
                    for c in &snap.plisp {
                        host.err(&c.describe_line());
                    }
                }
                return Err(2);
            }
        } else {
            let mut eligible = snap.boot;
            eligible.extend(snap.plisp);
            match eligible.len() {
                1 => return Ok(eligible.into_iter().next().unwrap()),
                n if n > 1 => {
                    host.err(&format!(
                        "plisp: {n} candidate boards found. Pick one with -s DEVICE:"
                    ));
                    for c in &eligible {
                        host.err(&c.describe_line());
                    }
                    return Err(2);
                }
                _ => {}
            }
        }

        // If `-s NAME` didn't match any USB board, check whether it names a Wi-Fi/mDNS board (CADR-0298 §3 item 1).
        if let Some(sel) = serial
            && !checked_net
            && !sel.starts_with('/')
            && !sel.starts_with("COM")
            && !sel.starts_with("com")
            && rp_picoboot::parse_usb_selector(sel).is_none()
        {
            checked_net = true;
            if let Some(net_b) = host.net_boards().into_iter().find(|b| b.is(sel)) {
                host.err(&format!(
                    "plisp: {} is on {} — budding works over a USB cable only, never over Wi-Fi or a network (CADR-0298 §3). Plug it in over USB.",
                    net_b.name,
                    net_b.link.text()
                ));
                return Err(2);
            }
        }

        if host.now() >= deadline {
            if !snap.generic_bridges.is_empty() && serial.is_none() {
                host.err(
                    "plisp: generic USB serial adapter found (CH340/CH9102/CP2102) and not opened automatically (CADR-0298 §3). Pass -s PORT to bud it:",
                );
                for g in &snap.generic_bridges {
                    host.err(&format!("  {}  ({})", g.port_name, generic_bridge_label(g)));
                }
                return Err(2);
            }
            let detail = match serial {
                Some(s) => format!("plisp: no board {s} in boot mode after {wait_secs} s."),
                None => format!(
                    "plisp: no board in boot mode after {wait_secs} s. Hold BOOT and tap RESET (ESP32), or hold BOOTSEL and plug in (RP2040/RP2350)."
                ),
            };
            host.err(&detail);
            return Err(1);
        }

        if !told_generic && !snap.generic_bridges.is_empty() && serial.is_none() {
            told_generic = true;
            for g in &snap.generic_bridges {
                host.err(&format!(
                    "Skipping generic USB serial adapter {} ({}): pass -s {} to bud it.",
                    g.port_name,
                    generic_bridge_label(g),
                    g.port_name
                ));
            }
        }

        if !told_waiting {
            told_waiting = true;
            host.err(
                "Waiting for a board in boot mode: hold BOOT and tap RESET (ESP32), or hold BOOTSEL and plug in (RP2040/RP2350)…",
            );
        }

        let remaining = deadline.saturating_duration_since(host.now());
        host.sleep(WATCH_POLL_INTERVAL.min(remaining));
    }
}

// ---------------------------------------------------------------------------
// Plan formatting, flashing, and TB-24 / CADR-0308 handover
// ---------------------------------------------------------------------------

fn format_flash(flash_bytes: Option<u64>) -> String {
    match flash_bytes {
        Some(b) if b >= (1 << 20) && b.is_multiple_of(1 << 20) => format!("{} MB flash", b >> 20),
        Some(b) if b >= 1024 => format!("{} KB flash", b / 1024),
        Some(b) => format!("{b} B flash"),
        None => "flash unknown".into(),
    }
}

fn image_sha_prefix(img: &VerifiedImage) -> Option<&str> {
    match &img.payload {
        VerifiedPayload::EspMerged { sha256, .. } | VerifiedPayload::Uf2 { sha256, .. } => {
            sha256.get(..8)
        }
        VerifiedPayload::EspParts(parts) => parts.first().and_then(|p| p.sha256.get(..8)),
    }
}

fn print_plan(
    host: &mut dyn BudHost,
    address: &str,
    mode_label: &str,
    chip_info: &ChipInfo,
    running_board: Option<&Board>,
    resolved: &ResolvedImage,
    rebud: bool,
) {
    let rev = if chip_info.revision.is_empty() {
        String::new()
    } else {
        format!(" (rev {})", chip_info.revision)
    };
    let id = chip_info
        .chip_id
        .as_deref()
        .map(|i| format!("  id {i}"))
        .unwrap_or_default();
    let flash = format_flash(chip_info.flash_bytes);

    if let Some(b) = running_board {
        host.out("Found 1 running p'lisp board:\n");
        host.out(&format!(
            "  {address}  {}  {}{rev}{id}  {flash}  firmware {}  ({mode_label})\n",
            b.name,
            chip_info.family,
            b.firmware.as_deref().unwrap_or("?"),
        ));
    } else {
        host.out("Found 1 board in boot mode:\n");
        host.out(&format!(
            "  {address}  {}{rev}{id}  {flash}  {mode_label}\n",
            chip_info.family
        ));
    }

    let total_kb = (resolved.image.total_bytes() as f64) / 1024.0;
    let extra = match &resolved.image.payload {
        VerifiedPayload::EspParts(p) => format!("{} parts, {:.1} KB", p.len(), total_kb),
        VerifiedPayload::Uf2 { blocks, .. } => format!("{blocks} blocks, {:.1} KB", total_kb),
        VerifiedPayload::EspMerged { .. } => format!("{:.1} KB", total_kb),
    };
    if resolved.image.signed {
        let ver = resolved.image.version.as_deref().unwrap_or("?");
        let date = resolved
            .signed_date
            .as_deref()
            .map(|d| format!("signed {d}"))
            .unwrap_or_else(|| "signed".into());
        let sha = image_sha_prefix(&resolved.image)
            .map(|s| format!(", sha256 {s}…"))
            .unwrap_or_default();
        host.out(&format!(
            "Image:  {}  p'lisp {ver} ({date}{sha}; {extra})\n",
            resolved.image.board
        ));
    } else {
        host.out(&format!(
            "Image:  {}  from {}  UNSIGNED IMAGE  ({extra})\n",
            resolved.image.board, resolved.source_desc
        ));
    }

    if rebud {
        host.out(
            "This board runs p'lisp now. Its programs, name and Wi-Fi stay; its firmware is replaced.\n",
        );
    } else {
        host.out("Everything on this board will be erased.\n");
    }
}

fn chip_info_from_running_board(
    board: &Board,
    port: &EspPortInfo,
    fallback_family: Family,
) -> ChipInfo {
    let family = infer_family_from_board_or_chip(board.chip.as_deref(), board.board.as_deref())
        .unwrap_or(fallback_family);
    let revision = board
        .chip
        .as_deref()
        .and_then(|c| c.split_once(" r"))
        .map(|(_, r)| r.to_string())
        .unwrap_or_default();
    let chip_id = board
        .id
        .as_deref()
        .or(port.normalized_serial.as_deref())
        .map(normalize_serial);
    // `(board/info)` does not report flash or PSRAM capacity; the real values are read and
    // strictly verified from the ROM loader after boot-mode entry.
    ChipInfo {
        family,
        revision,
        chip_id,
        mac: None,
        flash_bytes: None,
        psram_bytes: None,
    }
}

/// Preliminary image resolution for a running p'lisp board before entering ROM mode:
/// validates board/chip match and NVS rules while deferring exact flash/PSRAM checks until
/// `flasher.identify()` reads the real ROM hardware capabilities.
fn resolve_prelim_for_running(
    source: &ImageSource,
    prelim_info: &ChipInfo,
    board_arg: Option<&str>,
    preferred_board: Option<&str>,
    persist_serial: bool,
) -> Result<ResolvedImage, (i32, String)> {
    let mut query_info = prelim_info.clone();
    query_info.flash_bytes = Some(u64::MAX / 2);
    query_info.psram_bytes = Some(u64::MAX / 2);
    resolve_image_for_chip(
        source,
        &query_info,
        board_arg,
        preferred_board,
        true,
        persist_serial,
    )
}

fn enter_boot_mode_for_rebud(
    host: &mut dyn BudHost,
    port: &EspPortInfo,
    board: &Board,
    safe_mode: bool,
    expected_family: Family,
    expected_serial: Option<&str>,
) -> Result<Box<dyn Flasher>, String> {
    if safe_mode {
        host.out(&format!(
            "{}: p'lisp safe mode. Resetting into ROM download mode over USB…\n",
            port.port_name
        ));
        let consent =
            RebudSafeModeConsent::new(port.clone(), true, true).map_err(|e| e.to_string())?;
        return host
            .usb_jtag_reset_into_rom(&consent, Duration::from_secs(10))
            .map_err(|e| e.to_string());
    }

    // Snapshot pre-existing RP boot-mode devices/drives before asking the target to reboot
    // so bystander boards already in BOOTSEL are never picked up (CADR-0298 §3).
    let existing_picoboot: BTreeSet<String> = if !expected_family.is_esp() {
        host.discover_picoboot()
            .map_err(|e| format!("cannot list boot-mode boards before the reboot: {e}"))?
            .into_iter()
            .map(|d| d.usb_address)
            .collect()
    } else {
        BTreeSet::new()
    };
    let existing_drives: BTreeSet<PathBuf> = if !expected_family.is_esp() {
        host.discover_drives().into_iter().map(|d| d.path).collect()
    } else {
        BTreeSet::new()
    };

    host.out(&format!(
        "{} ({}) runs p'lisp. Asking it to enter boot mode…\n",
        board.name, port.port_name
    ));
    let mut boot_errors: Vec<String> = Vec::new();
    {
        let mut client = host.connect_nrepl_serial(&port.port_name)?;
        match client.eval("(board/bootloader!)", SHORT) {
            Ok(Err(e)) if e.contains("board/bootloader!") => {
                // Newer WS-FW-18 firmware uses `(board/boot-mode!)`.
                // A transport error is expected here (the board resets); an eval error is not.
                if let Ok(Err(e2)) = client.eval("(board/boot-mode!)", SHORT) {
                    boot_errors.push(format!("(board/boot-mode!) failed: {e2}"));
                }
            }
            Ok(Err(e)) => boot_errors.push(format!("(board/bootloader!) failed: {e}")),
            _ => {}
        }
    }
    for msg in boot_errors {
        host.err(&format!("{msg}\n"));
    }

    let deadline = host.now() + REBUD_BOOT_TIMEOUT;

    while host.now() < deadline {
        if host.interrupted() {
            return Err("interrupted".into());
        }

        if expected_family.is_esp() {
            if let Ok(ports) = host.list_serial_ports() {
                let cands: Vec<EspPortInfo> = ports
                    .into_iter()
                    .filter(|p| {
                        p.kind == EspPortKind::NativeUsbSerialJtag
                            || is_explicit_port_match(&port.port_name, &p.port_name)
                    })
                    // Never accept a bystander board that is already in ROM mode: without a
                    // serial match, only the explicit port of the board the user chose counts.
                    .filter(|p| match expected_serial {
                        Some(ser) if p.normalized_serial.is_some() => p.matches_serial(ser),
                        _ => is_explicit_port_match(&port.port_name, &p.port_name),
                    })
                    .collect();

                for cand in cands {
                    if let Ok(f) = host.try_connect_esp_rom(&cand) {
                        return Ok(f);
                    }
                    // TB-24-F4: `(board/bootloader!)` on usb-drive ESP32-S3 leaves the board in
                    // p'lisp safe mode on 303a:1001; confirm via `describe` and reset over USB-JTAG.
                    if cand.kind == EspPortKind::NativeUsbSerialJtag {
                        let confirmed = host
                            .connect_nrepl_serial(&cand.port_name)
                            .ok()
                            .and_then(|mut c| c.op("describe", Duration::from_secs(2)).ok())
                            .is_some_and(|rs| {
                                boards::described_board(&rs).is_some()
                                    || boards::described_version(&rs).is_some()
                            });
                        if confirmed {
                            host.out(&format!(
                                "{}: p'lisp safe mode detected. Resetting into ROM download mode…\n",
                                cand.port_name
                            ));
                            let consent = RebudSafeModeConsent::new(cand, true, true)
                                .map_err(|e| e.to_string())?;
                            return host
                                .usb_jtag_reset_into_rom(&consent, Duration::from_secs(10))
                                .map_err(|e| e.to_string());
                        }
                    }
                }
            }
        } else {
            let new_pico: Vec<PicobootDeviceInfo> = if cfg!(target_os = "windows")
                && expected_family == Family::Rp2040
            {
                Vec::new()
            } else {
                host.discover_picoboot()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|d| {
                        d.family == expected_family && !existing_picoboot.contains(&d.usb_address)
                    })
                    .collect()
            };
            let new_drives: Vec<BootselDrive> = host
                .discover_drives()
                .into_iter()
                .filter(|d| d.family() == expected_family && !existing_drives.contains(&d.path))
                .collect();
            // Two new boot-mode boards in the window: we cannot tell which one is ours, so
            // write to neither (one drive plus one PICOBOOT entry may be the same board).
            if new_pico.len() > 1 || new_drives.len() > 1 {
                return Err(format!(
                    "more than one new {expected_family:?} board entered boot mode; unplug the others and run --rebud again"
                ));
            }
            if let Some(dev) = new_pico.into_iter().next()
                && let Ok(flasher) = host.open_picoboot(&dev.usb_address)
            {
                return Ok(flasher);
            }
            if let Some(drive) = new_drives.into_iter().next() {
                return host.open_drive(drive).map_err(|e| e.to_string());
            }
        }

        host.sleep(WATCH_POLL_INTERVAL);
    }

    Err(format!(
        "{} did not enter boot mode within {} s",
        board.name,
        REBUD_BOOT_TIMEOUT.as_secs()
    ))
}

fn flash_image(
    host: &mut dyn BudHost,
    flasher: &mut dyn Flasher,
    img: &VerifiedImage,
    mode: WriteMode,
) -> Result<(), BudError> {
    let mut last_stage: Option<ProgressStage> = None;
    let mut on_progress = |p: Progress| {
        if last_stage != Some(p.stage) {
            last_stage = Some(p.stage);
            let msg = match p.stage {
                ProgressStage::Erasing => "Erasing flash…\n".to_string(),
                ProgressStage::Writing => {
                    if let Some(lbl) = p.label {
                        format!("Writing {lbl}…\n")
                    } else {
                        format!("Writing {:.1} KB…\n", (p.total as f64) / 1024.0)
                    }
                }
                ProgressStage::Verifying => "Verifying…\n".to_string(),
                ProgressStage::Restarting => "Restarting…\n".to_string(),
            };
            host.out(&msg);
        }
    };

    flasher.write(img, mode, &mut on_progress)?;
    flasher.verify(img)?;
    flasher.restart()?;
    Ok(())
}

/// Wait for the freshly budded board to enumerate as p'lisp, boot main out of recovery via
/// CADR-0308 `fw-boot` (`trial: 1`) if needed, confirm with `describe` (reading
/// `versions.board.version-string` via `boards::described_board`, TB-24-F6), optionally store
/// `--name`, and print the final `(board/info)` result.
fn handover_after_write(
    host: &mut dyn BudHost,
    expected_serial: Option<&str>,
    explicit_port: Option<&str>,
    bystanders: &PortSnapshot,
    resolved: &ResolvedImage,
    new_name: Option<&str>,
) -> Result<(), String> {
    // The flash succeeded: only now raise the anti-downgrade floor. A failed write must be
    // loud, because a floor that never ratchets lets an older signed index be replayed.
    if let Some((path, serial)) = &resolved.pending_serial
        && let Err(e) = remember_highest_serial(path, *serial)
    {
        host.err(&format!(
            "warning: could not record release serial {serial} at {}: {e}. Downgrade protection is not updated.\n",
            path.display()
        ));
    }
    host.sleep(Duration::from_millis(300));
    let (mut active_port, mut client, mut desc) = wait_for_and_connect_nrepl(
        host,
        expected_serial,
        explicit_port,
        bystanders,
        false,
        HANDOVER_TIMEOUT,
    )?;

    let is_recovery = active_port
        .product
        .as_deref()
        .is_some_and(|p| p.to_ascii_lowercase().contains("recovery"))
        || boards::described_ops(&desc).iter().any(|o| o == "fw-boot");

    if is_recovery {
        host.out("Recovery online: starting main firmware on trial…\n");
        let mut req = Dict::new();
        req.insert(b"op".to_vec(), Value::Bytes(b"fw-boot".to_vec()));
        req.insert(b"trial".to_vec(), Value::Int(1));
        let _ = client.call(req, SHORT);
        drop(client);

        host.sleep(Duration::from_millis(800));
        // CADR-0308: `describe` on main confirms/commits the trial image.
        (active_port, client, desc) = wait_for_and_connect_nrepl(
            host,
            expected_serial,
            explicit_port,
            bystanders,
            true,
            HANDOVER_TIMEOUT,
        )?;
    }

    let desc_board = boards::described_board(&desc);
    let desc_fw = boards::described_version(&desc);

    let mut info_raw = client.eval("(board/info)", SHORT).ok().and_then(Result::ok);
    let mut info_fields = info_raw
        .as_deref()
        .map(boards::parse_info)
        .unwrap_or_default();

    if let Some(reported_chip) = info_fields
        .iter()
        .find(|(a, _)| a == "chip")
        .map(|(_, v)| boards::clean(v))
        .filter(|v| !v.is_empty())
        && let Some(fam_tok) = reported_chip.split_whitespace().next()
        && let Ok(reported_family) = fam_tok.parse::<Family>()
        && reported_family != resolved.image.chip
    {
        return Err(format!(
            "{} reported chip {reported_chip}, expected {} — refusing to configure a different board",
            active_port.port_name, resolved.image.chip
        ));
    }

    if let Some(n) = new_name {
        match client.eval(&format!("(board/name! \"{n}\")"), SHORT) {
            Ok(Ok(_)) => {
                if let Ok(Ok(refreshed)) = client.eval("(board/info)", SHORT) {
                    info_fields = boards::parse_info(&refreshed);
                    info_raw = Some(refreshed);
                }
            }
            Ok(Err(e)) => {
                host.err(&format!("note: couldn't set name to {n} ({e})"));
            }
            Err(e) => {
                host.err(&format!("note: board did not answer name change ({e})"));
            }
        }
    }

    let get = |k: &str| {
        info_fields
            .iter()
            .find(|(a, _)| a == k)
            .map(|(_, v)| boards::clean(v))
            .filter(|v| !v.is_empty())
    };

    let board_id = get("id").or_else(|| expected_serial.map(String::from));
    let name = get("name")
        .or_else(|| new_name.map(String::from))
        .or_else(|| board_id.as_deref().map(plisp_board_name::default_name))
        .unwrap_or_else(|| "?".into());
    let board_name = get("board")
        .or(desc_board)
        .unwrap_or_else(|| resolved.image.board.clone());
    let firmware = get("firmware")
        .or(desc_fw)
        .or_else(|| resolved.image.version.clone())
        .unwrap_or_else(|| "unsigned".into());
    let unsigned_tag = if resolved.image.signed {
        ""
    } else {
        "  UNSIGNED IMAGE"
    };

    host.out(&format!(
        "Budded: {name}  {board_name}  p'lisp {firmware}  {}{unsigned_tag}\n",
        active_port.port_name
    ));
    if let Some(raw) = info_raw {
        host.out(&format!("  {raw}\n"));
    }
    Ok(())
}

fn wait_for_and_connect_nrepl(
    host: &mut dyn BudHost,
    expected_serial: Option<&str>,
    explicit_port: Option<&str>,
    bystanders: &PortSnapshot,
    require_main: bool,
    timeout: Duration,
) -> Result<(EspPortInfo, Client, Vec<Dict>), String> {
    let deadline = host.now() + timeout;
    let mut last_err: Option<String> = None;
    loop {
        if host.interrupted() {
            return Err("interrupted".into());
        }
        if let Ok(ports) = host.list_serial_ports() {
            let matches_port = |p: &EspPortInfo| -> bool {
                if let Some(ep) = explicit_port {
                    return is_explicit_port_match(ep, &p.port_name);
                }
                if matches!(p.kind, EspPortKind::GenericBridge | EspPortKind::Other) {
                    return false;
                }
                if require_main
                    && p.product
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains("recovery"))
                {
                    return false;
                }
                let is_plisp_usb = p.kind == EspPortKind::PlispBoard
                    || matches!(p.vid, Some(0x2e8a | 0x239a | 0x1209))
                    || p.kind == EspPortKind::NativeUsbSerialJtag;
                if !is_plisp_usb {
                    return false;
                }
                match expected_serial {
                    Some(ser) => {
                        if let Some(ps) = p.normalized_serial.as_deref() {
                            serials_match_relaxed(ps, ser)
                        } else {
                            p.kind == EspPortKind::PlispBoard
                                && !bystanders.port_names.contains(&p.port_name)
                        }
                    }
                    None => {
                        if bystanders.port_names.contains(&p.port_name) {
                            return false;
                        }
                        if p.normalized_serial.as_deref().is_some_and(|ps| {
                            bystanders.serials.contains(&normalize_board_serial(ps))
                        }) {
                            return false;
                        }
                        true
                    }
                }
            };
            // Prefer dedicated p'lisp USB ports (`1209:0001`, `2e8a:*`, `239a:*`, or explicit bridge)
            // before falling back to native ESP USB Serial/JTAG (`303a:1001`).
            let mut primary = Vec::new();
            let mut fallback_jtag = Vec::new();
            for p in ports.into_iter().filter(matches_port) {
                if p.kind == EspPortKind::NativeUsbSerialJtag && explicit_port.is_none() {
                    fallback_jtag.push(p);
                } else {
                    primary.push(p);
                }
            }
            primary.extend(fallback_jtag);

            for cand in primary {
                match host.connect_nrepl_serial(&cand.port_name) {
                    Ok(mut client) => match client.op("describe", HANDOVER_DESCRIBE_ATTEMPT) {
                        Ok(desc) => {
                            if require_main
                                && boards::described_ops(&desc).iter().any(|o| o == "fw-boot")
                            {
                                last_err = Some(format!(
                                    "{} is still in recovery (fw-boot advertised)",
                                    cand.port_name
                                ));
                                continue;
                            }
                            return Ok((cand, client, desc));
                        }
                        Err(e) => {
                            last_err =
                                Some(format!("{} did not answer describe ({e})", cand.port_name));
                        }
                    },
                    Err(e) => {
                        last_err = Some(format!("{} connect failed ({e})", cand.port_name));
                    }
                }
            }
        }
        if host.now() >= deadline {
            let what = if require_main {
                "p'lisp main firmware"
            } else {
                "p'lisp board"
            };
            return Err(match last_err {
                Some(e) => format!(
                    "wrote firmware, but {what} did not come back on USB within {} s ({e})",
                    timeout.as_secs()
                ),
                None => format!(
                    "wrote firmware, but {what} did not come back on USB within {} s",
                    timeout.as_secs()
                ),
            });
        }
        host.sleep(HANDOVER_POLL);
    }
}

// ---------------------------------------------------------------------------
// Top-level orchestrator
// ---------------------------------------------------------------------------

fn bud_with_host(host: &mut dyn BudHost, serial: Option<&str>, yes: bool, args: &BudArgs) -> i32 {
    // 1. Pre-flight argument & CADR-0298 §3 target validation.
    if let Some(n) = args.name.as_deref()
        && !plisp_board_name::valid(n)
    {
        host.err(&format!(
            "plisp: {n} can't be a board name. Use 1 to 32 lower-case letters, digits and -, starting with a letter, for example kitchen-lamp."
        ));
        return 2;
    }
    if let Some(b) = args.board.as_deref()
        && !is_valid_name(b)
    {
        host.err(&format!(
            "plisp: {b} is not a valid board target name. Use lower-case letters, digits and -, for example esp32s3-feather."
        ));
        return 2;
    }
    if let Some(s) = serial {
        if s == SIM {
            host.err("plisp: the simulator can't be budded. Plug in a board over USB.");
            return 2;
        }
        if is_network_target(s) {
            host.err(&format!(
                "plisp: budding works over a USB cable only, never over Wi-Fi or a network ({s}). Plug the board in over USB."
            ));
            return 2;
        }
    }

    // 2. Validate image source (unsigned file/dir or signed cache) before waiting on hardware.
    let image_source = match load_image_source(host, args) {
        Ok(src) => src,
        Err((code, msg)) => {
            host.err(&format!("plisp: {msg}"));
            return code;
        }
    };

    // 3. Discover candidate board under CADR-0298 §3 consent rules.
    let candidate = match find_candidate(host, serial, args) {
        Ok(c) => c,
        Err(code) => return code,
    };

    // 4. Plan -> Confirm -> Flash -> Verify -> Restart -> Handover.
    match candidate {
        Candidate::EspRom { port, mut flasher } => {
            let chip_info = match flasher.identify() {
                Ok(i) => i,
                Err(e) => {
                    host.err(&format!("plisp: {}: {e}", port.port_name));
                    return 1;
                }
            };
            let resolved = match resolve_image_for_chip(
                &image_source,
                &chip_info,
                args.board.as_deref(),
                None,
                args.rebud,
                !args.dry_run,
            ) {
                Ok(r) => r,
                Err((code, msg)) => {
                    host.err(&format!("plisp: {msg}"));
                    return code;
                }
            };
            print_plan(
                host,
                &port.port_name,
                "in ROM download mode",
                &chip_info,
                None,
                &resolved,
                args.rebud,
            );
            if args.dry_run {
                host.out("Dry run: nothing written.\n");
                return 0;
            }
            match host.ask("Bud it?", yes) {
                Ok(true) => {}
                Ok(false) => {
                    host.out("Not budded.\n");
                    return 1;
                }
                Err(code) => return code,
            }
            let mode = if args.rebud {
                WriteMode::PartsOnly
            } else {
                WriteMode::EraseAll
            };
            let expected_serial = chip_info
                .chip_id
                .as_deref()
                .or(port.normalized_serial.as_deref())
                .map(normalize_board_serial);
            let bystanders =
                snapshot_bystander_ports(host, Some(&port.port_name), expected_serial.as_deref());
            if let Err(e) = flash_image(host, flasher.as_mut(), &resolved.image, mode) {
                host.err(&format!("plisp: flash failed: {e}"));
                return 1;
            }
            drop(flasher);
            let explicit_port =
                matches!(port.kind, EspPortKind::GenericBridge | EspPortKind::Other)
                    .then_some(port.port_name.as_str());
            if let Err(e) = handover_after_write(
                host,
                expected_serial.as_deref(),
                explicit_port,
                &bystanders,
                &resolved,
                args.name.as_deref(),
            ) {
                host.err(&format!("plisp: {e}"));
                return 1;
            }
            0
        }
        Candidate::RpPicoboot { dev } => {
            let mut flasher = match host.open_picoboot(&dev.usb_address) {
                Ok(f) => f,
                Err(pico_err) => {
                    let matching_drives: Vec<BootselDrive> = host
                        .discover_drives()
                        .into_iter()
                        .filter(|d| d.family() == dev.family)
                        .collect();
                    // The drive is tied to `dev` only when `dev` is the sole boot-mode board of
                    // its family: with another one present we cannot tell whose drive it is.
                    let others = host
                        .discover_picoboot()
                        .map(|v| {
                            v.iter()
                                .filter(|d| {
                                    d.family == dev.family && d.usb_address != dev.usb_address
                                })
                                .count()
                        })
                        .unwrap_or(1);
                    if matching_drives.len() == 1 && others == 0 {
                        let drive = matching_drives.into_iter().next().unwrap();
                        match host.open_drive(drive) {
                            Ok(f) => f,
                            Err(drive_err) => {
                                host.err(&format!(
                                    "plisp: {}: {pico_err} (BOOTSEL drive fallback failed: {drive_err})",
                                    dev.usb_address
                                ));
                                return 1;
                            }
                        }
                    } else {
                        host.err(&format!("plisp: {}: {pico_err}", dev.usb_address));
                        return 1;
                    }
                }
            };
            let chip_info = match flasher.identify() {
                Ok(i) => i,
                Err(e) => {
                    host.err(&format!("plisp: {}: {e}", dev.usb_address));
                    return 1;
                }
            };
            let resolved = match resolve_image_for_chip(
                &image_source,
                &chip_info,
                args.board.as_deref(),
                None,
                args.rebud,
                !args.dry_run,
            ) {
                Ok(r) => r,
                Err((code, msg)) => {
                    host.err(&format!("plisp: {msg}"));
                    return code;
                }
            };
            print_plan(
                host,
                &dev.usb_address,
                "in PICOBOOT mode",
                &chip_info,
                None,
                &resolved,
                args.rebud,
            );
            if args.dry_run {
                host.out("Dry run: nothing written.\n");
                return 0;
            }
            match host.ask("Bud it?", yes) {
                Ok(true) => {}
                Ok(false) => {
                    host.out("Not budded.\n");
                    return 1;
                }
                Err(code) => return code,
            }
            let mode = if args.rebud {
                WriteMode::PartsOnly
            } else {
                WriteMode::EraseAll
            };
            let expected_serial = chip_info.chip_id.as_deref().map(normalize_board_serial);
            let bystanders = snapshot_bystander_ports(host, None, expected_serial.as_deref());
            if let Err(e) = flash_image(host, flasher.as_mut(), &resolved.image, mode) {
                host.err(&format!("plisp: flash failed: {e}"));
                return 1;
            }
            drop(flasher);
            if let Err(e) = handover_after_write(
                host,
                expected_serial.as_deref(),
                None,
                &bystanders,
                &resolved,
                args.name.as_deref(),
            ) {
                host.err(&format!("plisp: {e}"));
                return 1;
            }
            0
        }
        Candidate::RpDrive { drive } => {
            let addr = drive.path.display().to_string();
            let mut flasher = match host.open_drive(drive) {
                Ok(f) => f,
                Err(e) => {
                    host.err(&format!("plisp: {addr}: {e}"));
                    return 1;
                }
            };
            let chip_info = match flasher.identify() {
                Ok(i) => i,
                Err(e) => {
                    host.err(&format!("plisp: {addr}: {e}"));
                    return 1;
                }
            };
            let resolved = match resolve_image_for_chip(
                &image_source,
                &chip_info,
                args.board.as_deref(),
                None,
                args.rebud,
                !args.dry_run,
            ) {
                Ok(r) => r,
                Err((code, msg)) => {
                    host.err(&format!("plisp: {msg}"));
                    return code;
                }
            };
            print_plan(
                host,
                &addr,
                "BOOTSEL drive",
                &chip_info,
                None,
                &resolved,
                args.rebud,
            );
            if args.dry_run {
                host.out("Dry run: nothing written.\n");
                return 0;
            }
            match host.ask("Bud it?", yes) {
                Ok(true) => {}
                Ok(false) => {
                    host.out("Not budded.\n");
                    return 1;
                }
                Err(code) => return code,
            }
            let mode = if args.rebud {
                WriteMode::PartsOnly
            } else {
                WriteMode::EraseAll
            };
            let expected_serial = chip_info.chip_id.as_deref().map(normalize_board_serial);
            let bystanders = snapshot_bystander_ports(host, None, expected_serial.as_deref());
            if let Err(e) = flash_image(host, flasher.as_mut(), &resolved.image, mode) {
                host.err(&format!("plisp: flash failed: {e}"));
                return 1;
            }
            drop(flasher);
            if let Err(e) = handover_after_write(
                host,
                expected_serial.as_deref(),
                None,
                &bystanders,
                &resolved,
                args.name.as_deref(),
            ) {
                host.err(&format!("plisp: {e}"));
                return 1;
            }
            0
        }
        Candidate::RunningPlisp {
            port,
            board,
            safe_mode,
        } => {
            // CADR-0298 §3 item 3: show plan and get explicit confirmation BEFORE sending `(board/bootloader!)`.
            let fallback_family = match &image_source {
                ImageSource::Unsigned { image, .. } => image.chip,
                ImageSource::SignedCache { .. } => Family::Esp32s3,
            };
            let prelim_info = chip_info_from_running_board(&board, &port, fallback_family);
            let preferred_board = (board.board_from == "build")
                .then_some(board.board.as_deref())
                .flatten();
            let resolved = match resolve_prelim_for_running(
                &image_source,
                &prelim_info,
                args.board.as_deref(),
                preferred_board,
                !args.dry_run,
            ) {
                Ok(r) => r,
                Err((code, msg)) => {
                    host.err(&format!("plisp: {msg}"));
                    return code;
                }
            };
            let mode_label = if safe_mode {
                "p'lisp safe mode"
            } else {
                "running p'lisp"
            };
            print_plan(
                host,
                &port.port_name,
                mode_label,
                &prelim_info,
                Some(&board),
                &resolved,
                true,
            );
            if args.dry_run {
                host.out("Dry run: nothing written.\n");
                return 0;
            }
            match host.ask("Re-bud this board?", yes) {
                Ok(true) => {}
                Ok(false) => {
                    host.out("Not budded.\n");
                    return 1;
                }
                Err(code) => return code,
            }

            let expected_serial = prelim_info.chip_id.clone();
            let bystanders =
                snapshot_bystander_ports(host, Some(&port.port_name), expected_serial.as_deref());
            let mut flasher = match enter_boot_mode_for_rebud(
                host,
                &port,
                &board,
                safe_mode,
                resolved.image.chip,
                expected_serial.as_deref(),
            ) {
                Ok(f) => f,
                Err(e) => {
                    host.err(&format!("plisp: {e}"));
                    return 1;
                }
            };
            let rom_info = match flasher.identify() {
                Ok(i) => i,
                Err(e) => {
                    host.err(&format!("plisp: {e}"));
                    return 1;
                }
            };
            if let Err(e) = check_chip_for_bud(&resolved.image, &rom_info) {
                host.err(&format!(
                    "plisp: image check failed after boot-mode entry: {e}"
                ));
                return 1;
            }
            if let Err(e) = flash_image(
                host,
                flasher.as_mut(),
                &resolved.image,
                WriteMode::PartsOnly,
            ) {
                host.err(&format!("plisp: flash failed: {e}"));
                return 1;
            }
            drop(flasher);
            let final_serial = rom_info
                .chip_id
                .or(expected_serial)
                .map(|s| normalize_board_serial(&s));
            let explicit_port =
                matches!(port.kind, EspPortKind::GenericBridge | EspPortKind::Other)
                    .then_some(port.port_name.as_str());
            if let Err(e) = handover_after_write(
                host,
                final_serial.as_deref(),
                explicit_port,
                &bystanders,
                &resolved,
                args.name.as_deref(),
            ) {
                host.err(&format!("plisp: {e}"));
                return 1;
            }
            0
        }
    }
}

// ---------------------------------------------------------------------------
// Comprehensive unit tests (fakes + TCP nREPL doubles)
// ---------------------------------------------------------------------------

// The tests read the signed firmware fixtures, which the public export leaves out (see build.rs).
#[cfg(all(test, has_bud_fixtures))]
mod tests {
    use super::*;
    use crate::boards::Link;
    use plisp_bud::esp_image::{ESP_CHIP_ID_ESP32S3, ESP_IMAGE_MAGIC, ESP_NVS_OFFSET};
    use plisp_bud::fakes::{FakeDrive, FakeEspRom, FakePicoboot};
    use plisp_bud::minisign::parse_public_key;
    use plisp_bud::types::{
        PID_ESP_USB_SERIAL_JTAG, PID_PLISP_BOARD, PID_RP2350_BOOT, VID_ESPRESSIF, VID_PLISP,
        VID_RASPBERRY_PI,
    };
    use plisp_nrepl::{
        Auth, Completion, Config, EvalHost, EvalOutcome, Evaluator, FileInfo, Incoming, NoAudit,
        PeerId, Server, SessionError, Stop, Transport, TransportError,
    };
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    fn fixtures_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/test/fixtures/firmware")
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).unwrap();
        for entry in fs::read_dir(src).unwrap().flatten() {
            let ty = entry.file_type().unwrap();
            let to = dst.join(entry.file_name());
            if ty.is_dir() {
                copy_dir_recursive(&entry.path(), &to);
            } else {
                fs::copy(entry.path(), &to).unwrap();
            }
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let d =
            std::env::temp_dir().join(format!("plisp-bud-cmd-{label}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn test_public_key() -> PublicKey {
        let txt = fs::read_to_string(fixtures_dir().join("test-key.pub")).unwrap();
        parse_public_key(&txt).unwrap()
    }

    /// Minimal fake nREPL server that speaks bencode over TCP, supporting `describe` with
    /// `versions.board.version-string` (TB-24-F6), `fw-boot` (`trial: 1`), `(board/bootloader!)`,
    /// `(board/name! ...)`, and `(board/info)`.
    #[derive(Clone)]
    struct MockBoardState {
        name: String,
        id: String,
        board: String,
        firmware: String,
        is_recovery: bool,
        bootloader_called: bool,
        fw_boot_trials: Vec<i64>,
        describe_count: usize,
    }

    struct MockBoardEval(Arc<Mutex<MockBoardState>>);

    impl Evaluator for MockBoardEval {
        type Session = ();
        fn open_session(&mut self) -> Result<(), SessionError> {
            Ok(())
        }
        fn clone_session(&mut self, _: &()) -> Result<(), SessionError> {
            Ok(())
        }
        fn eval(
            &mut self,
            _: &mut (),
            code: &str,
            _: Option<&str>,
            _: Option<&FileInfo<'_>>,
            _: &mut dyn EvalHost,
        ) -> EvalOutcome {
            let mut st = self.0.lock().unwrap();
            let done = |v: String| EvalOutcome {
                values: vec![v],
                ns: "user".into(),
                stop: Stop::Done,
            };
            match code {
                "(board/info)" => {
                    let chip = if st.board.contains("rp2350") || st.board.starts_with("pico2") {
                        "rp2350"
                    } else if st.board.contains("rp2040") || st.board.starts_with("pico") {
                        "rp2040"
                    } else if st.board.starts_with("esp32c3") {
                        "esp32c3"
                    } else {
                        "esp32s3"
                    };
                    done(format!(
                        r#"{{:name "{}", :id "{}", :chip "{chip}", :chip-rev "0.2", :board "{}", :firmware "{}", :slot "ota_0"}}"#,
                        st.name, st.id, st.board, st.firmware
                    ))
                }
                "(board/bootloader!)" if st.firmware == "bootloader-error" => EvalOutcome {
                    values: vec![],
                    ns: "user".into(),
                    stop: Stop::Error("boom".into()),
                },
                "(board/bootloader!)" => {
                    st.bootloader_called = true;
                    done("nil".into())
                }
                c if c.starts_with("(board/name! \"") => {
                    st.name = c[14..c.len() - 2].to_string();
                    done(format!("\"{}\"", st.name))
                }
                _ => EvalOutcome {
                    values: vec![],
                    ns: "user".into(),
                    stop: Stop::Error("unknown form".into()),
                },
            }
        }
        fn completions(&mut self, _: &(), _: &str, _: Option<&str>) -> Vec<Completion> {
            vec![]
        }
        fn lookup(&mut self, _: &(), _: &str, _: Option<&str>) -> Option<Vec<(String, String)>> {
            None
        }
        fn versions(&self) -> Vec<(String, String)> {
            let st = self.0.lock().unwrap();
            vec![
                ("plisp".into(), st.firmware.clone()),
                ("board".into(), st.board.clone()),
            ]
        }
    }

    struct TcpTransport {
        s: TcpStream,
        buf: Vec<u8>,
        closed: bool,
    }

    impl Transport for TcpTransport {
        fn recv(&mut self, _: u32) -> Option<Incoming> {
            loop {
                if let Ok(Some(n)) = boards::frame_len(&self.buf) {
                    let bytes = self.buf.drain(..n).collect();
                    return Some(Incoming {
                        peer: PeerId("p".into()),
                        bytes,
                    });
                }
                let mut c = [0u8; 4096];
                match self.s.read(&mut c) {
                    Ok(0) => {
                        self.closed = true;
                        return None;
                    }
                    Ok(n) => self.buf.extend_from_slice(&c[..n]),
                    Err(_) => return None,
                }
            }
        }
        fn poll_interrupt(&mut self) -> Option<Incoming> {
            None
        }
        fn send(&mut self, _: &PeerId, b: &[u8]) -> Result<(), TransportError> {
            self.s.write_all(b).map_err(|_| TransportError::Gone)
        }
        fn is_closed(&self) -> bool {
            self.closed
        }
        fn is_loopback(&self, _: &PeerId) -> bool {
            true
        }
    }

    /// Spawn a single-connection mock nREPL server. When `is_recovery == true`, handles
    /// `describe` (advertising `fw-boot`) and `fw-boot` directly; otherwise runs `plisp-nrepl`.
    fn spawn_mock_nrepl(state: Arc<Mutex<MockBoardState>>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = listener.accept() else {
                return;
            };
            let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
            let is_rec = state.lock().unwrap().is_recovery;
            if is_rec {
                // Recovery speaks bencode `describe` (with `fw-boot` op) and `fw-boot`.
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if let Ok(Some(n)) = boards::frame_len(&buf) {
                        let bytes: Vec<u8> = buf.drain(..n).collect();
                        let Ok(req) = plisp_nrepl::bencode::decode_lenient(&bytes) else {
                            continue;
                        };
                        let id = plisp_nrepl::bencode::text(&req, "id")
                            .unwrap_or("1")
                            .to_string();
                        let op = plisp_nrepl::bencode::text(&req, "op")
                            .unwrap_or("")
                            .to_string();
                        let mut reply = Dict::new();
                        reply.insert(b"id".to_vec(), Value::Bytes(id.into_bytes()));
                        reply.insert(
                            b"status".to_vec(),
                            Value::List(vec![Value::Bytes(b"done".to_vec())]),
                        );
                        if op == "describe" {
                            state.lock().unwrap().describe_count += 1;
                            let mut ops = Dict::new();
                            ops.insert(b"describe".to_vec(), Value::Dict(Dict::new()));
                            ops.insert(b"fw-boot".to_vec(), Value::Dict(Dict::new()));
                            reply.insert(b"ops".to_vec(), Value::Dict(ops));
                            let mut bver = Dict::new();
                            bver.insert(
                                b"version-string".to_vec(),
                                Value::Bytes(state.lock().unwrap().board.as_bytes().to_vec()),
                            );
                            let mut versions = Dict::new();
                            versions.insert(b"board".to_vec(), Value::Dict(bver));
                            reply.insert(b"versions".to_vec(), Value::Dict(versions));
                        } else if op == "fw-boot" {
                            let trial = plisp_nrepl::bencode::int(&req, "trial").unwrap_or(0);
                            state.lock().unwrap().fw_boot_trials.push(trial);
                        }
                        let _ = s.write_all(&plisp_nrepl::bencode::encode(&reply));
                        let _ = s.flush();
                        if op == "fw-boot" {
                            break;
                        }
                        continue;
                    }
                    match s.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        Err(_) => {}
                    }
                }
            } else {
                let mut srv =
                    Server::new(Config::new(Auth::Loopback), MockBoardEval(state), NoAudit);
                srv.enable([7; 16]);
                let mut t = TcpTransport {
                    s,
                    buf: vec![],
                    closed: false,
                };
                let t0 = Instant::now();
                srv.serve(&mut t, &mut || t0.elapsed().as_millis() as u64);
            }
        });
        port
    }

    struct SharedFlasher<F>(Arc<Mutex<F>>);

    impl<F: Flasher> Flasher for SharedFlasher<F> {
        fn family(&self) -> Family {
            self.0.lock().unwrap().family()
        }
        fn identify(&mut self) -> Result<ChipInfo, BudError> {
            self.0.lock().unwrap().identify()
        }
        fn write(
            &mut self,
            img: &VerifiedImage,
            mode: WriteMode,
            progress: &mut dyn FnMut(Progress),
        ) -> Result<(), BudError> {
            self.0.lock().unwrap().write(img, mode, progress)
        }
        fn verify(&mut self, img: &VerifiedImage) -> Result<(), BudError> {
            self.0.lock().unwrap().verify(img)
        }
        fn restart(&mut self) -> Result<(), BudError> {
            self.0.lock().unwrap().restart()
        }
    }

    struct MockHost {
        home: Option<PathBuf>,
        keys: Vec<PublicKey>,
        serial_polls: VecDeque<Vec<EspPortInfo>>,
        current_serial: Vec<EspPortInfo>,
        picoboot_devs: Vec<PicobootDeviceInfo>,
        drives: Vec<BootselDrive>,
        probed_boards: Vec<(String, Board)>,
        net_boards: Vec<Board>,
        esp_connect_results: VecDeque<Result<Box<dyn Flasher>, BudError>>,
        /// Every port `try_connect_esp_rom` was called with.
        esp_connect_attempts: Vec<String>,
        peek_status: BootLogStatus,
        picoboot_flasher: Option<Box<dyn Flasher>>,
        drive_flasher: Option<Box<dyn Flasher>>,
        jtag_reset_flasher: Option<Box<dyn Flasher>>,
        jtag_reset_called: bool,
        nrepl_queue: VecDeque<Arc<Mutex<MockBoardState>>>,
        connected_ports: Vec<String>,
        probe_calls: std::cell::Cell<usize>,
        ask_result: Result<bool, i32>,
        ask_calls: usize,
        stdout: String,
        stderr: String,
        now_offset: Duration,
        base_instant: Instant,
    }

    impl MockHost {
        fn new() -> Self {
            Self {
                home: None,
                keys: vec![test_public_key()],
                serial_polls: VecDeque::new(),
                current_serial: Vec::new(),
                picoboot_devs: Vec::new(),
                drives: Vec::new(),
                probed_boards: Vec::new(),
                net_boards: Vec::new(),
                esp_connect_results: VecDeque::new(),
                esp_connect_attempts: Vec::new(),
                peek_status: BootLogStatus::Unknown,
                picoboot_flasher: None,
                drive_flasher: None,
                jtag_reset_flasher: None,
                jtag_reset_called: false,
                nrepl_queue: VecDeque::new(),
                connected_ports: Vec::new(),
                probe_calls: std::cell::Cell::new(0),
                ask_result: Ok(true),
                ask_calls: 0,
                stdout: String::new(),
                stderr: String::new(),
                now_offset: Duration::ZERO,
                base_instant: Instant::now(),
            }
        }
    }

    impl BudHost for MockHost {
        fn home_dir(&self) -> Option<PathBuf> {
            self.home.clone()
        }
        fn release_keys(&self) -> Vec<PublicKey> {
            self.keys.clone()
        }
        fn list_serial_ports(&self) -> Result<Vec<EspPortInfo>, BudError> {
            Ok(self.current_serial.clone())
        }
        fn discover_picoboot(&self) -> Result<Vec<PicobootDeviceInfo>, BudError> {
            Ok(self.picoboot_devs.clone())
        }
        fn discover_drives(&self) -> Vec<BootselDrive> {
            self.drives.clone()
        }
        fn inspect_drive(&self, path: &Path) -> Result<BootselDrive, BudError> {
            self.drives
                .iter()
                .find(|d| d.path == path)
                .cloned()
                .ok_or_else(|| BudError::new(BudErrorCode::NotBootsel, "not bootsel"))
        }
        fn probe_usb_board(&self, port: &str, maker: &'static str) -> Board {
            self.probe_calls.set(self.probe_calls.get() + 1);
            if let Some((_, b)) = self.probed_boards.iter().find(|(p, _)| p == port) {
                return b.clone();
            }
            Board {
                name: "?".into(),
                id: None,
                chip: None,
                board: Some(maker.into()),
                board_from: "usb id",
                firmware: None,
                link: Link::Usb { port: port.into() },
                state: "no answer".into(),
            }
        }
        fn net_boards(&self) -> Vec<Board> {
            self.net_boards.clone()
        }
        fn try_connect_esp_rom(&mut self, p: &EspPortInfo) -> Result<Box<dyn Flasher>, BudError> {
            self.esp_connect_attempts.push(p.port_name.clone());
            self.esp_connect_results
                .pop_front()
                .unwrap_or_else(|| Err(BudError::new(BudErrorCode::NotRom, "no sync")))
        }
        fn peek_esp_boot_log(&mut self, _: &str, _: Duration) -> Result<BootLogStatus, BudError> {
            Ok(self.peek_status)
        }
        fn open_picoboot(&mut self, _: &str) -> Result<Box<dyn Flasher>, BudError> {
            self.picoboot_flasher
                .take()
                .ok_or_else(|| BudError::new(BudErrorCode::NotBootsel, "no picoboot"))
        }
        fn open_drive(&mut self, _: BootselDrive) -> Result<Box<dyn Flasher>, BudError> {
            self.drive_flasher
                .take()
                .ok_or_else(|| BudError::new(BudErrorCode::NotBootsel, "no drive"))
        }
        fn usb_jtag_reset_into_rom(
            &mut self,
            _: &RebudSafeModeConsent,
            _: Duration,
        ) -> Result<Box<dyn Flasher>, BudError> {
            self.jtag_reset_called = true;
            self.jtag_reset_flasher
                .take()
                .ok_or_else(|| BudError::new(BudErrorCode::NotRom, "no jtag reset flasher"))
        }
        fn connect_nrepl_serial(&mut self, port_name: &str) -> Result<Client, String> {
            self.connected_ports.push(port_name.to_string());
            let st = self
                .nrepl_queue
                .pop_front()
                .ok_or_else(|| "no mock nrepl server queued".to_string())?;
            let tcp_port = spawn_mock_nrepl(st);
            let s = TcpStream::connect(("127.0.0.1", tcp_port)).map_err(|e| e.to_string())?;
            let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
            Ok(Client::new(Box::new(s), None))
        }
        fn ask(&mut self, question: &str, yes: bool) -> Result<bool, i32> {
            self.ask_calls += 1;
            if yes {
                return Ok(true);
            }
            if let Err(code) = self.ask_result {
                self.err(&format!(
                    "plisp: {question} Add --yes to answer yes with no terminal."
                ));
                return Err(code);
            }
            self.ask_result
        }
        fn out(&mut self, s: &str) {
            self.stdout.push_str(s);
        }
        fn err(&mut self, s: &str) {
            self.stderr.push_str(s);
            self.stderr.push('\n');
        }
        fn sleep(&mut self, d: Duration) {
            self.now_offset += d;
            if let Some(next) = self.serial_polls.pop_front() {
                self.current_serial = next;
            }
        }
        fn now(&self) -> Instant {
            self.base_instant + self.now_offset
        }
        fn interrupted(&self) -> bool {
            false
        }
    }

    fn esp_rom_port(name: &str, mac: &str) -> EspPortInfo {
        EspPortInfo::from_usb(
            name,
            VID_ESPRESSIF,
            PID_ESP_USB_SERIAL_JTAG,
            Some(mac.into()),
            Some("Espressif".into()),
            Some("USB JTAG/serial debug unit".into()),
        )
    }

    fn plisp_port(name: &str, serial: &str, product: &str) -> EspPortInfo {
        EspPortInfo::from_usb(
            name,
            VID_PLISP,
            PID_PLISP_BOARD,
            Some(serial.into()),
            Some("p'lisp".into()),
            Some(product.into()),
        )
    }

    fn setup_signed_cache(label: &str) -> PathBuf {
        let home = temp_dir(label);
        let fw = home.join("firmware");
        copy_dir_recursive(&fixtures_dir(), &fw);
        home
    }

    #[test]
    fn network_and_sim_targets_are_refused_exit_2() {
        for bad in [
            "10.0.0.31",
            "10.0.0.31:7888",
            "kitchen.local",
            "kitchen.local:7888",
            "wifi:kitchen",
            "tcp:10.0.0.5:7888",
            "http://10.0.0.5",
        ] {
            assert!(is_network_target(bad), "should detect network: {bad}");
        }
        for ok in [
            "/dev/ttyACM0",
            "COM4",
            "usb:1-4.2",
            "usb:1:5",
            "E:",
            "E:\\",
            "feather2",
        ] {
            assert!(!is_network_target(ok), "should allow cable: {ok}");
        }

        let mut host = MockHost::new();
        host.home = Some(setup_signed_cache("net-refuse"));
        assert_eq!(
            bud_with_host(&mut host, Some("sim"), true, &BudArgs::default()),
            2
        );
        assert_eq!(
            bud_with_host(&mut host, Some("kitchen.local"), true, &BudArgs::default()),
            2
        );
        assert_eq!(
            bud_with_host(&mut host, Some("10.0.0.31"), true, &BudArgs::default()),
            2
        );

        // mDNS board matched by name -> refused exit 2
        host.net_boards = vec![boards::net_board(
            "kitchen",
            "10.0.0.31".parse().unwrap(),
            7888,
            &|_| None,
        )];
        let code = bud_with_host(
            &mut host,
            Some("kitchen"),
            true,
            &BudArgs {
                wait_secs: Some(0),
                ..BudArgs::default()
            },
        );
        assert_eq!(code, 2, "stderr: {}", host.stderr);
        assert!(host.stderr.contains("USB cable only"));
    }

    #[test]
    fn generic_bridge_refused_without_explicit_port() {
        let mut host = MockHost::new();
        host.home = Some(setup_signed_cache("generic-bridge"));
        host.current_serial = vec![EspPortInfo::from_usb(
            "/dev/ttyUSB0",
            esp_rom::VID_WCH,
            esp_rom::PID_CH340,
            None,
            None,
            None,
        )];
        let code = bud_with_host(
            &mut host,
            None,
            true,
            &BudArgs {
                wait_secs: Some(0),
                ..BudArgs::default()
            },
        );
        assert_eq!(code, 2, "stderr: {}", host.stderr);
        assert!(host.stderr.contains("CH340") && host.stderr.contains("-s PORT"));
    }

    #[test]
    fn multiple_candidates_list_all_and_exit_2() {
        let mut host = MockHost::new();
        host.home = Some(setup_signed_cache("multi-cand"));
        host.current_serial = vec![
            esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8"),
            esp_rom_port("/dev/ttyACM1", "11:22:33:44:55:66"),
        ];
        host.esp_connect_results
            .push_back(Ok(Box::new(FakeEspRom::new())));
        host.esp_connect_results
            .push_back(Ok(Box::new(FakeEspRom::new())));

        let code = bud_with_host(&mut host, None, true, &BudArgs::default());
        assert_eq!(code, 2);
        assert!(host.stderr.contains("/dev/ttyACM0"));
        assert!(host.stderr.contains("/dev/ttyACM1"));
        assert!(host.stderr.contains("-s DEVICE"));
    }

    #[test]
    fn running_plisp_requires_rebud_and_confirms_before_bootloader() {
        let home = setup_signed_cache("rebud-consent");
        let running = Board {
            name: "feather2".into(),
            id: Some("70041dcd2ca8".into()),
            chip: Some("esp32s3 r0.2".into()),
            board: Some("esp32s3-feather".into()),
            board_from: "build",
            firmware: Some("0.1.3".into()),
            link: Link::Usb {
                port: "/dev/ttyACM0".into(),
            },
            state: "ready".into(),
        };

        // 1. Without --rebud: refused with exit 2.
        let mut host = MockHost::new();
        host.home = Some(home.clone());
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "70041dcd2ca8", "p'lisp")];
        host.probed_boards = vec![("/dev/ttyACM0".into(), running.clone())];
        let code = bud_with_host(
            &mut host,
            None,
            true,
            &BudArgs {
                wait_secs: Some(0),
                ..BudArgs::default()
            },
        );
        assert_eq!(code, 2);
        assert!(host.stderr.contains("--rebud"));

        // 2. With --rebud and --dry-run: prints plan, exits 0, never calls bootloader!
        let mut host = MockHost::new();
        host.home = Some(home.clone());
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "70041dcd2ca8", "p'lisp")];
        host.probed_boards = vec![("/dev/ttyACM0".into(), running.clone())];
        let code = bud_with_host(
            &mut host,
            None,
            false,
            &BudArgs {
                rebud: true,
                dry_run: true,
                wait_secs: Some(0),
                ..BudArgs::default()
            },
        );
        assert_eq!(code, 0, "stderr: {}", host.stderr);
        assert!(host.stdout.contains("This board runs p'lisp now"));
        assert!(host.stdout.contains("Dry run: nothing written."));
        assert_eq!(host.ask_calls, 0);

        // 3. With --rebud and non-terminal without --yes: exits 2 BEFORE calling bootloader!
        let mut host = MockHost::new();
        host.home = Some(home);
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "70041dcd2ca8", "p'lisp")];
        host.probed_boards = vec![("/dev/ttyACM0".into(), running)];
        host.ask_result = Err(2);
        let code = bud_with_host(
            &mut host,
            None,
            false,
            &BudArgs {
                rebud: true,
                wait_secs: Some(0),
                ..BudArgs::default()
            },
        );
        assert_eq!(code, 2);
        assert_eq!(host.ask_calls, 1);
    }

    #[test]
    fn e2e_blank_esp32s3_watch_mode_recovery_handover_and_naming() {
        let home = setup_signed_cache("e2e-blank-esp");
        let esp = Arc::new(Mutex::new(FakeEspRom::new().with_mac("70:04:1D:CD:2C:A8")));
        let rec_state = Arc::new(Mutex::new(MockBoardState {
            name: "elated-lemur".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: true,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));
        let main_state = Arc::new(Mutex::new(MockBoardState {
            name: "elated-lemur".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));

        let mut host = MockHost::new();
        host.home = Some(home.clone());
        // Poll 1: blank boot loop on 303a:1001 (misses SYNC, peek detects invalid header: 0xffffffff)
        host.current_serial = vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")];
        host.peek_status = BootLogStatus::BlankFlashLoop;
        host.esp_connect_results
            .push_back(Err(BudError::new(BudErrorCode::NotRom, "not in rom")));
        // Poll 2 (after 250ms sleep): user held BOOT+RESET -> connects!
        host.serial_polls
            .push_back(vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")]);
        host.esp_connect_results
            .push_back(Ok(Box::new(SharedFlasher(esp.clone()))));
        // After write: recovery appears on 1209:0001, then after fw-boot main appears!
        host.serial_polls.push_back(vec![plisp_port(
            "/dev/ttyACM1",
            "70041dcd2ca8",
            "p'lisp recovery",
        )]);
        host.serial_polls
            .push_back(vec![plisp_port("/dev/ttyACM1", "70041dcd2ca8", "p'lisp")]);
        host.nrepl_queue.push_back(rec_state.clone());
        host.nrepl_queue.push_back(main_state.clone());

        let code = bud_with_host(
            &mut host,
            None,
            true,
            &BudArgs {
                board: Some("esp32s3-feather".into()),
                name: Some("feather2".into()),
                wait_secs: Some(5),
                ..BudArgs::default()
            },
        );
        assert_eq!(
            code, 0,
            "stdout:\n{}\nstderr:\n{}",
            host.stdout, host.stderr
        );
        assert!(host.stderr.contains("invalid header: 0xffffffff"));
        assert!(
            host.stdout
                .contains("Everything on this board will be erased.")
        );
        assert!(
            host.stdout
                .contains("Budded: feather2  esp32s3-feather  p'lisp 0.0.1-test")
        );
        assert_eq!(rec_state.lock().unwrap().fw_boot_trials, vec![1]);
        assert_eq!(main_state.lock().unwrap().name, "feather2");
        assert_eq!(host.connected_ports, vec!["/dev/ttyACM1", "/dev/ttyACM1"]);
        assert_eq!(host.probe_calls.get(), 0);
        assert!(esp.lock().unwrap().ops.contains(&"erase_all".to_string()));
        assert_eq!(
            read_highest_serial(&home.join("firmware/highest-serial")).unwrap(),
            3
        );
    }

    #[test]
    fn e2e_rebud_safe_mode_preserves_nvs() {
        let home = setup_signed_cache("e2e-rebud-nvs");
        let mut fake_esp = FakeEspRom::new().with_mac("70:04:1D:CD:2C:A8");
        let nvs_start = ESP_NVS_OFFSET as usize;
        fake_esp.mem[nvs_start..nvs_start + 32].fill(0xA5);
        let esp = Arc::new(Mutex::new(fake_esp));

        let running = Board {
            name: "feather2".into(),
            id: Some("70041dcd2ca8".into()),
            chip: Some("esp32s3 r0.2".into()),
            board: Some("esp32s3-feather".into()),
            board_from: "build",
            firmware: Some("0.0.1-old".into()),
            link: Link::Usb {
                port: "/dev/ttyACM0".into(),
            },
            state: "ready".into(),
        };
        let running_nrepl = Arc::new(Mutex::new(MockBoardState {
            name: "feather2".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-old".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));
        let safe_mode_nrepl = Arc::new(Mutex::new(MockBoardState {
            name: "feather2".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-old".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));
        let post_main = Arc::new(Mutex::new(MockBoardState {
            name: "feather2".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));

        let mut host = MockHost::new();
        host.home = Some(home);
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "70041dcd2ca8", "p'lisp")];
        host.probed_boards = vec![("/dev/ttyACM0".into(), running)];
        // After (board/bootloader!), board appears in safe mode on 303a:1001, misses ROM SYNC,
        // answers describe, then usb_jtag_reset_into_rom returns our FakeEspRom!
        host.nrepl_queue.push_back(running_nrepl.clone());
        host.nrepl_queue.push_back(safe_mode_nrepl);
        host.nrepl_queue.push_back(post_main);
        // On first poll after bootloader!, still old port -> sleep advances to 303a:1001 safe mode!
        host.serial_polls
            .push_back(vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")]);
        host.esp_connect_results
            .push_back(Err(BudError::new(BudErrorCode::NotRom, "safe mode")));
        host.jtag_reset_flasher = Some(Box::new(SharedFlasher(esp.clone())));
        // Handover after write: board comes back directly in main!
        host.serial_polls
            .push_back(vec![plisp_port("/dev/ttyACM1", "70041dcd2ca8", "p'lisp")]);

        let code = bud_with_host(
            &mut host,
            Some("feather2"),
            true,
            &BudArgs {
                rebud: true,
                wait_secs: Some(5),
                ..BudArgs::default()
            },
        );
        assert_eq!(
            code, 0,
            "stdout:\n{}\nstderr:\n{}",
            host.stdout, host.stderr
        );
        assert!(running_nrepl.lock().unwrap().bootloader_called);
        assert!(host.jtag_reset_called);
        // NVS bytes MUST remain untouched on --rebud (WriteMode::PartsOnly)!
        assert!(
            esp.lock().unwrap().mem[nvs_start..nvs_start + 32]
                .iter()
                .all(|&b| b == 0xA5)
        );
        assert!(!esp.lock().unwrap().ops.contains(&"erase_all".to_string()));
        assert!(
            host.stdout
                .contains("Budded: feather2  esp32s3-feather  p'lisp 0.0.1-test")
        );
    }

    #[test]
    fn signed_cache_downgrade_guard_and_allow_downgrade() {
        let home = setup_signed_cache("downgrade-guard");
        // Seed highest-serial = 9 (higher than fixture index serial = 3)
        remember_highest_serial(&home.join("firmware/highest-serial"), 9).unwrap();

        let mut host = MockHost::new();
        host.home = Some(home.clone());
        let code = bud_with_host(&mut host, None, true, &BudArgs::default());
        assert_eq!(code, 1);
        assert!(host.stderr.contains("--allow-downgrade"));

        // With --allow-downgrade + --dry-run on FakePicoboot RP2350 -> succeeds with exit 0!
        let mut host2 = MockHost::new();
        host2.home = Some(home.clone());
        host2.picoboot_devs = vec![PicobootDeviceInfo {
            family: Family::Rp2350,
            vendor_id: VID_RASPBERRY_PI,
            product_id: PID_RP2350_BOOT,
            interface_number: 1,
            bus_id: "1".into(),
            port_chain: vec![4, 2],
            device_address: 5,
            usb_address: "usb:1-4.2".into(),
            serial_number: None,
            product_string: Some("RP2350".into()),
        }];
        host2.picoboot_flasher = Some(Box::new(FakePicoboot::new(Family::Rp2350)));
        let code2 = bud_with_host(
            &mut host2,
            None,
            true,
            &BudArgs {
                allow_downgrade: true,
                dry_run: true,
                ..BudArgs::default()
            },
        );
        assert_eq!(code2, 0, "stderr: {}", host2.stderr);
        assert!(host2.stdout.contains("usb:1-4.2") && host2.stdout.contains("pico2"));
        assert_eq!(
            read_highest_serial(&home.join("firmware/highest-serial")).unwrap(),
            9
        );
    }

    #[test]
    fn unsigned_uf2_bin_and_parts_dir_dry_run_and_rebud_guard() {
        // 1. Unsigned UF2 on FakeDrive RP2350
        let uf2_path = fixtures_dir().join("0.0.1-test/pico2.uf2");
        let mut host = MockHost::new();
        host.drives = vec![BootselDrive {
            path: PathBuf::from("/Volumes/RP2350"),
            info: rp_drive::parse_info_uf2("UF2 Bootloader v1.0\nBoard-ID: RP2350\n").unwrap(),
        }];
        host.drive_flasher = Some(Box::new(FakeDrive::new(Family::Rp2350)));
        let code = bud_with_host(
            &mut host,
            None,
            true,
            &BudArgs {
                image: Some(uf2_path.to_string_lossy().into_owned()),
                unsigned: true,
                dry_run: true,
                ..BudArgs::default()
            },
        );
        assert_eq!(code, 0, "stderr: {}", host.stderr);
        assert!(host.stdout.contains("UNSIGNED IMAGE"));
        assert!(host.stdout.contains("rp2350"));

        // 2. Unsigned merged .bin on FakeEspRom: works for fresh bud, refused for --rebud if > nvs
        let bin_dir = temp_dir("unsigned-bin");
        let mut big_bin = vec![0xFFu8; 0xA000];
        big_bin[0] = ESP_IMAGE_MAGIC;
        big_bin[1] = 2;
        big_bin[12..14].copy_from_slice(&ESP_CHIP_ID_ESP32S3.to_le_bytes());
        let bin_path = bin_dir.join("esp32s3-dev.bin");
        fs::write(&bin_path, &big_bin).unwrap();

        let mut host_bin = MockHost::new();
        host_bin.current_serial = vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")];
        host_bin
            .esp_connect_results
            .push_back(Ok(Box::new(FakeEspRom::new())));
        assert_eq!(
            bud_with_host(
                &mut host_bin,
                None,
                true,
                &BudArgs {
                    image: Some(bin_path.to_string_lossy().into_owned()),
                    unsigned: true,
                    dry_run: true,
                    ..BudArgs::default()
                },
            ),
            0
        );

        let mut host_rebud_bin = MockHost::new();
        host_rebud_bin.current_serial = vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")];
        host_rebud_bin
            .esp_connect_results
            .push_back(Ok(Box::new(FakeEspRom::new())));
        assert_eq!(
            bud_with_host(
                &mut host_rebud_bin,
                None,
                true,
                &BudArgs {
                    image: Some(bin_path.to_string_lossy().into_owned()),
                    unsigned: true,
                    rebud: true,
                    dry_run: true,
                    ..BudArgs::default()
                },
            ),
            1
        );
        assert!(host_rebud_bin.stderr.contains("overwrites nvs"));

        // 3. Unsigned TB-24 `parts.json` directory
        let parts_dir = temp_dir("parts-dir");
        let part_data = &big_bin[..64];
        let hash = plisp_bud::manifest::sha256_hex(part_data);
        fs::write(parts_dir.join("bootloader.bin"), part_data).unwrap();
        fs::write(
            parts_dir.join("parts.json"),
            format!(
                r#"{{"board":"esp32s3-feather","chip":"esp32s3","parts":[{{"file":"bootloader.bin","offset":"0x0","size":64,"sha256":"{hash}"}}]}}"#
            ),
        )
        .unwrap();

        let mut host_parts = MockHost::new();
        host_parts.current_serial = vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")];
        host_parts
            .esp_connect_results
            .push_back(Ok(Box::new(FakeEspRom::new())));
        let code_parts = bud_with_host(
            &mut host_parts,
            None,
            true,
            &BudArgs {
                image: Some(parts_dir.to_string_lossy().into_owned()),
                unsigned: true,
                dry_run: true,
                ..BudArgs::default()
            },
        );
        assert_eq!(code_parts, 0, "stderr: {}", host_parts.stderr);
        assert!(
            host_parts.stdout.contains("esp32s3-feather") && host_parts.stdout.contains("1 parts")
        );
    }

    #[test]
    fn generic_bridge_allowed_when_explicitly_named_and_cp2102_refused_by_default() {
        let home = setup_signed_cache("cp2102-consent");
        let cp2102 = EspPortInfo::from_usb(
            "/dev/ttyUSB0",
            esp_rom::VID_SILABS,
            esp_rom::PID_CP2102,
            None,
            None,
            None,
        );

        // Without `-s`, CP2102 is refused with exit 2.
        let mut host = MockHost::new();
        host.home = Some(home.clone());
        host.current_serial = vec![cp2102.clone()];
        assert_eq!(
            bud_with_host(
                &mut host,
                None,
                true,
                &BudArgs {
                    wait_secs: Some(0),
                    ..BudArgs::default()
                },
            ),
            2
        );
        assert!(host.stderr.contains("CP2102"));

        // With explicit `-s /dev/ttyUSB0`, it IS opened and plans cleanly.
        let mut host2 = MockHost::new();
        host2.home = Some(home);
        host2.current_serial = vec![cp2102];
        host2
            .esp_connect_results
            .push_back(Ok(Box::new(FakeEspRom::new())));
        assert_eq!(
            bud_with_host(
                &mut host2,
                Some("/dev/ttyUSB0"),
                true,
                &BudArgs {
                    dry_run: true,
                    ..BudArgs::default()
                },
            ),
            0,
            "stderr: {}",
            host2.stderr
        );
        assert!(host2.stdout.contains("/dev/ttyUSB0"));
    }

    fn running_feather(firmware: &str) -> (Board, Arc<Mutex<MockBoardState>>) {
        let board = Board {
            name: "feather2".into(),
            id: Some("70041dcd2ca8".into()),
            chip: Some("esp32s3 r0.2".into()),
            board: Some("esp32s3-feather".into()),
            board_from: "build",
            firmware: Some("0.0.1-old".into()),
            link: Link::Usb {
                port: "/dev/ttyACM0".into(),
            },
            state: "ready".into(),
        };
        let nrepl = Arc::new(Mutex::new(MockBoardState {
            name: "feather2".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: firmware.into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));
        (board, nrepl)
    }

    #[test]
    fn rebud_never_flashes_a_bystander_in_rom_mode_without_a_serial() {
        let home = setup_signed_cache("rebud-bystander");
        let (board, nrepl) = running_feather("0.0.1-old");
        let mut host = MockHost::new();
        host.home = Some(home);
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "70041dcd2ca8", "p'lisp")];
        host.probed_boards = vec![("/dev/ttyACM0".into(), board)];
        host.nrepl_queue.push_back(nrepl);
        // After the reboot request only a different board shows up in ROM mode, with no serial.
        let bystander = EspPortInfo::from_usb(
            "/dev/ttyACM7",
            VID_ESPRESSIF,
            PID_ESP_USB_SERIAL_JTAG,
            None,
            Some("Espressif".into()),
            Some("USB JTAG/serial debug unit".into()),
        );
        host.serial_polls.push_back(vec![bystander]);
        let code = bud_with_host(
            &mut host,
            Some("feather2"),
            true,
            &BudArgs {
                rebud: true,
                wait_secs: Some(5),
                ..BudArgs::default()
            },
        );
        assert_ne!(code, 0, "stdout:\n{}", host.stdout);
        assert!(
            !host
                .esp_connect_attempts
                .iter()
                .any(|p| p == "/dev/ttyACM7"),
            "no connection may be attempted to the bystander: {:?}",
            host.esp_connect_attempts
        );
    }

    #[test]
    fn rebud_reports_a_failed_bootloader_call() {
        let home = setup_signed_cache("rebud-bootloader-error");
        let (board, nrepl) = running_feather("bootloader-error");
        let mut host = MockHost::new();
        host.home = Some(home);
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "70041dcd2ca8", "p'lisp")];
        host.probed_boards = vec![("/dev/ttyACM0".into(), board)];
        host.nrepl_queue.push_back(nrepl);
        let code = bud_with_host(
            &mut host,
            Some("feather2"),
            true,
            &BudArgs {
                rebud: true,
                wait_secs: Some(5),
                ..BudArgs::default()
            },
        );
        assert_ne!(code, 0);
        assert!(
            host.stderr.contains("(board/bootloader!) failed: boom"),
            "stderr:\n{}",
            host.stderr
        );
    }

    #[test]
    fn e2e_rp2350_picoboot_full_write_verify_restart_and_handover() {
        let home = setup_signed_cache("e2e-rp2350-picoboot");
        let floor_file = home.join("firmware/highest-serial");
        let pico = Arc::new(Mutex::new(FakePicoboot::new(Family::Rp2350)));
        let post_board = Arc::new(Mutex::new(MockBoardState {
            name: "calm-otter".into(),
            id: "20240000deadbeef".into(),
            board: "pico2".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));

        let mut host = MockHost::new();
        host.home = Some(home);
        host.picoboot_devs = vec![PicobootDeviceInfo {
            family: Family::Rp2350,
            vendor_id: VID_RASPBERRY_PI,
            product_id: PID_RP2350_BOOT,
            interface_number: 1,
            bus_id: "1".into(),
            port_chain: vec![2],
            device_address: 4,
            usb_address: "usb:1-2".into(),
            serial_number: None,
            product_string: Some("RP2350".into()),
        }];
        host.picoboot_flasher = Some(Box::new(SharedFlasher(pico.clone())));
        // Board comes back on USB serial as p'lisp after reboot.
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "20240000deadbeef", "p'lisp")];
        host.nrepl_queue.push_back(post_board);

        let code = bud_with_host(&mut host, None, true, &BudArgs::default());
        assert_eq!(
            code, 0,
            "stdout:\n{}\nstderr:\n{}",
            host.stdout, host.stderr
        );
        assert!(!pico.lock().unwrap().in_bootsel);
        assert!(pico.lock().unwrap().ops.contains(&"verify".to_string()));
        assert!(pico.lock().unwrap().ops.contains(&"restart".to_string()));
        assert!(
            host.stdout
                .contains("Budded: calm-otter  pico2  p'lisp 0.0.1-test")
        );
        // The anti-downgrade floor is raised to the signed index serial (3) after a good flash.
        assert_eq!(read_highest_serial(&floor_file).unwrap(), 3);
        assert!(!host.stderr.contains("could not record release serial"));
    }

    fn rp2350_host_for_serial_tests(home: PathBuf) -> MockHost {
        let post_board = Arc::new(Mutex::new(MockBoardState {
            name: "calm-otter".into(),
            id: "20240000deadbeef".into(),
            board: "pico2".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));
        let mut host = MockHost::new();
        host.home = Some(home);
        host.picoboot_devs = vec![PicobootDeviceInfo {
            family: Family::Rp2350,
            vendor_id: VID_RASPBERRY_PI,
            product_id: PID_RP2350_BOOT,
            interface_number: 1,
            bus_id: "1".into(),
            port_chain: vec![2],
            device_address: 4,
            usb_address: "usb:1-2".into(),
            serial_number: None,
            product_string: Some("RP2350".into()),
        }];
        host.picoboot_flasher = Some(Box::new(SharedFlasher(Arc::new(Mutex::new(
            FakePicoboot::new(Family::Rp2350),
        )))));
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "20240000deadbeef", "p'lisp")];
        host.nrepl_queue.push_back(post_board);
        host
    }

    #[test]
    fn failed_serial_floor_write_is_a_visible_warning() {
        let home = setup_signed_cache("serial-floor-write-fails");
        // A directory where the temp file must go makes the floor write fail, but not the read.
        fs::create_dir_all(home.join("firmware/highest-serial.tmp")).unwrap();
        let mut host = rp2350_host_for_serial_tests(home);
        let code = bud_with_host(&mut host, None, true, &BudArgs::default());
        assert_eq!(code, 0, "stderr:\n{}", host.stderr);
        assert!(
            host.stderr.contains("could not record release serial 3"),
            "stderr:\n{}",
            host.stderr
        );
        assert!(host.stderr.contains("Downgrade protection is not updated"));
    }

    #[test]
    fn failed_flash_does_not_raise_the_serial_floor() {
        let home = setup_signed_cache("serial-floor-failed-flash");
        let floor_file = home.join("firmware/highest-serial");
        let mut host = rp2350_host_for_serial_tests(home);
        let mut tiny = FakePicoboot::new(Family::Rp2350);
        tiny.flash_bytes = 4096; // far too small: the flash must fail
        host.picoboot_flasher = Some(Box::new(tiny));
        let code = bud_with_host(&mut host, None, true, &BudArgs::default());
        assert_ne!(code, 0);
        assert_eq!(read_highest_serial(&floor_file).unwrap(), 0);
    }

    #[test]
    fn declined_prompt_returns_1_without_flashing() {
        let home = setup_signed_cache("declined-prompt");
        let floor_file = home.join("firmware/highest-serial");
        let esp = Arc::new(Mutex::new(FakeEspRom::new()));
        let mut host = MockHost::new();
        host.home = Some(home);
        host.current_serial = vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")];
        host.esp_connect_results
            .push_back(Ok(Box::new(SharedFlasher(esp.clone()))));
        host.ask_result = Ok(false);

        let code = bud_with_host(&mut host, None, false, &BudArgs::default());
        assert_eq!(code, 1);
        assert!(host.stdout.contains("Not budded."));
        assert!(esp.lock().unwrap().written.is_empty());
        // Declining must not raise the anti-downgrade floor.
        assert_eq!(read_highest_serial(&floor_file).unwrap(), 0);
    }

    #[test]
    fn multi_board_rp_handover_ignores_bystander_feather() {
        let home = setup_signed_cache("multi-board-rp-bystander");
        let pico = Arc::new(Mutex::new(FakePicoboot::new(Family::Rp2350)));
        let bystander_feather = Arc::new(Mutex::new(MockBoardState {
            name: "bystander-feather".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));
        let post_rp = Arc::new(Mutex::new(MockBoardState {
            name: "calm-otter".into(),
            id: "20240000deadbeef".into(),
            board: "pico2".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));

        let mut host = MockHost::new();
        host.home = Some(home);
        host.picoboot_devs = vec![PicobootDeviceInfo {
            family: Family::Rp2350,
            vendor_id: VID_RASPBERRY_PI,
            product_id: PID_RP2350_BOOT,
            interface_number: 1,
            bus_id: "1".into(),
            port_chain: vec![2],
            device_address: 4,
            usb_address: "usb:1-2".into(),
            serial_number: None,
            product_string: Some("RP2350".into()),
        }];
        host.picoboot_flasher = Some(Box::new(SharedFlasher(pico)));
        // Bystander Feather is ALREADY on /dev/ttyACM0 before flashing.
        host.current_serial = vec![plisp_port("/dev/ttyACM0", "70041dcd2ca8", "p'lisp")];
        // After the 300ms post-flash sleep, the RP2350 enumerates on /dev/ttyACM1.
        host.serial_polls.push_back(vec![
            plisp_port("/dev/ttyACM0", "70041dcd2ca8", "p'lisp"),
            plisp_port("/dev/ttyACM1", "20240000deadbeef", "p'lisp"),
        ]);
        host.nrepl_queue.push_back(post_rp.clone());

        let code = bud_with_host(
            &mut host,
            None,
            true,
            &BudArgs {
                name: Some("my-pico2".into()),
                ..BudArgs::default()
            },
        );
        assert_eq!(
            code, 0,
            "stdout:\n{}\nstderr:\n{}",
            host.stdout, host.stderr
        );
        // Bystander Feather must NEVER be connected to or renamed.
        assert_eq!(host.connected_ports, vec!["/dev/ttyACM1"]);
        assert_eq!(bystander_feather.lock().unwrap().name, "bystander-feather");
        assert_eq!(post_rp.lock().unwrap().name, "my-pico2");
    }

    #[test]
    fn watch_mode_skips_probe_after_blank_flash_loop() {
        let home = setup_signed_cache("watch-skip-probe");
        let esp = Arc::new(Mutex::new(FakeEspRom::new().with_mac("70:04:1D:CD:2C:A8")));
        let main_state = Arc::new(Mutex::new(MockBoardState {
            name: "elated-lemur".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));

        let mut host = MockHost::new();
        host.home = Some(home);
        host.current_serial = vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")];
        host.peek_status = BootLogStatus::BlankFlashLoop;
        // 3 polls before BOOT+RESET is held: must NOT call probe_usb_board on any poll.
        host.esp_connect_results
            .push_back(Err(BudError::new(BudErrorCode::NotRom, "not in rom")));
        host.esp_connect_results
            .push_back(Err(BudError::new(BudErrorCode::NotRom, "not in rom")));
        host.esp_connect_results
            .push_back(Err(BudError::new(BudErrorCode::NotRom, "not in rom")));
        host.esp_connect_results
            .push_back(Ok(Box::new(SharedFlasher(esp))));
        host.serial_polls
            .push_back(vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")]);
        host.serial_polls
            .push_back(vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")]);
        host.serial_polls
            .push_back(vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")]);
        host.serial_polls
            .push_back(vec![plisp_port("/dev/ttyACM1", "70041dcd2ca8", "p'lisp")]);
        host.nrepl_queue.push_back(main_state);

        let code = bud_with_host(
            &mut host,
            None,
            true,
            &BudArgs {
                board: Some("esp32s3-feather".into()),
                wait_secs: Some(5),
                ..BudArgs::default()
            },
        );
        assert_eq!(
            code, 0,
            "stdout:\n{}\nstderr:\n{}",
            host.stdout, host.stderr
        );
        assert_eq!(host.probe_calls.get(), 0);
    }

    #[test]
    fn handover_waits_for_main_without_recovery_product_string() {
        let home = setup_signed_cache("handover-no-recovery-product");
        let esp = Arc::new(Mutex::new(FakeEspRom::new().with_mac("70:04:1D:CD:2C:A8")));
        let rec_state = Arc::new(Mutex::new(MockBoardState {
            name: "elated-lemur".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: true,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));
        let main_state = Arc::new(Mutex::new(MockBoardState {
            name: "elated-lemur".into(),
            id: "70041dcd2ca8".into(),
            board: "esp32s3-feather".into(),
            firmware: "0.0.1-test".into(),
            is_recovery: false,
            bootloader_called: false,
            fw_boot_trials: vec![],
            describe_count: 0,
        }));

        let mut host = MockHost::new();
        host.home = Some(home);
        host.current_serial = vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")];
        host.esp_connect_results
            .push_back(Ok(Box::new(SharedFlasher(esp))));
        // Port stays 303a:1001 with generic product string (no "recovery" substring),
        // and after fw-boot the first describe still sees recovery before main comes up!
        host.serial_polls
            .push_back(vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")]);
        host.serial_polls
            .push_back(vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")]);
        host.serial_polls
            .push_back(vec![esp_rom_port("/dev/ttyACM0", "70:04:1D:CD:2C:A8")]);
        host.nrepl_queue.push_back(rec_state.clone());
        host.nrepl_queue.push_back(rec_state.clone());
        host.nrepl_queue.push_back(main_state);

        let code = bud_with_host(
            &mut host,
            None,
            true,
            &BudArgs {
                board: Some("esp32s3-feather".into()),
                wait_secs: Some(5),
                ..BudArgs::default()
            },
        );
        assert_eq!(
            code, 0,
            "stdout:\n{}\nstderr:\n{}",
            host.stdout, host.stderr
        );
        assert_eq!(rec_state.lock().unwrap().fw_boot_trials, vec![1]);
        assert_eq!(
            host.connected_ports,
            vec!["/dev/ttyACM0", "/dev/ttyACM0", "/dev/ttyACM0"]
        );
    }
}
