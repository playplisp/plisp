//! Writes the built-ins' docs table (`src/corelib/docs.txt`) to `OUT_DIR`. With the `docs` feature
//! off, each line keeps its name and arglists and loses its doc text (docs/design/runtime-size.md §4).
use std::{env, fs, path::Path};

fn main() {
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
    let dest = Path::new(&env::var("OUT_DIR").expect("OUT_DIR")).join("docs.txt");
    fs::write(dest, out).expect("write docs.txt");
}
