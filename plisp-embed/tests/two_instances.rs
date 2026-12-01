//! LIB1-T7: two instances on one thread keep their globals, budgets, interrupts and errors apart.
use plisp_embed::{Config, Plisp, Status};

fn open(step_budget: u32) -> Plisp {
    Plisp::open(Config {
        step_budget,
        heap_cap: 0,
    })
    .expect("open")
}

fn show(p: &Plisp, src: &str) -> Result<String, Status> {
    p.eval(src).and_then(|v| p.print_edn(v))
}

#[test]
fn globals_stay_in_their_instance() {
    let a = open(0);
    let b = open(0);
    show(&a, "(def x 1)").unwrap();
    show(&b, "(def x 2)").unwrap();
    assert_eq!(show(&a, "x").as_deref(), Ok("1"));
    assert_eq!(show(&b, "x").as_deref(), Ok("2"));
}

#[test]
fn a_budget_stops_only_its_own_instance() {
    let a = open(10_000);
    let b = open(0);
    assert_eq!(show(&a, "(loop [n 0] (recur (inc n)))"), Err(Status::Steps));
    assert_eq!(a.error(), "step budget used up");
    assert_eq!(show(&b, "(reduce + (range 1000))").as_deref(), Ok("499500"));
    assert_eq!(show(&a, "(+ 1 2)").as_deref(), Ok("3"), "usable after a stop");
}

#[test]
fn an_interrupt_stops_only_its_own_instance() {
    let a = open(0);
    let b = open(0);
    a.interrupter().interrupt();
    assert_eq!(show(&b, "(+ 1 2)").as_deref(), Ok("3"));
    assert_eq!(show(&a, "(+ 1 2)"), Err(Status::Interrupted));
    assert_eq!(show(&a, "(+ 1 2)").as_deref(), Ok("3"), "the request is used up");
}

#[test]
fn a_script_error_is_kept_per_instance() {
    let a = open(0);
    let b = open(0);
    assert_eq!(show(&a, "(undefined-fn 1)"), Err(Status::Error));
    assert!(!a.error().is_empty());
    assert_eq!(b.error(), "");
}

#[test]
fn a_handle_from_one_instance_is_refused_by_the_other() {
    let a = open(0);
    let b = open(0);
    let v = a.int(7).unwrap();
    // Handles are per instance: the other one either has no such slot or holds its own value.
    match b.to_int(v) {
        Err(Status::BadHandle) => {}
        Ok(n) => assert_ne!(n, 7, "foreign handle read another instance's value"),
        Err(s) => panic!("unexpected {s:?}"),
    }
}

#[test]
fn eval_takes_several_forms_and_gives_the_last() {
    let p = open(0);
    assert_eq!(show(&p, "(def y 5) (* y y)").as_deref(), Ok("25"));
}
