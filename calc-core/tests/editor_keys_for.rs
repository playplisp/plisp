//! `keys_for` (CONTRACTS §12.2): the property "pressing it yields buffer == form before `=`".
use calc_core::{Editor, Input, Key, keys_for};
use proptest::prelude::*;

fn typed_buffer(form: &str) -> String {
    let mut keys = keys_for(form);
    assert_eq!(keys.pop(), Some(Input::Key(Key::Eq)), "ends with =");
    let mut ed = Editor::new();
    for k in keys {
        ed.input(k);
    }
    ed.view().buffer.to_string()
}

#[test]
fn examples_type_exactly() {
    for f in [
        "(+ 1 1)",
        "(+ 1 (* 2 3))",
        "(* -5 3)",
        "(- 5)",
        "(zero? 0)",
        "(*' 2 3)",
        "(sqrt 9)",
        "(sq 3)",
        "(pow 2 3)",
        "(% 20)",
        "(/ @m 4)",
        "(+ ans 1)",
        "(* (+ 1 2)3)",
        "( + 1)",
        "(+  1   2)",
        "+ 1 2",
        "- 5",
        "x-5",
        "ans",
        "ansx",
        "(m+ (* 3 2.49))",
        "[1 (+ 1 1) 3]",
        "((fn [x] (*' x x)) 7)",
        "",
        " ",
    ] {
        assert_eq!(typed_buffer(f), f, "{f:?}");
    }
}

#[test]
fn whitespace_is_normalised_to_spaces() {
    assert_eq!(typed_buffer("(+\t1\n1)"), "(+ 1 1)");
}

#[test]
fn uses_keypad_keys_where_the_pad_can_type() {
    let k = Input::Key;
    assert_eq!(
        keys_for("(* -5 3)"),
        vec![
            k(Key::Shift),
            k(Key::C),
            k(Key::Open),
            k(Key::Mul),
            k(Key::Shift),
            k(Key::Sub),
            k(Key::Digit(5)),
            k(Key::Spc),
            k(Key::Digit(3)),
            k(Key::Close),
            k(Key::Eq)
        ]
    );
    assert_eq!(
        keys_for("(sqrt 9)"),
        vec![
            k(Key::Shift),
            k(Key::C),
            k(Key::Open),
            k(Key::Sqrt),
            k(Key::Digit(9)),
            k(Key::Close),
            k(Key::Eq)
        ]
    );
    assert_eq!(
        keys_for("(+ ans @m)"),
        vec![
            k(Key::Shift),
            k(Key::C),
            k(Key::Open),
            k(Key::Add),
            k(Key::Ans),
            k(Key::Spc),
            k(Key::Mr),
            k(Key::Close),
            k(Key::Eq)
        ]
    );
    // letters and `'` and `?` have no key
    assert_eq!(
        keys_for("(*' x)"),
        vec![
            k(Key::Shift),
            k(Key::C),
            k(Key::Open),
            Input::Text('*'),
            Input::Text('\''),
            k(Key::Spc),
            Input::Text('x'),
            k(Key::Close),
            k(Key::Eq)
        ]
    );
}

#[test]
fn keys_for_types_exactly_even_after_a_result_or_an_error() {
    // after a result, Continue from answer is armed; the leading AC disarms it
    let mut ed = Editor::new();
    for k in keys_for("(+ 40 2)") {
        ed.input(k);
    }
    assert_eq!(ed.view().ans, Some("42"));
    let mut keys = keys_for("+ 1 2");
    keys.pop();
    for k in keys {
        ed.input(k);
    }
    assert_eq!(ed.view().buffer, "+ 1 2");
    // after an error the buffer is kept; the leading AC clears it
    let mut ed = Editor::new();
    for k in keys_for("(foo)") {
        ed.input(k);
    }
    assert_eq!(ed.view().buffer, "(foo)");
    for k in keys_for("(+ 1 1)") {
        ed.input(k);
    }
    assert_eq!(ed.view().history[1].output, Ok("2".to_string()));
}

/// Clojure-ish forms from tokens: digits, operators with and without spaces, parens, spaces,
/// symbols, negative numbers, shortcut words.
fn form_strategy() -> impl Strategy<Value = String> {
    let token = prop_oneof![
        Just("0"),
        Just("7"),
        Just("12"),
        Just("2.49"),
        Just("-5"),
        Just("-"),
        Just("+"),
        Just("*"),
        Just("/"),
        Just("+ "),
        Just("- "),
        Just("* "),
        Just("/ "),
        Just("("),
        Just(")"),
        Just(" "),
        Just("  "),
        Just("ans"),
        Just("zero?"),
        Just("*'"),
        Just("x"),
        Just("@m"),
        Just("sqrt "),
        Just("sq "),
        Just("pow "),
        Just("% "),
        Just("["),
        Just("]"),
        Just("'"),
        Just("nil"),
        Just("\t"),
        Just("\n"),
        Just("\u{1}"),
        Just("\u{7f}"),
    ];
    proptest::collection::vec(token, 0..24).prop_map(|v| v.concat())
}

/// Whitespace becomes a space; other control chars are removed.
fn expected(form: &str) -> String {
    form.chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

#[test]
fn control_chars_are_dropped() {
    assert_eq!(typed_buffer("(+\u{1} 1\u{7f}\t2)"), "(+ 1 2)");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn pressing_keys_for_yields_the_form(form in form_strategy()) {
        prop_assert_eq!(typed_buffer(&form), expected(&form));
    }

    #[test]
    fn any_printable_ascii_form_round_trips(form in "[ -~]{0,40}") {
        prop_assert_eq!(typed_buffer(&form), form);
    }

    #[test]
    fn any_ascii_incl_controls(form in "[\\x00-\\x7f]{0,40}") {
        prop_assert_eq!(typed_buffer(&form), expected(&form));
    }

    #[test]
    fn keys_for_never_panics_the_editor_on_eval(form in "[ -~]{0,40}") {
        let mut ed = Editor::new();
        for k in keys_for(&form) {
            ed.input(k);
        }
        // whatever happened, the view is coherent
        let v = ed.view();
        prop_assert!(v.cursor <= v.buffer.chars().count());
    }
}
