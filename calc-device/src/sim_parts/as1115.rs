//! PART1-DISP: the AS1115 LED driver of the generic LED petal, at 0x00 (§10 Q4: the general-call address) (`docs/design/sim-parts.md` §5 and §7.2).
//!
//! **Stub (PART1-T0).** The lane replaces `make` with the model; the part's spec file is
//! `info.spec`.

use super::{registry::PartInfo, SimPart, Stub};
use alloc::boxed::Box;

pub fn make(info: &'static PartInfo, addr: u8) -> Box<dyn SimPart> {
    Stub::boxed(info.id, addr)
}
