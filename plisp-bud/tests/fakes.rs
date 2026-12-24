//! Unit tests for `plisp-bud::fakes` (`FakeEspRom`, `FakePicoboot`, `FakeDrive`)
//! and ESP image verification edge cases (`plisp-bud::esp_image`).

use std::sync::atomic::AtomicBool;

use plisp_bud::error::BudErrorCode;
use plisp_bud::esp_image::{
    ESP_CHIP_ID_ESP32, ESP_CHIP_ID_ESP32C3, ESP_CHIP_ID_ESP32S3, ESP_IMAGE_MAGIC, ESP_NVS_OFFSET,
    ESP_SECTOR_SIZE, ESP32S3_BOOTLOADER_OFFSET, ESP32S3_MAIN_OFFSET, ESP32S3_OTADATA_OFFSET,
    ESP32S3_PARTITIONS_OFFSET, ESP32S3_RECOVERY_OFFSET, PartsFile, check_esp_image_header,
    check_esp_merged_header, check_esp_segments_layout, overlaps_nvs, parse_esp_image_header,
    verify_unsigned_esp_merged,
};
use plisp_bud::fakes::{BootState, EspMode, FakeDrive, FakeEspRom, FakePicoboot};
use plisp_bud::flasher::{Flasher, OtpRowSpec, PicobootOps};
use plisp_bud::manifest::sha256_hex;
use plisp_bud::types::{
    Family, Progress, ProgressStage, PsramRequirement, VerifiedImage, VerifiedPayload,
    VerifiedSegment, WriteMode,
};
use plisp_bud::uf2::{
    RP_FLASH_BASE, UF2_BLOCK_SIZE, UF2_FAMILY_ABSOLUTE, UF2_FAMILY_RP2040, UF2_FAMILY_RP2350_ARM_S,
    UF2_FLAG_FAMILY_ID_PRESENT, UF2_MAGIC_END, UF2_MAGIC_START0, UF2_MAGIC_START1,
    verify_unsigned_uf2,
};

fn make_esp_header(chip_id: u16, segment_count: u8) -> Vec<u8> {
    let mut b = vec![0xAAu8; 64];
    b[0] = ESP_IMAGE_MAGIC;
    b[1] = segment_count;
    b[12..14].copy_from_slice(&chip_id.to_le_bytes());
    b
}

fn make_esp_parts_image(chip: Family) -> VerifiedImage {
    let chip_id = match chip {
        Family::Esp32 => ESP_CHIP_ID_ESP32,
        Family::Esp32c3 => ESP_CHIP_ID_ESP32C3,
        _ => ESP_CHIP_ID_ESP32S3,
    };
    let boot = make_esp_header(chip_id, 2);
    let parts = vec![0x11u8; 96];
    let otadata = vec![0x22u8; 256];
    let recovery = vec![0x33u8; 128];
    let main = vec![0x44u8; 256];

    let seg = |file: &str, offset: u32, data: Vec<u8>| VerifiedSegment {
        file: file.into(),
        offset,
        sha256: sha256_hex(&data),
        data,
    };

    VerifiedImage {
        board: "esp32s3-feather".into(),
        chip,
        version: Some("0.1.0".into()),
        signed: true,
        min_flash: 4 << 20,
        psram: PsramRequirement::Optional,
        payload: VerifiedPayload::EspParts(vec![
            seg("bootloader.bin", ESP32S3_BOOTLOADER_OFFSET, boot),
            seg("partitions.bin", ESP32S3_PARTITIONS_OFFSET, parts),
            seg("otadata.bin", ESP32S3_OTADATA_OFFSET, otadata),
            seg("recovery.bin", ESP32S3_RECOVERY_OFFSET, recovery),
            seg("main.bin", ESP32S3_MAIN_OFFSET, main),
        ]),
    }
}

fn make_uf2_bytes(blocks: &[(u32, u32, &[u8])]) -> Vec<u8> {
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

fn make_rp2350_image(blocks: usize) -> VerifiedImage {
    let data_payload = [0x5Au8; 256];
    let spec: Vec<(u32, u32, &[u8])> = (0..blocks)
        .map(|i| {
            (
                UF2_FAMILY_RP2350_ARM_S,
                RP_FLASH_BASE + (i as u32) * 256,
                &data_payload[..],
            )
        })
        .collect();
    // The E10 lead block as picotool elf2uf2 writes it: block 0 of 2, flags 0xa000, 0xef
    // payload, IGNORE_BLOCK tag; the image blocks follow, numbered 0..n-1 of n.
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
    bytes.extend(make_uf2_bytes(&spec));
    verify_unsigned_uf2("pico2", "pico2.uf2", bytes, 4 << 20).expect("valid rp2350 uf2")
}

fn make_rp2040_image(blocks: usize) -> VerifiedImage {
    let data_payload = [0x3Cu8; 256];
    let spec: Vec<(u32, u32, &[u8])> = (0..blocks)
        .map(|i| {
            (
                UF2_FAMILY_RP2040,
                RP_FLASH_BASE + (i as u32) * 256,
                data_payload.as_slice(),
            )
        })
        .collect();
    let bytes = make_uf2_bytes(&spec);
    verify_unsigned_uf2("pico", "pico.uf2", bytes, 2 << 20).expect("valid rp2040 uf2")
}

// ============================================================================
// FakeEspRom tests
// ============================================================================

#[test]
fn fake_esp_rom_full_bud_lifecycle_and_nvs_preservation() {
    let mut esp = FakeEspRom::new();
    // Seed NVS (0x9000..0xD000) with user state.
    esp.mem[ESP_NVS_OFFSET as usize..ESP_NVS_OFFSET as usize + 16].fill(0x5A);

    let info = esp.identify().unwrap();
    assert_eq!(info.family, Family::Esp32s3);
    assert_eq!(info.chip_id.as_deref(), Some("a0b1c2d3e4f5"));

    let img = make_esp_parts_image(Family::Esp32s3);
    let mut progress_events = Vec::new();
    esp.write(&img, WriteMode::PartsOnly, &mut |p| progress_events.push(p))
        .unwrap();
    assert!(!progress_events.is_empty());
    assert!(
        progress_events
            .iter()
            .all(|p| p.stage == ProgressStage::Writing)
    );
    // NVS must be untouched under PartsOnly (--rebud).
    assert!(
        esp.mem[ESP_NVS_OFFSET as usize..ESP_NVS_OFFSET as usize + 16]
            .iter()
            .all(|&b| b == 0x5A)
    );

    esp.verify(&img).unwrap();
    esp.restart().unwrap();
    assert_eq!(esp.mode, EspMode::Recovery);

    // Writing after restart fails with NotRom.
    let err = esp
        .write(&img, WriteMode::PartsOnly, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::NotRom);

    assert_eq!(esp.fw_boot(true).unwrap(), BootState::New);
    assert_eq!(esp.mode, EspMode::Main);
    assert_eq!(esp.describe().unwrap(), BootState::Valid);
    assert_eq!(
        esp.ops,
        vec![
            "detect",
            "write",
            "verify",
            "restart",
            "fw-boot trial",
            "describe"
        ]
    );

    // EraseAll wipes NVS back to 0xFF.
    esp.replug();
    esp.write(&img, WriteMode::EraseAll, &mut |_| {}).unwrap();
    assert!(
        esp.mem[ESP_NVS_OFFSET as usize..ESP_NVS_OFFSET as usize + 16]
            .iter()
            .all(|&b| b == 0xFF)
    );
}

#[test]
fn fake_esp_rom_cut_at_and_replug_recovery() {
    let mut esp = FakeEspRom::new().with_cut_at(Some(100));
    let img = make_esp_parts_image(Family::Esp32s3);

    let err = esp
        .write(&img, WriteMode::PartsOnly, &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::Gone);
    assert!(!esp.connected);

    // Subsequent calls while disconnected fail with Gone.
    assert_eq!(esp.identify().unwrap_err().code, BudErrorCode::Gone);

    // Replug clears cut_at and returns to ROM mode.
    esp.replug();
    assert!(esp.connected);
    esp.write(&img, WriteMode::PartsOnly, &mut |_| {}).unwrap();
    esp.verify(&img).unwrap();
}

#[test]
fn fake_esp_rom_rejects_wrong_chip_uf2_and_injected_verify_fail() {
    let mut esp = FakeEspRom::new();
    let wrong_chip = make_esp_parts_image(Family::Esp32c3);
    assert_eq!(
        esp.write(&wrong_chip, WriteMode::PartsOnly, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::WrongChip
    );

    let uf2 = make_rp2350_image(2);
    let mut esp2 = FakeEspRom::new().with_family(Family::Rp2350);
    assert_eq!(
        esp2.write(&uf2, WriteMode::PartsOnly, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::BadImage
    );

    let ok_img = make_esp_parts_image(Family::Esp32s3);
    esp.force_verify_fail = true;
    esp.write(&ok_img, WriteMode::PartsOnly, &mut |_| {})
        .unwrap();
    assert_eq!(esp.verify(&ok_img).unwrap_err().code, BudErrorCode::Verify);
}

// ============================================================================
// FakePicoboot tests
// ============================================================================

#[test]
fn fake_picoboot_flasher_and_picoboot_ops() {
    let mut pico = FakePicoboot::new(Family::Rp2350).with_chip_id("0x1122334455667788");
    let info = pico.identify().unwrap();
    assert_eq!(info.family, Family::Rp2350);
    assert_eq!(info.chip_id.as_deref(), Some("0x1122334455667788"));

    let img = make_rp2350_image(3);
    let mut seen: Vec<Progress> = Vec::new();
    pico.write(&img, WriteMode::EraseAll, &mut |p| seen.push(p))
        .unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(pico.blocks.len(), 3); // E10 block not stored as flash page
    pico.verify(&img).unwrap();
    pico.restart().unwrap();
    assert!(!pico.in_bootsel);

    // Further write after restart fails with NotBootsel.
    assert_eq!(
        pico.write(&img, WriteMode::EraseAll, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::NotBootsel
    );

    // PicobootOps::flash_uf2 + OTP rows.
    let mut pico2 = FakePicoboot::new(Family::Rp2350);
    let cancel = AtomicBool::new(false);
    let otp = OtpRowSpec::parse_json(
        br#"{"rows": [{"row": 64, "value": "0x1234"}, {"row": 65, "value": "0xabcdef", "raw": true}]}"#,
    )
    .unwrap();
    pico2.write_otp_rows(&otp, &cancel).unwrap();
    assert_eq!(pico2.otp_ecc.get(&64), Some(&0x1234));
    assert_eq!(pico2.otp_raw.get(&65), Some(&0x00ab_cdef));

    let uf2_bytes = img.uf2_bytes().unwrap();
    let chip_info = pico2
        .flash_uf2(uf2_bytes, true, true, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(chip_info.family, Family::Rp2350);
    assert!(!pico2.in_bootsel);
}

#[test]
fn fake_picoboot_cancel_and_fault_injection() {
    let mut pico = FakePicoboot::new(Family::Rp2350);
    let img = make_rp2350_image(2);
    let cancelled = AtomicBool::new(true);

    let err = pico
        .flash_uf2(
            img.uf2_bytes().unwrap(),
            true,
            true,
            &cancelled,
            &mut |_| {},
        )
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::Cancelled);

    let otp = OtpRowSpec::parse_json(br#"{"rows": [{"row": 64, "value": 1}]}"#).unwrap();
    assert_eq!(
        pico.write_otp_rows(&otp, &cancelled).unwrap_err().code,
        BudErrorCode::Cancelled
    );

    // Fault injection triggers once and clears.
    let mut pico_fault = FakePicoboot::new(Family::Rp2040)
        .with_fail_next_op(BudErrorCode::Usb, "injected usb stall");
    assert_eq!(pico_fault.chip_id().unwrap_err().code, BudErrorCode::Usb);
    assert!(pico_fault.chip_id().is_ok());

    // RP2040 rejects OTP row programming.
    let active = AtomicBool::new(false);
    assert_eq!(
        pico_fault.write_otp_rows(&otp, &active).unwrap_err().code,
        BudErrorCode::Otp
    );

    // Injected verify failure.
    let mut pico_verify = FakePicoboot::new(Family::Rp2040);
    pico_verify.force_verify_fail = true;
    let rp2040_img = make_rp2040_image(2);
    assert_eq!(
        pico_verify
            .flash_uf2(
                rp2040_img.uf2_bytes().unwrap(),
                true,
                false,
                &active,
                &mut |_| {}
            )
            .unwrap_err()
            .code,
        BudErrorCode::Verify
    );
}

// ============================================================================
// FakeDrive tests
// ============================================================================

#[test]
fn fake_drive_info_uf2_and_vanish_on_write() {
    let mut drive = FakeDrive::new(Family::Rp2350);
    assert!(drive.info_uf2_path().exists());
    assert!(drive.read_info_uf2().unwrap().contains("Board-ID: RP2350"));

    let info = drive.identify().unwrap();
    assert_eq!(info.family, Family::Rp2350);

    let img = make_rp2350_image(2);
    drive
        .write(&img, WriteMode::EraseAll, &mut |_| {})
        .expect("vanish-on-write succeeds");
    assert!(!drive.present);
    assert!(!drive.path().exists());
    assert_eq!(drive.received.as_deref(), img.uf2_bytes());

    // Subsequent identify fails with Gone.
    assert_eq!(drive.identify().unwrap_err().code, BudErrorCode::Gone);
    drive.verify(&img).unwrap();
    drive.restart().unwrap();
}

#[test]
fn fake_drive_no_vanish_keeps_uf2_file_and_checks_chip() {
    let mut drive = FakeDrive::new(Family::Rp2040).with_vanish(false);
    assert!(drive.read_info_uf2().unwrap().contains("Board-ID: RPI-RP2"));

    // Wrong chip rejected.
    let wrong = make_rp2350_image(1);
    assert_eq!(
        drive
            .write(&wrong, WriteMode::EraseAll, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::WrongChip
    );

    let img = make_rp2040_image(2);
    drive.write(&img, WriteMode::EraseAll, &mut |_| {}).unwrap();
    assert!(drive.present);
    assert!(drive.path().join("plisp.uf2").exists());
}

// ============================================================================
// ESP image verification edge cases
// ============================================================================

#[test]
fn esp_image_header_and_merged_edge_cases() {
    // Too short
    assert_eq!(
        parse_esp_image_header(&[ESP_IMAGE_MAGIC; 10])
            .unwrap_err()
            .code,
        BudErrorCode::BadEspImage
    );
    // Segment count 0 and 17
    assert_eq!(
        parse_esp_image_header(&make_esp_header(ESP_CHIP_ID_ESP32S3, 0))
            .unwrap_err()
            .code,
        BudErrorCode::BadEspImage
    );
    assert_eq!(
        parse_esp_image_header(&make_esp_header(ESP_CHIP_ID_ESP32S3, 17))
            .unwrap_err()
            .code,
        BudErrorCode::BadEspImage
    );
    // Non-ESP family
    assert_eq!(
        check_esp_image_header(&make_esp_header(ESP_CHIP_ID_ESP32S3, 1), Family::Rp2350)
            .unwrap_err()
            .code,
        BudErrorCode::WrongChip
    );

    // Classic ESP32 merged binary with 0xFF padding at 0..0x1000
    let mut esp32_merged = vec![0xFFu8; 0x1000 + 64];
    let hdr = make_esp_header(ESP_CHIP_ID_ESP32, 2);
    esp32_merged[0x1000..0x1000 + 64].copy_from_slice(&hdr);
    let parsed = check_esp_merged_header(&esp32_merged, Family::Esp32).unwrap();
    assert_eq!(parsed.family(), Some(Family::Esp32));

    // Empty merged image rejected
    assert_eq!(
        verify_unsigned_esp_merged(
            "esp32s3-feather",
            Family::Esp32s3,
            "merged.bin",
            Vec::new(),
            4 << 20,
            PsramRequirement::None
        )
        .unwrap_err()
        .code,
        BudErrorCode::BadEspImage
    );

    // Merged image larger than min_flash rejected
    let oversized = make_esp_header(ESP_CHIP_ID_ESP32S3, 2);
    assert_eq!(
        verify_unsigned_esp_merged(
            "esp32s3-feather",
            Family::Esp32s3,
            "merged.bin",
            oversized,
            32,
            PsramRequirement::None
        )
        .unwrap_err()
        .code,
        BudErrorCode::TooLittleFlash
    );
}

#[test]
fn esp_segments_layout_and_parts_file_edge_cases() {
    assert!(!overlaps_nvs(0x8000, 0x1000));
    assert!(overlaps_nvs(0x8000, 0x1001));
    assert!(overlaps_nvs(0xC000, 0x1000));
    assert!(!overlaps_nvs(0xD000, 0x1000));

    // Empty segments list
    assert_eq!(
        check_esp_segments_layout(&[], 4 << 20, false)
            .unwrap_err()
            .code,
        BudErrorCode::BadEspImage
    );
    // Zero-length segment
    assert_eq!(
        check_esp_segments_layout(&[(0, 0)], 4 << 20, false)
            .unwrap_err()
            .code,
        BudErrorCode::BadEspImage
    );
    // Unaligned offset
    assert_eq!(
        check_esp_segments_layout(&[(ESP_SECTOR_SIZE + 1, 64)], 4 << 20, false)
            .unwrap_err()
            .code,
        BudErrorCode::BadOffset
    );
    // Exceeds flash limit
    assert_eq!(
        check_esp_segments_layout(&[(0x3F_F000, 0x2000)], 4 << 20, false)
            .unwrap_err()
            .code,
        BudErrorCode::TooLittleFlash
    );

    // PartsFile rejects non-ESP chip and bad UTF-8
    assert_eq!(
        PartsFile::parse_json(&[0xFF, 0xFE]).unwrap_err().code,
        BudErrorCode::BadJson
    );
    assert_eq!(
        PartsFile::parse_json(
            br#"{"board":"pico2","chip":"rp2350","parts":[{"file":"a.bin","offset":0,"size":10,"sha256":"0000000000000000000000000000000000000000000000000000000000000000"}]}"#
        )
        .unwrap_err()
        .code,
        BudErrorCode::WrongChip
    );
}

/// picotool's own `otp load` JSON (json/schemas/otp-schema.json: an object keyed by register
/// names or "<row>:<n>") is refused, never guessed at: an OTP write cannot be undone.
#[test]
fn picotool_register_name_otp_json_is_refused() {
    for doc in [
        r#"{"BOOT_FLAGS0": {"DISABLE_BOOTSEL_USB_PICOBOOT_IFC": "0x1"}}"#,
        r#"{"12:3": {"ecc": true, "value": "0x1234"}}"#,
        r#"{"$schema": "x", "OTP_DATA_CRIT0": "0x1"}"#,
    ] {
        let err = OtpRowSpec::parse_json(doc.as_bytes()).unwrap_err();
        assert_eq!(err.code, BudErrorCode::Otp, "{doc}");
        assert!(err.to_string().contains("picotool"), "{doc}: {err}");
    }
    // Our own numeric format still loads, and out-of-range or malformed rows are refused.
    assert!(OtpRowSpec::parse_json(br#"{"rows": [{"row": 64, "value": 1}]}"#).is_ok());
    assert!(OtpRowSpec::parse_json(br#"{"rows": [{"row": 99999, "value": 1}]}"#).is_err());
    assert!(OtpRowSpec::parse_json(br#"{"rows": [{"row": 64}]}"#).is_err());
}
