//! The seeded property runner (CADR-0040 decision 5). One runner drives every store.
//!
//! A run is one seed: a fresh flash, then `steps` operations from the subject's generator. Each
//! step does one of three things:
//!
//! - **Cut** (half the steps): a twin of the live subject measures the operation's work `W`;
//!   then the live operation runs with the power cut at a random unit in `0..=W`. A cut at `W`
//!   comes after the last unit, so the operation finishes: that step is a reboot.
//! - **Reboot** (a tenth): the operation runs to the end, then the power cycles.
//! - **Plain** (the rest): the operation runs, with no reboot.
//!
//! **The twin** (how `W` is measured). The live subject keeps state in RAM between calls (the
//! journal's `next` and `erased_to`, `Store`'s prefs), so a fresh mount of a copy of the flash
//! can do less work, or more, than the live subject. Then cuts never land in the live
//! operation's extra tail. So the runner keeps, for the live subject, the flash as it was when
//! the subject was mounted (a clone, its random state included) and every call made since
//! (`apply` and `observe`, in order). To measure `W` it mounts that clone, replays the calls,
//! and runs the operation with no cut armed. A subject is a function of its flash and its calls,
//! and the clone's random state is the live flash's, so the twin is the live subject: the same
//! RAM state, the same reads, the same work. The subject implements nothing for this. One
//! exception: the run's first mount is on a blank part, and the clone is taken just after that
//! mount (a subject that formats a blank part must not format again in the twin); mounting a
//! blank part reads no weak bits, so that clone gives the same subject. The twin runs on every
//! step, not only on Cut steps: a Cut step cannot show a twin that measures too little (every
//! cut at `k <= W` fires), so each step that is not cut compares the live work with `W`, in
//! both directions. `Report::twin_misses` counts the steps where they differ (a subject that is
//! not deterministic, or a twin that is not the live subject); it must be 0. The twin works on
//! clones only, so it does not move the live flash, its random streams, or the cut decisions.
//!
//! After every power cycle the subject is mounted again and checked: it reads twice, the power
//! cycles once more (so half-erased bytes decay), it mounts and reads twice again. The rule:
//!
//! - an operation that returned `Ok` must be visible (the new state);
//! - an operation that was cut may leave the old state or the new state;
//! - all four reads must agree, and no read may fail (`Subject::observe_failed`).
//!
//! The **history** is the initial state plus the new state of every operation that returned
//! `Ok`, was cut, or was refused with the power on (each of them may have written its new state,
//! so it can appear later).
//!
//! **A refused save** (CADR-0054 decision 2). An operation that returns not-ok with the power on
//! is a refusal: it counts one `Stuck`, on any kind of step. In this harness `apply` returning
//! false *is* the report to the caller, so a refusal is never silent: a store that refuses
//! without saying so returns `Ok` and does not persist, and the next read shows the old state
//! where the new one must be (`Rollback`), or some other state (`Corrupt`). Then the runner
//! checks that the old state stays readable and unchanged: it reads once with the power on, then
//! does the power-cycle check below (four more reads, two power cycles), whatever the step's
//! kind. Every one of the five reads must return the state before the operation and none may
//! fail. If any does not, the runner counts one `Report::stuck_lost` (and, if a read returned
//! the refused operation's new state, one `Report::stuck_wrote`: the store wrote and still said
//! no). **One refusal counts once:** those reads are not counted again as `Flip`, `Rollback` or
//! `Corrupt`; `stuck_lost` is a separate counter, not a `Kind`, and not in `total_failures`. A
//! `Stuck` passes CADR-0054 only while `stuck_lost` is 0 (`verdict`). The run goes on from the
//! newest read that did not fail (else the old state).
//!
//! **The cost of that check.** Its two power cycles and two mounts happen on a Plain step too,
//! and a power cycle turns bits programmed into half-erased bytes into weak bits (flash.rs). So a
//! store that refuses goes on from a different flash than one that does not, and the steps after
//! a refusal are not comparable between two stores. `Report::refusal_cycles` counts these power
//! cycles (2 per refusal; Display shows it when it is not 0); `reboots` counts only the Reboot
//! steps and the uncut Cut steps, a refused one included.
//!
//! Anything else is a failure, of one of these kinds:
//!
//! | Kind       | Meaning |
//! |------------|---------|
//! | `Corrupt`  | the store returns a state that is not in the history, or a read fails with the power on: the store returns an error, or data it cannot decode (`Subject::observe_failed`) |
//! | `Rollback` | the store returns a state from the history that is not allowed now: an older saved state, or the state of an operation that was cut earlier. Saved data, or an edit the store once showed, is lost |
//! | `Flip`     | two reads of the same flash disagree (a failed read and a good one disagree too) |
//! | `Stuck`    | an operation fails with the power on (a refused save; see above) |
//!
//! After a failure the run goes on from what the store now returns, so one run can count
//! several failures. A failed read returns no state (its state is a placeholder), so it counts
//! one `Corrupt` and the run goes on from the expected state: after a Plain step, the state
//! before the read; after a power cycle, the newest of the four reads that did not fail, or, if
//! all four failed, the new state of an operation that returned `Ok` (else the old state). So
//! one fault is not counted again at the next step.

use super::flash::{Events, Profile, TearFlash};
use super::rng::Rng;
use std::collections::BTreeMap;
use std::fmt;

/// A store under test.
pub trait Subject: Sized {
    type Op: Clone + fmt::Debug;
    type State: Clone + PartialEq + fmt::Debug;
    const NAME: &'static str;
    /// Flash size and erase unit for this store.
    const FLASH_BYTES: usize;
    const ERASE_BYTES: usize;
    fn initial() -> Self::State;
    /// A random operation. `step` makes payloads distinct.
    fn gen_op(rng: &mut Rng, step: usize) -> Self::Op;
    fn next_state(prev: &Self::State, op: &Self::Op) -> Self::State;
    /// Boot on this flash.
    fn mount(flash: TearFlash) -> Self;
    fn apply(&mut self, op: &Self::Op) -> bool;
    fn observe(&mut self) -> Self::State;
    /// True if the last `observe` could not read a state with the power on: the store returned
    /// an error, or data it cannot decode. `observe` then returns any state (for example the
    /// initial one), and the runner counts `Corrupt` whatever that state is. The runner calls
    /// this once after every `observe`. To use it, a subject keeps a `bool`, clears it at the
    /// start of each `observe` and sets it on such an error. The default never fails.
    fn observe_failed(&mut self) -> bool {
        false
    }
    fn flash(&mut self) -> &mut TearFlash;
    fn unmount(self) -> TearFlash;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Corrupt,
    Rollback,
    Flip,
    Stuck,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub name: &'static str,
    pub profile: Profile,
    pub runs: u64,
    pub steps: u64,
    /// Steps where the cut happened inside the operation.
    pub cuts: u64,
    pub reboots: u64,
    pub failures: BTreeMap<Kind, u64>,
    /// The first (seed, step) of each kind, to replay it.
    pub first: BTreeMap<Kind, (u64, usize)>,
    /// Erase units and programmed bytes per operation, over every operation that finished.
    pub erases: u64,
    pub programmed: u64,
    pub finished_ops: u64,
    /// What the cuts did to the flash, summed over the runs.
    pub events: Events,
    /// Steps where the live operation was not cut and did more or less work than the twin
    /// measured (see the module comment). Must be 0.
    pub twin_misses: u64,
    /// The part of `twin_misses` where the live operation did more work than the twin
    /// measured: cuts could not have reached that tail.
    pub twin_short: u64,
    /// Refusals (`Stuck`) after which the old state was not kept: a read in the refusal check
    /// returned another state, or failed (module comment, "A refused save"). Not a `Kind`, and
    /// not in `total_failures`. CADR-0054 requires 0.
    pub stuck_lost: u64,
    /// The part of `stuck_lost` where a read returned the refused operation's new state.
    pub stuck_wrote: u64,
    /// The first (seed, step) of a `stuck_lost`.
    pub first_stuck_lost: Option<(u64, usize)>,
    /// Power cycles done by the refusal check, 2 per refusal (module comment, "The cost of that
    /// check"). Not in `reboots`.
    pub refusal_cycles: u64,
    /// Failures found right after a cut (they lower `survival`).
    cut_failures: u64,
}

impl Report {
    pub fn count(&self, k: Kind) -> u64 {
        self.failures.get(&k).copied().unwrap_or(0)
    }

    pub fn total_failures(&self) -> u64 {
        self.failures.values().sum()
    }

    /// `n` per 100 cuts (0 if there were no cuts).
    pub fn per_100_cuts(&self, n: u64) -> f64 {
        if self.cuts == 0 {
            0.0
        } else {
            100.0 * n as f64 / self.cuts as f64
        }
    }

    /// Cuts after which the store came back with the old or the new state, in percent.
    pub fn survival(&self) -> f64 {
        if self.cuts == 0 {
            return 100.0;
        }
        let bad = self.cut_failures;
        100.0 * (self.cuts - bad.min(self.cuts)) as f64 / self.cuts as f64
    }

    fn fail(&mut self, k: Kind, seed: u64, step: usize, after_cut: bool) {
        *self.failures.entry(k).or_insert(0) += 1;
        self.first.entry(k).or_insert((seed, step));
        if after_cut {
            self.cut_failures += 1;
        }
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {:?}: {} runs, {} steps, {} cuts, {} reboots, cut survival {:.2}%, failures {}",
            self.name,
            self.profile,
            self.runs,
            self.steps,
            self.cuts,
            self.reboots,
            self.survival(),
            self.total_failures(),
        )?;
        for (k, n) in &self.failures {
            let (seed, step) = self.first[k];
            write!(f, "; {k:?} {n} (first: seed {seed} step {step})")?;
        }
        if self.count(Kind::Stuck) > 0 || self.stuck_lost > 0 {
            write!(
                f,
                "; StuckLost {} ({} showed the refused state)",
                self.stuck_lost, self.stuck_wrote
            )?;
            if let Some((seed, step)) = self.first_stuck_lost {
                write!(f, " (first: seed {seed} step {step})")?;
            }
        }
        if self.refusal_cycles > 0 {
            write!(f, "; {} power cycles after refusals", self.refusal_cycles)?;
        }
        let e = &self.events;
        write!(
            f,
            "; flash: {} torn programs ({} with weak bits from the cut byte, {} late cuts), \
             {} torn erases ({} half erased), {} bytes programmed into half-erased cells",
            e.torn_programs,
            e.weak_cuts,
            e.late_cuts,
            e.torn_erases,
            e.half_erases,
            e.half_programs
        )?;
        if self.finished_ops > 0 {
            write!(
                f,
                "; per op: {:.2} erases, {:.0} bytes programmed",
                self.erases as f64 / self.finished_ops as f64,
                self.programmed as f64 / self.finished_ops as f64
            )?;
        }
        if self.twin_misses > 0 {
            write!(
                f,
                "; TWIN MISSES {} ({} short)",
                self.twin_misses, self.twin_short
            )?;
        }
        Ok(())
    }
}

impl Report {
    fn new(name: &'static str, profile: Profile) -> Self {
        Report {
            name,
            profile,
            runs: 0,
            steps: 0,
            cuts: 0,
            reboots: 0,
            failures: BTreeMap::new(),
            first: BTreeMap::new(),
            erases: 0,
            programmed: 0,
            finished_ops: 0,
            events: Events::default(),
            twin_misses: 0,
            twin_short: 0,
            stuck_lost: 0,
            stuck_wrote: 0,
            first_stuck_lost: None,
            refusal_cycles: 0,
            cut_failures: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Cut,
    Reboot,
    Plain,
}

/// Run `seeds` with `steps` operations each.
pub fn run<S: Subject>(profile: Profile, seeds: core::ops::Range<u64>, steps: usize) -> Report {
    let mut report = Report::new(S::NAME, profile);
    for seed in seeds {
        run_one::<S>(&mut report, profile, seed, steps);
    }
    report
}

/// A call on the live subject since its mount, for the twin to replay.
enum Call<Op> {
    Apply(Op),
    Observe,
}

/// The live subject, with what the twin needs: the flash as it was at the mount, and the calls
/// made since.
struct Live<S: Subject> {
    sub: S,
    mounted: TearFlash,
    calls: Vec<Call<S::Op>>,
}

impl<S: Subject> Live<S> {
    /// Mount on `flash`; the twin starts from a clone of `flash` as it is now.
    fn mount(flash: TearFlash) -> Self {
        let mounted = flash.clone();
        Live {
            sub: S::mount(flash),
            mounted,
            calls: Vec::new(),
        }
    }

    fn apply(&mut self, op: &S::Op) -> bool {
        self.calls.push(Call::Apply(op.clone()));
        self.sub.apply(op)
    }

    /// One read: the state, and whether the read failed (`Subject::observe_failed`).
    fn observe(&mut self) -> (S::State, bool) {
        self.calls.push(Call::Observe);
        read(&mut self.sub)
    }

    /// The work `op` does on the live subject, measured on its twin (module comment).
    fn twin_work(&self, op: &S::Op) -> u64 {
        let mut twin = S::mount(self.mounted.clone());
        for c in &self.calls {
            match c {
                Call::Apply(o) => {
                    twin.apply(o);
                }
                Call::Observe => {
                    read(&mut twin);
                }
            }
        }
        twin.flash().reset_counters();
        twin.apply(op);
        twin.flash().work
    }
}

fn read<S: Subject>(s: &mut S) -> (S::State, bool) {
    let st = s.observe();
    (st, s.observe_failed())
}

fn run_one<S: Subject>(report: &mut Report, profile: Profile, seed: u64, steps: usize) {
    report.runs += 1;
    let mut rng = Rng::new(seed);
    let flash = TearFlash::new(
        S::FLASH_BYTES,
        S::ERASE_BYTES,
        profile,
        seed ^ 0xF1A5_F1A5_F1A5_F1A5,
    );
    // The first mount: the twin's clone is taken after it (module comment).
    let mut sub = S::mount(flash);
    let mounted = sub.flash().clone();
    let mut live = Live::<S> {
        sub,
        mounted,
        calls: Vec::new(),
    };
    let mut history: Vec<S::State> = vec![S::initial()];
    let mut cur = S::initial();
    for step in 0..steps {
        report.steps += 1;
        let op = S::gen_op(&mut rng, step);
        let next = S::next_state(&cur, &op);
        let kind = match rng.below(10) {
            0..=4 => Step::Cut,
            5 => Step::Reboot,
            _ => Step::Plain,
        };
        // The twin runs on every step, so a step that is not cut checks it (module comment).
        // It works on clones only: the live flash, its random streams and `rng` do not move.
        let w = live.twin_work(&op);
        if kind == Step::Cut {
            live.sub.flash().arm(rng.below(w + 1));
        }
        live.sub.flash().reset_counters();
        let ok = live.apply(&op);
        let cut = live.sub.flash().is_dead();
        if !cut && live.sub.flash().work != w {
            report.twin_misses += 1;
            if live.sub.flash().work > w {
                report.twin_short += 1;
            }
        }
        if ok {
            report.finished_ops += 1;
            report.erases += live.sub.flash().erases;
            report.programmed += live.sub.flash().programmed;
        }
        if !ok && !cut {
            // A refusal: one `Stuck`, then the old-state check (module comment, "A refused
            // save"). It may have written, so its new state enters the history.
            report.fail(Kind::Stuck, seed, step, false);
            if kind != Step::Plain {
                report.reboots += 1;
            }
            if !history.contains(&next) {
                history.push(next.clone());
            }
            report.refusal_cycles += 2;
            let (l, got) = check_refusal::<S>(report, live, &cur, &next, seed, step);
            live = l;
            cur = got;
            continue;
        }
        if kind == Step::Plain && !cut {
            // `ok` is true here: a refusal took the branch above.
            history.push(next.clone());
            cur = next;
            let (got, failed) = live.observe();
            if failed {
                // `got` is a placeholder: the expected state stays `cur` (module comment).
                report.fail(Kind::Corrupt, seed, step, false);
            } else if got != cur {
                classify(report, &history, &got, seed, step, false);
                cur = got;
            }
            continue;
        }
        if cut {
            report.cuts += 1;
        } else {
            report.reboots += 1;
        }
        let allowed: Vec<S::State> = if ok {
            vec![next.clone()]
        } else {
            vec![cur.clone(), next.clone()]
        };
        // A cut operation may have written its new state, so it can appear later: it enters
        // the history (module comment).
        if (ok || cut) && !history.contains(&next) {
            history.push(next.clone());
        }
        let (l, got) = reboot_and_check::<S>(report, live, &allowed, &history, seed, step, cut);
        live = l;
        cur = got;
    }
    report.events += live.sub.flash().events;
}

/// Power cycle, mount, read twice, power cycle, mount and read twice. Returns the subject that
/// goes on (the last mount) and the four reads, appended to `reads`.
fn power_cycle_reads<S: Subject>(
    live: Live<S>,
    reads: &mut Vec<(S::State, bool)>,
) -> Live<S> {
    let mut flash = live.sub.unmount();
    flash.power_cycle();
    let mut s = S::mount(flash);
    reads.push(read(&mut s));
    reads.push(read(&mut s));
    let mut flash = s.unmount();
    flash.power_cycle();
    // The subject that goes on is this mount, so the twin starts here.
    let mut l = Live::<S>::mount(flash);
    reads.push(l.observe());
    reads.push(l.observe());
    l
}

/// After a refusal with the power on: the old state must stay readable and unchanged, at once
/// and after power cycles (module comment, "A refused save").
fn check_refusal<S: Subject>(
    report: &mut Report,
    mut live: Live<S>,
    old: &S::State,
    new: &S::State,
    seed: u64,
    step: usize,
) -> (Live<S>, S::State) {
    let mut reads = vec![live.observe()];
    let l = power_cycle_reads(live, &mut reads);
    if reads.iter().any(|(st, failed)| *failed || st != old) {
        report.stuck_lost += 1;
        report.first_stuck_lost.get_or_insert((seed, step));
        if reads.iter().any(|(st, failed)| !failed && st == new) {
            report.stuck_wrote += 1;
        }
    }
    let next = match reads.iter().rev().find(|(_, failed)| !failed) {
        Some((st, _)) => st.clone(),
        None => old.clone(),
    };
    (l, next)
}

fn reboot_and_check<S: Subject>(
    report: &mut Report,
    live: Live<S>,
    allowed: &[S::State],
    history: &[S::State],
    seed: u64,
    step: usize,
    after_cut: bool,
) -> (Live<S>, S::State) {
    let mut reads = Vec::new();
    let l = power_cycle_reads(live, &mut reads);
    let (last, failed) = reads.last().unwrap().clone();
    if reads.windows(2).any(|w| w[0] != w[1]) {
        report.fail(Kind::Flip, seed, step, after_cut);
    } else if failed {
        report.fail(Kind::Corrupt, seed, step, after_cut);
    } else if !allowed.contains(&last) {
        classify(report, history, &last, seed, step, after_cut);
    }
    // Go on from the newest read that did not fail; if all failed, from the expected state.
    let next = match reads.iter().rev().find(|(_, failed)| !failed) {
        Some((st, _)) => st.clone(),
        None => allowed[0].clone(),
    };
    (l, next)
}

fn classify<St: PartialEq>(
    report: &mut Report,
    history: &[St],
    got: &St,
    seed: u64,
    step: usize,
    after_cut: bool,
) {
    let k = if history.contains(got) {
        Kind::Rollback
    } else {
        Kind::Corrupt
    };
    report.fail(k, seed, step, after_cut);
}

/// One row of a `Verdict`: a rate per 100 cuts in the candidate and in the baseline.
#[derive(Debug, Clone, Copy)]
pub struct KindVerdict {
    pub candidate: f64,
    pub baseline: f64,
    /// The candidate is no worse: `candidate <= baseline`.
    pub pass: bool,
}

impl KindVerdict {
    fn new(candidate: f64, baseline: f64) -> Self {
        KindVerdict {
            candidate,
            baseline,
            pass: candidate <= baseline,
        }
    }
}

/// The CADR-0054 decision 1 and 2 judgement of a candidate store against a baseline (today's
/// `Store`), from two reports of the same corpus and profile (`verdict`).
#[derive(Debug, Clone)]
pub struct Verdict {
    pub candidate: &'static str,
    pub baseline: &'static str,
    pub profile: Profile,
    pub flip: KindVerdict,
    pub rollback: KindVerdict,
    pub corrupt: KindVerdict,
    /// All failures, `Stuck` included (`Report::total_failures`).
    pub total: KindVerdict,
    /// The candidate's `Stuck` per 100 cuts, its count and its `stuck_lost`.
    pub stuck: f64,
    pub stuck_count: u64,
    pub stuck_lost: u64,
    /// `Stuck` is allowed: there is none, or none lost the old state. Every `Stuck` is
    /// reported by construction (it is `apply` returning false).
    pub stuck_pass: bool,
    /// Every row passes.
    pub pass: bool,
}

/// Compare `candidate` with `baseline` per failure kind, per 100 cuts (CADR-0054 decision 1):
/// Flip, Rollback and Corrupt each no worse, and the total (Stuck included) no worse. Stuck is
/// allowed only when `stuck_lost` is 0 (decision 2). Both reports must come from the same
/// profile (and should come from the same seeds and steps).
pub fn verdict(candidate: &Report, baseline: &Report) -> Verdict {
    assert_eq!(candidate.profile, baseline.profile, "compare the same profile");
    let rate = |k: Kind| baseline.per_100_cuts(baseline.count(k));
    let total = baseline.per_100_cuts(baseline.total_failures());
    let rates = [rate(Kind::Flip), rate(Kind::Rollback), rate(Kind::Corrupt), total];
    verdict_rates(candidate, baseline.name, rates)
}

/// `verdict` against measured rates: Flip, Rollback, Corrupt and the total, per 100 cuts.
pub fn verdict_rates(candidate: &Report, name: &'static str, base: [f64; 4]) -> Verdict {
    let row = |k: Kind, b: f64| KindVerdict::new(candidate.per_100_cuts(candidate.count(k)), b);
    let flip = row(Kind::Flip, base[0]);
    let rollback = row(Kind::Rollback, base[1]);
    let corrupt = row(Kind::Corrupt, base[2]);
    let total = KindVerdict::new(candidate.per_100_cuts(candidate.total_failures()), base[3]);
    let stuck_count = candidate.count(Kind::Stuck);
    let stuck_pass = stuck_count == 0 || candidate.stuck_lost == 0;
    Verdict {
        candidate: candidate.name,
        baseline: name,
        profile: candidate.profile,
        flip,
        rollback,
        corrupt,
        total,
        stuck: candidate.per_100_cuts(stuck_count),
        stuck_count,
        stuck_lost: candidate.stuck_lost,
        stuck_pass,
        pass: flip.pass && rollback.pass && corrupt.pass && total.pass && stuck_pass,
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pf = |p: bool| if p { "pass" } else { "FAIL" };
        write!(
            f,
            "CADR-0054 verdict {} vs {} {:?}: {}; per 100 cuts (candidate / baseline):",
            self.candidate,
            self.baseline,
            self.profile,
            if self.pass { "PASS" } else { "FAIL" }
        )?;
        for (name, k) in [
            ("Flip", &self.flip),
            ("Rollback", &self.rollback),
            ("Corrupt", &self.corrupt),
            ("Total", &self.total),
        ] {
            write!(
                f,
                " {name} {:.2} / {:.2} {};",
                k.candidate,
                k.baseline,
                pf(k.pass)
            )?;
        }
        write!(
            f,
            " Stuck {:.2} ({} refused, {} lost the old state) {}",
            self.stuck,
            self.stuck_count,
            self.stuck_lost,
            pf(self.stuck_pass)
        )
    }
}
