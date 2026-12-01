//! LIB1-T4: host functions per instance (`calc_core::host`, `rt-host-contract.md` §2.3, TB-16-F3).
use calc_core::host::{self, HostFn};
use calc_core::{Env, Error, Value, rep};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn constant(n: i64) -> HostFn {
    Rc::new(move |_args: &mut [Value]| Ok(Value::Int(n)))
}

fn sum() -> HostFn {
    Rc::new(|args: &mut [Value]| {
        let mut t = 0;
        for a in args.iter() {
            match a {
                Value::Int(n) => t += n,
                _ => return Err(Error::Eval("sum: not an int".into())),
            }
        }
        Ok(Value::Int(t))
    })
}

#[test]
fn two_envs_on_one_thread_keep_their_own_functions() {
    let a = Env::with_prelude();
    let b = Env::with_prelude();
    assert_eq!(host::register(&a, "my.host", "answer", constant(42)).unwrap(), 0);
    assert_eq!(host::register(&b, "my.host", "answer", constant(7)).unwrap(), 0);
    assert_eq!(rep("(my.host/answer)", &a).unwrap(), "42");
    assert_eq!(rep("(my.host/answer)", &b).unwrap(), "7");
    assert_eq!(rep("(inc (my.host/answer))", &a).unwrap(), "43");
    // A third instance has none.
    let c = Env::with_prelude();
    assert!(rep("(my.host/answer)", &c).is_err());
    // Clones share the table (an `Env` is a handle).
    assert_eq!(rep("(my.host/answer)", &a.clone()).unwrap(), "42");
}

#[test]
fn arguments_cross_as_values() {
    let env = Env::with_prelude();
    host::register(&env, "my.host", "sum", sum()).unwrap();
    assert_eq!(rep("(my.host/sum)", &env).unwrap(), "0");
    assert_eq!(rep("(my.host/sum 1 2 3)", &env).unwrap(), "6");
    assert_eq!(rep("(apply my.host/sum (range 5))", &env).unwrap(), "10");
    assert_eq!(rep("(map my.host/sum [1 2] [10 20])", &env).unwrap(), "(11 22)");
    let echo: HostFn = Rc::new(|args: &mut [Value]| Value::vector(args.to_vec()));
    host::register(&env, "my.host", "echo", echo).unwrap();
    assert_eq!(
        rep("(my.host/echo \"s\" :k 'sym [1] {:a 1} nil)", &env).unwrap(),
        "[\"s\" :k sym [1] {:a 1} nil]"
    );
}

#[test]
fn a_host_error_is_the_scripts_error_and_catchable() {
    let env = Env::with_prelude();
    host::register(&env, "my.host", "sum", sum()).unwrap();
    let err = rep("(my.host/sum :x)", &env).unwrap_err();
    assert_eq!(err.kind(), "eval");
    assert!(format!("{err:?}").contains("sum: not an int"), "{err:?}");
    assert_eq!(rep("(try (my.host/sum :x) (catch :default e :caught))", &env).unwrap(), ":caught");
    let oom: HostFn = Rc::new(|_: &mut [Value]| Err(Error::OutOfMemory));
    host::register(&env, "my.host", "oom", oom).unwrap();
    assert!(matches!(rep("(my.host/oom)", &env), Err(Error::OutOfMemory)));
    // Still usable.
    assert_eq!(rep("(my.host/sum 2 2)", &env).unwrap(), "4");
}

#[test]
fn the_namespace_is_loaded_aliasable_and_referable() {
    let env = Env::with_prelude();
    host::register(&env, "my.host", "sum", sum()).unwrap();
    rep("(require '[my.host :as h])", &env).unwrap();
    assert_eq!(rep("(h/sum 1 1)", &env).unwrap(), "2");
    rep("(ns app (:require [my.host :refer [sum]]))", &env).unwrap();
    assert_eq!(rep("(sum 3 4)", &env).unwrap(), "7");
    // The fn prints with its name.
    assert!(rep("my.host/sum", &env).unwrap().contains("sum"), "{}", rep("my.host/sum", &env).unwrap());
    // A name that is also a special form still works: the body never binds it.
    host::register(&env, "my.host", "quote", constant(5)).unwrap();
    assert_eq!(rep("(my.host/quote)", &env).unwrap(), "5");
}

#[test]
fn registering_again_replaces_and_keeps_the_index() {
    let env = Env::with_prelude();
    assert_eq!(host::register(&env, "h", "x", constant(1)).unwrap(), 0);
    assert_eq!(host::register(&env, "h", "y", constant(2)).unwrap(), 1);
    assert_eq!(host::register(&env, "h", "x", constant(3)).unwrap(), 0);
    assert_eq!(rep("[(h/x) (h/y)]", &env).unwrap(), "[3 2]");
    // A script that redefines the var is put back by the next register.
    rep("(ns h)", &env).unwrap();
    rep("(def x (fn [] :mine))", &env).unwrap();
    rep("(ns user)", &env).unwrap();
    assert_eq!(rep("(h/x)", &env).unwrap(), ":mine");
    host::register(&env, "h", "x", constant(4)).unwrap();
    assert_eq!(rep("(h/x)", &env).unwrap(), "4");
}

#[test]
fn a_scripts_shadowing_defs_do_not_change_register() {
    let env = Env::with_prelude();
    rep("(ns app)", &env).unwrap();
    rep("(def fn 1)", &env).unwrap();
    rep("(def quote 2)", &env).unwrap();
    host::register(&env, "my.host", "sum", sum()).unwrap();
    assert_eq!(rep("(my.host/sum 1 2)", &env).unwrap(), "3");
}

#[test]
fn register_keeps_the_current_namespace() {
    let env = Env::with_prelude();
    rep("(ns app)", &env).unwrap();
    let entries = env.entries();
    host::register(&env, "my.host", "sum", sum()).unwrap();
    assert_eq!(&*env.current_ns().name, "app");
    assert_eq!(env.entries(), entries);
}

#[test]
fn bad_names_are_refused() {
    let env = Env::with_prelude();
    for (ns, name) in [
        ("", "x"),
        ("my.host", ""),
        ("my.host", "a/b"),
        ("my.host", "a.b"),
        ("my host", "x"),
        ("my.host", "1x"),
        ("clojure.core", "inc"),
        ("plisp.embed", "call"),
    ] {
        let err = host::register(&env, ns, name, constant(0)).unwrap_err();
        assert_eq!(err.kind(), "eval", "{ns}/{name}");
    }
    assert_eq!(rep("(inc 1)", &env).unwrap(), "2");
}

#[test]
fn a_wrong_index_or_name_never_runs_a_function() {
    let env = Env::with_prelude();
    host::register(&env, "h", "x", constant(1)).unwrap();
    assert!(rep("(plisp.embed/call 0 'y [])", &env).is_err());
    assert!(rep("(plisp.embed/call 9 'x [])", &env).is_err());
    assert!(rep("(plisp.embed/call -1 'x [])", &env).is_err());
    assert!(rep("(plisp.embed/call 0 'x 5)", &env).is_err());
    assert!(rep("(plisp.embed/call 0 'x)", &env).is_err());
    assert_eq!(rep("(plisp.embed/call 0 'x [])", &env).unwrap(), "1");
    // An instance with no table refuses, never panics.
    assert_eq!(rep("(plisp.embed/call 0 'answer [1 2])", &Env::with_prelude()).unwrap_err().kind(), "eval");
}

/// The re-entry finding (`rt-host-contract.md` Q1): a host function may evaluate on its own instance,
/// and the nesting is bounded.
#[test]
fn a_host_function_may_reenter_its_own_env() {
    let env = Env::with_prelude();
    // A weak link back, as `plisp-embed`'s trampoline holds (a strong one would be a cycle).
    let slot: Rc<RefCell<Option<Env>>> = Rc::new(RefCell::new(None));
    let calls = Rc::new(Cell::new(0));
    let (s, c) = (slot.clone(), calls.clone());
    let twice: HostFn = Rc::new(move |args: &mut [Value]| {
        c.set(c.get() + 1);
        let env = s.borrow().clone().expect("env");
        let Some(Value::Str(src)) = args.first() else {
            return Err(Error::Eval("twice: a string".into()));
        };
        let v = rep(src, &env)?;
        let r = rep(&format!("(* 2 {v})"), &env)?;
        Ok(Value::Int(r.parse().unwrap()))
    });
    host::register(&env, "my.host", "twice", twice).unwrap();
    *slot.borrow_mut() = Some(env.clone());
    assert_eq!(rep("(+ 1 (my.host/twice \"(+ 20 1)\"))", &env).unwrap(), "43");
    // Nested: the inner script calls the host function again.
    assert_eq!(
        rep("(my.host/twice \"(my.host/twice \\\"(my.host/twice \\\\\\\"1\\\\\\\")\\\")\")", &env).unwrap(),
        "8"
    );
    // Endless re-entry stops at host::MAX_NEST with an eval error, not a crash.
    rep("(defn again [] (my.host/twice \"(again)\"))", &env).unwrap();
    calls.set(0);
    let err = rep("(again)", &env).unwrap_err();
    assert_eq!(err.kind(), "eval");
    assert!(format!("{err:?}").contains("nested"), "{err:?}");
    assert_eq!(calls.get(), u32::from(host::MAX_NEST));
    // The count unwinds: the instance is usable and re-entry works again.
    assert_eq!(rep("(my.host/twice \"5\")", &env).unwrap(), "10");
    *slot.borrow_mut() = None;
}
