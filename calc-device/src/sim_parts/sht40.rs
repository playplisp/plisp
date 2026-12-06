//! PART1-BUS: the SHT40 temperature and humidity sensor, a command-style part. It replaces the pretend sensor at 0x44 in `sim_io.rs` (that sensor stays until this lands) (`docs/design/sim-parts.md` §5 and §7.2).
//!
//! **Stub (PART1-T0).** The lane replaces `make` with the model; the part's spec file is
//! `info.spec`.

use super::{registry::PartInfo, SimPart, Stub};
use alloc::boxed::Box;

pub fn make(info: &'static PartInfo, addr: u8) -> Box<dyn SimPart> {
    Stub::boxed(info.id, addr)
}
