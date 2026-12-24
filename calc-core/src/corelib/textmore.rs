//! Symbols, reading and formatting (CORE-7 batch B6, the part without metadata,
//! `docs/workstreams/WS-RT/clojure-core-coverage.md` §2): `gensym` `type` `read-string`
//! `clojure-version` `format` `printf`.
//!
//! `format` follows `java.util.Formatter` for the conversions an app uses: `%s %S %d %x %X %o %c
//! %b %B %f %n %%`, with an argument index (`%2$s`), the flags `- 0 + space ,`, a width and a
//! precision. A decimal is exact, so `%f` rounds it half up as Java rounds a BigDecimal. `%e`, `%g`,
//! `%a`, `%h` and the date conversions are an error (DIVERGENCES 129).
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::{Error, Result, Value, mem, seq};
use alloc::format;
use alloc::string::String;
use num_bigint::{BigInt, Sign};

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("gensym", gensym),
    row!("type", type_fn),
    row!("read-string", read_string),
    row!("clojure-version", clojure_version),
    row!("format", format_fn),
    row!("printf", printf),
];

/// `(gensym)` → `G__12`, `(gensym "x")` → `x13`: a fresh symbol, from a counter per environment.
fn gensym(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let prefix = match args {
        [] => "G__",
        [Value::Str(s)] => &**s,
        [Value::Symbol(s)] => &**s,
        [other] => return Err(Error::Eval(format!("gensym expects a string, got {}", seq::type_name(other)))),
        _ => return Err(arity_err("gensym", args.len())),
    };
    let n = cx.env().next_gensym();
    mem::check(prefix.len() + 16)?;
    Ok(Value::symbol(&format!("{prefix}{n}")))
}

/// `(type x)`: the name of `x`'s class, as a symbol (p'lisp has no class objects; DIVERGENCES 129).
fn type_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [Value::Nil] => Ok(Value::Nil),
        [v] => Ok(Value::symbol(v.tag().map_or(seq::type_name(v), |t| &t.name))),
        _ => Err(arity_err("type", args.len())),
    }
}

/// `(read-string s)`: the first form of `s`, as data (as `quote` gives it); the rest is not read.
fn read_string(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = match args {
        [Value::Str(s)] => s.clone(),
        [other] => return Err(Error::Eval(format!("{} cannot be cast to java.lang.String", seq::type_name(other)))),
        _ => return Err(arity_err("read-string", args.len())),
    };
    let form = crate::reader::read_first(&s)?;
    crate::forms::quote_charged(cx, &form)
}

fn clojure_version(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [] => Ok(Value::string("1.12.0")),
        _ => Err(arity_err("clojure-version", args.len())),
    }
}

fn format_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = format_text(cx, args, "format")?;
    mem::check(s.len())?;
    Ok(Value::string(&s))
}

/// `(printf fmt & args)`: `print` of `format`.
fn printf(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = format_text(cx, args, "printf")?;
    cx.env().print(&s)?;
    Ok(Value::Nil)
}

fn bad(m: &str) -> Error {
    Error::Eval(m.into())
}

/// One `%` spec: flags, width, precision.
#[derive(Default)]
struct Spec {
    left: bool,
    zero: bool,
    plus: bool,
    space: bool,
    group: bool,
    width: usize,
    precision: Option<usize>,
}

fn format_text(cx: &mut Cx<'_>, args: &mut [Value], name: &str) -> Result<String> {
    let Some((Value::Str(fmt), rest)) = args.split_first() else {
        return match args.first() {
            None => Err(arity_err(name, 0)),
            Some(v) => Err(Error::Eval(format!("{} cannot be cast to java.lang.String", seq::type_name(v)))),
        };
    };
    let fmt = fmt.clone();
    let mut out = String::new();
    let mut next = 0usize;
    let mut chars = fmt.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        cx.step()?;
        if c != '%' {
            mem::reserve_str(&mut out, c.len_utf8())?;
            out.push(c);
            continue;
        }
        // An argument index `n$`, the flags, the width and the precision, then the conversion.
        let mut digits = String::new();
        let mut spec = Spec::default();
        let mut index = None;
        loop {
            match chars.peek().map(|&(_, c)| c) {
                Some('-') if digits.is_empty() => spec.left = true,
                Some('0') if digits.is_empty() => spec.zero = true,
                Some('+') if digits.is_empty() => spec.plus = true,
                Some(' ') if digits.is_empty() => spec.space = true,
                Some(',') if digits.is_empty() => spec.group = true,
                Some(d @ '0'..='9') if digits.len() < 6 => digits.push(d),
                Some('0'..='9') => return Err(bad("format width too big")),
                Some('$') if !digits.is_empty() && index.is_none() => {
                    index = Some(digits.parse::<usize>().unwrap_or(0));
                    digits.clear();
                }
                _ => break,
            }
            chars.next();
        }
        spec.width = digits.parse().unwrap_or(0);
        if chars.peek().map(|&(_, c)| c) == Some('.') {
            chars.next();
            let mut p = String::new();
            while let Some(&(_, d @ '0'..='9')) = chars.peek() {
                if p.len() < 6 {
                    p.push(d);
                }
                chars.next();
            }
            spec.precision = Some(p.parse().unwrap_or(0));
        }
        let Some((_, conv)) = chars.next() else {
            return Err(bad("Format specifier '%' has no conversion"));
        };
        let piece = match conv {
            '%' => String::from("%"),
            'n' => String::from("\n"),
            _ => {
                let i = match index {
                    Some(0) => return Err(bad("Illegal format argument index 0")),
                    Some(i) => i - 1,
                    None => {
                        next += 1;
                        next - 1
                    }
                };
                let Some(arg) = rest.get(i) else {
                    return Err(bad(&format!("Format specifier '%{conv}' has no argument")));
                };
                convert(cx, conv, &spec, arg)?
            }
        };
        let padded = pad(piece, &spec, matches!(conv, 'd' | 'x' | 'X' | 'o' | 'f'))?;
        mem::reserve_str(&mut out, padded.len())?;
        out.push_str(&padded);
    }
    Ok(out)
}

/// The frames past `eval::BUILTIN_FRAME` from `format` to `str` of a `%s` argument (which may
/// realise a lazy seq through `cx`): `format_text` + `convert` = 248 + 304 B (thumbv8m release,
/// measured 2026-11-26), in 64-byte units, rounded up.
const COST_STR: usize = 9;

/// The text of one argument for `conv`, before padding.
#[inline(never)]
fn convert(cx: &mut Cx<'_>, conv: char, spec: &Spec, arg: &Value) -> Result<String> {
    let mismatch = || bad(&format!("{conv} != {}", seq::type_name(arg)));
    Ok(match conv {
        's' | 'S' => {
            let mut s = match arg {
                Value::Nil => String::from("null"),
                Value::Str(s) => {
                    mem::check(s.len())?;
                    String::from(&**s)
                }
                v => match super::text::str_of(&mut cx.deeper(COST_STR)?, v)? {
                    Value::Str(s) => String::from(&*s),
                    _ => String::new(),
                },
            };
            if let Some(p) = spec.precision {
                if let Some((at, _)) = s.char_indices().nth(p) {
                    s.truncate(at);
                }
            }
            if conv == 'S' { s.to_uppercase() } else { s }
        }
        'b' | 'B' => {
            let s = String::from(if matches!(arg, Value::Nil | Value::Bool(false)) { "false" } else { "true" });
            if conv == 'B' { s.to_uppercase() } else { s }
        }
        'c' => match arg {
            Value::Char(c) => String::from(*c),
            Value::Nil => String::from("null"),
            _ => return Err(mismatch()),
        },
        'd' => {
            let n = integer(arg).ok_or_else(mismatch)?;
            signed(digits(&n, 10, spec.group), n.sign() == Sign::Minus, spec)
        }
        'x' | 'X' | 'o' => {
            let radix = if conv == 'o' { 8 } else { 16 };
            let s = match arg {
                // A long prints as its 64-bit two's complement, as Java's.
                Value::Int(i) if radix == 16 => format!("{:x}", *i as u64),
                Value::Int(i) => format!("{:o}", *i as u64),
                _ => return Err(mismatch()),
            };
            if conv == 'X' { s.to_uppercase() } else { s }
        }
        // A double formats from its shortest decimal digits, rounded half up, as Java's does;
        // NaN and the infinities print Java's words.
        'f' if matches!(arg, Value::Double(x) if !x.is_finite()) => {
            #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
            let Value::Double(x) = arg else { unreachable!() };
            let s = if x.is_nan() { "NaN" } else if *x > 0.0 { "Infinity" } else { "-Infinity" };
            String::from(s)
        }
        'f' => match arg {
            Value::Decimal(_) | Value::Double(_) => {
                let p = spec.precision.unwrap_or(6);
                if p > 64 {
                    return Err(bad("precision too big"));
                }
                let (unscaled, scale) = match arg {
                    Value::Decimal(d) => (d.unscaled.clone(), d.scale),
                    Value::Double(x) => double_digits(*x),
                    #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
                    _ => unreachable!(),
                };
                let (neg, whole, frac) = fixed(&unscaled, scale, p)?;
                let mut s = digits(&whole, 10, spec.group);
                if p > 0 {
                    s.push('.');
                    let f = frac.to_str_radix(10);
                    for _ in f.len()..p {
                        s.push('0');
                    }
                    s.push_str(&f);
                }
                signed(s, neg, spec)
            }
            _ => return Err(mismatch()),
        },
        _ => return Err(bad(&format!("Unknown format conversion: '{conv}'"))),
    })
}

fn integer(v: &Value) -> Option<BigInt> {
    match v {
        // As Clojure: a `BigInt` (`5N`) is not a `java.math.BigInteger`, so `%d` refuses it.
        Value::Int(i) => Some(BigInt::from(*i)),
        _ => None,
    }
}

/// The digits of `|n|`, grouped by threes with `,` when `group`.
fn digits(n: &BigInt, radix: u32, group: bool) -> String {
    let s = n.magnitude().to_str_radix(radix);
    if !group {
        return s;
    }
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn signed(mut body: String, neg: bool, spec: &Spec) -> String {
    let sign = if neg {
        "-"
    } else if spec.plus {
        "+"
    } else if spec.space {
        " "
    } else {
        ""
    };
    body.insert_str(0, sign);
    body
}

/// `unscaled × 10^-scale` rounded half up (away from zero) to `p` decimals: the sign (of the
/// value, before rounding), the whole part and the `p` decimals as an integer.
/// A finite double's shortest decimal digits as `unscaled × 10^-scale` (`1.5` → `(15, 1)`).
fn double_digits(x: f64) -> (BigInt, i64) {
    let t = format!("{x:e}");
    let (mant, exp) = t.split_once('e').unwrap_or((t.as_str(), "0"));
    let exp: i64 = exp.parse().unwrap_or(0);
    let frac_len = mant.split_once('.').map_or(0, |(_, f)| f.len()) as i64;
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let unscaled = digits.parse::<BigInt>().unwrap_or_default();
    (unscaled, frac_len - exp)
}

fn fixed(unscaled: &BigInt, scale: i64, p: usize) -> Result<(bool, BigInt, BigInt)> {
    let neg = unscaled.sign() == Sign::Minus;
    let mag = BigInt::from(unscaled.magnitude().clone());
    let shift = p as i64 - scale;
    if shift.unsigned_abs() > 4096 {
        return Err(bad("too big"));
    }
    let ten = |k: u64| num_traits::pow(BigInt::from(10), k as usize);
    let scaled = if shift >= 0 {
        mag * ten(shift as u64)
    } else {
        let d = ten((-shift) as u64);
        let (q, r) = (&mag / &d, &mag % &d);
        if r * 2 >= d { q + 1 } else { q }
    };
    let unit = ten(p as u64);
    let (whole, frac) = (&scaled / &unit, &scaled % &unit);
    // As Java: the sign is the value's, so `-0.04` to one decimal is `-0.0`.
    Ok((neg, whole, frac))
}

/// Pad to the width: spaces on the left (or the right with `-`), or zeros after the sign with `0`.
fn pad(s: String, spec: &Spec, numeric: bool) -> Result<String> {
    let n = s.chars().count();
    if n >= spec.width {
        return Ok(s);
    }
    let fill = spec.width - n;
    let mut out = String::new();
    mem::reserve_str(&mut out, s.len() + fill)?;
    if spec.left {
        out.push_str(&s);
        out.extend(core::iter::repeat_n(' ', fill));
    } else if spec.zero && numeric {
        let sign_len = s.chars().next().filter(|c| matches!(c, '-' | '+' | ' ')).map_or(0, |_| 1);
        out.push_str(&s[..sign_len]);
        out.extend(core::iter::repeat_n('0', fill));
        out.push_str(&s[sign_len..]);
    } else {
        out.extend(core::iter::repeat_n(' ', fill));
        out.push_str(&s);
    }
    Ok(out)
}
