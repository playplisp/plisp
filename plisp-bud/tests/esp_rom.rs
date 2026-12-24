#![cfg(feature = "esp")]

use std::borrow::Cow;
use std::io::{self, Read};
use std::time::Duration;

use espflash::connection::ResetAfterOperation;
use espflash::flasher::{DeviceInfo, FlashSize};
use espflash::target::{Chip, XtalFrequency};

use plisp_bud::esp_image::{
    ESP32S3_BOOTLOADER_OFFSET, ESP32S3_MAIN_OFFSET, ESP32S3_OTADATA_OFFSET,
    ESP32S3_PARTITIONS_OFFSET, ESP32S3_RECOVERY_OFFSET,
};
use plisp_bud::esp_rom::{
    BLANK_LOOP_MARKER, BootLogStatus, DOWNLOAD_MODE_MARKER, ESP32C3_RTC_WDT_CONFIG0,
    ESP32C3_RTC_WDT_WPROTECT, ESP32S3_RTC_WDT_CONFIG0, ESP32S3_RTC_WDT_WKEY,
    ESP32S3_RTC_WDT_WPROTECT, ESP32S3_SWD_AUTO_FEED_BIT, ESP32S3_SWD_CONF, ESP32S3_SWD_WKEY,
    ESP32S3_SWD_WPROTECT, EspPortInfo, EspPortKind, EspRomCore, EspRomDriver,
    GENERIC_BRIDGE_USB_IDS, PID_CH340, PID_CH9102, PID_CP2102, PreparedSegment,
    RebudSafeModeConsent, RegisterIo, VID_SILABS, VID_WCH, WATCH_POLL_INTERVAL, chip_to_family,
    classify_boot_log, classify_usb_id, deduplicate_macos_ports, device_info_to_chip_info,
    disarm_esp32c3_wdt, disarm_esp32s3_watchdogs, filter_rom_candidates, is_allowlisted_rom_id,
    is_generic_bridge_id, md5_digest, normalize_serial, parse_psram_from_features,
    peek_blank_loop_from_reader, prepare_write_segments, reset_after_for_family, serials_match,
};
use plisp_bud::types::{
    PID_ESP_USB_SERIAL_JTAG, PID_PLISP_BOARD, VID_ESPRESSIF, VID_PLISP, VerifiedPayload,
    VerifiedSegment,
};
use plisp_bud::{
    BudError, BudErrorCode, ChipInfo, Family, Flasher, Progress, ProgressStage, PsramRequirement,
    VerifiedImage, WriteMode,
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn sample_ports() -> Vec<EspPortInfo> {
    vec![
        EspPortInfo::from_usb(
            "/dev/ttyACM0",
            VID_ESPRESSIF,
            PID_ESP_USB_SERIAL_JTAG,
            Some("70:04:1D:CD:2C:A8".into()),
            Some("Espressif".into()),
            Some("USB JTAG/serial debug unit".into()),
        ),
        EspPortInfo::from_usb(
            "/dev/ttyUSB0",
            VID_WCH,
            PID_CH340,
            None,
            Some("QinHeng".into()),
            Some("USB2.0-Serial".into()),
        ),
        EspPortInfo::from_usb(
            "/dev/ttyUSB1",
            VID_WCH,
            PID_CH9102,
            Some("543210".into()),
            Some("WCH".into()),
            Some("USB Single Serial".into()),
        ),
        EspPortInfo::from_usb(
            "/dev/ttyUSB2",
            VID_SILABS,
            PID_CP2102,
            Some("0001".into()),
            Some("Silicon Labs".into()),
            Some("CP2102 USB to UART Bridge".into()),
        ),
        EspPortInfo::from_usb(
            "/dev/ttyACM1",
            VID_PLISP,
            PID_PLISP_BOARD,
            Some("70041dcd2ca8".into()),
            Some("p'lisp".into()),
            Some("p'lisp board".into()),
        ),
        EspPortInfo::from_usb(
            "/dev/ttyACM2",
            0x2341,
            0x0043,
            Some("ARDUINO123".into()),
            Some("Arduino".into()),
            Some("Arduino Uno".into()),
        ),
        EspPortInfo::other("/dev/ttyS0"),
    ]
}

fn cadr0308_parts_image(out_of_order: bool, psram: PsramRequirement) -> VerifiedImage {
    let mut segs = vec![
        VerifiedSegment {
            file: "bootloader.bin".into(),
            offset: ESP32S3_BOOTLOADER_OFFSET,
            data: vec![0xE9, 0x02, 0x02, 0x20, 0xAA, 0xBB, 0xCC, 0xDD],
            sha256: "0".repeat(64),
        },
        VerifiedSegment {
            file: "partition-table.bin".into(),
            offset: ESP32S3_PARTITIONS_OFFSET,
            data: vec![0xAA; 0x100],
            sha256: "1".repeat(64),
        },
        VerifiedSegment {
            file: "ota_data_initial.bin".into(),
            offset: ESP32S3_OTADATA_OFFSET,
            data: vec![0xFF; 0x2000],
            sha256: "2".repeat(64),
        },
        VerifiedSegment {
            file: "recovery.bin".into(),
            offset: ESP32S3_RECOVERY_OFFSET,
            data: vec![0x11; 0x400],
            sha256: "3".repeat(64),
        },
        VerifiedSegment {
            file: "plisp-main.bin".into(),
            offset: ESP32S3_MAIN_OFFSET,
            data: vec![0x22; 0x800],
            sha256: "4".repeat(64),
        },
    ];
    if out_of_order {
        // Scramble order to verify deterministic ascending sort before single write call.
        segs.swap(0, 4);
        segs.swap(1, 3);
        segs.swap(0, 2);
    }
    VerifiedImage {
        board: "esp32s3-feather".into(),
        chip: Family::Esp32s3,
        version: Some("0.4.0".into()),
        signed: true,
        min_flash: 4 << 20,
        psram,
        payload: VerifiedPayload::EspParts(segs),
    }
}

fn s3_chip_info(flash_bytes: u64, psram_bytes: Option<u64>) -> ChipInfo {
    ChipInfo {
        family: Family::Esp32s3,
        revision: "0.2".into(),
        chip_id: Some("70041dcd2ca8".into()),
        mac: Some("70:04:1D:CD:2C:A8".into()),
        flash_bytes: Some(flash_bytes),
        psram_bytes,
    }
}

// ---------------------------------------------------------------------------
// 1. CADR-0298 §3 Allow-list & Generic Bridge Filtering
// ---------------------------------------------------------------------------

#[test]
fn allow_list_auto_scan_only_touches_303a_1001() {
    assert!(is_allowlisted_rom_id(
        VID_ESPRESSIF,
        PID_ESP_USB_SERIAL_JTAG
    ));
    assert!(!is_allowlisted_rom_id(VID_ESPRESSIF, 0x0002));
    assert!(!is_allowlisted_rom_id(VID_WCH, PID_CH340));
    assert!(!is_allowlisted_rom_id(VID_WCH, PID_CH9102));
    assert!(!is_allowlisted_rom_id(VID_SILABS, PID_CP2102));
    assert!(!is_allowlisted_rom_id(VID_PLISP, PID_PLISP_BOARD));

    for &(vid, pid) in GENERIC_BRIDGE_USB_IDS {
        assert!(is_generic_bridge_id(vid, pid));
        assert_eq!(classify_usb_id(vid, pid), EspPortKind::GenericBridge);
    }

    let ports = sample_ports();
    let auto = filter_rom_candidates(&ports, None);
    assert_eq!(auto.len(), 1);
    assert_eq!(auto[0].port_name, "/dev/ttyACM0");
    assert_eq!(auto[0].kind, EspPortKind::NativeUsbSerialJtag);
}

#[test]
fn generic_bridges_excluded_on_auto_scan_and_allowed_with_explicit_override() {
    let ports = sample_ports();

    // Auto-scan must exclude all three generic bridge chips (CH340, CH9102, CP2102).
    let auto = filter_rom_candidates(&ports, None);
    assert!(auto.iter().all(|p| p.kind != EspPortKind::GenericBridge));

    // Explicit -s PORT override permits each generic bridge individually.
    for (path, expected_vid, expected_pid) in [
        ("/dev/ttyUSB0", VID_WCH, PID_CH340),
        ("/dev/ttyUSB1", VID_WCH, PID_CH9102),
        ("/dev/ttyUSB2", VID_SILABS, PID_CP2102),
    ] {
        let picked = filter_rom_candidates(&ports, Some(path));
        assert_eq!(picked.len(), 1, "expected override match for {path}");
        assert_eq!(picked[0].port_name, path);
        assert_eq!(picked[0].vid, Some(expected_vid));
        assert_eq!(picked[0].pid, Some(expected_pid));
        assert_eq!(picked[0].kind, EspPortKind::GenericBridge);
    }

    // Explicit -s PORT also allows a non-USB serial port if named by the user.
    let explicit_other = filter_rom_candidates(&ports, Some("/dev/ttyS0"));
    assert_eq!(explicit_other.len(), 1);
    assert_eq!(explicit_other[0].kind, EspPortKind::Other);

    // A running p'lisp board (1209:0001) is NOT a ROM candidate even with -s PORT;
    // it requires the --rebud flow (`(board/bootloader!)`).
    let plisp = filter_rom_candidates(&ports, Some("/dev/ttyACM1"));
    assert!(plisp.is_empty());

    // Unknown port path yields empty list.
    assert!(filter_rom_candidates(&ports, Some("/dev/ttyUSB99")).is_empty());
}

#[test]
fn macos_cu_tty_deduplication_keeps_callout_device() {
    let ports = vec![
        EspPortInfo::from_usb(
            "/dev/tty.usbmodem1101",
            VID_ESPRESSIF,
            PID_ESP_USB_SERIAL_JTAG,
            Some("70:04:1D:CD:2C:A8".into()),
            None,
            None,
        ),
        EspPortInfo::from_usb(
            "/dev/cu.usbmodem1101",
            VID_ESPRESSIF,
            PID_ESP_USB_SERIAL_JTAG,
            Some("70:04:1D:CD:2C:A8".into()),
            None,
            None,
        ),
        EspPortInfo::other("/dev/tty.only-tty"),
    ];
    let deduped = deduplicate_macos_ports(ports);
    let names: Vec<&str> = deduped.iter().map(|p| p.port_name.as_str()).collect();
    assert_eq!(names, vec!["/dev/cu.usbmodem1101", "/dev/tty.only-tty"]);
}

// ---------------------------------------------------------------------------
// 2. TB-24-F4: Serial Normalization & Gated Safe-Mode Reset
// ---------------------------------------------------------------------------

#[test]
fn serial_normalization_matches_rom_and_plisp_formats() {
    assert_eq!(normalize_serial("70:04:1D:CD:2C:A8"), "70041dcd2ca8");
    assert_eq!(normalize_serial("70041dcd2ca8"), "70041dcd2ca8");
    assert!(serials_match("70:04:1D:CD:2C:A8", "70041dcd2ca8"));
    assert!(serials_match("AA:BB:CC:DD:EE:FF", "aabbccddeeff"));
    assert!(!serials_match("70:04:1D:CD:2C:A8", "70041dcd2ca9"));
    assert!(!serials_match("", ""));
    assert!(!serials_match(":::", ""));

    let rom_port = EspPortInfo::from_usb(
        "/dev/ttyACM0",
        VID_ESPRESSIF,
        PID_ESP_USB_SERIAL_JTAG,
        Some("70:04:1D:CD:2C:A8".into()),
        None,
        None,
    );
    assert_eq!(rom_port.normalized_serial.as_deref(), Some("70041dcd2ca8"));
    assert!(rom_port.matches_serial("70041dcd2ca8"));
    assert!(rom_port.matches_serial("70:04:1D:CD:2C:A8"));
    assert!(!rom_port.matches_serial("001122334455"));
}

#[test]
fn usb_jtag_reset_consent_strictly_gated_to_rebud_safe_mode_303a_1001() {
    let rom_port = EspPortInfo::from_usb(
        "/dev/ttyACM0",
        VID_ESPRESSIF,
        PID_ESP_USB_SERIAL_JTAG,
        Some("70:04:1D:CD:2C:A8".into()),
        None,
        None,
    );
    let bridge_port = EspPortInfo::from_usb("/dev/ttyUSB0", VID_WCH, PID_CH340, None, None, None);
    let plisp_port = EspPortInfo::from_usb(
        "/dev/ttyACM1",
        VID_PLISP,
        PID_PLISP_BOARD,
        Some("70041dcd2ca8".into()),
        None,
        None,
    );

    // Without --rebud: refused.
    assert_eq!(
        RebudSafeModeConsent::new(rom_port.clone(), false, true)
            .unwrap_err()
            .code,
        BudErrorCode::NotRom
    );
    // Without confirmed safe-mode identity: refused.
    assert_eq!(
        RebudSafeModeConsent::new(rom_port.clone(), true, false)
            .unwrap_err()
            .code,
        BudErrorCode::NotRom
    );
    // Generic bridge even with --rebud + safe_mode: refused.
    assert_eq!(
        RebudSafeModeConsent::new(bridge_port, true, true)
            .unwrap_err()
            .code,
        BudErrorCode::NotRom
    );
    // Running p'lisp 1209:0001 port: refused (must be on 303a:1001 safe mode first).
    assert_eq!(
        RebudSafeModeConsent::new(plisp_port, true, true)
            .unwrap_err()
            .code,
        BudErrorCode::NotRom
    );
    // Confirmed --rebud safe-mode board on 303a:1001: permitted.
    let consent = RebudSafeModeConsent::new(rom_port.clone(), true, true)
        .expect("explicit rebud safe-mode consent");
    assert_eq!(consent.port(), &rom_port);
}

// ---------------------------------------------------------------------------
// 3. TB-24-F1: Blank-Flash Boot-Loop Detection
// ---------------------------------------------------------------------------

#[test]
fn blank_loop_log_detection_handles_real_esp32s3_banners() {
    let blank_banner = b"ESP-ROM:esp32s3-20210327\r\n\
        Build:Mar 27 2021\r\n\
        rst:0x7 (TG0WDT_SYS_RST),boot:0x8 (SPI_FAST_FLASH_BOOT)\r\n\
        Saved PC:0x40043ac8\r\n\
        invalid header: 0xffffffff\r\n\
        invalid header: 0xffffffff\r\n";
    assert_eq!(
        classify_boot_log(blank_banner),
        BootLogStatus::BlankFlashLoop
    );

    let dl_banner = b"ESP-ROM:esp32s3-20210327\r\n\
        Build:Mar 27 2021\r\n\
        rst:0x1 (POWERON),boot:0x0 (DOWNLOAD(USB/UART0))\r\n\
        waiting for download\r\n";
    assert_eq!(
        classify_boot_log(dl_banner),
        BootLogStatus::WaitingForDownload
    );

    // Transition from blank loop into download mode after user presses BOOT+RESET.
    let mut transitioned = Vec::new();
    transitioned.extend_from_slice(blank_banner);
    transitioned.extend_from_slice(dl_banner);
    assert_eq!(
        classify_boot_log(&transitioned),
        BootLogStatus::WaitingForDownload
    );

    // Random firmware output is Unknown.
    assert_eq!(
        classify_boot_log(b"p'lisp recovery ready\r\n"),
        BootLogStatus::Unknown
    );
    assert_eq!(classify_boot_log(b""), BootLogStatus::Unknown);
}

struct ChunkedReader<'a> {
    chunks: &'a [Result<&'a [u8], io::ErrorKind>],
    idx: usize,
}

impl Read for ChunkedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.idx >= self.chunks.len() {
            return Ok(0);
        }
        let item = &self.chunks[self.idx];
        self.idx += 1;
        match item {
            Ok(bytes) => {
                let n = bytes.len().min(buf.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                Ok(n)
            }
            Err(kind) => Err(io::Error::from(*kind)),
        }
    }
}

#[test]
fn peek_blank_loop_from_reader_handles_split_chunks_and_timeouts() {
    // Split `invalid header: 0xffffffff` across chunks with an interleaved TimedOut.
    let chunks = [
        Ok(&b"ESP-ROM:esp32s3-20210327\r\n"[..]),
        Err(io::ErrorKind::TimedOut),
        Ok(&b"invalid hea"[..]),
        Ok(&b"der: 0xffffffff\r\n"[..]),
        Ok(&b"trailing bytes should not be needed"[..]),
    ];
    let mut reader = ChunkedReader {
        chunks: &chunks,
        idx: 0,
    };
    let status = peek_blank_loop_from_reader(&mut reader, Duration::from_secs(1)).expect("peek ok");
    assert_eq!(status, BootLogStatus::BlankFlashLoop);
    // Stopped early as soon as the marker completed.
    assert_eq!(reader.idx, 4);

    // Verify marker constants match TB-24-F1 verbatim.
    assert_eq!(BLANK_LOOP_MARKER, b"invalid header: 0xffffffff");
    assert_eq!(DOWNLOAD_MODE_MARKER, b"waiting for download");
}

// ---------------------------------------------------------------------------
// 4. TB-24-F2: Immediate Watchdog Disarm & 250 ms Watch Interval
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum RegOp {
    Read(u32),
    Write(u32, u32),
}

struct MockRegIo {
    ops: Vec<RegOp>,
    swd_initial: u32,
}

impl RegisterIo for MockRegIo {
    fn read_reg(&mut self, addr: u32) -> Result<u32, BudError> {
        self.ops.push(RegOp::Read(addr));
        if addr == ESP32S3_SWD_CONF {
            Ok(self.swd_initial)
        } else {
            Ok(0)
        }
    }

    fn write_reg(&mut self, addr: u32, value: u32) -> Result<(), BudError> {
        self.ops.push(RegOp::Write(addr, value));
        Ok(())
    }
}

#[test]
fn disarm_esp32s3_watchdogs_writes_exact_tb24_f2_registers() {
    assert_eq!(WATCH_POLL_INTERVAL, Duration::from_millis(250));

    let mut io = MockRegIo {
        ops: Vec::new(),
        swd_initial: 0x0004_0201,
    };
    disarm_esp32s3_watchdogs(&mut io).expect("disarm s3");
    assert_eq!(
        io.ops,
        vec![
            RegOp::Write(ESP32S3_RTC_WDT_WPROTECT, ESP32S3_RTC_WDT_WKEY),
            RegOp::Write(ESP32S3_RTC_WDT_CONFIG0, 0),
            RegOp::Write(ESP32S3_RTC_WDT_WPROTECT, 0),
            RegOp::Read(ESP32S3_SWD_CONF),
            RegOp::Write(ESP32S3_SWD_WPROTECT, ESP32S3_SWD_WKEY),
            RegOp::Write(ESP32S3_SWD_CONF, 0x0004_0201 | ESP32S3_SWD_AUTO_FEED_BIT),
            RegOp::Write(ESP32S3_SWD_WPROTECT, 0),
        ]
    );
}

#[test]
fn disarm_esp32c3_wdt_writes_c3_registers() {
    let mut io = MockRegIo {
        ops: Vec::new(),
        swd_initial: 0,
    };
    disarm_esp32c3_wdt(&mut io).expect("disarm c3");
    assert_eq!(
        io.ops,
        vec![
            RegOp::Write(ESP32C3_RTC_WDT_WPROTECT, ESP32S3_RTC_WDT_WKEY),
            RegOp::Write(ESP32C3_RTC_WDT_CONFIG0, 0),
            RegOp::Write(ESP32C3_RTC_WDT_WPROTECT, 0),
        ]
    );
}

// ---------------------------------------------------------------------------
// 5. TB-24-F3: Single-Call Segment Ordering & Idempotent Verify/Restart
// ---------------------------------------------------------------------------

#[test]
fn prepare_write_segments_sorts_ascending_pads_unaligned_and_protects_nvs() {
    let img = cadr0308_parts_image(true, PsramRequirement::Optional);
    let segs = prepare_write_segments(&img, WriteMode::PartsOnly, 4 << 20)
        .expect("CADR-0308 parts preserve nvs");

    let offsets: Vec<u32> = segs.iter().map(|s| s.offset).collect();
    assert_eq!(
        offsets,
        vec![
            ESP32S3_BOOTLOADER_OFFSET,
            ESP32S3_PARTITIONS_OFFSET,
            ESP32S3_OTADATA_OFFSET,
            ESP32S3_RECOVERY_OFFSET,
            ESP32S3_MAIN_OFFSET,
        ]
    );
    // All 4-byte aligned segments stay zero-copy Borrowed.
    assert!(segs.iter().all(|s| matches!(s.data, Cow::Borrowed(_))));

    // Odd-length segment gets padded to 4-byte boundary with 0xFF.
    let odd_img = VerifiedImage {
        board: "esp32s3-feather".into(),
        chip: Family::Esp32s3,
        version: None,
        signed: false,
        min_flash: 4 << 20,
        psram: PsramRequirement::None,
        payload: VerifiedPayload::EspParts(vec![VerifiedSegment {
            file: "odd.bin".into(),
            offset: 0x1_0000,
            data: vec![0x01, 0x02, 0x03, 0x04, 0x05],
            sha256: "a".repeat(64),
        }]),
    };
    let padded =
        prepare_write_segments(&odd_img, WriteMode::EraseAll, 4 << 20).expect("odd padded");
    assert_eq!(
        padded[0].data.as_ref(),
        &[0x01, 0x02, 0x03, 0x04, 0x05, 0xFF, 0xFF, 0xFF]
    );

    // Merged image spanning NVS (0x0..0x10000) is allowed for EraseAll, refused for PartsOnly.
    let merged = VerifiedImage {
        board: "esp32s3-feather".into(),
        chip: Family::Esp32s3,
        version: Some("0.4.0".into()),
        signed: true,
        min_flash: 4 << 20,
        psram: PsramRequirement::None,
        payload: VerifiedPayload::EspMerged {
            file: "esp32s3-feather.bin".into(),
            offset: 0,
            data: vec![0xE9; 0x1_0000],
            sha256: "b".repeat(64),
        },
    };
    assert!(prepare_write_segments(&merged, WriteMode::EraseAll, 4 << 20).is_ok());
    assert_eq!(
        prepare_write_segments(&merged, WriteMode::PartsOnly, 4 << 20)
            .unwrap_err()
            .code,
        BudErrorCode::BadOffset
    );

    // UF2 payload is rejected with WrongChip.
    let uf2 = VerifiedImage {
        board: "pico2".into(),
        chip: Family::Rp2350,
        version: Some("0.4.0".into()),
        signed: true,
        min_flash: 4 << 20,
        psram: PsramRequirement::None,
        payload: VerifiedPayload::Uf2 {
            file: "pico2.uf2".into(),
            family_id: 0xe48b_ff59,
            blocks: 1,
            data: vec![0; 512],
            sha256: "c".repeat(64),
        },
    };
    assert_eq!(
        prepare_write_segments(&uf2, WriteMode::EraseAll, 4 << 20)
            .unwrap_err()
            .code,
        BudErrorCode::WrongChip
    );
}

struct RecordingDriver {
    info: ChipInfo,
    erase_calls: usize,
    write_calls: Vec<Vec<(u32, usize)>>,
    md5_calls: Vec<(u32, u32)>,
    md5_override: Option<[u8; 16]>,
    reset_calls: usize,
}

impl RecordingDriver {
    fn new(info: ChipInfo) -> Self {
        Self {
            info,
            erase_calls: 0,
            write_calls: Vec::new(),
            md5_calls: Vec::new(),
            md5_override: None,
            reset_calls: 0,
        }
    }
}

impl EspRomDriver for RecordingDriver {
    fn chip_info(&mut self) -> Result<ChipInfo, BudError> {
        Ok(self.info.clone())
    }

    fn erase_flash(&mut self) -> Result<(), BudError> {
        self.erase_calls += 1;
        Ok(())
    }

    fn write_bins_to_flash(
        &mut self,
        segments: &[PreparedSegment<'_>],
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), BudError> {
        let total: u64 = segments.iter().map(|s| s.data.len() as u64).sum();
        let mut done = 0u64;
        let mut batch = Vec::with_capacity(segments.len());
        for s in segments {
            batch.push((s.offset, s.data.len()));
            done += s.data.len() as u64;
            progress(
                Progress::new(ProgressStage::Writing, done, total).with_label(s.label.clone()),
            );
            progress(
                Progress::new(ProgressStage::Verifying, done, total).with_label(s.label.clone()),
            );
        }
        self.write_calls.push(batch);
        Ok(())
    }

    fn checksum_md5(&mut self, offset: u32, len: u32) -> Result<[u8; 16], BudError> {
        self.md5_calls.push((offset, len));
        Ok(self.md5_override.unwrap_or([0u8; 16]))
    }

    fn reset_after(&mut self) -> Result<(), BudError> {
        self.reset_calls += 1;
        Ok(())
    }
}

#[test]
fn esp_rom_core_erase_all_single_write_call_and_idempotent_verify_restart() {
    let img = cadr0308_parts_image(true, PsramRequirement::Optional);
    let mut core = EspRomCore::new(
        Family::Esp32s3,
        RecordingDriver::new(s3_chip_info(4 << 20, Some(2 << 20))),
    );

    assert_eq!(core.family(), Family::Esp32s3);
    assert!(!core.is_verified_and_restarted());

    let mut events = Vec::new();
    core.write(&img, WriteMode::EraseAll, &mut |p| events.push(p))
        .expect("write EraseAll");

    // TB-24-F3: erase_flash called once, ALL 5 segments written in ONE write_bins_to_flash call
    // in strictly ascending flash offset order.
    assert_eq!(core.driver().erase_calls, 1);
    assert_eq!(core.driver().write_calls.len(), 1);
    let offsets: Vec<u32> = core.driver().write_calls[0]
        .iter()
        .map(|&(o, _)| o)
        .collect();
    assert_eq!(
        offsets,
        vec![
            ESP32S3_BOOTLOADER_OFFSET,
            ESP32S3_PARTITIONS_OFFSET,
            ESP32S3_OTADATA_OFFSET,
            ESP32S3_RECOVERY_OFFSET,
            ESP32S3_MAIN_OFFSET,
        ]
    );
    assert!(core.is_verified_and_restarted());
    assert!(events.iter().any(|p| p.stage == ProgressStage::Erasing));
    assert!(events.iter().any(|p| p.stage == ProgressStage::Writing));
    assert!(events.iter().any(|p| p.stage == ProgressStage::Verifying));
    assert_eq!(events.last().unwrap().stage, ProgressStage::Restarting);

    // Subsequent verify() and restart() succeed idempotently with ZERO extra driver calls.
    core.verify(&img).expect("idempotent verify");
    core.restart().expect("idempotent restart");
    assert!(core.driver().md5_calls.is_empty());
    assert_eq!(core.driver().reset_calls, 0);

    // Calling verify() with a DIFFERENT image after restart fails with Verify.
    let mut other = img.clone();
    if let VerifiedPayload::EspParts(ref mut parts) = other.payload {
        parts[0].data[0] ^= 0xFF;
    }
    assert_eq!(core.verify(&other).unwrap_err().code, BudErrorCode::Verify);

    // Calling write() again after restart fails with Gone (board left the loader).
    assert_eq!(
        core.write(&img, WriteMode::PartsOnly, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::Gone
    );
}

#[test]
fn esp_rom_core_parts_only_skips_erase_flash_and_enforces_chip_checks_before_write() {
    let img = cadr0308_parts_image(false, PsramRequirement::Required);

    // Board without PSRAM is refused BEFORE erase or write.
    let mut no_psram = EspRomCore::new(
        Family::Esp32s3,
        RecordingDriver::new(s3_chip_info(4 << 20, Some(0))),
    );
    assert_eq!(
        no_psram
            .write(&img, WriteMode::EraseAll, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::NeedsPsram
    );
    assert_eq!(no_psram.driver().erase_calls, 0);
    assert!(no_psram.driver().write_calls.is_empty());

    // Board with 2 MB flash is refused for 4 MB image BEFORE erase or write.
    let mut small_flash = EspRomCore::new(
        Family::Esp32s3,
        RecordingDriver::new(s3_chip_info(2 << 20, Some(2 << 20))),
    );
    assert_eq!(
        small_flash
            .write(&img, WriteMode::EraseAll, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::TooLittleFlash
    );
    assert_eq!(small_flash.driver().erase_calls, 0);
    assert!(small_flash.driver().write_calls.is_empty());

    // PartsOnly (--rebud) skips erase_flash entirely and writes all parts in one call.
    let mut rebud = EspRomCore::new(
        Family::Esp32s3,
        RecordingDriver::new(s3_chip_info(4 << 20, Some(2 << 20))),
    );
    rebud
        .write(&img, WriteMode::PartsOnly, &mut |_| {})
        .expect("rebud PartsOnly");
    assert_eq!(rebud.driver().erase_calls, 0);
    assert_eq!(rebud.driver().write_calls.len(), 1);
    assert_eq!(rebud.driver().write_calls[0].len(), 5);
}

#[test]
fn esp_rom_core_pre_write_verify_and_restart_interact_with_driver_once() {
    let payload = vec![0x42u8; 16];
    let img = VerifiedImage {
        board: "esp32s3-feather".into(),
        chip: Family::Esp32s3,
        version: None,
        signed: false,
        min_flash: 4 << 20,
        psram: PsramRequirement::None,
        payload: VerifiedPayload::EspParts(vec![VerifiedSegment {
            file: "seg.bin".into(),
            offset: 0x1_0000,
            data: payload.clone(),
            sha256: "d".repeat(64),
        }]),
    };

    let mut drv = RecordingDriver::new(s3_chip_info(4 << 20, None));
    drv.md5_override = Some(md5_digest(&payload));
    let mut core = EspRomCore::new(Family::Esp32s3, drv);
    core.verify(&img).expect("matching live md5");
    assert_eq!(core.driver().md5_calls, vec![(0x1_0000, 16)]);

    // Pre-write restart calls reset_after once; second call is idempotent.
    core.restart().expect("first restart");
    core.restart().expect("second restart idempotent");
    assert_eq!(core.driver().reset_calls, 1);

    // Mismatched live md5 fails with Verify.
    let mut bad_drv = RecordingDriver::new(s3_chip_info(4 << 20, None));
    bad_drv.md5_override = Some([0xFF; 16]);
    let mut bad_core = EspRomCore::new(Family::Esp32s3, bad_drv);
    assert_eq!(
        bad_core.verify(&img).unwrap_err().code,
        BudErrorCode::Verify
    );
}

// ---------------------------------------------------------------------------
// 6. Chip/Device Mapping & MD5 RFC 1321 Vectors
// ---------------------------------------------------------------------------

#[test]
fn chip_mapping_reset_policy_and_device_info_conversion() {
    assert_eq!(chip_to_family(Chip::Esp32).unwrap(), Family::Esp32);
    assert_eq!(chip_to_family(Chip::Esp32s3).unwrap(), Family::Esp32s3);
    assert_eq!(chip_to_family(Chip::Esp32c3).unwrap(), Family::Esp32c3);
    assert_eq!(
        chip_to_family(Chip::Esp32c6).unwrap_err().code,
        BudErrorCode::WrongChip
    );

    assert_eq!(
        reset_after_for_family(Family::Esp32s3),
        ResetAfterOperation::WatchdogReset
    );
    assert_eq!(
        reset_after_for_family(Family::Esp32c3),
        ResetAfterOperation::WatchdogReset
    );
    assert_eq!(
        reset_after_for_family(Family::Esp32),
        ResetAfterOperation::HardReset
    );

    assert_eq!(
        parse_psram_from_features(&["WiFi".into(), "Embedded PSRAM".into()]),
        Some(2 << 20)
    );
    assert_eq!(
        parse_psram_from_features(&["Embedded PSRAM 4MB".into()]),
        Some(4 << 20)
    );
    assert_eq!(
        parse_psram_from_features(&["No Embedded PSRAM".into()]),
        Some(0)
    );
    assert_eq!(
        parse_psram_from_features(&["WiFi".into(), "BLE".into()]),
        None
    );

    let dev = DeviceInfo {
        chip: Chip::Esp32s3,
        revision: Some((0, 2)),
        crystal_frequency: XtalFrequency::_40Mhz,
        flash_size: FlashSize::_4Mb,
        features: vec!["WiFi".into(), "BLE".into(), "Embedded PSRAM".into()],
        mac_address: Some("70:04:1D:CD:2C:A8".into()),
    };
    let info = device_info_to_chip_info(&dev).expect("convert device info");
    assert_eq!(info.family, Family::Esp32s3);
    assert_eq!(info.revision, "0.2");
    assert_eq!(info.chip_id.as_deref(), Some("70041dcd2ca8"));
    assert_eq!(info.mac.as_deref(), Some("70:04:1D:CD:2C:A8"));
    assert_eq!(info.flash_bytes, Some(4 << 20));
    assert_eq!(info.psram_bytes, Some(2 << 20));
}

#[test]
fn md5_matches_rfc1321_vectors() {
    let hex = |b: [u8; 16]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    assert_eq!(hex(md5_digest(b"")), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(hex(md5_digest(b"a")), "0cc175b9c0f1b6a831c399e269772661");
    assert_eq!(hex(md5_digest(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(
        hex(md5_digest(b"message digest")),
        "f96b697d7cb7938d525a2f31aaf161d0"
    );
    assert_eq!(
        hex(md5_digest(b"abcdefghijklmnopqrstuvwxyz")),
        "c3fcd3d76192e4007dfb496cca67e13b"
    );
}
