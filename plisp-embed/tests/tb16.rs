//! TB-16's four checks in Rust (`docs/plans/tracers/TB-16-c-embed.md`, "Test"). LIB1-T7 un-ignores it.
use plisp_embed::{Config, Plisp, Status};
use std::cell::Cell;
use std::rc::Rc;

fn check(p: &Plisp, src: &str, want: Result<&str, Status>) {
    let got = p.eval(src).and_then(|v| p.print_edn(v));
    assert_eq!(got.as_deref().map_err(|s| *s), want, "{src}");
}

#[test]
#[ignore = "LIB1-T7"]
fn tb16_four_checks() {
    let p = Plisp::open(Config {
        step_budget: 100_000,
        heap_cap: 0,
    })
    .expect("open");
    let calls = Rc::new(Cell::new(0u32));
    let c = calls.clone();
    p.register(
        "tb16.host",
        "answer",
        Box::new(move |p, _args| {
            c.set(c.get() + 1);
            p.int(42)
        }),
    )
    .expect("register");

    check(&p, "(+ 1 2)", Ok("3"));
    check(&p, "(inc (tb16.host/answer 1 2))", Ok("43"));
    check(&p, "(loop [n 0] (recur (inc n)))", Err(Status::Steps));
    check(&p, "(reduce + (range 100))", Ok("4950")); // usable after a stop
    assert_eq!(calls.get(), 1);
}
