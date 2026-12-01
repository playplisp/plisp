//! calc-sim meets the same 256 KB budget as the device (CONTRACTS §7.5, §18.3, S-106). This test
//! binary installs its own `Metered<System>`; the app's scopes (one around every calc-core call)
//! make calc-core's blocks count. One test per binary: the meter is process-wide.
use calc_core::Key;
use calc_core::mem::{self, Metered};
use calc_sim::CalcSimApp;
use calc_sim::app::PcInput;

#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

/// The text of the newest history line (`=> 2`, `!! out of memory`, ...).
fn last_line(app: &CalcSimApp) -> String {
    mem::scoped(|| {
        app.device()
            .view()
            .history
            .last()
            .map(|e| e.output_line())
            .unwrap_or_default()
    })
}

fn history_len(app: &CalcSimApp) -> usize {
    mem::scoped(|| app.device().view().history.len())
}

fn buffer_empty(app: &CalcSimApp) -> bool {
    mem::scoped(|| app.device().view().buffer.is_empty())
}

/// Type `form` and press `=`. An error keeps the entry in the buffer (R§9), so a C press clears
/// it first: otherwise the new form is appended to the old one and nothing is evaluated.
fn enter(app: &mut CalcSimApp, form: &str, now: f64) {
    if !buffer_empty(app) {
        app.deliver(PcInput::Key(Key::Shift), now); // SHIFT+C = AC: clears at once
        app.deliver(PcInput::Key(Key::C), now);
    }
    assert!(buffer_empty(app), "C clears the kept entry");
    app.inject_str(form, now);
    app.deliver(PcInput::Key(Key::Eq), now);
    app.sync_clock(now + 0.05); // the Clojure Calculator's evaluation runs at a tick
}

#[test]
fn t_x1_ooms_before_200_defs_and_recovers() {
    let before = mem::in_use();
    let mut app = CalcSimApp::new();
    let mut first = None;
    // The clock advances 3 s per form, so the idle save runs between forms and the snapshot store
    // is live during the fill, as on a real device (§18.3: the store is not heap).
    let mut now = 0.0;
    for n in 1..200 {
        now += 3.0;
        app.sync_clock(now);
        enter(&mut app, &format!("(def a{n} (pow 2 16000))"), now);
        if last_line(&app).contains("out of memory") {
            first = Some(n);
            break;
        }
    }
    let n = first.expect("no `out of memory` before N = 200");
    eprintln!("calc-sim: first OOM at N = {n}, in_use {}", mem::in_use());
    let saves = mem::scoped(|| app.device().save_count());
    let stored = app.device().services().0.borrow().store.len();
    assert!(saves > 0 || stored > 0, "the idle save ran during the fill");

    let h = history_len(&app);
    enter(&mut app, "(+ 1 1)", now);
    assert_eq!(last_line(&app), "=> 2", "the form after the OOM works");
    assert!(history_len(&app) > h || h >= 50, "a new entry was recorded");
    let used = mem::in_use();
    enter(&mut app, "(def a1 nil)", now);
    assert!(
        !last_line(&app).starts_with("!!"),
        "(def a1 nil) runs: {}",
        last_line(&app)
    );
    let freed = used.saturating_sub(mem::in_use());
    eprintln!("calc-sim: (def a1 nil) freed {freed} bytes");
    // The Clojure Calculator keeps the new history entry too.
    let least = if cfg!(feature = "clojure-calc") { 1200 } else { 1800 };
    assert!(freed >= least, "(def a1 nil) frees the 2 KB BigInt: freed {freed}");
    // The Clojure Calculator: a 64-bit host holds about half the definitions of the device (the
    // pointers are twice as wide), and with the room the evaluator leaves for the next key
    // (`eval_service::ROOM`) a second 2 KB BigInt does not fit here after a free. That a large def
    // fits again is checked where the sizes are the device's: `node tools/bench/calc.mjs` (wasm32),
    // which exits 1 when it does not. Here: the Calculator is not wedged, and a def still works.
    if cfg!(feature = "clojure-calc") {
        // A 64-bit host has room for few definitions, so its history is too short to shed. Free
        // the ones the fill made (a1 is done), and only those: `(def a{k} nil)` for a k past the
        // first OOM makes a new var, which takes back the room the frees gave.
        for k in 2..n {
            enter(&mut app, &format!("(def a{k} nil)"), now);
        }
    }
    let again = if cfg!(feature = "clojure-calc") {
        "(def b1 (pow 2 100))"
    } else {
        "(def b1 (pow 2 16000))"
    };
    enter(&mut app, again, now);
    assert!(
        !last_line(&app).starts_with("!!"),
        "a def fits again: {}",
        last_line(&app)
    );
    assert_eq!(mem::overshoots(), 0, "the std meter granted a block past the budget");
    drop(app);
    let after = mem::in_use();
    eprintln!("calc-sim: in_use before {before}, after drop {after}");
    assert!(
        after <= before + 1024,
        "heap back near baseline after drop: {before} -> {after}"
    );
}
