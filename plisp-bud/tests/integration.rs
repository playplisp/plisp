//! Cross-module end-to-end integration tests for `plisp-bud`.
//!
//! Exercises the full pipeline across modules:
//! `read_index` -> `read_manifest` -> `pick_image` -> `check_file` ->
//! `check_uf2` / `check_esp_segments_layout` / `verify_manifest_image` ->
//! `FakeEspRom` / `FakePicoboot` / `FakeDrive`, including cable-cut recovery,
//! `--rebud` NVS preservation, and hardware capability gating.

#![cfg(has_bud_fixtures)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use plisp_bud::error::{BudError, BudErrorCode};
use plisp_bud::esp_image::{ESP_NVS_LEN, ESP_NVS_OFFSET, check_esp_segments_layout};
use plisp_bud::fakes::{BootState, EspMode, FakeDrive, FakeEspRom, FakePicoboot};
use plisp_bud::flasher::{Flasher, PicobootOps};
use plisp_bud::manifest::{
    Manifest, PickQuery, check_file, pick_image, read_index, read_manifest, verify_manifest_image,
};
use plisp_bud::minisign::{PublicKey, parse_public_key};
use plisp_bud::types::{Family, ImageKind, ProgressStage, VerifiedPayload, WriteMode};
use plisp_bud::uf2::check_uf2;

const MIB: u64 = 1024 * 1024;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/test/fixtures/firmware")
}

fn load_signed_test_manifest(root: &Path) -> (Vec<PublicKey>, Manifest) {
    let key_text = fs::read_to_string(root.join("test-key.pub")).expect("test-key.pub");
    let keys = vec![parse_public_key(&key_text).expect("valid test public key")];

    let index_bytes = fs::read(root.join("index.json")).expect("index.json");
    let index_sig = fs::read_to_string(root.join("index.json.sig")).expect("index.json.sig");
    let index = read_index(&index_bytes, &index_sig, &keys, 0).expect("signed index.json");

    let manifest_rel = format!("{}/manifest.json", index.latest);
    let manifest_sig_rel = format!("{}/manifest.json.sig", index.latest);
    let manifest_bytes = fs::read(root.join(&manifest_rel)).expect("manifest.json");
    let manifest_sig = fs::read_to_string(root.join(&manifest_sig_rel)).expect("manifest.json.sig");
    let manifest = read_manifest(&manifest_bytes, &manifest_sig, &keys, &index.latest)
        .expect("signed manifest.json");

    (keys, manifest)
}

fn file_loader(rel_dir: &Path) -> impl FnMut(&str) -> Result<Vec<u8>, BudError> + '_ {
    move |rel: &str| {
        let path = rel_dir.join(rel);
        fs::read(&path)
            .map_err(|e| BudError::new(BudErrorCode::Io, format!("{}: {e}", path.display())))
    }
}

#[test]
fn e2e_signed_manifest_to_fake_esp_rom_fresh_and_rebud_preserves_nvs() {
    let root = fixtures_dir();
    let (_keys, manifest) = load_signed_test_manifest(&root);
    let rel_dir = root.join(&manifest.version);

    let mut esp = FakeEspRom::new().with_mac("70:04:1D:CD:2C:A8");
    // Seed NVS (0x9000..0xD000) with simulated Wi-Fi / pairing state.
    let nvs_start = ESP_NVS_OFFSET as usize;
    let nvs_end = nvs_start + ESP_NVS_LEN as usize;
    esp.mem[nvs_start..nvs_start + 64].fill(0xA5);

    let info = esp.identify().expect("identify ESP32-S3");
    assert_eq!(info.family, Family::Esp32s3);
    assert_eq!(info.chip_id.as_deref(), Some("70041dcd2ca8"));

    // Default kind order prefers `esp-parts` over `esp-merged` so NVS is preserved.
    let query = PickQuery::from_chip_info("esp32s3-feather", &info);
    let chosen = pick_image(&manifest, &query, &[]).expect("pick esp32s3-feather");
    assert_eq!(chosen.kind, ImageKind::EspParts);

    for part in &chosen.parts {
        let bytes = fs::read(rel_dir.join(&part.file)).expect("read part");
        check_file(&part.file, part.size, &part.sha256, &bytes).expect("check_file");
    }

    let verified = verify_manifest_image(&manifest, chosen, file_loader(&rel_dir))
        .expect("verify_manifest_image");
    verified.check_chip(&info).expect("check_chip");

    let seg_layout: Vec<(u32, usize)> = verified
        .esp_segments()
        .expect("esp segments")
        .into_iter()
        .map(|(off, data)| (off, data.len()))
        .collect();
    check_esp_segments_layout(&seg_layout, info.flash_bytes.unwrap(), true)
        .expect("esp-parts layout must preserve NVS");

    // Rebud (`PartsOnly`) writes all 5 segments while keeping NVS intact.
    let mut stages = Vec::new();
    esp.write(&verified, WriteMode::PartsOnly, &mut |p| {
        stages.push(p.stage);
    })
    .expect("rebud write");
    assert!(stages.contains(&ProgressStage::Writing));
    assert!(!stages.contains(&ProgressStage::Erasing));
    assert!(
        esp.mem[nvs_start..nvs_start + 64]
            .iter()
            .all(|&b| b == 0xA5)
    );

    esp.verify(&verified).expect("verify");
    esp.restart().expect("restart into recovery");
    assert_eq!(esp.mode, EspMode::Recovery);
    assert_eq!(esp.fw_boot(true).expect("fw-boot"), BootState::New);
    assert_eq!(esp.describe().expect("describe"), BootState::Valid);

    // Fresh bud (`EraseAll`) wipes NVS and writes every segment cleanly.
    esp.replug();
    esp.write(&verified, WriteMode::EraseAll, &mut |_| {})
        .expect("fresh bud EraseAll");
    assert!(esp.mem[nvs_start..nvs_end].iter().all(|&b| b == 0xFF));
    esp.verify(&verified).expect("verify after EraseAll");
    esp.restart().expect("restart after EraseAll");
    assert_eq!(esp.fw_boot(false).expect("fw-boot"), BootState::New);
    assert_eq!(esp.describe().expect("describe"), BootState::Valid);
}

#[test]
fn e2e_esp_rom_cable_cut_recovery_and_replug() {
    let root = fixtures_dir();
    let (_keys, manifest) = load_signed_test_manifest(&root);
    let rel_dir = root.join(&manifest.version);

    let mut esp = FakeEspRom::new().with_cut_at(Some(400));
    let info = esp.identify().expect("identify");
    let chosen = pick_image(
        &manifest,
        &PickQuery::from_chip_info("esp32s3-feather", &info),
        &[ImageKind::EspParts],
    )
    .expect("pick");
    let verified = verify_manifest_image(&manifest, chosen, file_loader(&rel_dir)).expect("verify");

    let err = esp
        .write(&verified, WriteMode::EraseAll, &mut |_| {})
        .expect_err("mid-write cable cut must fail with Gone");
    assert_eq!(err.code, BudErrorCode::Gone);
    assert!(!esp.connected);

    // User replugs the board; it boots back into ROM download mode and completes cleanly.
    esp.replug();
    let info2 = esp.identify().expect("identify after replug");
    verified.check_chip(&info2).expect("check_chip");
    esp.write(&verified, WriteMode::EraseAll, &mut |_| {})
        .expect("retry write");
    esp.verify(&verified).expect("verify after retry");
    esp.restart().expect("restart after retry");
    assert_eq!(esp.fw_boot(true).expect("fw-boot"), BootState::New);
    assert_eq!(esp.describe().expect("describe"), BootState::Valid);
}

#[test]
fn e2e_signed_manifest_to_fake_picoboot_rp2350_and_rp2040() {
    let root = fixtures_dir();
    let (_keys, manifest) = load_signed_test_manifest(&root);
    let rel_dir = root.join(&manifest.version);

    // 1. RP2350 (pico2, includes leading E10 absolute block)
    let mut pico2_dev = FakePicoboot::new(Family::Rp2350);
    let info2 = pico2_dev.identify().expect("identify rp2350");
    let chosen2 = pick_image(
        &manifest,
        &PickQuery::from_chip_info("pico2", &info2),
        &[ImageKind::Uf2],
    )
    .expect("pick pico2");
    let uf2_bytes2 = fs::read(rel_dir.join(chosen2.file.as_deref().unwrap())).expect("read pico2");
    chosen2.check_bytes(&uf2_bytes2).expect("check_file pico2");
    let summary2 = check_uf2(&uf2_bytes2, Family::Rp2350).expect("check_uf2 pico2");
    assert!(summary2.has_e10_block);

    let verified2 =
        verify_manifest_image(&manifest, chosen2, file_loader(&rel_dir)).expect("verify pico2");
    verified2.check_chip(&info2).expect("check_chip rp2350");

    let mut stages2 = Vec::new();
    pico2_dev
        .write(&verified2, WriteMode::EraseAll, &mut |p| {
            stages2.push(p.stage)
        })
        .expect("picoboot write rp2350");
    assert!(stages2.contains(&ProgressStage::Writing));
    pico2_dev
        .verify(&verified2)
        .expect("picoboot verify rp2350");
    pico2_dev.restart().expect("picoboot restart rp2350");
    assert!(!pico2_dev.in_bootsel);

    // 2. RP2040 (pico) via PicobootOps::flash_uf2
    let mut pico_dev = FakePicoboot::new(Family::Rp2040);
    let info1 = pico_dev.identify().expect("identify rp2040");
    let chosen1 = pick_image(
        &manifest,
        &PickQuery::from_chip_info("pico", &info1),
        &[ImageKind::Uf2],
    )
    .expect("pick pico");
    let verified1 =
        verify_manifest_image(&manifest, chosen1, file_loader(&rel_dir)).expect("verify pico");
    let cancel = AtomicBool::new(false);
    let flashed_info = pico_dev
        .flash_uf2(
            verified1.uf2_bytes().expect("uf2 bytes"),
            true,
            true,
            &cancel,
            &mut |_| {},
        )
        .expect("flash_uf2 rp2040");
    assert_eq!(flashed_info.family, Family::Rp2040);
    assert!(flashed_info.format_chip_id_line().is_some());
    assert!(!pico_dev.in_bootsel);

    // Cross-chip safety: pico UF2 must be refused on RP2350.
    let mut pico2_again = FakePicoboot::new(Family::Rp2350);
    let info2_again = pico2_again.identify().expect("identify");
    assert_eq!(
        verified1.check_chip(&info2_again).unwrap_err().code,
        BudErrorCode::WrongChip
    );
    let err = pico2_again
        .write(&verified1, WriteMode::EraseAll, &mut |_| {})
        .expect_err("rp2040 image on rp2350 must fail");
    assert_eq!(err.code, BudErrorCode::BadUf2Family);
}

#[test]
fn e2e_signed_manifest_to_fake_drive_rp2040_and_rp2350() {
    let root = fixtures_dir();
    let (_keys, manifest) = load_signed_test_manifest(&root);
    let rel_dir = root.join(&manifest.version);

    for (board, family, flash_bytes) in [
        ("pico", Family::Rp2040, 2 * MIB),
        ("pico2", Family::Rp2350, 4 * MIB),
    ] {
        let mut drive = FakeDrive::new(family);
        let mut info = drive.identify().expect("identify BOOTSEL drive");
        // INFO_UF2.TXT does not report flash size; board catalog / user supplies it.
        assert_eq!(info.flash_bytes, None);
        info.flash_bytes = Some(flash_bytes);
        let chosen =
            pick_image(&manifest, &PickQuery::from_chip_info(board, &info), &[]).expect("pick");
        let verified =
            verify_manifest_image(&manifest, chosen, file_loader(&rel_dir)).expect("verify");
        verified.check_chip(&info).expect("check_chip");

        assert!(matches!(verified.payload, VerifiedPayload::Uf2 { .. }));
        drive
            .write(&verified, WriteMode::EraseAll, &mut |_| {})
            .expect("write UF2 to FakeDrive");
        drive.verify(&verified).expect("verify FakeDrive");
        drive.restart().expect("restart FakeDrive");
        assert!(!drive.present);
        assert_eq!(drive.identify().unwrap_err().code, BudErrorCode::Gone);
    }
}

#[test]
fn e2e_manifest_hardware_gating_psram_and_flash_ceiling() {
    let root = fixtures_dir();
    let (_keys, manifest) = load_signed_test_manifest(&root);

    // 4 MiB flash fails `esp32s3-psram-only` (requires 8 MiB flash + PSRAM).
    let mut small_flash = FakeEspRom::new().with_flash_bytes(4 * MIB);
    let info_small = small_flash.identify().unwrap();
    let err = pick_image(
        &manifest,
        &PickQuery::from_chip_info("esp32s3-psram-only", &info_small),
        &[],
    )
    .unwrap_err();
    assert_eq!(err.code, BudErrorCode::TooLittleFlash);

    // 8 MiB flash without PSRAM fails with NeedsPsram.
    let mut no_psram = FakeEspRom::new()
        .with_flash_bytes(8 * MIB)
        .with_psram_bytes(0);
    let info_no_psram = no_psram.identify().unwrap();
    let err = pick_image(
        &manifest,
        &PickQuery::from_chip_info("esp32s3-psram-only", &info_no_psram),
        &[],
    )
    .unwrap_err();
    assert_eq!(err.code, BudErrorCode::NeedsPsram);

    // 8 MiB flash + 2 MiB PSRAM passes both pick_image and check_chip.
    let mut ok_board = FakeEspRom::new()
        .with_flash_bytes(8 * MIB)
        .with_psram_bytes(2 * MIB);
    let info_ok = ok_board.identify().unwrap();
    let chosen = pick_image(
        &manifest,
        &PickQuery::from_chip_info("esp32s3-psram-only", &info_ok),
        &[],
    )
    .expect("8 MiB + PSRAM should succeed");
    assert_eq!(chosen.board, "esp32s3-psram-only");
}
