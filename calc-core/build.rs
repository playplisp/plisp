//! Writes the built-ins' docs table (`src/corelib/docs.txt`) and the `plisp.game` source
//! (`src/plisp_game.clj`) to `OUT_DIR`. With the `docs` feature off, each docs line keeps its name
//! and arglists and loses its doc text (docs/design/runtime-size.md §4). With the `unbranded`
//! feature on (PLI-75), the brand name that a user could read in doc text or source is replaced by
//! "the device"; with it off, both files are copied byte for byte.
use std::{env, fs, path::Path};

/// The brand as users see it. Internal names (`plisp.game`, `plisp/snake`) have no apostrophe.
const BRAND: &str = "p'lisp";
const NEUTRAL: &str = "the device";

fn scrub(text: String) -> String {
    if env::var_os("CARGO_FEATURE_UNBRANDED").is_some() {
        text.replace(&format!("The {BRAND}"), NEUTRAL)
            .replace(BRAND, NEUTRAL)
    } else {
        text
    }
}

fn main() {
    let out_dir = env::var("OUT_DIR").expect("OUT_DIR");
    let src = "src/corelib/docs.txt";
    println!("cargo::rerun-if-changed={src}");
    let text = fs::read_to_string(src).expect("read docs.txt");
    let out = if env::var_os("CARGO_FEATURE_DOCS").is_some() {
        text
    } else {
        let mut s = String::with_capacity(text.len() / 2);
        for line in text.lines() {
            let mut p = line.splitn(3, '|');
            let (name, args) = (p.next().unwrap_or(""), p.next().unwrap_or(""));
            s.push_str(name);
            s.push('|');
            s.push_str(args);
            s.push_str("|\n");
        }
        s
    };
    fs::write(Path::new(&out_dir).join("docs.txt"), scrub(out)).expect("write docs.txt");

    let game = "src/plisp_game.clj";
    println!("cargo::rerun-if-changed={game}");
    let text = fs::read_to_string(game).expect("read plisp_game.clj");
    fs::write(Path::new(&out_dir).join("plisp_game.clj"), scrub(text))
        .expect("write plisp_game.clj");
}
