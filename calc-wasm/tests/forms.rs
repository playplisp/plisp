//! LP-5 / brief §6.3: the page's lessons and More-to-try cards, through the device's real path.
//!
//! The forms are copied as data from the design (`design/Main.dc.html`, `var LESSONS` and
//! `var FEATURES`, handoff of 2026-11-18). When the page's `LESSONS` / `FEATURES` change, change
//! these lists with them. Inputs are the text the page's keypad builds for each form (`keyText`
//! over `formToKeys(form)`), which for these forms is the form itself.
use calc_wasm::{Calc, Shown};
use std::process::Command;

/// `LESSONS[*].form` in Main.dc.html, with the result line 2 shows.
const LESSONS: &[(&str, &str)] = &[
    ("(+ 1 1)", "2"),
    ("(+ 0.1 0.2)", "0.3"),
    ("(/ 1 3)", "1/3"),
    ("(pow 2 100)", "1267650600228229401496703205376"),
];

/// `FEATURES[*].form` in Main.dc.html. The card's `result` is shown in a comment where it is
/// abbreviated on the card (`1267650600228…`).
const FEATURES: &[(&str, &str)] = &[
    ("(+ 0.1 0.2)", "0.3"),
    ("(+ 1/3 1/6)", "1/2"),
    ("(* 80 (% 15))", "12"),
    ("(pow 2 100)", "1267650600228229401496703205376"), // card: 1267650600228…
    ("(* 2 (+ 3 4))", "14"),
    ("(m+ 5)", "5"), // on a fresh calculator
];

/// Brief §6.3, verbatim.
const BRIEF: &[(&str, &str)] = &[
    ("(+ 1 1)", "2"),
    ("(+ 0.1 0.2)", "0.3"),
    ("(/ 1 3)", "1/3"),
    ("(pow 2 100)", "1267650600228229401496703205376"),
    ("(+ 1/3 1/6)", "1/2"),
    ("(* 80 (% 15))", "12"),
    ("(* 2 (+ 3 4))", "14"),
];

fn ok(text: &str) -> Shown {
    Shown {
        ok: true,
        text: text.to_string(),
        out: String::new(),
    }
}

fn check_fresh(cases: &[(&str, &str)]) {
    for (form, want) in cases {
        let got = Calc::new().evaluate(form);
        assert_eq!(got, ok(want), "{form}");
    }
}

#[test]
fn brief_section_6_3() {
    check_fresh(BRIEF);
}

#[test]
fn lessons() {
    check_fresh(LESSONS);
}

#[test]
fn features() {
    check_fresh(FEATURES);
}

#[test]
fn one_calculator_runs_them_all_in_order() {
    // The page keeps one calculator: playing every lesson and card in a row must not drift.
    let mut c = Calc::new();
    for (form, want) in LESSONS.iter().chain(FEATURES) {
        assert_eq!(c.evaluate(form), ok(want), "{form}");
    }
}

#[test]
fn memory_and_ans_carry_over() {
    let mut c = Calc::new();
    assert_eq!(c.evaluate("@m"), ok("0"));
    assert_eq!(c.evaluate("(m+ 5)"), ok("5"));
    // The device's m+ returns its argument (prelude `(defn m+ [x] (swap! m + x) x)`), so a second
    // (m+ 5) shows 5, not the new memory 10 (the design's JS evaluator shows 10).
    assert_eq!(c.evaluate("(m+ 5)"), ok("5"));
    assert_eq!(c.evaluate("@m"), ok("10"));
    assert_eq!(c.evaluate("(m- 3)"), ok("3"));
    assert_eq!(c.evaluate("@m"), ok("7"));
    assert_eq!(c.evaluate("(+ 40 2)"), ok("42"));
    assert_eq!(c.evaluate("(* ans 2)"), ok("84"));
    assert_eq!(c.evaluate("(sq 3)"), ok("9"));
    assert_eq!(c.evaluate("(sqrt 16)"), ok("4"));
}

#[test]
fn mc_clears_memory_and_keeps_ans() {
    let mut c = Calc::new();
    assert_eq!(c.evaluate("(m+ 5)"), ok("5"));
    assert_eq!(c.evaluate("(+ 40 2)"), ok("42"));
    c.clear_memory();
    assert_eq!(c.evaluate("ans"), ok("42"), "MC must not change ans");
    assert_eq!(c.evaluate("@m"), ok("0"), "MC empties memory");
}

#[test]
fn errors_and_hints_are_the_devices_text() {
    let mut c = Calc::new();
    // Nothing typed: nothing evaluates.
    assert_eq!(
        c.evaluate(""),
        Shown {
            ok: false,
            text: String::new(),
            out: String::new()
        }
    );
    // `=` closes open forms on the device (the JS evaluator says "needs )").
    assert_eq!(c.evaluate("(+ 1 2"), ok("3"));
    for (input, want) in [
        ("1 2", "start with ("),
        ("(+ 1 1))", "extra )"),
    ] {
        let got = c.evaluate(input);
        assert_eq!(got.text, want, "{input}");
        assert!(!got.ok, "{input}");
    }
    // The device's short error text (calc-device `short_error`), not `eval error: ...`.
    for (input, want) in [
        ("(/ 1 0)", "÷ by zero"),
        ("(foo 1)", "Unable to resolve symbol: foo"),
    ] {
        let got = c.evaluate(input);
        assert_eq!(got.text, want, "{input}");
        assert!(!got.ok, "{input}");
    }
    // After an error the next form still evaluates.
    assert_eq!(c.evaluate("(+ 1 1)"), ok("2"));
}

/// Optional: the forms babashka can evaluate (no calculator-only built-ins `%`/`pow`), checked
/// against `tools/oracle.bb` the way lab's H1 suite runs it. Skipped when `bb` is not on PATH.
#[test]
fn babashka_oracle_agrees() {
    let forms = ["(+ 1 1)", "(+ 0.1 0.2)", "(/ 1 3)", "(+ 1/3 1/6)", "(* 2 (+ 3 4))", "(m+ 5)"];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root");
    let out = match Command::new("bb")
        .arg(root.join("tools").join("oracle.bb"))
        .args(forms)
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            eprintln!("SKIPPED babashka_oracle_agrees: `bb` is not on PATH ({e})");
            return;
        }
    };
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), forms.len(), "oracle stdout: {text}");
    let mut c = Calc::new();
    for (form, oracle) in forms.iter().zip(lines) {
        let got = c.evaluate(form);
        // Line 2 hides a BigInt's `N` (§14.6); the oracle prints Clojure's pr-str.
        assert_eq!(got.text, oracle.trim_end_matches('N'), "{form}");
    }
}
