//! Lead rulings after the lane-B review: M+/M- re-wrap, MC isolation, REPLAY undo, OFF/DEL
//! Continue state, SHIFT latch vs Text/encoder, entry cap, second `.`.
use calc_core::editor::MAX_ENTRY_CHARS;
use calc_core::{Editor, Input, Key, Shown, parse_notation};

fn ed(notation: &str) -> Editor {
    let mut e = Editor::new();
    press(&mut e, notation);
    e
}

fn press(e: &mut Editor, notation: &str) {
    for i in parse_notation(notation).unwrap() {
        e.input(i);
    }
}

fn text(e: &mut Editor, s: &str) {
    for c in s.chars() {
        e.input(Input::Text(c));
    }
}

fn buf(e: &Editor) -> String {
    e.view().buffer.to_string()
}

#[test]
fn mem_after_an_error_does_not_rewrap() {
    let mut e = Editor::new();
    text(&mut e, "(+ 1 x");
    e.press(Key::MPlus);
    assert_eq!(buf(&e), "(m+ (+ 1 x))");
    e.press(Key::MPlus);
    assert_eq!(buf(&e), "(m+ (+ 1 x))");
    assert_eq!(e.view().history.len(), 2);
    assert_eq!(e.view().history[1].input, "(m+ (+ 1 x))");
    press(&mut e, "SHIFT M+");
    assert_eq!(
        e.view().history[2].input,
        "(m- (+ 1 x))",
        "an existing wrapper is not wrapped again; the pressed key picks the head"
    );
}

#[test]
fn mc_changes_neither_ans_nor_star_vars_nor_continue() {
    let mut e = ed("( + 40 SPC 2 =");
    press(&mut e, "SHIFT MR");
    assert_eq!(e.view().ans, Some("42"));
    press(&mut e, "AC");
    text(&mut e, "*1");
    e.press(Key::Eq);
    let last = e.view().history.last().unwrap().clone();
    assert_eq!(last.output, Ok("42".to_string()));
    // Continue from answer is not armed after MC
    let mut e = ed("( + 40 SPC 2 = SHIFT MR AC +");
    assert_eq!(buf(&e), "+ ");
    e = ed("( + 40 SPC 2 = SHIFT MR +");
    assert_eq!(
        buf(&e),
        "+ ",
        "a failed (mc) leaves nothing in the buffer; no continue"
    );
}

#[test]
fn failed_mc_on_an_empty_entry_shows_the_error_only() {
    // The prelude defines `mc`, so a real MC succeeds; a failing one needs `mc` redefined.
    let mut e = Editor::new();
    text(&mut e, "(def mc (fn [] (+ 1 nil)))");
    e.press(Key::Eq);
    press(&mut e, "AC");
    press(&mut e, "SHIFT MR");
    assert_eq!(buf(&e), "");
    assert!(matches!(e.view().shown, Shown::Error(_)));
    assert_eq!(e.view().history.last().unwrap().input, "(mc)");
}

#[test]
fn mc_over_a_half_typed_entry_keeps_it_and_shows_its_own_result() {
    let mut e = Editor::new();
    text(&mut e, "(def mc (fn [] 0))");
    e.press(Key::Eq);
    let ans = e.view().ans.map(str::to_string);
    press(&mut e, "( + 1 SHIFT MR");
    assert_eq!(buf(&e), "(+ 1");
    match e.view().shown {
        Shown::Result(en) => {
            assert_eq!(en.input, "(mc)");
            assert_eq!(en.output, Ok("0".to_string()));
        }
        s => panic!("{s:?}"),
    }
    assert_eq!(e.view().ans.map(str::to_string), ans, "ans untouched");
}

#[test]
fn m_minus_on_a_kept_m_plus_entry_uses_the_pressed_head() {
    let mut e = Editor::new();
    text(&mut e, "(+ 1 x");
    e.press(Key::MPlus);
    assert_eq!(buf(&e), "(m+ (+ 1 x))");
    press(&mut e, "SHIFT M+");
    assert_eq!(e.view().history[1].input, "(m- (+ 1 x))");
    assert_eq!(buf(&e), "(m- (+ 1 x))");
    e.press(Key::MPlus);
    assert_eq!(e.view().history[2].input, "(m+ (+ 1 x))");
}

#[test]
fn refused_key_at_the_cap_gives_too_long_until_the_next_accepted_edit() {
    use calc_core::Hint;
    let mut e = Editor::new();
    text(&mut e, &"1".repeat(MAX_ENTRY_CHARS));
    assert_eq!(e.view().hint, None);
    e.press(Key::Digit(2));
    assert_eq!(e.view().hint, Some(Hint::TooLong));
    assert_eq!(e.view().shown, Shown::Hint(Hint::TooLong));
    e.press(Key::Del);
    assert_eq!(e.view().hint, None);
    e.input(Input::Text('x'));
    e.input(Input::Text('x'));
    assert_eq!(e.view().hint, Some(Hint::TooLong));
}

#[test]
fn eval_after_a_refused_key_does_not_evaluate_the_cut_off_entry() {
    use calc_core::Hint;
    let mut e = Editor::new();
    text(&mut e, &"1".repeat(MAX_ENTRY_CHARS));
    e.press(Key::Digit(2)); // refused
    e.press(Key::Eq);
    assert_eq!(e.view().hint, Some(Hint::TooLong));
    assert!(
        e.view().history.is_empty(),
        "a truncated entry must not be evaluated"
    );
    e.press(Key::MPlus);
    assert!(e.view().history.is_empty(), "nor wrapped by M+");
    e.press(Key::Del); // an accepted edit: the user now owns what is on screen
    e.press(Key::Eq);
    assert_eq!(e.view().history.len(), 1);
}

#[test]
fn eval_that_cannot_close_gives_too_long() {
    use calc_core::Hint;
    let mut e = Editor::new();
    text(&mut e, &"(".repeat(MAX_ENTRY_CHARS));
    e.press(Key::Eq);
    assert_eq!(e.view().hint, Some(Hint::TooLong));
    assert!(e.view().history.is_empty());
}

#[test]
fn replay_over_a_non_empty_entry_is_undoable() {
    let mut e = ed("1 = 2 = 3 4");
    press(&mut e, "SHIFT ANS");
    assert_eq!(buf(&e), "2");
    press(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "34");
}

#[test]
fn off_then_wake_keeps_continue_armed() {
    let e = ed("( + 40 SPC 2 = HOLD-C 7 +");
    assert_eq!(buf(&e), "(+ ans ");
}

#[test]
fn del_backing_out_continue_restores_the_previous_state() {
    let e = ed("( + 40 SPC 2 = + DEL");
    assert_eq!(buf(&e), "");
    assert!(matches!(e.view().shown, Shown::Result(_)));
    let e = ed("( + 40 SPC 2 = + DEL \u{2212}");
    assert_eq!(buf(&e), "(- ans ");
}

#[test]
fn shifted_insert_keys_do_not_trigger_continue() {
    assert_eq!(buf(&ed("( + 40 SPC 2 = SHIFT\u{2212}")), "-");
    assert_eq!(buf(&ed("( + 40 SPC 2 = SHIFT\u{D7}")), "pow ");
    assert_eq!(buf(&ed("( + 40 SPC 2 = SHIFT\u{F7}")), "% ");
}

#[test]
fn continue_survives_display_only_actions() {
    assert_eq!(buf(&ed("( + 40 SPC 2 = SHIFT = +")), "(+ ans ");
    assert_eq!(buf(&ed("( + 40 SPC 2 = SHIFT SHIFT +")), "(+ ans ");
    let e = ed("( + 40 SPC 2 = + DEL");
    let v = e.view();
    assert_eq!(v.history_pos, None);
    assert_eq!(v.history.last().unwrap().input, "(+ 40 2)");
}

#[test]
fn text_and_encoder_do_not_consume_the_shift_latch() {
    let mut e = Editor::new();
    e.press(Key::Shift);
    e.input(Input::Text('1'));
    assert!(e.view().shift);
    press(&mut e, "CW");
    assert!(e.view().shift);
    press(&mut e, "7");
    assert!(!e.view().shift);
}

#[test]
fn entry_is_capped() {
    let mut e = Editor::new();
    text(&mut e, &"1".repeat(MAX_ENTRY_CHARS + 10));
    assert_eq!(e.view().buffer.chars().count(), MAX_ENTRY_CHARS);
    e.press(Key::Digit(2));
    e.input(Input::Text('x'));
    e.press(Key::Add);
    assert_eq!(e.view().buffer.chars().count(), MAX_ENTRY_CHARS);
    assert!(e.view().buffer.chars().all(|c| c == '1'));
    // an operator that needs 2 chars is ignored at cap - 1, a digit still fits
    e.press(Key::Del);
    e.press(Key::Add);
    assert_eq!(e.view().buffer.chars().count(), MAX_ENTRY_CHARS - 1);
    e.press(Key::Digit(3));
    assert_eq!(e.view().buffer.chars().count(), MAX_ENTRY_CHARS);
}

#[test]
fn eval_that_cannot_close_within_the_cap_is_ignored() {
    let mut e = Editor::new();
    text(&mut e, &"(".repeat(MAX_ENTRY_CHARS));
    e.press(Key::Eq);
    assert!(e.view().history.is_empty());
    assert_eq!(e.view().buffer.chars().count(), MAX_ENTRY_CHARS);
}

#[test]
fn a_second_dot_in_one_number_is_ignored() {
    assert_eq!(buf(&ed("1 . 2 . 3")), "1.23");
    assert_eq!(
        buf(&ed("1 . 5 CCW3 .")),
        "1.5",
        "also when the cursor is before the dot"
    );
    assert_eq!(
        buf(&ed("1 . 2 SPC . 5")),
        "1.2 .5",
        "a new number may have its own dot"
    );
    assert_eq!(buf(&ed("( + 1 . 5 SPC 2 . 5")), "(+ 1.5 2.5");
}
