//! Spec revision 5, lane L4 (docs/CONTRACTS.md §14.5, §13): fraction and exponent entry, the
//! second-`.` rule, the cue, repeat `=`, `Entry::approx`, persistence, auto-off.
//!
//! Written against the full rev-5 core (reader, numbers, atoms and prelude all landed).
use calc_core::editor::{
    AUTO_OFF_MS, CUE_MS, HINT_END_PAUSE_MS, HINT_SCROLL_MS, HISTORY_LIMIT, RESULT_COLS,
    SAVE_IDLE_MS, SNAPSHOT_MAX, Snapshot,
};
use calc_core::{
    Editor, Entry, Hint, Input, Key, MemoryServices, Services, Shown, Value, ViewMode,
    parse_notation,
};
use num_bigint::BigInt;
use proptest::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// A `Services` the test keeps a handle to (the editor owns its box).
#[derive(Clone, Default)]
struct Shared(Rc<RefCell<MemoryServices>>);

impl Services for Shared {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.0.borrow_mut().load_state()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        self.0.borrow_mut().save_state(bytes)
    }
    fn now_ms(&mut self) -> u64 {
        self.0.borrow_mut().now_ms()
    }
}

impl Shared {
    fn editor(&self) -> Editor {
        Editor::with_services(Box::new(self.clone()))
    }
    fn advance(&self, ms: u64) {
        self.0.borrow_mut().tick(ms);
    }
    fn saves(&self) -> usize {
        self.0.borrow().saves
    }
    fn saved(&self) -> Option<Vec<u8>> {
        self.0.borrow().saved.clone()
    }
}

fn keys(e: &mut Editor, notation: &str) {
    for i in parse_notation(notation).unwrap() {
        e.input(i);
    }
}

fn ed(notation: &str) -> Editor {
    let mut e = Editor::new();
    keys(&mut e, notation);
    e
}

fn text(e: &mut Editor, s: &str) {
    for c in s.chars() {
        e.input(Input::Text(c));
    }
}

fn buf(e: &Editor) -> String {
    e.view().buffer.to_string()
}

fn last_out(e: &Editor) -> Result<String, String> {
    e.view().history.last().unwrap().output.clone()
}

// ---- Fraction entry -------------------------------------------------------------------------

#[test]
fn divide_after_a_whole_number_types_a_fraction_slash() {
    assert_eq!(buf(&ed("( + 1 SPC 3 ÷ 4")), "(+ 1 3/4");
    assert_eq!(buf(&ed("3 ÷ 4")), "3/4");
}

#[test]
fn a_negative_fraction() {
    assert_eq!(buf(&ed("SHIFT− 3 ÷ 4")), "-3/4");
    assert_eq!(buf(&ed("( + SPC SHIFT− 3 ÷ 4")), "(+ -3/4");
}

#[test]
fn divide_elsewhere_inserts_slash_space() {
    assert_eq!(buf(&ed("( ÷")), "(/ ");
    assert_eq!(buf(&ed("( + 1 SPC ( ÷")), "(+ 1 (/ ");
    assert_eq!(buf(&ed("( + 1 SPC 2 ) ÷")), "(+ 1 2)/ ");
    // after a name or `ans` there are no digits to make a ratio of
    assert_eq!(buf(&ed("( ÷ ANS")), "(/ ans");
    let mut e = Editor::new();
    text(&mut e, "(x2");
    keys(&mut e, "÷");
    assert_eq!(
        buf(&e),
        "(x2/ ",
        "a digit inside a name is not a whole number"
    );
    let mut e = Editor::new();
    text(&mut e, "(+ *1");
    keys(&mut e, "÷");
    assert_eq!(buf(&e), "(+ *1/ ");
}

#[test]
fn divide_after_a_decimal_is_ignored_with_hint_and_cue() {
    let e = ed("( + 1 SPC 2.5 ÷");
    let v = e.view();
    assert_eq!(v.buffer, "(+ 1 2.5");
    assert_eq!(v.hint, Some(Hint::FractionsNeedWhole));
    assert_eq!(v.shown, Shown::Hint(Hint::FractionsNeedWhole));
    assert!(v.cue);
    // also after an exponent number and after a dangling point
    assert_eq!(
        ed("2 SHIFT. 3 ÷").view().hint,
        Some(Hint::FractionsNeedWhole)
    );
    assert_eq!(ed("2 . ÷").view().hint, Some(Hint::FractionsNeedWhole));
}

#[test]
fn divide_after_a_complete_fraction_is_ignored_with_the_cue() {
    let e = ed("3 ÷ 4 ÷");
    assert_eq!(buf(&e), "3/4");
    assert!(e.view().cue);
}

#[test]
fn a_key_that_is_not_a_digit_after_the_slash_is_ignored_with_hint_and_cue() {
    for k in [
        "+",
        "×",
        "÷",
        "SPC",
        "(",
        ")",
        ".",
        "ANS",
        "MR",
        "√",
        "SHIFT− ",
        "SHIFT.",
    ] {
        let e = ed(&format!("3 ÷ {k}"));
        let v = e.view();
        assert_eq!(v.buffer, "3/", "key {k}");
        assert_eq!(v.hint, Some(Hint::FractionNeedsDenominator), "key {k}");
        assert!(v.cue, "key {k}");
    }
}

#[test]
fn a_dangling_slash_refuses_equals_and_memory_keys() {
    let mut e = ed("( + 1 SPC 3 ÷");
    let n = e.eval_count();
    for k in ["=", "M+", "SHIFT M+"] {
        keys(&mut e, k);
        assert_eq!(e.eval_count(), n, "key {k}");
        assert_eq!(e.view().hint, Some(Hint::FractionNeedsDenominator));
        assert_eq!(buf(&e), "(+ 1 3/", "no `)` was appended");
    }
    // a digit completes it and clears the hint
    keys(&mut e, "4");
    assert_eq!(buf(&e), "(+ 1 3/4");
    assert_eq!(e.view().hint, None);
}

#[test]
fn del_ac_and_encoder_work_on_a_dangling_slash() {
    let mut e = ed("3 ÷");
    keys(&mut e, "DEL");
    assert_eq!(buf(&e), "3");
    assert!(!e.view().cue);
    keys(&mut e, "÷ AC");
    assert_eq!(buf(&e), "");
    keys(&mut e, "3 ÷ CCW");
    assert_eq!(e.view().cursor, 1);
    keys(&mut e, "CW");
    assert_eq!(buf(&e), "3/");
    assert_eq!(e.view().hint, None, "an encoder move is not an ignored key");
}

#[test]
fn text_injection_is_literal() {
    let mut e = Editor::new();
    text(&mut e, "3/+");
    assert_eq!(buf(&e), "3/+");
}

#[test]
fn fraction_entry_evaluates() {
    let e = ed("( + 1 SPC 3 ÷ 4 =");
    assert_eq!(last_out(&e), Ok("7/4".into()));
    assert_eq!(last_out(&ed("( + SHIFT− 3 ÷ 4 SPC 1 =")), Ok("1/4".into()));
}

// ---- Exponent entry -------------------------------------------------------------------------

#[test]
fn exponent_after_digits() {
    assert_eq!(buf(&ed("( × 6.022 SHIFT. 2 3 SPC 2")), "(* 6.022E23 2");
    assert_eq!(buf(&ed("1 SHIFT.")), "1E");
    assert!(!ed("1 SHIFT.").view().cue);
}

#[test]
fn exponent_then_negative_sign_then_digits() {
    assert_eq!(buf(&ed("( × 1 SHIFT. SHIFT− 3 SPC 5")), "(* 1E-3 5");
}

#[test]
fn exponent_is_refused_elsewhere() {
    for n in [
        "SHIFT.",                 // empty entry
        "( SHIFT.",               // after a paren
        "( + SHIFT.",             // after an operator's space
        "1 . SHIFT.",             // after a point
        "1 ÷ 2 SHIFT.",           // in a fraction
        "1 SHIFT. SHIFT.",        // after E
        "1 SHIFT. SHIFT− SHIFT.", // after E-
        "( ANS SHIFT.",           // after a name
    ] {
        let mut plain = n.to_string();
        plain.truncate(plain.rfind(" SHIFT.").unwrap_or(0));
        let e = ed(n);
        assert!(e.view().cue, "{n}");
        assert!(!buf(&e).ends_with("EE"), "{n}");
        assert_eq!(buf(&e), buf(&ed(&plain)), "{n}: nothing was inserted");
    }
    // a decimal's exponent is fine
    assert_eq!(buf(&ed("2.5 SHIFT.")), "2.5E");
}

#[test]
fn the_exponent_sign_is_allowed_once() {
    let e = ed("1 SHIFT. SHIFT− SHIFT−");
    assert_eq!(buf(&e), "1E-");
    assert!(e.view().cue);
    // elsewhere SHIFT− still types a plain negative sign
    assert_eq!(buf(&ed("( × SHIFT− 5")), "(* -5");
    assert_eq!(
        buf(&ed("1 SHIFT. 2 SHIFT−")),
        "1E2-",
        "only directly after E is special"
    );
}

#[test]
fn exponent_dangling_slash_gives_the_denominator_hint() {
    let e = ed("3 ÷ SHIFT.");
    assert_eq!(e.view().hint, Some(Hint::FractionNeedsDenominator));
    assert_eq!(buf(&e), "3/");
}

#[test]
fn exponent_entry_evaluates_exactly() {
    let e = ed("( × 6.022 SHIFT. 2 3 SPC 2 =");
    assert_eq!(last_out(&e), Ok("1204400000000000000000000".into()));
    let e = ed("( × 1 SHIFT. SHIFT− 3 SPC 5 =");
    assert_eq!(last_out(&e), Ok("0.005".into()));
}

// ---- Second `.` -----------------------------------------------------------------------------

#[test]
fn a_second_point_is_refused_with_the_cue() {
    let e = ed("1 . 5 .");
    assert_eq!(buf(&e), "1.5");
    assert!(e.view().cue);
    // after E
    let e = ed("1 SHIFT. 2 .");
    assert_eq!(buf(&e), "1E2");
    assert!(e.view().cue);
    let e = ed("6 . 0 2 SHIFT. 3 .");
    assert_eq!(buf(&e), "6.02E3");
    assert!(e.view().cue);
    // in a fraction
    let e = ed("3 ÷ 4 .");
    assert_eq!(buf(&e), "3/4");
    assert!(e.view().cue);
    // the first point, a new number after a space, and text are fine
    assert_eq!(buf(&ed("1 . 5 SPC 2 .")), "1.5 2.");
    assert!(!ed("1 .").view().cue);
}

// ---- The cue --------------------------------------------------------------------------------

#[test]
fn the_cue_clears_after_cue_ms_on_tick() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "1 . 5 .");
    assert!(e.view().cue);
    svc.advance(CUE_MS - 1);
    e.tick();
    assert!(e.view().cue, "still showing just before CUE_MS");
    svc.advance(1);
    e.tick();
    assert!(!e.view().cue);
    assert_eq!(buf(&e), "1.5");
}

#[test]
fn the_cue_clears_on_the_next_input() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "1 . 5 .");
    assert!(e.view().cue);
    keys(&mut e, "2");
    assert!(!e.view().cue);
    // a second ignored key restarts the clock
    keys(&mut e, ".");
    svc.advance(CUE_MS - 1);
    keys(&mut e, ".");
    svc.advance(CUE_MS - 1);
    e.tick();
    assert!(e.view().cue);
    // even an encoder move or Text clears it
    e.input(Input::Encoder(calc_core::EncoderEvent::Ccw));
    assert!(!e.view().cue);
}

// ---- Repeat `=` -----------------------------------------------------------------------------

#[test]
fn repeat_equals_integer_compound_flow() {
    let mut e = ed("1 0 0 0 =");
    assert_eq!(last_out(&e), Ok("1000".into()));
    keys(&mut e, "( × ANS SPC 2 =");
    assert_eq!(e.view().history.last().unwrap().input, "(* ans 2)");
    assert_eq!(last_out(&e), Ok("2000".into()));
    keys(&mut e, "=");
    assert_eq!(last_out(&e), Ok("4000".into()));
    keys(&mut e, "=");
    assert_eq!(last_out(&e), Ok("8000".into()));
    let v = e.view();
    assert_eq!(v.history.len(), 4, "each press is a new history entry");
    assert_eq!(v.ans, Some("8000"));
    assert_eq!(v.buffer, "");
    assert!(matches!(v.shown, Shown::Result(_)));
    // Continue from answer is still armed
    keys(&mut e, "+");
    assert_eq!(buf(&e), "(+ ans ");
}

#[test]
fn repeat_equals_does_nothing_after_ac() {
    let mut e = ed("( + 40 SPC 2 = AC");
    let n = e.eval_count();
    keys(&mut e, "=");
    assert_eq!(e.eval_count(), n);
    assert_eq!(e.view().history.len(), 1);
}

#[test]
fn repeat_equals_does_nothing_after_an_error() {
    let mut e = ed("( + 40 SPC ANS =");
    assert!(last_out(&e).is_err(), "no ans yet");
    keys(&mut e, "AC");
    let n = e.eval_count();
    keys(&mut e, "=");
    assert_eq!(e.eval_count(), n);
    // and with the error's entry kept, `=` re-evaluates that entry (not a repeat)
    let mut e = ed("( + 40 SPC ANS =");
    let n = e.eval_count();
    keys(&mut e, "=");
    assert_eq!(e.eval_count(), n + 1);
    assert_eq!(e.view().history.len(), 2);
}

#[test]
fn repeat_equals_does_nothing_after_any_other_key() {
    for other in [
        "DEL",
        "SPC",
        "AC",
        "SHIFT DEL",
        "SHIFT ANS DEL AC",
        "CW",
        "M+ AC",
    ] {
        let mut e = ed(&format!("( + 40 SPC 2 = {other}"));
        let before = e.eval_count();
        let held = buf(&e);
        if !held.is_empty() {
            continue; // the key left an entry; `=` would evaluate it, which is not a repeat
        }
        keys(&mut e, "=");
        assert_eq!(e.eval_count(), before, "after {other}");
    }
    // a cancelled SHIFT latch, SHIFT = and OFF/wake keep the arming (ruling §12.8 #9)
    let mut e = ed("( + 40 SPC 2 = SHIFT SHIFT =");
    assert_eq!(last_out(&e), Ok("42".into()));
    assert_eq!(e.view().history.len(), 2);
    keys(&mut e, "SHIFT = =");
    assert_eq!(e.view().history.len(), 3);
}

#[test]
fn repeat_equals_without_ans_shows_the_same_result() {
    let mut e = ed("( + 1 SPC 1 =");
    keys(&mut e, "=");
    keys(&mut e, "=");
    let v = e.view();
    assert_eq!(v.history.len(), 3);
    assert!(
        v.history
            .iter()
            .all(|h| h.input == "(+ 1 1)" && h.output == Ok("2".into()))
    );
    assert_eq!(v.ans, Some("2"));
}

#[test]
fn repeat_equals_is_one_evaluation_and_does_not_need_a_keypress_in_between() {
    let mut e = ed("( + ANS SPC 1 =");
    assert!(last_out(&e).is_err(), "no ans yet");
    keys(&mut e, "AC 5 = ( + ANS SPC 1 = = =");
    assert_eq!(last_out(&e), Ok("8".into()));
}

#[test]
fn repeat_equals_after_continue_from_answer() {
    let mut e = ed("( + 40 SPC 2 = + 5 =");
    assert_eq!(last_out(&e), Ok("47".into()));
    keys(&mut e, "=");
    assert_eq!(last_out(&e), Ok("52".into()));
}

#[test]
fn repeat_equals_compound_interest_decimal() {
    let mut e = ed("1 0 0 0 =");
    keys(&mut e, "( × ANS SPC 1.05 =");
    assert_eq!(last_out(&e), Ok("1050".into()));
    keys(&mut e, "=");
    assert_eq!(last_out(&e), Ok("1102.5".into()));
    keys(&mut e, "=");
    assert_eq!(last_out(&e), Ok("1157.625".into()));
}

// ---- Approx ---------------------------------------------------------------------------------

#[test]
fn exact_results_are_not_approximate() {
    let e = ed("( + 1 SPC 1 =");
    assert!(!e.view().history[0].approx);
    assert!(!e.view().approx);
}

#[test]
fn an_approximate_result_sets_entry_and_view_approx() {
    let mut e = ed("( √ 2 =");
    assert_eq!(last_out(&e), Ok("1.41421356237".into()));
    assert!(e.view().history[0].approx);
    assert!(e.view().approx);
    keys(&mut e, "AC");
    assert!(!e.view().approx, "the glyph follows the shown result");
    keys(&mut e, "( + 1 SPC 1 =");
    assert!(!e.view().approx);
}

// ---- memory_nonzero (§14.4) -----------------------------------------------------------------

#[test]
fn memory_nonzero_follows_m() {
    let mut e = Editor::new();
    assert_eq!(
        e.view().memory_nonzero,
        Some(false),
        "the prelude's m starts at 0"
    );
    text(&mut e, "(def m 5)");
    e.press(Key::Eq);
    assert_eq!(e.view().memory_nonzero, Some(true));
    text(&mut e, "(def m nil)");
    e.press(Key::Eq);
    assert_eq!(e.view().memory_nonzero, None, "not a number");
}

#[test]
fn memory_glyph_follows_the_atom() {
    let mut e = ed("( × 3 SPC 2.49 M+");
    assert_eq!(last_out(&e), Ok("7.47".into()));
    assert_eq!(e.view().memory_nonzero, Some(true));
    keys(&mut e, "SHIFT MR");
    assert_eq!(last_out(&e), Ok("0".into()));
    assert_eq!(e.view().memory_nonzero, Some(false));
}

// ---- Snapshot -------------------------------------------------------------------------------

fn int(n: i64) -> Value {
    Value::Int(n)
}

fn every_kind() -> Vec<Value> {
    let big = num_traits::pow(BigInt::from(10), 40) + BigInt::from(7);
    vec![
        Value::Nil,
        Value::Bool(true),
        Value::Bool(false),
        int(0),
        int(-42),
        int(i64::MIN),
        Value::BigInt(big.clone()),
        Value::BigInt(BigInt::from(5)), // a contagious BigInt that fits in i64 stays a BigInt
        Value::ratio(BigInt::from(-3), BigInt::from(4)).unwrap(),
        Value::decimal(BigInt::from(1050), -1, false).unwrap(),
        Value::decimal(BigInt::from(-249), 2, false).unwrap(),
        Value::decimal(BigInt::from(141421356237i64), 11, true).unwrap(),
        Value::vector(vec![int(1), Value::Nil]).unwrap(),
        Value::list(vec![
            Value::vector(vec![]).unwrap(),
            Value::ratio(BigInt::from(1), BigInt::from(3)).unwrap(),
            Value::list(vec![]).unwrap(),
        ])
        .unwrap(),
    ]
}

fn entry(input: &str, output: Result<&str, &str>, approx: bool) -> Entry {
    Entry {
        input: input.into(),
        output: output.map(String::from).map_err(String::from),
        approx,
    }
}

#[test]
fn snapshot_round_trips_every_value_kind() {
    for v in every_kind() {
        let snap = Snapshot {
            ans: Some(v.clone()),
            stars: [Some(v.clone()), Some(int(2)), None],
            m: Some(v.clone()),
            history: vec![],
        };
        let back = Snapshot::restore(&snap.encode()).unwrap_or_else(|| panic!("{v:?}"));
        assert_eq!(back, snap, "{v:?}");
    }
}

#[test]
fn snapshot_round_trips_history_with_escapes_and_approx() {
    let snap = Snapshot {
        history: vec![
            entry("(+ 1 1)", Ok("2"), false),
            entry("(sqrt 2)", Ok("1.41421356237"), true),
            entry(
                "tab\there\nnewline\r\\ back \\n",
                Err("eval error: ÷ by zero\t!"),
                false,
            ),
            entry("", Ok(""), false),
            entry("é ≈ …", Ok("é"), true),
        ],
        ..Snapshot::default()
    };
    assert_eq!(Snapshot::restore(&snap.encode()), Some(snap));
}

#[test]
fn snapshot_text_format() {
    let snap = Snapshot {
        ans: Some(Value::ratio(BigInt::from(1), BigInt::from(2)).unwrap()),
        history: vec![entry("(/ 1 2)", Ok("1/2"), false)],
        ..Snapshot::default()
    };
    assert_eq!(
        String::from_utf8(snap.encode()).unwrap(),
        "calc-snapshot 1\nans r:1:2\nh\tok\t0\t(/ 1 2)\t1/2\nend\n"
    );
}

#[test]
fn unreadable_snapshots_start_fresh() {
    let good = Snapshot {
        ans: Some(int(1)),
        history: vec![entry("1", Ok("1"), false)],
        ..Snapshot::default()
    }
    .encode();
    assert!(Snapshot::restore(&good).is_some());
    let bad: Vec<Vec<u8>> = vec![
        vec![],
        b"garbage".to_vec(),
        b"calc-snapshot 3\nend\n".to_vec(),
        b"calc-snapshot 1\nl\t0\tx\nend\n".to_vec(), // version 2 only
        b"calc-snapshot 2\nl\t0\tx\nl\t0\ty\nend\n".to_vec(),
        b"calc-snapshot 2\nl\tx\ty\nend\n".to_vec(),
        b"calc-snapshot 2\nd\tuser\t(+ 1 2)\nend\n".to_vec(),
        b"calc-snapshot 2\nv\tuser\ta\tzz\nend\n".to_vec(),
        b"calc-snapshot 1\n".to_vec(),                        // no end
        b"calc-snapshot 1\nend".to_vec(),                     // no final newline
        b"calc-snapshot 1\nend\nmore\n".to_vec(),             // trailing lines
        b"calc-snapshot 1\nans i:1\nans i:2\nend\n".to_vec(), // duplicate
        b"calc-snapshot 1\nans i:x\nend\n".to_vec(),
        b"calc-snapshot 1\nans (\nend\n".to_vec(),
        b"calc-snapshot 1\nans [ i:1 )\nend\n".to_vec(),
        b"calc-snapshot 1\nzzz i:1\nend\n".to_vec(),
        b"calc-snapshot 1\nh\tok\t2\ta\tb\nend\n".to_vec(),
        b"calc-snapshot 1\nh\tok\t0\ta\nend\n".to_vec(),
        b"calc-snapshot 1\nh\tok\t0\ta\\q\tb\nend\n".to_vec(),
        b"calc-snapshot 1\nans r:1:0\nend\n".to_vec(),
        vec![0xff, 0xfe, 0x00],
    ];
    for b in bad {
        assert_eq!(
            Snapshot::restore(&b),
            None,
            "{:?}",
            String::from_utf8_lossy(&b)
        );
        let svc = Shared::default();
        svc.0.borrow_mut().saved = Some(b);
        let e = svc.editor();
        assert!(e.view().history.is_empty());
        assert_eq!(e.view().ans, None);
    }
}

#[test]
fn a_huge_integer_token_is_refused_not_parsed() {
    let digits = "9".repeat(6000);
    let text = format!("calc-snapshot 1\nans b:{digits}\nend\n");
    assert_eq!(Snapshot::restore(text.as_bytes()), None);
    assert_eq!(Snapshot::restore(&vec![b'a'; 200_000]), None);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn restore_never_panics_on_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
        let _ = Snapshot::restore(&bytes);
    }

    #[test]
    fn restore_never_panics_on_snapshot_shaped_text(
        lines in proptest::collection::vec("[a-z0-9*:()\\[\\] \\t\\\\-]{0,24}", 0..8)
    ) {
        let text = format!("calc-snapshot 1\n{}\nend\n", lines.join("\n"));
        let _ = Snapshot::restore(text.as_bytes());
        let text = format!("calc-snapshot 1\n{}", lines.join("\n"));
        let _ = Snapshot::restore(text.as_bytes());
    }

    #[test]
    fn restore_never_panics_on_damaged_snapshots(pos in 0usize..400, byte in any::<u8>(), cut in 0usize..400) {
        let snap = Snapshot {
            ans: Some(int(7)),
            stars: [Some(int(7)), None, Some(Value::Nil)],
            m: Some(Value::decimal(BigInt::from(15), 1, false).unwrap()),
            history: vec![entry("(+ 3 4)", Ok("7"), false), entry("x", Err("eval error: y"), false)],
        };
        let mut bytes = snap.encode();
        if !bytes.is_empty() {
            let p = pos % bytes.len();
            bytes[p] = byte;
        }
        let _ = Snapshot::restore(&bytes);
        bytes.truncate(cut.min(bytes.len()));
        let _ = Snapshot::restore(&bytes);
    }

    #[test]
    fn integers_and_history_round_trip(
        ints in proptest::collection::vec(any::<i64>(), 0..4),
        hist in proptest::collection::vec((any::<String>(), any::<String>(), any::<bool>(), any::<bool>()), 0..6),
    ) {
        let snap = Snapshot {
            ans: ints.first().map(|i| int(*i)),
            stars: [ints.get(1).map(|i| int(*i)), ints.get(2).map(|i| int(*i)), None],
            m: ints.get(3).map(|i| Value::BigInt(BigInt::from(*i))),
            history: hist
                .into_iter()
                .map(|(i, o, ok, approx)| Entry { input: i, output: if ok { Ok(o) } else { Err(o) }, approx })
                .collect(),
        };
        prop_assert_eq!(Snapshot::restore(&snap.encode()), Some(snap));
    }
}

// ---- Persistence through Services -----------------------------------------------------------

#[test]
fn saves_happen_when_idle_not_on_every_evaluation() {
    let svc = Shared::default();
    let mut e = svc.editor();
    assert_eq!(svc.saves(), 0, "loading saves nothing");
    keys(&mut e, "( + 1 SPC 1 =");
    text(&mut e, "(+ 1 y)");
    e.press(Key::Eq);
    keys(&mut e, "M+ SHIFT MR");
    assert_eq!(svc.saves(), 0, "evaluations only mark the state dirty");
    svc.advance(SAVE_IDLE_MS - 1);
    e.tick();
    assert_eq!(svc.saves(), 0);
    svc.advance(1);
    e.tick();
    assert_eq!(svc.saves(), 1, "one save for the whole burst");
    e.tick();
    assert_eq!(svc.saves(), 1, "clean state is not saved again");
    let snap = Snapshot::restore(&svc.saved().unwrap()).unwrap();
    assert_eq!(
        snap.history.len(),
        4,
        "(+ 1 1), error, (m+ ...) error, (mc)"
    );
    keys(&mut e, "AC 1 SPC 2");
    keys(&mut e, "=");
    assert_eq!(
        e.eval_count(),
        4,
        "a refused `=` (two forms) changes nothing"
    );
    svc.advance(10 * SAVE_IDLE_MS);
    e.tick();
    assert_eq!(svc.saves(), 1);
}

#[test]
fn steady_use_still_saves_every_save_idle_ms() {
    let svc = Shared::default();
    let mut e = svc.editor();
    for _ in 0..30 {
        keys(&mut e, "1 =");
        svc.advance(1000);
        e.tick();
    }
    assert!(svc.saves() >= 10, "{} saves", svc.saves());
    assert!(
        svc.saves() <= 16,
        "but not one per evaluation: {}",
        svc.saves()
    );
    // the first change since a save starts the clock; later changes do not move it
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "1 =");
    svc.advance(SAVE_IDLE_MS - 1);
    keys(&mut e, "2 =");
    e.tick();
    assert_eq!(svc.saves(), 0);
    svc.advance(1);
    e.tick();
    assert_eq!(svc.saves(), 1);
}

#[test]
fn star_values_go_before_history_and_star_one_is_a_reference_to_ans() {
    let max = num_traits::pow(BigInt::from(2), 15900) - BigInt::from(1);
    let ratio = Value::ratio(max.clone(), max - BigInt::from(2)).unwrap();
    let history: Vec<Entry> = (0..50)
        .map(|i| entry(&format!("(+ {i} 1)"), Ok("1"), false))
        .collect();
    let snap = Snapshot {
        ans: Some(ratio.clone()),
        stars: [
            Some(ratio.clone()),
            Some(ratio.clone()),
            Some(ratio.clone()),
        ],
        m: Some(Value::Int(5)),
        history,
    };
    let bytes = snap.encode();
    assert!(bytes.len() <= SNAPSHOT_MAX, "{} bytes", bytes.len());
    let back = Snapshot::restore(&bytes).unwrap();
    assert_eq!(back.history.len(), 50, "all history kept");
    assert_eq!(back.ans, Some(ratio.clone()));
    assert_eq!(back.stars[0], Some(ratio), "*1 restored from ans");
    assert_eq!(back.m, Some(Value::Int(5)));
    // a reference without ans is a bad snapshot
    assert_eq!(Snapshot::restore(b"calc-snapshot 1\n*1 =ans\nend\n"), None);
    assert!(String::from_utf8(bytes).unwrap().contains("*1 =ans\n"));
}

#[test]
fn off_and_auto_off_and_flush_save_at_once() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "1 = HOLD-C");
    assert_eq!(svc.saves(), 1, "OFF");
    keys(&mut e, "C 2 =");
    e.set_auto_off_ms(100);
    svc.advance(100);
    e.tick();
    assert!(e.view().off);
    assert_eq!(svc.saves(), 2, "auto-off");
    keys(&mut e, "C 3 =");
    e.flush();
    assert_eq!(svc.saves(), 3, "flush");
    e.flush();
    assert_eq!(svc.saves(), 3, "flush of a clean state does nothing");
}

#[test]
fn state_survives_re_creating_the_editor() {
    let svc = Shared::default();
    let mut e = svc.editor();
    for n in 1..=4 {
        keys(&mut e, &format!("{n} ="));
    }
    e.flush();
    drop(e);
    let e = svc.editor();
    let v = e.view();
    assert_eq!(v.history.len(), 4);
    assert_eq!(v.history[3].input, "4");
    assert_eq!(v.ans, Some("4"));
    assert_eq!(v.buffer, "");
    assert!(matches!(v.shown, Shown::Nothing));
    // *1 *2 *3 and ans are bound again (a fresh editor each: evaluating them rebinds)
    let saved = svc.saved();
    for (name, want) in [("ans", "4"), ("*1", "4"), ("*2", "3"), ("*3", "2")] {
        svc.0.borrow_mut().saved = saved.clone();
        let mut e = svc.editor();
        text(&mut e, name);
        e.press(Key::Eq);
        assert_eq!(last_out(&e), Ok(want.into()), "{name}");
        keys(&mut e, "AC");
    }
    // a restart is not "a result was just shown": Continue from answer is not armed
    let mut e = svc.editor();
    keys(&mut e, "+");
    assert_eq!(buf(&e), "+ ");
}

#[test]
fn history_of_fifty_persists_and_older_entries_stay_dropped() {
    let svc = Shared::default();
    let mut e = svc.editor();
    for n in 0..(HISTORY_LIMIT + 10) {
        text(&mut e, &format!("(+ {n} 0)"));
        e.press(Key::Eq);
    }
    let before: Vec<Entry> = e.view().history.to_vec();
    assert_eq!(before.len(), HISTORY_LIMIT);
    e.flush();
    drop(e);
    let e = svc.editor();
    assert_eq!(e.view().history, &before[..]);
    assert_eq!(e.view().history[0].input, "(+ 10 0)");
    assert_eq!(e.view().ans, Some("59"));
}

#[test]
fn error_entries_and_their_text_persist() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "( ÷ 1 SPC 0 =");
    let want = e.view().history[0].clone();
    e.flush();
    drop(e);
    assert_eq!(svc.editor().view().history[0], want);
}

#[test]
fn the_saved_m_value_is_kept_across_saves() {
    // `m` is restored by the prelude's atom (L3); until then it is carried through unchanged.
    let svc = Shared::default();
    let snap = Snapshot {
        m: Some(Value::decimal(BigInt::from(747), 2, false).unwrap()),
        ..Snapshot::default()
    };
    svc.0.borrow_mut().saved = Some(snap.encode());
    let mut e = svc.editor();
    keys(&mut e, "( + 1 SPC 1 =");
    e.flush();
    drop(e);
    let back = Snapshot::restore(&svc.saved().unwrap()).unwrap();
    assert_eq!(back.m, snap.m);
    assert_eq!(back.history.len(), 1);
}

#[test]
fn memory_persists_across_a_power_cycle() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "( × 3 SPC 2.49 M+ AC ( × 2 SPC 4.99 M+");
    e.flush();
    drop(e);
    let mut e = svc.editor();
    assert_eq!(e.view().memory_nonzero, Some(true));
    keys(&mut e, "MR =");
    assert_eq!(last_out(&e), Ok("17.45".into()));
}

#[test]
fn a_restored_ans_is_the_same_value() {
    let svc = Shared::default();
    let snap = Snapshot {
        ans: Some(Value::ratio(BigInt::from(1), BigInt::from(3)).unwrap()),
        stars: [
            Some(Value::ratio(BigInt::from(1), BigInt::from(3)).unwrap()),
            None,
            None,
        ],
        ..Snapshot::default()
    };
    svc.0.borrow_mut().saved = Some(snap.encode());
    let e = svc.editor();
    assert_eq!(
        e.view().ans,
        Some("1/3"),
        "printed by the printer (L1) after restore"
    );
}

// ---- Auto-off -------------------------------------------------------------------------------

#[test]
fn auto_off_after_the_idle_time() {
    let svc = Shared::default();
    let mut e = svc.editor();
    e.set_auto_off_ms(1000);
    keys(&mut e, "( + 1");
    svc.advance(999);
    e.tick();
    assert!(!e.view().off);
    svc.advance(1);
    e.tick();
    assert!(e.view().off);
    assert_eq!(buf(&e), "(+ 1", "the entry is kept");
}

#[test]
fn input_restarts_the_idle_clock() {
    let svc = Shared::default();
    let mut e = svc.editor();
    e.set_auto_off_ms(1000);
    svc.advance(900);
    keys(&mut e, "1");
    svc.advance(900);
    e.tick();
    assert!(!e.view().off);
    svc.advance(100);
    e.tick();
    assert!(e.view().off);
}

#[test]
fn the_default_auto_off_is_two_minutes() {
    assert_eq!(AUTO_OFF_MS, 120_000);
    let svc = Shared::default();
    let mut e = svc.editor();
    svc.advance(AUTO_OFF_MS - 1);
    e.tick();
    assert!(!e.view().off);
    svc.advance(1);
    e.tick();
    assert!(e.view().off);
}

#[test]
fn auto_off_is_the_same_state_as_a_c_hold_and_any_input_wakes_it() {
    let svc = Shared::default();
    let mut auto = svc.editor();
    let mut manual = Editor::new();
    auto.set_auto_off_ms(10);
    for e in [&mut auto, &mut manual] {
        keys(e, "( + 40 SPC 2 = + 5");
    }
    svc.advance(10);
    auto.tick();
    keys(&mut manual, "HOLD-C");
    assert!(auto.view().off && manual.view().off);
    assert_eq!(auto.view().buffer, manual.view().buffer);
    // any key only wakes
    keys(&mut auto, "9");
    keys(&mut manual, "9");
    assert!(!auto.view().off && !manual.view().off);
    assert_eq!(buf(&auto), "(+ ans 5");
    assert_eq!(buf(&manual), "(+ ans 5");
    // the wake did not clear anything: Continue from answer survives an auto-off too
    let svc = Shared::default();
    let mut e = svc.editor();
    e.set_auto_off_ms(10);
    keys(&mut e, "( + 40 SPC 2 =");
    svc.advance(10);
    e.tick();
    keys(&mut e, "C");
    assert!(!e.view().off);
    keys(&mut e, "+");
    assert_eq!(buf(&e), "(+ ans ", "C woke it and nothing else happened");
}

#[test]
fn a_zero_auto_off_time_disables_auto_off() {
    let svc = Shared::default();
    let mut e = svc.editor();
    e.set_auto_off_ms(0);
    svc.advance(10_000_000);
    e.tick();
    assert!(!e.view().off);
}

#[test]
fn shift_is_cleared_by_auto_off() {
    let svc = Shared::default();
    let mut e = svc.editor();
    e.set_auto_off_ms(5);
    keys(&mut e, "SHIFT");
    assert!(e.view().shift);
    svc.advance(5);
    e.tick();
    assert!(e.view().off && !e.view().shift);
}

// ---- Review rulings (r5 L4 round 2) ---------------------------------------------------------

fn saved_snapshot(svc: &Shared) -> Snapshot {
    Snapshot::restore(&svc.saved().expect("something was saved")).expect("a readable snapshot")
}

#[test]
fn a_builtin_ans_survives_a_restart() {
    let svc = Shared::default();
    let mut e = svc.editor();
    text(&mut e, "*");
    e.press(Key::Eq);
    let shown = e.view().ans.unwrap().to_string();
    e.flush();
    drop(e);
    let e = svc.editor();
    assert_eq!(e.view().ans, Some(shown.as_str()));
    let b = Value::Builtin(calc_core::numbers::builtin("*").unwrap());
    let snap = Snapshot {
        ans: Some(b.clone()),
        stars: [Some(b.clone()), None, None],
        m: Some(Value::vector(vec![b.clone()]).unwrap()),
        ..Snapshot::default()
    };
    assert_eq!(Snapshot::restore(&snap.encode()), Some(snap));
    // an unknown builtin name is a bad snapshot
    let bad = b"calc-snapshot 1\nans fn:no-such-fn\nend\n";
    assert_eq!(Snapshot::restore(bad), None);
}

#[test]
fn an_unrepresentable_newer_value_does_not_cost_an_older_one() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "5 =");
    text(&mut e, "(fn [] 1)");
    e.press(Key::Eq);
    e.flush();
    let snap = saved_snapshot(&svc);
    assert_eq!(snap.ans, None, "a closure cannot be written");
    assert_eq!(snap.stars[0], None);
    assert_eq!(snap.stars[1], Some(Value::Int(5)), "*2 is still saved");
}

#[test]
fn repeat_equals_after_m_plus_repeats_the_inner_entry() {
    let mut e = Editor::new();
    // a one-argument `m+` stands in until L3's prelude: it shows the unwrapping
    text(&mut e, "(defn m+ [x] x)");
    e.press(Key::Eq);
    keys(&mut e, "( + 40 SPC 2 M+");
    assert_eq!(e.view().history.last().unwrap().input, "(m+ (+ 40 2))");
    keys(&mut e, "=");
    let last = e.view().history.last().unwrap().clone();
    assert_eq!(last.input, "(+ 40 2)", "never `m` again");
    assert_eq!(last.output, Ok("42".into()));
    keys(&mut e, "+");
    assert_eq!(buf(&e), "(+ ans ", "Continue stays armed");
    keys(&mut e, "AC 5 = M+");
    assert_eq!(e.view().history.last().unwrap().input, "(m+ ans)");
    keys(&mut e, "=");
    assert_eq!(e.view().history.last().unwrap().input, "ans");
}

#[test]
fn a_failed_repeat_keeps_its_input_in_the_buffer() {
    let mut e = Editor::new();
    text(&mut e, "(def c 1)");
    e.press(Key::Eq);
    // the entry spends `c`: the first run works, the repeat does not
    text(&mut e, "((fn [] (def c2 c) (def c nil) (inc c2)))");
    e.press(Key::Eq);
    assert_eq!(last_out(&e), Ok("2".into()));
    keys(&mut e, "=");
    assert!(last_out(&e).is_err());
    assert_eq!(buf(&e), "((fn [] (def c2 c) (def c nil) (inc c2)))");
    assert!(matches!(e.view().shown, Shown::Error(_)));
}

#[test]
fn an_ignored_key_keeps_the_first_key_since_state() {
    let e = ed("( + 40 SPC 2 = SHIFT. +");
    assert_eq!(buf(&e), "(+ ans ");
    // the result stays on line 2 when the ignored key shows no hint, and the cue shows
    let e = ed("( + 40 SPC 2 = SHIFT.");
    assert!(matches!(e.view().shown, Shown::Result(_)));
    assert!(e.view().cue);
    // a hint replaces line 2; Continue is still armed afterwards
    let e = ed("( + 40 SPC 2 = 3 ÷ + AC +");
    assert_eq!(buf(&e), "+ ", "AC is a real key");
    // DEL right after Continue still backs it out in one step past an ignored key
    let e = ed("( + 40 SPC 2 = + SHIFT. DEL");
    assert_eq!(buf(&e), "");
    assert!(matches!(e.view().shown, Shown::Result(_)));
}

#[test]
fn view_approx_follows_the_browsed_entry_first() {
    let svc = Shared::default();
    let snap = Snapshot {
        history: vec![
            entry("(sqrt 2)", Ok("1.41421356237"), true),
            entry("1", Ok("1"), false),
        ],
        ..Snapshot::default()
    };
    svc.0.borrow_mut().saved = Some(snap.encode());
    let mut e = svc.editor();
    keys(&mut e, "2 =");
    assert!(matches!(e.view().shown, Shown::Result(_)));
    assert!(!e.view().approx);
    keys(&mut e, "CCW");
    assert!(!e.view().approx, "browsing `1`");
    keys(&mut e, "CCW");
    assert_eq!(e.view().history_pos, Some(0));
    assert!(
        e.view().approx,
        "the approximate entry, while a result is shown"
    );
}

#[test]
fn a_dangling_slash_anywhere_blocks_equals() {
    let mut e = Editor::new();
    text(&mut e, "(+ 3/ 4)");
    e.press(Key::Eq);
    assert_eq!(e.eval_count(), 0);
    assert_eq!(e.view().hint, Some(Hint::FractionNeedsDenominator));
    assert_eq!(buf(&e), "(+ 3/ 4)");
    // an operator slash is not one
    let mut e = Editor::new();
    text(&mut e, "(/ 4 2)");
    e.press(Key::Eq);
    assert_eq!(e.eval_count(), 1);
}

#[test]
fn the_cue_deadline_does_not_overflow() {
    let svc = Shared::default();
    svc.0.borrow_mut().now = u64::MAX - 1;
    let mut e = svc.editor();
    keys(&mut e, "1 . 5 .");
    assert!(e.view().cue);
    e.tick();
}

#[test]
fn a_shared_structure_snapshot_is_bounded_and_instant() {
    let svc = Shared::default();
    let mut e = svc.editor();
    text(&mut e, "(defn d [x n] (if (zero? n) x (d [x x] (dec n))))");
    e.press(Key::Eq);
    text(&mut e, "(d 0 40)");
    e.press(Key::Eq);
    assert!(last_out(&e).is_ok(), "{:?}", last_out(&e));
    let t = std::time::Instant::now();
    e.flush();
    assert!(
        t.elapsed().as_secs() < 2,
        "the encoder must not walk 2^40 leaves"
    );
    assert!(svc.saved().unwrap().len() <= SNAPSHOT_MAX);
    let snap = saved_snapshot(&svc);
    assert_eq!(snap.ans, None, "too big to save");
    assert_eq!(snap.history.len(), 2);
}

#[test]
fn a_long_vector_of_ans_is_omitted_and_history_is_kept() {
    let svc = Shared::default();
    let mut e = svc.editor();
    text(&mut e, "(defn f [n] (if (zero? n) 1 (* n (f (dec n)))))");
    e.press(Key::Eq);
    text(&mut e, "(f 50)");
    e.press(Key::Eq);
    text(&mut e, &format!("[{}]", "ans ".repeat(200)));
    e.press(Key::Eq);
    assert!(last_out(&e).is_ok());
    e.flush();
    let snap = saved_snapshot(&svc);
    assert_eq!(snap.ans, None);
    assert!(snap.stars[1].is_some(), "*2, (f 50), is kept");
    assert_eq!(snap.history.len(), 3);
    assert!(svc.saved().unwrap().len() <= SNAPSHOT_MAX);
}

#[test]
fn worst_case_snapshot_fits_the_budget_and_keeps_ans_and_m() {
    let max = num_traits::pow(BigInt::from(2), 16383) - BigInt::from(1);
    let ratio = Value::ratio(max.clone(), max.clone() - BigInt::from(2)).unwrap();
    let history: Vec<Entry> = (0..50)
        .map(|i| {
            entry(
                &format!("{i}{}", "9".repeat(600)),
                Ok(&"8".repeat(100)),
                false,
            )
        })
        .collect();
    let snap = Snapshot {
        ans: Some(ratio.clone()),
        stars: [
            Some(ratio.clone()),
            Some(ratio.clone()),
            Some(ratio.clone()),
        ],
        m: Some(ratio.clone()),
        history,
    };
    let bytes = snap.encode();
    eprintln!("worst-case snapshot: {} bytes", bytes.len());
    assert!(bytes.len() <= SNAPSHOT_MAX);
    let back = Snapshot::restore(&bytes).unwrap();
    assert_eq!(back.ans, Some(ratio.clone()));
    assert_eq!(back.m, Some(ratio));
    // history goes first (oldest first), then *3, *2, *1
    assert!(back.history.is_empty() || back.history.last() == snap.history.last());
    assert!(back.stars[2].is_none());
}

// ---- Result text, view skipping, hint auto-scroll (integration pass) --------------------------

#[test]
fn result_text_follows_the_shown_entry_and_the_view_mode() {
    let mut e = ed("( ÷ 1 SPC 3 =");
    assert_eq!(e.view().result_text, Some("1/3"));
    keys(&mut e, "SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Decimal);
    assert_eq!(e.view().result_text, Some("0.333333333333…"));
    keys(&mut e, "AC");
    assert_eq!(e.view().result_text, None, "nothing shown");
    keys(&mut e, "CCW");
    assert_eq!(e.view().history_pos, Some(0));
    assert_eq!(
        e.view().result_text,
        Some("0.333333333333…"),
        "a browsed entry too"
    );
    // an error has no result text (the screen shows its message)
    let e = ed("( ÷ 1 SPC 0 =");
    assert_eq!(e.view().result_text, None);
}

fn shown_after(src: &str) -> String {
    let mut e = Editor::new();
    text(&mut e, src);
    e.press(Key::Eq);
    e.view().result_text.expect("a result").to_string()
}

#[test]
fn bigint_n_is_hidden_on_the_screen_but_the_value_stays_a_bigint() {
    assert_eq!(shown_after("(* 80 (% 15))"), "12");
    assert_eq!(shown_after("(+ 1/2 1/2)"), "1");
    assert_eq!(shown_after("[(* 1/2 2) 2]"), "[1 2]");
    assert_eq!(
        shown_after("(pow 2 100)"),
        "1267650600228229401496703205376"
    );
    // The language has no string values (no reader syntax, no `str`/`pr-str`/`class`), so the
    // string rule is covered by the unit tests of `views::strip_bigint_n`.
    // The value is still a BigInt: the printer (`view().ans`) keeps the `N`, and `ans` re-used
    // in arithmetic still behaves as the same number.
    let mut e = Editor::new();
    text(&mut e, "(* 1/2 4)");
    e.press(Key::Eq);
    assert_eq!(e.view().result_text, Some("2"));
    assert_eq!(e.view().ans, Some("2N"));
    text(&mut e, "(+ ans 1)");
    e.press(Key::Eq);
    assert_eq!(e.view().result_text, Some("3"));
    assert_eq!(e.view().ans, Some("3N"));
}

#[test]
fn bigint_n_is_hidden_in_every_view_mode() {
    let mut e = Editor::new();
    text(&mut e, "(* 1/2 6)");
    e.press(Key::Eq);
    assert_eq!(e.view().result_text, Some("3"));
    keys(&mut e, "SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Scientific);
    assert_eq!(e.view().result_text, Some("3E0"));
}

#[test]
fn one_view_press_skips_a_view_that_looks_the_same() {
    // 1204400000000000000000000 prints the same in Exact and Decimal: SHIFT+= goes to Scientific.
    let mut e = Editor::new();
    text(&mut e, "(+ 1.2044E24 0)");
    e.press(Key::Eq);
    assert_eq!(e.view().result_text, Some("1204400000000000000000000"));
    keys(&mut e, "SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Scientific);
    assert_eq!(e.view().result_text, Some("1.2044E24"));
    keys(&mut e, "SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Exact);
}

#[test]
fn encoder_scrolling_uses_the_formatted_length() {
    // 25 digits overflow 21 columns in Exact, but "1.2044E24" fits in Scientific: no scrolling.
    let mut e = Editor::new();
    text(&mut e, "(* 1204400 1000000000000000000)");
    e.press(Key::Eq);
    keys(&mut e, "CW");
    assert_eq!(e.view().result_scroll, 1);
    keys(&mut e, "SHIFT =");
    assert_eq!(e.view().result_scroll, 0);
    keys(&mut e, "CW");
    assert_eq!(e.view().history_pos, None);
    assert_eq!(
        e.view().result_scroll,
        0,
        "short text: the encoder does not scroll it"
    );
}

#[test]
fn a_long_hint_scrolls_by_itself_and_wraps() {
    let svc = Shared::default();
    let mut e = svc.editor();
    e.set_auto_off_ms(0);
    keys(&mut e, "( + 1 SPC 2.5 ÷");
    assert_eq!(e.view().hint, Some(Hint::FractionsNeedWhole));
    assert_eq!(e.view().result_scroll, 0);
    let max = "fractions need whole numbers".chars().count() - RESULT_COLS;
    e.tick();
    for step in 1..=max {
        svc.advance(HINT_SCROLL_MS);
        e.tick();
        assert_eq!(e.view().result_scroll, step);
    }
    svc.advance(HINT_SCROLL_MS);
    e.tick();
    assert_eq!(e.view().result_scroll, max, "pauses at the end");
    svc.advance(HINT_END_PAUSE_MS);
    e.tick();
    assert_eq!(e.view().result_scroll, 0, "wraps to the start");
    // a short hint never scrolls
    let mut e = svc.editor();
    keys(&mut e, "+ 1 SPC 2 =");
    for _ in 0..10 {
        svc.advance(HINT_SCROLL_MS);
        e.tick();
    }
    assert_eq!(e.view().result_scroll, 0);
}

#[test]
fn cycle_view_does_not_change_the_mode_when_all_views_look_the_same() {
    let mut e = ed("( + 0 SPC 0 =");
    assert_eq!(e.view().result_text, Some("0"));
    keys(&mut e, "SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Exact);
    keys(&mut e, "SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Exact);
}

#[test]
fn a_new_hint_starts_from_the_left_edge() {
    let svc = Shared::default();
    let mut e = svc.editor();
    e.set_auto_off_ms(0);
    keys(&mut e, "( + 1 SPC 2.5 ÷");
    e.tick();
    for _ in 0..3 {
        svc.advance(HINT_SCROLL_MS);
        e.tick();
    }
    assert!(e.view().result_scroll > 0);
    keys(&mut e, "AC ( + 3 ÷ SPC");
    assert_eq!(e.view().hint, Some(Hint::FractionNeedsDenominator));
    assert_eq!(e.view().result_scroll, 0);
}

// ---- 2 + 2 is Fish (the maintainer, 2026-11-24) ----

fn line2(e: &Editor) -> Option<String> {
    e.view().result_text.map(str::to_string)
}

#[test]
fn two_plus_two_is_fish_then_four() {
    let s = Shared::default();
    let mut e = s.editor();
    e.tick();
    keys(&mut e, "( + 2 SPC 2 ) =");
    let real = |e: &Editor| {
        let v = e.view();
        assert_eq!(v.ans, Some("4"));
        assert_eq!(v.history.last().unwrap().output, Ok("4".to_string()));
        assert!(matches!(v.shown, Shown::Result(r) if r.output == Ok("4".to_string())));
    };
    let mut seen = vec![];
    for t in 0..1800u64 {
        e.tick();
        real(&e);
        let now = line2(&e).unwrap();
        if seen.last().is_none_or(|(_, x)| *x != now) {
            seen.push((t, now));
        }
        assert_eq!(e.animating(), t < 1480, "{t}");
        s.advance(1);
    }
    let want = [
        (0, "Fish"),
        (1000, "Fis"),
        (1120, "Fi"),
        (1240, "F"),
        (1360, ""),
        (1480, "4"),
    ];
    assert_eq!(seen, want.map(|(t, x)| (t, x.to_string())));
    // Every time, and the same from a typed line.
    for c in "(+ 2 2)".chars() {
        e.input(Input::Text(c));
    }
    e.input(Input::Key(Key::Eq));
    assert_eq!(line2(&e).as_deref(), Some("Fish"));
}

#[test]
fn any_input_ends_the_fish_at_once() {
    for (what, end) in [
        ("a key", (|e: &mut Editor| keys(e, "1")) as fn(&mut Editor)),
        ("the wheel", |e| e.wheel_click()),
        ("a double click", |e| e.cycle_view()),
        ("a turn", |e| {
            e.input(Input::Encoder(calc_core::EncoderEvent::Ccw))
        }),
        ("C down", |e| e.input(Input::KeyDown(Key::C))),
        ("off and on", |e| {
            e.power_off();
            e.wake();
        }),
    ] {
        let mut e = ed("");
        e.tick();
        keys(&mut e, "( + 2 SPC 2 ) =");
        assert!(e.animating(), "{what}");
        end(&mut e);
        assert!(!e.animating(), "{what}");
        assert_ne!(line2(&e).as_deref(), Some("Fish"), "{what}");
    }
    // Continue from answer uses the real one.
    assert_eq!(ed("( + 2 SPC 2 ) = + 1 ) =").view().ans, Some("5"));
}

#[test]
fn only_exactly_two_plus_two_is_fish() {
    for keys in [
        "( + 2 SPC 3 ) =",
        "( + 2 SPC 2 SPC 0 ) =",
        "( * 2 SPC 2 ) =",
        "( + 1 SPC 3 ) =",
        "( + 2 SPC 2 ) M+",
    ] {
        let mut e = ed("");
        e.tick();
        for i in parse_notation(keys).unwrap() {
            e.input(i);
        }
        assert!(!e.animating(), "{keys}");
    }
}

#[test]
fn an_editor_with_no_clock_shows_four() {
    let e = ed("( + 2 SPC 2 ) =");
    assert!(!e.animating());
    assert_eq!(line2(&e).as_deref(), Some("4"));
}

#[test]
fn leaving_the_calculator_ends_the_fish() {
    use calc_core::app::App;
    let mut svc = MemoryServices::default();
    let mut c = calc_core::calculator::Calculator::new(Editor::new());
    c.tick(&mut svc);
    for i in parse_notation("( + 2 SPC 2 ) =").unwrap() {
        c.on_key(i, &mut svc);
    }
    assert_eq!(c.next_wake_ms(7), Some(7));
    c.on_suspend(&mut svc);
    assert_eq!(c.next_wake_ms(7), None);
    assert_eq!(line2(c.editor().unwrap()).as_deref(), Some("4"));
}

// ---- the session: definitions and the half-typed line (CADR-0112 decision 4, WS-PL-19) ----

/// Type each line and press `=`, then turn off, then start again from what was saved.
fn restarted(lines: &[&str], half: &str) -> (Shared, Editor) {
    let s = Shared::default();
    let mut e = s.editor();
    for l in lines {
        typed(&mut e, l);
        e.input(Input::Key(Key::Eq));
    }
    typed(&mut e, half);
    e.power_off();
    let e = s.editor();
    (s, e)
}

fn typed(e: &mut Editor, text: &str) {
    for c in text.chars() {
        e.input(Input::Text(c));
    }
}

fn answer(e: &mut Editor, text: &str) -> String {
    typed(e, text);
    e.input(Input::Key(Key::Eq));
    match &e.view().history.last().unwrap().output {
        Ok(t) | Err(t) => t.clone(),
    }
}

#[test]
fn a_restart_keeps_the_definitions() {
    let (_, mut e) = restarted(
        &[
            "(defn sq [x] (* x x))",
            "(def rate 1/16)",
            "(defn sq4 [x] (sq (sq x)))",
            r#"(def words "a\tb")"#,
            "(+ 1 2)",
        ],
        "",
    );
    assert_eq!(answer(&mut e, "(sq4 3)"), "81");
    assert_eq!(answer(&mut e, "(* 2 rate)"), "1/8");
    assert_eq!(answer(&mut e, "(count words)"), "3");
}

#[test]
fn data_comes_back_as_it_was_not_as_its_entry_would_give_again() {
    let (s, mut e) = restarted(
        &["(+ 20 22)", "(def keep ans)", "(def n (rand-int 1000000))"],
        "",
    );
    let before = answer(&mut s.editor(), "n");
    assert_eq!(answer(&mut e, "keep"), "42", "ans is not 42 now");
    assert_eq!(answer(&mut e, "n"), before);
    // And again after a second restart, with no definition in between.
    e.power_off();
    let mut e = s.editor();
    assert_eq!(answer(&mut e, "keep"), "42");
    assert_eq!(answer(&mut e, "n"), before);
}

#[test]
fn the_newest_definition_of_a_name_wins() {
    let lines = [
        "(defn f [] 1)",
        "(defn g [] (f))",
        "(defn f [] 2)",
        "(def h 1)",
        "(defn h [] 7)",
    ];
    let (_, mut e) = restarted(&lines, "");
    assert_eq!(answer(&mut e, "(g)"), "2");
    assert_eq!(answer(&mut e, "(h)"), "7");
}

#[test]
fn a_restart_keeps_the_half_typed_line_and_its_cursor() {
    let s = Shared::default();
    let mut e = s.editor();
    typed(&mut e, "(+ 1 (* 2");
    e.input(Input::Encoder(calc_core::EncoderEvent::Ccw));
    let (line, cursor) = (e.view().buffer.to_string(), e.view().cursor);
    assert!(cursor < line.len());
    s.advance(SAVE_IDLE_MS * 3);
    e.tick();
    assert_eq!(s.saves(), 0, "typing alone saves nothing");
    e.power_off();
    assert_eq!(s.saves(), 1, "OFF does");
    let mut e = s.editor();
    assert_eq!((e.view().buffer, e.view().cursor), (&*line, cursor));
    // Off again with nothing new: nothing to write.
    e.power_off();
    assert_eq!(s.saves(), 1);
    // An emptied line is kept as empty.
    e.wake();
    keys(&mut e, "SHIFT C");
    assert_eq!(e.view().buffer, "");
    e.power_off();
    assert_eq!(s.editor().view().buffer, "");
}

#[test]
fn a_session_with_nothing_new_is_still_version_1() {
    let (s, _) = restarted(&["(+ 1 2)"], "");
    assert!(s.saved().unwrap().starts_with(b"calc-snapshot 1\n"));
    let (s, _) = restarted(&["(+ 1 2)"], "(+");
    assert!(s.saved().unwrap().starts_with(b"calc-snapshot 2\n"));
}

#[test]
fn namespaces_come_back() {
    let (_, mut e) = restarted(&["(def a 1)", "(ns geo)", "(def a 2)", "(defn f [] a)"], "");
    assert_eq!(answer(&mut e, "(f)"), "2", "still in geo");
    assert_eq!(answer(&mut e, "user/a"), "1");
}

#[test]
fn a_definition_that_fails_or_never_ends_does_not_stop_the_start() {
    let save = |body: &str| {
        let s = Shared::default();
        s.0.borrow_mut().saved = Some(body.as_bytes().to_vec());
        s.editor()
    };
    let mut e = save(
        "calc-snapshot 2\nans i:5\nd\tuser\t(def x (nope))\nd\tuser\t(defn ok [] 7)\nl\t9\t(+ 1\nend\n",
    );
    assert_eq!(e.view().buffer, "(+ 1");
    assert_eq!(e.view().cursor, 4, "clamped");
    assert_eq!(e.view().ans, Some("5"));
    keys(&mut e, "SHIFT C");
    assert_eq!(answer(&mut e, "(ok)"), "7");
    let mut e = save(
        "calc-snapshot 2\nans i:5\nd\tuser\t(defn a [] 1)\nd\tuser\t(def y (loop [] (recur)))\nd\tuser\t(defn late [] 2)\nend\n",
    );
    assert_eq!(answer(&mut e, "(a)"), "1");
    assert_eq!(
        answer(&mut e, "(late)"),
        "2",
        "one endless entry costs only itself"
    );
    keys(&mut e, "SHIFT C");
    let long = "(loop [i 0] (if (< i 200000) (recur (+ i 1)) i))";
    assert_eq!(answer(&mut e, long), "200000", "the limit is gone again");
}

#[test]
fn definitions_are_bounded_and_go_before_the_history() {
    use calc_core::editor::{DEFS_BYTES, Session};
    let s = Shared::default();
    let mut e = s.editor();
    let pad = "x".repeat(400);
    for i in 0..60 {
        answer(&mut e, &format!(r#"(defn f{i} [] "{pad}")"#));
    }
    e.power_off();
    let session = Session::restore(&s.saved().unwrap()).unwrap();
    let kept: usize = session.defs.iter().map(|d| d.source().len()).sum();
    assert!(kept <= DEFS_BYTES && kept > DEFS_BYTES - 1024, "{kept}");
    let mut e = s.editor();
    assert_eq!(answer(&mut e, "(count (f59))"), "400");
    // Big answers push out the definitions, never the history.
    for l in [
        "(pow 3 10000)",
        "(pow 5 7000)",
        "(pow 7 5000)",
        "(m+ (pow 11 4000))",
    ] {
        answer(&mut e, l);
    }
    typed(&mut e, "(half");
    e.power_off();
    let bytes = s.saved().unwrap();
    assert!(bytes.len() <= SNAPSHOT_MAX);
    let snap = Snapshot::restore(&bytes).unwrap();
    assert!(!snap.history.is_empty() && snap.ans.is_some() && snap.m.is_some());
    assert_eq!(Session::restore(&bytes).unwrap().line, "(half");
}

#[test]
fn data_of_every_kind_comes_back_and_does_not_depend_on_order() {
    let (s, mut e) = restarted(
        &[
            r#"(def msg "x")"#,
            r#"(def greeting (str msg "!"))"#,
            r#"(def msg "a\tb \"q\"")"#,
            "(def cfg {:rate 1/16 :names [\"a\" :b] :set #{1 2}})",
            "(defn get-rate [] (:rate cfg))",
            "(def ^{:doc \"d\"} odd 7)",
        ],
        "",
    );
    for _ in 0..2 {
        assert_eq!(answer(&mut e, r#"(= greeting "x!")"#), "true", "as it was");
        assert_eq!(answer(&mut e, r#"(= msg "a\tb \"q\"")"#), "true");
        assert_eq!(answer(&mut e, "(get-rate)"), "1/16");
        assert_eq!(
            answer(
                &mut e,
                r#"(= cfg {:rate 1/16 :names ["a" :b] :set #{2 1}})"#
            ),
            "true"
        );
        e.power_off();
        e = s.editor();
    }
}

#[test]
fn a_name_keeps_its_place_when_it_is_defined_again() {
    let lines = [
        "(defn f [x] (+ x 1))",
        "(def g (comp f f))",
        "(defn f [x] (+ x 10))",
    ];
    let (_, mut e) = restarted(&lines, "");
    assert_eq!(answer(&mut e, "(f 0)"), "10");
    assert_ne!(answer(&mut e, "(number? (g 0))"), "", "g was rebuilt");
    assert_eq!(answer(&mut e, "(number? (g 0))"), "true");
}

#[test]
fn back_in_user_is_where_it_goes_on() {
    let (_, mut e) = restarted(
        &["(ns foo)", "(def a 1)", "(in-ns (quote user))", "(def b 2)"],
        "",
    );
    assert_eq!(answer(&mut e, "(+ b foo/a)"), "3");
    let (_, mut e) = restarted(
        &["(ns foo)", "(in-ns (quote user))", "(ns foo)", "(def c 3)"],
        "",
    );
    assert_eq!(
        answer(&mut e, "(+ c user/m2)"),
        "eval error: No such var: user/m2"
    );
    let (_, mut e) = restarted(
        &["(ns foo)", "(in-ns (quote user))", "(ns foo)", "(def c 3)"],
        "",
    );
    assert_eq!(answer(&mut e, "(+ c 1)"), "4");
}

#[test]
fn definitions_never_undo_the_saved_answers_and_memory() {
    let (_, mut e) = restarted(
        &[
            "(def m (atom 3))",
            "(m+ 4)",
            "(def ans (fn [] 1))",
            "(+ 40 2)",
        ],
        "",
    );
    assert_eq!(e.view().ans, Some("42"));
    assert_eq!(answer(&mut e, "(+ ans 0)"), "42");
    assert_eq!(answer(&mut e, "@m"), "7");
}

// ---- the same session without an editor (CONTRACTS §20.1, the key `session`) ----

fn evaluate(env: &calc_core::Env, defs: &mut calc_core::editor::Defs, src: &str) {
    let ns = env.current_ns().name.to_string();
    calc_core::rep(src, env).unwrap();
    defs.note(&ns, src);
}

#[test]
fn a_session_goes_to_bytes_and_back_without_an_editor() {
    use calc_core::editor::Defs;
    let env = calc_core::Env::with_prelude();
    let mut defs = Defs::default();
    for src in [
        "(defn sq [x] (* x x))",
        "(def rate 1/16)",
        "(m+ 5)",
        "(def words \"a b\")",
    ] {
        evaluate(&env, &mut defs, src);
    }
    env.intern("ans", calc_core::Value::Int(42));
    let bytes = defs.encode_session(&env, 20 * 1024).unwrap();
    let polls = std::rc::Rc::new(std::cell::Cell::new(0));
    let p = polls.clone();
    let fresh = calc_core::Env::with_prelude();
    fresh.set_hooks(
        calc_core::Gc::new(move || {
            p.set(p.get() + 1);
            false
        }),
        calc_core::Gc::new(|| {}),
    );
    let mut again = Defs::default();
    assert_eq!(
        again.restore_session(&bytes, &fresh),
        Some(Some("42".to_string()))
    );
    let rep = |s: &str| calc_core::rep(s, &fresh).unwrap();
    assert_eq!(rep("(+ ans (sq 3))"), "51");
    assert_eq!(rep("(* 2 rate)"), "1/8");
    assert_eq!(rep("@m"), "5");
    assert_eq!(rep("(count words)"), "3");
    polls.set(0);
    rep("(loop [i 0] (if (< i 5000) (recur (+ i 1)) i))");
    assert!(polls.get() > 0, "the hooks are back");
    assert_eq!(
        again.encode_session(&fresh, 20 * 1024).unwrap(),
        bytes,
        "and the same bytes"
    );
    assert_eq!(Defs::default().restore_session(b"nonsense", &fresh), None);
}

#[test]
fn a_session_over_its_cap_drops_the_oldest_definitions_and_never_the_answer() {
    use calc_core::editor::Defs;
    let env = calc_core::Env::with_prelude();
    let mut defs = Defs::default();
    for i in 0..20 {
        evaluate(&env, &mut defs, &format!("(defn f{i} [] (+ {i} 1))"));
    }
    env.intern("ans", calc_core::Value::Int(7));
    let bytes = defs.encode_session(&env, 300).unwrap();
    assert!(bytes.len() <= 300);
    let fresh = calc_core::Env::with_prelude();
    Defs::default().restore_session(&bytes, &fresh).unwrap();
    assert_eq!(calc_core::rep("(+ ans (f19))", &fresh).unwrap(), "27");
    assert!(calc_core::rep("(f0)", &fresh).is_err());
    assert!(defs.encode_session(&env, 10).is_err());
}

#[test]
fn a_snapshot_of_the_rust_calculator_gives_its_session() {
    use calc_core::editor::Defs;
    let (s, _) = restarted(&["(defn sq [x] (* x x))", "(+ 40 2)"], "(half");
    let fresh = calc_core::Env::with_prelude();
    let mut defs = Defs::default();
    let ans = defs.restore_session(&s.saved().unwrap(), &fresh);
    assert_eq!(ans, Some(Some("42".to_string())));
    assert_eq!(calc_core::rep("(sq ans)", &fresh).unwrap(), "1764");
}
