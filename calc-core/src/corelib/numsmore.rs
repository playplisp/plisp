//! Numbers and bits (CORE-7 batch B4, `docs/workstreams/WS-RT/clojure-core-coverage.md` §2): `==`
//! `ratio?` `rational?` `numerator` `denominator` `rationalize` `num` `bigint` `bit-and-not`
//! `bit-clear` `bit-flip` `bit-set` `bit-test` `parse-long` `parse-boolean`.
//!
//! A decimal here is exact, as Clojure's BigDecimal is (R§7: no binary floating point; the oracle
//! reads `1.5` as `1.5M`), so `rational?` of one is true and `rationalize` of `2.0` is `2N`.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::numbers::num_cmp;
use crate::value::integer;
use crate::{Error, Result, Value, seq};
use alloc::format;
use num_bigint::BigInt;

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("==", num_eq),
    row!("ratio?", ratio_q),
    row!("rational?", rational_q),
    row!("numerator", numerator),
    row!("denominator", denominator),
    row!("rationalize", rationalize),
    row!("num", num),
    row!("bigint", bigint),
    row!("bit-and-not", bit_and_not),
    row!("bit-clear", bit_clear),
    row!("bit-flip", bit_flip),
    row!("bit-set", bit_set),
    row!("bit-test", bit_test),
    row!("parse-long", parse_long),
    row!("parse-boolean", parse_boolean),
    // Doubles (CADR-0237 §6, LIB1-C2).
    row!("double", double),
    row!("NaN?", nan_q),
    row!("infinite?", infinite_q),
];

/// `(double x)`: the nearest double to any number.
fn double(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let x = one(args, "double")?;
    crate::numbers::to_f64(x)
        .map(Value::Double)
        .ok_or_else(|| not_a(x, "java.lang.Number"))
}

/// `(NaN? x)` / `(infinite? x)`: of any number, as a double.
fn as_double(args: &[Value], name: &str) -> Result<f64> {
    let x = one(args, name)?;
    crate::numbers::to_f64(x).ok_or_else(|| not_a(x, "java.lang.Number"))
}

fn nan_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    Ok(Value::Bool(as_double(args, "NaN?")?.is_nan()))
}

fn infinite_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    Ok(Value::Bool(as_double(args, "infinite?")?.is_infinite()))
}

fn is_num(v: &Value) -> bool {
    v.is_number()
}

fn not_a(v: &Value, class: &str) -> Error {
    Error::Eval(format!("{} cannot be cast to {class}", seq::type_name(v)))
}

fn one<'a>(args: &'a [Value], name: &str) -> Result<&'a Value> {
    match args {
        [x] => Ok(x),
        _ => Err(arity_err(name, args.len())),
    }
}

/// `(== x & more)`: numeric equality, across kinds (`(== 1 1.0)` is true).
fn num_eq(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.is_empty() {
        return Err(arity_err("==", 0));
    }
    // As Clojure: pair by pair, stopping at the first unequal pair (a later argument is not
    // checked), and one argument of any kind is true.
    for w in args.windows(2) {
        for a in w {
            if !is_num(a) {
                return Err(not_a(a, "java.lang.Number"));
            }
        }
        if num_cmp(&w[0], &w[1]) != Some(core::cmp::Ordering::Equal) {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}

fn ratio_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    Ok(Value::Bool(matches!(one(args, "ratio?")?, Value::Ratio(_))))
}

fn rational_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let x = one(args, "rational?")?;
    // A double is a number but not a rational (Clojure).
    Ok(Value::Bool(is_num(x) && !matches!(x, Value::Double(_))))
}

fn numerator(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match one(args, "numerator")? {
        Value::Ratio(r) => integer(r.num.clone()),
        other => Err(not_a(other, "clojure.lang.Ratio")),
    }
}

fn denominator(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match one(args, "denominator")? {
        Value::Ratio(r) => integer(r.den.clone()),
        other => Err(not_a(other, "clojure.lang.Ratio")),
    }
}

fn ten_to(n: i64) -> BigInt {
    num_traits::pow(BigInt::from(10), n as usize)
}

/// `(rationalize x)`: a decimal as the exact ratio or integer it stands for.
fn rationalize(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match one(args, "rationalize")? {
        // A whole decimal is a BigInt, as `(rationalize 2.0M)` is `2N`.
        Value::Decimal(d) if d.scale > 0 => Value::ratio(d.unscaled.clone(), ten_to(d.scale)),
        Value::Decimal(d) => big(&d.unscaled * ten_to(-d.scale)),
        v if is_num(v) => Ok(v.clone()),
        other => Err(not_a(other, "java.lang.Number")),
    }
}

fn num(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match one(args, "num")? {
        v if is_num(v) => Ok(v.clone()),
        other => Err(not_a(other, "java.lang.Number")),
    }
}

/// `(bigint x)`: a BigInt (`5N`), truncating a ratio or a decimal toward zero.
fn bigint(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = match one(args, "bigint")? {
        Value::Int(i) => BigInt::from(*i),
        Value::BigInt(b) => b.clone(),
        Value::Ratio(r) => &r.num / &r.den,
        Value::Decimal(d) if d.scale >= 0 => &d.unscaled / ten_to(d.scale),
        Value::Decimal(d) => &d.unscaled * ten_to(-d.scale),
        other => return Err(not_a(other, "java.lang.Number")),
    };
    big(n)
}

fn big(n: BigInt) -> Result<Value> {
    if n.bits() > crate::numbers::MAX_BIGINT_BITS {
        return Err(Error::Eval("too big".into()));
    }
    Ok(Value::BigInt(n))
}

fn long(v: &Value) -> Result<i64> {
    match v {
        Value::Int(i) => Ok(*i),
        Value::BigInt(_) => Err(Error::Eval("bit operation not supported for: class clojure.lang.BigInt".into())),
        other => Err(not_a(other, "java.lang.Number")),
    }
}

fn bit_and_not(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() < 2 {
        return Err(arity_err("bit-and-not", args.len()));
    }
    let mut x = long(&args[0])?;
    for a in &args[1..] {
        x &= !long(a)?;
    }
    Ok(Value::Int(x))
}

/// The bit `n` of a long, as Java's shifts take it (`n` modulo 64).
fn bit(args: &[Value], name: &str) -> Result<(i64, i64)> {
    let [x, n] = args else {
        return Err(arity_err(name, args.len()));
    };
    Ok((long(x)?, 1i64.wrapping_shl(long(n)? as u32)))
}

fn bit_clear(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (x, b) = bit(args, "bit-clear")?;
    Ok(Value::Int(x & !b))
}

fn bit_flip(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (x, b) = bit(args, "bit-flip")?;
    Ok(Value::Int(x ^ b))
}

fn bit_set(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (x, b) = bit(args, "bit-set")?;
    Ok(Value::Int(x | b))
}

fn bit_test(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (x, b) = bit(args, "bit-test")?;
    Ok(Value::Bool(x & b != 0))
}

fn string_arg<'a>(args: &'a [Value], name: &str) -> Result<&'a str> {
    match one(args, name)? {
        Value::Str(s) => Ok(s),
        other => Err(Error::Eval(format!("Expected string, got {}", seq::type_name(other)))),
    }
}

/// `(parse-long s)`: a long from `[+-]?[0-9]+`, or nil (nil too when it does not fit 64 bits).
fn parse_long(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = string_arg(args, "parse-long")?;
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(Value::Nil);
    }
    let s = s.strip_prefix('+').unwrap_or(s);
    Ok(s.parse::<i64>().map(Value::Int).unwrap_or(Value::Nil))
}

fn parse_boolean(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    Ok(match string_arg(args, "parse-boolean")? {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => Value::Nil,
    })
}
