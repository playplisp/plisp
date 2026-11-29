use calc_core::numbers::apply;
use calc_core::{Error, Value};
use num_bigint::BigInt;

fn i(n: i64) -> Value {
    Value::Int(n)
}
fn b(s: &str) -> Value {
    Value::BigInt(s.parse::<BigInt>().unwrap())
}
fn ok(name: &str, args: &[Value]) -> Value {
    apply(name, args).unwrap()
}
fn err(name: &str, args: &[Value]) -> String {
    match apply(name, args) {
        Err(Error::Eval(m)) => m,
        other => panic!("expected Eval error, got {other:?}"),
    }
}

const MAX: i64 = i64::MAX;
const MIN: i64 = i64::MIN;

#[test]
fn zero_p() {
    assert_eq!(ok("zero?", &[i(0)]), Value::Bool(true));
    assert_eq!(ok("zero?", &[i(1)]), Value::Bool(false));
    assert_eq!(ok("zero?", &[b("0")]), Value::Bool(true));
    assert_eq!(ok("zero?", &[b("9223372036854775808")]), Value::Bool(false));
    let big = b("9223372036854775808");
    let z = ok("-", &[big.clone(), big]);
    assert_eq!(z, b("0"));
    assert_eq!(ok("zero?", &[z]), Value::Bool(true));
}

#[test]
fn inc_dec() {
    assert_eq!(ok("dec", &[i(1)]), i(0));
    assert_eq!(ok("inc", &[i(1)]), i(2));
    assert_eq!(ok("inc", &[i(MAX)]), b("9223372036854775808"));
    assert_eq!(ok("inc'", &[i(MAX)]), b("9223372036854775808"));
    assert_eq!(ok("dec", &[i(MIN)]), b("-9223372036854775809"));
    assert_eq!(
        ok("dec'", &[b("9223372036854775808")]),
        b("9223372036854775807")
    );
    assert_eq!(ok("inc", &[b("0")]), b("1"));
}

#[test]
fn times() {
    assert_eq!(ok("*'", &[i(2), i(3)]), i(6));
    assert_eq!(ok("*'", &[]), i(1));
    assert_eq!(ok("*", &[]), i(1));
    assert_eq!(ok("*", &[i(7)]), i(7));
    assert_eq!(ok("*'", &[i(MAX), i(2)]), b("18446744073709551614"));
    assert_eq!(ok("*'", &[b("2"), i(3)]), b("6"));
    assert_eq!(ok("*", &[i(MIN), i(-1)]), b("9223372036854775808"));
}

#[test]
fn factorial_boundary() {
    assert_eq!(
        ok("*", &[i(21), i(2432902008176640000)]),
        b("51090942171709440000")
    );
    assert_eq!(
        ok("*", &[i(20), i(121645100408832000)]),
        i(2432902008176640000)
    );
}

#[test]
fn minus() {
    assert_eq!(ok("-", &[i(10), i(3), i(2)]), i(5));
    assert_eq!(ok("-", &[i(5)]), i(-5));
    assert_eq!(ok("-", &[i(MIN), i(1)]), b("-9223372036854775809"));
    assert_eq!(ok("-", &[i(MIN)]), b("9223372036854775808"));
    assert_eq!(ok("-'", &[b("5"), i(5)]), b("0"));
    assert_eq!(ok("-", &[b("5")]), b("-5"));
}

#[test]
fn plus() {
    assert_eq!(ok("+", &[]), i(0));
    assert_eq!(ok("+", &[i(1), i(2), i(3)]), i(6));
    assert_eq!(ok("+'", &[i(MAX), i(1)]), b("9223372036854775808"));
    assert_eq!(ok("+", &[i(MIN), i(-1)]), b("-9223372036854775809"));
    assert_eq!(ok("+", &[b("1"), i(1)]), b("2"));
}

#[test]
fn arity_errors() {
    assert_eq!(err("-", &[]), "Wrong number of args (0) passed to: -");
    assert_eq!(err("dec'", &[]), "Wrong number of args (0) passed to: dec'");
    assert_eq!(
        err("dec", &[i(1), i(2)]),
        "Wrong number of args (2) passed to: dec"
    );
    assert_eq!(err("inc", &[]), "Wrong number of args (0) passed to: inc");
    assert_eq!(
        err("zero?", &[i(1), i(2)]),
        "Wrong number of args (2) passed to: zero?"
    );
}

#[test]
fn non_numbers() {
    assert_eq!(err("+", &[i(1), Value::Nil]), "+ expects numbers");
    assert_eq!(err("*'", &[Value::Bool(true)]), "*' expects numbers");
    assert_eq!(err("-", &[Value::Nil]), "- expects numbers");
    assert_eq!(err("-", &[Value::Nil, i(1)]), "- expects numbers");
    assert_eq!(err("inc", &[Value::Nil]), "inc expects numbers");
    assert_eq!(err("zero?", &[Value::Nil]), "zero? expects numbers");
    assert_eq!(err("+", &[i(MAX), i(1), Value::Nil]), "+ expects numbers");
    // Recorded divergence: Clojure returns nil for (+ nil); the contract keeps it an error.
    assert_eq!(err("+", &[Value::Nil]), "+ expects numbers");
}

#[test]
fn contagion_and_identity() {
    assert_eq!(ok("+", &[i(MAX), i(1), i(-1)]), b("9223372036854775807"));
    assert_eq!(ok("*'", &[i(MIN), i(1)]), i(MIN));
    assert_eq!(ok("+", &[b("0")]), b("0"));
    assert_eq!(ok("*", &[b("2")]), b("2"));
    assert_eq!(ok("+", &[i(1), b("2")]), b("3"));
    assert_eq!(ok("-", &[i(1), b("2")]), b("-1"));
}

// ---------------------------------------------------------------------------------------------
// Rev 5 (CONTRACTS §14.2-§14.3, R§7). Values are hand-built, not read. Expected strings were
// checked against babashka where Clojure agrees (ratio math, BigDecimal with M literals compared
// ignoring the M suffix and trailing zeros, BigDecimal.sqrt at 12 digits half-up).
// ---------------------------------------------------------------------------------------------

fn bi(s: &str) -> BigInt {
    s.parse().unwrap()
}
fn r(n: i64, d: i64) -> Value {
    Value::ratio(BigInt::from(n), BigInt::from(d)).unwrap()
}
/// Exact decimal from text such as `84.60`, `-0.5`, `1200`.
fn dc(s: &str) -> Value {
    let (neg, s) = match s.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, s),
    };
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    let mut u = bi(&format!("{int}{frac}"));
    if neg {
        u = -u;
    }
    Value::decimal(u, frac.len() as i64, false).unwrap()
}
/// Plain-notation text of a number: ints, `n/d`, decimals without exponent; `~` marks approx.
fn show(v: &Value) -> String {
    match v {
        Value::Int(n) => format!("{n}"),
        Value::BigInt(n) => format!("{n}N"),
        Value::Ratio(q) => format!("{}/{}", q.num, q.den),
        Value::Decimal(d) => {
            let neg = d.unscaled < BigInt::from(0);
            let digits = if neg {
                (-&d.unscaled).to_string()
            } else {
                d.unscaled.to_string()
            };
            let body = if d.scale <= 0 {
                format!("{digits}{}", "0".repeat((-d.scale) as usize))
            } else {
                let sc = d.scale as usize;
                let padded = if digits.len() <= sc {
                    format!("{}{digits}", "0".repeat(sc - digits.len() + 1))
                } else {
                    digits
                };
                let (a, b) = padded.split_at(padded.len() - sc);
                format!("{a}.{b}")
            };
            format!(
                "{}{}{}",
                if d.approx { "~" } else { "" },
                if neg { "-" } else { "" },
                body
            )
        }
        other => panic!("not a number: {other:?}"),
    }
}
fn s(name: &str, args: &[Value]) -> String {
    show(&ok(name, args))
}

const ZERO_DIV: &str = "\u{F7} by zero";
const TOO_BIG: &str = "too big";

#[test]
fn ratio_arithmetic_matches_clojure() {
    assert_eq!(s("+", &[r(1, 3), r(1, 6)]), "1/2");
    assert_eq!(s("-", &[r(1, 2), r(3, 4)]), "-1/4");
    assert_eq!(s("*", &[r(1, 3), r(1, 3)]), "1/9");
    assert_eq!(s("/", &[r(2, 3), r(-4, 9)]), "-3/2");
    assert_eq!(s("-", &[r(5, 2)]), "-5/2");
    assert_eq!(s("inc", &[r(1, 2)]), "3/2");
    assert_eq!(s("inc", &[r(-1, 2)]), "1/2");
    assert_eq!(s("dec", &[r(1, 2)]), "-1/2");
    // Clojure parity: an integral result of ratio arithmetic is a BigInt.
    assert_eq!(ok("*", &[r(1, 2), i(4)]), b("2"));
    assert_eq!(ok("+", &[r(1, 2), r(1, 2)]), b("1"));
    assert_eq!(ok("*", &[r(1, 3), i(3)]), b("1"));
    assert_eq!(ok("*", &[r(1, 2), i(2)]), b("1"));
    assert_eq!(s("*", &[r(-1, 3), i(2)]), "-2/3");
    assert_eq!(s("+", &[i(1), r(1, 3)]), "4/3");
    assert_eq!(
        s("+", &[b("9223372036854775808"), r(1, 2)]),
        "18446744073709551617/2"
    );
}

#[test]
fn division() {
    assert_eq!(ok("/", &[i(6), i(3)]), i(2));
    assert_eq!(s("/", &[i(1), i(3)]), "1/3");
    assert_eq!(s("/", &[i(6), i(-4)]), "-3/2");
    assert_eq!(s("/", &[i(3)]), "1/3");
    assert_eq!(s("/", &[r(3, 4)]), "4/3");
    assert_eq!(ok("/", &[i(1)]), i(1));
    assert_eq!(s("/", &[i(-2)]), "-1/2");
    assert_eq!(s("/", &[i(100), i(2), i(5)]), "10");
    assert_eq!(s("/", &[i(1), i(2), i(3)]), "1/6"); // left fold
    assert_eq!(s("/", &[i(0), i(5)]), "0");
    assert_eq!(
        s("/", &[b("100000000000000000000"), i(10)]),
        "10000000000000000000N"
    );
    // i64::MIN / -1 does not fit i64: promotes instead of panicking.
    assert_eq!(s("/", &[i(MIN), i(-1)]), "9223372036854775808N");
    assert_eq!(s("/", &[i(MIN), i(2)]), "-4611686018427387904");
    assert_eq!(err("/", &[]), "Wrong number of args (0) passed to: /");
    assert_eq!(err("/", &[Value::Nil]), "/ expects numbers");
    assert_eq!(err("/", &[i(1), Value::Nil]), "/ expects numbers");
}

#[test]
fn division_by_zero() {
    assert_eq!(err("/", &[i(1), i(0)]), ZERO_DIV);
    assert_eq!(err("/", &[i(0)]), ZERO_DIV);
    assert_eq!(err("/", &[r(1, 2), i(0)]), ZERO_DIV);
    assert_eq!(err("/", &[dc("1.5"), i(0)]), ZERO_DIV);
    assert_eq!(err("/", &[i(1), dc("0")]), ZERO_DIV);
    assert_eq!(err("/", &[i(1), dc("0.00")]), ZERO_DIV);
    assert_eq!(err("/", &[i(4), i(2), i(0)]), ZERO_DIV);
    assert_eq!(err("/", &[b("5"), b("0")]), ZERO_DIV);
    assert_eq!(err("/", &[i(MIN), i(0)]), ZERO_DIV);
    assert_eq!(err("/", &[Value::Nil, i(0)]), "/ expects numbers");
}

#[test]
fn decimals_are_exact() {
    assert_eq!(s("+", &[dc("0.1"), dc("0.2")]), "0.3");
    assert_eq!(s("-", &[dc("0.3"), dc("0.1"), dc("0.2")]), "0");
    assert_eq!(s("*", &[dc("0.5"), dc("0.5")]), "0.25");
    assert_eq!(s("/", &[dc("84.60"), i(3)]), "28.2");
    assert_eq!(s("/", &[i(7), dc("2.5")]), "2.8");
    assert_eq!(s("/", &[i(1), dc("0.25")]), "4");
    assert_eq!(s("/", &[i(1), dc("8")]), "0.125");
    assert_eq!(s("/", &[dc("0.5")]), "2");
    assert_eq!(s("+", &[r(1, 2), dc("0.25")]), "0.75");
    assert_eq!(s("+", &[dc("0.1"), i(1)]), "1.1");
    assert_eq!(s("-", &[dc("2.49")]), "-2.49");
    assert_eq!(s("inc", &[dc("0.5")]), "1.5");
    assert_eq!(s("dec", &[dc("0.5")]), "-0.5");
    // A decimal result stays a Decimal even when whole (prints with no trailing zeros).
    assert!(matches!(
        ok("+", &[dc("0.5"), dc("0.5")]),
        Value::Decimal(_)
    ));
    assert_eq!(s("+", &[dc("0.5"), dc("0.5")]), "1");
    assert_eq!(s("*", &[dc("1200"), i(1)]), "1200");
    // Does not terminate: an exact ratio (Clojure throws here - recorded divergence).
    assert_eq!(s("/", &[dc("1"), i(3)]), "1/3");
    assert_eq!(s("/", &[dc("1.5"), r(2, 3)]), "2.25");
    assert_eq!(s("/", &[dc("1.5"), i(7)]), "3/14");
    assert_eq!(s("+", &[dc("0.1"), r(1, 3)]), "13/30");
    // Magnitude: no exponent, no loss.
    assert_eq!(
        s("*", &[dc("1000000000000"), dc("1000000000000")]),
        "1000000000000000000000000"
    );
    assert_eq!(s("*", &[dc("0.000001"), dc("0.000001")]), "0.000000000001");
}

#[test]
fn compound_interest_r33() {
    // R§3.3: 1000 x 1.05 -> 1050, then 1102.5, then 1157.625.
    let a = ok("*", &[i(1000), dc("1.05")]);
    assert_eq!(show(&a), "1050");
    let b2 = ok("*", &[a, dc("1.05")]);
    assert_eq!(show(&b2), "1102.5");
    let c = ok("*", &[b2, dc("1.05")]);
    assert_eq!(show(&c), "1157.625");
    assert_eq!(
        s("*", &[i(1000), dc("1.05"), dc("1.05"), dc("1.05")]),
        "1157.625"
    );
    assert!(!c.is_approx());
}

#[test]
fn zero_p_all_types() {
    assert_eq!(ok("zero?", &[dc("0")]), Value::Bool(true));
    assert_eq!(ok("zero?", &[dc("0.00")]), Value::Bool(true));
    assert_eq!(ok("zero?", &[dc("0.01")]), Value::Bool(false));
    assert_eq!(ok("zero?", &[r(1, 3)]), Value::Bool(false));
    assert_eq!(ok("zero?", &[r(-1, 3)]), Value::Bool(false));
    assert_eq!(
        ok("zero?", &[ok("-", &[r(1, 2), r(1, 2)])]),
        Value::Bool(true)
    );
    assert_eq!(
        ok("zero?", &[ok("-", &[dc("0.1"), dc("0.1")])]),
        Value::Bool(true)
    );
}

#[test]
fn percent() {
    assert_eq!(s("%", &[i(20)]), "1/5");
    assert_eq!(s("%", &[dc("8.5")]), "0.085");
    assert_eq!(s("%", &[i(200)]), "2");
    assert_eq!(s("%", &[i(0)]), "0");
    assert_eq!(s("%", &[i(-5)]), "-1/20");
    assert_eq!(s("%", &[r(1, 2)]), "1/200");
    assert_eq!(s("%", &[dc("50")]), "0.5");
    assert_eq!(s("*", &[i(80), ok("%", &[i(15)])]), "12N");
    assert_eq!(err("%", &[]), "Wrong number of args (0) passed to: %");
    assert_eq!(
        err("%", &[i(1), i(2)]),
        "Wrong number of args (2) passed to: %"
    );
    assert_eq!(err("%", &[Value::Nil]), "% expects numbers");
}

#[test]
fn square() {
    assert_eq!(ok("sq", &[i(7)]), i(49));
    assert_eq!(ok("sq", &[i(-7)]), i(49));
    assert_eq!(s("sq", &[r(-2, 3)]), "4/9");
    assert_eq!(s("sq", &[dc("1.1")]), "1.21");
    assert_eq!(s("sq", &[dc("-0.5")]), "0.25");
    assert_eq!(s("sq", &[i(3_037_000_500)]), "9223372037000250000N");
    assert_eq!(
        s("sq", &[i(MIN)]),
        "85070591730234615865843651857942052864N"
    );
    assert_eq!(s("sq", &[b("3")]), "9N");
    assert_eq!(ok("sq", &[i(0)]), i(0));
    assert_eq!(err("sq", &[]), "Wrong number of args (0) passed to: sq");
    assert_eq!(err("sq", &[Value::Nil]), "sq expects numbers");
}

#[test]
fn power() {
    assert_eq!(
        s("pow", &[i(2), i(100)]),
        "1267650600228229401496703205376N"
    );
    assert_eq!(ok("pow", &[i(2), i(10)]), i(1024));
    assert_eq!(ok("pow", &[i(7), i(0)]), i(1));
    assert_eq!(ok("pow", &[i(0), i(0)]), i(1));
    assert_eq!(ok("pow", &[i(0), i(5)]), i(0));
    assert_eq!(ok("pow", &[i(-2), i(3)]), i(-8));
    assert_eq!(ok("pow", &[i(-2), i(4)]), i(16));
    assert_eq!(ok("pow", &[i(-1), i(MAX)]), i(-1));
    assert_eq!(ok("pow", &[i(-1), i(MIN)]), i(1));
    assert_eq!(ok("pow", &[i(1), i(MAX)]), i(1));
    assert_eq!(ok("pow", &[i(0), i(MAX)]), i(0));
    assert_eq!(s("pow", &[i(2), i(-2)]), "1/4");
    assert_eq!(s("pow", &[i(-2), i(-3)]), "-1/8");
    assert_eq!(s("pow", &[i(2), i(-10)]), "1/1024");
    assert_eq!(s("pow", &[r(2, 3), i(3)]), "8/27");
    assert_eq!(s("pow", &[r(2, 3), i(-2)]), "9/4");
    assert_eq!(s("pow", &[dc("1.05"), i(3)]), "1.157625");
    assert_eq!(s("pow", &[dc("0.1"), i(-2)]), "100");
    assert_eq!(s("pow", &[dc("2"), i(-1)]), "0.5");
    assert_eq!(s("pow", &[b("3"), i(2)]), "9N");
    assert_eq!(s("pow", &[b("3"), i(-2)]), "1/9");
    assert_eq!(s("pow", &[i(10), i(18)]), "1000000000000000000");
    assert_eq!(s("pow", &[i(10), i(19)]), "10000000000000000000N");
    // A whole-valued exact decimal exponent is accepted.
    assert_eq!(s("pow", &[i(2), dc("3.0")]), "8");
    assert_eq!(err("pow", &[i(0), i(-1)]), ZERO_DIV);
    assert_eq!(err("pow", &[dc("0"), i(-3)]), ZERO_DIV);
    assert_eq!(err("pow", &[i(2), r(1, 2)]), "pow needs a whole exponent");
    assert_eq!(err("pow", &[i(2), dc("0.5")]), "pow needs a whole exponent");
    assert_eq!(
        err("pow", &[i(4), ok("sqrt", &[i(2)])]),
        "pow needs a whole exponent"
    );
    assert_eq!(
        err("pow", &[i(2)]),
        "Wrong number of args (1) passed to: pow"
    );
    assert_eq!(
        err("pow", &[i(2), i(2), i(2)]),
        "Wrong number of args (3) passed to: pow"
    );
    assert_eq!(err("pow", &[Value::Nil, i(2)]), "pow expects numbers");
    assert_eq!(err("pow", &[i(2), Value::Nil]), "pow expects numbers");
}

#[test]
fn power_refuses_too_big_before_computing() {
    // 2^16383 has 16384 bits: the largest allowed. 2^16384 is over the cap.
    assert!(apply("pow", &[i(2), i(16383)]).is_ok());
    assert_eq!(err("pow", &[i(2), i(16384)]), TOO_BIG);
    // These would take forever (or all the memory) if they were computed first.
    assert_eq!(err("pow", &[i(2), i(MAX)]), TOO_BIG);
    assert_eq!(err("pow", &[i(2), i(MIN)]), TOO_BIG);
    assert_eq!(err("pow", &[i(10), i(1_000_000_000)]), TOO_BIG);
    assert_eq!(
        err("pow", &[i(2), b("100000000000000000000000000")]),
        TOO_BIG
    );
    assert_eq!(err("pow", &[i(2), i(-20000)]), TOO_BIG);
    assert_eq!(err("pow", &[r(1, 2), i(20000)]), TOO_BIG);
    assert_eq!(err("pow", &[dc("0.1"), i(5000)]), TOO_BIG);
    assert_eq!(err("pow", &[dc("12345.678"), i(1_000_000)]), TOO_BIG);
    // Trivial bases never blow up, whatever the exponent.
    assert_eq!(ok("pow", &[i(1), b("100000000000000000000000000")]), i(1));
    assert_eq!(ok("pow", &[i(-1), b("100000000000000000000000001")]), i(-1));
    assert_eq!(ok("pow", &[i(0), b("100000000000000000000000000")]), i(0));
}

#[test]
fn caps_everywhere() {
    let big = ok("pow", &[i(2), i(16383)]);
    assert_eq!(err("+", &[big.clone(), big.clone()]), TOO_BIG);
    assert_eq!(err("*", &[big.clone(), i(2)]), TOO_BIG);
    assert_eq!(err("sq", &[big.clone()]), TOO_BIG);
    // Exactly at the cap is fine.
    assert!(apply("inc", &[ok("-", &[big.clone(), i(1)])]).is_ok());
    // A ratio part over the cap: 1/big + 1/(big-1) has a ~32768-bit denominator.
    let q1 = ok("/", &[i(1), big.clone()]);
    let q2 = ok("/", &[i(1), ok("-", &[big.clone(), i(1)])]);
    assert_eq!(err("+", &[q1, q2]), TOO_BIG);
    // Decimal scale over MAX_DECIMAL_SCALE.
    let tiny = Value::decimal(BigInt::from(1), 4096, false).unwrap();
    assert_eq!(err("*", &[tiny.clone(), dc("0.1")]), TOO_BIG);
    assert_eq!(err("/", &[tiny.clone(), i(10)]), TOO_BIG);
    assert_eq!(err("sq", &[tiny]), TOO_BIG);
    let huge = Value::decimal(BigInt::from(1), -4096, false).unwrap();
    assert_eq!(err("*", &[huge.clone(), i(10)]), TOO_BIG);
    assert_eq!(err("sq", &[huge]), TOO_BIG);
}

#[test]
fn sqrt_exact() {
    assert_eq!(ok("sqrt", &[i(0)]), i(0));
    assert_eq!(ok("sqrt", &[i(1)]), i(1));
    assert_eq!(ok("sqrt", &[i(4)]), i(2));
    assert_eq!(ok("sqrt", &[i(144)]), i(12));
    assert_eq!(ok("sqrt", &[i(4611686014132420609)]), i(2147483647)); // (2^31 - 1)^2
    assert_eq!(s("sqrt", &[b("100000000000000000000")]), "10000000000N");
    assert_eq!(s("sqrt", &[r(1, 4)]), "1/2");
    assert_eq!(s("sqrt", &[r(9, 16)]), "3/4");
    assert_eq!(s("sqrt", &[dc("2.25")]), "1.5");
    assert_eq!(s("sqrt", &[dc("0.04")]), "0.2");
    assert_eq!(s("sqrt", &[dc("0.25")]), "0.5");
    assert_eq!(s("sqrt", &[dc("0")]), "0");
    assert_eq!(s("sqrt", &[dc("100")]), "10");
    assert_eq!(s("sqrt", &[dc("4")]), "2");
    assert_eq!(s("sqrt", &[dc("0.0001")]), "0.01");
    assert!(matches!(ok("sqrt", &[dc("4")]), Value::Decimal(_)));
    assert!(!ok("sqrt", &[dc("2.25")]).is_approx());
    assert!(!ok("sqrt", &[i(4)]).is_approx());
}

#[test]
fn sqrt_approximate() {
    let two = ok("sqrt", &[i(2)]);
    assert!(two.is_approx());
    assert_eq!(show(&two), "~1.41421356237");
    assert_eq!(s("sqrt", &[i(3)]), "~1.73205080757");
    assert_eq!(s("sqrt", &[i(5)]), "~2.2360679775"); // 2.23606797750, zero stripped
    assert_eq!(s("sqrt", &[i(10)]), "~3.16227766017");
    assert_eq!(s("sqrt", &[i(200)]), "~14.1421356237");
    assert_eq!(s("sqrt", &[i(2000000)]), "~1414.21356237");
    assert_eq!(s("sqrt", &[dc("0.02")]), "~0.141421356237");
    assert_eq!(s("sqrt", &[dc("2.5")]), "~1.58113883008");
    assert_eq!(s("sqrt", &[r(1, 3)]), "~0.57735026919");
    assert_eq!(s("sqrt", &[dc("0.0000002")]), "~0.0004472135955");
    assert_eq!(s("sqrt", &[i(MAX)]), "~3037000499.98");
    assert_eq!(s("sqrt", &[i(6)]), "~2.44948974278");
    assert_eq!(s("sqrt", &[i(7)]), "~2.64575131106");
    // sqrt(99) = 9.949874371066... rounds up at the 12th digit.
    assert_eq!(s("sqrt", &[i(99)]), "~9.94987437107");
    assert_eq!(
        s("sqrt", &[b("200000000000000000000000000000000000000")]),
        "~14142135623700000000"
    );
}

#[test]
fn sqrt_errors() {
    assert_eq!(err("sqrt", &[i(-1)]), "sqrt of a negative number");
    assert_eq!(err("sqrt", &[i(-4)]), "sqrt of a negative number");
    assert_eq!(err("sqrt", &[r(-1, 4)]), "sqrt of a negative number");
    assert_eq!(err("sqrt", &[dc("-0.25")]), "sqrt of a negative number");
    assert_eq!(err("sqrt", &[i(MIN)]), "sqrt of a negative number");
    assert_eq!(err("sqrt", &[]), "Wrong number of args (0) passed to: sqrt");
    assert_eq!(
        err("sqrt", &[i(1), i(2)]),
        "Wrong number of args (2) passed to: sqrt"
    );
    assert_eq!(err("sqrt", &[Value::Nil]), "sqrt expects numbers");
}

#[test]
fn approx_is_contagious() {
    let a = ok("sqrt", &[i(2)]);
    for (name, args) in [
        ("+", vec![a.clone(), i(1)]),
        ("-", vec![i(1), a.clone()]),
        ("*", vec![a.clone(), r(1, 2)]),
        ("/", vec![a.clone(), i(2)]),
        ("/", vec![i(1), a.clone()]),
        ("inc", vec![a.clone()]),
        ("dec", vec![a.clone()]),
        ("sq", vec![a.clone()]),
        ("%", vec![a.clone()]),
        ("*", vec![a.clone(), dc("0.5")]),
        ("pow", vec![a.clone(), i(2)]),
        ("sqrt", vec![a.clone()]),
    ] {
        assert!(ok(name, &args).is_approx(), "{name} lost the approx flag");
    }
    assert_eq!(s("+", &[a.clone(), i(1)]), "~2.41421356237");
    // A non-terminating approximate result is rounded, never an exact ratio.
    let third = ok("/", &[a.clone(), i(3)]);
    assert!(matches!(third, Value::Decimal(_)) && third.is_approx());
    assert_eq!(ok("zero?", &[ok("-", &[a.clone(), a])]), Value::Bool(true));
    // Exact decimals are not tainted.
    assert!(!ok("+", &[dc("0.1"), dc("0.2")]).is_approx());
}

#[test]
fn integers_keep_bullet_two_behaviour() {
    assert_eq!(ok("+", &[i(MAX), i(1)]), b("9223372036854775808"));
    assert_eq!(ok("*", &[i(2), b("3")]), b("6"));
    assert_eq!(ok("-", &[i(MIN)]), b("9223372036854775808"));
    assert_eq!(ok("+", &[b("1"), i(1)]), b("2")); // contagion
    assert_eq!(ok("+", &[b("1"), r(1, 2)]), r(3, 2));
    assert_eq!(ok("+", &[b("1"), r(-1, 2), r(1, 2)]), b("1")); // ratio math: whole result is BigInt
}

#[test]
fn non_numbers_rejected_in_mixed_calls() {
    assert_eq!(err("+", &[dc("1.5"), Value::Nil]), "+ expects numbers");
    assert_eq!(err("*", &[r(1, 2), Value::Bool(true)]), "* expects numbers");
    assert_eq!(err("inc", &[Value::Bool(false)]), "inc expects numbers");
    assert_eq!(err("zero?", &[Value::Bool(false)]), "zero? expects numbers");
    assert_eq!(err("-", &[r(1, 2), Value::Nil]), "- expects numbers");
}

#[test]
fn integer_division_keeps_bigint_contagion() {
    assert_eq!(ok("/", &[b("10"), i(2)]), b("5"));
    assert_eq!(ok("/", &[i(6), b("3")]), b("2"));
    assert_eq!(ok("/", &[b("6"), b("3")]), b("2"));
    let twice = ok("*", &[i(MAX), i(2)]);
    assert_eq!(ok("/", &[twice, i(2)]), b("9223372036854775807"));
    // Pure i64 operands stay Int.
    assert_eq!(ok("/", &[i(6), i(3)]), i(2));
    // A BigInt that does not divide evenly is a ratio.
    assert_eq!(s("/", &[b("10"), i(4)]), "5/2");
}

#[test]
fn ratio_whole_results_are_bigint_decimals_stay_decimals() {
    assert_eq!(ok("*", &[r(1, 2), i(2)]), b("1"));
    assert_eq!(ok("+", &[r(1, 2), r(1, 2)]), b("1"));
    assert_eq!(ok("+", &[r(1, 2), r(1, 2), i(1)]), b("2"));
    assert_eq!(ok("-", &[r(3, 2), r(1, 2)]), b("1"));
    assert_eq!(ok("pow", &[r(1, 2), i(0)]), b("1"));
    let v = ok("-", &[dc("1.5"), r(1, 2)]);
    assert!(matches!(v, Value::Decimal(_)));
    assert_eq!(show(&v), "1");
}

#[test]
fn pow_cap_uses_the_reduced_value() {
    // 3^9000 * 1E4000: the integer would be ~27k bits, but as a decimal it is 14k bits at scale -4000.
    let x = Value::decimal(num_traits::pow(BigInt::from(3), 9000), -4000, false).unwrap();
    assert!(apply("pow", &[x.clone(), i(1)]).is_ok());
    assert_eq!(err("pow", &[x, i(2)]), TOO_BIG);
}

#[test]
fn pow_decimal_exponent_is_decimal() {
    let v = ok("pow", &[i(2), dc("3.0")]);
    assert!(matches!(v, Value::Decimal(_)));
    assert_eq!(show(&v), "8");
    assert!(matches!(ok("pow", &[i(2), dc("3")]), Value::Decimal(_)));
    assert_eq!(s("pow", &[i(2), dc("-2")]), "0.25");
}

#[test]
fn approx_values_do_not_hit_the_cap_spuriously() {
    let a = ok("sqrt", &[i(2)]);
    let sq = ok("sq", &[a.clone()]);
    assert!(sq.is_approx());
    assert_eq!(show(&sq), "~1.99999999999"); // 1.41421356237^2, rounded to 12 digits
    let p = ok("pow", &[a.clone(), i(400)]);
    assert!(p.is_approx());
    assert!(show(&p).starts_with("~16069380427"), "{}", show(&p));
    // A long product loop: 371 multiplications by sqrt 2 (~1.2E56 .. stays in range).
    let mut acc = i(1);
    for _ in 0..371 {
        acc = ok("*", &[acc, a.clone()]);
    }
    assert!(acc.is_approx());
    assert!(ok("pow", &[a.clone(), i(-3)]).is_approx());
}
