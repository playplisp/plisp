#![cfg(not(feature = "unbranded"))]
//! The founding run's easter egg: `(thank "you")` (`corelib/output.rs`).
use calc_core::{Env, eval, print, read};

fn run(env: &Env, src: &str) -> String {
    match eval(&read(src).unwrap(), env) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

#[test]
fn thank_gives_the_line_bare() {
    let env = Env::new();
    assert_eq!(run(&env, "(thank \"you\")"), "Thank 'you' for supporting p'lisp's founding run!");
    assert_eq!(run(&env, "(thank \"Ada\")"), "Thank 'Ada' for supporting p'lisp's founding run!");
    assert_eq!(run(&env, "(thank)"), "Thank you for supporting p'lisp's founding run!");
    assert_eq!(run(&env, "(thank 'you)"), "Thank 'you' for supporting p'lisp's founding run!");
    assert_eq!(
        run(&env, "(thank \"Ada\" \"Bo\")"),
        "Thank 'Ada' and 'Bo' for supporting p'lisp's founding run!"
    );
    assert_eq!(
        run(&env, "(thank \"Ada\" \"Bo\" \"Cy\")"),
        "Thank 'Ada', 'Bo' and 'Cy' for supporting p'lisp's founding run!"
    );
    // A program's own `thank` still wins.
    assert_eq!(run(&env, "(do (defn thank [x] x) (thank 5))"), "5");
}
