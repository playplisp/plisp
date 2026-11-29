//! Lane R: reader and printer, exercised directly (no eval). Contract: docs/CONTRACTS.md §11.2.
use calc_core::{Form, Value, print, read};
use proptest::prelude::*;

fn sym(s: &str) -> Form {
    Form::Symbol(s.into())
}

#[test]
fn extra_reader_cases() {
    assert_eq!(
        read("[1,2]"),
        Ok(Form::Vector((vec![Form::Int(1), Form::Int(2)]).into()))
    );
    assert!(is_read_err("a[b]"));
    assert!(is_read_err("x]"));
    assert_eq!(read("-nil"), Ok(sym("-nil")));
    assert_eq!(read("true'"), Ok(sym("true'")));
    assert_eq!(read("nil?"), Ok(sym("nil?")));
    match read("[1") {
        Err(calc_core::Error::Read(m)) => assert_eq!(m, "EOF while reading vector"),
        other => panic!("{other:?}"),
    }
    match read("(1") {
        Err(calc_core::Error::Read(m)) => assert_eq!(m, "EOF while reading list"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn printer_fn_var_and_depth() {
    use calc_core::{Closure, Var};
    use std::cell::RefCell;
    use std::rc::Rc;
    let named = Value::Fn(Rc::new(
        Closure::new(Some("fact".into()), Vec::new().into(), None).unwrap(),
    ));
    let anon = Value::Fn(Rc::new(
        Closure::new(None, Vec::new().into(), None).unwrap(),
    ));
    assert_eq!(print(&named), "#function[fact]");
    assert_eq!(print(&anon), "#function[fn]");
    let var = Value::Var(Rc::new(Var {
        ns: "user".into(),
        name: "x".into(),
        root: RefCell::new(Some(Value::Int(1))),
        dynamic: core::cell::Cell::new(false),
        meta: Default::default(),
    }));
    assert_eq!(print(&var), "#'user/x");

    let mut v = Value::Int(1);
    for _ in 0..100 {
        v = Value::vector(vec![v]).unwrap();
    }
    let s = print(&v);
    assert_eq!(s, format!("{}#{}", "[".repeat(64), "]".repeat(64)));
    let mut ok = Value::Int(1);
    for _ in 0..64 {
        ok = Value::vector(vec![ok]).unwrap();
    }
    assert_eq!(print(&ok), format!("{}1{}", "[".repeat(64), "]".repeat(64)));
}

fn is_read_err(s: &str) -> bool {
    matches!(read(s), Err(e) if e.kind() == "read")
}

#[test]
fn literals() {
    assert_eq!(read("nil"), Ok(Form::Nil));
    assert_eq!(read("true"), Ok(Form::Bool(true)));
    assert_eq!(read(" false "), Ok(Form::Bool(false)));
    assert_eq!(read("nilx"), Ok(sym("nilx")));
    assert_eq!(read("true?"), Ok(sym("true?")));
}

#[test]
fn symbols() {
    for s in [
        "zero?", "*'", "inc'", "-'", "dec'", "+'", "fact", "adder", "fact2",
    ] {
        assert_eq!(read(s), Ok(sym(s)), "{s}");
    }
}

#[test]
fn vectors() {
    assert_eq!(read("[]"), Ok(Form::Vector(vec![].into())));
    assert_eq!(
        read("[1 (+ 1 1) 3]"),
        Ok(Form::Vector(
            (vec![
                Form::Int(1),
                Form::List((vec![sym("+"), Form::Int(1), Form::Int(1)]).into()),
                Form::Int(3)
            ])
            .into()
        ))
    );
    assert_eq!(
        read("[[1] [] ([nil])]"),
        Ok(Form::Vector(
            (vec![
                Form::Vector(vec![Form::Int(1)].into()),
                Form::Vector(vec![].into()),
                Form::List(vec![Form::Vector(vec![Form::Nil].into())].into()),
            ])
            .into()
        ))
    );
}

#[test]
fn brackets_are_delimiters() {
    assert_eq!(
        read("(a[b]c)"),
        Ok(Form::List(
            (vec![sym("a"), Form::Vector(vec![sym("b")].into()), sym("c")]).into()
        ))
    );
    assert!(is_read_err("[1 2]x"));
    assert_eq!(read("[1,2]"), read("[1 2]"));
}

#[test]
fn mismatched_and_unmatched() {
    for s in [
        "(]", "[)", "[1 2)", "(1 2]", "[", "]", "[1", "[1]]", "([)]", "[(])", "(1 [2)",
    ] {
        assert!(is_read_err(s), "{s:?}");
    }
}

#[test]
fn depth_limit_counts_lists_and_vectors() {
    let nest = |n: usize, mixed: bool| {
        let mut open = String::new();
        let mut close = String::new();
        for i in 0..n {
            if mixed && i % 2 == 1 {
                open.push('[');
                close.insert(0, ']');
            } else {
                open.push('(');
                close.insert(0, ')');
            }
        }
        format!("{open}{close}")
    };
    assert!(read(&nest(256, false)).is_ok());
    assert!(is_read_err(&nest(257, false)));
    assert!(read(&nest(256, true)).is_ok());
    assert!(is_read_err(&nest(257, true)));
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(is_read_err(&deep));
}

#[test]
fn transcript_forms_read() {
    for s in [
        "(if true 1 2)",
        "(if nil 1 2)",
        "(if false 1)",
        "nil",
        "true",
        "[1 (+ 1 1) 3]",
        "(def x 42)",
        "(def x (+ x 1))",
        "((fn [x] (*' x x)) 7)",
        "(def adder (fn [a] (fn [b] (+ a b))))",
        "((adder 2) 3)",
        "((fn []))",
        "((fn [a] 1 2 a) 3)",
        "((fn [a] a))",
        "(zero? (- 9223372036854775808 9223372036854775808))",
        "(*')",
        "(*' 9223372036854775807 2)",
        "(- -9223372036854775808 1)",
        "(inc 9223372036854775807)",
        "(dec 9223372036854775808)",
        "(-)",
        "(inc nil)",
        "(defn fact [n] (if (zero? n) 1 (*' n (fact (dec n)))))",
        "(fact 30)",
        "(fact)",
        "(nope 1)",
        "(defn fact2 [n] (if (zero? n) 1 (* n (fact2 (dec n)))))",
        "((fn f [n] (if (zero? n) 0 (f (dec n)))) 5)",
        "(defn spin [n] (spin n))",
    ] {
        assert!(read(s).is_ok(), "{s}");
    }
    assert_eq!(
        read("(defn fact [n] (if (zero? n) 1 (*' n (fact (dec n)))))"),
        Ok(Form::List(
            (vec![
                sym("defn"),
                sym("fact"),
                Form::Vector(vec![sym("n")].into()),
                Form::List(
                    (vec![
                        sym("if"),
                        Form::List((vec![sym("zero?"), sym("n")]).into()),
                        Form::Int(1),
                        Form::List(
                            (vec![
                                sym("*'"),
                                sym("n"),
                                Form::List(
                                    (vec![
                                        sym("fact"),
                                        Form::List((vec![sym("dec"), sym("n")]).into())
                                    ])
                                    .into()
                                ),
                            ])
                            .into()
                        ),
                    ])
                    .into()
                ),
            ])
            .into()
        ))
    );
}

#[test]
fn printer() {
    assert_eq!(print(&Value::Nil), "nil");
    assert_eq!(print(&Value::Bool(true)), "true");
    assert_eq!(print(&Value::Bool(false)), "false");
    assert_eq!(print(&Value::Int(-7)), "-7");
    assert_eq!(
        print(&Value::BigInt(
            num_bigint::BigInt::from(9223372036854775807i64) + 1
        )),
        "9223372036854775808N"
    );
    assert_eq!(print(&Value::Builtin("+")), "#function[+]");
    assert_eq!(print(&Value::list(vec![]).unwrap()), "()");
    assert_eq!(print(&Value::vector(vec![]).unwrap()), "[]");
    let v = Value::vector(vec![
        Value::Int(1),
        Value::list(vec![
            Value::Nil,
            Value::vector(vec![Value::Bool(true)]).unwrap(),
        ])
        .unwrap(),
        Value::vector(vec![]).unwrap(),
    ])
    .unwrap();
    assert_eq!(print(&v), "[1 (nil [true]) []]");
}

fn bi(n: i64) -> num_bigint::BigInt {
    num_bigint::BigInt::from(n)
}

/// `bi`, boxed, as the reader's number forms hold it.
fn bb(n: i64) -> Box<num_bigint::BigInt> {
    Box::new(bi(n))
}

#[test]
fn ratio_literals() {
    assert_eq!(read("3/4"), Ok(Form::Ratio(bb(3), bb(4))));
    assert_eq!(read("-3/4"), Ok(Form::Ratio(bb(-3), bb(4))));
    assert_eq!(read("+3/4"), Ok(Form::Ratio(bb(3), bb(4))));
    assert_eq!(read("2/4"), Ok(Form::Ratio(bb(2), bb(4))));
    assert_eq!(read("3/0"), Ok(Form::Ratio(bb(3), bb(0))));
    assert_eq!(read("/"), Ok(sym("/")));
    // A qualified symbol since CLJ1-T2 (CONTRACTS §17.2 replaces §14.1's "no `/` in symbols").
    assert_eq!(read("a/b"), Ok(sym("a/b")));
    for s in [
        "3/", "/4", "3/-4", "3/4/5", "3/4.5", "3.5/4", "-/4", "3/4E2", "x/",
    ] {
        assert!(is_read_err(s), "{s:?}");
    }
    assert_eq!(
        read("(/ 1 2)"),
        Ok(Form::List(
            (vec![sym("/"), Form::Int(1), Form::Int(2)]).into()
        ))
    );
}

#[test]
fn decimal_literals() {
    assert_eq!(read("0.1"), Ok(Form::Decimal(bb(1), 1)));
    assert_eq!(read("-2.49"), Ok(Form::Decimal(bb(-249), 2)));
    assert_eq!(read("010.5"), Ok(Form::Decimal(bb(105), 1)));
    assert_eq!(read("6.022E23"), Ok(Form::Decimal(bb(6022), -20)));
    assert_eq!(read("1E-3"), Ok(Form::Decimal(bb(1), 3)));
    assert_eq!(read("2E+3"), Ok(Form::Decimal(bb(2), -3)));
    assert_eq!(read("1.50"), Ok(Form::Decimal(bb(150), 2)));
    for s in [
        ".5", "5.", "-.5", "1E", "1E-", "1E+", "1e5", "1.E3", "1.5E", "1E2E3", "1.2.3", "1a",
        "0.5x",
    ] {
        assert!(is_read_err(s), "{s:?}");
    }
    assert_eq!(read("-"), Ok(sym("-")));
    assert_eq!(read("."), Ok(sym(".")));
    assert_eq!(read("+.x"), Ok(sym("+.x")));
}

#[test]
fn too_big_literals() {
    // Scale is not the reader's call: these read, and `Value::decimal` decides at eval.
    for s in [
        "1E4097",
        "1E-4097",
        "0E5000",
        "100E-4097",
        "1.5E99999999999999999999",
    ] {
        assert!(matches!(read(s), Ok(Form::Decimal(..))), "{s}");
    }
    assert_eq!(read("0E5000"), Ok(Form::Decimal(bb(0), -5000)));
    let zeros = "0".repeat(4097);
    assert!(matches!(read(&format!("1.{zeros}")), Ok(Form::Decimal(..))));
    for huge in [
        "9".repeat(6000),
        format!("{}1", "0".repeat(100)) + &"9".repeat(5000),
    ] {
        for s in [
            format!("{huge}.5"),
            format!("{huge}/3"),
            format!("3/{huge}"),
            format!("{huge}E2"),
        ] {
            match read(&s) {
                Err(calc_core::Error::Read(m)) => assert_eq!(m, "too big"),
                other => panic!("{other:?}"),
            }
        }
    }
    for s in ["9".repeat(6000), "7".repeat(6000).replacen('7', "07", 1)] {
        match read(&s) {
            Err(calc_core::Error::Read(m)) => assert_eq!(m, "too big"),
            other => panic!("{other:?}"),
        }
    }
    // Leading zeros do not count toward the length bound.
    let padded = format!("{}5", "0".repeat(6000));
    assert!(read(&format!("{padded}.5")).is_ok());
    assert!(read(&format!("3/{padded}")).is_ok());
}

#[test]
fn at_terminates_a_token() {
    let d = |f| Form::List((vec![sym("deref"), f]).into());
    assert_eq!(
        read("(+ 5@m)"),
        Ok(Form::List(
            (vec![sym("+"), Form::Int(5), d(sym("m"))]).into()
        ))
    );
    assert_eq!(
        read("(f ans@m)"),
        Ok(Form::List((vec![sym("f"), sym("ans"), d(sym("m"))]).into()))
    );
    assert_eq!(
        read("(@m@m)"),
        Ok(Form::List((vec![d(sym("m")), d(sym("m"))]).into()))
    );
    assert_eq!(
        read("(f 1@m a@b)"),
        Ok(Form::List(
            (vec![sym("f"), Form::Int(1), d(sym("m")), sym("a"), d(sym("b"))]).into()
        ))
    );
    assert!(is_read_err("5@m"));
}

#[test]
fn deref_reader() {
    let d = |f| Form::List((vec![sym("deref"), f]).into());
    assert_eq!(read("@x"), Ok(d(sym("x"))));
    assert_eq!(read("@@x"), Ok(d(d(sym("x")))));
    assert_eq!(
        read("@(f 1)"),
        Ok(d(Form::List((vec![sym("f"), Form::Int(1)]).into())))
    );
    assert_eq!(read("(+ @a 1)").is_ok(), true);
    assert!(is_read_err("@"));
    assert!(is_read_err("(@)"));
    assert!(is_read_err("[@]"));
    assert!(is_read_err(&"@".repeat(100_000)));
}

#[test]
fn printer_exact_numbers() {
    let dec = |u: i64, s: i64| Value::decimal(bi(u), s, false).unwrap();
    assert_eq!(print(&Value::ratio(bi(7), bi(4)).unwrap()), "7/4");
    assert_eq!(print(&Value::ratio(bi(-3), bi(4)).unwrap()), "-3/4");
    assert_eq!(print(&dec(1, 3)), "0.001");
    assert_eq!(print(&dec(5, 3)), "0.005");
    assert_eq!(print(&dec(105, -1)), "1050");
    assert_eq!(print(&dec(-5, 1)), "-0.5");
    assert_eq!(print(&dec(10044, -20)), "1004400000000000000000000");
    assert_eq!(print(&dec(15, 1)), "1.5");
    assert_eq!(
        print(&Value::decimal(bi(333333333333), 12, true).unwrap()),
        "0.333333333333"
    );
    let a = Value::atom(Value::Int(3));
    assert_eq!(print(&a), "#atom[3]");
    assert_eq!(print(&Value::atom(a.clone())), "#atom[#atom[3]]");
    assert_eq!(
        print(&Value::atom(Value::vector(vec![Value::Int(1)]).unwrap())),
        "#atom[[1]]"
    );
}

#[test]
fn printer_self_containing_atom_is_bounded() {
    let a = Value::atom(Value::Nil);
    if let Value::Atom(cell) = &a {
        *cell.borrow_mut() = a.clone();
    }
    let s = print(&a);
    // 64 atom levels deep, then the `#` elision, then the 64 closing brackets.
    assert_eq!(s, format!("{}#{}", "#atom[".repeat(64), "]".repeat(64)));
}

proptest! {
    #[test]
    fn reader_never_panics_numeric_tokens(s in "[-+0-9./E@ a()\\[\\]]{0,24}") {
        let _ = read(&s);
    }

    #[test]
    fn ratio_roundtrip(n in any::<i64>(), d in 1i64..=i64::MAX) {
        let text = format!("{n}/{d}");
        let f = read(&text).unwrap();
        prop_assert_eq!(&f, &Form::Ratio(bb(n), bb(d)));
        let v = Value::ratio(bi(n), bi(d)).unwrap();
        let printed = print(&v);
        if let Ok(Form::Ratio(a, b)) = read(&printed) {
            prop_assert_eq!(Value::ratio(*a, *b).unwrap(), v);
        } else {
            // normalized to an integer
            prop_assert_eq!(read(&printed), Ok(Form::Int(n / d)));
        }
    }

    #[test]
    fn decimal_roundtrip(u in any::<i64>(), s in -30i64..30) {
        let v = Value::decimal(bi(u), s, false).unwrap();
        let printed = print(&v);
        let f = read(&printed).unwrap();
        let back = match f {
            Form::Decimal(a, b) => Value::decimal(*a, b, false).unwrap(),
            Form::Int(i) => Value::decimal(bi(i), 0, false).unwrap(),
            Form::BigInt(i) => Value::decimal(*i, 0, false).unwrap(),
            other => panic!("{printed}: {other:?}"),
        };
        prop_assert_eq!(back, v);
    }

    #[test]
    fn reader_never_panics_bracket_soup(s in "[()\\[\\]+0-9 ,a-z'-]{0,64}") {
        let _ = read(&s);
    }

    #[test]
    fn reader_never_panics_any(s in ".{0,64}") {
        let _ = read(&s);
    }

    /// The reader batch's dispatch syntax (`#(` `#_` `^` `#?` `#?@` `%`), mixed with every
    /// bracket, quote and string character: the reader returns, it never panics (runtime
    /// roadmap Chapter 2).
    #[test]
    fn reader_never_panics_dispatch_soup(s in "[#()\\[\\]{}%_^?@:'\"\\\\;~ a1&.\n-]{0,96}") {
        let _ = read(&s);
    }

    /// Long chains of the new prefixes never overflow the stack: past the limit (256) each one is
    /// the error "nesting too deep" (each `#_`, `^`, `#?`, `'` and `@` counts toward MAX_DEPTH).
    /// `#?@` splices only inside a collection, so its chain sits in a vector. `#(` cannot nest
    /// at all (a unit test in `reader.rs`), so it has no chain here (review of #118).
    #[test]
    fn reader_prefix_chains_never_overflow(
        n in 1usize..3000,
        p in prop::sample::select(vec!["#_ ", "^:a ", "#?(:plisp ", "'", "@", "#?@(:plisp ["]),
    ) {
        let text = if p.starts_with("#?@") {
            format!("[{}1", p.repeat(n))
        } else {
            format!("{}1", p.repeat(n))
        };
        let r = read(&text);
        if n > 300 {
            let e = format!("{:?}", r);
            prop_assert!(e.contains("nesting too deep"), "{p:?} x {n}: {e}");
        }
    }

    /// Token soup: the new syntax as whole tokens, so `#?(`, `#?@` and `#(` come up often.
    #[test]
    fn reader_never_panics_token_soup(
        toks in proptest::collection::vec(
            prop::sample::select(vec!["#_ ", "#?(:plisp ", "#?(:clj ", "#?@(", ":default ", "#(", "^:a ",
                "^{:b 1} ", "(", ")", "[", "]", "{", "}", "%1 ", "%& ", "% ", "1 ", "x ", "'", "@", "\"s\" "]),
            0..40,
        ),
    ) {
        let _ = read(&toks.concat());
    }

    /// What the reader accepts, the reader accepts again after one more `#_` of junk in front:
    /// a discarded form never changes the form after it.
    #[test]
    fn reader_discard_never_changes_the_next_form(s in "[()\\[\\]{} a1:-]{0,32}") {
        if let Ok(f) = read(&s) {
            let again = read(&format!("#_ [x y] {s}"));
            prop_assert_eq!(again, Ok(f));
        }
    }

    #[test]
    fn int_vector_roundtrip(xs in proptest::collection::vec(any::<i64>(), 0..10)) {
        let text = format!("[{}]", xs.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" "));
        let expect = Form::Vector(xs.iter().map(|x| Form::Int(*x)).collect());
        prop_assert_eq!(read(&text), Ok(expect));
        let val = Value::vector(xs.iter().map(|x| Value::Int(*x)).collect()).unwrap();
        prop_assert_eq!(print(&val), text);
    }
}
