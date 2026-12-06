//! PART1-DISP: the SCD40 CO₂ sensor of the air-quality stoplight SAO; its LEDs on SAO GPIO1 and GPIO2 (`SimPart::pin_out`) (`docs/design/sim-parts.md` §5 and §7.2).
//!
//! **Stub (PART1-T0).** The lane replaces `make` with the model; the part's spec file is
//! `info.spec`.

use super::{registry::PartInfo, SimPart, Stub};
use alloc::boxed::Box;

pub fn make(info: &'static PartInfo, addr: u8) -> Box<dyn SimPart> {
    Stub::boxed(info.id, addr)
}
