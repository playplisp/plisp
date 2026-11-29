//! A keyboard plugged into the calculator of the home page's tour: keys in, the device's screen out.
use calc_wasm::{Calc, KEY_BACKSPACE, KEY_CAP, KEY_ENTER, KEY_ESCAPE, KEY_LEFT, KEY_WHEEL};

fn type_(c: &mut Calc, s: &str) {
    for ch in s.chars() {
        c.key(ch as u32);
    }
}

#[test]
fn a_typed_function_is_defined_and_runs() {
    let mut c = Calc::new();
    type_(&mut c, "(defn sq [x] (* x x))");
    c.key(KEY_ENTER);
    assert_eq!(c.screen().1, "#'user/sq");
    let before = c.screen().0;
    type_(&mut c, "(sq 12)");
    assert_ne!(c.screen().0, before, "what is typed shows");
    c.key(KEY_ENTER);
    assert_eq!(c.screen().1, "144");
}

#[test]
fn backspace_escape_and_the_arrows() {
    let mut c = Calc::new();
    let empty = c.screen().0;
    type_(&mut c, "(+ 1 23");
    c.key(KEY_BACKSPACE);
    c.key(KEY_LEFT);
    type_(&mut c, "9");
    c.key(KEY_ENTER);
    assert_eq!(c.screen().1, "93", "1 + 92: the 9 goes in before the 2");
    c.key(KEY_ESCAPE);
    type_(&mut c, "(");
    assert_ne!(c.screen().0, empty);
    c.key(KEY_ESCAPE);
    let clear = c.screen().0;
    for bad in [0, 8, 0xD800, 0x11_0006, KEY_CAP - 1, KEY_CAP + 26, u32::MAX] {
        c.key(bad);
    }
    assert_eq!(c.screen().0, clear, "a code that is no key does nothing");
}

/// The caps in the order the page sends them (`CAPS` in web/public/js/tour-keys.js).
#[test]
fn the_calculators_own_keys() {
    let js = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../web/public/js/tour-keys.js")).unwrap();
    let line = js.lines().find(|l| l.starts_with("export const CAPS")).unwrap();
    let caps: Vec<&str> = line.split('\'').nth(1).unwrap().split(' ').collect();
    let want: Vec<&str> = calc_core::keys::ALL_KEYS.iter().map(|k| calc_core::keys::keycap(*k)).collect();
    assert_eq!(caps, want);
    let mut c = Calc::new();
    for k in ["(", "+", "7", "SPC", "8", ")", "="] {
        c.key(KEY_CAP + caps.iter().position(|x| *x == k).unwrap() as u32);
    }
    assert_eq!(c.screen().1, "15");
    c.key(KEY_WHEEL);
    c.screen();
}

#[test]
fn any_text_and_any_length_is_safe_and_sq_stays() {
    let mut c = Calc::new();
    type_(&mut c, "(defn sq [x] (* x x))");
    c.key(KEY_ENTER);
    for ch in ['é', '€', '😀', 'ß', '\u{301}', '\u{202e}', '"', '\\', '#', '`', '~'] {
        c.key(ch as u32);
        c.screen();
        c.key(KEY_ENTER);
        c.screen();
        c.key(KEY_ESCAPE);
    }
    for ch in ['(', '[', '9', 'x', ' ', '\''] {
        for _ in 0..3000 {
            c.key(ch as u32);
        }
        c.screen();
        c.key(KEY_ENTER);
        c.screen();
        c.key(KEY_ESCAPE);
    }
    type_(&mut c, "(sq 12)");
    c.key(KEY_ENTER);
    assert_eq!(c.screen().1, "144");
}
