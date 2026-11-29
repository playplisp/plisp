//! Function tools (CONTRACTS §17.7, S-012): `identity` `comp` `partial` `constantly` `map-indexed`
//! `interpose` `zipmap` `key` `val` `doall`, and `complement` `juxt` (clojure-compat-memo.md §3
//! row 2). Lane J6, task T20, done in the compat batch (2026-11-22).
//!
//! **How a function that returns a function is made.** p'lisp has no partial-application value,
//! so `comp`, `partial`, `constantly`, `complement` and `juxt` evaluate a small `fn*` form (read
//! from the source text in this file) in a frame that binds their arguments. The result is an
//! ordinary closure (`fn?` is true, it prints as `#function[fn]`). The lazy ones (`interpose`)
//! and the loops (`zipmap`, `doall`) are written the same way, so each is the Clojure source a
//! reader can check against `clojure.core`. A body names other core functions (`apply`, `cons`,
//! `lazy-seq`); it resolves them in the namespace that is current when the closure is made, so a
//! namespace that defines its own `apply` changes `partial` there (Clojure's always use
//! `clojure.core`). DIVERGENCES row 106.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::value::{Frame, Gc, Locals, Name};
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::vec::Vec;

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("identity", identity),
    row!("comp", comp),
    row!("partial", partial),
    row!("constantly", constantly),
    row!("complement", complement),
    row!("juxt", juxt),
    row!("map-indexed", map_indexed),
    row!("interpose", interpose),
    row!("zipmap", zipmap),
    row!("key", key),
    row!("macroexpand", macroexpand),
    row!("macroexpand-1", macroexpand),
    row!("val", val),
    row!("doall", doall),
];

/// Evaluate the form in `src` in a frame that binds each `(name, value)` of `binds` (and nothing
/// else). `src` is this file's own text, so a read error is a bug here.
fn eval_src(cx: &mut Cx<'_>, src: &str, binds: &mut [(&str, Value)]) -> Result<Value> {
    let form = crate::reader::read(src)?;
    let names: usize = binds.iter().map(|(n, _)| n.len()).sum();
    mem::check(names + 64 * (binds.len() + 1))?;
    let mut b: Vec<(Name, Value)> = mem::with_capacity(binds.len())?;
    for (n, v) in binds.iter_mut() {
        b.push((Name::from(*n), core::mem::replace(v, Value::Nil)));
    }
    let locals: Locals = Some(Gc::new(Frame::new(b, None)));
    cx.eval(&form, &locals)
}

/// `eval_src`, then call the function it gives with `args`.
fn call_src(
    cx: &mut Cx<'_>,
    src: &str,
    binds: &mut [(&str, Value)],
    args: &mut [Value],
) -> Result<Value> {
    let f = eval_src(cx, src, binds)?;
    cx.call(&f, args)
}

fn take(v: &mut Value) -> Value {
    core::mem::replace(v, Value::Nil)
}

/// `(identity x)` → `x`.
fn identity(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [x] => Ok(take(x)),
        _ => Err(arity_err("identity", args.len())),
    }
}

/// `(comp)` is `identity`; `(comp f)` is `f`; `(comp f g …)` applies the rightmost first.
fn comp(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((last, rest)) = args.split_last_mut() else {
        return Ok(Value::Builtin(FNS[0].name));
    };
    let mut g = take(last);
    for f in rest.iter_mut().rev() {
        g = eval_src(
            cx,
            "(fn* [& args] (f (apply g args)))",
            &mut [("f", take(f)), ("g", g)],
        )?;
    }
    Ok(g)
}

/// `(partial f a b …)`: a function of more arguments that calls `(f a b … more…)`.
fn partial(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((f, given)) = args.split_first_mut() else {
        return Err(arity_err("partial", 0));
    };
    if given.is_empty() {
        return Ok(take(f));
    }
    let mut v = mem::with_capacity(given.len())?;
    v.extend(given.iter_mut().map(take));
    let given = Value::vector(v)?;
    eval_src(
        cx,
        "(fn* [& more] (apply f (concat given more)))",
        &mut [("f", take(f)), ("given", given)],
    )
}

/// `(constantly x)`: a function of any arguments that returns `x`.
fn constantly(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [x] => eval_src(cx, "(fn* [& _] x)", &mut [("x", take(x))]),
        _ => Err(arity_err("constantly", args.len())),
    }
}

/// `(complement f)`: a function that returns `(not (apply f args))`.
fn complement(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [f] => eval_src(
            cx,
            "(fn* [& args] (not (apply f args)))",
            &mut [("f", take(f))],
        ),
        _ => Err(arity_err("complement", args.len())),
    }
}

/// `(juxt f g …)`: a function that returns `[(apply f args) (apply g args) …]`.
fn juxt(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.is_empty() {
        return Err(arity_err("juxt", 0));
    }
    let mut v = mem::with_capacity(args.len())?;
    v.extend(args.iter_mut().map(take));
    let fs = Value::vector(v)?;
    eval_src(
        cx,
        "(fn* [& args]
           (loop [out [] fs (seq fs)]
             (if fs (recur (conj out (apply (first fs) args)) (next fs)) out)))",
        &mut [("fs", fs)],
    )
}

/// `(map-indexed f coll)`: lazy `(f 0 x0) (f 1 x1) …`.
fn map_indexed(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "map-indexed", args);
    }
    match args {
        [f, coll] => call_src(
            cx,
            "(fn* [f coll] (map f (range) coll))",
            &mut [],
            &mut [take(f), take(coll)],
        ),
        _ => Err(arity_err("map-indexed", args.len())),
    }
}

/// `(interpose sep coll)`: lazy `x0 sep x1 sep x2 …`.
fn interpose(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "interpose", args);
    }
    match args {
        [sep, coll] => {
            // `step` closes over `sep` only, so no cell holds the head of `coll`.
            let step = eval_src(
                cx,
                "(fn* step [s]
                   (lazy-seq
                     (when-let [x (seq s)]
                       (cons sep (cons (first x) (step (rest x)))))))",
                &mut [("sep", take(sep))],
            )?;
            call_src(
                cx,
                "(fn* [step coll] (drop 1 (step coll)))",
                &mut [],
                &mut [step, take(coll)],
            )
        }
        _ => Err(arity_err("interpose", args.len())),
    }
}

/// `(zipmap ks vs)`: a map of each key to the value at its place, up to the shorter of the two.
fn zipmap(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [ks, vs] => call_src(
            cx,
            "(fn* [ks vs]
               (loop [m {} ks (seq ks) vs (seq vs)]
                 (if (and ks vs)
                   (recur (assoc m (first ks) (first vs)) (next ks) (next vs))
                   m)))",
            &mut [],
            &mut [take(ks), take(vs)],
        ),
        _ => Err(arity_err("zipmap", args.len())),
    }
}

/// A map entry: p'lisp has none, so any 2-item vector (CONTRACTS §17.7: a divergence).
fn entry_part(name: &str, args: &mut [Value], at: usize) -> Result<Value> {
    match args {
        [Value::Vector(s)] if s.items().len() == 2 => Ok(s.items()[at].clone()),
        [other] => Err(Error::Eval(format!(
            "{name}: {} is not a map entry",
            crate::seq::type_name(other)
        ))),
        _ => Err(arity_err(name, args.len())),
    }
}

/// `(macroexpand form)`, `(macroexpand-1 form)`: the evaluator has no macros (CADR-0171
/// decision 4), so the form comes back as it is. The host expander expands user macros in a
/// call whose argument is quoted, before the code gets here.
fn macroexpand(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [f] => Ok(f.clone()),
        _ => Err(arity_err("macroexpand", args.len())),
    }
}

/// `(key e)`: the key of a map entry.
fn key(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    entry_part("key", args, 0)
}

/// `(val e)`: the value of a map entry.
fn val(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    entry_part("val", args, 1)
}

/// `(doall coll)`, `(doall n coll)`: walk the seq (the first `n` items) so a lazy seq is
/// realised, and return `coll`.
fn doall(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [coll] => call_src(
            cx,
            "(fn* [coll] (loop [s (seq coll)] (when s (recur (next s)))) coll)",
            &mut [],
            &mut [take(coll)],
        ),
        [n, coll] => call_src(
            cx,
            "(fn* [n coll]
               (loop [i n s (seq coll)] (when (and s (pos? i)) (recur (dec i) (next s))))
               coll)",
            &mut [],
            &mut [take(n), take(coll)],
        ),
        _ => Err(arity_err("doall", args.len())),
    }
}
