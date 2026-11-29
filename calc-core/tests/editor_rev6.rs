//! Spec rev 6: the C key (removes a token), SHIFT+C = AC, holding C = OFF, C cancels a long
//! computation, UNDO restores what DEL / C / AC removed, "after C or AC" for Continue from answer
//! and repeat `=`. docs/CONTRACTS.md §14.10.
use calc_core::editor::{CUE_MS, HOLD_OFF_MS};
use calc_core::{Editor, Input, Key, MemoryServices, Services, parse_notation};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Default)]
struct Shared {
    mem: Rc<RefCell<MemoryServices>>,
    cancel: Rc<Cell<bool>>,
}

impl Services for Shared {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.mem.borrow_mut().load_state()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        self.mem.borrow_mut().save_state(bytes)
    }
    fn now_ms(&mut self) -> u64 {
        self.mem.borrow_mut().now_ms()
    }
    fn cancel_requested(&mut self) -> bool {
        self.cancel.get()
    }
}

impl Shared {
    fn editor(&self) -> Editor {
        Editor::with_services(Box::new(self.clone()))
    }
    fn advance(&self, ms: u64) {
        self.mem.borrow_mut().tick(ms);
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

/// An editor holding `text` (injected literally) with the cursor `back` chars from the end.
fn with(text: &str, back: usize) -> Editor {
    let mut e = Editor::new();
    for c in text.chars() {
        e.input(Input::Text(c));
    }
    for _ in 0..back {
        keys(&mut e, "CCW");
    }
    e
}

fn buf(e: &Editor) -> String {
    e.view().buffer.to_string()
}

/// Press C on `text` with the cursor `back` chars before the end; return (buffer, cursor).
fn c_on(text: &str, back: usize) -> (String, usize) {
    let mut e = with(text, back);
    keys(&mut e, "C");
    (buf(&e), e.view().cursor)
}

// ---- C removes a token ----------------------------------------------------------------------

#[test]
fn c_removes_the_number_at_the_cursor() {
    // End of entry: the token just before (the space before it stays, as after SPC).
    assert_eq!(c_on("(+ 1 23", 0), ("(+ 1 ".into(), 5));
    // Inside a number: the whole number and its trailing space.
    assert_eq!(c_on("(+ 12 34)", 5), ("(+ 34)".into(), 3));
    // On its first char.
    assert_eq!(c_on("(+ 12 34)", 6), ("(+ 34)".into(), 3));
    // A fraction and an exponent number are one token each.
    assert_eq!(c_on("(+ 3/4 1E3 2", 5), ("(+ 3/4 2".into(), 7));
    assert_eq!(c_on("(+ 3/4 1E3 2", 8), ("(+ 1E3 2".into(), 3));
}

#[test]
fn c_removes_a_name() {
    assert_eq!(c_on("(+ ans 5)", 4), ("(+ 5)".into(), 3));
    assert_eq!(c_on("(sqrt 9)", 5), ("(9)".into(), 1));
    assert_eq!(c_on("(+ @m 1", 0), ("(+ @m ".into(), 6));
    // The keys, end to end: ANS then C leaves the auto-space state of SPC.
    let e = ed("( + ANS C");
    assert_eq!(buf(&e), "(+ ");
}

#[test]
fn c_removes_an_operator_with_its_trailing_space() {
    assert_eq!(c_on("(+ 1 2)", 6), ("(1 2)".into(), 1));
    assert_eq!(c_on("(* 4 (+ 1 2))", 7), ("(* 4 (1 2))".into(), 6));
    // The operator at the cursor, cursor on its space.
    assert_eq!(c_on("(+ 1 2)", 5), ("(1 2)".into(), 1));
}

#[test]
fn c_on_a_space_or_paren_removes_the_token_just_before() {
    // On the space after `12`.
    assert_eq!(c_on("(+ 12 34)", 4), ("(+ 34)".into(), 3));
    // On `)`: the number before it; the space before it stays (cursor after the space, as after
    // SPC, so the next token never joins another).
    assert_eq!(c_on("(+ 1 2)", 1), ("(+ 1 )".into(), 5));
    assert_eq!(c_on("(* (+ 1 2) 3)", 4), ("(* (+ 1 ) 3)".into(), 8));
    // On `(` of a nested form: the token before it (with its trailing space).
    assert_eq!(c_on("(+ 1 (* 2 3))", 8), ("(+ (* 2 3))".into(), 3));
    // On the second of two spaces (text injection can make a run): looks back over the run.
    assert_eq!(c_on("(+ 1  2", 2), ("(+  2".into(), 3));
}

#[test]
fn the_look_back_crosses_spaces_only_and_never_reaches_into_a_closed_form() {
    // At the end right after `)`, or on the space after an inner `)`: ignored with the cue.
    for (text, back) in [("(+ 1 2)", 0), ("(+ 1 (* 2 3))", 0), ("(* (+ 1 2) 3)", 3)] {
        let mut e = with(text, back);
        keys(&mut e, "C");
        assert_eq!(buf(&e), text, "{text:?} back {back}");
        assert!(e.view().cue, "{text:?} back {back}");
    }
    // Spaces are crossed.
    assert_eq!(c_on("(+ 1 ", 0), ("(+ ".into(), 3));
}

#[test]
fn c_on_the_last_argument_then_typing_gives_a_well_formed_entry() {
    let e = ed("( + 1 SPC 2 ) CCW C 3 =");
    assert_eq!(e.view().history.last().unwrap().input, "(+ 1 3)");
    assert_eq!(e.view().history.last().unwrap().output, Ok("4".to_string()));
}

#[test]
fn c_at_the_start_removes_the_first_token_or_is_ignored_on_a_paren() {
    assert_eq!(c_on("12 34", 5), ("34".into(), 0));
    // On `(` at the start: nothing before it, nothing removed.
    assert_eq!(c_on("(+ 1)", 5), ("(+ 1)".into(), 0));
}

#[test]
fn c_never_removes_a_parenthesis() {
    let mut e = with("((()))", 0);
    for _ in 0..8 {
        keys(&mut e, "C");
        assert_eq!(buf(&e), "((()))");
    }
    // Every cursor position of a form: C may remove tokens, never a paren.
    for back in 0..=9 {
        let mut e = with("(+ 1 (* 2 3))", back.min(13));
        for _ in 0..12 {
            keys(&mut e, "C");
        }
        let left = buf(&e);
        assert_eq!(left.matches('(').count(), 2, "back {back}: {left:?}");
        assert_eq!(left.matches(')').count(), 2, "back {back}: {left:?}");
    }
}

#[test]
fn c_with_nothing_removable_shows_the_cue_and_changes_nothing() {
    for (text, back) in [("(+ 1)", 5), ("()", 1), ("()", 0), ("( )", 3), ("((", 0)] {
        let mut e = with(text, back);
        keys(&mut e, "C");
        assert_eq!(buf(&e), text, "{text:?} back {back}");
        assert!(e.view().cue, "{text:?} back {back}");
    }
    // An empty entry with nothing on screen too.
    let mut e = Editor::new();
    keys(&mut e, "C");
    assert!(e.view().cue);
}

#[test]
fn the_cue_ends_after_cue_ms() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "C");
    assert!(e.view().cue);
    svc.advance(CUE_MS);
    e.tick();
    assert!(!e.view().cue);
}

#[test]
fn c_on_a_continue_insertion_backs_out_like_del() {
    let mut e = ed("( + 40 SPC 2 = +");
    assert_eq!(buf(&e), "(+ ans ");
    keys(&mut e, "C");
    assert_eq!(buf(&e), "");
    // Continue from answer is armed again, as after DEL.
    keys(&mut e, "×");
    assert_eq!(buf(&e), "(* ans ");
}

#[test]
fn c_keeps_the_entry_well_formed_for_the_next_key() {
    // Remove the last number, type another: no double space.
    let e = ed("( + 1 SPC 2 C 3 =");
    assert_eq!(e.view().history.last().unwrap().input, "(+ 1 3)");
    // Remove a middle token, evaluate.
    let mut e = with("(+ 1 20 3)", 5);
    keys(&mut e, "C =");
    assert_eq!(e.view().history.last().unwrap().input, "(+ 1 3)");
}

// ---- SHIFT+C = AC ---------------------------------------------------------------------------

#[test]
fn shift_c_clears_the_entry_and_keeps_ans_m_and_history() {
    let mut e = ed("( + 1 SPC 2 = 5 M+ ( + 7");
    let ans = e.view().ans.map(str::to_string);
    assert!(ans.is_some());
    assert_eq!(e.view().history.len(), 2);
    keys(&mut e, "SHIFT C");
    assert_eq!(buf(&e), "");
    assert!(!e.view().shift);
    assert_eq!(e.view().ans.map(str::to_string), ans);
    assert_eq!(e.view().history.len(), 2);
    assert_eq!(e.view().memory_nonzero, Some(true));
    // m survives: MR then = gives 5.
    keys(&mut e, "MR =");
    assert_eq!(e.view().history.last().unwrap().output, Ok("5".to_string()));
}

#[test]
fn the_ac_alias_is_shift_c() {
    let a = parse_notation("AC").unwrap();
    let b = parse_notation("SHIFT C").unwrap();
    assert_eq!(a, b);
    assert_eq!(a, vec![Input::Key(Key::Shift), Input::Key(Key::C)]);
}

#[test]
fn shift_c_clears_hint_and_result_like_the_old_ac() {
    let mut e = ed("+ 1 SPC 2 =");
    assert!(e.view().hint.is_some());
    keys(&mut e, "SHIFT C");
    assert_eq!(buf(&e), "");
    assert_eq!(e.view().hint, None);
    assert_eq!(e.view().shown, calc_core::Shown::Nothing);
}

// ---- Hold C = OFF ---------------------------------------------------------------------------

#[test]
fn holding_c_for_two_seconds_turns_off_and_deletes_nothing() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "( + 1 SPC 2");
    e.input(Input::KeyDown(Key::C));
    svc.advance(HOLD_OFF_MS - 1);
    e.tick();
    assert!(!e.view().off, "one ms short");
    assert_eq!(buf(&e), "(+ 1 2", "a pending press has done nothing yet");
    svc.advance(1);
    e.tick();
    assert!(e.view().off);
    // The release after the hold does not wake it and does not delete.
    e.input(Input::KeyUp(Key::C));
    assert!(e.view().off);
    // Any key wakes it into the previous state, and only wakes.
    e.input(Input::Key(Key::Digit(9)));
    assert!(!e.view().off);
    assert_eq!(buf(&e), "(+ 1 2");
}

#[test]
fn a_short_press_acts_at_release() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "( + 1 SPC 2");
    e.input(Input::KeyDown(Key::C));
    svc.advance(HOLD_OFF_MS - 1);
    e.input(Input::KeyUp(Key::C));
    assert_eq!(buf(&e), "(+ 1 ");
    assert!(!e.view().off);
    // The tick after the release must not turn it off.
    svc.advance(HOLD_OFF_MS);
    e.tick();
    assert!(!e.view().off);
}

#[test]
fn waking_with_a_c_press_only_wakes_and_its_release_is_ignored() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "( + 1 SPC 2 HOLD-C");
    assert!(e.view().off);
    e.input(Input::KeyDown(Key::C));
    assert!(!e.view().off);
    svc.advance(HOLD_OFF_MS * 2);
    e.tick();
    assert!(!e.view().off, "the waking press does not start a hold");
    e.input(Input::KeyUp(Key::C));
    assert_eq!(buf(&e), "(+ 1 2", "and does not delete a token");
}

#[test]
fn hold_c_restores_continue_from_answer_on_wake() {
    let mut e = ed("( + 40 SPC 2 = HOLD-C");
    assert!(e.view().off);
    keys(&mut e, "C");
    assert!(!e.view().off);
    keys(&mut e, "+");
    assert_eq!(buf(&e), "(+ ans ");
}

#[test]
fn hold_c_with_shift_latched_clears_the_latch() {
    // SHIFT then a held C is AC (the device acts at key-down), not OFF.
    let e = ed("1 SHIFT HOLD-C");
    assert!(!e.view().off);
    assert!(!e.view().shift);
    assert_eq!(buf(&e), "");
}

#[test]
fn shift_then_a_c_press_is_ac_at_once_not_a_hold() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "( + 1 SPC 2 SHIFT");
    e.input(Input::KeyDown(Key::C));
    assert_eq!(buf(&e), "", "AC acts on the press");
    svc.advance(HOLD_OFF_MS * 2);
    e.tick();
    assert!(!e.view().off);
    e.input(Input::KeyUp(Key::C));
    assert!(!e.view().off);
}

#[test]
fn another_key_while_c_is_down_makes_the_c_a_short_press_first() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "( + 1 SPC 2");
    e.input(Input::KeyDown(Key::C));
    e.input(Input::Key(Key::Digit(7)));
    assert_eq!(buf(&e), "(+ 1 7");
    svc.advance(HOLD_OFF_MS * 2);
    e.tick();
    assert!(!e.view().off);
    e.input(Input::KeyUp(Key::C));
    assert_eq!(buf(&e), "(+ 1 7", "the release adds nothing");
}

#[test]
fn key_down_of_any_other_key_is_a_plain_press_and_key_up_is_ignored() {
    let mut e = Editor::new();
    e.input(Input::KeyDown(Key::Digit(4)));
    e.input(Input::KeyUp(Key::Digit(4)));
    assert_eq!(buf(&e), "4");
}

#[test]
fn a_repeated_key_down_does_not_restart_the_hold() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "1");
    e.input(Input::KeyDown(Key::C));
    svc.advance(HOLD_OFF_MS / 2);
    e.input(Input::KeyDown(Key::C));
    svc.advance(HOLD_OFF_MS / 2);
    e.tick();
    assert!(e.view().off);
}

#[test]
fn the_hold_saves_like_off_and_auto_off() {
    let svc = Shared::default();
    let mut e = svc.editor();
    keys(&mut e, "1 =");
    e.input(Input::KeyDown(Key::C));
    svc.advance(HOLD_OFF_MS);
    e.tick();
    assert!(svc.mem.borrow().saves >= 1);
    assert!(svc.mem.borrow().saved.is_some());
}

// ---- C cancels a long computation -----------------------------------------------------------

#[test]
fn a_cancel_request_stops_the_evaluation_and_c_then_works() {
    let svc = Shared::default();
    let mut e = svc.editor();
    // A form long enough to reach the cancel poll (every 256 steps).
    let long = format!("[{}]", "(+ 1 1) ".repeat(100));
    for c in long.chars() {
        e.input(Input::Text(c));
    }
    svc.cancel.set(true); // what the firmware's C sampler raises while `=` runs
    keys(&mut e, "=");
    let out = e.view().history.last().unwrap().output.clone();
    assert!(
        out.is_err_and(|m| m.contains("cancelled")),
        "{:?}",
        e.view().shown
    );
    svc.cancel.set(false);
    // The entry is kept after an error; C now removes a token of it.
    let before = buf(&e).len();
    keys(&mut e, "C");
    assert!(buf(&e).len() < before);
}

// ---- UNDO -----------------------------------------------------------------------------------

#[test]
fn undo_restores_what_del_c_and_ac_removed() {
    let mut e = ed("( + 1 SPC 2 DEL");
    assert_eq!(buf(&e), "(+ 1 ");
    keys(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "(+ 1 2");
    assert_eq!(e.view().cursor, 6);

    let mut e = ed("( + 1 SPC 2 C");
    assert_eq!(buf(&e), "(+ 1 ");
    keys(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "(+ 1 2");
    assert_eq!(e.view().cursor, 6);

    // C in the middle: buffer and cursor come back.
    let mut e = with("(+ 12 34)", 5);
    keys(&mut e, "C");
    assert_eq!(buf(&e), "(+ 34)");
    keys(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "(+ 12 34)");
    assert_eq!(e.view().cursor, 4);

    let mut e = ed("( + 1 SPC 2 AC");
    assert_eq!(buf(&e), "");
    keys(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "(+ 1 2");

    // A C that is ignored does not clobber the undo.
    let mut e = ed("( + 1 DEL");
    keys(&mut e, "CCW9 C");
    assert_eq!(buf(&e), "(+ ");
    keys(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "(+ 1", "the ignored C left the undo alone");
    let mut e = with("()", 1);
    keys(&mut e, "C");
    assert_eq!(buf(&e), "()");
}

#[test]
fn undo_after_c_then_ac_restores_the_latest_removal_only() {
    let mut e = ed("( + 1 SPC 2 C AC");
    assert_eq!(buf(&e), "");
    keys(&mut e, "SHIFT DEL");
    assert_eq!(buf(&e), "(+ 1 ");
}

// ---- "after C or AC": Continue from answer, repeat = ------------------------------------------

#[test]
fn continue_from_answer_is_reset_by_c_and_by_ac() {
    for k in ["C", "AC"] {
        let mut e = ed(&format!("( + 40 SPC 2 = {k} +"));
        assert_eq!(buf(&e), "+ ", "after {k}: an operator starts a fresh entry");
        keys(&mut e, "AC ( + 40 SPC 2 =");
        // Without the reset key Continue works.
        keys(&mut e, "+");
        assert_eq!(buf(&e), "(+ ans ");
    }
}

#[test]
fn c_on_an_empty_entry_with_a_result_acts_like_ac_without_the_cue() {
    let mut e = ed("( + 40 SPC 2 =");
    keys(&mut e, "C");
    assert!(!e.view().cue);
    assert_eq!(e.view().shown, calc_core::Shown::Nothing);
    assert_eq!(e.view().history.len(), 1);
}

#[test]
fn repeat_equals_is_reset_by_c_and_by_ac() {
    for k in ["C", "AC"] {
        let mut e = ed("( + 1 SPC 2 = =");
        assert_eq!(e.view().history.len(), 2, "repeat works");
        keys(&mut e, k);
        keys(&mut e, "=");
        assert_eq!(e.view().history.len(), 2, "no repeat after {k}");
    }
}

// ---- Key table ------------------------------------------------------------------------------

#[test]
fn the_c_key_table() {
    use calc_core::keys::{Action, keycap, primary, shift_legend, shifted};
    assert_eq!(keycap(Key::C), "C");
    assert_eq!(primary(Key::C), Action::Remove);
    assert_eq!(shifted(Key::C), Some(Action::Clear));
    assert_eq!(shift_legend(Key::C), Some("AC"));
    assert_eq!(HOLD_OFF_MS, 2000);
    // OFF is no SHIFT pair any more.
    assert!(
        calc_core::keys::SHIFT_PAIRS
            .iter()
            .all(|p| p.action != Action::Off)
    );
}
