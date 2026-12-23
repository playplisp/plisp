//! The simulator and the firmware draw the same screen size (SCR1-T9, the maintainer 2026-12-22: "the web sim screen does
//! not look like the real screen"). The size has one source, hw/screen/panel.json; the sim and the board each hold a copy
//! made by hw/screen/panel.py. This test fails when the two copies, the sim's default screen or the apps' screen
//! differ, or when the sim draws anything but the calc panel's own logical screen (the old 128 x 64 frame).
use std::path::PathBuf;

fn consts(file: &str) -> (String, String) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join(file);
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let line = |name: &str| {
        src.lines()
            .find(|l| l.starts_with(&format!("pub const {name}:")))
            .unwrap_or_else(|| panic!("{file}: no {name}"))
            .to_string()
    };
    (line("LOGICAL"), line("FRAME"))
}

#[test]
fn the_sim_and_the_firmware_draw_the_same_screen() {
    let sim = consts("calc-sim/src/panel_data.rs");
    let board = consts("calc-board/src/panel_data.rs");
    assert_eq!(sim, board, "calc-sim and calc-board copies of hw/screen/panel.json differ: run hw/screen/panel.py");
    // No separate frame: what the code draws is the panel's logical screen.
    assert_eq!(calc_sim::panel::FRAME, calc_sim::panel::LOGICAL);
    assert_eq!(calc_sim::panel::LS027B7DH01A.res, calc_sim::panel::LOGICAL);
    assert_eq!(
        calc_sim::builtin_apps::SCREEN,
        (calc_sim::panel::LOGICAL.0 as i32, calc_sim::panel::LOGICAL.1 as i32)
    );
    assert_eq!(calc_sim::CalcSimApp::new().framebuffer().size_px(), calc_sim::panel::LOGICAL);
}
