//! The wasm module's screen is the calc panel's: 200 x 120 dots at the panel file's dot pitch, as `screen_w` and
//! `screen_h` tell `core.js` (SCR1-T9b). The numbers are in `lib.rs`; this test reads `web/public/panel.json`.
use calc_wasm::{PITCH_UM, SCREEN_BYTES, SCREEN_H, SCREEN_W};

fn numbers(src: &str, key: &str) -> Vec<f64> {
    let after = src.split(&format!("\"{key}\": ")).nth(1).unwrap_or_else(|| panic!("panel.json: no {key}"));
    let after = after.trim_start().trim_start_matches('[');
    after.split(|c| c == ']' || c == ',' && key == "scale").next().unwrap().split(',').map(|n| n.trim().parse().expect("a number")).collect()
}

#[test]
fn the_wasm_screen_is_the_panels() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../web/public/panel.json")).expect("panel.json");
    let logical = numbers(&src, "logical");
    assert_eq!((SCREEN_W as f64, SCREEN_H as f64), (logical[0], logical[1]), "panel.json logical");
    let (pitch, scale) = (numbers(&src, "pitch")[0], numbers(&src, "scale")[0]);
    assert_eq!(PITCH_UM, (pitch * scale * 1000.0).round() as u32, "pitch x scale in micrometres");
    assert_eq!(SCREEN_BYTES, SCREEN_W * SCREEN_H / 8);
}
