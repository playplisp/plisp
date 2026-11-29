//! MS2 (docs/CONTRACTS.md §18.4, §18.5, §18.10; test matrix T-H11, T-X2, T-X3): the reader, the
//! printer, the editor's history and the snapshot save make no input-sized allocation behind
//! `mem`'s back, and a refusal is an error, a truncated print, a skipped save: never a panic.
//!
//! The refusals come from a test allocator that returns null for any block larger than a
//! per-thread limit (`§18.10`: the hook does not change the helpers; to make them refuse, the
//! test installs its own refusing allocator). It also tracks this thread's live and peak bytes,
//! for the save-peak measurement.
use calc_core::editor::{SAVE_IDLE_MS, Snapshot};
use calc_core::{
    Editor, Entry, Error, Input, Key, MemoryServices, Services, Value, mem, print, read,
};
use core::alloc::{GlobalAlloc, Layout};
use std::alloc::System;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

std::thread_local! {
    /// Blocks larger than this many bytes are refused on this thread.
    static LIMIT: Cell<usize> = const { Cell::new(usize::MAX) };
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

struct Refusing;

unsafe impl GlobalAlloc for Refusing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() > LIMIT.try_with(Cell::get).unwrap_or(usize::MAX) {
            return core::ptr::null_mut();
        }
        let _ = LIVE.try_with(|l| {
            l.set(l.get() + layout.size());
            let _ = PEAK.try_with(|p| p.set(p.get().max(l.get())));
        });
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _ = LIVE.try_with(|l| l.set(l.get().saturating_sub(layout.size())));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: mem::Metered<Refusing> = mem::Metered::new(Refusing);

/// Run `f` with every block over `limit` bytes refused on this thread.
fn refusing<R>(limit: usize, f: impl FnOnce() -> R) -> R {
    LIMIT.with(|l| l.set(limit));
    let r = f();
    LIMIT.with(|l| l.set(usize::MAX));
    r
}

/// The meter's state is process-global (§18.10): tests that touch it hold this.
static METER: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn meter_lock() -> std::sync::MutexGuard<'static, ()> {
    METER.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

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

fn type_and_eval(e: &mut Editor, form: &str) {
    for c in form.chars() {
        e.input(Input::Text(c));
    }
    e.press(Key::Eq);
}

fn last(e: &Editor) -> Entry {
    e.view().history.last().expect("an entry").clone()
}

// ---- reader --------------------------------------------------------------------------------

#[test]
fn reader_refusal_is_out_of_memory_not_a_panic() {
    let _g = meter_lock();
    // A list whose item vector must grow past the limit.
    let many = format!("(list {})", "1 ".repeat(200));
    assert!(read(&many).is_ok());
    assert_eq!(refusing(100, || read(&many)), Err(Error::OutOfMemory));
    // A long symbol: its `String` is reserved through `mem`.
    let long = "x".repeat(300);
    assert!(read(&long).is_ok());
    assert_eq!(refusing(128, || read(&long)), Err(Error::OutOfMemory));
    // An error message that would be long: refused, so OutOfMemory instead of the read error.
    // (`'a…` was the example before CLJ1-T2; it reads as a quote now, CONTRACTS §17.2.)
    let bad = format!("{}/", "a".repeat(300)); // `a#` is a symbol since CADR-0171
    assert!(matches!(read(&bad), Err(Error::Read(m)) if m.contains("invalid token")));
    assert_eq!(refusing(128, || read(&bad)), Err(Error::OutOfMemory));
    // A refused `@` form (its inner symbol) and a long decimal literal.
    let at = format!("@{}", "x".repeat(300));
    assert!(read(&at).is_ok());
    assert_eq!(refusing(128, || read(&at)), Err(Error::OutOfMemory));
    let digits = format!("{}.5", "7".repeat(300));
    assert!(read(&digits).is_ok());
    assert_eq!(refusing(128, || read(&digits)), Err(Error::OutOfMemory));
    // The reader does not read the low flag (§18.4): a forced flag changes nothing.
    mem::force_low(true);
    assert!(read("(+ 1 2)").is_ok());
    mem::force_low(false);
}

// ---- printer -------------------------------------------------------------------------------

#[test]
fn printer_refusal_prints_the_text_so_far_ending_in_dots() {
    let _g = meter_lock();
    let v = Value::vector((0..300).map(Value::Int).collect()).unwrap();
    let whole = print(&v);
    assert!(whole.ends_with("..."), "the 1024-char cap");
    let cut = refusing(64, || print(&v));
    assert!(cut.len() <= 64, "{cut:?}");
    assert!(cut.ends_with("..."), "{cut:?}");
    assert!(cut.starts_with("[0 1 2 3"), "{cut:?}");
    // The empty-handed case: even the first byte is refused, the print is empty, no panic.
    let nothing = refusing(0, || print(&v));
    assert!(nothing.is_empty() || nothing.ends_with("..."));
    // A value that fits prints as before.
    assert_eq!(print(&Value::Int(42)), "42");
    // The printer does not read the low flag.
    mem::force_low(true);
    assert_eq!(print(&Value::Int(7)), "7");
    mem::force_low(false);
}

// ---- editor history ------------------------------------------------------------------------

#[test]
fn history_room_refused_drops_the_oldest_and_still_records() {
    let _g = meter_lock();
    let svc = Shared::default();
    let mut e = svc.editor();
    for i in 0..32 {
        type_and_eval(&mut e, &format!("(+ {i} 1)"));
    }
    assert_eq!(e.view().history.len(), 32);
    let oldest = e.view().history[0].input.clone();
    for c in "(+ 40 2)".chars() {
        e.input(Input::Text(c));
    }
    // The history vector is full (32 of 32): one more slot needs a bigger block, which is refused.
    refusing(1000, || e.press(Key::Eq));
    let h = e.view().history;
    assert_eq!(h.len(), 32, "the oldest made room");
    assert_ne!(h[0].input, oldest);
    let l = h.last().unwrap();
    assert_eq!((l.input.as_str(), l.output.as_deref()), ("(+ 40 2)", Ok("42")));
    // The editor goes on.
    type_and_eval(&mut e, "(+ 1 2)");
    assert_eq!(last(&e).output, Ok("3".to_string()));
}

#[test]
fn t_x2_a_forced_low_flag_records_out_of_memory_and_the_next_eval_works() {
    let _g = meter_lock();
    let mut e = Editor::new();
    type_and_eval(&mut e, "(+ 1 2)");
    for c in "(+ 5 5)".chars() {
        e.input(Input::Text(c));
    }
    // The low flag turns an evaluation into `!! out of memory` (the evaluator reads it, MS1);
    // the editor itself does not. The failed entry is still recorded.
    mem::force_low(true);
    e.press(Key::Eq);
    mem::force_low(false);
    let n = e.view().history.len();
    assert_eq!(n, 2, "the entry is recorded");
    let l = last(&e);
    assert_eq!(l.input, "(+ 5 5)");
    assert_eq!(l.output, Err("out of memory".to_string()));
    // The next evaluation works (T-X2).
    e.press(Key::Shift);
    e.press(Key::C); // AC: the failed entry stays in the buffer (R§9)
    type_and_eval(&mut e, "(+ 1 2)");
    assert_eq!(last(&e).output, Ok("3".to_string()));
}

// ---- snapshot save (T-X3) --------------------------------------------------------------------

#[test]
fn a_save_at_a_full_heap_skips_stays_dirty_and_succeeds_after_memory_is_freed() {
    let _g = meter_lock();
    let svc = Shared::default();
    let mut e = svc.editor();
    for i in 0..12 {
        type_and_eval(&mut e, &format!("(+ {i} 100)"));
    }
    svc.advance(SAVE_IDLE_MS);
    // No room for the snapshot buffer: the save is skipped, nothing is written, no panic.
    refusing(64, || e.tick());
    assert_eq!(svc.saves(), 0, "skipped");
    refusing(64, || e.flush());
    assert_eq!(svc.saves(), 0, "still skipped");
    // Dirty: a tick right away does not retry (it backs off by SAVE_IDLE_MS) ...
    e.tick();
    assert_eq!(svc.saves(), 0, "retries after SAVE_IDLE_MS, not at once");
    // ... memory is freed: the next tick after the idle time saves.
    svc.advance(SAVE_IDLE_MS);
    e.tick();
    assert_eq!(svc.saves(), 1, "saved once memory is back");
    e.tick();
    assert_eq!(svc.saves(), 1, "clean again");
    // The saved snapshot loads, with the whole history, into a new editor.
    let bytes = svc.saved().expect("a snapshot");
    let snap = Snapshot::restore(&bytes).expect("it loads");
    assert_eq!(snap.history.len(), 12);
    let again = svc.editor();
    assert_eq!(again.view().history.len(), 12);
    assert_eq!(again.view().history[11].input, "(+ 11 100)");
}

#[test]
fn try_encode_refuses_instead_of_panicking_and_matches_encode() {
    let _g = meter_lock();
    let snap = Snapshot {
        ans: Some(Value::Int(3)),
        stars: [Some(Value::Int(3)), None, None],
        m: Some(Value::Int(9)),
        history: (0..20)
            .map(|i| Entry {
                input: format!("(+ {i}\t1)"),
                output: Ok(format!("{}", i + 1)),
                approx: false,
            })
            .collect(),
    };
    let ok = snap.try_encode().expect("room");
    assert_eq!(ok, snap.encode());
    assert!(Snapshot::restore(&ok).is_some());
    assert_eq!(refusing(64, || snap.try_encode()), Err(Error::OutOfMemory));
}

/// The peak heap of one save (these numbers feed RESERVE in MS9): live bytes of this thread above
/// the level before `flush`, at their highest during it. The `MemoryServices` copy of the bytes
/// (the service's own `to_vec`) is included: it is the same size as the snapshot.
#[test]
fn save_peak_is_about_two_snapshots() {
    let _g = meter_lock();
    let svc = Shared::default();
    let mut e = svc.editor();
    for i in 0..50 {
        let ones = "1 ".repeat(30);
        type_and_eval(&mut e, &format!("(+ {i} {ones})"));
    }
    svc.advance(SAVE_IDLE_MS);
    let base = LIVE.with(Cell::get);
    PEAK.with(|p| p.set(base));
    e.flush();
    let peak = PEAK.with(Cell::get) - base;
    let size = svc.saved().expect("saved").len();
    println!("save peak: {peak} bytes for a {size}-byte snapshot");
    // One reserved buffer plus the service's copy; the old encoder held lines + records +
    // the output + a clone of the history on top of that.
    assert!(peak <= 2 * size + 256, "peak {peak} for snapshot {size}");
}

// ---- meter-backed (real `check` / `headroom`, MS3) -------------------------------------------

/// Take all but `left` bytes of this entry's headroom (inside a `mem::scoped`).
fn hog(left: usize) -> Vec<u8> {
    vec![0u8; mem::headroom().saturating_sub(left)]
}

#[test]
fn a_save_with_too_little_headroom_skips_and_saves_when_the_room_is_back() {
    let _g = meter_lock();
    let svc = Shared::default();
    mem::scoped(|| {
        let mut e = svc.editor();
        for i in 0..12 {
            type_and_eval(&mut e, &format!("(+ {i} 100)"));
        }
        svc.advance(SAVE_IDLE_MS);
        // The snapshot is about 330 bytes: 3 copies + the 1024 slack need about 2 KB. This room
        // would pass the old two-copy rule (about 1.2 KB) but not the three-copy one.
        let h = hog(1500);
        assert!(mem::headroom() <= 1500 + 8, "{}", mem::headroom());
        e.tick();
        assert_eq!(svc.saves(), 0, "headroom is short: skipped, dirty");
        drop(h);
        svc.advance(SAVE_IDLE_MS);
        e.tick();
        assert_eq!(svc.saves(), 1, "saved once the room is back");
        assert!(Snapshot::restore(&svc.saved().unwrap()).is_some());
    });
}

#[test]
fn the_printer_asks_mem_before_a_bigint_display_temporary() {
    let _g = meter_lock();
    let big = num_bigint::BigInt::from(10).pow(4900u32);
    let v = Value::BigInt(big);
    let (full, cut) = mem::scoped(|| {
        let full = print(&v);
        let h = hog(100);
        let cut = print(&v);
        drop(h);
        (full, cut)
    });
    assert!(full.len() > 1000 && full.starts_with("1000"), "room: digits printed");
    assert!(cut.ends_with("...") && cut.len() < 20, "no room for the temporary: {cut:?}");
}

#[test]
fn the_encoder_asks_mem_before_a_bigint_display_temporary() {
    let _g = meter_lock();
    let snap = Snapshot {
        ans: Some(Value::BigInt(num_bigint::BigInt::from(10).pow(4000u32))),
        ..Snapshot::default()
    };
    mem::scoped(|| {
        assert!(snap.try_encode().is_ok(), "room");
        let h = hog(100);
        assert_eq!(snap.try_encode(), Err(Error::OutOfMemory), "no room for the temporary");
        drop(h);
    });
}

#[test]
fn a_refused_bind_does_not_arm_continue_from_answer() {
    let _g = meter_lock();
    let mut found = 0;
    // Sweep the headroom: somewhere the evaluation and the print fit but the bind's check
    // (the 4900-digit BigInt's limbs, about 2 KB) does not.
    let mut x = 5000;
    while x < 14_000 {
        mem::scoped(|| {
            let mut e = Editor::new();
            type_and_eval(&mut e, "(+ 1 1)");
            assert_eq!(e.view().ans, Some("2"));
            for c in "(pow 10 4900)".chars() {
                e.input(Input::Text(c));
            }
            let h = hog(x);
            e.press(Key::Eq);
            drop(h);
            let l = last(&e);
            // A bind refusal: the result is shown and recorded, but `ans` kept the old value.
            if l.output.is_ok() && e.view().ans == Some("2") {
                found += 1;
                e.press(Key::Shift);
                e.press(Key::C);
                e.press(Key::Add);
                assert!(
                    !e.view().buffer.contains("ans"),
                    "Continue must not use the old ans: {:?}",
                    e.view().buffer
                );
            }
        });
        x += 64;
    }
    // The refusal window is only a few bytes wide (the evaluation passes its own low-flag check
    // only with room to spare, which also leaves room for the bind), so a sweep may never land
    // in it: this is an invariant check ("whenever ans kept its old value, Continue is off"),
    // not a proof that the branch ran. Report it so a run shows which.
    eprintln!("bind refused in {found} of the swept headrooms");
}

// ---- snapshot bytes are unchanged by MS2 -------------------------------------------------------
//
// The expected texts are derived by reading the pre-MS2 encoder (cf60251): header, then the lines
// `ans *1 *2 *3 m` in that order (`*1 =ans` when `*1 == ans`), then the history records with
// `\\ \t \n \r` escaped, then `end`; over `SNAPSHOT_MAX` it drops `*3`, `*2`, `*1` in that order,
// then the oldest history entries, until it fits.

#[test]
fn snapshot_bytes_golden_small() {
    let snap = Snapshot {
        ans: Some(Value::Int(5)),
        stars: [Some(Value::Int(5)), Some(Value::Int(6)), Some(Value::Int(7))],
        m: Some(Value::Int(9)),
        history: vec![
            Entry {
                input: "(+ 1\t2)".into(),
                output: Ok("3".into()),
                approx: false,
            },
            Entry {
                input: "x\\y".into(),
                output: Err("bad\nz".into()),
                approx: true,
            },
        ],
    };
    let want = "calc-snapshot 1\nans i:5\n*1 =ans\n*2 i:6\n*3 i:7\nm i:9\n\
                h\tok\t0\t(+ 1\\t2)\t3\nh\terr\t1\tx\\\\y\tbad\\nz\nend\n";
    assert_eq!(String::from_utf8(snap.encode()).unwrap(), want);
}

#[test]
fn snapshot_bytes_golden_over_budget_drops_stars_then_oldest() {
    let a = "a".repeat(11_000);
    let e = |s: &str| Entry {
        input: format!("{a}{s}"),
        output: Ok("x".into()),
        approx: false,
    };
    // Three records of 11 011 bytes plus 50 of framing pass 32 768. `*3`, `*2`, `*1` go first
    // (still over), then the oldest record (about 22 050 fits).
    let snap = Snapshot {
        ans: Some(Value::Int(5)),
        stars: [Some(Value::Int(5)), Some(Value::Int(6)), Some(Value::Int(7))],
        m: None,
        history: vec![e("0"), e("1"), e("2")],
    };
    let want = format!(
        "calc-snapshot 1\nans i:5\nh\tok\t0\t{a}1\tx\nh\tok\t0\t{a}2\tx\nend\n"
    );
    let got = String::from_utf8(snap.encode()).unwrap();
    assert_eq!(got, want);
    assert!(got.len() <= calc_core::editor::SNAPSHOT_MAX);
}
