//! Only an app handler call records the error trace (for `place`). A failed closure at the REPL, in a script
//! or in `rep` is not pinned, with what it captured, however a host re-arms and reads next (CADR-0334).
//! Own file: it needs the metered allocator.
use calc_core::mem::{self, Metered};
use calc_core::vm::{ALL, MODE};
use calc_core::eval_service::Evaluator;
use calc_core::value::Gc;
use calc_core::{Env, eval, print, read, rep};
use std::sync::atomic::Ordering::Relaxed;

#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

/// `((mk))` fails in the VM (the inner `fn` is a site of `mk`) and the closure captures 400 ints.
const MK: &str = "(defn mk [] (let [v (vec (range 400))] (fn [] (do (count v) (/ 1 0)))))";
const FAIL: &str = "((mk))";

/// Heap in use after the failed call, less the heap before it: a pinned capture would add its 400 ints.
fn pinned_by(first: impl Fn(&str, &Env) -> String, env: &Env) -> usize {
    first(MK, env);
    first("(mk)", env); // compiles `mk` without failing: nothing is in the trace before the failure below
    mem::rearm();
    let before = mem::in_use();
    let r = first(FAIL, env);
    assert!(r.starts_with("!! "), "{r}");
    mem::in_use().saturating_sub(before)
}

// One test: the metered allocator is process-wide, so parallel tests would count each other's heap.
#[test]
fn failed_repl_closures_are_not_pinned_at_any_entry_point() {
    MODE.store(ALL, Relaxed);
    mem::scoped(|| {
        // eval
        let env = Env::with_prelude();
        env.compile_user_code();
        let by_eval = pinned_by(
            |s, env| match read(s).and_then(|f| eval(&f, env)) {
                Ok(v) => print(&v),
                Err(e) => format!("!! {e}"),
            },
            &env,
        );
        // rep (the editor, the host and the firmware)
        let env = Env::with_prelude();
        env.compile_user_code();
        let by_rep = pinned_by(|s, env| rep(s, env).unwrap_or_else(|e| format!("!! {e}")), &env);
        assert!(by_eval < 2000 && by_rep < 2000, "a failed closure stays pinned: eval {by_eval} B, rep {by_rep} B");
        // the evaluator (the calculator's REPL)

        let mut e = Evaluator::new(Gc::new(|| false), Gc::new(|| {}));
        e.run(MK, false, 0);
        e.run("(mk)", false, 0);
        mem::rearm();
        let before = mem::in_use();
        e.run(FAIL, false, 0);
        let after = mem::in_use().saturating_sub(before);
        assert!(after < 2000, "a failed closure stays pinned: {after} B");
    });
}
