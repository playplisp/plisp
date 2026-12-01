//! Integer math (CONTRACTS §17.7): `mod` `rem` `quot` `abs` `even?` `odd?` `pos?` `neg?`. Lane J7,
//! task T16 (the rows of `mod` to `neg?` are T16's). CLJ1-T17 added `abs` and `int` here ahead of
//! T16 (they are plisp/calc's, moved up in B6).
//!
//! Runtime roadmap 3.2 adds the bit operations on longs: `bit-and` `bit-or` `bit-xor` `bit-not`
//! `bit-shift-left` `bit-shift-right` `unsigned-bit-shift-right` (`tests/transcripts/clj-bits.toml`).
//!
//! CLJ1-T16 adds `mod` `rem` `quot` `even?` `odd?` `pos?` `neg?` (exact, CADR-0002).
//!
//! `abs` is exact on every number type (CADR-0002). `int` truncates toward zero and, as Clojure's,
//! is an error outside the 32-bit `int` range (DIVERGENCES row 87 for `abs` of `i64::MIN`).
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::seq::type_name;
use crate::{Error, Result, Value, mem};
use alloc::format;
use num_bigint::BigInt;
use num_traits::{Signed, Zero};

pub const FNS: &[CoreFn] = &[
    // Bit operations on longs (runtime roadmap 3.2): the app prelude's xorshift and FNV hash
    // did XOR one bit at a time in Clojure, about 4,000 eval steps a random number.
    CoreFn {
        name: "bit-and",
        f: bit_and,
    },
    CoreFn {
        name: "bit-or",
        f: bit_or,
    },
    CoreFn {
        name: "bit-xor",
        f: bit_xor,
    },
    CoreFn {
        name: "bit-not",
        f: bit_not,
    },
    CoreFn {
        name: "bit-shift-left",
        f: bit_shift_left,
    },
    CoreFn {
        name: "bit-shift-right",
        f: bit_shift_right,
    },
    CoreFn {
        name: "unsigned-bit-shift-right",
        f: unsigned_bit_shift_right,
    },
    CoreFn {
        name: "abs",
        f: abs,
    },
    CoreFn {
        name: "char",
        f: char_fn,
    },
    CoreFn {
        name: "int",
        f: int,
    },
    CoreFn {
        name: "long",
        f: long,
    },
    CoreFn {
        name: "mod",
        f: modulo,
    },
    CoreFn {
        name: "rem",
        f: remainder,
    },
    CoreFn {
        name: "quot",
        f: quotient,
    },
    CoreFn {
        name: "even?",
        f: even_p,
    },
    CoreFn {
        name: "odd?",
        f: odd_p,
    },
    CoreFn {
        name: "pos?",
        f: pos_p,
    },
    CoreFn {
        name: "neg?",
        f: neg_p,
    },
];

fn div_by_zero() -> Error {
    Error::Eval("\u{F7} by zero".into())
}

fn not_number(v: &Value) -> Error {
    Error::Eval(format!("{} cannot be cast to Number", type_name(v)))
}

/// Rough size in bits of a number's parts (all of its integers together).
fn weight(v: &Value) -> u64 {
    match v {
        Value::Int(_) => 64,
        Value::BigInt(b) => b.bits(),
        Value::Ratio(r) => r.num.bits() + r.den.bits(),
        // 10^scale takes about 3.4 bits per digit of scale.
        Value::Decimal(d) => d.unscaled.bits() + d.scale.unsigned_abs() * 4,
        _ => 0,
    }
}

/// A number as an exact fraction `n/d` (d > 0), whether it was a decimal, whether it was approximate.
fn parts(v: &Value) -> Result<(BigInt, BigInt, bool, bool)> {
    Ok(match v {
        Value::Int(i) => (BigInt::from(*i), BigInt::from(1), false, false),
        Value::BigInt(b) => (b.clone(), BigInt::from(1), false, false),
        Value::Ratio(r) => (r.num.clone(), r.den.clone(), false, false),
        Value::Decimal(d) => {
            let e = usize::try_from(d.scale.unsigned_abs())
                .map_err(|_| Error::Eval("too big".into()))?;
            let p = num_traits::pow(BigInt::from(10), e);
            if d.scale >= 0 {
                (d.unscaled.clone(), p, true, d.approx)
            } else {
                (&d.unscaled * p, BigInt::from(1), true, d.approx)
            }
        }
        other => return Err(not_number(other)),
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Div {
    Quot,
    Rem,
    Mod,
}

/// `quot`, `rem` and `mod` (Clojure: truncated quotient; the remainder takes the sign of the
/// dividend; the modulus takes the sign of the divisor). Exact on every number type. Int by Int
/// stays on the checked fast path; `i64::MIN` quot `-1` promotes to a BigInt, not a wrap
/// (DIVERGENCES row 96). Any decimal operand gives a decimal; otherwise a BigInt or ratio operand
/// gives a BigInt or ratio (an integral result is a BigInt, as in Clojure).
fn divide(name: &str, op: Div, args: &[Value]) -> Result<Value> {
    let [a, b] = args else {
        return Err(arity_err(name, args.len()));
    };
    if let (Value::Int(x), Value::Int(y)) = (a, b) {
        if *y == 0 {
            return Err(div_by_zero());
        }
        return match op {
            Div::Quot => match x.checked_div(*y) {
                Some(q) => Ok(Value::Int(q)),
                None => crate::value::integer(BigInt::from(*x) / BigInt::from(*y)),
            },
            // `wrapping_rem` is 0 for MIN rem -1 (where `checked_rem` is None).
            Div::Rem => Ok(Value::Int(x.wrapping_rem(*y))),
            Div::Mod => {
                let r = x.wrapping_rem(*y);
                // r and y have opposite signs, so r + y cannot overflow.
                if r != 0 && (r < 0) != (*y < 0) {
                    Ok(Value::Int(r + *y))
                } else {
                    Ok(Value::Int(r))
                }
            }
        };
    }
    for v in [a, b] {
        if !v.is_number() {
            return Err(not_number(v));
        }
    }
    // A double on either side: double arithmetic, as Clojure's (a zero divisor is still an error).
    if let (Value::Double(_), _) | (_, Value::Double(_)) = (a, b) {
        let x = crate::numbers::to_f64(a).ok_or_else(|| not_number(a))?;
        let y = crate::numbers::to_f64(b).ok_or_else(|| not_number(b))?;
        if y == 0.0 {
            return Err(div_by_zero());
        }
        let r = x % y; // fmod: the sign of the dividend
        return Ok(Value::Double(match op {
            Div::Quot => {
                let q = x / y;
                q - q % 1.0 // truncated toward zero
            }
            Div::Rem => r,
            Div::Mod if r != 0.0 && (r < 0.0) != (y < 0.0) => r + y,
            Div::Mod => r,
        }));
    }
    // Fractions, cross products and temporaries: about 5x the weight (as numbers.rs).
    mem::check(crate::numbers::room_bytes(5 * (weight(a) + weight(b))))?;
    let (an, ad, adec, aap) = parts(a)?;
    let (bn, bd, bdec, bap) = parts(b)?;
    if bn.is_zero() {
        return Err(div_by_zero());
    }
    let dec = adec || bdec;
    let approx = aap || bap;
    // a / b = (an * bd) / (ad * bn); BigInt division truncates toward zero.
    let q = (&an * &bd) / (&ad * &bn);
    let too_big = || Error::Eval("too big".into());
    if op == Div::Quot {
        if dec {
            return Value::decimal(q, 0, approx);
        }
        if q.bits() > crate::numbers::MAX_BIGINT_BITS {
            return Err(too_big());
        }
        return Ok(Value::BigInt(q));
    }
    // rem = a - b*q over ad*bd.
    let rd = &ad * &bd;
    let mut rn = &an * &bd - &bn * &q * &ad;
    if op == Div::Mod && !rn.is_zero() && rn.is_negative() != bn.is_negative() {
        rn += &bn * &ad;
    }
    if dec {
        return Value::decimal_or_ratio(rn, rd, approx);
    }
    match Value::ratio(rn, rd)? {
        Value::Int(i) => Ok(Value::BigInt(BigInt::from(i))),
        v => Ok(v),
    }
}

fn modulo(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    divide("mod", Div::Mod, args)
}

fn remainder(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    divide("rem", Div::Rem, args)
}

fn quotient(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    divide("quot", Div::Quot, args)
}

/// `even?` / `odd?`: an integer only (a ratio or decimal is an error, as in Clojure).
fn parity(name: &str, args: &[Value], want_even: bool) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err(name, args.len()));
    };
    let even = match v {
        Value::Int(n) => n & 1 == 0,
        Value::BigInt(b) => !b.bit(0),
        Value::Str(s) => {
            mem::check(s.len().saturating_add(64))?;
            return Err(Error::Eval(format!("Argument must be an integer: {s}")));
        }
        Value::Nil => return Err(Error::Eval("Argument must be an integer: ".into())),
        other => {
            let shown = crate::printer::print(other);
            return Err(Error::Eval(format!("Argument must be an integer: {shown}")));
        }
    };
    Ok(Value::Bool(even == want_even))
}

fn even_p(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    parity("even?", args, true)
}

fn odd_p(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    parity("odd?", args, false)
}

/// The sign of a number: -1, 0 or 1. Anything else is a cast error.
fn sign(name: &str, args: &[Value]) -> Result<i8> {
    let [v] = args else {
        return Err(arity_err(name, args.len()));
    };
    let s = |b: &BigInt| {
        if b.is_zero() {
            0
        } else if b.is_negative() {
            -1
        } else {
            1
        }
    };
    Ok(match v {
        Value::Int(n) => i8::from(*n > 0) - i8::from(*n < 0),
        Value::BigInt(b) => s(b),
        Value::Ratio(r) => s(&r.num),
        Value::Decimal(d) => s(&d.unscaled),
        // NaN is neither positive nor negative.
        Value::Double(d) => i8::from(*d > 0.0) - i8::from(*d < 0.0),
        other => return Err(not_number(other)),
    })
}

fn pos_p(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    Ok(Value::Bool(sign("pos?", args)? > 0))
}

fn neg_p(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    Ok(Value::Bool(sign("neg?", args)? < 0))
}

fn overflow() -> Error {
    Error::Eval("integer overflow".into())
}

/// `v` as a number truncated toward zero, as an `i64`: an integer, a ratio (numerator over
/// denominator), a decimal. Anything that does not fit an `i64` is "integer overflow"; a value that
/// is not a number is a cast error. No `as` cast: the 32-bit callers narrow with `try_from`.
pub(crate) fn trunc_i64(v: &Value) -> Result<i64> {
    match v {
        Value::Int(n) => Ok(*n),
        Value::BigInt(b) => i64::try_from(b).map_err(|_| overflow()),
        Value::Ratio(r) => i64::try_from(&(&r.num / &r.den)).map_err(|_| overflow()),
        Value::Decimal(d) => {
            let ten = BigInt::from(10);
            let q = if d.scale > 0 {
                let e = usize::try_from(d.scale).map_err(|_| overflow())?;
                // 10^scale is at most about 1.7 KB (scale <= 4096): ask the meter first.
                mem::check(e.saturating_add(1024))?;
                &d.unscaled / num_traits::pow(ten, e)
            } else if d.scale == 0 || d.unscaled.is_zero() {
                d.unscaled.clone()
            } else if d.scale < -19 {
                // A nonzero value of 10^20 or more never fits an `i64`.
                return Err(overflow());
            } else {
                let e = usize::try_from(-d.scale).map_err(|_| overflow())?;
                &d.unscaled * num_traits::pow(ten, e)
            };
            i64::try_from(&q).map_err(|_| overflow())
        }
        // Truncated toward zero; NaN is 0 and a value past the range saturates, as Java's
        // `(long d)` cast does.
        Value::Double(d) => Ok(*d as i64),
        other => Err(Error::Eval(format!(
            "{} cannot be cast to Number",
            type_name(other)
        ))),
    }
}

/// `(abs n)`: exact, for an integer, ratio or decimal. `i64::MIN` gives `9223372036854775808N`
/// (Clojure gives `i64::MIN` back, DIVERGENCES row 87).
fn abs(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("abs", args.len()));
    }
    match &args[0] {
        Value::Int(n) => match n.checked_abs() {
            Some(a) => Ok(Value::Int(a)),
            None => crate::value::integer(BigInt::from(*n).abs()),
        },
        Value::BigInt(b) => {
            mem::check(crate::numbers::room_bytes(b.bits()))?;
            crate::value::integer(b.abs())
        }
        Value::Ratio(r) => {
            mem::check(crate::numbers::room_bytes(r.num.bits().max(r.den.bits())))?;
            Value::ratio(r.num.abs(), r.den.clone())
        }
        Value::Decimal(d) => {
            mem::check(crate::numbers::room_bytes(d.unscaled.bits()))?;
            Value::decimal(d.unscaled.abs(), d.scale, d.approx)
        }
        Value::Double(d) => Ok(Value::Double(if *d < 0.0 || (*d == 0.0 && d.is_sign_negative()) { -*d } else { *d })),
        other => Err(Error::Eval(format!(
            "{} cannot be cast to Number",
            type_name(other)
        ))),
    }
}

/// "Value out of range for long: n" (the text is at most a few KB: ask the meter first).
fn long_range(n: &BigInt) -> Error {
    if let Err(e) = mem::check(crate::printer::display_temp(n.bits())) {
        return e;
    }
    Error::Eval(format!("Value out of range for long: {n}"))
}

/// `(long x)`: truncate toward zero to a long; a BigInt that fits becomes a long (`(long 0N)` is
/// `0`), one that does not is `Value out of range for long`. The bit operations need it: `mod`
/// of a BigInt stays a BigInt, as in Clojure (review of #117).
pub(super) fn long(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("long", args.len()));
    }
    Ok(Value::Int(match &args[0] {
        Value::Char(c) => i64::from(u32::from(*c)),
        Value::BigInt(b) => i64::try_from(b).map_err(|_| long_range(b))?,
        Value::Ratio(r) => {
            let q = &r.num / &r.den;
            i64::try_from(&q).map_err(|_| long_range(&q))?
        }
        other => trunc_i64(other)?,
    }))
}

/// `(int x)`: truncate toward zero; an error outside the 32-bit range of Clojure's `int`.
fn int(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("int", args.len()));
    }
    // A BigInt (or ratio) past the `i64` range: Clojure's `longCast` says "out of range for long".
    let n = match &args[0] {
        Value::Char(c) => i64::from(u32::from(*c)),
        Value::BigInt(b) => i64::try_from(b).map_err(|_| long_range(b))?,
        Value::Ratio(r) => {
            let q = &r.num / &r.den;
            i64::try_from(&q).map_err(|_| long_range(&q))?
        }
        other => trunc_i64(other)?,
    };
    if i32::try_from(n).is_err() {
        return Err(Error::Eval(format!("Value out of range for int: {n}")));
    }
    Ok(Value::Int(n))
}

/// `(char x)`: the character with that code; a character as it is. Codes past the 16 bits of a
/// Java char, and its surrogates, are out of range (DIVERGENCES).
fn char_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [x] = args else {
        return Err(arity_err("char", args.len()));
    };
    if let Value::Char(_) = x {
        return Ok(x.clone());
    }
    let n = match &*x {
        Value::BigInt(b) => i64::try_from(b).map_err(|_| long_range(b))?,
        other => trunc_i64(other)?,
    };
    match u32::try_from(n).ok().filter(|n| *n <= 0xFFFF).and_then(char::from_u32) {
        Some(c) => Ok(Value::Char(c)),
        None => Err(Error::Eval(format!("Value out of range for char: {n}"))),
    }
}

// ---- Bit operations ---------------------------------------------------------------------------

/// A bit operation's argument: a long. Clojure's `bitOpsCast` refuses every other type, a
/// BigInt included (`bit operation not supported for: class clojure.lang.BigInt`).
fn long_bits(v: &Value) -> Result<i64> {
    match v {
        Value::Int(n) => Ok(*n),
        other => Err(Error::Eval(format!(
            "bit operation not supported for: class {}",
            type_name(other)
        ))),
    }
}

/// `bit-and` `bit-or` `bit-xor`: two or more longs, folded left.
fn fold_bits(name: &str, args: &[Value], op: fn(i64, i64) -> i64) -> Result<Value> {
    if args.len() < 2 {
        return Err(arity_err(name, args.len()));
    }
    let mut acc = long_bits(&args[0])?;
    for a in &args[1..] {
        acc = op(acc, long_bits(a)?);
    }
    Ok(Value::Int(acc))
}

fn bit_and(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    fold_bits("bit-and", args, |a, b| a & b)
}

fn bit_or(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    fold_bits("bit-or", args, |a, b| a | b)
}

fn bit_xor(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    fold_bits("bit-xor", args, |a, b| a ^ b)
}

fn bit_not(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("bit-not", args.len()));
    }
    Ok(Value::Int(!long_bits(&args[0])?))
}

/// A shift: `(f x n)`, the count taken mod 64 as Java does.
fn shift(name: &str, args: &[Value], op: fn(i64, u32) -> i64) -> Result<Value> {
    if args.len() != 2 {
        return Err(arity_err(name, args.len()));
    }
    let x = long_bits(&args[0])?;
    let n = long_bits(&args[1])?;
    Ok(Value::Int(op(x, (n & 63) as u32)))
}

fn bit_shift_left(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    shift("bit-shift-left", args, |x, n| x.wrapping_shl(n))
}

fn bit_shift_right(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    shift("bit-shift-right", args, |x, n| x.wrapping_shr(n))
}

fn unsigned_bit_shift_right(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    shift("unsigned-bit-shift-right", args, |x, n| ((x as u64) >> n) as i64)
}
