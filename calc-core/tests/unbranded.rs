//! The `unbranded` feature (PLI-75): firmware for people who build their own clone shows no
//! "p'lisp" to a user. Run with `cargo test -p calc-core --features unbranded --test unbranded`.
#![cfg(feature = "unbranded")]
use calc_core::{Env, eval, print, read};

fn run(src: &str) -> String {
    match eval(&read(src).unwrap(), &Env::new()) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

#[test]
fn thank_keeps_the_egg_but_not_the_name() {
    assert_eq!(run("(thank \"Ada\")"), "Thank 'Ada' for your support!");
    assert_eq!(run("(thank)"), "Thank you for your support!");
}

#[test]
fn doc_text_and_the_model_name_carry_no_brand() {
    let shown = run("(with-out-str (clojure.repl/doc clojure-version))");
    assert!(!shown.to_lowercase().contains("p'lisp"), "{shown}");
    assert!(shown.contains("the device"), "{shown}");
    assert_eq!(calc_core::services::MODEL_NAME, "Calculator");
    assert_eq!(
        calc_core::services::DeviceInfo::default().model,
        "Calculator"
    );
}

#[test]
fn every_embedded_doc_line_and_the_game_source_are_clean() {
    for text in [calc_core::corelib::repl::DOCS, calc_core::clojure_app::GAME] {
        assert!(!text.to_lowercase().contains("p'lisp"));
    }
}
