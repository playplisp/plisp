use calc_core::{Env, Error, Form, Value, print, read, rep};
use proptest::prelude::*;

fn ok(src: &str) -> String {
    rep(src, &Env::default()).unwrap_or_else(|e| panic!("{src}: {e}"))
}

fn kind(src: &str) -> &'static str {
    rep(src, &Env::default()).expect_err(src).kind()
}

#[test]
fn required_cases() {
    assert_eq!(ok("(+ 1 1)"), "2");
    assert_eq!(ok("(+)"), "0");
    assert_eq!(ok("(+ 1 2 3)"), "6");
    assert_eq!(ok("(+ 1 (+ 2 3))"), "6");
    assert_eq!(ok("(+ 123 4567)"), "4690");
    assert_eq!(ok("(+ 9223372036854775807 1)"), "9223372036854775808N");
    assert_eq!(kind("(+ 1 1"), "read");
}

#[test]
fn octal_quote_and_unicode_space() {
    assert_eq!(ok("010"), "8");
    assert_eq!(ok("-010"), "-8");
    assert_eq!(ok("+010"), "8");
    assert_eq!(ok("00"), "0");
    assert_eq!(ok("0"), "0");
    assert_eq!(ok("0777777777777777777777"), "9223372036854775807");
    assert_eq!(ok("-01777777777777777777777"), "-18446744073709551615N");
    for s in ["08", "09", "019", "-08", "0_"] {
        assert_eq!(read(s).unwrap_err().kind(), "read", "{s}");
    }
    // CONTRACTS §17.2 (CLJ1-T2) replaces §1's "a leading `'` is a read error": 'x reads as (quote x).
    let quote = |f: Form| Form::List((vec![Form::Symbol("quote".into()), f]).into());
    assert_eq!(read("'a").unwrap(), quote(Form::Symbol("a".into())));
    assert_eq!(
        read("'(1)").unwrap(),
        quote(Form::List(vec![Form::Int(1)].into()))
    );
    assert!(read("(+ 'a)").is_ok());
    assert!(read("a'b").is_ok());
    assert!(read("+'").is_ok());
    assert_eq!(kind("(+ 1\u{a0}2)"), "read");
    assert_eq!(kind("(+ 1\u{2003}2)"), "read");
}

#[test]
fn numbers_and_signs() {
    assert_eq!(ok("-5"), "-5");
    assert_eq!(ok("+5"), "5");
    assert_eq!(ok("(+ -5 +5)"), "0");
    assert_eq!(ok("(+ 1,2,,3)"), "6");
    assert_eq!(ok("  ( + 1\n\t2 )  "), "3");
    assert_eq!(ok("(+ 5)"), "5");
}

#[test]
fn bigint_literals_and_contagion() {
    assert_eq!(
        read("9223372036854775808").unwrap(),
        Form::BigInt(Box::new(9223372036854775808u64.into()))
    );
    assert_eq!(ok("9223372036854775808"), "9223372036854775808N");
    assert_eq!(ok("-9223372036854775808"), "-9223372036854775808");
    assert_eq!(ok("-9223372036854775809"), "-9223372036854775809N");
    assert_eq!(ok("(+ -9223372036854775808 -1)"), "-9223372036854775809N");
    // contagious: stays BigInt even when it fits
    assert_eq!(ok("(+ 9223372036854775807 1 -1)"), "9223372036854775807N");
    assert_eq!(ok("(+ 9223372036854775808 -1)"), "9223372036854775807N");
    assert_eq!(
        ok("(+ 1 99999999999999999999999)"),
        "100000000000000000000000N"
    );
}

#[test]
fn lists_symbols_builtins() {
    assert_eq!(ok("()"), "()");
    assert_eq!(ok("+"), "#function[+]");
    assert_eq!(ok("(+ )"), "0");
    assert_eq!(
        print(&Value::list(vec![Value::Int(1), Value::Int(2)]).unwrap()),
        "(1 2)"
    );
}

#[test]
fn eval_errors() {
    assert_eq!(
        rep("x", &Env::default()),
        Err(Error::Eval("Unable to resolve symbol: x".into()))
    );
    assert_eq!(kind("(1 2)"), "eval");
    assert_eq!(kind("(x 1)"), "eval");
    assert_eq!(kind("(+ 1 x)"), "eval");
    assert_eq!(kind("(+ 1 ())"), "eval");
    assert_eq!(kind("(+ 1 +)"), "eval");
    assert_eq!(kind("((+) 1)"), "eval");
}

#[test]
fn read_errors() {
    for s in [
        "",
        "   ",
        ",",
        "(",
        ")",
        "(()",
        "())",
        "1 2",
        "(+ 1 1) x",
        "1a",
        "+5a",
        "-",
        "- 1)",
        "[1",
        ";c",
        "é",
        "(+ é)",
        // Rev 5: `1.5` and `1/2` are literals now (§14.1); these stay errors.
        ".5",
        "5.",
        "1e5",
        "3/",
        "/4",
        "0x",
        "#",
        "@",
    ] {
        let r = read(s);
        // "-" alone is a valid symbol; everything else here must fail.
        if s == "-" {
            assert_eq!(r, Ok(Form::Symbol("-".into())));
        } else {
            assert_eq!(r.expect_err(s).kind(), "read", "{s:?}");
        }
    }
    // Literals of CONTRACTS §17.2 (CLJ1-T2) that were read errors before batch 1.
    assert_eq!(read("\"s\"").unwrap(), Form::Str("s".into()));
    assert_eq!(read("{}").unwrap(), Form::Map(vec![].into()));
    assert_eq!(read(":k").unwrap(), Form::Keyword("k".into()));
}

#[test]
fn deep_nesting_is_an_error_not_a_crash() {
    let deep = format!("{}{}", "(".repeat(100_000), ")".repeat(100_000));
    assert_eq!(read(&deep).unwrap_err().kind(), "read");
    let ok_depth = format!("{}{}", "(".repeat(256), ")".repeat(256));
    assert!(read(&ok_depth).is_ok());
    let too = format!("{}{}", "(".repeat(257), ")".repeat(257));
    assert!(read(&too).is_err());
    assert_eq!(rep(&ok_depth, &Env::default()).unwrap_err().kind(), "eval");
}

fn form_text(f: &Form) -> String {
    match f {
        Form::Int(n) => n.to_string(),
        Form::BigInt(b) => b.to_string(),
        Form::Ratio(n, d) => format!("{n}/{d}"),
        // STUB(rev5 L1): the exact decimal text is L1's; this only needs to be well-defined.
        Form::Decimal(u, s) => format!("{u}e-{s}"),
        Form::Symbol(s) => s.clone().into(),
        Form::List(v) => format!(
            "({})",
            v.iter().map(form_text).collect::<Vec<_>>().join(" ")
        ),
        Form::Vector(v) => format!(
            "[{}]",
            v.iter().map(form_text).collect::<Vec<_>>().join(" ")
        ),
        Form::Nil => "nil".to_string(),
        Form::Bool(b) => b.to_string(),
        // The generators below make no batch 1 literals (strings, keywords, maps, sets) yet.
        other => panic!("not generated: {other:?}"),
    }
}

proptest! {
    #[test]
    fn reader_never_panics(s in "\\PC*") {
        let _ = read(&s);
    }

    #[test]
    fn reader_never_panics_paren_soup(s in "[()+0-9 ,a-z'-]{0,64}") {
        let _ = read(&s);
    }

    #[test]
    fn add_matches_plus_prime(a in any::<i64>(), b in any::<i64>()) {
        let wide = a as i128 + b as i128;
        let expect = if i64::try_from(wide).is_ok() { format!("{wide}") } else { format!("{wide}N") };
        prop_assert_eq!(rep(&format!("(+ {a} {b})"), &Env::default()).unwrap(), expect);
    }

    #[test]
    fn add_many_matches_i128(xs in proptest::collection::vec(any::<i64>(), 0..8)) {
        let env = Env::default();
        let src = format!("(+ {})", xs.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" "));
        // Track +' semantics: BigInt once any prefix sum overflowed.
        let mut acc: i128 = 0;
        let mut big = false;
        for x in &xs {
            acc += *x as i128;
            if i64::try_from(acc).is_err() { big = true; }
        }
        let expect = if big { format!("{acc}N") } else { format!("{acc}") };
        prop_assert_eq!(rep(&src, &env).unwrap(), expect);
    }

    #[test]
    fn int_list_roundtrip(xs in proptest::collection::vec(any::<i64>(), 0..10)) {
        let form = Form::List(xs.iter().map(|x| Form::Int(*x)).collect());
        prop_assert_eq!(read(&form_text(&form)).unwrap(), form);
    }

    #[test]
    fn value_list_print_read_roundtrip(xs in proptest::collection::vec(any::<i64>(), 0..10)) {
        let v = Value::list(xs.iter().map(|x| Value::Int(*x)).collect()).unwrap();
        let printed = print(&v);
        let f = read(&printed).unwrap();
        prop_assert_eq!(form_text(&f), printed);
    }
}
