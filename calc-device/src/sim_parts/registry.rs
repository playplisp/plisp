//! Every part the simulator knows (PART1-T0, `docs/design/sim-parts.md` §5 and §8.2).
//!
//! **This list is frozen for PART1.** Each row names the part's spec file and the constructor in its
//! lane's file, so PART1-BUS and PART1-DISP never edit this file: they fill in `register.rs`,
//! `sht40.rs` (BUS) and `ssd1306.rs`, `as1115.rs`, `seesaw.rs`, `scd40.rs` (DISP), and the spec files
//! under `calc-device/parts/`. A new part after PART1 adds one row here and one spec file (§8).
//!
//! The row repeats the spec's id, name and addresses so the tray needs no EDN reader; a test checks
//! that they match.

use super::{as1115, register, scd40, seesaw, sht40, ssd1306, SimPart};
use alloc::boxed::Box;

/// Where a part plugs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    /// A Qwiic or STEMMA QT socket (4 pins: GND, 3V3, SDA, SCL).
    Qwiic,
    /// The SAO socket (6 pins: the four above plus GPIO1 and GPIO2).
    Sao,
}

/// One part the simulator can plug in.
pub struct PartInfo {
    /// The id in the spec file, the tray and an app's `:parts` (`lis3dh`).
    pub id: &'static str,
    /// What the tray calls it.
    pub name: &'static str,
    /// Its default 7-bit address.
    pub addr: u8,
    /// The other addresses its jumpers or software allow.
    pub alt_addr: &'static [u8],
    pub ports: &'static [Port],
    /// The spec file, `calc-device/parts/<id>.edn` (§8.2).
    pub spec: &'static str,
    /// Builds the part at an address the bus has checked.
    pub make: fn(&'static PartInfo, u8) -> Box<dyn SimPart>,
    /// The PART1 lane that models it.
    pub lane: &'static str,
}

const QWIIC: &[Port] = &[Port::Qwiic];
const SAO: &[Port] = &[Port::Sao];
const BOTH: &[Port] = &[Port::Qwiic, Port::Sao];

macro_rules! part {
    ($id:literal, $name:literal, $addr:expr, $alt:expr, $ports:expr, $make:path, $lane:literal) => {
        PartInfo {
            id: $id,
            name: $name,
            addr: $addr,
            alt_addr: $alt,
            ports: $ports,
            spec: include_str!(concat!("../../parts/", $id, ".edn")),
            make: $make,
            lane: $lane,
        }
    };
}

/// Every part, in the tray's order.
pub static PARTS: &[PartInfo] = &[
    part!(
        "lis3dh",
        "Accelerometer (LIS3DH)",
        0x18,
        &[0x19],
        BOTH,
        register::make,
        "PART1-BUS"
    ),
    part!(
        "lsm6ds3trc",
        "6-axis IMU (LSM6DS3TR-C)",
        0x6A,
        &[0x6B],
        QWIIC,
        register::make,
        "PART1-BUS"
    ),
    part!(
        "sht40",
        "Temperature and humidity (SHT40)",
        0x44,
        &[],
        QWIIC,
        sht40::make,
        "PART1-BUS"
    ),
    part!(
        "pcf8523",
        "Real-time clock (PCF8523)",
        0x68,
        &[],
        QWIIC,
        register::make,
        "PART1-BUS"
    ),
    part!(
        "qwiic-button",
        "Big button (Qwiic Button)",
        0x6F,
        &[],
        QWIIC,
        register::make,
        "PART1-BUS"
    ),
    part!(
        "qwiic-joystick",
        "Joystick (Qwiic Joystick)",
        0x20,
        &[],
        QWIIC,
        register::make,
        "PART1-BUS"
    ),
    part!(
        "sao-eeprom",
        "SAO ID EEPROM",
        0x50,
        &[],
        SAO,
        register::make,
        "PART1-BUS"
    ),
    part!(
        "oled-128x32",
        "OLED 128x32 (SSD1306)",
        0x3C,
        &[],
        QWIIC,
        ssd1306::make,
        "PART1-DISP"
    ),
    part!(
        "oled-128x64",
        "OLED 128x64 (SSD1306)",
        0x3C,
        &[0x3D],
        SAO,
        ssd1306::make,
        "PART1-DISP"
    ),
    part!(
        "led-petal",
        "LED petal (AS1115)",
        0x00,
        &[],
        SAO,
        as1115::make,
        "PART1-DISP"
    ),
    part!(
        "seesaw-encoder",
        "Rotary encoder (seesaw)",
        0x36,
        &[0x37, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D],
        QWIIC,
        seesaw::make,
        "PART1-DISP"
    ),
    part!(
        "neodriver",
        "NeoPixel driver (seesaw)",
        0x60,
        &[0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67],
        QWIIC,
        seesaw::make,
        "PART1-DISP"
    ),
    part!(
        "co2-stoplight",
        "CO2 stoplight (SCD40)",
        0x62,
        &[],
        SAO,
        scd40::make,
        "PART1-DISP"
    ),
];

/// The part with this id.
pub fn find(id: &str) -> Option<&'static PartInfo> {
    PARTS.iter().find(|p| p.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::vec::Vec;

    /// The value after `key` in a spec file, as written (`0x18`, `"LIS3DH"`, `[0x19]`).
    fn field<'a>(spec: &'a str, key: &str) -> &'a str {
        let at = spec
            .find(&format!("{key} "))
            .unwrap_or_else(|| panic!("no {key}"));
        let rest = spec[at + key.len()..].trim_start();
        let end = match rest.as_bytes()[0] {
            b'"' => rest[1..].find('"').unwrap() + 2,
            b'[' | b'#' => rest.find(']').or(rest.find('}')).unwrap() + 1,
            _ => rest
                .find(|c: char| c.is_whitespace() || c == '}')
                .unwrap_or(rest.len()),
        };
        &rest[..end]
    }

    fn hex(s: &str) -> u8 {
        u8::from_str_radix(s.trim_start_matches("0x"), 16).unwrap_or_else(|_| panic!("{s}"))
    }

    #[test]
    fn each_row_matches_its_spec_file() {
        for p in PARTS {
            assert_eq!(field(p.spec, ":id"), format!(":{}", p.id));
            assert_eq!(field(p.spec, ":name"), format!("{:?}", p.name), "{}", p.id);
            assert_eq!(hex(field(p.spec, ":addr")), p.addr, "{}", p.id);
            let alt: Vec<u8> = field(p.spec, ":alt-addr")
                .trim_matches(|c| c == '[' || c == ']')
                .split_whitespace()
                .map(hex)
                .collect();
            assert_eq!(alt, p.alt_addr, "{}", p.id);
            for key in [":ports", ":licence", ":kind", ":inputs", ":view", ":tests"] {
                assert!(p.spec.contains(key), "{}: {key}", p.id);
            }
        }
    }

    #[test]
    fn ids_are_unique_and_lowercase() {
        for (i, p) in PARTS.iter().enumerate() {
            assert!(p
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'));
            assert!(PARTS[..i].iter().all(|q| q.id != p.id), "{} twice", p.id);
            assert!(p.addr < 0x78 && p.alt_addr.iter().all(|&a| a < 0x78 && a != p.addr));
        }
    }
}
