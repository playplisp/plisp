//! Hardware test doubles (`FakeEspRom`, `FakePicoboot`, `FakeDrive`) mirroring
//! `web/public/js/bud/flasher.js` (`docs/design/budding.md` §6).
//!
//! These doubles model the hardware and nothing of the production flashers' transport
//! logic so unit and integration tests can exercise verification, NVS preservation,
//! cable-cut recovery, OTP row programming, cancellation, and BOOTSEL drive vanish
//! without real USB hardware attached.

use std::collections::BTreeMap;
use std::format;
use std::fs;
use std::path::{Path, PathBuf};
use std::string::String;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::vec;
use std::vec::Vec;

use crate::error::{BudError, BudErrorCode};
use crate::esp_image::check_esp_segments_layout;
use crate::flasher::{Flasher, OtpRowSpec, PicobootOps};
use crate::types::{
    ChipInfo, Family, Progress, ProgressStage, VerifiedImage, WriteMode, normalize_serial,
};
use crate::uf2::{RP_FLASH_BASE, UF2_BLOCK_SIZE, UF2_FAMILY_ABSOLUTE, check_uf2};

const MIB: u64 = 1024 * 1024;

static NEXT_FAKE_DRIVE_ID: AtomicU64 = AtomicU64::new(0);

/// Execution mode of [`FakeEspRom`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EspMode {
    Rom,
    Recovery,
    Main,
}

/// Boot state reported by recovery's `fw-boot` (`CADR-0308`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootState {
    New,
    Valid,
}

/// Simulated ESP32-family chip in ROM download mode.
///
/// Mirrors `FakeEspRom` in `web/public/js/bud/flasher.js`, extended with
/// [`WriteMode::EraseAll`] vs [`WriteMode::PartsOnly`] NVS preservation (`0x9000..0xD000`).
#[derive(Debug, Clone)]
pub struct FakeEspRom {
    pub family: Family,
    pub revision: String,
    pub mac: Option<String>,
    pub chip_id: Option<String>,
    pub flash_bytes: u64,
    pub psram_bytes: u64,
    /// Simulated flash memory (initialized to `0xFF`).
    pub mem: Vec<u8>,
    /// Optional byte count after which `write()` simulates a cable disconnect (`Gone`).
    pub cut_at: Option<u64>,
    /// What recovery's `fw_boot()` transitions `main_state` to (`New` or `Valid`).
    pub boot: BootState,
    pub connected: bool,
    pub mode: EspMode,
    pub main_state: Option<BootState>,
    /// Chronological operation log (`"detect"`, `"erase_all"`, `"write"`, `"verify"`, `"restart"`, ...).
    pub ops: Vec<String>,
    /// `(offset, length)` pairs written in order.
    pub written: Vec<(u32, usize)>,
    /// Optional fault injection: fail `verify()` with [`BudErrorCode::Verify`].
    pub force_verify_fail: bool,
    last_written: Option<Vec<(u32, Vec<u8>)>>,
}

impl Default for FakeEspRom {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeEspRom {
    /// Create a default ESP32-S3 ROM double (4 MiB flash, 2 MiB PSRAM, `BootState::New`).
    pub fn new() -> Self {
        let flash_bytes = 4 * MIB;
        let mac = "a0:b1:c2:d3:e4:f5";
        Self {
            family: Family::Esp32s3,
            revision: "0.2".into(),
            mac: Some(mac.into()),
            chip_id: Some(normalize_serial(mac)),
            flash_bytes,
            psram_bytes: 2 * MIB,
            mem: vec![0xFF; flash_bytes as usize],
            cut_at: None,
            boot: BootState::New,
            connected: true,
            mode: EspMode::Rom,
            main_state: None,
            ops: Vec::new(),
            written: Vec::new(),
            force_verify_fail: false,
            last_written: None,
        }
    }

    pub fn with_family(mut self, family: Family) -> Self {
        self.family = family;
        self
    }

    pub fn with_flash_bytes(mut self, flash_bytes: u64) -> Self {
        self.flash_bytes = flash_bytes;
        self.mem = vec![0xFF; flash_bytes as usize];
        self
    }

    pub fn with_psram_bytes(mut self, psram_bytes: u64) -> Self {
        self.psram_bytes = psram_bytes;
        self
    }

    pub fn with_mac(mut self, mac: impl Into<String>) -> Self {
        let m = mac.into();
        self.chip_id = Some(normalize_serial(&m));
        self.mac = Some(m);
        self
    }

    pub fn with_cut_at(mut self, cut_at: Option<u64>) -> Self {
        self.cut_at = cut_at;
        self
    }

    pub fn with_boot(mut self, boot: BootState) -> Self {
        self.boot = boot;
        self
    }

    fn need_connected(&self) -> Result<(), BudError> {
        if !self.connected {
            return Err(BudError::new(BudErrorCode::Gone, "the board went away"));
        }
        Ok(())
    }

    fn need_rom(&self) -> Result<(), BudError> {
        self.need_connected()?;
        if self.mode != EspMode::Rom {
            return Err(BudError::new(
                BudErrorCode::NotRom,
                format!("chip is in {:?} mode, expected Rom", self.mode),
            ));
        }
        Ok(())
    }

    /// Reconnect after a cable cut (`cut_at`): the chip is back in ROM download mode.
    pub fn replug(&mut self) {
        self.connected = true;
        self.cut_at = None;
        self.mode = EspMode::Rom;
    }

    /// Recovery's `fw-boot` (`CADR-0308`): transitions `Recovery -> Main` with `self.boot`.
    pub fn fw_boot(&mut self, trial: bool) -> Result<BootState, BudError> {
        self.need_connected()?;
        if self.mode != EspMode::Recovery {
            return Err(BudError::new(
                BudErrorCode::NotRom,
                format!("fw-boot requires Recovery mode, got {:?}", self.mode),
            ));
        }
        self.ops.push(if trial {
            "fw-boot trial".into()
        } else {
            "fw-boot".into()
        });
        self.mode = EspMode::Main;
        self.main_state = Some(self.boot);
        Ok(self.boot)
    }

    /// Main firmware's `describe`: promotes a `New` trial image to `Valid`.
    pub fn describe(&mut self) -> Result<BootState, BudError> {
        self.need_connected()?;
        if self.mode != EspMode::Main {
            return Err(BudError::new(
                BudErrorCode::NotRom,
                format!("describe requires Main mode, got {:?}", self.mode),
            ));
        }
        self.ops.push("describe".into());
        if self.main_state == Some(BootState::New) {
            self.main_state = Some(BootState::Valid);
        }
        Ok(self.main_state.unwrap_or(BootState::Valid))
    }
}

impl Flasher for FakeEspRom {
    fn family(&self) -> Family {
        self.family
    }

    fn identify(&mut self) -> Result<ChipInfo, BudError> {
        self.need_connected()?;
        self.ops.push("detect".into());
        Ok(ChipInfo {
            family: self.family,
            revision: self.revision.clone(),
            chip_id: self.chip_id.clone(),
            mac: self.mac.clone(),
            flash_bytes: Some(self.flash_bytes),
            psram_bytes: Some(self.psram_bytes),
        })
    }

    fn write(
        &mut self,
        img: &VerifiedImage,
        mode: WriteMode,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        self.need_rom()?;
        if img.chip != self.family {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!("image is for {}, board is {}", img.chip, self.family),
            ));
        }
        let segments = img.esp_segments().ok_or_else(|| {
            BudError::new(
                BudErrorCode::BadImage,
                format!("expected ESP image, got {}", img.kind()),
            )
        })?;

        let layout: Vec<(u32, usize)> = segments.iter().map(|&(off, d)| (off, d.len())).collect();
        check_esp_segments_layout(&layout, self.flash_bytes, mode == WriteMode::PartsOnly)?;

        if mode == WriteMode::EraseAll {
            self.ops.push("erase_all".into());
            progress(Progress::new(ProgressStage::Erasing, 0, 1));
            self.mem.fill(0xFF);
            progress(Progress::new(ProgressStage::Erasing, 1, 1));
        }

        self.ops.push("write".into());
        self.last_written = None;

        let total: u64 = segments.iter().map(|(_, d)| d.len() as u64).sum();
        let mut done: u64 = 0;
        let mut recorded = Vec::with_capacity(segments.len());

        for (offset, data) in segments {
            let start = offset as usize;
            for (i, &byte) in data.iter().enumerate() {
                if let Some(cut) = self.cut_at
                    && done >= cut
                {
                    self.connected = false;
                    return Err(BudError::new(
                        BudErrorCode::Gone,
                        format!("cut after {done} bytes"),
                    ));
                }
                self.mem[start + i] = byte;
                done += 1;
            }
            self.written.push((offset, data.len()));
            recorded.push((offset, data.to_vec()));
            progress(Progress::new(ProgressStage::Writing, done, total));
        }

        self.last_written = Some(recorded);
        Ok(())
    }

    fn verify(&mut self, _img: &VerifiedImage) -> Result<(), BudError> {
        self.need_rom()?;
        let Some(ref segments) = self.last_written else {
            return Err(BudError::new(
                BudErrorCode::Verify,
                "no whole write to check",
            ));
        };
        self.ops.push("verify".into());
        if self.force_verify_fail {
            return Err(BudError::new(
                BudErrorCode::Verify,
                "injected verification failure",
            ));
        }
        for (offset, data) in segments {
            let start = *offset as usize;
            let end = start + data.len();
            if self.mem.get(start..end) != Some(data.as_slice()) {
                return Err(BudError::new(
                    BudErrorCode::Verify,
                    format!("flash mismatch at 0x{offset:x}"),
                ));
            }
        }
        Ok(())
    }

    fn restart(&mut self) -> Result<(), BudError> {
        self.need_rom()?;
        self.ops.push("restart".into());
        self.mode = EspMode::Recovery;
        Ok(())
    }
}

/// Simulated RP2040 or RP2350 in BOOTSEL mode over PICOBOOT.
///
/// Implements both [`Flasher`] and [`PicobootOps`] with chip ID, UF2 flash memory,
/// OTP row storage (`otp_ecc` / `otp_raw`), and fault/cancel injection.
#[derive(Debug, Clone)]
pub struct FakePicoboot {
    pub family: Family,
    pub revision: String,
    pub chip_id: String,
    pub flash_bytes: u64,
    pub connected: bool,
    pub in_bootsel: bool,
    /// Written flash pages keyed by target XIP address (`0x1000_0000 + offset`).
    pub blocks: BTreeMap<u32, Vec<u8>>,
    /// Programmed ECC OTP rows (`row -> 16-bit value`).
    pub otp_ecc: BTreeMap<u16, u16>,
    /// Programmed raw OTP rows (`row -> 24-bit value`).
    pub otp_raw: BTreeMap<u16, u32>,
    /// Chronological operation log.
    pub ops: Vec<String>,
    /// Optional fault injection: fail the very next operation with `(code, detail)`.
    pub fail_next_op: Option<(BudErrorCode, String)>,
    /// Optional fault injection: fail verification with [`BudErrorCode::Verify`].
    pub force_verify_fail: bool,
    last_uf2: Option<Vec<u8>>,
}

impl Default for FakePicoboot {
    fn default() -> Self {
        Self::new(Family::Rp2350)
    }
}

impl FakePicoboot {
    /// Create a simulated RP2040 or RP2350 in BOOTSEL mode (default 4 MiB flash).
    pub fn new(family: Family) -> Self {
        let revision = if family == Family::Rp2350 { "A2" } else { "B2" };
        Self {
            family,
            revision: revision.into(),
            chip_id: "0x20240000deadbeef".into(),
            flash_bytes: 4 * MIB,
            connected: true,
            in_bootsel: true,
            blocks: BTreeMap::new(),
            otp_ecc: BTreeMap::new(),
            otp_raw: BTreeMap::new(),
            ops: Vec::new(),
            fail_next_op: None,
            force_verify_fail: false,
            last_uf2: None,
        }
    }

    pub fn with_flash_bytes(mut self, flash_bytes: u64) -> Self {
        self.flash_bytes = flash_bytes;
        self
    }

    pub fn with_chip_id(mut self, chip_id: impl Into<String>) -> Self {
        self.chip_id = chip_id.into();
        self
    }

    pub fn with_revision(mut self, revision: impl Into<String>) -> Self {
        self.revision = revision.into();
        self
    }

    pub fn with_fail_next_op(mut self, code: BudErrorCode, detail: impl Into<String>) -> Self {
        self.fail_next_op = Some((code, detail.into()));
        self
    }

    fn take_fault(&mut self) -> Result<(), BudError> {
        if let Some((code, detail)) = self.fail_next_op.take() {
            return Err(BudError::new(code, detail));
        }
        Ok(())
    }

    fn need_bootsel(&self) -> Result<(), BudError> {
        if !self.connected {
            return Err(BudError::new(BudErrorCode::Gone, "PICOBOOT device gone"));
        }
        if !self.in_bootsel {
            return Err(BudError::new(
                BudErrorCode::NotBootsel,
                "device is not in BOOTSEL mode",
            ));
        }
        Ok(())
    }

    fn chip_info(&self) -> ChipInfo {
        ChipInfo {
            family: self.family,
            revision: self.revision.clone(),
            chip_id: Some(self.chip_id.clone()),
            mac: None,
            flash_bytes: Some(self.flash_bytes),
            psram_bytes: Some(0),
        }
    }

    fn write_uf2_blocks(
        &mut self,
        uf2: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        let (summary, blocks) = crate::uf2::validated_data_blocks(uf2, self.family)?;
        self.ops.push("write".into());
        self.last_uf2 = None;

        let total = summary.data_blocks as u64;
        let flash_end = RP_FLASH_BASE as u64 + self.flash_bytes;
        for (idx, blk) in blocks.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(BudError::new(BudErrorCode::Cancelled, "write cancelled"));
            }
            let addr = blk.target_addr;
            let size = blk.payload.len();
            if (addr as u64) < RP_FLASH_BASE as u64 || (addr as u64) + (size as u64) > flash_end {
                return Err(BudError::new(
                    BudErrorCode::TooLittleFlash,
                    format!("0x{addr:x}"),
                ));
            }
            self.blocks.insert(addr, blk.payload.to_vec());
            progress(Progress::new(
                ProgressStage::Writing,
                (idx + 1) as u64,
                total,
            ));
        }
        self.last_uf2 = Some(uf2.to_vec());
        Ok(())
    }

    fn verify_last_uf2(&mut self) -> Result<(), BudError> {
        self.ops.push("verify".into());
        if self.force_verify_fail {
            return Err(BudError::new(
                BudErrorCode::Verify,
                "injected verification failure",
            ));
        }
        let Some(ref uf2) = self.last_uf2 else {
            return Err(BudError::new(BudErrorCode::Verify, "nothing written"));
        };
        let n = uf2.len() / UF2_BLOCK_SIZE;
        for i in 0..n {
            let o = i * UF2_BLOCK_SIZE;
            let b = &uf2[o..o + UF2_BLOCK_SIZE];
            let fam = u32::from_le_bytes([b[28], b[29], b[30], b[31]]);
            if fam == UF2_FAMILY_ABSOLUTE {
                continue;
            }
            let addr = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
            let size = u32::from_le_bytes([b[16], b[17], b[18], b[19]]) as usize;
            let want = &b[32..32 + size];
            if self.blocks.get(&addr).map(Vec::as_slice) != Some(want) {
                return Err(BudError::new(
                    BudErrorCode::Verify,
                    format!("flash mismatch at 0x{addr:x}"),
                ));
            }
        }
        Ok(())
    }
}

impl Flasher for FakePicoboot {
    fn family(&self) -> Family {
        self.family
    }

    fn identify(&mut self) -> Result<ChipInfo, BudError> {
        if !self.connected {
            return Err(BudError::new(BudErrorCode::Gone, "PICOBOOT device gone"));
        }
        self.take_fault()?;
        self.ops.push("detect".into());
        Ok(self.chip_info())
    }

    fn write(
        &mut self,
        img: &VerifiedImage,
        _mode: WriteMode,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        self.need_bootsel()?;
        self.take_fault()?;
        let uf2 = img.uf2_bytes().ok_or_else(|| {
            BudError::new(
                BudErrorCode::BadImage,
                format!("expected UF2 image, got {}", img.kind()),
            )
        })?;
        self.write_uf2_blocks(uf2, &AtomicBool::new(false), progress)
    }

    fn verify(&mut self, _img: &VerifiedImage) -> Result<(), BudError> {
        if !self.connected {
            return Err(BudError::new(BudErrorCode::Gone, "PICOBOOT device gone"));
        }
        self.take_fault()?;
        self.verify_last_uf2()
    }

    fn restart(&mut self) -> Result<(), BudError> {
        if !self.connected {
            return Err(BudError::new(BudErrorCode::Gone, "PICOBOOT device gone"));
        }
        self.take_fault()?;
        self.ops.push("restart".into());
        self.in_bootsel = false;
        Ok(())
    }
}

impl PicobootOps for FakePicoboot {
    fn chip_id(&mut self) -> Result<ChipInfo, BudError> {
        if !self.connected {
            return Err(BudError::new(BudErrorCode::Gone, "PICOBOOT device gone"));
        }
        self.take_fault()?;
        self.ops.push("chip_id".into());
        Ok(self.chip_info())
    }

    fn flash_uf2(
        &mut self,
        uf2: &[u8],
        verify: bool,
        reboot: bool,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<ChipInfo, BudError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(BudError::new(BudErrorCode::Cancelled, "flash cancelled"));
        }
        self.need_bootsel()?;
        self.take_fault()?;
        let info = self.chip_info();
        self.write_uf2_blocks(uf2, cancel, progress)?;
        if verify {
            if cancel.load(Ordering::Relaxed) {
                return Err(BudError::new(BudErrorCode::Cancelled, "verify cancelled"));
            }
            self.verify_last_uf2()?;
        }
        if reboot {
            self.ops.push("restart".into());
            self.in_bootsel = false;
        }
        Ok(info)
    }

    fn write_otp_rows(&mut self, spec: &OtpRowSpec, cancel: &AtomicBool) -> Result<(), BudError> {
        spec.validate()?;
        if cancel.load(Ordering::Relaxed) {
            return Err(BudError::new(BudErrorCode::Cancelled, "OTP cancelled"));
        }
        self.need_bootsel()?;
        self.take_fault()?;
        if self.family != Family::Rp2350 {
            return Err(BudError::new(
                BudErrorCode::Otp,
                format!("{} does not support RP2350 OTP rows", self.family),
            ));
        }
        self.ops.push("write_otp_rows".into());
        for row in &spec.rows {
            if cancel.load(Ordering::Relaxed) {
                return Err(BudError::new(BudErrorCode::Cancelled, "OTP cancelled"));
            }
            if row.ecc {
                self.otp_ecc.insert(row.row, row.value as u16);
            } else {
                self.otp_raw.insert(row.row, row.value);
            }
        }
        Ok(())
    }
}

/// Simulated RP2040/RP2350 BOOTSEL USB mass-storage drive backed by a temporary directory
/// containing `INFO_UF2.TXT`, with vanish-on-write simulation (`docs/design/budding.md` §4.3).
#[derive(Debug)]
pub struct FakeDrive {
    pub family: Family,
    pub path: PathBuf,
    /// When `true` (default), writing a `.uf2` file removes the temp mount directory and
    /// sets `present = false`, simulating the ROM rebooting out of mass-storage mode.
    pub vanish: bool,
    pub present: bool,
    pub received: Option<Vec<u8>>,
    pub ops: Vec<String>,
}

impl FakeDrive {
    /// Create a temporary BOOTSEL drive directory populated with `INFO_UF2.TXT`.
    pub fn new(family: Family) -> Self {
        let id = NEXT_FAKE_DRIVE_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "plisp-bud-fake-drive-{}-{}-{id}",
            family.as_str(),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create FakeDrive temp dir");
        fs::write(path.join("INFO_UF2.TXT"), Self::info_uf2_contents(family))
            .expect("write INFO_UF2.TXT");
        Self {
            family,
            path,
            vanish: true,
            present: true,
            received: None,
            ops: Vec::new(),
        }
    }

    pub fn with_vanish(mut self, vanish: bool) -> Self {
        self.vanish = vanish;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn info_uf2_path(&self) -> PathBuf {
        self.path.join("INFO_UF2.TXT")
    }

    /// Standard `INFO_UF2.TXT` payload for `family`.
    pub fn info_uf2_contents(family: Family) -> &'static str {
        match family {
            Family::Rp2040 => "UF2 Bootloader v3.0\nModel: Raspberry Pi RP2\nBoard-ID: RPI-RP2\n",
            Family::Rp2350 => "UF2 Bootloader v1.0\nModel: Raspberry Pi RP2350\nBoard-ID: RP2350\n",
            _ => "UF2 Bootloader v1.0\nModel: Unknown\nBoard-ID: UNKNOWN\n",
        }
    }

    /// Read `INFO_UF2.TXT` from the temp drive directory.
    pub fn read_info_uf2(&self) -> Result<String, BudError> {
        if !self.present {
            return Err(BudError::new(BudErrorCode::Gone, "the drive is gone"));
        }
        fs::read_to_string(self.info_uf2_path())
            .map_err(|e| BudError::new(BudErrorCode::Io, format!("INFO_UF2.TXT: {e}")))
    }

    /// Write a file to the temp drive directory, simulating ROM vanish on `.uf2` when `vanish == true`.
    pub fn write_uf2_file(
        &mut self,
        filename: &str,
        bytes: &[u8],
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        if !self.present {
            return Err(BudError::new(BudErrorCode::Gone, "the drive is gone"));
        }
        let target = self.path.join(filename);
        fs::write(&target, bytes)
            .map_err(|e| BudError::new(BudErrorCode::Io, format!("write {filename}: {e}")))?;
        self.received = Some(bytes.to_vec());
        let total = bytes.len() as u64;
        progress(Progress::new(ProgressStage::Writing, total, total));
        if self.vanish && filename.to_ascii_lowercase().ends_with(".uf2") {
            self.present = false;
            let _ = fs::remove_dir_all(&self.path);
        }
        Ok(())
    }
}

impl Drop for FakeDrive {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

impl Flasher for FakeDrive {
    fn family(&self) -> Family {
        self.family
    }

    fn identify(&mut self) -> Result<ChipInfo, BudError> {
        let _info = self.read_info_uf2()?;
        self.ops.push("detect".into());
        Ok(ChipInfo {
            family: self.family,
            revision: String::new(),
            chip_id: None,
            mac: None,
            flash_bytes: None,
            psram_bytes: None,
        })
    }

    fn write(
        &mut self,
        img: &VerifiedImage,
        _mode: WriteMode,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        if !self.present {
            return Err(BudError::new(BudErrorCode::Gone, "the drive is gone"));
        }
        if img.chip != self.family {
            return Err(BudError::new(
                BudErrorCode::WrongChip,
                format!("image is for {}, drive is {}", img.chip, self.family),
            ));
        }
        let uf2 = img.uf2_bytes().ok_or_else(|| {
            BudError::new(
                BudErrorCode::BadImage,
                format!("expected UF2 image, got {}", img.kind()),
            )
        })?;
        check_uf2(uf2, self.family)?;
        self.ops.push("write".into());
        self.write_uf2_file("plisp.uf2", uf2, progress)
    }

    fn verify(&mut self, _img: &VerifiedImage) -> Result<(), BudError> {
        self.ops.push("verify".into());
        Ok(())
    }

    fn restart(&mut self) -> Result<(), BudError> {
        self.ops.push("restart".into());
        Ok(())
    }
}
