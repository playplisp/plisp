//! Built-in numeric functions. Owned by lane N (bullet 2). Contract: docs/CONTRACTS.md §11.4.
//!
//! Unprimed and primed names behave the same (calculator-safe): i64 arithmetic promotes to
//! BigInt on overflow, and BigInt is contagious (a BigInt input gives a BigInt result).
use crate::mem;
use crate::{Error, Result, Value};
use alloc::format;
use num_bigint::BigInt;

/// Refuse (`OutOfMemory`) before building a BigInt of about `bits` bits (S-110): the result and its
/// temporaries must fit under the ceiling. Every size here is capped by `MAX_BIGINT_BITS` (2 KB per
/// integer), so this is a handful of KB at most.
fn room(bits: u64) -> Result<()> {
    mem::check(room_bytes(bits))
}

/// The bytes `room(bits)` checks. Shared with tests/pow_room.rs so the two cannot drift.
#[doc(hidden)]
pub fn room_bytes(bits: u64) -> usize {
    bits.div_ceil(8) as usize + 32
}

/// Bits per digit of num-bigint's `BigUint` on the target: u32 on 32-bit pointers (thumbv8m), else
/// u64 (num-bigint's own `big_digit` choice). Multiplication picks its algorithm by digit count.
#[doc(hidden)]
pub const DIGIT_BITS: u64 = if cfg!(target_pointer_width = "32") {
    32
} else {
    64
};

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

/// The numeric built-in names that `apply` implements. Each has a row in `corelib/base.rs`, which
/// is how a symbol resolves to it (CONTRACTS §17.3; the atom functions moved there too).
pub const BUILTINS: &[&str] = &[
    "+", "+'", "-", "-'", "*", "*'", "inc", "inc'", "dec", "dec'", "zero?",
    // Rev 5 (§14.2–§14.3): exact division and the calculator built-ins.
    "/", "%", "sq", "pow", "sqrt",
];

/// The `&'static str` of the core-function row named `name` (any `corelib` table or native
/// namespace, so a snapshot can name every built-in), if there is one.
pub fn builtin(name: &str) -> Option<&'static str> {
    crate::corelib::by_builtin(name).map(|r| r.name)
}

/// Exact comparison across `Int`, `BigInt`, `Ratio`, `Decimal` (the `approx` flag is ignored);
/// `None` if either is not a number (CONTRACTS §17.7). The cross products are bounded by the
/// number caps (`MAX_BIGINT_BITS`, `MAX_DECIMAL_SCALE`): a few KB of temporaries at most.
///
/// With a double on either side both compare as doubles, as Clojure does; a NaN gives `None`
/// (callers that take numbers check [`is_nan`] first).
pub fn num_cmp(a: &Value, b: &Value) -> Option<core::cmp::Ordering> {
    if let (Value::Int(x), Value::Int(y)) = (a, b) {
        return Some(x.cmp(y));
    }
    if matches!(a, Value::Double(_)) || matches!(b, Value::Double(_)) {
        return to_f64(a)?.partial_cmp(&to_f64(b)?);
    }
    let (an, ad, _, _) = to_q(a)?;
    let (bn, bd, _, _) = to_q(b)?;
    // Both denominators are positive.
    Some((an * &bd).cmp(&(bn * &ad)))
}

/// True for a NaN double.
pub fn is_nan(v: &Value) -> bool {
    matches!(v, Value::Double(d) if d.is_nan())
}

/// The nearest double to any number (`double`, contagion, `plisp_to_double`); `None` for a
/// non-number. An integer or decimal is rounded once (through its decimal text, which core's
/// parser rounds correctly); a ratio divides two rounded parts, scaled to stay finite.
pub fn to_f64(v: &Value) -> Option<f64> {
    use num_traits::ToPrimitive;
    match v {
        Value::Double(d) => Some(*d),
        Value::Int(i) => Some(*i as f64),
        Value::BigInt(b) => b.to_f64(),
        Value::Decimal(d) => format!("{}e{}", d.unscaled, -d.scale).parse().ok(),
        Value::Ratio(r) => {
            let shift = r.num.bits().max(r.den.bits()).saturating_sub(1000);
            let (n, d) = (&r.num >> shift, &r.den >> shift);
            let (n, d) = (n.to_f64()?, d.to_f64()?);
            Some(if d == 0.0 { r.num.to_f64()? / r.den.to_f64()? } else { n / d })
        }
        _ => None,
    }
}

/// The correctly rounded square root of a double (core has no `sqrt` without `std` or `libm`;
/// clojure.math brings libm later, CADR-0237). Exact integer root of the scaled significand, with a
/// sticky bit for the remainder, so the one rounding to 53 bits is to nearest.
fn sqrt_f64(x: f64) -> f64 {
    use num_integer::Roots;
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 || x.is_infinite() {
        return x;
    }
    // x = m * 2^e, m an integer of at most 53 bits.
    let bits = x.to_bits();
    let (exp, frac) = ((bits >> 52) as i64, bits & ((1u64 << 52) - 1));
    let (m, e) = if exp == 0 { (frac, -1074) } else { (frac | (1u64 << 52), exp - 1075) };
    let bl = 64 - i64::from(m.leading_zeros());
    let mut s = 127 - bl;
    if (e - s) % 2 != 0 {
        s -= 1;
    }
    let big = u128::from(m) << s;
    let mut r = big.sqrt();
    if r * r != big {
        r |= 1; // sticky: the true root is a little more than r
    }
    let k = (e - s) / 2;
    (r as f64) * f64::from_bits(((k + 1023) as u64) << 52)
}

/// `x` to the whole power `n` by squaring (a double base or exponent; `pow` on doubles).
fn powi_f64(mut x: f64, n: i64) -> f64 {
    let mut e = n.unsigned_abs();
    let mut r = 1.0;
    while e > 0 {
        if e & 1 == 1 {
            r *= x;
        }
        x *= x;
        e >>= 1;
    }
    if n < 0 { 1.0 / r } else { r }
}

/// Largest integer the calculator will build, in bits (~4900 decimal digits). An arithmetic
/// result above it is `Error::Eval("too big")`, so any BigInt that exists can be printed and fits
/// the 256 KB heap. Clojure's integers are unbounded (docs/DIVERGENCES.md).
pub const MAX_BIGINT_BITS: u64 = 16384;

#[derive(Clone, Copy)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
}

fn div_by_zero() -> Error {
    Error::Eval("\u{F7} by zero".into())
}

fn too_big() -> Error {
    Error::Eval("too big".into())
}

/// A number as an exact fraction `n/d` (d > 0, not necessarily reduced), plus whether it was a
/// decimal and whether it was approximate. `None` for a non-number.
fn to_q(v: &Value) -> Option<(BigInt, BigInt, bool, bool)> {
    match v {
        Value::Int(i) => Some((BigInt::from(*i), BigInt::from(1), false, false)),
        Value::BigInt(b) => Some((b.clone(), BigInt::from(1), false, false)),
        Value::Ratio(r) => Some((r.num.clone(), r.den.clone(), false, false)),
        Value::Decimal(d) => {
            let ten = BigInt::from(10);
            let p = num_traits::pow(ten, d.scale.unsigned_abs() as usize);
            if d.scale >= 0 {
                Some((d.unscaled.clone(), p, true, d.approx))
            } else {
                Some((&d.unscaled * p, BigInt::from(1), true, d.approx))
            }
        }
        _ => None,
    }
}

fn pow10(k: i64) -> BigInt {
    num_traits::pow(BigInt::from(10), k as usize)
}

/// Call built-in `name` (one of `BUILTINS`) with already-evaluated `args`.
pub fn apply(name: &str, args: &[Value]) -> Result<Value> {
    let one = Value::Int(1);
    match name {
        "+" | "+'" => fold(name, Op::Add, Value::Int(0), args),
        "*" | "*'" => fold(name, Op::Mul, Value::Int(1), args),
        "-" | "-'" => match args {
            [] => Err(arity(name, 0)),
            // `(- 0.0)` is `-0.0`, which `0 - 0.0` is not.
            [Value::Double(d)] => Ok(Value::Double(-*d)),
            [x] => bin(name, Op::Sub, Value::Int(0), x),
            [first, rest @ ..] => fold(name, Op::Sub, first.clone(), rest),
        },
        "inc" | "inc'" => one_arg(name, args).and_then(|x| bin(name, Op::Add, x.clone(), &one)),
        "dec" | "dec'" => one_arg(name, args).and_then(|x| bin(name, Op::Sub, x.clone(), &one)),
        "zero?" => match one_arg(name, args)? {
            Value::Int(n) => Ok(Value::Bool(*n == 0)),
            Value::BigInt(b) => Ok(Value::Bool(b.bits() == 0)),
            // A normalized ratio is never zero.
            Value::Ratio(_) => Ok(Value::Bool(false)),
            Value::Decimal(d) => Ok(Value::Bool(d.unscaled.bits() == 0)),
            Value::Double(d) => Ok(Value::Bool(*d == 0.0)),
            _ => Err(not_numbers(name)),
        },
        "/" => match args {
            [] => Err(arity(name, 0)),
            [x] => bin(name, Op::Div, one, x),
            [first, rest @ ..] => fold(name, Op::Div, first.clone(), rest),
        },
        "%" => one_arg(name, args).and_then(|x| bin(name, Op::Div, x.clone(), &Value::Int(100))),
        "sq" => one_arg(name, args).and_then(|x| bin(name, Op::Mul, x.clone(), x)),
        "pow" => match args {
            [x, n] => pow(x, n),
            _ => Err(arity(name, args.len())),
        },
        "sqrt" => one_arg(name, args).and_then(sqrt),
        _ => Err(Error::Eval(format!("Unable to resolve symbol: {name}"))),
    }
}

fn arity(name: &str, n: usize) -> Error {
    Error::Eval(format!("Wrong number of args ({n}) passed to: {name}"))
}

fn not_numbers(name: &str) -> Error {
    Error::Eval(format!("{name} expects numbers"))
}

fn one_arg<'a>(name: &str, args: &'a [Value]) -> Result<&'a Value> {
    match args {
        [x] => Ok(x),
        _ => Err(arity(name, args.len())),
    }
}

/// Left fold `op` over `args` starting from `init` (which is validated by the first `bin`, or
/// here when `args` is empty).
fn fold(name: &str, op: Op, init: Value, args: &[Value]) -> Result<Value> {
    if !init.is_number() {
        return Err(not_numbers(name));
    }
    let mut acc = init;
    for a in args {
        acc = bin(name, op, acc, a)?;
    }
    Ok(acc)
}

/// One operation, taking the accumulator by value. i64 x i64 stays on the checked fast path and
/// allocates nothing; BigInt operands are combined with i64 operands without promoting them.
fn bin(name: &str, op: Op, a: Value, b: &Value) -> Result<Value> {
    macro_rules! go {
        ($x:expr, $y:expr) => {
            match op {
                Op::Add => $x + $y,
                Op::Sub => $x - $y,
                Op::Mul => $x * $y,
                Op::Div => unreachable!(),
            }
        };
    }
    // Contagion (CADR-0237 §6): a double with any number gives a double. Division by zero gives
    // an infinity or NaN, as Clojure's double division does.
    if matches!(a, Value::Double(_)) || matches!(b, Value::Double(_)) {
        let (Some(x), Some(y)) = (to_f64(&a), to_f64(b)) else {
            return Err(not_numbers(name));
        };
        return Ok(Value::Double(match op {
            Op::Add => x + y,
            Op::Sub => x - y,
            Op::Mul => x * y,
            Op::Div => x / y,
        }));
    }
    if matches!(a, Value::BigInt(_)) || matches!(b, Value::BigInt(_)) {
        let (x, y) = (weight(&a), weight(b));
        room(if matches!(op, Op::Mul) {
            x + y
        } else {
            x.max(y) + 64
        })?;
    }
    let r: BigInt = match (&a, b) {
        (Value::Int(x), Value::Int(y)) => {
            let r = match op {
                Op::Add => x.checked_add(*y),
                Op::Sub => x.checked_sub(*y),
                Op::Mul => x.checked_mul(*y),
                // Exact quotient only; checked_rem is None for y = 0 and for MIN / -1.
                Op::Div => match x.checked_rem(*y) {
                    Some(0) => x.checked_div(*y),
                    _ => None,
                },
            };
            match r {
                Some(n) => return Ok(Value::Int(n)),
                None if matches!(op, Op::Div) => return general(name, op, &a, b),
                None => go!(BigInt::from(*x), *y),
            }
        }
        (Value::BigInt(_) | Value::Int(_), Value::BigInt(_) | Value::Int(_))
            if matches!(op, Op::Div) =>
        {
            return general(name, op, &a, b);
        }
        (Value::BigInt(x), Value::Int(y)) => go!(x, *y),
        (Value::BigInt(x), Value::BigInt(y)) => go!(x, y),
        (Value::Int(x), Value::BigInt(y)) => go!(x, y),
        _ => return general(name, op, &a, b),
    };
    if r.bits() > MAX_BIGINT_BITS {
        return Err(too_big());
    }
    Ok(Value::BigInt(r))
}

/// Exact fraction arithmetic for every operand mix that is not integer-only (and integer `/`).
fn general(name: &str, op: Op, a: &Value, b: &Value) -> Result<Value> {
    // to_q clones the parts, the cross products are about their sum, and `ratio`/`decimal` make
    // a few more copies: measured ~5x the weight.
    room(5 * (weight(a) + weight(b)))?;
    let (Some((an, ad, adec, aap)), Some((bn, bd, bdec, bap))) = (to_q(a), to_q(b)) else {
        return Err(not_numbers(name));
    };
    let (n, d) = match op {
        Op::Add => (&an * &bd + &bn * &ad, &ad * &bd),
        Op::Sub => (&an * &bd - &bn * &ad, &ad * &bd),
        Op::Mul => (&an * &bn, &ad * &bd),
        Op::Div => (&an * &bd, &ad * &bn),
    };
    let any_dec = adec || bdec || aap || bap;
    let v = finish(n, d, any_dec, aap || bap)?;
    // Clojure parity: an integral result of ratio arithmetic is a BigInt, and so is an exact
    // integer quotient with a BigInt operand (`(/ 10N 2)` -> 5N).
    let is_ratio = |x: &Value| matches!(x, Value::Ratio(_));
    let is_big = |x: &Value| matches!(x, Value::BigInt(_));
    if let Value::Int(x) = v
        && !any_dec
        && (is_ratio(a) || is_ratio(b) || (matches!(op, Op::Div) && (is_big(a) || is_big(b))))
    {
        return Ok(Value::BigInt(BigInt::from(x)));
    }
    Ok(v)
}

/// `n/d` by the §14.2 result rule: a decimal when any operand was one, else a ratio or integer.
fn finish(n: BigInt, d: BigInt, any_decimal: bool, approx: bool) -> Result<Value> {
    if any_decimal || approx {
        Value::decimal_or_ratio(n, d, approx)
    } else {
        Value::ratio(n, d)
    }
}

/// The bits `pow` asks `room` for before it runs `num_traits::pow(bn, m)` and `pow(bd, m)`.
/// Test seam (tests/pow_room.rs compares it with the measured peak); not part of the API.
#[doc(hidden)]
pub fn pow_room_bits(bn: &BigInt, bd: &BigInt, m: u64, dec: bool, neg: bool) -> u64 {
    pow_room_bits_dw(bn, bd, m, dec, neg, DIGIT_BITS)
}

/// A fixed allowance (128 bytes, in bits) added to every pow estimate: the few small live blocks
/// (parts, exponent, records) are bigger on the 32-bit device than half their host size, so a
/// device-equivalent measurement under-counts them by a few bytes each.
const POW_ALLOWANCE_BITS: u64 = 128 * 8;

/// The scratch of one `Value::decimal` strip step beyond the number and its quotient: `10^c`
/// for c up to `STRIP_CHUNK` (about 3.3 bits a digit), its squarings in `pow`, and the remainder.
const STRIP_SCRATCH_BITS: u64 = 16 * crate::value::STRIP_CHUNK as u64;

/// `pow_room_bits` for a digit width `dw` (32 or 64), so a test can evaluate the device's
/// estimate on a 64-bit host. `dec`: the result goes through `Value::decimal_or_ratio`; `neg`:
/// the exponent is negative (the numerator's power becomes the denominator).
#[doc(hidden)]
pub fn pow_room_bits_dw(bn: &BigInt, bd: &BigInt, m: u64, dec: bool, neg: bool, dw: u64) -> u64 {
    use num_traits::Signed;
    let rn = power_bits_ub(bn, m);
    let pn = pow_peak_bits(bn, rn, m, dw);
    // A whole base has denominator 1, whose power stays 1: it adds nothing (MS9, review LOW).
    // The denominator's power runs after the numerator's, which is then live.
    let whole = bd.bits() == 1 && !bd.is_negative();
    let rd = if whole { 1 } else { power_bits_ub(bd, m) };
    let mut peak = pn;
    if !whole {
        peak = peak.max(rn + pow_peak_bits(bd, rd, m, dw));
    }
    if dec {
        // `decimal_or_ratio` on the two powers (a decimal exponent): gcd copies both, the
        // 2/5 factor loop copies the denominator, then `10^scale / den` and `num * factor`.
        // The scale is at most bits(den), den being the denominator's power (the numerator's
        // when the exponent is negative), and 10^scale takes 3.33 bits a digit (4, capped at
        // `MAX_DECIMAL_SCALE`). Measured up to ~10 x the parts' sum; 8 x as in `pow_decimal`.
        let cap = crate::value::MAX_DECIMAL_SCALE as u64;
        let dbits = if neg { rn } else { rd };
        let t = 4 * dbits.min(cap);
        // A whole base to a positive power has the denominator 1: gcd and the product copy the
        // numerator a few times and no more (measured 2.0 x the parts' sum, so K = 4).
        let k = if whole && !neg { 4 } else { 8 };
        peak = peak.max(k * (rn + rd + t));
        // `Value::decimal` then strips trailing decimal zeros in chunks of `STRIP_CHUNK`
        // digits: the unscaled part (at most rn + t bits), its quotient, and a small 10^c.
        peak = peak.max(rn + rd + 2 * (rn + t) + STRIP_SCRATCH_BITS);
    }
    peak + POW_ALLOWANCE_BITS
}

/// True for `+-2^k`: every digit is zero but the top one.
fn is_pow2(b: &BigInt) -> bool {
    b.bits() > 0 && b.trailing_zeros() == Some(b.bits() - 1)
}

/// The peak, in bits, of `num_traits::pow(b, m)` whose result has at most `r` bits.
///
/// `num_traits::pow` squares the base (`base.clone() * base`: clone + base + product = 4 x the
/// base) and multiplies it into the accumulator (`acc * base.clone()`: 2 x acc + 3 x base). With
/// h the highest set bit of m, base = b^h and acc = b^(m-h) at the last step, so the peak is
/// `2m + h` powers of b (3m when m = h, about 2.5m just under 2h): `(2m + h) / m` times the
/// result. The multiply in num-bigint adds scratch of its own, by DIGIT count (`mac3`: long
/// multiplication up to 32 digits, Karatsuba up to 256, Toom-3 when the smaller operand has more
/// than 256), so the factor depends on the digit width `dw` of the target. Above 256 result
/// digits the scratch grows past 15/8 from deeper Karatsuba recursion (255^1540, a 385-digit
/// result, multiplies 128- and 129-digit operands, so no Toom-3 yet, and is +3.6% over 15/8),
/// and Toom-3 joins above about 512 result digits. So the switch is at 256 digits: u32 digits
/// reach it at 8192-bit results, u64 digits at 16384 (the cap, so never on the host). The
/// factors are fitted, not derived (host, and the device's digit counts by doubling m):
/// F = 15/8 up to 256 digits, F = 21/8 above. A power of two (all digits zero but the top)
/// needs none: F = 9/8 at any size.
fn pow_peak_bits(b: &BigInt, r: u64, m: u64, dw: u64) -> u64 {
    if m == 0 {
        return 0;
    }
    let h = 1u64 << (63 - m.leading_zeros());
    let f = if is_pow2(b) {
        9
    } else if r.div_ceil(dw) > 256 {
        21
    } else {
        15
    };
    (f * (2 * m + h) * r).div_ceil(8 * m)
}

/// An upper bound of the bits of `|b|^m`: `ceil(m * log2|b|)`, with log2 taken from the top 16
/// bits of `b` (rounded up) by the square-and-compare method in 1/256 steps, plus 2/256. Never
/// above `bits(b) * m`. Integer only (no float, no libm) so it holds on thumbv8m too.
fn power_bits_ub(b: &BigInt, m: u64) -> u64 {
    let nb = b.bits();
    if nb <= 1 {
        // 0 and +-1: the power is 0 or 1 (1 bit), whatever m.
        return nb;
    }
    let mag = b.magnitude();
    let top = if nb >= 16 {
        (mag >> (nb - 16)).iter_u32_digits().next()
    } else {
        (mag << (16 - nb)).iter_u32_digits().next()
    };
    let mut x = top.unwrap_or(0xffff) as u64 + 1; // in [2^15, 2^16]: 1.0 .. 2.0 with 15 fraction bits
    let mut f = 0u64;
    for i in 1..=8 {
        x = (x * x) >> 15;
        if x >= 1 << 16 {
            x >>= 1;
            f |= 1 << (8 - i);
        }
    }
    let l_q8 = (nb - 1) * 256 + f + 2;
    (m * l_q8).div_ceil(256).min(nb * m)
}

/// `(pow x n)`: `n` a whole number; exact. Refuses `too big` before computing.
fn pow(x: &Value, n: &Value) -> Result<Value> {
    use num_traits::{Signed, Zero};
    if !x.is_number() {
        return Err(not_numbers("pow"));
    }
    if matches!(x, Value::Double(_)) || matches!(n, Value::Double(_)) {
        let b = to_f64(x).ok_or_else(|| not_numbers("pow"))?;
        return match n {
            Value::Int(i) => Ok(Value::Double(powi_f64(b, *i))),
            Value::Double(e) if *e % 1.0 == 0.0 && *e > -9.0e18 && *e < 9.0e18 => {
                Ok(Value::Double(powi_f64(b, *e as i64)))
            }
            _ => Err(Error::Eval(
                "pow: a fractional power of a double is not in this build (clojure.math/pow)".into(),
            )),
        };
    }
    let e: BigInt = match n {
        Value::Int(i) => BigInt::from(*i),
        Value::BigInt(b) => b.clone(),
        // u * 10^k with k >= 10 is at least 10^10 > 2^31 in magnitude (and even, u != 0): build
        // a stand-in with the same sign, parity and size class instead of the 10^k (S-110: no
        // allocation before the check). 0 and +-1 bases give the same result as before.
        Value::Decimal(d) if !d.approx && d.scale < -9 && !d.unscaled.is_zero() => {
            BigInt::from(if d.unscaled.is_negative() {
                -(1i64 << 40)
            } else {
                1i64 << 40
            })
        }
        Value::Decimal(d) if !d.approx && d.scale <= 0 => &d.unscaled * pow10(-d.scale),
        Value::Ratio(_) | Value::Decimal(_) => {
            return Err(Error::Eval("pow needs a whole exponent".into()));
        }
        _ => return Err(not_numbers("pow")),
    };
    let exp_dec = matches!(n, Value::Decimal(_));
    if let Value::Decimal(d) = x {
        return pow_decimal(d.unscaled.clone(), d.scale, d.approx, x, &e);
    }
    let Some((bn, bd, _, approx)) = to_q(x) else {
        return Err(not_numbers("pow"));
    };
    let dec = exp_dec;
    let neg = e.is_negative();
    let (pn, pd) = if bn.is_zero() || (bd.bits() == 1 && bn.magnitude().bits() == 1) {
        // 0 and +-1: the result is known without computing a power.
        if bn.is_zero() {
            if e.is_zero() {
                (BigInt::from(1), BigInt::from(1))
            } else if neg {
                return Err(div_by_zero());
            } else {
                (BigInt::zero(), BigInt::from(1))
            }
        } else if bn.is_negative() && e.bit(0) {
            (BigInt::from(-1), BigInt::from(1))
        } else {
            (BigInt::from(1), BigInt::from(1))
        }
    } else {
        // Every other base has a part of 2+ bits, so any |n| above the cap is too big.
        if e.bits() > 31 {
            return Err(too_big());
        }
        let m = e.magnitude().iter_u32_digits().next().unwrap_or(0) as u64;
        let lo = |b: &BigInt| b.bits().saturating_sub(1) * m;
        if lo(&bn) > MAX_BIGINT_BITS || lo(&bd) > MAX_BIGINT_BITS {
            return Err(too_big());
        }
        room(pow_room_bits(&bn, &bd, m, dec || approx, neg))?;
        let m = m as usize;
        (num_traits::pow(bn, m), num_traits::pow(bd, m))
    };
    let (rn, rd) = if neg { (pd, pn) } else { (pn, pd) };
    if matches!(x, Value::BigInt(_)) && !neg && !dec {
        // BigInt contagion: a BigInt base stays BigInt.
        if rn.bits() > MAX_BIGINT_BITS {
            return Err(too_big());
        }
        return Ok(Value::BigInt(rn));
    }
    let v = finish(rn, rd, dec, approx)?;
    match v {
        // Ratio arithmetic that comes out whole is a BigInt (Clojure parity).
        Value::Int(i) if !dec && matches!(x, Value::Ratio(_)) => Ok(Value::BigInt(BigInt::from(i))),
        v => Ok(v),
    }
}

/// The bits `pow_decimal` asks `room` for (exact decimal base). Test seam, as `pow_room_bits`.
#[doc(hidden)]
pub fn pow_decimal_room_bits(u: &BigInt, scale: i64, m: u64, neg: bool) -> u64 {
    let dw = DIGIT_BITS;
    let p = power_bits_ub(u, m);
    let mut pos = pow_peak_bits(u, p, m, dw);
    // `Value::decimal` strips trailing decimal zeros in chunks: the number, its quotient and a
    // small 10^c (`STRIP_CHUNK`), with the result live.
    let ten = BigInt::from(10);
    pos = pos.max(2 * p + STRIP_SCRATCH_BITS);
    if !neg {
        // `pow(u, m)`, then `Value::decimal` (strips zeros: small against the pow).
        return pos + POW_ALLOWANCE_BITS;
    }
    // A negative exponent also builds 10^|scale*m| (a pow of its own, with the first power
    // live), then `decimal_or_ratio` / a product: gcd, the 2/5 factor loop, `10^k / den` and
    // `num * factor` hold the two parts and several copies of them (measured up to 6.4 x their
    // sum at the large end, so K = 8).
    // The 2/5 factors of the denominator (`pu`, or 10^ps) set the scale `decimal_or_ratio`
    // builds 10^scale for: at most max(ps, bits(pu)), also for a scale-0 base (2.0, 5.0, 20.0).
    let ps = scale.unsigned_abs() * m;
    let t10 = power_bits_ub(&ten, ps);
    // A negative scale makes the denominator `pu * 10^ps`, whose 2s number up to bits(pu) + ps.
    let reach = if scale < 0 { p + ps } else { ps.max(p) };
    let t = 4 * reach.min(crate::value::MAX_DECIMAL_SCALE as u64);
    pos.max(p + pow_peak_bits(&ten, t10, ps, dw))
        // A negative scale also holds the denominator's `10^ps` (`t10` bits) with the parts.
        .max(8 * (p + t + if scale < 0 { t10 } else { 0 }))
        + POW_ALLOWANCE_BITS
}

/// `(pow x e)` for a decimal base, `x` being that decimal as a `Value`. Exact decimals are
/// raised on the unscaled part and scale (checked before computing); approximate ones by
/// square-and-multiply with a 12-digit rounding at every step.
fn pow_decimal(u: BigInt, scale: i64, approx: bool, x: &Value, e: &BigInt) -> Result<Value> {
    use num_traits::{Signed, Zero};
    let neg = e.is_negative();
    if u.is_zero() {
        if e.is_zero() {
            return Value::decimal(BigInt::from(1), 0, approx);
        }
        if neg {
            return Err(div_by_zero());
        }
        return Value::decimal(BigInt::zero(), 0, approx);
    }
    if scale == 0 && u.magnitude().bits() == 1 {
        let odd = e.bit(0) && u.is_negative();
        return Value::decimal(BigInt::from(if odd { -1 } else { 1 }), 0, approx);
    }
    if e.bits() > 31 {
        return Err(too_big());
    }
    let m = e.magnitude().iter_u32_digits().next().unwrap_or(0) as u64;
    if approx {
        if m == 0 {
            return Value::decimal(BigInt::from(1), 0, true);
        }
        let (mut m, mut base, mut acc): (u64, Value, Option<Value>) = (m, x.clone(), None);
        while m > 0 {
            if m & 1 == 1 {
                acc = Some(match acc {
                    None => base.clone(),
                    Some(r) => bin("pow", Op::Mul, r, &base)?,
                });
            }
            m >>= 1;
            if m > 0 {
                base = bin("pow", Op::Mul, base.clone(), &base)?;
            }
        }
        let acc = acc.unwrap_or(Value::Int(1));
        return if neg {
            bin("pow", Op::Div, Value::Int(1), &acc)
        } else {
            Ok(acc)
        };
    }
    let lo = u.bits().saturating_sub(1) * m;
    if lo > MAX_BIGINT_BITS || scale.unsigned_abs() * m > crate::value::MAX_DECIMAL_SCALE as u64 {
        return Err(too_big());
    }
    room(pow_decimal_room_bits(&u, scale, m, neg))?;
    let pu = num_traits::pow(u, m as usize);
    let ps = scale * m as i64;
    if !neg {
        return Value::decimal(pu, ps, false);
    }
    // 1 / (pu * 10^-ps)
    if ps >= 0 {
        Value::decimal_or_ratio(pow10(ps), pu, false)
    } else {
        Value::decimal_or_ratio(BigInt::from(1), pu * pow10(-ps), false)
    }
}

/// `(sqrt x)`: exact for rational perfect squares, else 12 significant digits, approximate.
fn sqrt(x: &Value) -> Result<Value> {
    use num_integer::Integer;
    use num_traits::Signed;
    if let Value::Double(d) = x {
        return Ok(Value::Double(sqrt_f64(*d)));
    }
    // Exact roots copy the parts (`to_q`, gcd, `sqrt`, the squares): measured ~8x the weight.
    room(8 * weight(x))?;
    let Some((n, d, dec, approx)) = to_q(x) else {
        return Err(not_numbers("sqrt"));
    };
    if n.is_negative() {
        return Err(Error::Eval("sqrt of a negative number".into()));
    }
    let g = n.gcd(&d);
    let (n, d) = if g.bits() > 1 {
        (n / &g, d / &g)
    } else {
        (n, d)
    };
    let (rn, rd) = (n.sqrt(), d.sqrt());
    if &rn * &rn == n && &rd * &rd == d {
        return match x {
            Value::Int(_) => crate::value::integer(rn),
            Value::BigInt(_) => Ok(Value::BigInt(rn)),
            _ => finish(rn, rd, dec, approx),
        };
    }
    sqrt_approx(&n, &d)
}

/// sqrt(n/d) rounded half-up to `APPROX_DIGITS` significant digits, with integers only: pick a
/// scale k so that s = floor(sqrt(n/d * 100^k)) has exactly APPROX_DIGITS digits (floor of the
/// root of a floor is the floor of the root), then round up when the remainder is at least a half,
/// i.e. when (2s+1)^2 * d <= 4 * n * 100^k. A non-square rational root is irrational: no ties.
fn sqrt_approx(n: &BigInt, d: &BigInt) -> Result<Value> {
    let digits = |b: &BigInt| (b.bits() * 30103 / 100_000 + 1) as i64;
    let want = crate::value::APPROX_DIGITS as i64;
    let mut k: i64 = want - (digits(n) - digits(d)).div_euclid(2);
    for _ in 0..8 {
        if k.abs() > crate::value::MAX_DECIMAL_SCALE {
            return Err(too_big());
        }
        // 10^(2k) takes about 6.7 bits per unit of k; `num`, `den` and the root hold copies.
        room(4 * (n.bits() + d.bits() + 7 * k.unsigned_abs()))?;
        let (num, den) = if k >= 0 {
            (n * pow10(2 * k), d.clone())
        } else {
            (n.clone(), d * pow10(-2 * k))
        };
        let mut s = (&num / &den).sqrt();
        let len = alloc::string::ToString::to_string(&s).len() as i64;
        if len == want {
            let t = &s * 2 + 1;
            if &t * &t * &den <= num * 4 {
                s += 1;
            }
            return Value::decimal(s, k, true);
        }
        k += want - len;
    }
    Err(too_big())
}
