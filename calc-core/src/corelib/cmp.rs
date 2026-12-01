//! Comparison (CONTRACTS §17.7): `not=` `<` `>` `<=` `>=` `compare` `min` `max` `not` `identical?`.
//! Lane J7, task T14 (CLJ1-T14). Numbers compare through `numbers::num_cmp` (exact across Int,
//! BigInt, Ratio, Decimal, CADR-0002); `compare` follows `clojure.lang.Util.compare`.
//!
//! Stack: nothing here recurses. `compare` on nested vectors keeps its own explicit stack (at most
//! `MAX_VALUE_DEPTH` frames, grown through `mem`), so no depth charge is needed and a deep value
//! cannot overflow the Rust stack. Each compared item counts one eval step (cancel, low memory).
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::value::{Gc, Seq};
use crate::{Error, Result, Value, mem, numbers};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::cmp::Ordering;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "not=",
        f: not_equal,
    },
    CoreFn { name: "<", f: lt },
    CoreFn { name: ">", f: gt },
    CoreFn { name: "<=", f: le },
    CoreFn { name: ">=", f: ge },
    CoreFn {
        name: "compare",
        f: compare,
    },
    CoreFn {
        name: "min",
        f: min,
    },
    CoreFn {
        name: "max",
        f: max,
    },
    CoreFn {
        name: "not",
        f: not,
    },
    CoreFn {
        name: "identical?",
        f: identical,
    },
];

fn not_numbers(name: &str) -> Error {
    Error::Eval(format!("{name} expects numbers"))
}

/// `(not= x y & more)` is `(not (apply = x y more))`: it runs the `=` row and negates.
fn not_equal(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.is_empty() {
        return Err(arity_err("not=", 0));
    }
    let eq = super::core("=").ok_or_else(|| Error::Eval("not=: `=` is missing".to_string()))?;
    match (eq.f)(cx, args)? {
        Value::Bool(b) => Ok(Value::Bool(!b)),
        other => Ok(other),
    }
}

/// Clojure `<` `>` `<=` `>=`: one argument is `true` without a check; more are compared pairwise
/// from the left and stop at the first `false`, so `(< 2 1 :a)` is `false` and `(< 1 2 :a)` is an
/// error, as in Clojure. A non-number in a pair compared is an eval error (`nil` too).
fn order(
    name: &str,
    cx: &mut Cx<'_>,
    args: &mut [Value],
    ok: fn(Ordering) -> bool,
) -> Result<Value> {
    if args.is_empty() {
        return Err(arity_err(name, 0));
    }
    for i in 1..args.len() {
        cx.step()?;
        let (a, b) = (&args[i - 1], &args[i]);
        let Some(o) = numbers::num_cmp(a, b) else {
            // Any comparison with NaN is false, as in Clojure.
            if a.is_number() && b.is_number() {
                return Ok(Value::Bool(false));
            }
            return Err(not_numbers(name));
        };
        if !ok(o) {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}

fn lt(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    order("<", cx, args, |o| o == Ordering::Less)
}

fn gt(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    order(">", cx, args, |o| o == Ordering::Greater)
}

fn le(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    order("<=", cx, args, |o| o != Ordering::Greater)
}

fn ge(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    order(">=", cx, args, |o| o != Ordering::Less)
}

/// `min` / `max`: a left fold of `(if (< x y) x y)` / `(if (> x y) x y)` (so a tie keeps the later
/// argument, as Clojure does). One argument is returned unchecked.
fn extreme(name: &str, keep: Ordering, cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.is_empty() {
        return Err(arity_err(name, 0));
    }
    let mut best = core::mem::replace(&mut args[0], Value::Nil);
    for x in &mut args[1..] {
        cx.step()?;
        let x = core::mem::replace(x, Value::Nil);
        match numbers::num_cmp(&best, &x) {
            // A NaN on either side wins, as Clojure's `max` of doubles gives NaN.
            None if best.is_number() && x.is_number() => {
                if numbers::is_nan(&x) {
                    best = x;
                }
            }
            None => return Err(not_numbers(name)),
            Some(o) if o != keep => best = x,
            Some(_) => {}
        }
    }
    Ok(best)
}

fn min(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    extreme("min", Ordering::Less, cx, args)
}

fn max(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    extreme("max", Ordering::Greater, cx, args)
}

/// `(not x)`: `true` for `nil` and `false`, else `false`.
fn not(_: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [Value::Nil | Value::Bool(false)] => Ok(Value::Bool(true)),
        [_] => Ok(Value::Bool(false)),
        _ => Err(arity_err("not", args.len())),
    }
}

/// `(identical? a b)`: the same object. Scalars (`nil`, booleans, whole numbers that fit 64 bits,
/// keywords, built-ins) are identical when equal; every heap value (strings, symbols, collections,
/// functions, atoms, ratios, decimals, BigInts) only when it is the same `Gc` (DIVERGENCES 68).
fn identical(_: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [a, b] => Ok(Value::Bool(same(a, b))),
        _ => Err(arity_err("identical?", args.len())),
    }
}

pub(crate) fn same(a: &Value, b: &Value) -> bool {
    use Value::*;
    match (a, b) {
        (Nil, Nil) => true,
        (Bool(x), Bool(y)) => x == y,
        (Int(x), Int(y)) => x == y,
        (Char(x), Char(y)) => x == y,
        (Keyword(x), Keyword(y)) => x == y,
        (Builtin(x), Builtin(y)) => x == y,
        (List(x), List(y)) | (Vector(x), Vector(y)) => Gc::ptr_eq(x, y),
        (Str(x), Str(y)) => Gc::ptr_eq(x, y),
        (Symbol(x), Symbol(y)) => x.ptr_eq(y),
        (BigInt(_), BigInt(_)) => false,
        (Ratio(x), Ratio(y)) => Gc::ptr_eq(x, y),
        (Decimal(x), Decimal(y)) => Gc::ptr_eq(x, y),
        (Map(x), Map(y)) => Gc::ptr_eq(x, y),
        (Set(x), Set(y)) => Gc::ptr_eq(x, y),
        (Lazy(x), Lazy(y)) => Gc::ptr_eq(x, y),
        (Fn(x), Fn(y)) => Gc::ptr_eq(x, y),
        (Var(x), Var(y)) => Gc::ptr_eq(x, y),
        (Atom(x), Atom(y)) | (Transient(x), Transient(y)) => Gc::ptr_eq(x, y),
        (Obj(x), Obj(y)) => Gc::ptr_eq(x, y),
        _ => false,
    }
}

/// `(compare a b)`: the result of Clojure's `compare` (`Util.compare`): `-1` `0` `1` for numbers,
/// booleans and vectors of different length, Java's `compareTo` difference for strings, keywords
/// and symbols (`(compare "a" "c")` is `-2`). `nil` is below everything. Two vectors compare by
/// length first, then item by item. Anything else (a list, map, set, function, or two different
/// types) is an eval error.
fn compare(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [a, b] => Ok(Value::Int(compare_values(cx, a, b)?)),
        _ => Err(arity_err("compare", args.len())),
    }
}

fn not_comparable() -> Error {
    Error::Eval("compare: values are not comparable".to_string())
}

fn sign(o: Ordering) -> i64 {
    match o {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

/// `String.compareTo`: the first difference of UTF-16 code units, else the length difference.
fn java_str_cmp(a: &str, b: &str) -> i64 {
    let (mut x, mut y) = (a.encode_utf16(), b.encode_utf16());
    loop {
        match (x.next(), y.next()) {
            (Some(p), Some(q)) if p != q => return i64::from(p) - i64::from(q),
            (Some(_), Some(_)) => {}
            (None, None) => return 0,
            (Some(_), None) => return 1 + x.count() as i64,
            (None, Some(_)) => return -1 - y.count() as i64,
        }
    }
}

/// A symbol's (or keyword's) namespace and name (`Symbol.intern`: split at the first `/`, except a
/// bare `/`).
fn split_ns(s: &str) -> (Option<&str>, &str) {
    match s.find('/') {
        Some(i) if s != "/" => (Some(&s[..i]), &s[i + 1..]),
        _ => (None, s),
    }
}

/// `Symbol.compareTo`, which `Keyword.compareTo` uses: no namespace is below a namespace, then the
/// namespace, then the name.
fn sym_cmp(a: &str, b: &str) -> i64 {
    if a == b {
        return 0;
    }
    let ((ans, an), (bns, bn)) = (split_ns(a), split_ns(b));
    match (ans, bns) {
        (None, Some(_)) => -1,
        (Some(_), None) => 1,
        (Some(x), Some(y)) => {
            let c = java_str_cmp(x, y);
            if c != 0 { c } else { java_str_cmp(an, bn) }
        }
        (None, None) => java_str_cmp(an, bn),
    }
}

/// One pair, not looking inside vectors of equal length: `Ok(Some(r))` is the answer, `Ok(None)`
/// means two vectors of the same length (descend).
fn leaf(a: &Value, b: &Value) -> Result<Option<i64>> {
    use Value::*;
    if same(a, b) {
        return Ok(Some(0));
    }
    Ok(Some(match (a, b) {
        (Nil, _) => -1,
        (_, Nil) => 1,
        (Bool(x), Bool(y)) => sign(x.cmp(y)),
        (Str(x), Str(y)) => java_str_cmp(x, y),
        (Char(x), Char(y)) => i64::from(u32::from(*x)) - i64::from(u32::from(*y)),
        (Keyword(x), Keyword(y)) | (Symbol(x), Symbol(y)) => sym_cmp(x, y),
        (Vector(x), Vector(y)) => match x.items().len().cmp(&y.items().len()) {
            Ordering::Equal => return Ok(None),
            o => sign(o),
        },
        _ => match numbers::num_cmp(a, b) {
            Some(o) => sign(o),
            // A NaN: Clojure's `compare` of numbers says neither is less, so 0.
            None if a.is_number() && b.is_number() => 0,
            None => return Err(not_comparable()),
        },
    }))
}

struct Frame {
    a: Gc<Seq>,
    b: Gc<Seq>,
    at: usize,
}

pub(crate) fn compare_values(cx: &mut Cx<'_>, a: &Value, b: &Value) -> Result<i64> {
    let mut stack: Vec<Frame> = Vec::new();
    let mut pair = (a.clone(), b.clone());
    loop {
        cx.step()?;
        match leaf(&pair.0, &pair.1)? {
            Some(0) => {}
            Some(r) => return Ok(r),
            None => {
                if let (Value::Vector(x), Value::Vector(y)) = (&pair.0, &pair.1) {
                    mem::reserve(&mut stack, 1)?;
                    stack.push(Frame {
                        a: x.clone(),
                        b: y.clone(),
                        at: 0,
                    });
                }
            }
        }
        // Next pair: the next unvisited item of the innermost frame, popping finished frames.
        loop {
            let Some(top) = stack.last_mut() else {
                return Ok(0);
            };
            if top.at < top.a.items().len() {
                pair = (top.a.items()[top.at].clone(), top.b.items()[top.at].clone());
                top.at += 1;
                break;
            }
            stack.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Env, Error, mem, print};

    fn run(env: &Env, src: &str) -> core::result::Result<alloc::string::String, Error> {
        mem::rearm();
        Ok(print(&crate::eval(&crate::read(src)?, env)?))
    }

    fn ok(form: &str) -> alloc::string::String {
        run(&Env::new(), form).unwrap()
    }

    #[test]
    fn numeric_order_is_exact_across_the_tower() {
        assert_eq!(ok("(< 1/3 0.34)"), "true");
        assert_eq!(ok("(< 0.333 1/3)"), "true");
        assert_eq!(ok("(>= 1/2 0.5)"), "true");
        assert_eq!(ok("(<= 1 2 2 3)"), "true");
        assert_eq!(ok("(< 1 2 2)"), "false");
        assert_eq!(ok("(> 100000000000000000000 99999999999999999999)"), "true");
    }

    #[test]
    fn short_circuit_and_errors() {
        assert_eq!(ok("(< 2 1 :a)"), "false");
        assert_eq!(ok("(< :a)"), "true");
        assert!(run(&Env::new(), "(< 1 2 :a)").is_err());
        assert!(run(&Env::new(), "(< nil 1)").is_err());
        assert!(run(&Env::new(), "(<)").is_err());
        assert!(run(&Env::new(), "(max)").is_err());
    }

    #[test]
    fn compare_orders() {
        assert_eq!(ok("(compare \"a\" \"c\")"), "-2");
        assert_eq!(ok("(compare :a/b :a)"), "1");
        assert_eq!(ok("(compare [1 2] [1 3])"), "-1");
        assert_eq!(ok("(compare [1 2] [0 0 0])"), "-1");
        assert_eq!(ok("(compare nil 1)"), "-1");
        assert_eq!(ok("(compare 1 nil)"), "1");
        assert_eq!(ok("(compare 1 1.0)"), "0");
        assert!(run(&Env::new(), "(compare 1 \"a\")").is_err());
        assert!(run(&Env::new(), "(compare '(1) '(1))").is_err());
    }

    #[test]
    fn string_compare_is_java_utf16_order() {
        // The oracle cannot check these on Windows (bb reads the source in the console code page).
        assert_eq!(ok("(compare \"\u{e9}\" \"e\")"), "132");
        assert_eq!(ok("(compare \"a\" \"\u{e9}\")"), "-136");
        // A non-BMP char is two UTF-16 units (high surrogate 0xD83D): 0xD83D - 'a'.
        assert_eq!(ok("(compare \"\u{1F600}\" \"a\")"), "55260");
        assert_eq!(ok("(compare \"ab\" \"\u{1F600}\")"), "-55260");
    }

    #[test]
    fn compare_of_deep_nesting_does_not_overflow() {
        let env = Env::new();
        run(
            &env,
            "(defn nest [n x] (loop [i 0 v x] (if (= i n) v (recur (inc i) [v]))))",
        )
        .unwrap();
        assert_eq!(
            run(&env, "(compare (nest 100 1) (nest 100 2))").unwrap(),
            "-1"
        );
    }

    #[test]
    fn identity() {
        assert_eq!(ok("(let [v [1]] (identical? v v))"), "true");
        assert_eq!(ok("(identical? [1] [1])"), "false");
        assert_eq!(ok("(identical? :a :a)"), "true");
        assert_eq!(ok("(identical? nil nil)"), "true");
    }

    #[test]
    fn min_max_keep_the_later_on_a_tie() {
        assert_eq!(ok("(max 1 3 2)"), "3");
        assert_eq!(ok("(min 3 1 2)"), "1");
        assert_eq!(ok("(max :a)"), ":a");
        assert_eq!(ok("(not= 1 2 3)"), "true");
        assert_eq!(ok("(not= 1 1)"), "false");
        assert_eq!(ok("(not nil)"), "true");
        assert_eq!(ok("(not 0)"), "false");
    }
}
