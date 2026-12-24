#![cfg(feature = "drive")]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use plisp_bud::rp_drive::{
    DriveIo, INFO_UF2_FILENAME, RpDriveFlasher, UF2_TARGET_FILENAME, Uf2Writer,
    default_mount_roots, discover_drives_in, inspect_drive, is_expected_vanish_error,
    parse_info_uf2,
};
use plisp_bud::uf2::{
    RP_FLASH_BASE, UF2_BLOCK_SIZE, UF2_FAMILY_ABSOLUTE, UF2_FAMILY_RP2040, UF2_FAMILY_RP2350_ARM_S,
    UF2_FLAG_FAMILY_ID_PRESENT, UF2_MAGIC_END, UF2_MAGIC_START0, UF2_MAGIC_START1,
    verify_unsigned_uf2,
};
use plisp_bud::{
    BudErrorCode, Family, Flasher, Progress, ProgressStage, PsramRequirement, VerifiedImage,
    VerifiedPayload, WriteMode,
};

const RP2040_INFO_UF2: &str = "\
UF2 Bootloader v3.0
Model: Raspberry Pi RP2
Board-ID: RPI-RP2
";

const RP2350_INFO_UF2: &str = "\
UF2 Bootloader v1.0
Model: Raspberry Pi RP2350
Board-ID: RP2350
";

static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "plisp-bud-rp-drive-{}-{}-{id}",
            label,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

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

fn make_rp2040_image(blocks: usize) -> VerifiedImage {
    let payload = [0x42u8; 256];
    let spec: Vec<(u32, u32, &[u8])> = (0..blocks)
        .map(|i| {
            (
                UF2_FAMILY_RP2040,
                RP_FLASH_BASE + (i as u32) * 256,
                payload.as_slice(),
            )
        })
        .collect();
    let bytes = make_uf2(&spec);
    verify_unsigned_uf2("pico", "pico.uf2", bytes, 2 << 20).expect("valid rp2040 uf2")
}

/// An RP2350 image in the form picotool `elf2uf2` writes: the E10 lead block (block 0 of 2,
/// flags 0xa000, 256 bytes of 0xef, IGNORE_BLOCK tag), then the image blocks numbered 0..n-1 of n.
fn make_rp2350_image(blocks: usize) -> VerifiedImage {
    let payload = [0x23u8; 256];
    let spec: Vec<(u32, u32, &[u8])> = (0..blocks)
        .map(|i| {
            (
                UF2_FAMILY_RP2350_ARM_S,
                RP_FLASH_BASE + (i as u32) * 256,
                payload.as_slice(),
            )
        })
        .collect();
    let mut lead = vec![0u8; UF2_BLOCK_SIZE];
    for (o, w) in [
        (0usize, UF2_MAGIC_START0),
        (4, UF2_MAGIC_START1),
        (8, UF2_FLAG_FAMILY_ID_PRESENT | 0x8000),
        (12, 0x10ff_ff00),
        (16, 256),
        (20, 0),
        (24, 2),
        (28, UF2_FAMILY_ABSOLUTE),
        (32 + 256, 0x9957_e304),
        (508, UF2_MAGIC_END),
    ] {
        lead[o..o + 4].copy_from_slice(&w.to_le_bytes());
    }
    lead[32..32 + 256].fill(0xef);
    let mut bytes = lead;
    bytes.extend(make_uf2(&spec));
    verify_unsigned_uf2("pico2", "pico2.uf2", bytes, 4 << 20).expect("valid rp2350 uf2")
}

#[derive(Clone)]
struct MockDriveState {
    info_uf2: String,
    present: Arc<AtomicBool>,
    received: Arc<Mutex<Vec<u8>>>,
    write_fail_at_chunk: Option<usize>,
    write_err_kind: Option<io::ErrorKind>,
    finish_err: Option<FinishErrSpec>,
    vanish_on_finish: bool,
    vanish_after_polls: Arc<AtomicUsize>,
}

#[derive(Clone, Copy)]
enum FinishErrSpec {
    Kind(io::ErrorKind),
    RawOs(i32),
}

impl FinishErrSpec {
    fn to_io_error(self) -> io::Error {
        match self {
            Self::Kind(k) => io::Error::new(k, "simulated finish disconnect"),
            Self::RawOs(code) => io::Error::from_raw_os_error(code),
        }
    }
}

struct MockDriveIo {
    state: MockDriveState,
}

struct MockUf2Writer {
    state: MockDriveState,
    chunk_idx: usize,
}

impl Uf2Writer for MockUf2Writer {
    fn write_chunk(&mut self, buf: &[u8]) -> io::Result<()> {
        let idx = self.chunk_idx;
        self.chunk_idx += 1;
        if self.state.write_fail_at_chunk == Some(idx) {
            if self.state.vanish_on_finish {
                self.state.present.store(false, Ordering::SeqCst);
            }
            let kind = self
                .state
                .write_err_kind
                .unwrap_or(io::ErrorKind::BrokenPipe);
            return Err(io::Error::new(
                kind,
                format!("simulated write error at chunk {idx}"),
            ));
        }
        self.state
            .received
            .lock()
            .expect("lock received")
            .extend_from_slice(buf);
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        if self.state.vanish_on_finish && self.state.vanish_after_polls.load(Ordering::SeqCst) == 0
        {
            self.state.present.store(false, Ordering::SeqCst);
        }
        if let Some(spec) = self.state.finish_err {
            return Err(spec.to_io_error());
        }
        Ok(())
    }
}

impl DriveIo for MockDriveIo {
    fn read_info_uf2(&self, _drive_root: &Path) -> io::Result<String> {
        if !self.state.present.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "drive gone"));
        }
        Ok(self.state.info_uf2.clone())
    }

    fn is_present(&self, _drive_root: &Path) -> bool {
        let rem = self.state.vanish_after_polls.load(Ordering::SeqCst);
        if rem > 0 {
            if rem == 1 {
                self.state.vanish_after_polls.store(0, Ordering::SeqCst);
                self.state.present.store(false, Ordering::SeqCst);
                return false;
            }
            self.state
                .vanish_after_polls
                .store(rem - 1, Ordering::SeqCst);
        }
        self.state.present.load(Ordering::SeqCst)
    }

    fn create_uf2_writer(&self, _path: &Path) -> io::Result<Box<dyn Uf2Writer>> {
        if !self.state.present.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "drive gone"));
        }
        self.state.received.lock().expect("lock received").clear();
        Ok(Box::new(MockUf2Writer {
            state: self.state.clone(),
            chunk_idx: 0,
        }))
    }
}

fn mock_state(info_uf2: &str) -> MockDriveState {
    MockDriveState {
        info_uf2: info_uf2.to_string(),
        present: Arc::new(AtomicBool::new(true)),
        received: Arc::new(Mutex::new(Vec::new())),
        write_fail_at_chunk: None,
        write_err_kind: None,
        finish_err: None,
        vanish_on_finish: true,
        vanish_after_polls: Arc::new(AtomicUsize::new(0)),
    }
}

#[test]
fn parses_rp2040_and_rp2350_info_uf2() {
    let rp2040 = parse_info_uf2(RP2040_INFO_UF2).expect("parse rp2040");
    assert_eq!(rp2040.family, Family::Rp2040);
    assert_eq!(rp2040.board_id, "RPI-RP2");
    assert_eq!(rp2040.model.as_deref(), Some("Raspberry Pi RP2"));
    assert_eq!(rp2040.bootloader.as_deref(), Some("UF2 Bootloader v3.0"));

    let rp2350 = parse_info_uf2(RP2350_INFO_UF2).expect("parse rp2350");
    assert_eq!(rp2350.family, Family::Rp2350);
    assert_eq!(rp2350.board_id, "RP2350");
    assert_eq!(rp2350.model.as_deref(), Some("Raspberry Pi RP2350"));
    assert_eq!(rp2350.bootloader.as_deref(), Some("UF2 Bootloader v1.0"));

    // CRLF, BOM, lowercase key, and hyphenated board ID variants.
    let crlf = "\u{feff}UF2 Bootloader v1.1\r\nmodel:  Pico 2 \r\nboard-id:  RP2350-E10 \r\n";
    let parsed = parse_info_uf2(crlf).expect("parse crlf");
    assert_eq!(parsed.family, Family::Rp2350);
    assert_eq!(parsed.board_id, "RP2350-E10");
    assert_eq!(parsed.model.as_deref(), Some("Pico 2"));
    assert_eq!(parsed.bootloader.as_deref(), Some("UF2 Bootloader v1.1"));
}

#[test]
fn rejects_missing_or_unsupported_board_id() {
    let missing = parse_info_uf2("UF2 Bootloader v1.0\nModel: Unknown\n").unwrap_err();
    assert_eq!(missing.code, BudErrorCode::NotBootsel);

    let empty_id = parse_info_uf2("Board-ID:   \n").unwrap_err();
    assert_eq!(empty_id.code, BudErrorCode::NotBootsel);

    let non_rp = parse_info_uf2(
        "UF2 Bootloader v3.15\nModel: Feather M4\nBoard-ID: SAMD51J19A-FeatherM4-v0\n",
    )
    .unwrap_err();
    assert_eq!(non_rp.code, BudErrorCode::WrongChip);

    let esp = parse_info_uf2("UF2 Bootloader v0.18\nBoard-ID: ESP32S3-Feather-revB\n").unwrap_err();
    assert_eq!(esp.code, BudErrorCode::WrongChip);
}

#[test]
fn discovers_drives_across_direct_and_nested_mount_roots() {
    assert!(!default_mount_roots().is_empty());

    let tmp = TempDir::new("discover");
    // Depth 1 (like /Volumes/RPI-RP2 or /mnt/RPI-RP2)
    let mac_style = tmp.path().join("Volumes").join("RPI-RP2");
    fs::create_dir_all(&mac_style).unwrap();
    fs::write(mac_style.join(INFO_UF2_FILENAME), RP2040_INFO_UF2).unwrap();

    // Depth 2 (like /run/media/<user>/RP2350) with lowercase vfat filename
    let linux_style = tmp.path().join("run_media").join("pi").join("RP2350");
    fs::create_dir_all(&linux_style).unwrap();
    fs::write(linux_style.join("info_uf2.txt"), RP2350_INFO_UF2).unwrap();

    // Non-RP UF2 drive should be skipped during discovery, but refused by inspect_drive
    let other_uf2 = tmp.path().join("Volumes").join("FEATHERBOOT");
    fs::create_dir_all(&other_uf2).unwrap();
    fs::write(
        other_uf2.join(INFO_UF2_FILENAME),
        "UF2 Bootloader v3.0\nBoard-ID: SAMD51-Feather\n",
    )
    .unwrap();

    // Non-UF2 folder
    let plain_dir = tmp.path().join("Volumes").join("USB_STICK");
    fs::create_dir_all(&plain_dir).unwrap();

    let found = discover_drives_in(&[
        tmp.path().join("Volumes"),
        tmp.path().join("run_media"),
        // Duplicate explicit drive root (depth 0) must be deduplicated
        mac_style.clone(),
    ]);
    assert_eq!(found.len(), 2);
    assert!(
        found
            .iter()
            .any(|d| d.family() == Family::Rp2040 && d.path == mac_style)
    );
    assert!(
        found
            .iter()
            .any(|d| d.family() == Family::Rp2350 && d.path == linux_style)
    );

    // Direct inspect_drive on explicit -s PATH
    let direct = inspect_drive(&linux_style).expect("inspect direct");
    assert_eq!(direct.family(), Family::Rp2350);
    assert_eq!(
        inspect_drive(&other_uf2).unwrap_err().code,
        BudErrorCode::WrongChip
    );
    assert_eq!(
        inspect_drive(&plain_dir).unwrap_err().code,
        BudErrorCode::NotBootsel
    );
}

#[test]
fn refuses_rp2040_rp2350_family_mismatch_and_bad_uf2_without_writing() {
    let tmp = TempDir::new("mismatch");
    let rp2040_dir = tmp.path().join("RPI-RP2");
    let rp2350_dir = tmp.path().join("RP2350");
    fs::create_dir_all(&rp2040_dir).unwrap();
    fs::create_dir_all(&rp2350_dir).unwrap();
    fs::write(rp2040_dir.join(INFO_UF2_FILENAME), RP2040_INFO_UF2).unwrap();
    fs::write(rp2350_dir.join(INFO_UF2_FILENAME), RP2350_INFO_UF2).unwrap();

    let rp2040_img = make_rp2040_image(2);
    let rp2350_img = make_rp2350_image(2);

    // RP2350 image on RP2040 drive -> WrongChip
    let mut f2040 = RpDriveFlasher::open(&rp2040_dir)
        .expect("open rp2040")
        .with_wait_for_vanish(false);
    let err = f2040
        .write(&rp2350_img, WriteMode::EraseAll, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::WrongChip);
    assert!(!rp2040_dir.join(UF2_TARGET_FILENAME).exists());

    // RP2040 image on RP2350 drive -> WrongChip
    let mut f2350 = RpDriveFlasher::open(&rp2350_dir)
        .expect("open rp2350")
        .with_wait_for_vanish(false);
    let err = f2350
        .write(&rp2040_img, WriteMode::EraseAll, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::WrongChip);
    assert!(!rp2350_dir.join(UF2_TARGET_FILENAME).exists());

    // Spoofed VerifiedImage claiming Rp2350 but carrying RP2040 UF2 blocks -> BadUf2Family via check_uf2
    let spoofed = VerifiedImage {
        board: "pico2".into(),
        chip: Family::Rp2350,
        version: None,
        signed: false,
        min_flash: 4 << 20,
        psram: PsramRequirement::None,
        payload: rp2040_img.payload.clone(),
    };
    let err = f2350
        .write(&spoofed, WriteMode::EraseAll, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::BadUf2Family);
    assert!(!rp2350_dir.join(UF2_TARGET_FILENAME).exists());

    // Non-UF2 payload -> BadImage
    let esp_img = VerifiedImage {
        board: "esp32s3-feather".into(),
        chip: Family::Esp32s3,
        version: None,
        signed: false,
        min_flash: 4 << 20,
        psram: PsramRequirement::None,
        payload: VerifiedPayload::EspMerged {
            file: "esp.bin".into(),
            offset: 0,
            data: vec![0xe9; 64],
            sha256: "0".repeat(64),
        },
    };
    let err = f2350
        .write(&esp_img, WriteMode::EraseAll, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::BadImage);
    assert!(!rp2350_dir.join(UF2_TARGET_FILENAME).exists());
}

#[test]
fn writes_uf2_to_temp_dir_with_progress_and_no_op_verify() {
    let tmp = TempDir::new("write-temp");
    fs::write(tmp.path().join(INFO_UF2_FILENAME), RP2350_INFO_UF2).unwrap();

    let img = make_rp2350_image(5); // 6 blocks = 3072 bytes (E10 + 5 data blocks)
    let expected = img.uf2_bytes().unwrap().to_vec();

    let mut flasher = RpDriveFlasher::open(tmp.path())
        .expect("open temp drive")
        .with_chunk_size(2 * UF2_BLOCK_SIZE)
        .with_wait_for_vanish(false);

    assert_eq!(flasher.family(), Family::Rp2350);
    let info = flasher.identify().expect("identify");
    assert_eq!(info.family, Family::Rp2350);
    assert_eq!(info.chip_id, None);
    assert_eq!(info.flash_bytes, None);

    let mut events: Vec<Progress> = Vec::new();
    flasher
        .write(&img, WriteMode::EraseAll, &mut |p| events.push(p))
        .expect("write to temp dir");

    assert_eq!(events.len(), 3);
    assert_eq!(events[0].stage, ProgressStage::Writing);
    assert_eq!(events[0].done, 1024);
    assert_eq!(events[1].done, 2048);
    assert_eq!(events[2].done, expected.len() as u64);
    assert_eq!(events[2].total, expected.len() as u64);
    assert_eq!(events[2].label.as_deref(), Some(UF2_TARGET_FILENAME));

    let written = fs::read(tmp.path().join(UF2_TARGET_FILENAME)).expect("read plisp.uf2");
    assert_eq!(written, expected);

    // verify() is a documented no-op for the drive route.
    flasher.verify(&img).expect("verify no-op");
}

#[test]
fn real_temp_dir_write_and_restart_wait_for_vanish() {
    let tmp = TempDir::new("real-vanish");
    let info_path = tmp.path().join(INFO_UF2_FILENAME);
    let uf2_path = tmp.path().join(UF2_TARGET_FILENAME);
    fs::write(&info_path, RP2040_INFO_UF2).unwrap();

    let img = make_rp2040_image(4);
    let expected = img.uf2_bytes().unwrap().to_vec();
    let expected_len = expected.len() as u64;

    // Simulate the ROM unmounting INFO_UF2.TXT once plisp.uf2 lands on disk.
    let info_clone = info_path.clone();
    let uf2_clone = uf2_path.clone();
    let remover = thread::spawn(move || {
        for _ in 0..200 {
            if fs::metadata(&uf2_clone)
                .map(|m| m.len() == expected_len)
                .unwrap_or(false)
            {
                let _ = fs::remove_file(&info_clone);
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
    });

    let mut flasher = RpDriveFlasher::open(tmp.path())
        .expect("open")
        .with_poll_interval(Duration::from_millis(5))
        .with_vanish_timeout(Duration::from_secs(2));

    flasher
        .write(&img, WriteMode::PartsOnly, &mut |_| {})
        .expect("write with vanish wait");
    assert!(flasher.has_vanished());
    flasher.verify(&img).expect("verify no-op");
    flasher.restart().expect("restart confirms vanish");

    remover.join().expect("remover thread");
    assert_eq!(fs::read(&uf2_path).expect("read plisp.uf2"), expected);
}

#[test]
fn tolerates_not_found_broken_pipe_and_eio_on_close_when_drive_vanishes() {
    let img = make_rp2350_image(3);
    let expected = img.uf2_bytes().unwrap().to_vec();

    let mut cases: Vec<(&str, FinishErrSpec, usize)> = vec![
        (
            "NotFound immediate",
            FinishErrSpec::Kind(io::ErrorKind::NotFound),
            0,
        ),
        (
            "BrokenPipe delayed",
            FinishErrSpec::Kind(io::ErrorKind::BrokenPipe),
            3,
        ),
    ];
    #[cfg(unix)]
    {
        cases.push(("EIO (5) immediate", FinishErrSpec::RawOs(5), 0));
        cases.push(("ENXIO (6) delayed", FinishErrSpec::RawOs(6), 2));
        cases.push(("ENODEV (19) immediate", FinishErrSpec::RawOs(19), 0));
    }

    for (name, err_spec, delay_polls) in cases {
        let mut st = mock_state(RP2350_INFO_UF2);
        st.finish_err = Some(err_spec);
        st.vanish_on_finish = true;
        st.vanish_after_polls.store(delay_polls, Ordering::SeqCst);
        let received = st.received.clone();

        let mut flasher = RpDriveFlasher::with_io("/mock/RP2350", MockDriveIo { state: st })
            .expect("open mock")
            .with_poll_interval(Duration::from_millis(2))
            .with_vanish_timeout(Duration::from_millis(500));

        flasher
            .write(&img, WriteMode::EraseAll, &mut |_| {})
            .unwrap_or_else(|e| panic!("{name}: expected vanish tolerance, got {e}"));
        assert!(flasher.has_vanished(), "{name}: should mark vanished");
        flasher.verify(&img).expect("verify no-op");
        flasher.restart().expect("restart confirms vanish");
        assert_eq!(
            *received.lock().unwrap(),
            expected,
            "{name}: payload mismatch"
        );
    }
}

#[test]
fn tolerates_vanish_on_final_chunk_but_rejects_mid_write_and_non_vanish_errors() {
    assert!(is_expected_vanish_error(&io::Error::new(
        io::ErrorKind::NotFound,
        "gone"
    )));
    assert!(is_expected_vanish_error(&io::Error::new(
        io::ErrorKind::BrokenPipe,
        "broken pipe"
    )));
    assert!(!is_expected_vanish_error(&io::Error::new(
        io::ErrorKind::PermissionDenied,
        "denied"
    )));

    let img = make_rp2040_image(4); // 2048 bytes -> 4 chunks of 512 bytes

    // 1. Final chunk (index 3) returns BrokenPipe and drive vanishes -> tolerated.
    let mut st_last = mock_state(RP2040_INFO_UF2);
    st_last.write_fail_at_chunk = Some(3);
    st_last.write_err_kind = Some(io::ErrorKind::BrokenPipe);
    st_last.vanish_on_finish = true;
    let mut f_last = RpDriveFlasher::with_io("/mock/RPI-RP2", MockDriveIo { state: st_last })
        .unwrap()
        .with_chunk_size(UF2_BLOCK_SIZE)
        .with_poll_interval(Duration::from_millis(2))
        .with_vanish_timeout(Duration::from_millis(100));
    f_last
        .write(&img, WriteMode::EraseAll, &mut |_| {})
        .expect("final chunk vanish tolerated");
    assert!(f_last.has_vanished());

    // 2. Mid-write chunk (index 1) returns BrokenPipe -> MUST FAIL with Gone!
    let mut st_mid = mock_state(RP2040_INFO_UF2);
    st_mid.write_fail_at_chunk = Some(1);
    st_mid.write_err_kind = Some(io::ErrorKind::BrokenPipe);
    st_mid.vanish_on_finish = true;
    let mut f_mid = RpDriveFlasher::with_io("/mock/RPI-RP2", MockDriveIo { state: st_mid })
        .unwrap()
        .with_chunk_size(UF2_BLOCK_SIZE);
    let err = f_mid
        .write(&img, WriteMode::EraseAll, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::Gone);

    // 3. PermissionDenied on close -> MUST FAIL with Io even if drive disappears.
    let mut st_perm = mock_state(RP2040_INFO_UF2);
    st_perm.finish_err = Some(FinishErrSpec::Kind(io::ErrorKind::PermissionDenied));
    st_perm.vanish_on_finish = true;
    let mut f_perm = RpDriveFlasher::with_io("/mock/RPI-RP2", MockDriveIo { state: st_perm })
        .unwrap()
        .with_vanish_timeout(Duration::from_millis(50));
    let err = f_perm
        .write(&img, WriteMode::EraseAll, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::Io);

    // 4. NotFound on close when drive DOES NOT vanish -> MUST FAIL with Io!
    let mut st_still_there = mock_state(RP2040_INFO_UF2);
    st_still_there.finish_err = Some(FinishErrSpec::Kind(io::ErrorKind::NotFound));
    st_still_there.vanish_on_finish = false;
    let mut f_still = RpDriveFlasher::with_io(
        "/mock/RPI-RP2",
        MockDriveIo {
            state: st_still_there,
        },
    )
    .unwrap()
    .with_poll_interval(Duration::from_millis(2))
    .with_vanish_timeout(Duration::from_millis(20));
    let err = f_still
        .write(&img, WriteMode::EraseAll, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::Io);

    // 5. Clean write when drive never vanishes -> write() times out with Io, restart() fails with Io.
    let mut st_stuck = mock_state(RP2040_INFO_UF2);
    st_stuck.vanish_on_finish = false;
    let mut f_stuck = RpDriveFlasher::with_io("/mock/RPI-RP2", MockDriveIo { state: st_stuck })
        .unwrap()
        .with_poll_interval(Duration::from_millis(2))
        .with_vanish_timeout(Duration::from_millis(20));
    let err = f_stuck
        .write(&img, WriteMode::EraseAll, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::Io);
    let err = f_stuck.restart().unwrap_err();
    assert_eq!(err.code, BudErrorCode::Io);
}

#[test]
fn drive_copy_refuses_the_old_counted_e10_form_but_picoboot_images_stay_valid() {
    let tmp = TempDir::new("e10-counted");
    let dir = tmp.path().join("RP2350");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(INFO_UF2_FILENAME), RP2350_INFO_UF2).unwrap();

    // The form we wrote before picotool's: the lead block numbered into the file (0..n of n).
    let e10 = [0xefu8; 256];
    let payload = [0x23u8; 256];
    let old = make_uf2(&[
        (UF2_FAMILY_ABSOLUTE, 0x10ff_ff00, e10.as_slice()),
        (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE, payload.as_slice()),
        (
            UF2_FAMILY_RP2350_ARM_S,
            RP_FLASH_BASE + 256,
            payload.as_slice(),
        ),
    ]);
    let img = verify_unsigned_uf2("pico2", "pico2.uf2", old, 4 << 20).expect("old form verifies");

    let mut f = RpDriveFlasher::open(&dir)
        .expect("open rp2350")
        .with_wait_for_vanish(false);
    let err = f.write(&img, WriteMode::EraseAll, &mut |_| {}).unwrap_err();
    assert_eq!(err.code, BudErrorCode::BadUf2);
    assert!(err.detail.contains("never reboots"), "{}", err.detail);
    assert!(!dir.join(UF2_TARGET_FILENAME).exists());
}
