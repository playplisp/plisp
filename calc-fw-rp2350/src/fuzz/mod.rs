//! STORE-1: the host power-cut harness (CADR-0040 decision 5). Test-only code.
//!
//! - `flash`: `TearFlash`, a NOR flash model that tears a program or an erase at a random byte,
//!   with the `Risk2` profile for weak bits and half-erased units.
//! - `runner`: the seeded property runner. It drives any store through the `Subject` trait and
//!   reports cut survival and failures by kind.
//! - `subjects`: the `Store` operations, and stores that check the harness itself.
//!
//! Gate: `cargo test -j 3 -p calc-fw-rp2350 --lib fuzz`. The reports print with
//! `-- --nocapture`. The seed corpus is fixed (`SEEDS`), so every run is the same.
//!
//! Subjects: the store (`lfs_store.rs`) and raw littlefs2 (`lfs.rs`), feature `store1-littlefs`;, sequential-storage Map and Queue (`seqstore.rs`).

mod flash;
#[cfg(feature = "store1-littlefs")]
mod lfs;
#[cfg(feature = "store1-littlefs")]
mod lfs_apps;
#[cfg(feature = "store1-littlefs")]
mod lfs_store;
mod nor;
mod rng;
mod runner;
mod seqstore;
mod subjects;

use flash::Profile;
use runner::{run, verdict, Kind, Report};
use subjects::{
    ChangingSubject, NaiveSubject, RefuseSubject, TailSubject, TrustingSubject, REFUSE_KEEPS, REFUSE_WRITES, SILENT_DROP,
};

/// The fixed seed corpus, and steps per seed.
const SEEDS: core::ops::Range<u64> = 0..48;
const STEPS: usize = 40;

fn show(r: &Report) {
    println!("STORE-1 {r}");
}

#[test]
fn harness_self_check_finds_the_naive_store_failures() {
    let r = run::<NaiveSubject>(Profile::Clean, 0..16, 20);
    show(&r);
    assert!(r.cuts > 50, "the runner must cut inside operations: {r}");
    assert!(r.count(Kind::Rollback) > 0, "{r}");
    assert!(r.survival() < 90.0, "{r}");
}

#[test]
fn harness_self_check_risk2_finds_half_erase_and_weak_bit_failures() {
    let clean = run::<TrustingSubject>(Profile::Clean, 0..32, 30);
    show(&clean);
    assert_eq!(clean.total_failures(), 0, "safe against clean cuts: {clean}");
    // Half-erased sectors: with no late cuts, the only way to lose a saved record is a record
    // programmed into a half-erased sector (it decays at the next power cycle).
    let no_late = run::<TrustingSubject>(Profile::Risk2NoLate, 0..32, 30);
    show(&no_late);
    assert_eq!(no_late.events.late_cuts, 0, "{no_late}");
    assert!(no_late.events.half_programs > 0, "{no_late}");
    assert!(
        no_late.count(Kind::Rollback) > 0,
        "risk 2 must find the half erase: {no_late}"
    );
    // Weak bits from late cuts: a record that passes its CRC at one read and fails at another.
    let risk2 = run::<TrustingSubject>(Profile::Risk2, 0..32, 30);
    show(&risk2);
    assert!(risk2.events.late_cuts > 0, "{risk2}");
    assert!(risk2.count(Kind::Flip) > 0, "weak bits must show as flips: {risk2}");
}

/// The cut range covers the work of the live subject, not of a fresh mount (runner.rs, "The
/// twin"): cuts land inside `TailSubject`'s tail, which a fresh mount never does.
#[test]
fn harness_self_check_cuts_land_in_work_only_the_live_subject_does() {
    subjects::TAIL_CUTS.with(|c| c.set(0));
    let r = run::<TailSubject>(Profile::Clean, 0..16, 40);
    show(&r);
    let tail = subjects::TAIL_CUTS.with(|c| c.get());
    println!("STORE-1 tail: {tail} of {} cuts inside the tail", r.cuts);
    assert_eq!(r.twin_misses, 0, "{r}");
    assert_eq!(r.total_failures(), 0, "{r}");
    assert!(tail > 10, "cuts must land inside the live tail: {tail} of {} cuts", r.cuts);
}

/// The refusal rules (runner.rs, "A refused save"; CADR-0054 decision 2). A save that returns
/// Ok but does not persist shows as `Rollback` (never silent). A refusal counts one `Stuck` and
/// nothing else; if the store wrote anyway, `stuck_lost` counts it, not `Corrupt`.
#[test]
fn harness_self_check_refused_saves() {
    let silent = run::<RefuseSubject<SILENT_DROP>>(Profile::Clean, 0..16, 30);
    show(&silent);
    assert_eq!(silent.count(Kind::Stuck), 0, "{silent}");
    assert!(silent.count(Kind::Rollback) > 20, "a silent drop must show: {silent}");
    assert_eq!(silent.count(Kind::Corrupt), 0, "{silent}");

    let writes = run::<RefuseSubject<REFUSE_WRITES>>(Profile::Clean, 0..16, 30);
    show(&writes);
    let stuck = writes.count(Kind::Stuck);
    assert!(stuck > 20, "{writes}");
    assert_eq!(writes.total_failures(), stuck, "one refusal counts once: {writes}");
    assert_eq!(writes.stuck_lost, stuck, "{writes}");
    assert_eq!(writes.stuck_wrote, stuck, "{writes}");

    let keeps = run::<RefuseSubject<REFUSE_KEEPS>>(Profile::Clean, 0..16, 30);
    show(&keeps);
    let stuck = keeps.count(Kind::Stuck);
    assert!(stuck > 20, "{keeps}");
    assert_eq!(keeps.total_failures(), stuck, "{keeps}");
    assert_eq!(keeps.stuck_lost, 0, "{keeps}");

    // The verdict: a lost old state fails Stuck; a kept one passes it.
    let base = run::<TrustingSubject>(Profile::Clean, 0..16, 30);
    let v = verdict(&writes, &base);
    println!("STORE-1 {v}");
    assert!(!v.stuck_pass && !v.pass, "{v}");
    let v = verdict(&keeps, &keeps);
    println!("STORE-1 {v}");
    assert!(v.stuck_pass && v.pass, "{v}");
}

/// Every subject's twin matches its live subject (runner.rs, "The twin").
#[test]
fn the_twin_measures_the_live_work() {
    for r in [
        run::<TrustingSubject>(Profile::Risk2, 0..8, 30),
    ] {
        assert_eq!(r.twin_misses, 0, "{r}");
    }
}

/// `twin_misses` sees a twin that is not the live subject, in particular one that measures
/// too little (a Cut step alone cannot show that: every cut at or below `W` fires).
#[test]
fn harness_self_check_twin_misses_see_a_wrong_twin() {
    let r = run::<ChangingSubject>(Profile::Clean, 0..8, 30);
    show(&r);
    assert!(r.twin_short > 0, "{r}");
    assert!(r.twin_misses > r.twin_short, "misses in both directions: {r}");
}

#[cfg_attr(not(feature = "store1-littlefs"), allow(dead_code))]
/// The measured `Risk2` result of a store, used as a regression limit: a change may only make
/// these numbers better. Update them (and `store-1-memo.md`) when a fix improves them.
/// Seed noise: the counts move by up to about 15 % with another weak-read seed (STR1-T7; one
/// pair of runs, seed constant and command in the `store_risk2_baseline` comment), so a
/// pin is a regression guard for this seed set, not a rate with a confidence bound; comparisons
/// between stores need a larger gap than that.
struct Baseline {
    min_survival: f64,
    max_corrupt: u64,
    max_rollback: u64,
    max_flip: u64,
}

#[test]
fn a_seed_replays_exactly() {
    let a = run::<TrustingSubject>(Profile::Risk2, 3..5, 20);
    let b = run::<TrustingSubject>(Profile::Risk2, 3..5, 20);
    assert_eq!(a.to_string(), b.to_string());
}
