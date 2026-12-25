//! Hostile-input cost bounds (PLI-13b): a short program must not do unbounded work inside one step.
//! Each case here was found by the embed timing sweep (docs/workstreams/WS-RT/history/2026-12-24-copies-count-as-steps.md):
//! the step budget ended them only after minutes, because one built-in call copied a whole collection and
//! counted as one step.
use calc_core::{Env, Gc, eval, print, read};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Evaluate `src` in a fresh environment whose cancel hook says stop after `polls` polls (`CANCEL_EVERY`
/// steps each). Returns the printed value or the error text, and the time it took.
fn run(src: &str, polls: u32) -> (Result<String, String>, Duration) {
    let env = Env::with_prelude();
    let n = Rc::new(Cell::new(0u32));
    let m = n.clone();
    env.set_hooks(
        Gc::new(move || {
            m.set(m.get() + 1);
            m.get() > polls
        }),
        Gc::new(|| {}),
    );
    let t = Instant::now();
    let r = read(src)
        .and_then(|f| eval(&f, &env))
        .map(|v| print(&v))
        .map_err(|e| e.to_string());
    (r, t.elapsed())
}

#[test]
fn reverse_of_a_long_collection_is_linear() {
    let (r, took) = run("(count (reverse (vec (range 100000))))", u32::MAX);
    assert_eq!(r.as_deref(), Ok("100000"));
    assert!(took < Duration::from_secs(10), "reverse of 100000 items took {took:?}");
}

#[test]
fn reverse_keeps_its_results() {
    let (r, _) = run("[(reverse [1 2 3]) (reverse nil) (reverse '(1 2)) (reverse \"abc\") (reverse {:a 1 :b 2}) (reverse (range 3))]", u32::MAX);
    assert_eq!(r.as_deref(), Ok("[(3 2 1) () (2 1) (\\c \\b \\a) ([:b 2] [:a 1]) (2 1 0)]"));
}

#[test]
fn a_loop_of_list_copies_ends_at_the_step_budget() {
    // `conj` on a list copies it: 60000 of them are 1.8 billion item copies. The copies count as steps, so
    // 1000 polls (256 000 steps) end the loop long before that.
    let (r, took) = run("(reduce conj () (range 60000))", 1000);
    assert_eq!(r, Err("eval error: cancelled".to_string()), "took {took:?}");
    assert!(took < Duration::from_secs(5), "took {took:?}");
}

#[test]
fn a_loop_of_set_copies_ends_at_the_step_budget() {
    // `distinct` hands each step its own copy of the seen set.
    let (r, took) = run("(count (distinct (range 3000000)))", 4000);
    assert_eq!(r, Err("eval error: cancelled".to_string()), "took {took:?}");
    assert!(took < Duration::from_secs(3), "took {took:?}");
}

#[test]
fn copies_are_charged_once_and_small_programs_stay_inside_the_device_cap() {
    // An app handler stops after 781 polls (200 000 steps). These ran in about 25 and 300 polls before
    // the charge and must still fit.
    let (r, _) = run("(count (reduce conj () (range 1800)))", 781);
    assert_eq!(r.as_deref(), Ok("1800"));
    let (r, _) = run("(count (distinct (range 2300)))", 781);
    assert_eq!(r.as_deref(), Ok("2300"));
}

#[test]
fn a_loop_of_whole_collection_copies_ends_at_the_step_budget() {
    // Each call copies a 100 000 item collection that the loop still holds.
    for src in [
        "(let [v (vec (range 100000))] (dotimes [i 1000000] (assoc v 0 i)))",
        "(let [v (vec (range 100000))] (dotimes [i 1000000] (pop v)))",
        "(let [v (vec (range 100000))] (dotimes [i 1000000] (subvec v 1)))",
        "(let [s (set (range 100000))] (dotimes [i 1000000] (disj s i)))",
        "(let [m (zipmap (range 100000) (range))] (dotimes [i 1000000] (dissoc m i)))",
        "(let [m (zipmap (range 100000) (range))] (dotimes [i 1000000] (assoc m -1 i)))",
    ] {
        let (r, took) = run(src, 4000);
        assert_eq!(r, Err("eval error: cancelled".to_string()), "{src} took {took:?}");
        assert!(took < Duration::from_secs(10), "{src} took {took:?}");
    }
}

#[test]
fn a_huge_repeat_count_in_key_notation_is_refused_not_allocated() {
    // `CW99999999999` was 13 bytes asking for 10^11 inputs (tens of GB: an abort). Found by the decoders fuzz target.
    assert!(calc_core::parse_notation("CW99999999999").is_err());
    assert!(calc_core::parse_notation("PRESS10001").is_err());
    assert_eq!(calc_core::parse_notation("CW250").map(|v| v.len()), Ok(250));
    assert_eq!(calc_core::parse_notation("CW10000").map(|v| v.len()), Ok(10_000));
}
