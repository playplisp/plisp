//! From a board profile to the display capabilities (WS-PL-16, CADR-0053 decision 6,
//! `docs/design/capabilities.md` §7.1). One function, one shared table.

use crate::screen::DisplayCaps;

/// The one field-to-name table (`docs/design/capabilities.md` §4.3, §7.1): each
/// `calc_board::DisplayProfile` field that becomes a capability, and its registry name. Entries
/// are in the order of the §4.3 display rows. The later CapSet function will read its names from
/// this table. [`display_caps`] reads `p.pitch_um` directly and does not use the table; only the
/// test `table_names_pitch` ties its field to the pitch row. Fields that §4.3 does not name
/// (positions, `dot_um`, `rise_ms`, `fall_ms`, `estimated`) are not here. Crate-private: §7.1
/// names only `display_caps`.
#[allow(dead_code)] // read by the later CapSet function (capabilities.md §7.1) and by the tests
pub(crate) const DISPLAY_FIELD_NAMES: &[(&str, &str)] = &[
    ("w_px", "display/w"),
    ("h_px", "display/h"),
    ("depth_bits", "display/depth"),
    ("pitch_um", "display/pitch-um"),
    ("active_w_um", "display/active-w-um"),
    ("active_h_um", "display/active-h-um"),
    ("emissive", "display/emissive"),
    // Proposed in capabilities.md §4.3 (WS-PL-11), not yet a registry entry.
    ("tech", "display/tech"),
];

/// The registry name of a `DisplayProfile` field, from [`DISPLAY_FIELD_NAMES`].
#[allow(dead_code)] // as above
pub(crate) fn display_entry_name(field: &str) -> Option<&'static str> {
    DISPLAY_FIELD_NAMES
        .iter()
        .find(|(f, _)| *f == field)
        .map(|(_, name)| *name)
}

/// The display capabilities of a board profile. Today `DisplayCaps` holds only the pixel pitch
/// (`pitch_um` -> `:display/pitch-um`); `calc-board` states it as a plain number that is always
/// present, so it is `Some` here. A pitch that the profile marks `estimated` is used as it is:
/// §4.3 gives `estimated` no entry. The height comes from the frame (`calc_layout(height, caps)`).
pub fn display_caps(p: &calc_board::DisplayProfile) -> DisplayCaps {
    DisplayCaps::with_pitch_um(p.pitch_um)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{CalcLayout, DOUBLE_HEIGHT_BELOW_PITCH_UM, calc_layout};

    #[test]
    fn table_names_pitch() {
        assert_eq!(display_entry_name("pitch_um"), Some("display/pitch-um"));
        assert_eq!(display_entry_name("dot_um"), None);
    }

    // NHD_C12864FA: 360 um < 430, so DoubleHeight.
    #[test]
    fn nhd_c12864fa_pitch_360_gives_double_height() {
        let p = calc_board::NHD_C12864FA;
        let caps = display_caps(&p);
        assert_eq!(caps.pixel_pitch_um, Some(p.pitch_um));
        assert!(p.pitch_um < DOUBLE_HEIGHT_BELOW_PITCH_UM);
        assert_eq!(calc_layout(64, caps), CalcLayout::DoubleHeight);
    }

    // ERC12864FSF_6: 480 um >= 430, so HistoryAbove. Its pitch is an estimate (`estimated: true`)
    // until the datasheet that comes with the order.
    #[test]
    fn erc12864fsf_6_pitch_480_gives_history_above() {
        let p = calc_board::ERC12864FSF_6;
        let caps = display_caps(&p);
        assert_eq!(caps.pixel_pitch_um, Some(p.pitch_um));
        assert!(p.pitch_um >= DOUBLE_HEIGHT_BELOW_PITCH_UM);
        assert_eq!(calc_layout(64, caps), CalcLayout::HistoryAbove);
    }
}
