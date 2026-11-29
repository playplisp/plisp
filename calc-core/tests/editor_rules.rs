//! One test per rule of docs/CONTRACTS.md §12.3 (1-11) and per R§3.1 / R§3.2 / R§4 / R§5 / R§8 /
//! R§9 example that can be checked at the editor level. Screen text is lane C's; these tests look
//! at buffer, cursor, shown, hint, ans and history. Examples that need core semantics that do not
//! exist yet assert the exact inserted text and an error now, and carry an `#[ignore]` twin.
use calc_core::editor::{HISTORY_LIMIT, RESULT_COLS};
use calc_core::{Editor, Hint, Input, Key, Shown, ViewMode, parse_notation};

fn press(ed: &mut Editor, notation: &str) {
    for i in parse_notation(notation).unwrap() {
        ed.input(i);
    }
}

fn ed(notation: &str) -> Editor {
    let mut e = Editor::new();
    press(&mut e, notation);
    e
}

fn text(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.input(Input::Text(c));
    }
}

fn buf(ed: &Editor) -> String {
    ed.view().buffer.to_string()
}

fn last(ed: &Editor) -> (String, Result<String, String>) {
    let e = ed.view().history.last().expect("an entry").clone();
    (e.input, e.output)
}

fn ok(s: &str) -> Result<String, String> {
    Ok(s.to_string())
}

// ---- Rule 1: literal insert, operators, SPC, DEL, Text -------------------------------------

#[test]
fn r1_operator_inserts_symbol_and_one_space() {
    assert_eq!(buf(&ed("( +")), "(+ ");
    assert_eq!(buf(&ed("( \u{2212}")), "(- ");
    assert_eq!(buf(&ed("( \u{D7}")), "(* ");
    assert_eq!(buf(&ed("( \u{F7}")), "(/ ");
}

#[test]
fn r1_spc_rule() {
    assert_eq!(buf(&ed("SPC")), "", "SPC at position 0 does nothing");
    assert_eq!(buf(&ed("( SPC")), "(", "SPC right after ( does nothing");
    assert_eq!(
        buf(&ed("( + SPC")),
        "(+ ",
        "SPC right after a space does nothing"
    );
    assert_eq!(buf(&ed("( + 1 SPC")), "(+ 1 ");
    assert_eq!(buf(&ed("( + 1 SPC SPC SPC 2")), "(+ 1 2");
}

#[test]
fn r3_1_spc_after_space_is_harmless() {
    // `( + SPC 1 SPC 2 =` -> `(+ 1 2)`
    let e = ed("( + SPC 1 SPC 2 =");
    assert_eq!(last(&e), ("(+ 1 2)".into(), ok("3")));
}

#[test]
fn r1_del_removes_one_char_and_the_auto_space_counts() {
    let mut e = ed("( +");
    e.press(Key::Del);
    assert_eq!(buf(&e), "(+", "one DEL after `+ ` leaves `+`");
    e.press(Key::Del);
    e.press(Key::Del);
    e.press(Key::Del); // no-op on empty
    assert_eq!(buf(&e), "");
}

#[test]
fn r1_text_inserts_literally() {
    let mut e = Editor::new();
    text(&mut e, "+ 1");
    assert_eq!(buf(&e), "+ 1");
    let mut e = ed("( + 1 = ");
    // empty buffer after a result: Text('+') must not trigger Continue from answer
    e.input(Input::Text('+'));
    assert_eq!(buf(&e), "+");
}

#[test]
fn r1_insert_at_cursor_and_del_before_cursor() {
    let mut e = ed("1 2 CCW");
    e.press(Key::Digit(9));
    assert_eq!(buf(&e), "192");
    assert_eq!(e.view().cursor, 2);
    e.press(Key::Del);
    assert_eq!(buf(&e), "12");
    assert_eq!(e.view().cursor, 1);
}

// ---- Rule 2: `=` ----------------------------------------------------------------------------

#[test]
fn r3_1_table_rows() {
    let cases = [
        ("( + 1 SPC 2 ) =", "(+ 1 2)", "3"),
        ("( + 1 SPC 2 =", "(+ 1 2)", "3"),
        ("( + 1 SPC ( \u{D7} 2 SPC 3 =", "(+ 1 (* 2 3))", "7"),
        ("( \u{D7} ( + 1 SPC 2 ) 3 =", "(* (+ 1 2)3)", "9"),
        ("( \u{2212} 5 =", "(- 5)", "-5"),
        ("( \u{D7} SHIFT\u{2212} 5 SPC 3 =", "(* -5 3)", "-15"),
    ];
    for (keys, input, out) in cases {
        let e = ed(keys);
        assert_eq!(last(&e), (input.to_string(), ok(out)), "{keys}");
        assert_eq!(buf(&e), "", "{keys}: buffer cleared on success");
        assert!(matches!(e.view().shown, Shown::Result(_)), "{keys}");
    }
}

#[test]
fn r3_1_row4_buffer_holds_exactly_what_was_typed() {
    // The display adds a space after `)`; the buffer does not (CONTRACTS 12.8 #1).
    assert_eq!(buf(&ed("( \u{D7} ( + 1 SPC 2 ) 3")), "(* (+ 1 2)3");
}

#[test]
fn r3_1_trailing_space_before_eval_is_ignored() {
    let e = ed("( + 1 SPC 2 SPC =");
    assert_eq!(last(&e).1, ok("3"));
}

#[test]
fn r2_eval_closes_forms_in_buffer() {
    let e = ed("( + 1 SPC ( \u{D7} 2 SPC 3");
    assert_eq!(e.view().depth, 2);
    let e = ed("( + 1 SPC ( \u{D7} 2 SPC 3 =");
    assert_eq!(e.view().depth, 0);
    assert_eq!(e.view().history[0].input, "(+ 1 (* 2 3))");
}

#[test]
fn r2_several_forms_give_start_with_paren_hint() {
    // `+ 1 SPC 2 =` (R§3.1): hint, no eval, no history, ans unchanged.
    let e = ed("+ 1 SPC 2 =");
    assert_eq!(e.view().shown, Shown::Hint(Hint::StartWithParen));
    assert_eq!(e.view().hint, Some(Hint::StartWithParen));
    assert!(e.view().history.is_empty());
    assert_eq!(e.view().ans, None);
    assert_eq!(buf(&e), "+ 1 2");
    let e = ed("( + 1 SPC 2 ) 3 =");
    assert_eq!(e.view().shown, Shown::Hint(Hint::StartWithParen));
    assert!(e.view().history.is_empty());
}

#[test]
fn r2_vector_literal_is_one_form() {
    let mut e = Editor::new();
    text(&mut e, "[1 2]");
    e.press(Key::Eq);
    assert_eq!(last(&e).1, ok("[1 2]"));
}

#[test]
fn r2_extra_close_hint_after_eval() {
    let e = ed("( + 1 SPC 2 ) ) =");
    assert_eq!(e.view().shown, Shown::Hint(Hint::ExtraClose(7)));
    assert!(e.view().history.is_empty());
    assert_eq!(e.view().ans, None);
}

#[test]
fn r2_extra_close_hint_is_live_while_typing() {
    let e = ed(")");
    assert_eq!(e.view().hint, Some(Hint::ExtraClose(0)));
    assert_eq!(e.view().shown, Shown::Nothing, "live: line 2 is untouched");
    assert_eq!(e.view().depth, -1);
    let e = ed("( ) )");
    assert_eq!(e.view().hint, Some(Hint::ExtraClose(2)));
    assert_eq!(ed("( + 1").view().hint, None);
}

#[test]
fn r2_hint_clears_on_the_next_edit() {
    let mut e = ed("+ 1 SPC 2 =");
    e.press(Key::Digit(3));
    assert_eq!(e.view().shown, Shown::Nothing);
    assert_eq!(e.view().hint, None);
}

#[test]
fn r2_eval_error_keeps_buffer_history_and_ans() {
    let mut e = ed("( + 2 SPC 3 =");
    assert_eq!(e.view().ans, Some("5"));
    press(&mut e, "(");
    text(&mut e, "+ 1 x");
    e.press(Key::Eq);
    assert!(matches!(e.view().shown, Shown::Error(_)));
    assert_eq!(
        buf(&e),
        "(+ 1 x)",
        "buffer kept (closed) so it can be fixed (R§9)"
    );
    assert_eq!(e.view().history.len(), 2);
    assert!(last(&e).1.is_err());
    assert_eq!(e.view().ans, Some("5"), "an error does not change ans");
}

#[test]
fn r2_eval_on_empty_does_nothing() {
    let mut e = Editor::new();
    e.press(Key::Eq);
    assert!(e.view().history.is_empty());
    assert_eq!(e.view().shown, Shown::Nothing);
}

#[test]
fn r2_ans_and_star_vars_are_bound() {
    let mut e = Editor::new();
    for n in ["1", "2", "3"] {
        press(&mut e, n);
        e.press(Key::Eq);
    }
    assert_eq!(e.view().ans, Some("3"));
    text(&mut e, "(+ *1 *2 *3)");
    e.press(Key::Eq);
    assert_eq!(last(&e).1, ok("6"));
    // ANS key types `ans`, which now holds 6.
    press(&mut e, "( + ANS SPC 1 =");
    assert_eq!(last(&e), ("(+ ans 1)".into(), ok("7")));
}

// ---- Depth and match_pos --------------------------------------------------------------------

#[test]
fn depth_counts_open_forms_and_extra_closes() {
    assert_eq!(ed("(").view().depth, 1);
    assert_eq!(ed("( (").view().depth, 2);
    assert_eq!(ed("( ( )").view().depth, 1);
    assert_eq!(ed(")").view().depth, -1);
    assert_eq!(ed(") (").view().depth, -1);
}

#[test]
fn match_pos_follows_the_cursor() {
    let mut e = ed("( + 1 SPC 2 )");
    assert_eq!(e.view().cursor, 7);
    assert_eq!(e.view().match_pos, Some(0), "paren just before the cursor");
    press(&mut e, "CCW");
    assert_eq!(e.view().match_pos, Some(0), "the `)` is now at the cursor");
    press(&mut e, "CCW");
    assert_eq!(
        e.view().match_pos,
        None,
        "cursor on `2`, `space` before it: no paren"
    );
    press(&mut e, "CCW5");
    assert_eq!(e.view().cursor, 0);
    assert_eq!(e.view().match_pos, Some(6), "paren at the cursor");
    // nested
    let e = ed("( ( 1 ) )");
    assert_eq!(e.view().match_pos, Some(0));
}

#[test]
fn match_pos_ignores_unmatched_parens() {
    assert_eq!(ed("(").view().match_pos, None);
    assert_eq!(ed(")").view().match_pos, None);
    assert_eq!(
        ed("( ) )").view().match_pos,
        None,
        "the stray one has no match"
    );
}

// ---- Rule 3: Continue from answer (R§3.2) ---------------------------------------------------

#[test]
fn r3_2_continue_inserts_op_ans() {
    for (key, want) in [
        ("+", "(+ ans "),
        ("\u{2212}", "(- ans "),
        ("\u{D7}", "(* ans "),
        ("\u{F7}", "(/ ans "),
    ] {
        let e = ed(&format!("( + 40 SPC 2 = {key}"));
        assert_eq!(buf(&e), want);
    }
}

#[test]
fn r3_2_example_plus_5_after_42() {
    let e = ed("( + 40 SPC 2 = + 5");
    assert_eq!(buf(&e), "(+ ans 5");
    let e = ed("( + 40 SPC 2 = + 5 =");
    assert_eq!(last(&e), ("(+ ans 5)".into(), ok("47")));
}

#[test]
fn r3_2_does_not_fire_after_ac() {
    assert_eq!(buf(&ed("( + 40 SPC 2 = AC +")), "+ ");
}

#[test]
fn r3_2_does_not_fire_after_an_error() {
    let mut e = ed("( + 40 SPC 2 =");
    press(&mut e, "(");
    text(&mut e, "+ 1 x");
    e.press(Key::Eq);
    press(&mut e, "AC +");
    assert_eq!(buf(&e), "+ ");
    // and without AC: the error kept its buffer, the operator just appends
    let mut e = Editor::new();
    text(&mut e, "(+ 1 x)");
    e.press(Key::Eq);
    press(&mut e, "+");
    assert_eq!(buf(&e), "(+ 1 x)+ ");
}

#[test]
fn r3_2_does_not_fire_after_any_other_key() {
    // a digit then DEL: the buffer is empty again but a key was pressed
    assert_eq!(buf(&ed("( + 40 SPC 2 = 5 DEL +")), "+ ");
    // `=` on an empty entry right after a result is repeat `=` (R§3.3): a result, so it keeps
    // Continue armed; after a key that is not a result it does nothing and Continue is gone
    assert_eq!(buf(&ed("( + 40 SPC 2 = = +")), "(+ ans ");
    assert_eq!(buf(&ed("( + 40 SPC 2 = DEL = +")), "+ ");
    // an encoder turn
    assert_eq!(buf(&ed("( + 40 SPC 2 = CW +")), "+ ");
    // second operator
    assert_eq!(buf(&ed("( + 40 SPC 2 = + +")), "(+ ans + ");
}

#[test]
fn r3_2_does_not_fire_after_replay_or_recall() {
    let mut e = ed("( + 40 SPC 2 = SHIFT ANS");
    assert_eq!(buf(&e), "(+ 40 2)");
    press(&mut e, "AC +");
    assert_eq!(buf(&e), "+ ");
    let mut e = ed("1 = 2 = CCW PRESS");
    assert_eq!(buf(&e), "1");
    press(&mut e, "AC +");
    assert_eq!(buf(&e), "+ ");
}

#[test]
fn r3_2_shift_latch_alone_is_not_a_key() {
    // SHIFT SHIFT (cancel) between result and operator: still the first real key.
    assert_eq!(buf(&ed("( + 40 SPC 2 = SHIFT SHIFT +")), "(+ ans ");
}

#[test]
fn r3_2_never_fires_before_any_result() {
    assert_eq!(buf(&ed("+")), "+ ");
}

#[test]
fn r3_2_del_removes_the_whole_insertion_in_one_step() {
    let mut e = ed("( + 40 SPC 2 = + DEL");
    assert_eq!(buf(&e), "");
    assert_eq!(e.view().cursor, 0);
    // DEL is undoable like any DEL
    press(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "(+ ans ");
}

#[test]
fn r3_2_del_after_continue_and_more_typing_is_one_char() {
    assert_eq!(buf(&ed("( + 40 SPC 2 = + 5 DEL")), "(+ ans ");
}

// ---- Rule 4: memory -------------------------------------------------------------------------

#[test]
fn r4_m_plus_wraps_after_closing_forms() {
    // `( × 3 SPC 2.49 M+` -> `(m+ (* 3 2.49))`
    let e = ed("( \u{D7} 3 SPC 2.49 M+");
    let (input, out) = last(&e);
    assert_eq!(input, "(m+ (* 3 2.49))");
    assert_eq!(out, ok("7.47"));
    assert_eq!(buf(&e), "", "a result clears the buffer");
    assert!(matches!(e.view().shown, Shown::Result(_)));
}

#[test]
fn r4_m_minus_is_shift_m_plus() {
    let e = ed("1.50 SHIFT M+");
    assert_eq!(last(&e).0, "(m- 1.50)");
}

#[test]
fn r4_m_plus_after_a_result_uses_ans() {
    let e = ed("( + 40 SPC 2 = M+");
    assert_eq!(last(&e).0, "(m+ ans)");
    let e = ed("( + 40 SPC 2 = SHIFT M+");
    assert_eq!(last(&e).0, "(m- ans)");
}

#[test]
fn r4_m_plus_without_entry_or_continue_does_nothing() {
    let mut e = Editor::new();
    e.press(Key::MPlus);
    assert!(e.view().history.is_empty());
    let e = ed("( + 40 SPC 2 = 5 DEL M+");
    assert_eq!(
        e.view().history.len(),
        1,
        "continue flag was cleared by the other keys"
    );
}

#[test]
fn r4_m_plus_with_several_forms_gives_the_hint() {
    let e = ed("1 SPC 2 M+");
    assert_eq!(e.view().shown, Shown::Hint(Hint::StartWithParen));
    assert!(e.view().history.is_empty());
}

#[test]
fn r4_mr_inserts_at_m() {
    // `( ÷ MR SPC 4` -> `(/ @m 4`
    assert_eq!(buf(&ed("( \u{F7} MR SPC 4")), "(/ @m 4");
    let e = ed("( \u{F7} MR SPC 4 =");
    assert_eq!(last(&e).0, "(/ @m 4)");
    assert_eq!(last(&e).1, ok("0"), "m starts at 0");
}

#[test]
fn r4_shift_mr_evaluates_mc() {
    let e = ed("SHIFT MR");
    assert_eq!(last(&e).0, "(mc)");
    assert_eq!(last(&e).1, ok("0"));
    assert_eq!(buf(&e), "", "no (mc) left behind");
    // a half-typed entry is left alone
    let e = ed("( + 1 SHIFT MR");
    assert_eq!(buf(&e), "(+ 1");
    assert_eq!(last(&e).0, "(mc)");
}

#[test]
fn memory_nonzero_follows_a_var_named_m() {
    let mut e = Editor::new();
    assert_eq!(
        e.view().memory_nonzero,
        Some(false),
        "the prelude's m starts at 0"
    );
    text(&mut e, "(def m 5)");
    e.press(Key::Eq);
    assert_eq!(e.view().memory_nonzero, Some(true));
    text(&mut e, "(def m 0)");
    e.press(Key::Eq);
    assert_eq!(e.view().memory_nonzero, Some(false));
}

#[test]
fn pending_memory_semantics() {
    let e = ed("( \u{D7} 3 SPC 2.49 M+");
    assert_eq!(last(&e).1, ok("7.47"));
    assert_eq!(e.view().memory_nonzero, Some(true));
    let e = ed("( \u{D7} 3 SPC 2.49 M+ SHIFT MR");
    assert_eq!(last(&e).1, ok("0"));
    assert_eq!(e.view().memory_nonzero, Some(false));
    let e = ed("1.50 SHIFT M+");
    assert_eq!(
        last(&e).1,
        ok("1.5"),
        "decimal results never show trailing zeros (§14)"
    );
}

// ---- Rule 5: SHIFT --------------------------------------------------------------------------

#[test]
fn r5_shift_latches_for_one_key() {
    let mut e = Editor::new();
    e.press(Key::Shift);
    assert!(e.view().shift);
    e.press(Key::Digit(5));
    assert!(!e.view().shift);
    assert_eq!(buf(&e), "5");
}

#[test]
fn r5_shift_twice_cancels() {
    let mut e = ed("SHIFT SHIFT");
    assert!(!e.view().shift);
    e.press(Key::Sub);
    assert_eq!(buf(&e), "- ", "plain operator");
}

#[test]
fn r5_unshifted_keys_act_primary() {
    assert_eq!(buf(&ed("SHIFT 7")), "7");
    assert_eq!(buf(&ed("SHIFT (")), "(");
    assert_eq!(buf(&ed("SHIFT +")), "+ ");
    assert_eq!(buf(&ed("( SHIFT SPC 1")), "(1");
}

#[test]
fn r4_shift_pairs_insert_their_text() {
    assert_eq!(
        buf(&ed("( SHIFT\u{2212} 5")),
        "(-5",
        "negative sign, no trailing space"
    );
    assert_eq!(buf(&ed("( SHIFT\u{221A} 3")), "(sq 3");
    assert_eq!(buf(&ed("( SHIFT\u{D7} 2 SPC 3")), "(pow 2 3");
    assert_eq!(buf(&ed("( SHIFT\u{F7} 20")), "(% 20");
    assert_eq!(buf(&ed("( \u{221A} 9")), "(sqrt 9");
}

#[test]
fn r4_pending_sqrt_sq_pow_percent() {
    // the exact text is inserted; the values are in `pending_sqrt_sq_pow_percent_semantics`
    for (keys, input) in [
        ("( \u{221A} 9 =", "(sqrt 9)"),
        ("( SHIFT\u{221A} 3 =", "(sq 3)"),
        ("( SHIFT\u{D7} 2 SPC 3 =", "(pow 2 3)"),
        ("( SHIFT\u{F7} 20 =", "(% 20)"),
    ] {
        let e = ed(keys);
        assert_eq!(last(&e).0, input);
    }
}

#[test]
fn pending_sqrt_sq_pow_percent_semantics() {
    assert_eq!(last(&ed("( \u{221A} 9 =")).1, ok("3"));
    assert_eq!(last(&ed("( SHIFT\u{221A} 3 =")).1, ok("9"));
    assert_eq!(last(&ed("( SHIFT\u{D7} 2 SPC 3 =")).1, ok("8"));
    assert_eq!(last(&ed("( SHIFT\u{F7} 20 =")).1, ok("1/5"));
    assert_eq!(last(&ed("( \u{F7} 1 SPC 3 =")).1, ok("1/3"));
}

// ---- Rule 6: AC / OFF -----------------------------------------------------------------------

#[test]
fn r6_ac_clears_buffer_hint_shown_and_continue() {
    let mut e = ed("+ 1 SPC 2 =");
    assert!(e.view().hint.is_some());
    press(&mut e, "AC");
    assert_eq!(buf(&e), "");
    assert_eq!(e.view().hint, None);
    assert_eq!(e.view().shown, Shown::Nothing);
    let mut e = ed("( + 1 SPC 2 =");
    press(&mut e, "AC");
    assert_eq!(e.view().shown, Shown::Nothing);
    assert_eq!(e.view().history.len(), 1, "history is kept");
    assert_eq!(e.view().ans, Some("3"), "ans is kept");
}

#[test]
fn r6_hold_c_turns_off_and_any_key_only_wakes() {
    let mut e = ed("1 2");
    press(&mut e, "HOLD-C");
    assert!(e.view().off);
    assert!(!e.view().shift);
    press(&mut e, "7");
    assert!(!e.view().off);
    assert_eq!(buf(&e), "12", "the waking key does nothing else");
    assert_eq!(e.view().cursor, 2);
    press(&mut e, "HOLD-C C");
    assert!(!e.view().off);
    assert_eq!(buf(&e), "12", "C while off only turns on");
    press(&mut e, "HOLD-C SHIFT");
    assert!(!e.view().off);
    assert!(!e.view().shift, "the waking SHIFT does not latch");
    press(&mut e, "HOLD-C CW");
    assert!(!e.view().off);
    let mut e = ed("HOLD-C");
    e.input(Input::Text('x'));
    assert_eq!(buf(&e), "");
}

// ---- Rule 7: UNDO ---------------------------------------------------------------------------

#[test]
fn r7_undo_restores_before_del() {
    let mut e = ed("1 2 3 DEL");
    assert_eq!(buf(&e), "12");
    press(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "123");
    assert_eq!(e.view().cursor, 3);
}

#[test]
fn r7_undo_restores_before_ac_with_cursor() {
    let mut e = ed("1 2 3 CCW AC");
    assert_eq!(buf(&e), "");
    press(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "123");
    assert_eq!(e.view().cursor, 2);
}

#[test]
fn r7_undo_with_nothing_to_undo_does_nothing() {
    let mut e = ed("1 SHIFT DEL");
    assert_eq!(buf(&e), "1");
    press(&mut e, "AC AC SHIFT DEL");
    assert_eq!(
        buf(&e),
        "1",
        "AC on an empty buffer does not clobber the undo"
    );
}

// ---- Rule 8: encoder ------------------------------------------------------------------------

#[test]
fn r8_editing_moves_the_cursor_and_clamps() {
    let mut e = ed("( + 1 SPC 2 )");
    assert_eq!(e.view().cursor, 7);
    press(&mut e, "CW");
    assert_eq!(e.view().cursor, 7);
    press(&mut e, "CCW");
    assert_eq!(e.view().cursor, 6);
    press(&mut e, "CCW9");
    assert_eq!(e.view().cursor, 0);
    press(&mut e, "CCW");
    assert_eq!(e.view().cursor, 0);
    press(&mut e, "CW2");
    assert_eq!(e.view().cursor, 2);
}

#[test]
fn r8_press_jumps_to_end_then_start() {
    let mut e = ed("( + 1 SPC 2 ) CCW3");
    press(&mut e, "PRESS");
    assert_eq!(e.view().cursor, 7);
    press(&mut e, "PRESS");
    assert_eq!(e.view().cursor, 0);
    press(&mut e, "PRESS");
    assert_eq!(e.view().cursor, 7);
}

#[test]
fn r8_empty_buffer_steps_history_and_press_recalls() {
    let mut e = ed("1 = 2 = 3 =");
    assert!(matches!(e.view().shown, Shown::Result(_)));
    assert_eq!(e.view().history_pos, None);
    press(&mut e, "CCW");
    assert_eq!(
        e.view().history_pos,
        Some(1),
        "Ccw = older than the shown result"
    );
    press(&mut e, "CCW CCW");
    assert_eq!(e.view().history_pos, Some(0), "clamped at the oldest");
    press(&mut e, "CW");
    assert_eq!(e.view().history_pos, Some(1));
    press(&mut e, "CW");
    assert_eq!(e.view().history_pos, None, "back to the shown result");
    press(&mut e, "CCW CCW PRESS");
    assert_eq!(buf(&e), "1");
    assert_eq!(e.view().cursor, 1);
    assert_eq!(e.view().history_pos, None);
}

#[test]
fn r8_history_after_ac_starts_at_newest() {
    let mut e = ed("1 = 2 = AC CCW");
    assert_eq!(e.view().history_pos, Some(1));
    press(&mut e, "PRESS");
    assert_eq!(buf(&e), "2");
}

#[test]
fn r8_press_on_a_shown_result_recalls_it() {
    let e = ed("( + 1 SPC 2 = PRESS");
    assert_eq!(buf(&e), "(+ 1 2)");
}

fn long_result() -> Editor {
    let mut e = Editor::new();
    text(&mut e, "(*' 99999999999 99999999999 99999999999)");
    e.press(Key::Eq);
    e
}

#[test]
fn r8_long_result_scrolls_and_press_cycles_view() {
    let mut e = long_result();
    // The shown text, not the printed one: the screen hides the BigInt `N` (§14.6).
    let n = match e.view().shown {
        Shown::Result(en) => en.output.as_ref().unwrap().chars().count() - 1,
        s => panic!("{s:?}"),
    };
    assert_eq!(e.view().result_text.unwrap().chars().count(), n);
    assert!(n > RESULT_COLS, "{n}");
    press(&mut e, "CW");
    assert_eq!(e.view().result_scroll, 1);
    press(&mut e, "CW99");
    assert_eq!(e.view().result_scroll, n - RESULT_COLS, "clamped");
    press(&mut e, "CCW");
    assert_eq!(e.view().result_scroll, n - RESULT_COLS - 1);
    assert_eq!(
        e.view().history_pos,
        None,
        "no history stepping while a long result is shown"
    );
    assert_eq!(e.view().view_mode, ViewMode::Exact);
    press(&mut e, "PRESS");
    // An integer reads the same in Exact and Decimal, so the cycle skips straight to Scientific.
    assert_eq!(e.view().view_mode, ViewMode::Scientific);
    assert!(e.view().result_text.unwrap().contains('E'));
}

#[test]
fn r8_scrolling_a_long_result_keeps_continue_from_answer() {
    let mut e = long_result();
    press(&mut e, "CW +");
    assert_eq!(buf(&e), "(+ ans ");
}

#[test]
fn r8_ac_leaves_scroll_mode() {
    let mut e = long_result();
    press(&mut e, "AC CCW");
    assert_eq!(e.view().result_scroll, 0);
    assert_eq!(e.view().history_pos, Some(0));
}

#[test]
fn r8_rotation_with_empty_history_does_nothing() {
    let mut e = Editor::new();
    press(&mut e, "CW CCW PRESS");
    assert_eq!(e.view().history_pos, None);
    assert_eq!(buf(&e), "");
}

#[test]
fn r4_shift_equals_cycles_the_view() {
    let mut e = ed("SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Decimal);
    press(&mut e, "SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Scientific);
    press(&mut e, "SHIFT =");
    assert_eq!(e.view().view_mode, ViewMode::Exact);
    assert!(
        e.view().history.is_empty(),
        "cycling the view evaluates nothing"
    );
}

// ---- Rule 9: REPLAY -------------------------------------------------------------------------

#[test]
fn r9_replay_recalls_newest_then_older() {
    let mut e = ed("1 = 2 = 3 = SHIFT ANS");
    assert_eq!(buf(&e), "3");
    assert_eq!(e.view().cursor, 1);
    press(&mut e, "SHIFT ANS");
    assert_eq!(buf(&e), "2");
    press(&mut e, "SHIFT ANS SHIFT ANS SHIFT ANS");
    assert_eq!(buf(&e), "1", "clamped at the oldest");
}

#[test]
fn r9_replay_starts_over_after_another_key() {
    let mut e = ed("1 = 2 = SHIFT ANS SHIFT ANS");
    assert_eq!(buf(&e), "1");
    press(&mut e, "AC SHIFT ANS");
    assert_eq!(buf(&e), "2");
}

#[test]
fn r9_replay_with_no_history_does_nothing() {
    assert_eq!(buf(&ed("SHIFT ANS")), "");
}

#[test]
fn r9_replayed_error_entries_come_back_too() {
    let mut e = Editor::new();
    text(&mut e, "(+ 1 x)");
    e.press(Key::Eq);
    press(&mut e, "AC SHIFT ANS");
    assert_eq!(buf(&e), "(+ 1 x)");
}

// ---- Rules 10 and 11: history and RESULT_COLS -----------------------------------------------

#[test]
fn r10_history_keeps_fifty_entries() {
    assert_eq!(HISTORY_LIMIT, 50);
    let mut e = Editor::new();
    for _ in 0..60 {
        press(&mut e, "1 =");
    }
    assert_eq!(e.view().history.len(), 50);
}

#[test]
fn r10_errors_enter_history_too() {
    let mut e = Editor::new();
    text(&mut e, "(foo)");
    e.press(Key::Eq);
    assert_eq!(e.view().history.len(), 1);
    assert!(e.view().history[0].output.is_err());
}

#[test]
fn r11_result_cols_is_21() {
    assert_eq!(RESULT_COLS, 21);
}

// ---- View default ---------------------------------------------------------------------------

#[test]
fn view_default_is_an_empty_view() {
    let v = calc_core::View::default();
    assert_eq!(v.buffer, "");
    assert_eq!(v.shown, Shown::Nothing);
    assert!(v.history.is_empty());
    let fresh = Editor::new();
    // The only difference: the prelude's `m` (0) exists, so the memory flag is `Some(false)`.
    let v = calc_core::View {
        memory_nonzero: Some(false),
        ..v
    };
    assert_eq!(fresh.view(), v);
}
