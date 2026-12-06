//! PART1-BUS: the generic register-file part (`docs/design/sim-parts.md` §7.2 and §8.2). One type
//! serves every part whose spec says `:kind :registers`: the LIS3DH, the LSM6DS3TR-C, the PCF8523,
//! the Qwiic Button and Joystick, and the SAO ID EEPROM.
//!
//! **Stub (PART1-T0).** The lane replaces `make` with a part built from `info.spec`: registers with
//! reset values, the auto-increment rule, live registers fed by `PartInput`, and read-only bits.
//! The red test it starts from: `calc-device/tests/part1_dice.rs`.

use super::{registry::PartInfo, SimPart, Stub};
use alloc::boxed::Box;

pub fn make(info: &'static PartInfo, addr: u8) -> Box<dyn SimPart> {
    Stub::boxed(info.id, addr)
}
