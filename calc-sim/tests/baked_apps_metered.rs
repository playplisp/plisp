//! Every baked Clojure app loads and starts under the 256 KB meter, as on the site and the device.
//! The lib tests run with no meter, so an app that runs out of memory at load passes them. On
//! 2026-11-22 every app that uses plisp.game failed this on `main` (before and after PR #99):
//! the site showed `file 1: read error: OutOfMemory` for Deep dive. CADR-0087 (boxed number
//! forms, only the library code an app reaches) made them fit; `TOO_BIG` names the ones that
//! still do not on a 64-bit host, which overstates the cost (the device and wasm32 have 32-bit
//! pointers). Run with `-- --nocapture` to see each app's peak. One test per binary: the meter
//! is process-wide.
use calc_core::MemoryServices;
use calc_core::app::App;
use calc_core::mem::{self, Metered};
use calc_core::view::{AppView, DrawCmd};

#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

/// Apps that still run out of memory under the 64-bit meter (each has its own follow-up). A
/// listed app that starts to fit fails the test too, so the list only shrinks.
/// Plot left it on 2026-11-27 (WS-AP-5: 150 KB peak here, from 221 KB).
const TOO_BIG: &[&str] = &[
    // Beam (SCR1-T9, 200 x 120): 169 KB live after launch and a 220 KB peak under this 64-bit meter, so it runs out at
    // `draw-plot` (its three diagrams). It is deterministic here (same numbers every run) and the app runs on the real
    // board, where pointers are 32 bits (the frankenp'lisp demo, 2026-12-22). Follow-up for WS-AP: trim Beam (its code
    // alone is most of the live heap); the entry leaves when it fits.
    "plisp/beam",
];


#[test]
fn every_baked_app_loads_under_the_meter() {
    use calc_sim::builtin_apps::*;
    let apps: [(&str, &'static calc_core::clojure_app::AppSource); 17] = [
        ("plisp/snake", &SNAKE),
        ("plisp/paddle", &PADDLE),
        ("plisp/snake-mini", &MINI_SNAKE),
        ("plisp/flap", &FLAP),
        ("plisp/runner", &RUNNER),
        ("plisp/flameball", &FLAMEBALL),
        ("plisp/deepdive", &DEEPDIVE),
        ("plisp/slipstream", &SLIPSTREAM),
        ("plisp/rps", &RPS),
        ("plisp/tally", &TALLY),
        ("plisp/timer", &TIMER),
        ("plisp/converter", &CONVERTER),
        ("plisp/bits", &BITS),
        ("plisp/resistor", &RESISTOR),
        ("plisp/plot", &PLOT),
        ("plisp/steps", &STEPS),
        ("plisp/beam", &BEAM),
    ];
    // What code costs on the heap: one namespace, one small defn, one small def.
    let n = mem::scoped(|| {
        let env = calc_core::Env::with_prelude();
        let b = mem::in_use();
        let _ = calc_core::eval(&calc_core::read("(ns a.b)").unwrap(), &env);
        let c = mem::in_use() - b;
        let _ = calc_core::eval(&calc_core::read("(defn f [x] (+ x 1))").unwrap(), &env);
        let d = mem::in_use() - b - c;
        let _ = calc_core::eval(&calc_core::read("(def m {:a 1 :b 2})").unwrap(), &env);
        (c, d, mem::in_use() - b - c - d)
    });
    eprintln!(
        "bytes: one ns {}, one small defn {}, one small def {}",
        n.0, n.1, n.2
    );
    let mut failed = Vec::new();
    for (id, src) in apps {
        let (live, peak, error) = mem::scoped(|| {
            mem::reset_peak();
            let base = mem::in_use();
            let mut svc = MemoryServices::default();
            let mut app = calc_core::clojure_app::ClojureApp::new(src);
            app.on_resume(&mut svc);
            let live = mem::in_use().saturating_sub(base);
            app.on_wheel(calc_core::wheel::Wheel::Click, calc_core::wheel::Side::Right, &mut svc);
            for _ in 0..40 {
                svc.tick(50);
                app.tick(&mut svc);
            }
            let error = match app.view() {
                AppView::Draw(cmds) => cmds
                    .iter()
                    .any(|c| matches!(c, DrawCmd::Text { text, .. } if text == "APP ERROR"))
                    .then(|| app.error_text().to_string()),
                _ => Some("not a draw list".to_string()),
            };
            (live, mem::peak().saturating_sub(base), error)
        });
        eprintln!("{id}: live after launch {live} B, peak {peak} B, error {error:?}");
        match (error, TOO_BIG.contains(&id)) {
            (Some(e), false) => failed.push(format!("{id}: {e}")),
            (None, true) => failed.push(format!("{id} fits now: remove it from TOO_BIG")),
            _ => {}
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
