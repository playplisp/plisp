//! Random numbers: `rand` `rand-int` `rand-nth` (CADR-0102).
//!
//! The generator is SplitMix64, one per `Env` (`Env::stir`, `Env::next_random`). The calculator and
//! the app host stir in the clock when a person presses a key or an event comes, so two devices and
//! two games differ; a host with a fixed clock (transcripts, playtest bots) repeats exactly.
use super::{CoreFn, arity_err, math};
use crate::eval::Cx;
use crate::{Result, Value};
use num_bigint::BigInt;

pub const FNS: &[CoreFn] = &[
    CoreFn { name: "rand", f: rand },
    CoreFn { name: "rand-int", f: rand_int },
    CoreFn { name: "rand-nth", f: rand_nth },
];

/// The digits of a random number, as a Clojure double has about 16.
const DIGITS: u32 = 16;

/// A number from 0 (included) to 1 (not included).
fn unit(cx: &Cx<'_>) -> Result<Value> {
    let n = below(cx, 10u64.pow(DIGITS));
    Value::decimal(BigInt::from(n), i64::from(DIGITS), false)
}

/// A whole number from 0 to `n` − 1, each as likely (Lemire's method: a draw in the short part is
/// drawn again).
fn below(cx: &Cx<'_>, n: u64) -> u64 {
    if n == 0 {
        return 0;
    }
    loop {
        let wide = u128::from(cx.env().next_random()) * u128::from(n);
        if wide as u64 >= n.wrapping_neg() % n {
            return (wide >> 64) as u64;
        }
    }
}

/// `(rand)`, `(rand n)`: `(* n (rand))`.
fn rand(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [] => unit(cx),
        [n] => {
            let mut a = [core::mem::replace(n, Value::Nil), unit(cx)?];
            cx.call(&Value::Builtin("*"), &mut a)
        }
        _ => Err(arity_err("rand", args.len())),
    }
}

/// `(rand-int n)`: `(long (rand n))`, so toward zero; any long (DIVERGENCES row 112).
fn rand_int(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [Value::Int(n)] => {
            let k = below(cx, n.unsigned_abs()) as i64;
            Ok(Value::Int(if *n < 0 { -k } else { k }))
        }
        [_] => {
            let mut r = [rand(cx, args)?];
            math::long(cx, &mut r)
        }
        _ => Err(arity_err("rand-int", args.len())),
    }
}

/// `(rand-nth coll)`: `(nth coll (rand-int (count coll)))`.
fn rand_nth(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [c] = args else {
        return Err(arity_err("rand-nth", args.len()));
    };
    let mut n = [c.clone()];
    let mut n = [cx.call(&Value::Builtin("count"), &mut n)?];
    let i = rand_int(cx, &mut n)?;
    let mut a = [core::mem::replace(c, Value::Nil), i];
    cx.call(&Value::Builtin("nth"), &mut a)
}
