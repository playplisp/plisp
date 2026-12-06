//! PART1-DISP: the SSD1306 OLED controller, as the 128x32 Qwiic board and the 128x64 SAO (one model, two sizes; `PartView::Mono`) (`docs/design/sim-parts.md` §5 and §7.2).
//!
//! **Stub (PART1-T0).** The lane replaces `make` with the model; the part's spec file is
//! `info.spec`.

use super::{registry::PartInfo, SimPart, Stub};
use alloc::boxed::Box;

pub fn make(info: &'static PartInfo, addr: u8) -> Box<dyn SimPart> {
    Stub::boxed(info.id, addr)
}
