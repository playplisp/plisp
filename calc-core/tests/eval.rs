//! Lane E tests. Forms are built by hand so they do not depend on lane R's reader.
use calc_core::eval::MAX_EVAL_DEPTH;
use calc_core::{Env, Error, Form, Gc, Value, eval};

fn sym(s: &str) -> Form {
    Form::Symbol(s.into())
}
fn int(n: i64) -> Form {
    Form::Int(n)
}
fn list(v: Vec<Form>) -> Form {
    Form::List(v.into())
}
fn vecf(v: &[&str]) -> Form {
    Form::Vector(v.iter().map(|s| sym(s)).collect())
}
fn plus(args: Vec<Form>) -> Form {
    let mut v = vec![sym("+")];
    v.extend(args);
    list(v)
}
fn fnf(params: &[&str], body: Vec<Form>) -> Form {
    let mut v = vec![sym("fn"), vecf(params)];
    v.extend(body);
    list(v)
}
fn call(f: Form, args: Vec<Form>) -> Form {
    let mut v = vec![f];
    v.extend(args);
    list(v)
}
fn iff(parts: Vec<Form>) -> Form {
    let mut v = vec![sym("if")];
    v.extend(parts);
    list(v)
}
fn def(name: &str, e: Form) -> Form {
    list(vec![sym("def"), sym(name), e])
}
fn defn(name: &str, params: &[&str], body: Vec<Form>) -> Form {
    let mut v = vec![sym("defn"), sym(name), vecf(params)];
    v.extend(body);
    list(v)
}
fn ev(f: &Form, env: &Env) -> Value {
    eval(f, env).unwrap_or_else(|e| panic!("{f:?}: {e}"))
}
fn msg(f: &Form, env: &Env) -> String {
    match eval(f, env) {
        Err(Error::Eval(m)) => m,
        other => panic!("expected eval error for {f:?}, got {other:?}"),
    }
}
fn big_stack<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn literals_and_symbols() {
    let env = Env::new();
    assert_eq!(ev(&Form::Nil, &env), Value::Nil);
    assert_eq!(ev(&Form::Bool(true), &env), Value::Bool(true));
    assert_eq!(ev(&int(7), &env), Value::Int(7));
    assert_eq!(ev(&sym("+"), &env), Value::Builtin("+"));
    assert_eq!(msg(&sym("nope"), &env), "Unable to resolve symbol: nope");
    assert_eq!(ev(&list(vec![]), &env), Value::list(vec![]).unwrap());
    assert_eq!(
        ev(
            &Form::Vector((vec![int(1), plus(vec![int(1), int(1)])]).into()),
            &env
        ),
        Value::vector(vec![Value::Int(1), Value::Int(2)]).unwrap()
    );
}

#[test]
fn special_form_names_are_not_values() {
    let env = Env::new();
    for s in ["if", "def", "fn", "defn"] {
        assert_eq!(msg(&sym(s), &env), format!("Unable to resolve symbol: {s}"));
    }
}

#[test]
fn def_and_redef() {
    let env = Env::new();
    let Value::Var(v1) = ev(&def("x", int(42)), &env) else {
        panic!()
    };
    assert_eq!(v1.name, "x");
    assert_eq!(ev(&sym("x"), &env), Value::Int(42));
    let Value::Var(v2) = ev(&def("x", plus(vec![sym("x"), int(1)])), &env) else {
        panic!()
    };
    assert!(Gc::ptr_eq(&v1, &v2));
    assert_eq!(ev(&sym("x"), &env), Value::Int(43));
    assert!(env.var("x").is_some());
}

#[test]
fn vars_shadow_builtins() {
    let env = Env::new();
    ev(&def("+", int(5)), &env);
    assert_eq!(ev(&sym("+"), &env), Value::Int(5));
}

#[test]
fn if_truthiness() {
    let env = Env::new();
    let t = |c: Form| ev(&iff(vec![c, int(1), int(2)]), &env);
    assert_eq!(t(Form::Bool(true)), Value::Int(1));
    assert_eq!(t(Form::Nil), Value::Int(2));
    assert_eq!(t(Form::Bool(false)), Value::Int(2));
    assert_eq!(t(int(0)), Value::Int(1));
    assert_eq!(t(list(vec![])), Value::Int(1));
    assert_eq!(t(Form::Vector(vec![].into())), Value::Int(1));
    assert_eq!(ev(&iff(vec![Form::Bool(false), int(1)]), &env), Value::Nil);
    assert_eq!(
        ev(&iff(vec![Form::Bool(true), int(1)]), &env),
        Value::Int(1)
    );
    // untaken branch is not evaluated
    assert_eq!(
        ev(&iff(vec![Form::Bool(true), int(1), sym("nope")]), &env),
        Value::Int(1)
    );
    assert_eq!(
        ev(&iff(vec![Form::Nil, sym("nope"), int(2)]), &env),
        Value::Int(2)
    );
}

#[test]
fn if_arity_is_an_error() {
    let env = Env::new();
    for parts in [vec![], vec![int(1)], vec![int(1), int(2), int(3), int(4)]] {
        msg(&iff(parts), &env);
    }
}

#[test]
fn fn_calls_and_closures() {
    let env = Env::new();
    let add = fnf(&["a", "b"], vec![plus(vec![sym("a"), sym("b")])]);
    assert_eq!(ev(&call(add, vec![int(1), int(2)]), &env), Value::Int(3));
    // empty body is nil; body is an implicit do
    assert_eq!(ev(&call(fnf(&[], vec![]), vec![]), &env), Value::Nil);
    assert_eq!(
        ev(
            &call(fnf(&["a"], vec![int(1), int(2), sym("a")]), vec![int(3)]),
            &env
        ),
        Value::Int(3)
    );
    // closure captures its scope
    ev(
        &def(
            "adder",
            fnf(
                &["a"],
                vec![fnf(&["b"], vec![plus(vec![sym("a"), sym("b")])])],
            ),
        ),
        &env,
    );
    let add2 = call(sym("adder"), vec![int(2)]);
    assert_eq!(ev(&call(add2, vec![int(3)]), &env), Value::Int(5));
    // nested lexical scopes
    let inner = call(
        fnf(&["b"], vec![plus(vec![sym("a"), sym("b")])]),
        vec![int(10)],
    );
    assert_eq!(
        ev(&call(fnf(&["a"], vec![inner]), vec![int(5)]), &env),
        Value::Int(15)
    );
}

#[test]
fn shadowing() {
    let env = Env::new();
    ev(&def("x", int(1)), &env);
    // param shadows var
    assert_eq!(
        ev(&call(fnf(&["x"], vec![sym("x")]), vec![int(2)]), &env),
        Value::Int(2)
    );
    // inner param shadows outer
    let inner = call(fnf(&["x"], vec![sym("x")]), vec![int(3)]);
    assert_eq!(
        ev(&call(fnf(&["x"], vec![inner]), vec![int(2)]), &env),
        Value::Int(3)
    );
    // local shadows builtin
    assert_eq!(
        ev(&call(fnf(&["+"], vec![sym("+")]), vec![int(9)]), &env),
        Value::Int(9)
    );
    // duplicate params: last wins
    assert_eq!(
        ev(
            &call(fnf(&["a", "a"], vec![sym("a")]), vec![int(1), int(2)]),
            &env
        ),
        Value::Int(2)
    );
}

#[test]
fn arity_errors() {
    let env = Env::new();
    assert_eq!(
        msg(&call(fnf(&["a"], vec![sym("a")]), vec![]), &env),
        "Wrong number of args (0) passed to: fn"
    );
    ev(&defn("f", &["a", "b"], vec![sym("a")]), &env);
    assert_eq!(
        msg(&call(sym("f"), vec![int(1)]), &env),
        "Wrong number of args (1) passed to: f"
    );
    assert_eq!(
        msg(&call(sym("f"), vec![int(1), int(2), int(3)]), &env),
        "Wrong number of args (3) passed to: f"
    );
}

#[test]
fn self_calls_via_local_and_var() {
    let env = Env::new();
    // named fn calls itself through its own local binding (never stored in the closure)
    let f = list(vec![
        sym("fn"),
        sym("f"),
        vecf(&["n"]),
        iff(vec![
            sym("n"),
            call(sym("f"), vec![Form::Bool(false)]),
            int(42),
        ]),
    ]);
    assert_eq!(ev(&call(f, vec![Form::Bool(true)]), &env), Value::Int(42));
    // defn: through the var
    let Value::Var(v) = ev(
        &defn(
            "g",
            &["n"],
            vec![iff(vec![sym("n"), call(sym("g"), vec![Form::Nil]), int(7)])],
        ),
        &env,
    ) else {
        panic!()
    };
    assert_eq!(v.name, "g");
    assert!(matches!(&*v.root.borrow(), Some(Value::Fn(_))));
    assert_eq!(ev(&call(sym("g"), vec![int(1)]), &env), Value::Int(7));
    // anonymous fn through a var
    ev(
        &def(
            "h",
            fnf(
                &["n"],
                vec![iff(vec![sym("n"), call(sym("h"), vec![Form::Nil]), int(8)])],
            ),
        ),
        &env,
    );
    assert_eq!(ev(&call(sym("h"), vec![int(1)]), &env), Value::Int(8));
}

#[test]
fn param_shadows_self_name() {
    let env = Env::new();
    let f = list(vec![sym("fn"), sym("f"), vecf(&["f"]), sym("f")]);
    assert_eq!(ev(&call(f, vec![int(5)]), &env), Value::Int(5));
}

#[test]
fn no_reference_cycles() {
    let env = Env::new();
    let f = list(vec![sym("fn"), sym("f"), vecf(&[]), sym("f")]);
    let Value::Fn(c) = ev(&f, &env) else { panic!() };
    assert_eq!(Gc::strong_count(&c), 1);
    let Value::Fn(c2) = ev(&call(f, vec![]), &env) else {
        panic!()
    };
    // the returned closure came out of its own call frame; once that frame is gone only we hold it
    assert_eq!(Gc::strong_count(&c2), 1);
}

#[test]
fn defn_macro() {
    let env = Env::new();
    let Value::Var(v) = ev(
        &defn("sq", &["x"], vec![plus(vec![sym("x"), sym("x")])]),
        &env,
    ) else {
        panic!()
    };
    assert_eq!(v.name, "sq");
    let Some(Value::Fn(c)) = v.root.borrow().clone() else {
        panic!()
    };
    // defn has no self-name (recursion goes through the var); `def` labels the fn
    assert_eq!(c.name, None);
    assert_eq!(c.label.as_deref(), Some("sq"));
    assert_eq!(ev(&call(sym("sq"), vec![int(4)]), &env), Value::Int(8));
}

/// `(def x)` makes a var with no value, as Clojure (CADR-0166).
#[test]
fn def_with_no_value_is_unbound() {
    let env = Env::new();
    let made = ev(&list(vec![sym("def"), sym("x")]), &env);
    assert!(matches!(made, Value::Var(ref v) if v.root.borrow().is_none()));
}

#[test]
fn malformed_special_forms_are_errors() {
    let env = Env::new();
    let bad = vec![
        list(vec![sym("def")]),
        list(vec![sym("def"), int(1), int(2)]),
        list(vec![sym("def"), sym("x"), int(1), int(2)]),
        list(vec![sym("fn")]),
        list(vec![sym("fn"), int(1)]),
        list(vec![sym("fn"), sym("f")]),
        list(vec![sym("fn"), sym("f"), int(1)]),
        list(vec![sym("fn"), Form::Vector(vec![int(1)].into())]),
        // A vector or map pattern is a valid parameter since CLJ1-T6; a list is not.
        list(vec![sym("fn"), Form::Vector(vec![list(vec![])].into())]),
        // `[& r]` is a valid variadic vector since clj-apps-1 T0c (CONTRACTS §17.4); a
        // misplaced `&` is still an error.
        list(vec![
            sym("fn"),
            Form::Vector((vec![sym("r"), sym("&")]).into()),
        ]),
        list(vec![sym("fn"), list(vec![sym("a")]), int(1)]),
        list(vec![sym("defn")]),
        list(vec![sym("defn"), sym("f")]),
        list(vec![sym("defn"), int(1), vecf(&[])]),
        list(vec![sym("defn"), sym("f"), int(1)]),
        list(vec![sym("defn"), sym("f"), sym("x")]),
    ];
    for f in &bad {
        msg(f, &env);
    }
}

#[test]
fn non_function_heads() {
    let env = Env::new();
    msg(&list(vec![int(1), int(2)]), &env);
    msg(&list(vec![Form::Nil]), &env);
    msg(&list(vec![list(vec![]), int(1)]), &env);
    msg(&call(Form::Vector(vec![].into()), vec![]), &env);
    // a def'd var holding a number
    ev(&def("n", int(1)), &env);
    msg(&call(sym("n"), vec![]), &env);
}

#[test]
fn builtin_errors_pass_through() {
    let env = Env::new();
    msg(&plus(vec![int(1), Form::Nil]), &env);
    msg(&plus(vec![int(1), sym("nope")]), &env);
}

#[test]
fn envs_are_independent_and_clones_share() {
    let a = Env::new();
    let b = Env::new();
    ev(&def("x", int(1)), &a);
    assert!(b.var("x").is_none());
    let a2 = a.clone();
    assert_eq!(ev(&sym("x"), &a2), Value::Int(1));
}

fn spin_env() -> Env {
    let env = Env::new();
    ev(
        &defn("spin", &["n"], vec![call(sym("spin"), vec![sym("n")])]),
        &env,
    );
    env
}

#[test]
fn depth_limit_is_an_error_and_env_survives() {
    big_stack(|| {
        let env = spin_env();
        let r = eval(&call(sym("spin"), vec![int(1)]), &env);
        assert_eq!(r, Err(Error::StackOverflow));
        assert!(MAX_EVAL_DEPTH > 0);
        assert_eq!(ev(&plus(vec![int(1), int(1)]), &env), Value::Int(2));
        // and again: no leaked state
        assert!(eval(&call(sym("spin"), vec![int(1)]), &env).is_err());
    });
}

#[test]
fn deep_forms_hit_the_limit_not_the_stack() {
    big_stack(|| {
        let env = Env::new();
        // 100_000 nested (+ ...) forms
        let mut f = int(1);
        for _ in 0..100_000 {
            f = plus(vec![f]);
        }
        let r = eval(&f, &env);
        assert_eq!(r, Err(Error::StackOverflow));
        // drop iteratively-built nesting without blowing the stack
        std::mem::forget(f);
        // nested vectors too
        let mut v = int(1);
        for _ in 0..100_000 {
            v = Form::Vector(vec![v].into());
        }
        assert!(eval(&v, &env).is_err());
        std::mem::forget(v);
        // an `if` chain does not recurse, so it is not depth-limited
        let mut c = int(5);
        for _ in 0..100_000 {
            c = iff(vec![Form::Bool(true), c]);
        }
        assert_eq!(eval(&c, &env), Ok(Value::Int(5)));
        std::mem::forget(c);
    });
}

#[test]
fn nesting_just_under_the_limit_works() {
    big_stack(|| {
        let env = Env::new();
        // each (+ ..) level costs 6 depth units (stack-cost counter); 200 levels fit in 1500
        let mut f = int(1);
        for _ in 0..200 {
            f = plus(vec![f]);
        }
        assert_eq!(eval(&f, &env), Ok(Value::Int(1)));
        let mut g = int(1);
        for _ in 0..(MAX_EVAL_DEPTH + 1) {
            g = plus(vec![g]);
        }
        assert!(eval(&g, &env).is_err());
    });
}

#[test]
fn depth_budget_fits_fact_100_shape() {
    // fact-shaped recursion costs ~10 depth units per call (args path 6 + call 4)
    assert!(MAX_EVAL_DEPTH >= 10 * 100 + 100);
    big_stack(|| {
        let env = Env::new();
        // (defn down [n] (if n (down (+ n -1)) 0)) would need dec/zero?; use a fixed-depth chain of
        // 100 calls instead: (id (id (... 1)))
        ev(&defn("id", &["x"], vec![sym("x")]), &env);
        let mut f = int(1);
        for _ in 0..100 {
            f = call(sym("id"), vec![f]);
        }
        assert_eq!(eval(&f, &env), Ok(Value::Int(1)));
    });
}

// ---- End-to-end through the reader and numbers (all lanes merged).

fn session(forms: &[(&str, &str)]) {
    big_stack({
        let forms: Vec<(String, String)> = forms
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        move || {
            let env = Env::new();
            for (src, expect) in forms {
                assert_eq!(
                    calc_core::rep(&src, &env).as_deref(),
                    Ok(expect.as_str()),
                    "{src}"
                );
            }
        }
    });
}

#[test]
fn fact_session_from_fact_toml() {
    session(&[
        (
            "(defn fact [n] (if (zero? n) 1 (*' n (fact (dec n)))))",
            "#'user/fact",
        ),
        ("(fact 0)", "1"),
        ("(fact 20)", "2432902008176640000"),
        ("(fact 21)", "51090942171709440000N"),
        ("(fact 30)", "265252859812191058636308480000000N"),
    ]);
}

#[test]
fn fact_100_fits() {
    big_stack(|| {
        let env = Env::new();
        calc_core::rep(
            "(defn fact [n] (if (zero? n) 1 (*' n (fact (dec n)))))",
            &env,
        )
        .unwrap();
        let r = calc_core::rep("(fact 100)", &env).unwrap();
        assert!(r.ends_with('N'), "{r}");
    });
}

#[test]
fn named_fn_self_call_and_fact2() {
    session(&[
        ("((fn f [n] (if (zero? n) 0 (f (dec n)))) 5)", "0"),
        (
            "(defn fact2 [n] (if (zero? n) 1 (* n (fact2 (dec n)))))",
            "#'user/fact2",
        ),
        ("(fact2 30)", "265252859812191058636308480000000N"),
    ]);
}

#[test]
fn fn_and_closure_session_from_fact_toml() {
    session(&[
        ("((fn [x] (*' x x)) 7)", "49"),
        ("(def adder (fn [a] (fn [b] (+ a b))))", "#'user/adder"),
        ("((adder 2) 3)", "5"),
        ("((fn []))", "nil"),
        ("((fn [a] 1 2 a) 3)", "3"),
    ]);
}

// ---- Round 2: bounded shared values, defn through the var, labels.

fn rep(env: &Env, src: &str) -> Result<String, Error> {
    calc_core::rep(src, env)
}

#[test]
fn value_depth_limit_across_top_level_forms() {
    big_stack(|| {
        let env = Env::new();
        rep(
            &env,
            "(defn nest [n v] (if (zero? n) v (nest (dec n) [v])))",
        )
        .unwrap();
        rep(&env, "(def v 1)").unwrap();
        let mut errs = 0;
        for _ in 0..6 {
            match rep(&env, "(def v (nest 100 v))") {
                Ok(_) => assert_eq!(errs, 0, "no success after a failure"),
                Err(Error::StackOverflow) => errs += 1,
                Err(e) => panic!("{e}"),
            }
        }
        assert!(errs >= 4, "limit must trip");
        // the env is still usable and v is still a (bounded) value
        assert_eq!(rep(&env, "(+ 1 1)").unwrap(), "2");
        assert!(rep(&env, "v").is_ok());
        drop(env);
    });
}

#[test]
fn closure_wrapping_depth_limit() {
    big_stack(|| {
        let env = Env::new();
        rep(
            &env,
            "(defn wrap [n f] (if (zero? n) f (wrap (dec n) (fn [] f))))",
        )
        .unwrap();
        rep(&env, "(def w (fn [] 1))").unwrap();
        let mut errs = 0;
        for _ in 0..6 {
            match rep(&env, "(def w (wrap 100 w))") {
                Ok(_) => assert_eq!(errs, 0),
                Err(Error::StackOverflow) => errs += 1,
                Err(e) => panic!("{e}"),
            }
        }
        assert!(errs >= 4);
        assert_eq!(rep(&env, "(+ 1 1)").unwrap(), "2");
        drop(env);
    });
}

#[test]
fn sharing_not_copying() {
    big_stack(|| {
        let env = Env::new();
        rep(
            &env,
            "(defn dbl [n v] (if (zero? n) v (dbl (dec n) [v v])))",
        )
        .unwrap();
        let start = std::time::Instant::now();
        let f = calc_core::read("(dbl 20 1)").unwrap();
        let v = eval(&f, &env).unwrap();
        assert_eq!(v.depth(), 20);
        assert!(start.elapsed().as_secs() < 5, "took {:?}", start.elapsed());
        // cloning and comparing shared values is pointer-fast
        let w = v.clone();
        assert!(v == w);
    });
}

#[test]
fn redefinition_is_seen_through_the_var() {
    let env = Env::new();
    rep(&env, "(defn f [] 1)").unwrap();
    rep(&env, "(defn g [] (f))").unwrap();
    assert_eq!(rep(&env, "(g)").unwrap(), "1");
    rep(&env, "(defn f [] 2)").unwrap();
    assert_eq!(rep(&env, "(g)").unwrap(), "2");
    // an old value of the function still works and still calls through the var
    rep(&env, "(def old g)").unwrap();
    rep(&env, "(defn f [] 3)").unwrap();
    assert_eq!(rep(&env, "(old)").unwrap(), "3");
}

#[test]
fn local_shadows_macro_but_not_special_forms() {
    let env = Env::new();
    assert_eq!(rep(&env, "((fn [defn] (defn 1 2)) +)").unwrap(), "3");
    // special forms still win over locals
    assert_eq!(rep(&env, "((fn [if] (if true 1 2)) +)").unwrap(), "1");
    assert_eq!(rep(&env, "((fn [def] (def y 5)) +)").unwrap(), "#'user/y");
}

#[test]
fn def_of_def_does_not_panic() {
    let env = Env::new();
    assert!(rep(&env, "(def x (def x 1))").is_ok());
    assert!(rep(&env, "x").is_ok());
    assert!(rep(&env, "(def x (def x (def x 1)))").is_ok());
}

#[test]
fn defn_labels_print_and_arity() {
    let env = Env::new();
    rep(&env, "(defn fact [n] n)").unwrap();
    assert_eq!(rep(&env, "fact").unwrap(), "#function[fact]");
    let m = match rep(&env, "(fact)") {
        Err(Error::Eval(m)) => m,
        o => panic!("{o:?}"),
    };
    assert_eq!(m, "Wrong number of args (0) passed to: fact");
    assert_eq!(rep(&env, "(fn [])").unwrap(), "#function[fn]");
    rep(&env, "(def h (fn []))").unwrap();
    assert_eq!(rep(&env, "h").unwrap(), "#function[h]");
    // an alias shares the fn, so it keeps its label
    rep(&env, "(def alias fact)").unwrap();
    assert_eq!(rep(&env, "alias").unwrap(), "#function[fact]");
}

#[test]
fn def_path_and_arg_path_hit_the_limit_safely() {
    big_stack(|| {
        let env = Env::new();
        rep(&env, "(defn d [n] (def z (d n)))").unwrap();
        rep(&env, "(defn a [n] (+ 1 (a n)))").unwrap();
        rep(&env, "(defn v [n] [(v n)])").unwrap();
        for src in ["(d 1)", "(a 1)", "(v 1)"] {
            match rep(&env, src) {
                Err(Error::StackOverflow) => {}
                o => panic!("{src}: {o:?}"),
            }
        }
    });
}

// ---- Round 3: shared names/bodies, iterative frame drop, output caps, shadowing.

#[test]
fn long_frame_chain_drops_iteratively() {
    // A plain 2 MB test thread: a recursive Drop would overflow long before 200k links.
    let mut l: calc_core::Locals = None;
    for _ in 0..200_000 {
        l = Some(Gc::new(calc_core::Frame::new(
            vec![("x".into(), Value::Int(1))],
            l,
        )));
    }
    drop(l);
}

#[test]
fn wide_self_recursion_is_a_depth_error() {
    big_stack(|| {
        let env = Env::new();
        let ps: Vec<String> = (1..=25).map(|i| format!("p{i}")).collect();
        let defn = format!("(defn w [{}] (w {}))", ps.join(" "), ps.join(" "));
        rep(&env, &defn).unwrap();
        let args: Vec<String> = (1..=25).map(|i| i.to_string()).collect();
        match rep(&env, &format!("(w {})", args.join(" "))) {
            Err(Error::StackOverflow) => {}
            o => panic!("{o:?}"),
        }
        assert_eq!(rep(&env, "(+ 1 1)").unwrap(), "2");
    });
}

#[test]
fn printing_a_shared_dag_is_capped_and_fast() {
    use calc_core::printer::MAX_PRINT_CHARS;
    big_stack(|| {
        let env = Env::new();
        rep(&env, "(defn d [v n] (if (zero? n) v (d [v v] (dec n))))").unwrap();
        let start = std::time::Instant::now();
        let s = rep(&env, "(d 0 40)").unwrap();
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        assert_eq!(s.chars().count(), MAX_PRINT_CHARS);
        assert!(s.ends_with("..."));
        // values that fit exactly are not cut
        let fits = rep(&env, "(d 0 3)").unwrap();
        assert_eq!(fits, "[[[0 0] [0 0]] [[0 0] [0 0]]]");
    });
}

#[test]
fn print_cap_boundaries() {
    use calc_core::printer::MAX_PRINT_CHARS;
    let env = Env::new();
    // a vector of n ones prints as 2n+1 chars ("[1 1 ... 1]")
    let v = |n: usize| format!("[{}]", vec!["1"; n].join(" "));
    let under = rep(&env, &v(511)).unwrap();
    assert_eq!(under.len(), 1023);
    assert!(!under.ends_with("..."));
    // exactly MAX_PRINT_CHARS chars is printed whole
    let src = format!("[{} 10]", vec!["1"; 510].join(" "));
    let exact = rep(&env, &src).unwrap();
    assert_eq!(exact.len(), MAX_PRINT_CHARS);
    assert_eq!(exact, src);
    // one more char is cut
    let src = format!("[{} 100]", vec!["1"; 510].join(" "));
    let cut = rep(&env, &src).unwrap();
    assert_eq!(cut.len(), MAX_PRINT_CHARS);
    assert!(cut.ends_with("..."));
    let over = rep(&env, &v(600)).unwrap();
    assert_eq!(over.len(), MAX_PRINT_CHARS);
    assert!(over.ends_with("..."));
    assert!(over.starts_with("[1 1 1"));
}

#[test]
fn shadowing_macros_and_fn_by_locals_and_vars() {
    let env = Env::new();
    assert_eq!(rep(&env, "((fn [fn] (fn 1 2)) +)").unwrap(), "3");
    assert_eq!(rep(&env, "((fn [defn] (defn 1 2)) +)").unwrap(), "3");
    // a user var shadows the macro and `fn`
    let env2 = Env::new();
    rep(&env2, "(def defn +)").unwrap();
    assert_eq!(rep(&env2, "(defn 1 2)").unwrap(), "3");
    let env3 = Env::new();
    rep(&env3, "(def fn +)").unwrap();
    assert_eq!(rep(&env3, "(fn 1 2)").unwrap(), "3");
    // def and if are true special forms
    let env4 = Env::new();
    rep(&env4, "(def if +)").unwrap_or_default();
    assert_eq!(rep(&env4, "(if true 1 2)").unwrap(), "1");
}

#[test]
fn defn_is_hygienic() {
    let env = Env::new();
    rep(&env, "(def fn +)").unwrap();
    rep(&env, "(defn sq [x] (* x x))").unwrap();
    assert_eq!(rep(&env, "(sq 3)").unwrap(), "9");
    let env2 = Env::new();
    assert_eq!(
        rep(&env2, "((fn [fn] (defn h [y] y)) 1)").unwrap(),
        "#'user/h"
    );
    assert_eq!(rep(&env2, "(h 4)").unwrap(), "4");
}

#[test]
fn bigint_size_cap_is_too_big_not_oom() {
    use calc_core::numbers::MAX_BIGINT_BITS;
    assert_eq!(MAX_BIGINT_BITS, 16384);
    let env = Env::new();
    rep(
        &env,
        "(defn sq [n x] (if (zero? n) x (sq (dec n) (* x x))))",
    )
    .unwrap();
    // 99999^(2^3) is small and fine
    assert!(rep(&env, "(sq 3 99999)").unwrap().ends_with('N'));
    match rep(&env, "(sq 13 99999)") {
        Err(Error::Eval(m)) => assert!(m.contains("too big"), "{m}"),
        o => panic!("{o:?}"),
    }
    let too_big = |src: &str| match rep(&env, src) {
        Err(Error::Eval(m)) => assert!(m.contains("too big"), "{src}: {m}"),
        o => panic!("{src}: {o:?}"),
    };
    too_big("(sq 14 3)");
    // x = 2^16383 (16384 bits, the largest power of two allowed), built from allowed factors.
    rep(
        &env,
        "(def x (* (sq 13 2) (sq 12 2) (sq 11 2) (sq 10 2) (sq 9 2) (sq 8 2) (sq 7 2) \
         (sq 6 2) (sq 5 2) (sq 4 2) (sq 3 2) (sq 2 2) (sq 1 2) (sq 0 2)))",
    )
    .unwrap();
    // top = 2^16384 - 1: exactly MAX_BIGINT_BITS bits, allowed; prints clipped.
    rep(&env, "(def top (+ x (dec x)))").unwrap();
    let shown = rep(&env, "top").unwrap();
    assert!(shown.len() <= 1024 && shown.ends_with("..."), "{shown}");
    // Every op obeys the same cap one step past it.
    too_big("(inc top)");
    too_big("(inc' top)");
    too_big("(+ x x)");
    too_big("(* x 2)");
    too_big("(dec (- top))");
    too_big("(- 0 top 1)");
    too_big("(* (sq 13 3) (sq 13 3))");
    // Under the cap, mixed ops still work.
    assert!(rep(&env, "(dec top)").unwrap().ends_with("..."));
}

#[test]
fn reader_rejects_literals_over_the_bigint_cap() {
    let env = Env::new();
    // 2^16384 has 4933 digits; 5000 nines is over the cap.
    let src = "9".repeat(5000);
    match rep(&env, &src) {
        Err(Error::Read(m)) => assert!(m.contains("too big"), "{m}"),
        o => panic!("{o:?}"),
    }
    // 4900 nines (~16277 bits) is allowed.
    assert!(rep(&env, &"9".repeat(4900)).unwrap().ends_with("..."));
}

// ---- Rev 5, lane L3: atoms, prelude, cancel/busy hooks (CONTRACTS §14.4) ----

use std::cell::Cell;

fn ok(env: &Env, src: &str) -> String {
    rep(env, src).unwrap_or_else(|e| panic!("{src}: {e}"))
}
fn bad(env: &Env, src: &str) -> String {
    match rep(env, src) {
        Err(Error::Eval(m)) => m,
        o => panic!("{src}: expected eval error, got {o:?}"),
    }
}

#[test]
fn atom_basics() {
    let env = Env::new();
    ok(&env, "(def a (atom 0))");
    assert_eq!(ok(&env, "(deref a)"), "0");
    assert_eq!(ok(&env, "(reset! a 7)"), "7");
    assert_eq!(ok(&env, "(deref a)"), "7");
    assert_eq!(ok(&env, "(swap! a + 5)"), "12");
    assert_eq!(ok(&env, "(swap! a inc)"), "13");
    assert_eq!(ok(&env, "(swap! a - 1 2)"), "10");
    assert_eq!(ok(&env, "a"), "#atom[10]");
    assert_eq!(ok(&env, "(deref (atom [1 2]))"), "[1 2]");
    // An atom is a value with identity: a second name sees the same place.
    ok(&env, "(def b a)");
    ok(&env, "(reset! b 99)");
    assert_eq!(ok(&env, "(deref a)"), "99");
}

#[test]
fn swap_with_closures_and_builtin_values() {
    let env = Env::new();
    ok(&env, "(def a (atom 3))");
    ok(&env, "(defn dbl [x] (* x 2))");
    assert_eq!(ok(&env, "(swap! a dbl)"), "6");
    assert_eq!(ok(&env, "(swap! a (fn [x y z] (+ x y z)) 10 20)"), "36");
    assert_eq!(ok(&env, "(swap! a *' 2)"), "72");
    assert_eq!(ok(&env, "(swap! a (fn [x] 5))"), "5");
    // Atom built-ins work as `f` too.
    ok(&env, "(def c (atom 1))");
    assert_eq!(ok(&env, "(swap! c atom)"), "#atom[1]");
    assert_eq!(ok(&env, "(deref (deref c))"), "1");
}

#[test]
fn atom_errors_leave_the_atom_unchanged() {
    let env = Env::new();
    ok(&env, "(def a (atom 5))");
    assert_eq!(
        bad(&env, "(swap! a (fn [x] (undefined x)))"),
        "Unable to resolve symbol: undefined"
    );
    assert_eq!(ok(&env, "(deref a)"), "5");
    assert_eq!(
        bad(&env, "(swap! a (fn [x y] x))"),
        "Wrong number of args (1) passed to: fn"
    );
    assert_eq!(ok(&env, "(deref a)"), "5");
    assert_eq!(bad(&env, "(swap! a 3)"), "not a function");
    assert_eq!(ok(&env, "(deref a)"), "5");
    assert_eq!(bad(&env, "(swap! a + [1])"), "+ expects numbers");
    assert_eq!(ok(&env, "(deref a)"), "5");
    assert_eq!(bad(&env, "(deref 5)"), "deref expects an atom");
    assert_eq!(bad(&env, "(deref [1])"), "deref expects an atom");
    assert_eq!(bad(&env, "(reset! 5 1)"), "reset! expects an atom");
    assert_eq!(bad(&env, "(swap! 5 inc)"), "swap! expects an atom");
    assert_eq!(
        bad(&env, "(atom)"),
        "Wrong number of args (0) passed to: atom"
    );
    assert_eq!(
        bad(&env, "(atom 1 2)"),
        "Wrong number of args (2) passed to: atom"
    );
    assert_eq!(
        bad(&env, "(deref)"),
        "Wrong number of args (0) passed to: deref"
    );
    assert_eq!(
        bad(&env, "(reset! a)"),
        "Wrong number of args (1) passed to: reset!"
    );
    assert_eq!(
        bad(&env, "(swap! a)"),
        "Wrong number of args (1) passed to: swap!"
    );
    assert_eq!(
        bad(&env, "(swap!)"),
        "Wrong number of args (0) passed to: swap!"
    );
}

#[test]
fn self_referencing_atom_is_bounded() {
    big_stack(|| {
        let env = Env::new();
        ok(&env, "(def a (atom 0))");
        ok(&env, "(reset! a [a])");
        let shown = ok(&env, "a");
        assert!(shown.starts_with("#atom[[#atom[["), "{shown}");
        assert!(shown.len() <= 1100, "{shown}");
        let _ = ok(&env, "(deref a)");
        let _ = ok(&env, "[a a]");
        ok(&env, "(swap! a (fn [x] [a x]))");
        let _ = ok(&env, "a");
        // The cycle is never freed (accepted, like vars); dropping must not hang or panic.
        drop(env);
    });
}

#[test]
fn prelude_memory_end_to_end() {
    let env = Env::with_prelude();
    assert_eq!(ok(&env, "(deref m)"), "0");
    assert_eq!(ok(&env, "(m+ 5)"), "5");
    assert_eq!(ok(&env, "(deref m)"), "5");
    assert_eq!(ok(&env, "(m+ 3)"), "3");
    assert_eq!(ok(&env, "(deref m)"), "8");
    assert_eq!(ok(&env, "(m- 2)"), "2");
    assert_eq!(ok(&env, "(deref m)"), "6");
    assert_eq!(ok(&env, "(mc)"), "0");
    assert_eq!(ok(&env, "(deref m)"), "0");
    assert_eq!(ok(&env, "m"), "#atom[0]");
}

#[test]
fn prelude_forms_all_evaluate() {
    // Every PRELUDE line must read and evaluate: with_prelude swallows a failure rather than
    // panic, so this test is what catches a broken prelude.
    let env = Env::new();
    let mut n = 0;
    for line in calc_core::prelude::PRELUDE
        .lines()
        .filter(|l| !l.trim().is_empty())
    {
        rep(&env, line).unwrap_or_else(|e| panic!("prelude form failed: {line}: {e}"));
        n += 1;
    }
    assert!(n >= 4);
    let p = Env::with_prelude();
    for name in ["m", "m+", "m-", "mc"] {
        assert!(env.var(name).is_some(), "{name}");
        assert!(p.var(name).is_some(), "{name}");
    }
    assert!(Env::new().var("m").is_none());
}

#[test]
fn env_clones_share_memory() {
    let env = Env::with_prelude();
    let c = env.clone();
    ok(&env, "(m+ 4)");
    assert_eq!(ok(&c, "(deref m)"), "4");
}

#[test]
fn cancel_hook_polls_every_256_steps() {
    let env = Env::new();
    let polls = Gc::new(Cell::new(0u32));
    let p = polls.clone();
    env.set_hooks(
        Gc::new(move || {
            p.set(p.get() + 1);
            false
        }),
        Gc::new(|| {}),
    );
    ok(&env, "(+ 1 2)");
    assert_eq!(polls.get(), 0, "a short eval never polls");
    ok(&env, "(defn f [n] (if (zero? n) 0 (f (dec n))))");
    assert_eq!(ok(&env, "(f 100)"), "0");
    assert!(polls.get() >= 1, "{}", polls.get());
    // Each top-level eval restarts the count.
    polls.set(0);
    ok(&env, "(+ 1 2)");
    assert_eq!(polls.get(), 0);
}

#[test]
fn cancel_aborts_cleanly_and_state_is_intact() {
    let env = Env::with_prelude();
    let stop = Gc::new(Cell::new(false));
    let s = stop.clone();
    env.set_hooks(Gc::new(move || s.get()), Gc::new(|| {}));
    ok(&env, "(def a (atom 1))");
    ok(&env, "(defn spin [n] (if (zero? n) 0 (spin (dec n))))");
    ok(&env, "(defn slow [x] (spin 120) (inc x))");
    assert_eq!(ok(&env, "(swap! a slow)"), "2");
    stop.set(true);
    assert_eq!(bad(&env, "(swap! a slow)"), "cancelled");
    assert_eq!(bad(&env, "(m+ (spin 100))"), "cancelled");
    stop.set(false);
    assert_eq!(
        ok(&env, "(deref a)"),
        "2",
        "a cancelled swap! must not store"
    );
    assert_eq!(ok(&env, "(deref m)"), "0");
    assert_eq!(ok(&env, "(swap! a slow)"), "3");
    assert_eq!(ok(&env, "(m+ 5)"), "5");
}

#[test]
fn cancel_stops_a_runaway() {
    let env = Env::new();
    let n = Gc::new(Cell::new(0u32));
    let c = n.clone();
    env.set_hooks(
        Gc::new(move || {
            c.set(c.get() + 1);
            c.get() >= 3
        }),
        Gc::new(|| {}),
    );
    ok(&env, "(defn spin [n] (if (zero? n) 0 (spin (inc n))))");
    assert_eq!(bad(&env, "(spin 1)"), "cancelled");
    assert_eq!(n.get(), 3);
}

#[test]
fn busy_fires_once_after_2048_steps() {
    let env = Env::new();
    let busy = Gc::new(Cell::new(0u32));
    let b = busy.clone();
    env.set_hooks(Gc::new(|| false), Gc::new(move || b.set(b.get() + 1)));
    ok(&env, "(+ 1 2)");
    assert_eq!(busy.get(), 0);
    // Many steps, flat in depth: each `(+ 1 1)` is 4 steps.
    let long = format!("[{}]", "(+ 1 1) ".repeat(300));
    ok(&env, &long);
    assert_eq!(busy.get(), 0, "1200 steps: under the threshold");
    let longer = format!("[{}]", "(+ 1 1) ".repeat(700));
    ok(&env, &longer);
    assert_eq!(busy.get(), 1, "once, not once per 256 steps");
    ok(&env, &longer);
    assert_eq!(busy.get(), 2, "once per top-level eval");
}

#[test]
fn clear_hooks_and_no_hooks() {
    let env = Env::new();
    env.set_hooks(Gc::new(|| true), Gc::new(|| {}));
    let long = format!("[{}]", "(+ 1 1) ".repeat(400));
    assert_eq!(bad(&env, &long), "cancelled");
    env.clear_hooks();
    ok(&env, &long);
    ok(&Env::new(), &long);
}

#[test]
fn swap_recursion_hits_the_depth_limit_not_the_stack() {
    big_stack(|| {
        let env = Env::new();
        ok(&env, "(def a (atom 0))");
        ok(&env, "(defn g [x] (swap! a g))");
        assert_eq!(rep(&env, "(g 1)"), Err(Error::StackOverflow));
        assert_eq!(ok(&env, "(deref a)"), "0");
        assert_eq!(ok(&env, "(inc 1)"), "2");
    });
}

#[test]
fn atom_holding_itself_prints_bounded() {
    big_stack(|| {
        let env = Env::new();
        ok(&env, "(def a (atom 0))");
        ok(&env, "(reset! a a)");
        let shown = ok(&env, "a");
        assert!(shown.len() <= 1100, "{}", shown.len());
    });
}

#[test]
fn long_atom_chain_drops_without_overflow() {
    big_stack(|| {
        let env = Env::new();
        ok(&env, "(def a (atom 0))");
        for _ in 0..20_000 {
            ok(&env, "(swap! a atom)");
        }
        drop(env);
    });
}

/// The reader additions of the compat audit, read and evaluated: `#()`, `#_`, `^meta`.
#[test]
fn reader_compat_forms_evaluate() {
    let env = Env::new();
    let run = |src: &str| {
        let f = calc_core::read(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        ev(&f, &env)
    };
    assert_eq!(run("(#(+ % 1) 41)"), Value::Int(42));
    assert_eq!(run("(#(- %2 %1) 1 10)"), Value::Int(9));
    assert_eq!(run("(#(count %&) 1 2 3)"), Value::Int(3));
    assert_eq!(run("(#(+ %1 (count %&)) 5 :a :b)"), Value::Int(7));
    assert_eq!(run("(+ 1 #_ 100 2)"), Value::Int(3));
    assert_eq!(run("(do (def ^:private secret 5) secret)"), Value::Int(5));
    assert_eq!(
        run("(+ #?(:clj 100 :plisp 1) #?(:cljs 7) #?@(:plisp [2 3]))"),
        Value::Int(6)
    );
}
