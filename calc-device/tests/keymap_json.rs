//! The website's keypad (`web/public/keymap.json`) must be exactly what
//! `examples/keymap_json.rs` produces from `KEYMAP` and `SHIFT_PAIRS`. If this fails, regenerate:
//! `cargo run -p calc-device --example keymap_json -- web/public/keymap.json`.

include!("../examples/keymap_json.rs");

const COMMITTED: &str = include_str!("../../web/public/keymap.json");

#[test]
fn committed_keymap_json_matches_the_device_layout() {
    // A checkout with CRLF line endings is still the same layout.
    let committed = COMMITTED.replace("\r\n", "\n");
    assert_eq!(
        committed,
        keymap_json(),
        "web/public/keymap.json is stale; regenerate it with the example"
    );
}

#[test]
fn keymap_json_has_26_keys() {
    assert_eq!(keymap_json().matches("\"cap\":").count(), 26);
}
