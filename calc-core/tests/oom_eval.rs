//! MS1 (docs/CONTRACTS.md §18.4, §18.5, §18.10): the evaluator under a low heap. A forced `low()`
//! turns into `OutOfMemory` on the next step, nothing is stored after the flag, a refused
//! reservation is an error and not an abort, and dropping a long chain allocates nothing.
//!
//! The test allocator counts per thread (tests run on parallel threads) and can refuse a big
//! allocation on this thread. Nothing here reads the process-wide meter (`in_use`, `peak`, ...), so
//! no `METER` mutex is needed; `force_low` acts on the calling thread only.
use calc_core::{Env, Error, Form, Gc, Value, eval, mem, read, rep};
use core::alloc::{GlobalAlloc, Layout};
use core::cell::Cell;
use std::alloc::System;

std::thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    /// 0 = off; else an allocation of at least this many bytes on this thread is refused (null).
    static REFUSE_OVER: Cell<usize> = const { Cell::new(0) };
}

struct Test;

unsafe impl GlobalAlloc for Test {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let refuse = REFUSE_OVER.try_with(Cell::get).unwrap_or(0);
        if refuse != 0 && layout.size() >= refuse {
            return core::ptr::null_mut();
        }
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        let _ = LIVE.try_with(|l| {
            l.set(l.get() + layout.size() as isize);
            let _ = PEAK.try_with(|p| p.set(p.get().max(l.get())));
        });
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _ = LIVE.try_with(|l| l.set(l.get() - layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Test = Test;

fn allocs_in<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let before = ALLOCS.with(Cell::get);
    let r = f();
    (r, ALLOCS.with(Cell::get) - before)
}

/// The most heap `f` held at once above what this thread held when it started.
fn peak_in<R>(f: impl FnOnce() -> R) -> (R, isize) {
    let base = LIVE.with(Cell::get);
    PEAK.with(|p| p.set(base));
    let r = f();
    (r, PEAK.with(Cell::get) - base)
}

fn refusing<R>(over: usize, f: impl FnOnce() -> R) -> R {
    REFUSE_OVER.with(|c| c.set(over));
    let r = f();
    REFUSE_OVER.with(|c| c.set(0));
    r
}

fn big_stack<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

fn run(env: &Env, src: &str) -> Result<String, Error> {
    rep(src, env)
}

/// Hooks that turn the low flag on once the form has run 256 steps (they act on this thread).
fn arm_low_hook(env: &Env) {
    env.set_hooks(
        Gc::new(|| {
            mem::force_low(true);
            false
        }),
        Gc::new(|| {}),
    );
}

fn disarm(env: &Env) {
    env.clear_hooks();
    mem::force_low(false);
}

fn sym(s: &str) -> Form {
    Form::Symbol(s.into())
}

#[test]
fn forced_low_mid_recursion_is_out_of_memory_and_the_env_survives() {
    big_stack(|| {
        let env = Env::new();
        run(&env, "(defn burn [n] (if (zero? n) 0 (burn (dec n))))").unwrap();
        arm_low_hook(&env);
        assert_eq!(run(&env, "(burn 100)"), Err(Error::OutOfMemory));
        disarm(&env);
        assert_eq!(run(&env, "(burn 100)").as_deref(), Ok("0"));
        assert_eq!(run(&env, "(+ 1 1)").as_deref(), Ok("2"));
        // the hook starts every form clean: arming it again trips again, not before the form
        arm_low_hook(&env);
        assert_eq!(run(&env, "(+ 1 1)").as_deref(), Ok("2"));
        assert_eq!(run(&env, "(burn 100)"), Err(Error::OutOfMemory));
        disarm(&env);
    });
}

#[test]
fn a_set_flag_stops_the_very_next_step() {
    let env = Env::new();
    mem::force_low(true);
    assert_eq!(eval(&Form::Int(1), &env), Err(Error::OutOfMemory));
    assert_eq!(
        eval(&Form::List((vec![sym("+"), Form::Int(1)]).into()), &env),
        Err(Error::OutOfMemory)
    );
    mem::force_low(false);
    assert_eq!(eval(&Form::Int(1), &env), Ok(Value::Int(1)));
}

/// `[1 1 ... 1]` with `n` items: it takes exactly `n + 1` eval steps.
fn ones(n: usize) -> String {
    format!("[{}]", vec!["1"; n].join(" "))
}

#[test]
fn eval_checks_the_flag_again_before_it_returns_ok() {
    // 255 items = exactly 256 steps: the hook sets the flag at the very last step, so only the
    // final check in `eval` can notice. 254 items = 255 steps: the hook never fires.
    big_stack(|| {
        let env = Env::new();
        arm_low_hook(&env);
        assert_eq!(run(&env, &ones(255)), Err(Error::OutOfMemory));
        mem::force_low(false);
        assert!(run(&env, &ones(254)).is_ok());
        disarm(&env);
        assert!(run(&env, &ones(255)).is_ok());
    });
}

#[test]
fn def_keeps_the_old_root_and_makes_no_var_when_the_flag_comes_late() {
    // `(def x [1 x254])` takes exactly 256 steps: the flag is set at the last item, after the
    // value is built and before `def` stores. Every alignment around it is run.
    big_stack(|| {
        for n in 245..262 {
            let env = Env::new();
            run(&env, "(def keep 1)").unwrap();
            arm_low_hook(&env);
            let r_old = run(&env, &format!("(def keep {})", ones(n)));
            let r_new = run(&env, &format!("(def fresh {})", ones(n)));
            disarm(&env);
            assert_eq!(r_old.is_err(), n >= 254, "n={n}");
            assert_eq!(r_new.is_err(), n >= 254, "n={n}");
            if n >= 254 {
                assert_eq!(r_old, Err(Error::OutOfMemory));
                assert_eq!(
                    run(&env, "keep").as_deref(),
                    Ok("1"),
                    "n={n}: root replaced"
                );
                assert!(
                    env.var("fresh").is_none(),
                    "n={n}: refused def created a var"
                );
            }
        }
    });
}

#[test]
fn swap_and_reset_keep_the_old_value_when_the_flag_comes_late() {
    // The hook fires on step 256. Over a range of sizes the last step of the argument (reset!)
    // or of the function body (swap!) is exactly step 256, so only the check before the store
    // can refuse; an OOM must always leave the atom as it was.
    big_stack(|| {
        let (mut swap_refused, mut reset_refused) = (0, 0);
        for n in 235..262 {
            let env = Env::new();
            run(&env, "(def a (atom 1))").unwrap();
            for (src, refused) in [
                (format!("(swap! a (fn [x] {}))", ones(n)), &mut swap_refused),
                (format!("(reset! a {})", ones(n)), &mut reset_refused),
            ] {
                run(&env, "(reset! a 1)").unwrap();
                arm_low_hook(&env);
                let r = run(&env, &src);
                disarm(&env);
                match r {
                    Ok(_) => {
                        assert!(n <= 251, "n={n}: {src} should have been refused");
                    }
                    Err(Error::OutOfMemory) => {
                        assert_eq!(run(&env, "(deref a)").as_deref(), Ok("1"), "n={n}: {src}");
                        *refused += 1;
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        }
        assert!(swap_refused >= 5 && reset_refused >= 5);
    });
}

#[test]
fn the_flag_set_by_force_does_not_break_the_prelude_env() {
    // `Env::with_prelude` re-arms; the hook is not cleared by it, so keep it off here.
    mem::force_low(false);
    let env = Env::with_prelude();
    assert_eq!(run(&env, "(m+ 2)").as_deref(), Ok("2"));
    assert_eq!(run(&env, "(deref m)").as_deref(), Ok("2"));
}

#[test]
fn depth_limit_is_a_static_error_and_the_unwind_stays_small() {
    big_stack(|| {
        let env = Env::new();
        run(&env, "(defn spin [n] (spin n))").unwrap();
        let form = read("(spin 1)").unwrap();
        // the error value itself allocates nothing (`Error::StackOverflow` is a unit variant;
        // contract_mem.rs proves that); here the recursion's frames are what allocate
        let (r, n) = allocs_in(|| eval(&form, &env));
        assert_eq!(r, Err(Error::StackOverflow));
        assert!(n > 0, "the recursion builds frames");
        // the unwind frees what the frames built: it never needs more than they held
        let (r, peak) = peak_in(|| eval(&form, &env));
        assert_eq!(r, Err(Error::StackOverflow));
        assert!(peak < 128 * 1024, "peak {peak}");
    });
}

fn long_atom_chain(n: usize) -> Value {
    let mut v = Value::Nil;
    for _ in 0..n {
        v = Value::atom(v);
    }
    v
}

#[test]
fn dropping_a_10000_link_atom_chain_allocates_nothing() {
    let v = long_atom_chain(10_000);
    let ((), n) = allocs_in(|| drop(v));
    assert_eq!(n, 0);
    // atom -> [atom] -> [atom] ...
    let mut v = Value::Nil;
    for _ in 0..10_000 {
        v = Value::vector(vec![Value::atom(v)]).unwrap();
    }
    let ((), n) = allocs_in(|| drop(v));
    assert_eq!(n, 0);
}

#[test]
fn dropping_branching_atom_structures_allocates_nothing_and_does_not_recurse() {
    // A spine with a leaf atom after it, a spine with a leaf before it (the spine is popped
    // first, so the node waits on the drop stack), and a wide vector of atom chains.
    let mut after = Value::Nil;
    let mut before = Value::Nil;
    for _ in 0..10_000 {
        after = Value::vector(vec![Value::atom(after), Value::atom(Value::Nil)]).unwrap();
        before = Value::vector(vec![Value::atom(Value::Nil), Value::atom(before)]).unwrap();
    }
    let wide = Value::vector((0..1000).map(|_| long_atom_chain(20)).collect()).unwrap();
    let ((), n) = allocs_in(|| {
        drop(after);
        // `before` = [leaf spine]: the spine is popped first and the leaf stays behind, so each
        // level waits on the drop stack. It branches deeper than the stack: the rest leaks, but
        // never recurses and never allocates.
        drop(before);
        drop(wide);
    });
    assert_eq!(n, 0);
}

#[test]
fn dropping_an_atom_chain_through_closures_allocates_nothing() {
    big_stack(|| {
        let env = Env::new();
        let make = read("((fn [a] (fn [] a)) v)").unwrap();
        let mut v = Value::Nil;
        for _ in 0..3000 {
            env.intern("v", Value::atom(v));
            v = eval(&make, &env).unwrap();
            assert!(matches!(v, Value::Fn(_)));
        }
        env.intern("v", Value::Nil);
        let ((), n) = allocs_in(|| drop(v));
        assert_eq!(n, 0);
    });
}

#[test]
fn shared_parts_are_left_alone_by_the_drop() {
    let shared = long_atom_chain(100);
    let keep = shared.clone();
    let outer = Value::atom(Value::vector(vec![shared, Value::Int(3)]).unwrap());
    drop(outer);
    match &keep {
        Value::Atom(a) => assert!(matches!(&*a.borrow(), Value::Atom(_))),
        _ => unreachable!(),
    }
}

#[test]
fn a_refused_argument_vector_is_out_of_memory_not_an_abort() {
    big_stack(|| {
        let env = Env::new();
        let mut call = vec![sym("+")];
        call.extend((0..1000).map(|_| Form::Int(1)));
        let call = Form::List(call.into());
        let vec_form = Form::Vector((0..1000).map(|_| Form::Int(1)).collect());
        let mut fnf = vec![sym("fn")];
        fnf.push(Form::Vector(
            (0..1000).map(|i| sym(&format!("p{i}"))).collect(),
        ));
        fnf.push(Form::Int(1));
        let fnf = Form::List(fnf.into());

        assert_eq!(
            refusing(4000, || eval(&call, &env)),
            Err(Error::OutOfMemory)
        );
        assert_eq!(
            refusing(4000, || eval(&vec_form, &env)),
            Err(Error::OutOfMemory)
        );
        assert_eq!(refusing(4000, || eval(&fnf, &env)), Err(Error::OutOfMemory));
        // and the env is fine afterwards
        assert_eq!(eval(&call, &env), Ok(Value::Int(1000)));
        assert_eq!(run(&env, "(+ 1 1)").as_deref(), Ok("2"));
    });
}

#[test]
fn a_refused_call_frame_is_out_of_memory() {
    big_stack(|| {
        let env = Env::new();
        let ps: Vec<String> = (0..300).map(|i| format!("p{i}")).collect();
        run(&env, &format!("(defn big [{}] 1)", ps.join(" "))).unwrap();
        let args = vec!["1"; 300].join(" ");
        let src = format!("(big {args})");
        let form = read(&src).unwrap();
        // 300 args = 9600 B for the argument vector; refuse from 8000 up
        assert_eq!(
            refusing(8000, || eval(&form, &env)),
            Err(Error::OutOfMemory)
        );
        assert_eq!(eval(&form, &env), Ok(Value::Int(1)));
    });
}

#[test]
fn measure_worst_single_step_transients() {
    // Prints the peak heap one top-level form holds above its start (run with --nocapture); the
    // assertions only keep the numbers sane. MS9 feeds the biggest into RESERVE.
    big_stack(|| {
        let env = Env::new();
        let mut rows: Vec<(String, isize)> = Vec::new();
        let mut measure = |label: &str, f: &Form| {
            let (r, peak) = peak_in(|| eval(f, &env));
            let _ = r;
            rows.push((label.into(), peak));
        };
        measure("(pow 2 16000)", &read("(pow 2 16000)").unwrap());
        measure("(pow 3 10000)", &read("(pow 3 10000)").unwrap());
        measure("(pow 7 5800)", &read("(pow 7 5800)").unwrap());
        measure("(pow 1/3 9000)", &read("(pow 1/3 9000)").unwrap());
        measure("(pow 1.5 4000)", &read("(pow 1.5 4000)").unwrap());
        measure(
            "(sqrt (pow 10 4000))",
            &read("(sqrt (pow 10 4000))").unwrap(),
        );
        measure(
            "(sqrt (pow 2 16000))",
            &read("(sqrt (pow 2 16000))").unwrap(),
        );
        measure(
            "(* (pow 2 8000) (pow 3 5000))",
            &read("(* (pow 2 8000) (pow 3 5000))").unwrap(),
        );
        measure(
            "(/ (pow 3 9000) (pow 2 9000))",
            &read("(/ (pow 3 9000) (pow 2 9000))").unwrap(),
        );
        // an argument vector of 255 items and a vector literal of 255 items
        let wide = format!("(+ {})", vec!["1"; 255].join(" "));
        measure("(+ 1 x255)", &read(&wide).unwrap());
        // a defn whose body is wide: a device entry is at most 1024 chars (MAX_ENTRY_CHARS), so
        // about 500 one-letter symbols; build 500 two-digit ones
        let body: Vec<Form> = (0..500).map(|i| sym(&format!("s{}", i % 100))).collect();
        let mut defn = vec![sym("defn"), sym("big"), Form::Vector(vec![sym("x")].into())];
        defn.extend(body.clone());
        measure("defn, 500-symbol body", &Form::List(defn.into()));
        let mut nested = Form::Int(1);
        for _ in 0..200 {
            nested = Form::List((vec![sym("+"), nested, Form::Int(1)]).into());
        }
        measure(
            "defn, 200-deep body",
            &Form::List(
                (vec![
                    sym("defn"),
                    sym("deep"),
                    Form::Vector(vec![].into()),
                    nested,
                ])
                .into(),
            ),
        );
        for (label, peak) in &rows {
            eprintln!("transient {peak:>8} B  {label}");
            assert!(*peak < 200 * 1024, "{label}: {peak}");
        }
    });
}

#[test]
fn the_depth_budget_limit_for_a_plain_recursion() {
    // T-S1 expects (f 120) to pass and T-S2 expects (f 124) to fail (docs/design/memory-spike-
    // test-matrix.md); print the real limit (run with --nocapture).
    big_stack(|| {
        let env = Env::new();
        run(&env, "(defn f [n] (if (zero? n) 0 (inc (f (dec n)))))").unwrap();
        let mut best = 0;
        for n in 1..200 {
            match run(&env, &format!("(f {n})")) {
                Ok(_) => best = n,
                Err(Error::StackOverflow) => {}
                Err(e) => panic!("{e}"),
            }
        }
        eprintln!("largest n for (f n): {best}");
        // After the MS1 cost raise (COST_ARGS 7, COST_DEF 7, COST_VEC 4) the limit moved from
        // 120 to 114: the matrix cases T-S1 (f 120) and T-S2 (f 124) need MS9's attention.
        assert_eq!(
            best, 114,
            "the (f n) limit moved: tell MS9 and the T-S1/T-S2 cases"
        );
    });
}
