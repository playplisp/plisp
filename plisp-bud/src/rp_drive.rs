//! RP2040/RP2350 BOOTSEL mass-storage `INFO_UF2.TXT` discovery and UF2 writer
//! (`docs/design/budding.md` §4.3, §6; CADR-0298).
//!
//! When an RP2040 or RP2350 is plugged in while holding BOOTSEL (or restarted via
//! `(board/boot-mode!)`), its ROM exposes a FAT mass-storage volume containing
//! `INFO_UF2.TXT`. Copying a validated UF2 image to `<drive>/plisp.uf2` flashes the
//! board; as soon as the final UF2 block lands, the boot ROM reboots out of USB
//! mass-storage mode, which frequently surfaces `NotFound`, `BrokenPipe`, or raw OS
//! `EIO`/`ENXIO`/`ENODEV` errors on `flush`/`sync`/`close`. This module tolerates those
//! expected reboot errors once the drive actually disappears, and treats `verify()` as a
//! documented no-op because the BOOTSEL drive cannot read back flash.

use std::boxed::Box;
use std::collections::BTreeSet;
use std::format;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::string::{String, ToString};
use std::thread;
use std::time::{Duration, Instant};
use std::vec;
use std::vec::Vec;

use crate::error::{BudError, BudErrorCode};
use crate::flasher::Flasher;
use crate::types::{ChipInfo, Family, Progress, ProgressStage, VerifiedImage, WriteMode};
use crate::uf2::{UF2_BLOCK_SIZE, check_uf2, refuse_counted_e10};

/// Metadata file exposed by RP2040/RP2350 BOOTSEL mass-storage drives.
pub const INFO_UF2_FILENAME: &str = "INFO_UF2.TXT";
/// Lowercase fallback for Linux `vfat` mounts configured with `shortname=lower`.
const INFO_UF2_FILENAME_LOWER: &str = "info_uf2.txt";
/// Target filename written to the BOOTSEL drive root.
pub const UF2_TARGET_FILENAME: &str = "plisp.uf2";
/// Default streaming write chunk size (16 UF2 blocks = 8 KiB).
pub const DEFAULT_WRITE_CHUNK_SIZE: usize = 16 * UF2_BLOCK_SIZE;
/// Default time to wait for the BOOTSEL volume to unmount after writing the UF2.
pub const DEFAULT_VANISH_TIMEOUT: Duration = Duration::from_secs(10);
/// Default polling interval while waiting for the BOOTSEL volume to disappear.
pub const DEFAULT_VANISH_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Parsed fields from a BOOTSEL drive's `INFO_UF2.TXT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uf2DriveInfo {
    /// Silicon family parsed from `Board-ID:` (`RPI-RP2` -> `Rp2040`, `RP2350` -> `Rp2350`).
    pub family: Family,
    /// Raw `Board-ID:` value (e.g. `"RPI-RP2"`, `"RP2350"`).
    pub board_id: String,
    /// Raw `Model:` value, if present (e.g. `"Raspberry Pi RP2350"`).
    pub model: Option<String>,
    /// Bootloader header line, if present (e.g. `"UF2 Bootloader v1.0"`).
    pub bootloader: Option<String>,
}

impl Uf2DriveInfo {
    /// Convert `INFO_UF2.TXT` metadata into a [`ChipInfo`].
    ///
    /// Note that `INFO_UF2.TXT` reports neither flash capacity nor silicon ID/revision,
    /// so `chip_id`, `flash_bytes`, and `psram_bytes` are `None`.
    pub fn to_chip_info(&self) -> ChipInfo {
        ChipInfo {
            family: self.family,
            revision: String::new(),
            chip_id: None,
            mac: None,
            flash_bytes: None,
            psram_bytes: None,
        }
    }
}

/// One discovered RP2040/RP2350 BOOTSEL drive mount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootselDrive {
    /// Mount root directory containing `INFO_UF2.TXT`.
    pub path: PathBuf,
    /// Parsed `INFO_UF2.TXT` contents.
    pub info: Uf2DriveInfo,
}

impl BootselDrive {
    /// Silicon family of this BOOTSEL drive.
    pub const fn family(&self) -> Family {
        self.info.family
    }

    /// [`ChipInfo`] derived from `INFO_UF2.TXT`.
    pub fn chip_info(&self) -> ChipInfo {
        self.info.to_chip_info()
    }
}

/// Parse an `INFO_UF2.TXT` payload into [`Uf2DriveInfo`].
///
/// Recognizes `Board-ID: RPI-RP2` (and `RPI-RP2-*`) as [`Family::Rp2040`], and
/// `Board-ID: RP2350` (and `RP2350-*` / `RPI-RP2350*`) as [`Family::Rp2350`].
/// Missing or empty `Board-ID:` fails with [`BudErrorCode::NotBootsel`]; any other
/// `Board-ID:` (such as a non-RP UF2 bootloader) fails with [`BudErrorCode::WrongChip`].
pub fn parse_info_uf2(text: &str) -> Result<Uf2DriveInfo, BudError> {
    let trimmed_text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut bootloader: Option<String> = None;
    let mut model: Option<String> = None;
    let mut board_id: Option<String> = None;

    for raw_line in trimmed_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            let value = value.trim();
            if key.eq_ignore_ascii_case("board-id") {
                if !value.is_empty() {
                    board_id = Some(value.to_string());
                }
            } else if key.eq_ignore_ascii_case("model") && !value.is_empty() {
                model = Some(value.to_string());
            }
        } else if bootloader.is_none() {
            bootloader = Some(line.to_string());
        }
    }

    let board_id = board_id.ok_or_else(|| {
        BudError::new(
            BudErrorCode::NotBootsel,
            "INFO_UF2.TXT is missing a Board-ID line",
        )
    })?;

    let family = family_from_board_id(&board_id)?;
    Ok(Uf2DriveInfo {
        family,
        board_id,
        model,
        bootloader,
    })
}

fn family_from_board_id(board_id: &str) -> Result<Family, BudError> {
    let upper = board_id.trim().to_ascii_uppercase();
    if upper == "RPI-RP2" || upper.starts_with("RPI-RP2-") {
        Ok(Family::Rp2040)
    } else if upper == "RP2350"
        || upper.starts_with("RP2350-")
        || upper == "RPI-RP2350"
        || upper.starts_with("RPI-RP2350-")
    {
        Ok(Family::Rp2350)
    } else {
        Err(BudError::new(
            BudErrorCode::WrongChip,
            format!("unsupported UF2 Board-ID {board_id:?}"),
        ))
    }
}

fn find_info_uf2_path(dir: &Path) -> Option<PathBuf> {
    let upper = dir.join(INFO_UF2_FILENAME);
    if fs::metadata(&upper).map(|m| m.is_file()).unwrap_or(false) {
        return Some(upper);
    }
    let lower = dir.join(INFO_UF2_FILENAME_LOWER);
    if fs::metadata(&lower).map(|m| m.is_file()).unwrap_or(false) {
        return Some(lower);
    }
    None
}

/// Inspect a single candidate mount path (such as `-s /media/me/RP2350` or `-s E:`)
/// for `INFO_UF2.TXT` and parse its RP silicon family.
pub fn inspect_drive(path: impl AsRef<Path>) -> Result<BootselDrive, BudError> {
    let root = path.as_ref();
    let Some(info_path) = find_info_uf2_path(root) else {
        return Err(BudError::new(
            BudErrorCode::NotBootsel,
            format!("no {INFO_UF2_FILENAME} in {}", root.display()),
        ));
    };
    let text = fs::read_to_string(&info_path).map_err(|e| {
        BudError::new(
            BudErrorCode::Io,
            format!("read {}: {e}", info_path.display()),
        )
    })?;
    let info = parse_info_uf2(&text)?;
    Ok(BootselDrive {
        path: root.to_path_buf(),
        info,
    })
}

/// Default platform mount-point roots scanned by [`discover_drives`].
///
/// - macOS: `/Volumes`
/// - Linux: `/media`, `/run/media`, `/mnt`
/// - Windows: drive letters `A:\` through `Z:\`
pub fn default_mount_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        vec![PathBuf::from("/Volumes")]
    }
    #[cfg(target_os = "linux")]
    {
        vec![
            PathBuf::from("/media"),
            PathBuf::from("/run/media"),
            PathBuf::from("/mnt"),
        ]
    }
    #[cfg(windows)]
    {
        ('A'..='Z')
            .map(|letter| PathBuf::from(format!("{letter}:\\")))
            .collect()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        vec![PathBuf::from("/mnt"), PathBuf::from("/media")]
    }
}

struct ScanRoot {
    path: PathBuf,
    min_depth: usize,
    max_depth: usize,
}

/// Scan default platform mount points for RP2040/RP2350 BOOTSEL drives.
///
/// Unreadable mount points and non-RP UF2 bootloaders are skipped silently; results are
/// deduplicated and sorted by path.
pub fn discover_drives() -> Vec<BootselDrive> {
    let specs: Vec<ScanRoot> = {
        #[cfg(target_os = "macos")]
        {
            vec![ScanRoot {
                path: PathBuf::from("/Volumes"),
                min_depth: 1,
                max_depth: 1,
            }]
        }
        #[cfg(target_os = "linux")]
        {
            vec![
                ScanRoot {
                    path: PathBuf::from("/media"),
                    min_depth: 1,
                    max_depth: 2,
                },
                ScanRoot {
                    path: PathBuf::from("/run/media"),
                    min_depth: 1,
                    max_depth: 2,
                },
                ScanRoot {
                    path: PathBuf::from("/mnt"),
                    min_depth: 0,
                    max_depth: 1,
                },
            ]
        }
        #[cfg(windows)]
        {
            default_mount_roots()
                .into_iter()
                .map(|path| ScanRoot {
                    path,
                    min_depth: 0,
                    max_depth: 0,
                })
                .collect()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            default_mount_roots()
                .into_iter()
                .map(|path| ScanRoot {
                    path,
                    min_depth: 0,
                    max_depth: 2,
                })
                .collect()
        }
    };
    scan_roots(&specs)
}

/// Scan explicit roots (such as `-s PATH` arguments or test mount trees) for RP2040/RP2350
/// BOOTSEL drives.
///
/// Each root is checked at depth 0 (`<root>/INFO_UF2.TXT`), depth 1 (`<root>/<vol>/INFO_UF2.TXT`),
/// and depth 2 (`<root>/<user>/<vol>/INFO_UF2.TXT`). Symlinks are not descended into.
pub fn discover_drives_in<P: AsRef<Path>>(roots: &[P]) -> Vec<BootselDrive> {
    let specs: Vec<ScanRoot> = roots
        .iter()
        .map(|r| ScanRoot {
            path: r.as_ref().to_path_buf(),
            min_depth: 0,
            max_depth: 2,
        })
        .collect();
    scan_roots(&specs)
}

fn scan_roots(specs: &[ScanRoot]) -> Vec<BootselDrive> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for spec in specs {
        scan_dir(
            &spec.path,
            0,
            spec.min_depth,
            spec.max_depth,
            &mut seen,
            &mut found,
        );
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

fn scan_dir(
    dir: &Path,
    depth: usize,
    min_depth: usize,
    max_depth: usize,
    seen: &mut BTreeSet<PathBuf>,
    out: &mut Vec<BootselDrive>,
) {
    if depth >= min_depth
        && let Ok(drive) = inspect_drive(dir)
    {
        let key = fs::canonicalize(&drive.path).unwrap_or_else(|_| drive.path.clone());
        if seen.insert(key) {
            out.push(drive);
        }
        // A directory that is itself a BOOTSEL volume does not contain nested volumes.
        return;
    }

    if depth >= max_depth {
        return;
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // Skip symlinks (e.g. macOS `/Volumes/Macintosh HD -> /`) and non-directories.
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        scan_dir(&entry.path(), depth + 1, min_depth, max_depth, seen, out);
    }
}

/// Returns `true` if `err` is an I/O error expected when an RP2040/RP2350 BOOTSEL USB
/// mass-storage drive disconnects mid-reboot after receiving the final UF2 block
/// (`docs/design/budding.md` §4.3).
pub fn is_expected_vanish_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
    ) {
        return true;
    }

    if let Some(code) = err.raw_os_error() {
        #[cfg(unix)]
        {
            // EIO (5), ENXIO (6: "Device not configured" on macOS/BSD),
            // ENODEV (19: "No such device"), EROFS (30: vfat remounts ro on disconnect),
            // ESHUTDOWN (58 on macOS/BSD, 108 on Linux).
            if matches!(code, 5 | 6 | 19 | 30 | 58 | 108) {
                return true;
            }
        }
        #[cfg(windows)]
        {
            // ERROR_BAD_UNIT (20), ERROR_NOT_READY (21), ERROR_GEN_FAILURE (31),
            // ERROR_DEV_NOT_EXIST (55), ERROR_NO_SUCH_DEVICE (433),
            // ERROR_DEVICE_NOT_CONNECTED (1167).
            if matches!(code, 20 | 21 | 31 | 55 | 433 | 1167) {
                return true;
            }
        }
    }

    false
}

/// Streaming writer abstraction for `<drive>/plisp.uf2` (allows testing vanish-on-close
/// errors deterministically without real USB hardware).
pub trait Uf2Writer {
    /// Write one chunk of UF2 bytes to the target file.
    fn write_chunk(&mut self, buf: &[u8]) -> io::Result<()>;

    /// Flush, sync, and close the target file.
    fn finish(&mut self) -> io::Result<()>;
}

/// Filesystem abstraction used by [`RpDriveFlasher`].
///
/// Production code uses [`OsDriveIo`]; tests may supply custom implementations to
/// simulate ROM reboot disconnects during `flush`/`sync`/`close`.
pub trait DriveIo {
    /// Read `INFO_UF2.TXT` from `drive_root`.
    fn read_info_uf2(&self, drive_root: &Path) -> io::Result<String>;

    /// Return `true` while the BOOTSEL mount is still present (`INFO_UF2.TXT` accessible).
    fn is_present(&self, drive_root: &Path) -> bool;

    /// Create or truncate the target UF2 file at `path`.
    fn create_uf2_writer(&self, path: &Path) -> io::Result<Box<dyn Uf2Writer>>;
}

/// Default OS filesystem implementation of [`DriveIo`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsDriveIo;

struct OsUf2Writer {
    file: Option<File>,
}

impl Uf2Writer for OsUf2Writer {
    fn write_chunk(&mut self, buf: &[u8]) -> io::Result<()> {
        let file = self.file.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "UF2 writer already closed")
        })?;
        file.write_all(buf)
    }

    fn finish(&mut self) -> io::Result<()> {
        let Some(mut file) = self.file.take() else {
            return Ok(());
        };
        file.flush()?;
        file.sync_all()?;
        drop(file);
        Ok(())
    }
}

impl DriveIo for OsDriveIo {
    fn read_info_uf2(&self, drive_root: &Path) -> io::Result<String> {
        let path = find_info_uf2_path(drive_root).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("no {INFO_UF2_FILENAME} in {}", drive_root.display()),
            )
        })?;
        fs::read_to_string(path)
    }

    fn is_present(&self, drive_root: &Path) -> bool {
        find_info_uf2_path(drive_root).is_some()
    }

    fn create_uf2_writer(&self, path: &Path) -> io::Result<Box<dyn Uf2Writer>> {
        let file = File::create(path)?;
        Ok(Box::new(OsUf2Writer { file: Some(file) }))
    }
}

/// [`Flasher`] implementation for RP2040/RP2350 BOOTSEL USB mass-storage drives.
pub struct RpDriveFlasher {
    root: PathBuf,
    info: Uf2DriveInfo,
    io: Box<dyn DriveIo>,
    chunk_size: usize,
    vanish_timeout: Duration,
    poll_interval: Duration,
    wait_for_vanish: bool,
    written: bool,
    vanished: bool,
}

impl RpDriveFlasher {
    /// Open a BOOTSEL drive at `path`, reading and validating `INFO_UF2.TXT`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, BudError> {
        Self::with_io(path, OsDriveIo)
    }

    /// Construct a flasher from a previously discovered [`BootselDrive`].
    pub fn from_drive(drive: BootselDrive) -> Self {
        Self {
            root: drive.path,
            info: drive.info,
            io: Box::new(OsDriveIo),
            chunk_size: DEFAULT_WRITE_CHUNK_SIZE,
            vanish_timeout: DEFAULT_VANISH_TIMEOUT,
            poll_interval: DEFAULT_VANISH_POLL_INTERVAL,
            wait_for_vanish: true,
            written: false,
            vanished: false,
        }
    }

    /// Open a BOOTSEL drive using a custom [`DriveIo`] implementation (for testing).
    pub fn with_io<I: DriveIo + 'static>(path: impl AsRef<Path>, io: I) -> Result<Self, BudError> {
        let root = path.as_ref().to_path_buf();
        let text = io.read_info_uf2(&root).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                BudError::new(
                    BudErrorCode::NotBootsel,
                    format!("no {INFO_UF2_FILENAME} in {}", root.display()),
                )
            } else {
                BudError::new(
                    BudErrorCode::Io,
                    format!("read {INFO_UF2_FILENAME} in {}: {e}", root.display()),
                )
            }
        })?;
        let info = parse_info_uf2(&text)?;
        Ok(Self {
            root,
            info,
            io: Box::new(io),
            chunk_size: DEFAULT_WRITE_CHUNK_SIZE,
            vanish_timeout: DEFAULT_VANISH_TIMEOUT,
            poll_interval: DEFAULT_VANISH_POLL_INTERVAL,
            wait_for_vanish: true,
            written: false,
            vanished: false,
        })
    }

    /// Override the maximum time to wait for the BOOTSEL mount to disappear after writing.
    pub fn with_vanish_timeout(mut self, timeout: Duration) -> Self {
        self.vanish_timeout = timeout;
        self
    }

    /// Override the polling interval while waiting for the BOOTSEL mount to disappear.
    pub fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval.max(Duration::from_millis(1));
        self
    }

    /// Control whether `write()` waits for the mount to disappear after writing `plisp.uf2`.
    ///
    /// Defaults to `true`. Setting `false` is intended for plain temp-directory tests where
    /// no real boot ROM unmounts the folder.
    pub fn with_wait_for_vanish(mut self, wait: bool) -> Self {
        self.wait_for_vanish = wait;
        self
    }

    /// Override the write chunk size (rounded down to a positive multiple of 512 bytes).
    pub fn with_chunk_size(mut self, chunk_size: usize) -> Self {
        let blocks = (chunk_size / UF2_BLOCK_SIZE).max(1);
        self.chunk_size = blocks * UF2_BLOCK_SIZE;
        self
    }

    /// Mount path of this BOOTSEL drive.
    pub fn path(&self) -> &Path {
        &self.root
    }

    /// Parsed `INFO_UF2.TXT` metadata for this drive.
    pub fn drive_info(&self) -> &Uf2DriveInfo {
        &self.info
    }

    /// Returns `true` once the BOOTSEL drive has been observed to vanish.
    pub fn has_vanished(&self) -> bool {
        self.vanished
    }

    fn wait_until_vanished(&self) -> bool {
        if !self.io.is_present(&self.root) {
            return true;
        }
        if self.vanish_timeout.is_zero() {
            return false;
        }
        let deadline = Instant::now() + self.vanish_timeout;
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            thread::sleep(self.poll_interval.min(remaining));
            if !self.io.is_present(&self.root) {
                return true;
            }
        }
        !self.io.is_present(&self.root)
    }
}

impl Flasher for RpDriveFlasher {
    fn family(&self) -> Family {
        self.info.family
    }

    fn identify(&mut self) -> Result<ChipInfo, BudError> {
        if self.vanished || !self.io.is_present(&self.root) {
            self.vanished = true;
            return Err(BudError::new(
                BudErrorCode::Gone,
                format!("BOOTSEL drive {} is no longer present", self.root.display()),
            ));
        }
        let text = self.io.read_info_uf2(&self.root).map_err(|e| {
            if !self.io.is_present(&self.root) || is_expected_vanish_error(&e) {
                self.vanished = true;
                BudError::new(
                    BudErrorCode::Gone,
                    format!("BOOTSEL drive {} disappeared: {e}", self.root.display()),
                )
            } else {
                BudError::new(
                    BudErrorCode::Io,
                    format!("read {INFO_UF2_FILENAME} in {}: {e}", self.root.display()),
                )
            }
        })?;
        let parsed = parse_info_uf2(&text)?;
        self.info = parsed;
        Ok(self.info.to_chip_info())
    }

    /// Validate `img` as a UF2 for this drive's silicon family, stream it to
    /// `<drive>/plisp.uf2` with progress updates, tolerate expected disconnect errors on
    /// close/sync when the ROM reboots (`docs/design/budding.md` §4.3), and wait for the
    /// mount to disappear.
    ///
    /// Note: BOOTSEL mass storage has no separate chip-erase command; both
    /// [`WriteMode::EraseAll`] and [`WriteMode::PartsOnly`] erase only the flash sectors
    /// targeted by the UF2 blocks.
    fn write(
        &mut self,
        img: &VerifiedImage,
        _mode: WriteMode,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        if self.vanished || !self.io.is_present(&self.root) {
            self.vanished = true;
            return Err(BudError::new(
                BudErrorCode::Gone,
                format!("BOOTSEL drive {} is no longer present", self.root.display()),
            ));
        }

        let Some(uf2) = img.uf2_bytes() else {
            return Err(BudError::new(
                BudErrorCode::BadImage,
                format!("BOOTSEL drive requires a UF2 image, got {}", img.kind()),
            ));
        };

        if img.chip != self.info.family {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!(
                    "{} is for {}, this drive is {}",
                    img.board, img.chip, self.info.family
                ),
            ));
        }

        // Validate every 512-byte UF2 block against the drive's silicon family before
        // creating or writing any file on the drive.
        let summary = check_uf2(uf2, self.info.family)?;
        refuse_counted_e10(&summary)?;

        let target = self.root.join(UF2_TARGET_FILENAME);
        let mut writer = self.io.create_uf2_writer(&target).map_err(|e| {
            if !self.io.is_present(&self.root) {
                self.vanished = true;
                BudError::new(
                    BudErrorCode::Gone,
                    format!(
                        "BOOTSEL drive {} vanished before write: {e}",
                        self.root.display()
                    ),
                )
            } else {
                BudError::new(
                    BudErrorCode::Io,
                    format!("create {}: {e}", target.display()),
                )
            }
        })?;

        let total = uf2.len() as u64;
        let mut done = 0u64;
        let mut close_vanish_err: Option<io::Error> = None;

        for chunk in uf2.chunks(self.chunk_size) {
            let next_done = done + chunk.len() as u64;
            let is_last_chunk = next_done == total;
            match writer.write_chunk(chunk) {
                Ok(()) => {
                    done = next_done;
                    progress(
                        Progress::new(ProgressStage::Writing, done, total)
                            .with_label(UF2_TARGET_FILENAME),
                    );
                }
                Err(err)
                    if is_last_chunk
                        && (is_expected_vanish_error(&err)
                            || (err.kind() == io::ErrorKind::Other
                                && !self.io.is_present(&self.root))) =>
                {
                    // Synchronous OS writes of the last UF2 block can see the ROM reboot
                    // disconnect immediately.
                    done = next_done;
                    progress(
                        Progress::new(ProgressStage::Writing, done, total)
                            .with_label(UF2_TARGET_FILENAME),
                    );
                    close_vanish_err = Some(err);
                    break;
                }
                Err(err) => {
                    drop(writer);
                    if !self.io.is_present(&self.root) || is_expected_vanish_error(&err) {
                        self.vanished = !self.io.is_present(&self.root);
                        return Err(BudError::new(
                            BudErrorCode::Gone,
                            format!(
                                "BOOTSEL drive {} disconnected after {done}/{total} bytes: {err}",
                                self.root.display()
                            ),
                        ));
                    }
                    return Err(BudError::new(
                        BudErrorCode::Io,
                        format!("write {} at {done}/{total}: {err}", target.display()),
                    ));
                }
            }
        }

        if close_vanish_err.is_none()
            && let Err(err) = writer.finish()
        {
            if is_expected_vanish_error(&err)
                || (err.kind() == io::ErrorKind::Other && !self.io.is_present(&self.root))
            {
                close_vanish_err = Some(err);
            } else {
                drop(writer);
                return Err(BudError::new(
                    BudErrorCode::Io,
                    format!("close/sync {}: {err}", target.display()),
                ));
            }
        }
        drop(writer);

        if let Some(err) = close_vanish_err {
            // An expected vanish error is only tolerated if the BOOTSEL drive actually
            // disappears (confirming the ROM rebooted rather than a real I/O failure).
            if self.wait_until_vanished() {
                self.vanished = true;
                self.written = true;
                return Ok(());
            }
            return Err(BudError::new(
                BudErrorCode::Io,
                format!(
                    "close/sync {} failed and drive remained mounted: {err}",
                    target.display()
                ),
            ));
        }

        if self.wait_for_vanish {
            if self.wait_until_vanished() {
                self.vanished = true;
                self.written = true;
                return Ok(());
            }
            return Err(BudError::new(
                BudErrorCode::Io,
                format!(
                    "BOOTSEL drive {} did not unmount within {:?} after writing {}",
                    self.root.display(),
                    self.vanish_timeout,
                    UF2_TARGET_FILENAME
                ),
            ));
        }

        self.vanished = !self.io.is_present(&self.root);
        self.written = true;
        Ok(())
    }

    /// Documented no-op for the BOOTSEL mass-storage route (`docs/design/budding.md` §4.3, §5).
    ///
    /// The RP2040/RP2350 boot ROM immediately reboots into the flashed firmware as soon as
    /// the final UF2 block lands, so flash read-back over the mass-storage drive is not
    /// possible; the board answering as p'lisp after reboot is the real verification.
    fn verify(&mut self, _img: &VerifiedImage) -> Result<(), BudError> {
        Ok(())
    }

    /// Confirm that the BOOTSEL drive has vanished (waiting up to `vanish_timeout` if it
    /// has not yet unmounted).
    fn restart(&mut self) -> Result<(), BudError> {
        if self.vanished || !self.io.is_present(&self.root) {
            self.vanished = true;
            return Ok(());
        }
        if self.wait_for_vanish && self.wait_until_vanished() {
            self.vanished = true;
            return Ok(());
        }
        Err(BudError::new(
            BudErrorCode::Io,
            format!(
                "BOOTSEL drive {} is still mounted; board did not reboot",
                self.root.display()
            ),
        ))
    }
}
