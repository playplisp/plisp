//! LIB1-C2: Clojure doubles (CADR-0237 §6, CADR-0243 §1). The expected texts are what Clojure
//! 1.12 (and Babashka) print for the same forms.
use calc_core::Env;

fn run(env: &Env, src: &str) -> String {
    let form = calc_core::read(src).unwrap_or_else(|e| panic!("{src}: read {e:?}"));
    match calc_core::eval(&form, env) {
        Ok(v) => calc_core::print(&v),
        Err(e) => format!("error: {e}"),
    }
}

fn check(cases: &[(&str, &str)]) {
    let env = Env::with_prelude();
    for (src, want) in cases {
        assert_eq!(run(&env, src), *want, "{src}");
    }
}

#[test]
fn doubles_print_as_clojure() {
    check(&[
        ("(double 1)", "1.0"),
        ("(double 1/10)", "0.1"),
        ("(double 0.1)", "0.1"),
        ("(double 1/3)", "0.3333333333333333"),
        ("(double 2/3)", "0.6666666666666666"),
        ("(- (double 0))", "-0.0"),
        ("(double 1234567)", "1234567.0"),
        ("(double 10000000)", "1.0E7"),
        ("(double 12345678)", "1.2345678E7"),
        ("(double 1/1000)", "0.001"),
        ("(double 1/10000)", "1.0E-4"),
        ("(double 6.022E23)", "6.022E23"),
        ("(* (double 1) 1E300 1E300)", "##Inf"),
        ("##Inf", "##Inf"),
        ("##-Inf", "##-Inf"),
        ("##NaN", "##NaN"),
        ("[(double 1) 2.5]", "[1.0 2.5]"),
        ("(str (double 1))", "\"1.0\""),
    ]);
}

#[test]
fn typed_decimals_stay_exact() {
    check(&[
        ("1.5", "1.5"),
        ("(double? 1.5)", "false"),
        ("(+ 0.1 0.2)", "0.3"),
        ("(double? (double 1.5))", "true"),
        ("(float? (double 1))", "true"),
        ("(float? 1.5)", "false"),
        ("(number? (double 1))", "true"),
        ("(type (double 1))", "java.lang.Double"),
    ]);
}

#[test]
fn contagion_gives_a_double() {
    check(&[
        ("(+ (double 1) 2)", "3.0"),
        ("(+ 2 (double 1))", "3.0"),
        ("(+ (double 0.1) 0.2)", "0.30000000000000004"),
        ("(* (double 2) 1/4)", "0.5"),
        ("(- (double 5) 10N)", "-5.0"),
        ("(/ (double 1) 4)", "0.25"),
        ("(/ 1 (double 0))", "##Inf"),
        ("(/ -1 (double 0))", "##-Inf"),
        ("(NaN? (/ 0 (double 0)))", "true"),
        ("(inc (double 1))", "2.0"),
        ("(dec (double 1))", "0.0"),
        ("(reduce + [(double 1) 2 3])", "6.0"),
        ("(zero? (double 0))", "true"),
        ("(pos? (double 1))", "true"),
        ("(neg? (double -1))", "true"),
        ("(abs (double -2))", "2.0"),
        ("(quot (double 7) 2)", "3.0"),
        ("(rem (double -7) 2)", "-1.0"),
        ("(mod (double -7) 2)", "1.0"),
        ("(sqrt (double 4))", "2.0"),
        ("(sqrt (double 2))", "1.4142135623730951"),
        ("(pow (double 2) 10)", "1024.0"),
        ("(long (double 2.9))", "2"),
        ("(int (double -2.9))", "-2"),
    ]);
}

#[test]
fn equality_follows_clojure() {
    check(&[
        ("(= (double 1) (double 1))", "true"),
        ("(= 1 (double 1))", "false"),
        ("(= 1.5 (double 1.5))", "false"),
        ("(== 1 (double 1))", "true"),
        ("(== 3/2 (double 1.5))", "true"),
        ("(= (double 0) (- (double 0)))", "true"),
        ("(= ##NaN ##NaN)", "false"),
        ("(== ##NaN ##NaN)", "false"),
        ("(< 1 (double 1.5) 2)", "true"),
        ("(< 1 ##NaN)", "false"),
        ("(> 1 ##NaN)", "false"),
        ("(compare (double 1) 2)", "-1"),
        ("(max 1 (double 2) 3/2)", "2.0"),
        ("(get {(double 1) :a} (double 1))", ":a"),
        ("(get {(double 0) :z} (- (double 0)))", ":z"),
        ("(contains? #{(double 1)} 1)", "false"),
        ("(count (set [(double 1) (double 1) 1]))", "2"),
    ]);
}

#[test]
fn nan_and_infinite_predicates() {
    check(&[
        ("(NaN? ##NaN)", "true"),
        ("(NaN? 1)", "false"),
        ("(infinite? ##-Inf)", "true"),
        ("(infinite? (double 1))", "false"),
        ("(rational? (double 1))", "false"),
        ("(str ##Inf \" \" ##-Inf \" \" ##NaN)", "\"Infinity -Infinity NaN\""),
        ("(format \"%.2f\" (double 1.5))", "\"1.50\""),
        ("(format \"%.1f\" (double 0.25))", "\"0.3\""),
        ("(format \"%.3f\" (double -2))", "\"-2.000\""),
        ("(double \"x\")", "error: eval error: java.lang.String cannot be cast to java.lang.Number"),
    ]);
}

#[test]
fn a_quoted_inf_is_data() {
    check(&[("(quote [##Inf ##-Inf])", "[##Inf ##-Inf]"), ("(read-string \"##NaN\")", "##NaN")]);
}

// `Value`'s size is pinned by the const asserts in `calc-core/src/value.rs`; a double adds no byte.
