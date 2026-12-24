//! Protocol and end-to-end unit tests for `plisp-bud::rp_picoboot` using a strict
//! `MockTransport` state machine (no real USB hardware required).

#![cfg(feature = "picoboot")]

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use plisp_bud::error::BudErrorCode;
use plisp_bud::flasher::{Flasher, OtpRowSpec, PicobootOps};
use plisp_bud::rp_picoboot::{
    DEFAULT_REBOOT_DELAY_MS, ExclusiveAccess, FLASH_BASE, FLASH_PAGE_SIZE, FLASH_SECTOR_SIZE,
    OTP_DATA_BOOT_FLAGS0_FLASH_DEVINFO_ENABLE_BIT, OTP_DATA_BOOT_FLAGS0_ROW, PC_EXCLUSIVE_ACCESS,
    PC_EXIT_XIP, PC_FLASH_ERASE, PC_GET_INFO, PC_OTP_READ, PC_OTP_WRITE, PC_READ, PC_REBOOT,
    PC_REBOOT2, PC_WRITE, PICOBOOT_CMD_PACKET_LEN, PICOBOOT_CMD_STATUS_LEN, PICOBOOT_GET_INFO_SYS,
    PICOBOOT_MAGIC, PicobootClient, PicobootCmd, PicobootCmdStatus, PicobootDeviceInfo,
    PicobootStatusCode, PicobootTransport, REBOOT2_FLAG_REBOOT_TYPE_NORMAL, ROM_HEADER_ADDR,
    RpPicobootFlasher, SYS_INFO_CHIP_INFO, SYS_INFO_FLASH_DEV_INFO, TransportError, UsbSelector,
    decode_flash_devinfo_size, family_for_usb_ids, format_usb_address, is_picoboot_interface,
    parse_sys_info_bytes, parse_usb_selector, plan_uf2_flash, resolve_from_list,
};
use plisp_bud::types::{
    Family, PID_RP2040_BOOT, PID_RP2350_BOOT, Progress, ProgressStage, VID_RASPBERRY_PI, WriteMode,
};
use plisp_bud::uf2::{
    RP_FLASH_BASE, UF2_BLOCK_SIZE, UF2_FAMILY_ABSOLUTE, UF2_FAMILY_RP2040, UF2_FAMILY_RP2350_ARM_S,
    UF2_FLAG_FAMILY_ID_PRESENT, UF2_MAGIC_END, UF2_MAGIC_START0, UF2_MAGIC_START1,
    verify_unsigned_uf2,
};

// ============================================================================
// Strict PICOBOOT Wire-Level Mock Transport
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Cmd,
    DataOut { cmd: PicobootCmd },
    DataIn { cmd: PicobootCmd, payload: Vec<u8> },
    OutZlp { cmd: PicobootCmd },
    InZlp { cmd: PicobootCmd },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedCmd {
    cmd: PicobootCmd,
    data_out: Vec<u8>,
}

struct MockTransport {
    family: Family,
    rom_version: u8,
    chip_id: u64,
    package_sel: u32,
    flash_devinfo: u32,
    flash: BTreeMap<u32, u8>,
    otp_ecc: BTreeMap<u16, u16>,
    otp_raw: BTreeMap<u16, u32>,
    phase: Phase,
    last_status: PicobootCmdStatus,
    recorded: Vec<RecordedCmd>,
    interface_resets: usize,
    clear_halts: usize,
    /// Optional fault injection: stall on specific cmd_id with a given PICOBOOT status code.
    stall_on: VecDeque<(u8, PicobootStatusCode)>,
    /// Optional fault injection: return a non-empty payload on the next IN status ZLP.
    corrupt_next_in_zlp: bool,
    /// Optional fault injection: disconnect on reboot's IN status ZLP.
    disconnect_on_reboot_zlp: bool,
    /// Optional fault injection: XOR this value into OTP reads to simulate verification mismatch.
    otp_read_corrupt_xor: u32,
    /// Track whether exclusive access and exit_xip were executed.
    exclusive_mode: Option<u8>,
    xip_exited: bool,
}

impl MockTransport {
    fn new_rp2350(chip_id: u64, cs0_size_code: u8, rom_version: u8) -> Self {
        let flash_devinfo = u32::from(cs0_size_code & 0x0f) << 8;
        let mut otp_raw = BTreeMap::new();
        if cs0_size_code != 0 {
            for r in OTP_DATA_BOOT_FLAGS0_ROW..OTP_DATA_BOOT_FLAGS0_ROW + 3 {
                otp_raw.insert(r, OTP_DATA_BOOT_FLAGS0_FLASH_DEVINFO_ENABLE_BIT);
            }
        }
        Self {
            family: Family::Rp2350,
            rom_version,
            chip_id,
            package_sel: 1, // RP2350A (QFN-60)
            flash_devinfo,
            flash: BTreeMap::new(),
            otp_ecc: BTreeMap::new(),
            otp_raw,
            phase: Phase::Cmd,
            last_status: PicobootCmdStatus {
                token: 0,
                status: PicobootStatusCode::Ok,
                cmd_id: 0,
                in_progress: 0,
            },
            recorded: Vec::new(),
            interface_resets: 0,
            clear_halts: 0,
            stall_on: VecDeque::new(),
            corrupt_next_in_zlp: false,
            disconnect_on_reboot_zlp: false,
            otp_read_corrupt_xor: 0,
            exclusive_mode: None,
            xip_exited: false,
        }
    }

    fn new_rp2040(rom_version: u8) -> Self {
        let mut t = Self::new_rp2350(0, 0, rom_version);
        t.family = Family::Rp2040;
        t
    }

    fn read_flash_byte(&self, addr: u32) -> u8 {
        self.flash.get(&addr).copied().unwrap_or(0xFF)
    }

    fn handle_cmd_no_out_data(&mut self, cmd: PicobootCmd) -> Result<(), TransportError> {
        self.last_status = PicobootCmdStatus {
            token: cmd.token,
            status: PicobootStatusCode::Ok,
            cmd_id: cmd.cmd_id,
            in_progress: 0,
        };

        if let Some(&(fault_cmd, status)) = self.stall_on.front()
            && fault_cmd == cmd.cmd_id
        {
            self.stall_on.pop_front();
            self.last_status.status = status;
            self.phase = Phase::Cmd;
            return Err(TransportError::Stall);
        }

        match cmd.cmd_id {
            PC_EXCLUSIVE_ACCESS => {
                assert_eq!(cmd.cmd_size, 1);
                assert_eq!(cmd.transfer_length, 0);
                self.exclusive_mode = Some(cmd.args[0]);
                self.recorded.push(RecordedCmd {
                    cmd,
                    data_out: Vec::new(),
                });
                self.phase = Phase::InZlp { cmd };
                Ok(())
            }
            PC_EXIT_XIP => {
                assert_eq!(cmd.cmd_size, 0);
                assert_eq!(cmd.transfer_length, 0);
                self.xip_exited = true;
                self.recorded.push(RecordedCmd {
                    cmd,
                    data_out: Vec::new(),
                });
                self.phase = Phase::InZlp { cmd };
                Ok(())
            }
            PC_FLASH_ERASE => {
                assert_eq!(cmd.cmd_size, 8);
                assert_eq!(cmd.transfer_length, 0);
                let addr = u32::from_le_bytes(cmd.args[0..4].try_into().unwrap());
                let size = u32::from_le_bytes(cmd.args[4..8].try_into().unwrap());
                assert_eq!(addr % FLASH_SECTOR_SIZE, 0);
                assert_eq!(size % FLASH_SECTOR_SIZE, 0);
                for a in addr..addr + size {
                    self.flash.insert(a, 0xFF);
                }
                self.recorded.push(RecordedCmd {
                    cmd,
                    data_out: Vec::new(),
                });
                self.phase = Phase::InZlp { cmd };
                Ok(())
            }
            PC_REBOOT => {
                assert_eq!(self.family, Family::Rp2040);
                assert_eq!(cmd.cmd_size, 12);
                assert_eq!(cmd.transfer_length, 0);
                self.recorded.push(RecordedCmd {
                    cmd,
                    data_out: Vec::new(),
                });
                self.phase = Phase::InZlp { cmd };
                Ok(())
            }
            PC_REBOOT2 => {
                assert_eq!(self.family, Family::Rp2350);
                assert_eq!(cmd.cmd_size, 16);
                assert_eq!(cmd.transfer_length, 0);
                self.recorded.push(RecordedCmd {
                    cmd,
                    data_out: Vec::new(),
                });
                self.phase = Phase::InZlp { cmd };
                Ok(())
            }
            PC_READ => {
                assert_eq!(cmd.cmd_size, 8);
                let addr = u32::from_le_bytes(cmd.args[0..4].try_into().unwrap());
                let size = u32::from_le_bytes(cmd.args[4..8].try_into().unwrap());
                assert_eq!(cmd.transfer_length, size);
                let mut payload = Vec::with_capacity(size as usize);
                if addr == ROM_HEADER_ADDR && size == 4 {
                    let ver_magic = if self.family == Family::Rp2040 { 1 } else { 2 };
                    payload.extend_from_slice(&[b'M', b'u', ver_magic, self.rom_version]);
                } else {
                    for a in addr..addr + size {
                        payload.push(self.read_flash_byte(a));
                    }
                }
                self.recorded.push(RecordedCmd {
                    cmd,
                    data_out: Vec::new(),
                });
                self.phase = Phase::DataIn { cmd, payload };
                Ok(())
            }
            PC_GET_INFO => {
                assert_eq!(self.family, Family::Rp2350);
                assert_eq!(cmd.cmd_size, 16);
                assert_eq!(cmd.args[0], PICOBOOT_GET_INFO_SYS);
                let req_flags = u32::from_le_bytes(cmd.args[4..8].try_into().unwrap());
                let mut words = Vec::new();
                let supported = req_flags & (SYS_INFO_CHIP_INFO | SYS_INFO_FLASH_DEV_INFO);
                words.push(supported);
                if supported & SYS_INFO_CHIP_INFO != 0 {
                    words.push(self.package_sel);
                    words.push((self.chip_id & 0xFFFF_FFFF) as u32);
                    words.push((self.chip_id >> 32) as u32);
                }
                if supported & SYS_INFO_FLASH_DEV_INFO != 0 {
                    words.push(self.flash_devinfo);
                }
                let mut payload = Vec::with_capacity(words.len() * 4);
                for w in words {
                    payload.extend_from_slice(&w.to_le_bytes());
                }
                self.recorded.push(RecordedCmd {
                    cmd,
                    data_out: Vec::new(),
                });
                self.phase = Phase::DataIn { cmd, payload };
                Ok(())
            }
            PC_OTP_READ => {
                assert_eq!(self.family, Family::Rp2350);
                assert_eq!(cmd.cmd_size, 5);
                let row = u16::from_le_bytes(cmd.args[0..2].try_into().unwrap());
                let count = u16::from_le_bytes(cmd.args[2..4].try_into().unwrap());
                let ecc = cmd.args[4] != 0;
                let mut payload = Vec::new();
                for r in row..row + count {
                    if ecc {
                        let v = self.otp_ecc.get(&r).copied().unwrap_or(0)
                            ^ (self.otp_read_corrupt_xor as u16);
                        payload.extend_from_slice(&v.to_le_bytes());
                    } else {
                        let v = (self.otp_raw.get(&r).copied().unwrap_or(0)
                            ^ self.otp_read_corrupt_xor)
                            & 0x00FF_FFFF;
                        payload.extend_from_slice(&v.to_le_bytes());
                    }
                }
                assert_eq!(payload.len(), cmd.transfer_length as usize);
                self.recorded.push(RecordedCmd {
                    cmd,
                    data_out: Vec::new(),
                });
                self.phase = Phase::DataIn { cmd, payload };
                Ok(())
            }
            PC_WRITE | PC_OTP_WRITE => {
                assert!(cmd.transfer_length > 0);
                self.phase = Phase::DataOut { cmd };
                Ok(())
            }
            other => panic!("unexpected PICOBOOT cmd 0x{other:02x}"),
        }
    }

    fn finish_out_data(&mut self, cmd: PicobootCmd, data: &[u8]) -> Result<(), TransportError> {
        assert_eq!(data.len(), cmd.transfer_length as usize);
        match cmd.cmd_id {
            PC_WRITE => {
                let addr = u32::from_le_bytes(cmd.args[0..4].try_into().unwrap());
                let size = u32::from_le_bytes(cmd.args[4..8].try_into().unwrap());
                assert_eq!(size as usize, data.len());
                assert_eq!(addr % FLASH_PAGE_SIZE, 0);
                assert_eq!(size % FLASH_PAGE_SIZE, 0);
                for (i, &b) in data.iter().enumerate() {
                    self.flash.insert(addr + i as u32, b);
                }
            }
            PC_OTP_WRITE => {
                assert_eq!(self.family, Family::Rp2350);
                assert_eq!(cmd.cmd_size, 5);
                let start_row = u16::from_le_bytes(cmd.args[0..2].try_into().unwrap());
                let count = u16::from_le_bytes(cmd.args[2..4].try_into().unwrap());
                let ecc = cmd.args[4] != 0;
                if ecc {
                    assert_eq!(data.len(), (count as usize) * 2);
                    for (i, chunk) in data.as_chunks::<2>().0.iter().enumerate() {
                        let v = u16::from_le_bytes(*chunk);
                        let entry = self.otp_ecc.entry(start_row + i as u16).or_insert(0);
                        *entry |= v; // OTP fuses are bitwise-OR
                    }
                } else {
                    assert_eq!(data.len(), (count as usize) * 4);
                    for (i, chunk) in data.as_chunks::<4>().0.iter().enumerate() {
                        let v = u32::from_le_bytes(*chunk) & 0x00FF_FFFF;
                        let entry = self.otp_raw.entry(start_row + i as u16).or_insert(0);
                        *entry |= v;
                    }
                }
            }
            other => panic!("unexpected OUT data for cmd 0x{other:02x}"),
        }
        self.recorded.push(RecordedCmd {
            cmd,
            data_out: data.to_vec(),
        });
        self.phase = Phase::InZlp { cmd };
        Ok(())
    }
}

impl PicobootTransport for MockTransport {
    fn family(&self) -> Family {
        self.family
    }

    fn bulk_out(&mut self, data: &[u8], _timeout: Duration) -> Result<(), TransportError> {
        let phase = std::mem::replace(&mut self.phase, Phase::Cmd);
        match phase {
            Phase::Cmd => {
                assert_eq!(data.len(), PICOBOOT_CMD_PACKET_LEN);
                let cmd = PicobootCmd::decode(data).expect("valid 32-byte picoboot cmd");
                self.handle_cmd_no_out_data(cmd)
            }
            Phase::DataOut { cmd } => self.finish_out_data(cmd, data),
            Phase::OutZlp { cmd: _ } => {
                assert!(
                    data.is_empty(),
                    "expected 0-byte OUT status ZLP after IN command, got {} bytes",
                    data.len()
                );
                self.phase = Phase::Cmd;
                Ok(())
            }
            other => panic!(
                "unexpected bulk_out({} bytes) in phase {other:?}",
                data.len()
            ),
        }
    }

    fn bulk_in(&mut self, max_len: usize, _timeout: Duration) -> Result<Vec<u8>, TransportError> {
        let phase = std::mem::replace(&mut self.phase, Phase::Cmd);
        match phase {
            Phase::DataIn { cmd, payload } => {
                assert!(
                    max_len >= payload.len(),
                    "bulk_in max_len {max_len} < payload {}",
                    payload.len()
                );
                self.phase = Phase::OutZlp { cmd };
                Ok(payload)
            }
            Phase::InZlp { cmd } => {
                assert_eq!(max_len, 0, "expected bulk_in(0) for status ZLP");
                self.phase = Phase::Cmd;
                if self.disconnect_on_reboot_zlp && matches!(cmd.cmd_id, PC_REBOOT | PC_REBOOT2) {
                    return Err(TransportError::Disconnected);
                }
                if self.corrupt_next_in_zlp {
                    self.corrupt_next_in_zlp = false;
                    return Ok(vec![0xDE, 0xAD]);
                }
                Ok(Vec::new())
            }
            other => panic!("unexpected bulk_in({max_len}) in phase {other:?}"),
        }
    }

    fn interface_reset(&mut self, _timeout: Duration) -> Result<(), TransportError> {
        self.interface_resets += 1;
        self.phase = Phase::Cmd;
        Ok(())
    }

    fn cmd_status(
        &mut self,
        _timeout: Duration,
    ) -> Result<[u8; PICOBOOT_CMD_STATUS_LEN], TransportError> {
        Ok(self.last_status.encode())
    }

    fn clear_halt(&mut self) -> Result<(), TransportError> {
        self.clear_halts += 1;
        Ok(())
    }
}

// ============================================================================
// UF2 Builder Helpers
// ============================================================================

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

// ============================================================================
// 1. Wire Packet Encoding & ZLP Handshake Tests
// ============================================================================

#[test]
fn command_packet_encoding_matches_picoboot_spec() {
    let mut args = [0u8; 16];
    args[0..4].copy_from_slice(&0x1000_2000u32.to_le_bytes());
    args[4..8].copy_from_slice(&0x0000_1000u32.to_le_bytes());
    let cmd = PicobootCmd::new(0x1122_3344, PC_FLASH_ERASE, 8, 0, args);
    let raw = cmd.encode();

    assert_eq!(raw.len(), 32);
    assert_eq!(&raw[0..4], &PICOBOOT_MAGIC.to_le_bytes());
    assert_eq!(&raw[4..8], &0x1122_3344u32.to_le_bytes());
    assert_eq!(raw[8], PC_FLASH_ERASE);
    assert_eq!(raw[9], 8);
    assert_eq!(&raw[10..12], &[0, 0]);
    assert_eq!(&raw[12..16], &0u32.to_le_bytes());
    assert_eq!(&raw[16..20], &0x1000_2000u32.to_le_bytes());
    assert_eq!(&raw[20..24], &0x0000_1000u32.to_le_bytes());
    assert_eq!(&raw[24..32], &[0u8; 8]);
    assert!(!cmd.is_in());

    let decoded = PicobootCmd::decode(&raw).expect("roundtrip decode");
    assert_eq!(decoded, cmd);

    let mut bad_magic = raw;
    bad_magic[0] ^= 0xFF;
    assert_eq!(
        PicobootCmd::decode(&bad_magic).unwrap_err().code,
        BudErrorCode::Usb
    );
    assert_eq!(
        PicobootCmd::decode(&raw[..31]).unwrap_err().code,
        BudErrorCode::Usb
    );
}

#[test]
fn zlp_handshakes_and_monotonic_tokens_for_in_and_out_commands() {
    let mock = MockTransport::new_rp2350(0x0102_0304_0506_0708, 10, 2);
    let mut client = PicobootClient::new(mock);

    // OUT / 0-length command -> expects IN ZLP
    client
        .exclusive_access(ExclusiveAccess::ExclusiveAndEject)
        .expect("exclusive");
    // OUT with data -> expects OUT data then IN ZLP
    let page = [0xABu8; 256];
    client.write(FLASH_BASE, &page).expect("write");
    // IN with data -> expects IN data then OUT ZLP
    let got = client.read(FLASH_BASE, 256).expect("read");
    assert_eq!(got, page);

    let mock = client.into_inner();
    assert_eq!(mock.phase, Phase::Cmd);
    assert_eq!(mock.recorded.len(), 3);
    assert_eq!(mock.recorded[0].cmd.token, 1);
    assert_eq!(mock.recorded[1].cmd.token, 2);
    assert_eq!(mock.recorded[2].cmd.token, 3);
    assert_eq!(mock.recorded[0].cmd.cmd_id, PC_EXCLUSIVE_ACCESS);
    assert_eq!(mock.recorded[1].cmd.cmd_id, PC_WRITE);
    assert_eq!(mock.recorded[2].cmd.cmd_id, PC_READ);
}

#[test]
fn non_empty_status_zlp_is_rejected() {
    let mut mock = MockTransport::new_rp2350(0x1, 10, 2);
    mock.corrupt_next_in_zlp = true;
    let mut client = PicobootClient::new(mock);
    let err = client.exit_xip().unwrap_err();
    assert_eq!(err.code, BudErrorCode::Usb);
    assert!(err.detail.contains("expected status ZLP"), "{err}");
}

#[test]
fn stall_triggers_clear_halt_and_cmd_status_reporting() {
    let mut mock = MockTransport::new_rp2350(0x1, 10, 2);
    mock.stall_on
        .push_back((PC_FLASH_ERASE, PicobootStatusCode::InvalidAddress));
    let mut client = PicobootClient::new(mock);

    let err = client
        .flash_erase(FLASH_BASE, FLASH_SECTOR_SIZE)
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::Usb);
    assert!(err.detail.contains("PICOBOOT_INVALID_ADDRESS"), "{err}");

    let mock = client.into_inner();
    assert_eq!(mock.clear_halts, 1);
}

// ============================================================================
// 2. USB Discovery & `usb:<bus>-<port>` Selector Tests
// ============================================================================

#[test]
fn usb_ids_interface_matching_and_selector_resolution() {
    assert_eq!(
        family_for_usb_ids(VID_RASPBERRY_PI, PID_RP2040_BOOT),
        Some(Family::Rp2040)
    );
    assert_eq!(
        family_for_usb_ids(VID_RASPBERRY_PI, PID_RP2350_BOOT),
        Some(Family::Rp2350)
    );
    assert_eq!(family_for_usb_ids(VID_RASPBERRY_PI, 0x000a), None);
    assert_eq!(family_for_usb_ids(0x1209, 0x0001), None);

    assert!(is_picoboot_interface(0xFF, 0x00, 0x00));
    assert!(!is_picoboot_interface(0x08, 0x06, 0x50)); // Mass storage
    assert!(!is_picoboot_interface(0xFF, 0x01, 0x00));
    assert!(!is_picoboot_interface(0xFF, 0x00, 0x01));

    assert_eq!(format_usb_address("001", &[4, 2], 7), "usb:1-4.2");
    assert_eq!(format_usb_address("02", &[1], 3), "usb:2-1");
    assert_eq!(format_usb_address("001", &[], 5), "usb:1:5");

    assert_eq!(
        parse_usb_selector("usb:1-4.2"),
        Some(UsbSelector::BusPort {
            bus: "1".into(),
            port_chain: vec![4, 2],
        })
    );
    assert_eq!(
        parse_usb_selector("USB:001-4.2"),
        Some(UsbSelector::BusPort {
            bus: "1".into(),
            port_chain: vec![4, 2],
        })
    );
    assert_eq!(
        parse_usb_selector("usb:2:9"),
        Some(UsbSelector::BusAddr {
            bus: "2".into(),
            device_address: 9,
        })
    );
    assert_eq!(parse_usb_selector("/dev/ttyACM0"), None);
    assert_eq!(parse_usb_selector("usb:"), None);
    assert_eq!(parse_usb_selector("usb:1-"), None);
    assert_eq!(parse_usb_selector("usb:1-a.2"), None);

    let d1 = PicobootDeviceInfo {
        family: Family::Rp2350,
        vendor_id: VID_RASPBERRY_PI,
        product_id: PID_RP2350_BOOT,
        interface_number: 1,
        bus_id: "001".into(),
        port_chain: vec![4, 2],
        device_address: 7,
        usb_address: "usb:1-4.2".into(),
        serial_number: None,
        product_string: Some("RP2350 Boot".into()),
    };
    let d2 = PicobootDeviceInfo {
        family: Family::Rp2040,
        vendor_id: VID_RASPBERRY_PI,
        product_id: PID_RP2040_BOOT,
        interface_number: 1,
        bus_id: "001".into(),
        port_chain: vec![4, 3],
        device_address: 8,
        usb_address: "usb:1-4.3".into(),
        serial_number: None,
        product_string: Some("RP2 Boot".into()),
    };

    assert!(d1.matches_selector("usb:1-4.2"));
    assert!(d1.matches_selector("usb:001-4.2"));
    assert!(d1.matches_selector("usb:1:7"));
    assert!(!d1.matches_selector("usb:1-4.3"));

    // Empty list -> NotBootsel
    assert_eq!(
        resolve_from_list(&[], None).unwrap_err().code,
        BudErrorCode::NotBootsel
    );
    // Single device with None -> Ok
    assert_eq!(
        resolve_from_list(std::slice::from_ref(&d1), None).unwrap(),
        &d1
    );
    // Multiple devices with None -> ambiguous Usb error naming addresses
    let both = [d1.clone(), d2.clone()];
    let err = resolve_from_list(&both, None).unwrap_err();
    assert_eq!(err.code, BudErrorCode::Usb);
    assert!(err.detail.contains("usb:1-4.2") && err.detail.contains("usb:1-4.3"));
    // Explicit selector picks exact board
    assert_eq!(resolve_from_list(&both, Some("usb:001-4.3")).unwrap(), &d2);
    assert_eq!(
        resolve_from_list(&both, Some("usb:9-1")).unwrap_err().code,
        BudErrorCode::NotBootsel
    );
}

// ============================================================================
// 3. Chip ID & Identify Tests (RP2350 v2 & RP2040 v1)
// ============================================================================

#[test]
fn rp2350_identify_and_chip_id_match_picotool_format() {
    // 0xe48bff57bb2b6a2f matches calc-linux::hosted::tests::names_and_values_are_checked
    let mock = MockTransport::new_rp2350(0xe48b_ff57_bb2b_6a2f, 10, 2); // 4 MiB, A2
    let mut flasher = RpPicobootFlasher::from_transport(mock);

    let info = flasher.identify().expect("identify rp2350");
    assert_eq!(info.family, Family::Rp2350);
    assert_eq!(info.revision, "A2");
    assert_eq!(info.chip_id.as_deref(), Some("0xe48bff57bb2b6a2f"));
    assert_eq!(
        info.format_chip_id_line().as_deref(),
        Some("chipid: 0xe48bff57bb2b6a2f")
    );
    assert_eq!(info.flash_bytes, Some(4 * 1024 * 1024));
    assert_eq!(info.psram_bytes, Some(0));

    // PicobootOps::chip_id returns the same ChipInfo.
    let via_ops = flasher.chip_id().expect("chip_id");
    assert_eq!(via_ops, info);

    // Check decode_flash_devinfo_size boundary values.
    assert_eq!(decode_flash_devinfo_size(0), None);
    assert_eq!(decode_flash_devinfo_size(1), Some(8 * 1024));
    assert_eq!(decode_flash_devinfo_size(10), Some(4 * 1024 * 1024));
    assert_eq!(decode_flash_devinfo_size(12), Some(16 * 1024 * 1024));
    assert_eq!(decode_flash_devinfo_size(13), None);
}

#[test]
fn rp2350_identify_tolerates_rom_read_not_permitted() {
    let mut mock = MockTransport::new_rp2350(0x0011_2233_4455_6677, 12, 4); // 16 MiB, A4
    mock.stall_on
        .push_back((PC_READ, PicobootStatusCode::NotPermitted));
    let mut flasher = RpPicobootFlasher::from_transport(mock);

    let info = flasher
        .identify()
        .expect("identify succeeds without ROM read");
    assert_eq!(info.family, Family::Rp2350);
    assert_eq!(info.revision, "");
    assert_eq!(info.chip_id.as_deref(), Some("0x0011223344556677"));
    assert_eq!(info.flash_bytes, Some(16 * 1024 * 1024));
}

#[test]
fn rp2350_identify_unfused_stock_board_returns_unknown_flash_and_psram() {
    let mut mock = MockTransport::new_rp2350(0x0011_2233_4455_6677, 12, 2); // fallback 16 MiB, CS1=0
    // Clear OTP_DATA_BOOT_FLAGS0 to simulate a stock retail RP2350 board without FLASH_DEVINFO_ENABLE.
    mock.otp_raw.clear();
    let mut flasher = RpPicobootFlasher::from_transport(mock);

    let info = flasher.identify().expect("identify unfused rp2350");
    assert_eq!(info.family, Family::Rp2350);
    assert_eq!(info.flash_bytes, None);
    assert_eq!(info.psram_bytes, None);
}

#[test]
fn rp2040_identify_reads_rom_version_without_calling_get_info() {
    let mock = MockTransport::new_rp2040(3); // B2
    let mut flasher = RpPicobootFlasher::from_transport(mock);

    let info = flasher.identify().expect("identify rp2040");
    assert_eq!(info.family, Family::Rp2040);
    assert_eq!(info.revision, "B2");
    assert_eq!(info.chip_id, None);
    assert_eq!(info.flash_bytes, None);

    let client = flasher.into_client();
    let recorded = &client.transport().recorded;
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].cmd.cmd_id, PC_READ);
}

#[test]
fn parse_sys_info_handles_padded_64_byte_response_and_rejects_truncated() {
    // 64-byte zero-padded response (full-speed USB packet) with CHIP_INFO + FLASH_DEV_INFO.
    let mut padded = [0u8; 64];
    let flags = SYS_INFO_CHIP_INFO | SYS_INFO_FLASH_DEV_INFO;
    padded[0..4].copy_from_slice(&flags.to_le_bytes());
    padded[4..8].copy_from_slice(&0u32.to_le_bytes()); // package_sel = RP2350B
    padded[8..12].copy_from_slice(&0xbb2b_6a2fu32.to_le_bytes()); // device_id (lo)
    padded[12..16].copy_from_slice(&0xe48b_ff57u32.to_le_bytes()); // wafer_id (hi)
    padded[16..20].copy_from_slice(&(12u32 << 8).to_le_bytes()); // CS0 = 16 MiB
    let sys = parse_sys_info_bytes(&padded).expect("valid 64-byte padded sys_info");
    assert_eq!(sys.package_sel, Some(0));
    assert_eq!(sys.chip_id, Some(0xe48b_ff57_bb2b_6a2f));
    assert_eq!(sys.flash_bytes, Some(16 * 1024 * 1024));
    assert_eq!(sys.cs1_bytes, Some(0));

    // Claims CHIP_INFO (needs 3 words) but provides only 1 word after flags.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&SYS_INFO_CHIP_INFO.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        parse_sys_info_bytes(&bytes).unwrap_err().code,
        BudErrorCode::Usb
    );
}

// ============================================================================
// 4. Sector Erase Alignment, E10 Skipping, Page Writing & Verify Mismatch
// ============================================================================

#[test]
fn sector_erase_alignment_and_non_contiguous_partial_pages() {
    // Block 0: 128 bytes starting at 0x1000_0080 (unaligned within page 0x1000_0000, sector 0x1000_0000)
    // Block 1: 256 bytes starting at 0x1000_2100 (sector 0x1000_2000; skips sector 0x1000_1000)
    let p0 = [0x33u8; 128];
    let p1 = [0x77u8; 256];
    let uf2 = make_uf2(&[
        (UF2_FAMILY_RP2040, RP_FLASH_BASE + 0x0080, &p0),
        (UF2_FAMILY_RP2040, RP_FLASH_BASE + 0x2100, &p1),
    ]);

    let plan = plan_uf2_flash(&uf2, Family::Rp2040).expect("plan");
    assert!(!plan.skipped_e10_block);
    assert_eq!(
        plan.erase_chunks,
        vec![
            (FLASH_BASE, FLASH_SECTOR_SIZE),
            (FLASH_BASE + 0x2000, FLASH_SECTOR_SIZE)
        ]
    );
    assert_eq!(plan.pages.len(), 2);
    // Page 0x1000_0000 has 0xFF in [0..128] and 0x33 in [128..256]
    let page0 = &plan.pages[&FLASH_BASE];
    assert!(page0[..128].iter().all(|&b| b == 0xFF));
    assert!(page0[128..256].iter().all(|&b| b == 0x33));
    assert_eq!(&plan.pages[&(FLASH_BASE + 0x2100)][..], &p1[..]);

    // Execute via Flasher::write + Flasher::verify + Flasher::restart (RP2040 REBOOT)
    let img = verify_unsigned_uf2("pico", "pico.uf2", uf2, 2 << 20).expect("verify uf2");
    let mock = MockTransport::new_rp2040(3);
    let mut flasher = RpPicobootFlasher::from_transport(mock);
    let mut stages = Vec::new();
    flasher
        .write(&img, WriteMode::EraseAll, &mut |p| stages.push(p))
        .expect("write");
    flasher.verify(&img).expect("verify");
    flasher.restart().expect("restart");

    // Verify progress stages & monotonicity
    assert!(
        stages
            .iter()
            .any(|p| p.stage == ProgressStage::Erasing && p.done == p.total)
    );
    assert!(
        stages
            .iter()
            .any(|p| p.stage == ProgressStage::Writing && p.done == p.total)
    );

    let client = flasher.into_client();
    let mock = client.transport();
    assert_eq!(
        mock.exclusive_mode,
        Some(ExclusiveAccess::ExclusiveAndEject as u8)
    );
    assert!(mock.xip_exited);

    // Check recorded command sequence: EXCLUSIVE, EXIT_XIP, 2x ERASE, 2x WRITE, 2x READ, REBOOT
    let cmd_ids: Vec<u8> = mock.recorded.iter().map(|r| r.cmd.cmd_id).collect();
    assert_eq!(
        cmd_ids,
        vec![
            PC_EXCLUSIVE_ACCESS,
            PC_EXIT_XIP,
            PC_FLASH_ERASE,
            PC_FLASH_ERASE,
            PC_WRITE,
            PC_WRITE,
            PC_READ,
            PC_READ,
            PC_REBOOT,
        ]
    );
    // Verify REBOOT args (pc=0, sp=0, delay_ms=50)
    let reboot_cmd = &mock.recorded.last().unwrap().cmd;
    assert_eq!(reboot_cmd.cmd_size, 12);
    assert_eq!(&reboot_cmd.args[0..4], &0u32.to_le_bytes());
    assert_eq!(&reboot_cmd.args[4..8], &0u32.to_le_bytes());
    assert_eq!(
        &reboot_cmd.args[8..12],
        &DEFAULT_REBOOT_DELAY_MS.to_le_bytes()
    );
}

#[test]
fn misaligned_erase_and_write_rejected_before_usb_io() {
    let mock = MockTransport::new_rp2350(0x1, 10, 2);
    let mut client = PicobootClient::new(mock);

    assert_eq!(
        client
            .flash_erase(FLASH_BASE + 256, FLASH_SECTOR_SIZE)
            .unwrap_err()
            .code,
        BudErrorCode::BadOffset
    );
    assert_eq!(
        client.flash_erase(FLASH_BASE, 256).unwrap_err().code,
        BudErrorCode::BadOffset
    );
    assert_eq!(
        client
            .flash_erase(0x2000_0000, FLASH_SECTOR_SIZE)
            .unwrap_err()
            .code,
        BudErrorCode::BadOffset
    );
    assert_eq!(
        client
            .write(FLASH_BASE + 128, &[0u8; 256])
            .unwrap_err()
            .code,
        BudErrorCode::BadOffset
    );
    assert_eq!(
        client.write(FLASH_BASE, &[0u8; 100]).unwrap_err().code,
        BudErrorCode::BadOffset
    );

    // Zero USB commands were sent!
    assert!(client.into_inner().recorded.is_empty());
}

#[test]
fn rp2350_skips_e10_absolute_block_and_reboots_with_reboot2() {
    let p0 = [0x11u8; 256];
    let p1 = [0x22u8; 256];
    let e10_addr = 0x10ff_ff00u32;
    // picotool elf2uf2 form: lead block 0 of 2 (flags 0xa000, 0xef payload, IGNORE_BLOCK tag),
    // then the image blocks numbered 0..n-1 of n.
    let mut uf2 = vec![0u8; 512];
    for (o, w) in [
        (0usize, 0x0A32_4655u32),
        (4, 0x9E5D_5157),
        (8, 0x2000 | 0x8000),
        (12, e10_addr),
        (16, 256),
        (20, 0),
        (24, 2),
        (28, UF2_FAMILY_ABSOLUTE),
        (32 + 256, 0x9957_e304),
        (508, 0x0AB1_6F30),
    ] {
        uf2[o..o + 4].copy_from_slice(&w.to_le_bytes());
    }
    uf2[32..32 + 256].fill(0xef);
    uf2.extend(make_uf2(&[
        (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE, &p0),
        (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE + 256, &p1),
    ]));

    let plan = plan_uf2_flash(&uf2, Family::Rp2350).expect("plan");
    assert!(plan.skipped_e10_block);
    assert!(!plan.pages.contains_key(&e10_addr));
    assert_eq!(plan.erase_chunks, vec![(FLASH_BASE, FLASH_SECTOR_SIZE)]);

    let img = verify_unsigned_uf2("pico2", "pico2.uf2", uf2, 4 << 20).expect("verify uf2");
    let mock = MockTransport::new_rp2350(0xdead_beef_cafe_babe, 10, 2);
    let mut flasher = RpPicobootFlasher::from_transport(mock);

    flasher
        .write(&img, WriteMode::EraseAll, &mut |_| {})
        .expect("write");
    flasher.verify(&img).expect("verify");
    flasher.restart().expect("restart");

    let client = flasher.into_client();
    let mock = client.transport();
    // E10 address was never written or touched in flash.
    assert!(!mock.flash.contains_key(&e10_addr));
    assert_eq!(mock.read_flash_byte(FLASH_BASE), 0x11);
    assert_eq!(mock.read_flash_byte(FLASH_BASE + 256), 0x22);

    // Contiguous pages coalesced into 1 verify PC_READ of 512 bytes.
    let reads: Vec<&RecordedCmd> = mock
        .recorded
        .iter()
        .filter(|r| r.cmd.cmd_id == PC_READ)
        .collect();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].cmd.transfer_length, 512);

    // RP2350 reboot uses PC_REBOOT2 (0x0a) with bCmdSize=16.
    let reboot = &mock.recorded.last().unwrap().cmd;
    assert_eq!(reboot.cmd_id, PC_REBOOT2);
    assert_eq!(reboot.cmd_size, 16);
    assert_eq!(
        &reboot.args[0..4],
        &REBOOT2_FLAG_REBOOT_TYPE_NORMAL.to_le_bytes()
    );
    assert_eq!(&reboot.args[4..8], &DEFAULT_REBOOT_DELAY_MS.to_le_bytes());
    assert_eq!(&reboot.args[8..12], &0u32.to_le_bytes());
    assert_eq!(&reboot.args[12..16], &0u32.to_le_bytes());
}

#[test]
fn reboot_tolerates_usb_disconnect_on_status_zlp() {
    let mut mock = MockTransport::new_rp2350(0x1, 10, 2);
    mock.disconnect_on_reboot_zlp = true;
    let mut flasher = RpPicobootFlasher::from_transport(mock);
    flasher
        .restart()
        .expect("disconnect during reboot ZLP counts as success");
}

#[test]
fn verify_detects_single_byte_flash_mismatch() {
    let p0 = [0xAAu8; 256];
    let p1 = [0xBBu8; 256];
    let uf2 = make_uf2(&[
        (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE, &p0),
        (UF2_FAMILY_RP2350_ARM_S, RP_FLASH_BASE + 256, &p1),
    ]);
    let img = verify_unsigned_uf2("pico2", "pico2.uf2", uf2, 4 << 20).expect("img");

    let mock = MockTransport::new_rp2350(0x1234, 10, 2);
    let mut flasher = RpPicobootFlasher::from_transport(mock);
    flasher
        .write(&img, WriteMode::EraseAll, &mut |_| {})
        .expect("write");

    // Corrupt a single byte in flash at 0x1000_0107.
    flasher
        .client_mut()
        .transport_mut()
        .flash
        .insert(FLASH_BASE + 0x107, 0x42);

    let err = flasher.verify(&img).unwrap_err();
    assert_eq!(err.code, BudErrorCode::Verify);
    assert!(err.detail.contains("0x10000107"), "{err}");
    assert!(
        err.detail.contains("0xbb") && err.detail.contains("0x42"),
        "{err}"
    );
}

#[test]
fn wrong_chip_uf2_rejected_before_any_usb_command() {
    let p0 = [0x55u8; 256];
    let rp2040_uf2 = make_uf2(&[(UF2_FAMILY_RP2040, RP_FLASH_BASE, &p0)]);
    let img = verify_unsigned_uf2("pico", "pico.uf2", rp2040_uf2.clone(), 2 << 20).expect("img");

    let mock = MockTransport::new_rp2350(0x1, 10, 2);
    let mut flasher = RpPicobootFlasher::from_transport(mock);

    assert_eq!(
        flasher
            .write(&img, WriteMode::EraseAll, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::WrongChip
    );
    let cancel = AtomicBool::new(false);
    assert_eq!(
        flasher
            .flash_uf2(&rp2040_uf2, true, true, &cancel, &mut |_| {})
            .unwrap_err()
            .code,
        BudErrorCode::BadUf2Family
    );
    assert!(flasher.into_client().into_inner().recorded.is_empty());
}

// ============================================================================
// 5. OTP JSON Parsing, Framing, Read-Back Verification & Guards
// ============================================================================

#[test]
fn otp_json_parsing_write_framing_and_readback_verification() {
    let json = br#"{
        "data": [
            {"row": "0x0040", "value": "0x1234", "ecc": true},
            {"row": "0x0041", "value": "0x00abcdef", "raw": true},
            {"row": 66, "value": "0x0005", "mask": "0x000f"}
        ]
    }"#;

    let mut mock = MockTransport::new_rp2350(0x9999, 10, 2);
    // Pre-populate row 66 with an unrelated bit outside the mask (0x0080) to prove masked verify works.
    mock.otp_ecc.insert(66, 0x0080);

    let mut flasher = RpPicobootFlasher::from_transport(mock);
    let cancel = AtomicBool::new(false);
    flasher
        .write_otp_rows_json(json, &cancel)
        .expect("OTP write + verify");

    let client = flasher.into_client();
    let mock = client.transport();
    assert_eq!(mock.otp_ecc.get(&0x40), Some(&0x1234));
    assert_eq!(mock.otp_raw.get(&0x41), Some(&0x00ab_cdef));
    assert_eq!(mock.otp_ecc.get(&66), Some(&0x0085));

    // Verify exact command sequence: EXCLUSIVE, then (OTP_WRITE, OTP_READ) x 3.
    let ids: Vec<u8> = mock.recorded.iter().map(|r| r.cmd.cmd_id).collect();
    assert_eq!(
        ids,
        vec![
            PC_EXCLUSIVE_ACCESS,
            PC_OTP_WRITE,
            PC_OTP_READ,
            PC_OTP_WRITE,
            PC_OTP_READ,
            PC_OTP_WRITE,
            PC_OTP_READ,
        ]
    );

    // Check ECC write framing: bCmdSize=5, row=0x0040, count=1, bEcc=1, payload=2 bytes LE.
    let w0 = &mock.recorded[1];
    assert_eq!(w0.cmd.cmd_size, 5);
    assert_eq!(w0.cmd.transfer_length, 2);
    assert_eq!(&w0.cmd.args[0..2], &0x0040u16.to_le_bytes());
    assert_eq!(&w0.cmd.args[2..4], &1u16.to_le_bytes());
    assert_eq!(w0.cmd.args[4], 1);
    assert_eq!(w0.data_out, 0x1234u16.to_le_bytes().to_vec());

    // Check raw write framing: bCmdSize=5, row=0x0041, count=1, bEcc=0, payload=4 bytes LE.
    let w1 = &mock.recorded[3];
    assert_eq!(w1.cmd.cmd_size, 5);
    assert_eq!(w1.cmd.transfer_length, 4);
    assert_eq!(&w1.cmd.args[0..2], &0x0041u16.to_le_bytes());
    assert_eq!(&w1.cmd.args[2..4], &1u16.to_le_bytes());
    assert_eq!(w1.cmd.args[4], 0);
    assert_eq!(w1.data_out, 0x00ab_cdefu32.to_le_bytes().to_vec());
}

#[test]
fn otp_readback_mismatch_and_hardware_stall_and_validation_guards() {
    // 1. Read-back mismatch -> BudErrorCode::Verify
    let mut mock = MockTransport::new_rp2350(0x1, 10, 2);
    mock.otp_read_corrupt_xor = 0x0001;
    let mut flasher = RpPicobootFlasher::from_transport(mock);
    let cancel = AtomicBool::new(false);
    let spec = OtpRowSpec::parse_json(br#"{"rows":[{"row":"0x0050","value":"0x00ff"}]}"#).unwrap();
    let err = flasher.write_otp_rows(&spec, &cancel).unwrap_err();
    assert_eq!(err.code, BudErrorCode::Verify);
    assert!(err.detail.contains("0x050"), "{err}");

    // 2. Hardware STALL on OTP_WRITE -> BudErrorCode::Otp with status name
    let mut mock2 = MockTransport::new_rp2350(0x1, 10, 2);
    mock2
        .stall_on
        .push_back((PC_OTP_WRITE, PicobootStatusCode::UnsupportedModification));
    let mut flasher2 = RpPicobootFlasher::from_transport(mock2);
    let err = flasher2.write_otp_rows(&spec, &cancel).unwrap_err();
    assert_eq!(err.code, BudErrorCode::Otp);
    assert!(
        err.detail.contains("PICOBOOT_UNSUPPORTED_MODIFICATION"),
        "{err}"
    );

    // 3. Invalid JSON / bounds / mask rejected with ZERO USB commands sent
    let mock3 = MockTransport::new_rp2350(0x1, 10, 2);
    let mut flasher3 = RpPicobootFlasher::from_transport(mock3);
    assert_eq!(
        flasher3
            .write_otp_rows_json(br#"{"rows":[{"row":4096,"value":1}]}"#, &cancel)
            .unwrap_err()
            .code,
        BudErrorCode::Otp
    );
    assert_eq!(
        flasher3
            .write_otp_rows_json(
                br#"{"rows":[{"row":10,"value":"0x00f0","mask":"0x000f"}]}"#,
                &cancel
            )
            .unwrap_err()
            .code,
        BudErrorCode::Otp
    );
    assert!(flasher3.into_client().into_inner().recorded.is_empty());

    // 4. RP2040 rejects OTP programming with WrongChip and ZERO USB commands sent
    let mock4 = MockTransport::new_rp2040(3);
    let mut flasher4 = RpPicobootFlasher::from_transport(mock4);
    assert_eq!(
        flasher4.write_otp_rows(&spec, &cancel).unwrap_err().code,
        BudErrorCode::WrongChip
    );
    assert!(flasher4.into_client().into_inner().recorded.is_empty());
}

// ============================================================================
// 6. `PicobootOps::flash_uf2` Full Flow & Mid-Flash Rig STOP Cancellation
// ============================================================================

#[test]
fn picoboot_ops_flash_uf2_full_flow_returns_chip_id_and_emits_all_stages() {
    let blocks_data: Vec<[u8; 256]> = (0..4u8).map(|i| [0x10 + i; 256]).collect();
    let specs: Vec<(u32, u32, &[u8])> = blocks_data
        .iter()
        .enumerate()
        .map(|(i, b)| {
            (
                UF2_FAMILY_RP2350_ARM_S,
                RP_FLASH_BASE + (i as u32) * 256,
                &b[..],
            )
        })
        .collect();
    let uf2 = make_uf2(&specs);

    let mock = MockTransport::new_rp2350(0x1122_3344_5566_7788, 10, 2);
    let mut flasher = RpPicobootFlasher::from_transport(mock);
    let cancel = AtomicBool::new(false);
    let mut seen_stages: Vec<ProgressStage> = Vec::new();

    let info = flasher
        .flash_uf2(&uf2, true, true, &cancel, &mut |p: Progress| {
            if seen_stages.last() != Some(&p.stage) {
                seen_stages.push(p.stage);
            }
        })
        .expect("flash_uf2");

    assert_eq!(info.chip_id.as_deref(), Some("0x1122334455667788"));
    assert_eq!(
        seen_stages,
        vec![
            ProgressStage::Erasing,
            ProgressStage::Writing,
            ProgressStage::Verifying,
            ProgressStage::Restarting,
        ]
    );
}

#[test]
fn mid_flash_cancellation_aborts_cleanly_without_verify_or_reboot() {
    let blocks_data: Vec<[u8; 256]> = (0..8u8).map(|i| [0xA0 + i; 256]).collect();
    let specs: Vec<(u32, u32, &[u8])> = blocks_data
        .iter()
        .enumerate()
        .map(|(i, b)| {
            (
                UF2_FAMILY_RP2350_ARM_S,
                RP_FLASH_BASE + (i as u32) * 256,
                &b[..],
            )
        })
        .collect();
    let uf2 = make_uf2(&specs);

    let mock = MockTransport::new_rp2350(0x5555_6666_7777_8888, 10, 2);
    let mut flasher = RpPicobootFlasher::from_transport(mock);

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_in_cb = Arc::clone(&cancel);
    let pages_done = AtomicUsize::new(0);

    let err = flasher
        .flash_uf2(&uf2, true, true, &cancel, &mut |p| {
            if p.stage == ProgressStage::Writing && p.done >= 512 {
                pages_done.store((p.done / 256) as usize, Ordering::Relaxed);
                // Simulate rig STOP button pressed after 2 pages written.
                cancel_in_cb.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();

    assert_eq!(err.code, BudErrorCode::Cancelled);
    assert_eq!(pages_done.load(Ordering::Relaxed), 2);

    let client = flasher.into_client();
    let mock = client.transport();
    let write_count = mock
        .recorded
        .iter()
        .filter(|r| r.cmd.cmd_id == PC_WRITE)
        .count();
    assert_eq!(
        write_count, 2,
        "must stop immediately after 2 written pages"
    );
    // Must not verify or reboot after cancellation.
    assert!(
        !mock
            .recorded
            .iter()
            .any(|r| matches!(r.cmd.cmd_id, PC_REBOOT | PC_REBOOT2)),
        "must not reboot after cancellation"
    );
    // Only the initial ROM version read during identify happened — no flash read-back.
    assert!(
        !mock.recorded.iter().any(|r| {
            r.cmd.cmd_id == PC_READ
                && u32::from_le_bytes(r.cmd.args[0..4].try_into().unwrap()) >= FLASH_BASE
        }),
        "must not verify flash after cancellation"
    );
}

#[test]
fn pre_cancelled_otp_write_emits_zero_usb_commands() {
    let mock = MockTransport::new_rp2350(0x1, 10, 2);
    let mut flasher = RpPicobootFlasher::from_transport(mock);
    let cancel = AtomicBool::new(true);
    let spec = OtpRowSpec::parse_json(br#"{"rows":[{"row":"0x0040","value":"0x0001"}]}"#).unwrap();

    let err = flasher.write_otp_rows(&spec, &cancel).unwrap_err();
    assert_eq!(err.code, BudErrorCode::Cancelled);
    assert!(flasher.into_client().into_inner().recorded.is_empty());
}

#[test]
fn large_contiguous_erase_splits_at_64k_and_honors_mid_erase_cancel() {
    // 20 sectors = 80 KiB (1 page per sector so the UF2 is small in memory while touching 20 sectors).
    let page = [0x42u8; 256];
    let specs: Vec<(u32, u32, &[u8])> = (0..20u32)
        .map(|s| {
            (
                UF2_FAMILY_RP2350_ARM_S,
                RP_FLASH_BASE + s * FLASH_SECTOR_SIZE,
                &page[..],
            )
        })
        .collect();
    let uf2 = make_uf2(&specs);

    let plan = plan_uf2_flash(&uf2, Family::Rp2350).expect("plan");
    assert_eq!(
        plan.erase_chunks,
        vec![(FLASH_BASE, 64 * 1024), (FLASH_BASE + 64 * 1024, 16 * 1024),]
    );
    assert_eq!(plan.erase_bytes, 80 * 1024);

    // Cancel after the first 64 KiB erase chunk completes.
    let mock = MockTransport::new_rp2350(0x42, 10, 2);
    let mut flasher = RpPicobootFlasher::from_transport(mock);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_cb = Arc::clone(&cancel);
    let err = flasher
        .flash_uf2(&uf2, true, true, &cancel, &mut |p| {
            if p.stage == ProgressStage::Erasing && p.done >= 64 * 1024 {
                cancel_cb.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
    assert_eq!(err.code, BudErrorCode::Cancelled);

    let recorded = &flasher.into_client().into_inner().recorded;
    let erase_count = recorded
        .iter()
        .filter(|r| r.cmd.cmd_id == PC_FLASH_ERASE)
        .count();
    let write_count = recorded.iter().filter(|r| r.cmd.cmd_id == PC_WRITE).count();
    assert_eq!(erase_count, 1, "second erase chunk must not execute");
    assert_eq!(write_count, 0, "no pages written after mid-erase cancel");
}

#[test]
fn usb_selector_with_non_ascii_text_is_rejected_without_panicking() {
    assert!(parse_usb_selector("カメラ").is_none());
    assert!(parse_usb_selector("usé:1-2").is_none());
}
