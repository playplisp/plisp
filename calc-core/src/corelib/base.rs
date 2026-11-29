//! The contracts lane's core functions (CONTRACTS §17.3, §17.7): `=`, the atom functions (§14.4)
//! and one row per `numbers::BUILTINS` name.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::{Error, Result, Value, numbers, seq};
use alloc::string::ToString;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "=",
        f: equiv,
    },
    CoreFn {
        name: "atom",
        f: atom,
    },
    CoreFn {
        name: "deref",
        f: deref,
    },
    CoreFn {
        name: "reset!",
        f: reset,
    },
    CoreFn {
        name: "swap!",
        f: swap,
    },
    CoreFn { name: "+", f: add },
    CoreFn {
        name: "+'",
        f: add_p,
    },
    CoreFn { name: "-", f: sub },
    CoreFn {
        name: "-'",
        f: sub_p,
    },
    CoreFn { name: "*", f: mul },
    CoreFn {
        name: "*'",
        f: mul_p,
    },
    CoreFn {
        name: "inc",
        f: inc,
    },
    CoreFn {
        name: "inc'",
        f: inc_p,
    },
    CoreFn {
        name: "dec",
        f: dec,
    },
    CoreFn {
        name: "dec'",
        f: dec_p,
    },
    CoreFn {
        name: "zero?",
        f: zero,
    },
    CoreFn { name: "/", f: div },
    CoreFn {
        name: "%",
        f: percent,
    },
    CoreFn { name: "sq", f: sq },
    CoreFn {
        name: "pow",
        f: pow,
    },
    CoreFn {
        name: "sqrt",
        f: sqrt,
    },
];

macro_rules! numeric {
    ($($f:ident => $name:literal),* $(,)?) => {
        $(fn $f(_: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
            numbers::apply($name, args)
        })*
    };
}

numeric! {
    add => "+", add_p => "+'", sub => "-", sub_p => "-'", mul => "*", mul_p => "*'",
    inc => "inc", inc_p => "inc'", dec => "dec", dec_p => "dec'", zero => "zero?",
    div => "/", percent => "%", sq => "sq", pow => "pow", sqrt => "sqrt",
}

fn err<T>(msg: &str) -> Result<T> {
    Err(Error::Eval(msg.to_string()))
}

/// `(= x y & more)`: Clojure `=` (§17.1), pairwise from the left, stopping at the first `false`.
/// Each pair goes through `seq::equiv`, which realises lazy seqs item by item as it compares
/// (CLJ1-CF1 part 1); a comparison nested past `MAX_VALUE_DEPTH` is `StackOverflow`. The row
/// hands each argument's handle over once no later pair needs it, so the walk is the only holder
/// of a seq's head and a long seq is freed behind it.
fn equiv(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n == 0 {
        return Err(arity_err("=", 0));
    }
    for i in 1..n {
        let a = core::mem::replace(&mut args[i - 1], Value::Nil);
        let b = if i + 1 == n {
            core::mem::replace(&mut args[i], Value::Nil)
        } else {
            args[i].clone()
        };
        if !seq::equiv(cx, a, b)? {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}

// Atoms are depth-0 places (like vars): nothing here recurses through an atom's contents, so a
// self-referencing atom (`(reset! a [a])`) is a harmless cycle: printing is bounded by the
// printer's caps and dropping the cycle leaks the atom (accepted, as for vars). `swap!` stores
// only after `f` returned `Ok`, so an error (including `cancelled`) leaves the atom unchanged; no
// borrow is held across the call to `f`. Unlike Clojure there is no compare-and-set retry: a
// nested `reset!` of the same atom made by `f` itself is overwritten by `f`'s result.

fn atom(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [v] => Ok(Value::atom(core::mem::replace(v, Value::Nil))),
        [] => Err(arity_err("atom", 0)),
        _ => super::state::make_atom(cx, args),
    }
}

/// `@x`: an atom's value, a volatile's, or a delay's (forced first, `corelib::state`).
fn deref(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [Value::Atom(a)] => Ok(a.borrow().clone()),
        // `@(reduced x)` is `x` (CORE-7 B7, `unreduced`).
        [v @ Value::Var(_)] if super::types::is_reduced(v) => Ok(super::types::unreduce(v).unwrap_or(Value::Nil)),
        [v] => match super::state::place_of(v) {
            Some(p) => super::state::deref_place(cx, p),
            None => super::vars::deref(cx, v).unwrap_or_else(|| err("deref expects an atom")),
        },
        _ => Err(arity_err("deref", args.len())),
    }
}

/// Every store goes through `state::store`: the validator, the store, then the watches.
fn reset(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [Value::Atom(a), v] => {
            let a = a.clone();
            super::state::store(cx, &a, v)?;
            Ok(core::mem::replace(v, Value::Nil))
        }
        [_, _] => err("reset! expects an atom"),
        _ => Err(arity_err("reset!", args.len())),
    }
}

fn swap(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [Value::Atom(_), _, ..] => Ok(super::state::swap_in(cx, args, "swap!")?.1),
        [_, _, ..] => err("swap! expects an atom"),
        _ => Err(arity_err("swap!", args.len())),
    }
}
