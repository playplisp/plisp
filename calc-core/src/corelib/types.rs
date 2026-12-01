//! Type predicates (CONTRACTS §17.7): `nil?` `some?` `true?` `false?` `keyword?` `string?` `symbol?`
//! `map?` `vector?` `set?` `seq?` `coll?` `fn?` `number?` `integer?` (lane J7, task T15), plus
//! `boolean` `boolean?` `fnil` `reduced` `reduced?` (moved up from T20 for plisp/calc).
//!
//! **`reduced`** needs no new `Value` variant: `(reduced x)` is a `Value::Var` in the private
//! namespace `plisp.reduced` whose name is `reduced value` (a name with a space, so no `def` can
//! make one, even after `(in-ns 'plisp.reduced)`), and whose root is `x`. `reduce` unwraps it at
//! once, and `reduced?` tests for it. A `reduced` value that escapes `reduce` prints as a var
//! (divergence row 90).
//!
//! **`fnil`** returns a closure made by calling a small maker `fn` that captures `f` and the
//! defaults, so no native callable with captured data is needed. The makers are read and evaluated
//! once each, in the private namespace `plisp fnil`, and kept as vars there. Their closures' home
//! is that namespace, so `apply` and `nil?` resolve to `clojure.core` whatever the caller defines.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::{Gc, Result, Value, Var};
use alloc::vec;
use core::cell::RefCell;

macro_rules! row {
    ($name:expr, $f:expr) => {
        CoreFn {
            name: $name,
            f: |_cx, args| match args {
                [v] => Ok(Value::Bool($f(&*v))),
                _ => Err(arity_err($name, args.len())),
            },
        }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("nil?", |v: &Value| matches!(v, Value::Nil)),
    row!("some?", |v: &Value| !matches!(v, Value::Nil)),
    row!("true?", |v: &Value| matches!(v, Value::Bool(true))),
    row!("false?", |v: &Value| matches!(v, Value::Bool(false))),
    row!("boolean?", |v: &Value| matches!(v, Value::Bool(_))),
    row!("keyword?", |v: &Value| matches!(v, Value::Keyword(_))),
    row!("string?", |v: &Value| matches!(v, Value::Str(_))),
    row!("char?", |v: &Value| matches!(v, Value::Char(_))),
    row!("symbol?", |v: &Value| matches!(v, Value::Symbol(_))),
    row!("map?", |v: &Value| matches!(v, Value::Map(_))),
    // A map with a record type (`defrecord`, CADR-0172).
    row!("record?", |v: &Value| matches!(v, Value::Map(m) if m.tag().is_some())),
    row!("vector?", |v: &Value| matches!(v, Value::Vector(_))),
    row!("set?", |v: &Value| matches!(v, Value::Set(_))),
    row!("seq?", |v: &Value| matches!(
        v,
        Value::List(_) | Value::Lazy(_)
    )),
    row!("coll?", |v: &Value| matches!(
        v,
        Value::List(_) | Value::Lazy(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_)
    )),
    row!("fn?", |v: &Value| matches!(
        v,
        Value::Fn(_) | Value::Builtin(_)
    )),
    row!("number?", |v: &Value| v.is_number()),
    // Doubles (CADR-0237 §6): `float?` is true for a double only, as Clojure's (a typed `1.5`
    // is an exact decimal).
    row!("double?", |v: &Value| matches!(v, Value::Double(_))),
    row!("float?", |v: &Value| matches!(v, Value::Double(_))),
    row!("integer?", |v: &Value| matches!(
        v,
        Value::Int(_) | Value::BigInt(_)
    )),
    row!("boolean", |v: &Value| !matches!(
        v,
        Value::Nil | Value::Bool(false)
    )),
    CoreFn {
        name: "reduced",
        f: reduced,
    },
    row!("reduced?", |v: &Value| is_reduced(v)),
    CoreFn {
        name: "fnil",
        f: fnil,
    },
];

// `boolean` returns a bool too, so the `row!` form fits.

const REDUCED_NS: &str = "plisp.reduced";

/// `(reduced x)`. The namespace name is the one `Gc<str>` of the `plisp.reduced` namespace
/// (found, or made on the first call): each call clones the pointer, so it allocates only the
/// var (CLJ1-FRM2).
fn reduced(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [x] => {
            let ns = private_ns(cx.env(), REDUCED_NS)?.name.clone();
            Ok(Value::Var(Gc::new(Var {
                ns,
                name: crate::value::Text::from_static("reduced value"),
                root: RefCell::new(Some(core::mem::replace(x, Value::Nil))),
                dynamic: core::cell::Cell::new(false),
                meta: Default::default(),
            })))
        }
        _ => Err(arity_err("reduced", args.len())),
    }
}

/// The namespace `name`, made on first use. A new namespace is metered first (`ns.rs` charges
/// `256 + 3 * name.len()`; `Env::create_ns` does not meter), so a refusal is `OutOfMemory`.
fn private_ns(env: &crate::Env, name: &str) -> Result<Gc<crate::env::Namespace>> {
    if env.find_ns(name).is_none() {
        crate::mem::check(256 + 3 * name.len())?;
    }
    Ok(env.create_ns(name))
}

/// True for a value made by `reduced`.
pub fn is_reduced(v: &Value) -> bool {
    matches!(v, Value::Var(var) if is_reduced_var(var))
}

/// The marker is the var's namespace and a name with a space. `def` takes a literal symbol, so
/// no `def` (in any namespace, `plisp.reduced` included) can make a var named so. calc-core has
/// no function that interns or looks up a var by an evaluated symbol (`intern`, `resolve`,
/// `ns-resolve`, `var` do not exist), so `(symbol "reduced value")` reaches nothing. A future
/// such function must refuse a name with a space.
fn is_reduced_var(var: &Var) -> bool {
    &*var.ns == REDUCED_NS && var.name == "reduced value"
}

/// The value inside a `reduced`, or `None` when `v` is not one.
pub fn unreduce(v: &Value) -> Option<Value> {
    match v {
        Value::Var(var) if is_reduced_var(var) => {
            Some(var.root.borrow().clone().unwrap_or(Value::Nil))
        }
        _ => None,
    }
}

const FNIL1: &str = "(fn [f x] (fn [a & r] (apply f (if (nil? a) x a) r)))";
const FNIL2: &str = "(fn [f x y] (fn ([a b] (f (if (nil? a) x a) (if (nil? b) y b))) \
    ([a b & r] (apply f (if (nil? a) x a) (if (nil? b) y b) r))))";
// (the `[a b & r]` arity covers the 3+-argument calls; the extra arguments pass through.)
const FNIL3: &str = "(fn [f x y z] (fn ([a b] (f (if (nil? a) x a) (if (nil? b) y b))) \
    ([a b c] (f (if (nil? a) x a) (if (nil? b) y b) (if (nil? c) z c))) \
    ([a b c & r] (apply f (if (nil? a) x a) (if (nil? b) y b) (if (nil? c) z c) r))))";

/// The private namespace of the `fnil` makers. The name starts with a space: `ns::check_ns_name`
/// refuses such a name for `ns` and for `in-ns` (even `(in-ns (symbol " plisp fnil"))`), and the
/// reader cannot make one, so user code cannot switch into it or `def` in it. It has only
/// `clojure.core`, so `apply` and `nil?` in a maker (its closure's home) never resolve to a user
/// definition. (An inner space is not enough: `(symbol "plisp fnil")` passes `check_ns_name`.)
const FNIL_NS: &str = " plisp fnil";

/// The maker closure for `key`, read and evaluated once in `FNIL_NS` and kept as a var there.
/// The caller's namespace is put back on every way out.
fn fnil_maker(cx: &mut Cx<'_>, key: &str, src: &str) -> Result<Value> {
    let env = cx.env();
    let prev = env.current_ns();
    env.set_current_ns(private_ns(env, FNIL_NS)?);
    let made = (|| {
        if let Some(v) = env.var(key).and_then(|v| v.root.borrow().clone()) {
            return Ok(v);
        }
        let form = crate::reader::read(src)?;
        let maker = cx.eval(&form, &None)?;
        env.intern(key, maker.clone());
        Ok(maker)
    })();
    env.set_current_ns(prev);
    made
}

/// `(fnil f x)`, `(fnil f x y)`, `(fnil f x y z)`.
fn fnil(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (key, src) = match args.len() {
        2 => ("fnil1", FNIL1),
        3 => ("fnil2", FNIL2),
        4 => ("fnil3", FNIL3),
        n => return Err(arity_err("fnil", n)),
    };
    let maker = fnil_maker(cx, key, src)?;
    let mut call = vec![];
    call.extend(args.iter_mut().map(|a| core::mem::replace(a, Value::Nil)));
    cx.call(&maker, &mut call)
}

#[cfg(test)]
mod tests {
    use crate::{Env, Value, eval, read};

    /// CLJ1-FRM2: every `reduced` value shares the one namespace-name allocation, and the marker
    /// is unchanged.
    #[test]
    fn reduced_shares_one_namespace_name() {
        let env = Env::new();
        crate::mem::rearm();
        let a = eval(&read("(reduced 1)").unwrap(), &env).unwrap();
        let b = eval(&read("(reduced 2)").unwrap(), &env).unwrap();
        let (Value::Var(va), Value::Var(vb)) = (&a, &b) else {
            panic!("reduced is not a var");
        };
        assert_eq!(va.ns.as_ptr(), vb.ns.as_ptr());
        assert_eq!(&*va.ns, "plisp.reduced");
        assert_eq!(va.name, "reduced value");
        assert_eq!(va.ns.as_ptr(), env.find_ns("plisp.reduced").unwrap().name.as_ptr());
        assert!(super::is_reduced(&a) && super::is_reduced(&b));
        assert_eq!(super::unreduce(&b), Some(Value::Int(2)));
    }

    /// The first `reduced` and the first `fnil` make a namespace; a refused reservation is
    /// `OutOfMemory`, and no namespace is made (n3 of the B7 review).
    #[test]
    fn a_refused_namespace_is_out_of_memory() {
        let env = Env::new();
        crate::mem::scoped(|| {
            crate::mem::force_low(true);
            let r = eval(&read("(reduced 1)").unwrap(), &env);
            let f = eval(&read("(fnil + 0)").unwrap(), &env);
            crate::mem::force_low(false);
            assert_eq!(r.unwrap_err(), crate::Error::OutOfMemory);
            assert_eq!(f.unwrap_err(), crate::Error::OutOfMemory);
            assert!(env.find_ns("plisp.reduced").is_none());
            assert!(env.find_ns(" plisp fnil").is_none());
        });
    }
}
