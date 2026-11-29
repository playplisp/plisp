// Prints the keypad layout as JSON for the website (`web/public/keymap.json`), so the page's
// keypad is built from `KEYMAP` and `SHIFT_PAIRS` and cannot drift from the device.
//
//   cargo run -p calc-device --example keymap_json -- web/public/keymap.json
//
// With no argument it prints to stdout. `tests/keymap_json.rs` include!s this file and fails if
// the committed JSON differs from `keymap_json()`. Plain `//` comments only: an inner doc comment
// would break the include!.

use calc_core::keys::{keycap, shift_legend, Key};
use calc_device::keypad::KEYMAP;

/// The colour class the page uses for a key.
fn key_kind(k: Key) -> &'static str {
    match k {
        Key::Shift => "shift",
        Key::C | Key::Del => "clear",
        Key::Mr | Key::MPlus | Key::Ans | Key::Spc => "fn",
        Key::Sqrt | Key::Mul | Key::Div | Key::Add | Key::Sub => "op",
        Key::Open | Key::Close => "paren",
        Key::Digit(_) | Key::Dot => "num",
        Key::Eq => "eq",
    }
}

/// A stable identifier for a key (the `Key` variant name).
fn key_id(k: Key) -> String {
    match k {
        Key::Digit(d) => format!("Digit{d}"),
        other => format!("{other:?}"),
    }
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The whole layout: one array per matrix row, spare positions left out.
pub fn keymap_json() -> String {
    let mut out = String::from("{\n  \"source\": \"calc-device KEYMAP + calc-core SHIFT_PAIRS (cargo run -p calc-device --example keymap_json)\",\n  \"rows\": [\n");
    let rows: Vec<String> = KEYMAP
        .iter()
        .map(|row| {
            let keys: Vec<String> = row
                .iter()
                .flatten()
                .map(|&k| {
                    let shift = match shift_legend(k) {
                        Some(l) => json_str(l),
                        None => "null".into(),
                    };
                    format!(
                        "      {{ \"id\": {}, \"cap\": {}, \"shift\": {}, \"kind\": {} }}",
                        json_str(&key_id(k)),
                        json_str(keycap(k)),
                        shift,
                        json_str(key_kind(k))
                    )
                })
                .collect();
            format!("    [\n{}\n    ]", keys.join(",\n"))
        })
        .collect();
    out.push_str(&rows.join(",\n"));
    out.push_str("\n  ]\n}\n");
    out
}

#[allow(dead_code)] // unused when tests/keymap_json.rs include!s this file
fn main() {
    let json = keymap_json();
    match std::env::args().nth(1) {
        Some(path) => std::fs::write(&path, json).expect("write keymap json"),
        None => print!("{json}"),
    }
}
