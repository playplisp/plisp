//! Bug hunt: wrong numeric answers. Each test fails on main for the reason in its comment.
use calc_core::{Editor, Input, Key};

fn calc(src: &str) -> Result<String, String> {
    let mut e = Editor::new();
    for c in src.chars() {
        e.input(Input::Text(c));
    }
    e.press(Key::Eq);
    e.view().history.last().unwrap().output.clone()
}

#[test]
fn control_int_refuses_an_out_of_range_double() {
    // `int` already reports the range error that `long` should report.
    assert!(calc("(int (double (pow 10 10)))").is_err());
}

#[test]
fn long_of_a_double_past_i64_is_an_error() {
    // BUG: math.rs trunc_i64 uses `*d as i64`, which saturates: 10^19 becomes 9223372036854775807,
    // a silent wrong answer. `int` and `char` error on the same input.
    let r = calc("(long (double (pow 10 19)))");
    assert!(r.is_err(), "got {r:?}");
}

#[test]
fn double_power_with_a_negative_exponent_keeps_a_subnormal() {
    // BUG: numbers.rs powi_f64 computes 1.0 / (10^310) after 10^310 overflowed to infinity,
    // so the result is 0.0. The true value is 1.0E-310.
    let r = calc("(pos? (pow (double 10) -310))");
    assert_eq!(r, Ok("true".into()));
}

#[test]
fn quot_of_doubles_never_returns_nan_for_finite_inputs() {
    // BUG: math.rs divides, then computes q - q % 1.0; an infinite q gives NaN.
    let r = calc("(quot (double (pow 10 300)) (double (/ 1 (pow 10 300))))");
    assert_ne!(r, Ok("##NaN".into()));
}

#[test]
fn index_of_with_a_huge_start_index_finds_nothing() {
    // BUG: string_ns.rs from_arg truncates the start index with `as i32`; 2^32 becomes 0 and the
    // search starts at the front. Clojure returns nil.
    let r = calc("(clojure.string/index-of \"abc\" \"a\" 4294967296)");
    assert_eq!(r, Ok("nil".into()));
}

#[test]
fn rationalize_treats_doubles_like_decimal_literals() {
    // Inconsistent: (rationalize 0.5) is 1/2 but the same value as a double stays 0.5.
    assert_eq!(calc("(rationalize (double 0.5))"), calc("(rationalize 0.5)"));
}
