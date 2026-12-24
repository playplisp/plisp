//! Bug hunt: property tests. Random token soup must never panic the editor; printed data must
//! read back as the same data.
use calc_core::{Editor, Input, Key};
use proptest::prelude::*;

fn run(src: &str) -> Result<String, String> {
    let mut e = Editor::new();
    for c in src.chars() {
        e.input(Input::Text(c));
    }
    e.press(Key::Eq);
    e.view()
        .history
        .last()
        .map(|h| h.output.clone())
        .unwrap_or(Ok(String::new()))
}

fn tok() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "(", ")", "[", "]", "{", "}", "#", "'", "`", "~", "~@", "@", "\"", "\\", ";", "^", "%", "%1",
        "%&", "1", "0", "-1", "0.5", "1/2", "1E3", " ", " ", "a", "b", ":k", "::k", "fn", "let",
        "if", "do", "&", "#(", "#_", "#{", "#\"", "\\a", "\\newline", "\\u0041", "str", "+", "/",
        "conj", "get", "assoc", "map", "first", "nth", "subs", "def", "defn", "ns", "quote",
        "->", "->>", "for", "doseq", "case", "cond", "when", "and", "or", "pr-str", "read-string",
        "apply", "re-find", "é", "\u{1F600}", "9223372036854775807", "##Inf", "nil", "true",
    ])
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 1500, ..ProptestConfig::default() })]

    #[test]
    fn token_soup_never_panics(toks in prop::collection::vec(tok(), 1..24)) {
        let src: String = toks.concat();
        let r = std::panic::catch_unwind(|| run(&src));
        prop_assert!(r.is_ok(), "panic on {src:?}");
    }
}

fn atom() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<i64>().prop_map(|n| n.to_string()),
        (any::<i32>(), 1i32..1000).prop_map(|(a, b)| format!("{a}/{b}")),
        "[a-z]{1,4}".prop_map(|s| format!(":{s}")),
        "[a-z]{1,4}".prop_map(|s| format!("'{s}")),
        prop::string::string_regex("[ -~é\u{1F600}\n\t]{0,6}").unwrap().prop_map(|s| {
            let mut o = String::from("\"");
            for c in s.chars() {
                match c {
                    '"' => o.push_str("\\\""),
                    '\\' => o.push_str("\\\\"),
                    '\n' => o.push_str("\\n"),
                    '\t' => o.push_str("\\t"),
                    c => o.push(c),
                }
            }
            o.push('"');
            o
        }),
        Just("nil".to_string()),
        Just("true".to_string()),
        Just("\\a".to_string()),
        Just("\\space".to_string()),
    ]
}

fn data() -> impl Strategy<Value = String> {
    atom().prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(|v| format!("[{}]", v.join(" "))),
            prop::collection::vec(inner.clone(), 0..4).prop_map(|v| format!("(list {})", v.join(" "))),
            prop::collection::vec((inner.clone(), inner.clone()), 0..3)
                .prop_map(|v| format!("(hash-map {})", v.iter().map(|(k, x)| format!("{k} {x}")).collect::<Vec<_>>().join(" "))),
            prop::collection::vec(inner, 0..4).prop_map(|v| format!("(hash-set {})", v.join(" "))),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 600, ..ProptestConfig::default() })]

    #[test]
    fn printed_data_reads_back_equal(d in data()) {
        let src = format!("(let [x {d}] (= x (read-string (pr-str x))))");
        let r = run(&src);
        prop_assert!(r == Ok("true".into()) || r.is_err(), "{src} => {r:?}");
        if let Ok(v) = &r { prop_assert_eq!(v, "true", "{}", src); }
    }
}

#[test]
fn harness_sanity() {
    assert_eq!(run("(+ 1 2)"), Ok("3".into()));
    assert_eq!(run("(let [x [1 \"a\\n\"]] (= x (read-string (pr-str x))))"), Ok("true".into()));
    assert_eq!(run("(let [x (hash-set 1 2)] (pr-str x))"), Ok("\"#{1 2}\"".into()));
}

fn any_key() -> impl Strategy<Value = calc_core::Key> {
    prop::sample::select(calc_core::keys::ALL_KEYS.to_vec())
}

fn any_input() -> impl Strategy<Value = Input> {
    use calc_core::keys::EncoderEvent::*;
    prop_oneof![
        8 => any_key().prop_map(Input::Key),
        3 => prop::sample::select(vec!['a', 'é', '\u{1F600}', '(', ')', '"', ' ', '\\', ';', '1']).prop_map(Input::Text),
        2 => prop::sample::select(vec![Cw, Ccw, Press]).prop_map(Input::Encoder),
        1 => any_key().prop_map(Input::Hold),
        1 => any_key().prop_map(Input::KeyDown),
        1 => any_key().prop_map(Input::KeyUp),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 800, ..ProptestConfig::default() })]

    /// Any input sequence leaves the cursor on a character boundary inside the buffer.
    #[test]
    fn key_sequences_keep_the_cursor_inside_the_buffer(seq in prop::collection::vec(any_input(), 1..60)) {
        let mut e = Editor::new();
        for i in &seq {
            e.input(*i);
            let v = e.view();
            prop_assert!(v.cursor <= v.buffer.chars().count(), "cursor {} past {:?} after {:?}", v.cursor, v.buffer, seq);
        }
    }
}
