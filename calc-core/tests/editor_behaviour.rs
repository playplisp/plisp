//! Editor behaviour tests. Independent of the language except the stub-safe "(+ 1 1)" => "2".
use calc_core::editor::HISTORY_LIMIT;
use calc_core::{Editor, Entry, Input, Key, keys_for};

fn type_str(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.input(Input::Text(c));
    }
}

#[test]
fn typing_char_by_char_then_eval() {
    let mut ed = Editor::new();
    type_str(&mut ed, "(+ 1 1)");
    assert_eq!(ed.view().buffer, "(+ 1 1)");
    assert!(ed.view().history.is_empty());
    ed.press(Key::Eq);
    let v = ed.view();
    assert_eq!(v.buffer, "");
    assert_eq!(v.history.len(), 1);
    assert_eq!(v.history[0].input, "(+ 1 1)");
    assert_eq!(v.history[0].output, Ok("2".to_string()));
}

#[test]
fn error_entry_is_kept_in_history_and_buffer() {
    let mut ed = Editor::new();
    type_str(&mut ed, "(+ 1 x");
    ed.press(Key::Eq);
    // `=` closed the form; the eval error keeps the (closed) entry for fixing (R§9).
    let e = &ed.view().history[0];
    assert_eq!(e.input, "(+ 1 x)");
    let msg = e.output.as_ref().unwrap_err();
    assert!(msg.starts_with("eval error:"), "{msg}");
    assert_eq!(ed.view().buffer, "(+ 1 x)");
}

#[test]
fn del_semantics() {
    let mut ed = Editor::new();
    ed.press(Key::Del); // no-op on empty
    assert_eq!(ed.view().buffer, "");
    type_str(&mut ed, "ab");
    ed.press(Key::Del);
    assert_eq!(ed.view().buffer, "a");
    ed.press(Key::Del);
    ed.press(Key::Del);
    assert_eq!(ed.view().buffer, "");
    assert!(ed.view().history.is_empty());
}

#[test]
fn eval_on_blank_is_noop() {
    let mut ed = Editor::new();
    ed.press(Key::Eq);
    assert!(ed.view().history.is_empty());
    type_str(&mut ed, "  \t ");
    ed.press(Key::Eq);
    assert!(ed.view().history.is_empty());
    // whitespace buffer is left untouched by the no-op
    assert_eq!(ed.view().buffer, "   ".to_string() + "");
}

#[test]
fn control_chars_ignored() {
    let mut ed = Editor::new();
    for c in ['\n', '\r', '\t', '\u{7f}', '\u{8}', '\0'] {
        ed.input(Input::Text(c));
    }
    assert_eq!(ed.view().buffer, "");
    type_str(&mut ed, "1\n2");
    assert_eq!(ed.view().buffer, "12");
}

#[test]
fn history_limit_drops_oldest() {
    let mut ed = Editor::new();
    for i in 0..(HISTORY_LIMIT + 5) {
        type_str(&mut ed, &format!("{i}"));
        ed.press(Key::Eq);
    }
    let h = ed.view().history;
    assert_eq!(h.len(), HISTORY_LIMIT);
    assert_eq!(h[0].input, "5");
    assert_eq!(h[HISTORY_LIMIT - 1].input, format!("{}", HISTORY_LIMIT + 4));
}

fn hist_bytes(ed: &Editor) -> usize {
    ed.view()
        .history
        .iter()
        .map(|e| e.input.len() + e.output.as_ref().map_or_else(|s| s.len(), |s| s.len()))
        .sum()
}

#[test]
fn history_byte_cap_drops_oldest_keeps_newest() {
    use calc_core::editor::HISTORY_BYTES;
    let mut ed = Editor::new();
    // ~1000-byte inputs, small outputs: 12 of them overflow 8192 bytes before the entry limit
    let big = |n: usize| format!("(+{} {n})", " 1".repeat(496));
    for n in 0..12 {
        type_str(&mut ed, &big(n));
        ed.press(Key::Eq);
        assert!(hist_bytes(&ed) <= HISTORY_BYTES || ed.view().history.len() == 1);
    }
    let h = ed.view().history;
    assert!(h.len() < 12 && h.len() >= 2, "{}", h.len());
    assert_eq!(h[h.len() - 1].input, big(11));
}

#[test]
fn keys_for_uses_the_fewest_keys_then_eval() {
    let keys = keys_for("(+ 1 1)");
    let k = Input::Key;
    assert_eq!(
        keys,
        vec![
            k(Key::Shift),
            k(Key::C),
            k(Key::Open),
            k(Key::Add),
            k(Key::Digit(1)),
            k(Key::Spc),
            k(Key::Digit(1)),
            k(Key::Close),
            k(Key::Eq)
        ]
    );
    assert_eq!(keys_for(""), vec![k(Key::Shift), k(Key::C), k(Key::Eq)]);
}

#[test]
fn keys_for_maps_whitespace_to_space() {
    let keys = keys_for("a\tb\nc\rd e");
    let expect: Vec<Input> = [
        Input::Key(Key::Shift),
        Input::Key(Key::C),
        Input::Text('a'),
        Input::Key(Key::Spc),
        Input::Text('b'),
        Input::Key(Key::Spc),
    ]
    .into_iter()
    .chain([
        Input::Text('c'),
        Input::Key(Key::Spc),
        Input::Text('d'),
        Input::Key(Key::Spc),
    ])
    .chain([Input::Text('e'), Input::Key(Key::Eq)])
    .collect();
    assert_eq!(keys, expect);
}

#[test]
fn keys_for_through_input_matches_typing() {
    let mut ed = Editor::new();
    for k in keys_for("(+ 1 1)") {
        ed.input(k);
    }
    assert_eq!(ed.view().history[0].output, Ok("2".to_string()));
}

#[test]
fn keys_insert_per_primary() {
    let mut ed = Editor::new();
    for k in [
        Key::Open,
        Key::Add,
        Key::Digit(1),
        Key::Spc,
        Key::Spc,
        Key::Digit(1),
        Key::Close,
    ] {
        ed.press(k);
    }
    assert_eq!(ed.view().buffer, "(+ 1 1)");
    assert_eq!(ed.view().depth, 0);
}

#[test]
fn parse_notation_basics() {
    use calc_core::EncoderEvent;
    use calc_core::parse_notation;
    let got = parse_notation("( + 2.4 SPC SHIFT\u{2212} CW2 PRESS - * /").unwrap();
    let k = Input::Key;
    let expect = vec![
        k(Key::Open),
        k(Key::Add),
        k(Key::Digit(2)),
        k(Key::Dot),
        k(Key::Digit(4)),
        k(Key::Spc),
        k(Key::Shift),
        k(Key::Sub),
        Input::Encoder(EncoderEvent::Cw),
        Input::Encoder(EncoderEvent::Cw),
        Input::Encoder(EncoderEvent::Press),
        k(Key::Sub),
        k(Key::Mul),
        k(Key::Div),
    ];
    assert_eq!(got, expect);
    assert!(parse_notation("bogus").is_err());
}

#[test]
fn output_line_format() {
    let ok = Entry {
        input: "x".into(),
        output: Ok("2".into()),
        approx: false,
    };
    assert_eq!(ok.output_line(), "=> 2");
    let err = Entry {
        input: "x".into(),
        output: Err("read error: boom".into()),
        approx: false,
    };
    assert_eq!(err.output_line(), "!! read error: boom");
}
