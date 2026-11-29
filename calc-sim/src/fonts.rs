//! The web build's fonts (GRW1 embed size, 2026-11-22). egui's default set is five fonts (Ubuntu
//! Light, Hack, Noto Emoji, an emoji icon font, egui's icons), about 1.4 MB in the wasm. The face
//! draws its legends and labels in one proportional font, so the web build installs only Ubuntu
//! Light, for both families (the debug panel's monospace text falls back to it). The desktop build
//! keeps egui's defaults.

/// One font for both families: Ubuntu Light (UFL licence, shipped by `epaint_default_fonts`).
#[cfg(target_arch = "wasm32")]
pub fn web() -> eframe::egui::FontDefinitions {
    use eframe::egui;
    use std::sync::Arc;
    let mut d = egui::FontDefinitions::empty();
    d.font_data.insert(
        "ubuntu-light".into(),
        Arc::new(egui::FontData::from_static(epaint_default_fonts::UBUNTU_LIGHT)),
    );
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        d.families.insert(fam, vec!["ubuntu-light".into()]);
    }
    d
}
