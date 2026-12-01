//! LIB1-T3: step budget, interrupt and distinct stop reasons (S-502, TB-16-F4).
//!
//! These tests drive `Limits` on a bare `calc_core::Env`, as `Plisp` (LIB1-T7) will: `begin`, then
//! evaluate, then `take_stop` on an error.
use calc_core::Env;
use plisp_embed::Status;
use plisp_embed::limits::Limits;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const FOREVER: &str = "(loop [] (recur))";

/// A loop of `n` turns that gives `n`.
fn count_to(n: u32) -> String {
    format!("(loop [i 0] (if (< i {n}) (recur (inc i)) i))")
}

fn setup(budget: u32) -> (Env, Limits) {
    let env = Env::with_prelude();
    let limits = Limits::new(budget);
    limits.install(&env);
    (env, limits)
}

/// One top-level call: the printed value, or the status the embed layer gives for the error.
fn run(env: &Env, limits: &Limits, src: &str) -> Result<String, Status> {
    limits.begin()?;
    let form = calc_core::read(src).expect("test source reads");
    match calc_core::eval(&form, env) {
        Ok(v) => {
            assert_eq!(limits.take_stop(), None, "a success has no stop reason");
            Ok(calc_core::print(&v))
        }
        Err(_) => Err(limits.take_stop().unwrap_or(Status::Error)),
    }
}

#[test]
fn a_stop_lands_on_the_first_poll_at_or_past_the_budget() {
    for budget in [1, 255, 256, 257, 1000, 1024, 5000, 100_000] {
        let (env, limits) = setup(budget);
        assert_eq!(
            run(&env, &limits, FOREVER),
            Err(Status::Steps),
            "budget {budget}"
        );
        let used = limits.used();
        assert_eq!(
            used % 256,
            0,
            "the hook runs every 256 steps (budget {budget}, used {used})"
        );
        assert!(
            used >= budget,
            "never before the budget (budget {budget}, used {used})"
        );
        assert!(
            used < budget + 256,
            "within 256 steps of it (budget {budget}, used {used})"
        );
    }
}

#[test]
fn zero_is_no_limit() {
    let (env, limits) = setup(0);
    assert_eq!(run(&env, &limits, &count_to(200_000)), Ok("200000".into()));
    assert!(
        limits.used() > 200_000,
        "the hook still counts: {}",
        limits.used()
    );

    let (env, limits) = setup(1000);
    assert_eq!(run(&env, &limits, &count_to(200_000)), Err(Status::Steps));
}

#[test]
fn the_budget_is_per_top_level_call() {
    // Measure the program, then give a budget that fits one run but not two.
    let src = count_to(20_000);
    let (env, limits) = setup(0);
    assert_eq!(run(&env, &limits, &src), Ok("20000".into()));
    let one = limits.used();
    let budget = one + one / 2;

    let (env, limits) = setup(budget);
    for _ in 0..3 {
        assert_eq!(run(&env, &limits, &src), Ok("20000".into()));
    }
}

#[test]
fn the_instance_is_usable_after_a_stop() {
    let (env, limits) = setup(2000);
    run(&env, &limits, "(def n (atom 0))").unwrap();
    assert_eq!(
        run(&env, &limits, "(loop [] (swap! n inc) (recur))"),
        Err(Status::Steps)
    );
    // State made before the stop is still there, and the next call has its whole budget.
    assert_eq!(run(&env, &limits, "(pos? @n)"), Ok("true".into()));
    assert_eq!(run(&env, &limits, "(+ 1 2)"), Ok("3".into()));
    assert_eq!(run(&env, &limits, FOREVER), Err(Status::Steps));
    assert_eq!(run(&env, &limits, "(str :ok)"), Ok("\":ok\"".into()));
}

#[test]
fn a_script_error_stays_an_error() {
    let (env, limits) = setup(10_000);
    assert_eq!(
        run(&env, &limits, "(throw (ex-info \"boom\" {}))"),
        Err(Status::Error)
    );
    assert_eq!(run(&env, &limits, "(/ 1 0)"), Err(Status::Error));
    assert_eq!(run(&env, &limits, "(undefined-fn 1)"), Err(Status::Error));
    // An error after a stop does not inherit the stop's reason.
    assert_eq!(run(&env, &limits, FOREVER), Err(Status::Steps));
    assert_eq!(run(&env, &limits, "(/ 1 0)"), Err(Status::Error));
}

#[test]
fn a_script_cannot_catch_a_stop() {
    let (env, limits) = setup(5000);
    assert_eq!(
        run(
            &env,
            &limits,
            "(try (loop [] (recur)) (catch :default e :caught))"
        ),
        Err(Status::Steps)
    );
}

#[test]
fn an_interrupt_from_a_second_thread_stops_the_call() {
    let (env, limits) = setup(0);
    let interrupter = limits.interrupter();
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let t = thread::spawn(move || {
        started_rx.recv().unwrap();
        thread::sleep(Duration::from_millis(50));
        interrupter.interrupt();
    });
    started_tx.send(()).unwrap();
    assert_eq!(run(&env, &limits, FOREVER), Err(Status::Interrupted));
    t.join().unwrap();

    // The request is used up by the call it stopped; the instance stays usable.
    assert_eq!(run(&env, &limits, "(+ 1 2)"), Ok("3".into()));
    assert_eq!(run(&env, &limits, &count_to(50_000)), Ok("50000".into()));
}

#[test]
fn an_interrupt_while_idle_stops_the_next_call_at_once() {
    let (env, limits) = setup(0);
    limits.interrupter().interrupt();
    // The call does not start: even a call shorter than one poll is refused.
    assert_eq!(run(&env, &limits, "(+ 1 2)"), Err(Status::Interrupted));
    assert_eq!(run(&env, &limits, "(+ 1 2)"), Ok("3".into()));
}

#[test]
fn an_interrupt_wins_over_the_budget() {
    let (env, limits) = setup(1);
    // Fired during the call, it is seen at the same poll as the budget.
    let i = limits.interrupter();
    limits.begin().unwrap();
    i.interrupt();
    let form = calc_core::read(FOREVER).unwrap();
    assert!(calc_core::eval(&form, &env).is_err());
    assert_eq!(limits.take_stop(), Some(Status::Interrupted));
    assert_eq!(limits.take_stop(), None, "take_stop clears the reason");
}

#[test]
fn an_interrupter_outlives_its_instance() {
    let (env, limits) = setup(0);
    let i = limits.interrupter();
    drop(limits);
    drop(env);
    thread::spawn(move || i.interrupt()).join().unwrap();
}

#[test]
fn two_instances_on_one_thread_keep_their_own_limits() {
    let (env_a, a) = setup(1000);
    let (env_b, b) = setup(0);
    assert_eq!(run(&env_a, &a, FOREVER), Err(Status::Steps));
    assert_eq!(run(&env_b, &b, &count_to(100_000)), Ok("100000".into()));

    // Interrupting A does not touch B.
    a.interrupter().interrupt();
    assert_eq!(run(&env_b, &b, "(+ 1 2)"), Ok("3".into()));
    assert_eq!(run(&env_a, &a, "(+ 1 2)"), Err(Status::Interrupted));
}
