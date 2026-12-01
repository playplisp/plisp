//! Maps, sets and predicates (CORE-7 batch B3, `docs/workstreams/WS-RT/clojure-core-coverage.md`
//! §2): `reduce-kv` `merge-with` `update-keys` `update-vals` `empty` `distinct?` `not-any?`
//! `not-every?` `any?` `some-fn` `every-pred` `max-key` `min-key` `memoize` `comparator`
//! `map-entry?` `list?` `seqable?` `indexed?` `associative?` `reversible?` `ifn?` `ident?`
//! `simple-ident?` `simple-keyword?` `simple-symbol?` `qualified-ident?` `qualified-keyword?`
//! `qualified-symbol?` `int?` `pos-int?` `neg-int?` `nat-int?`.
//!
//! The predicates are Rust. The functions that take or return functions are Clojure source, as in
//! `fns.rs` (its module comment): a small `fn*` form evaluated in a frame that binds the
//! arguments, so each one reads as the `clojure.core` definition it follows (DIVERGENCES row 106
//! applies to the core names they use).
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::value::{Frame, Gc, Locals, Name};
use crate::{Result, Value, mem, seq};
use alloc::vec::Vec;

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("reduce-kv", reduce_kv),
    row!("merge-with", merge_with),
    row!("update-keys", update_keys),
    row!("update-vals", update_vals),
    row!("empty", empty),
    row!("distinct?", distinct_q),
    row!("not-any?", not_any),
    row!("not-every?", not_every),
    row!("any?", any_q),
    row!("some-fn", some_fn),
    row!("every-pred", every_pred),
    row!("max-key", max_key),
    row!("min-key", min_key),
    row!("memoize", memoize),
    row!("comparator", comparator),
    row!("map-entry?", map_entry_q),
    row!("list?", list_q),
    row!("seqable?", seqable_q),
    row!("indexed?", indexed_q),
    row!("associative?", associative_q),
    row!("reversible?", reversible_q),
    row!("ifn?", ifn_q),
    row!("ident?", ident_q),
    row!("simple-ident?", simple_ident_q),
    row!("simple-keyword?", simple_keyword_q),
    row!("simple-symbol?", simple_symbol_q),
    row!("qualified-ident?", qualified_ident_q),
    row!("qualified-keyword?", qualified_keyword_q),
    row!("qualified-symbol?", qualified_symbol_q),
    row!("int?", int_q),
    row!("pos-int?", pos_int_q),
    row!("neg-int?", neg_int_q),
    row!("nat-int?", nat_int_q),
];

// ---- source helpers (as `fns.rs`) -----------------------------------------------------------------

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

/// Call the function that `src` evaluates to with `args`.
pub(super) fn call_src(cx: &mut Cx<'_>, src: &str, args: &mut [Value]) -> Result<Value> {
    let f = eval_src(cx, src, &mut [])?;
    cx.call(&f, args)
}

fn take(v: &mut Value) -> Value {
    core::mem::replace(v, Value::Nil)
}

fn rest_vec(args: &mut [Value]) -> Result<Value> {
    let mut v = mem::with_capacity(args.len())?;
    v.extend(args.iter_mut().map(take));
    Value::vector(v)
}

// ---- functions over maps -------------------------------------------------------------------------

fn reduce_kv(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 3 {
        return Err(arity_err("reduce-kv", args.len()));
    }
    call_src(
        cx,
        "(fn* [f init coll]
           (if (vector? coll)
             (reduce (fn* [a i] (f a i (nth coll i))) init (range (count coll)))
             (reduce (fn* [a e] (f a (key e) (val e))) init coll)))",
        args,
    )
}

fn merge_with(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((f, maps)) = args.split_first_mut() else {
        return Err(arity_err("merge-with", 0));
    };
    let maps = rest_vec(maps)?;
    call_src(
        cx,
        "(fn* [f maps]
           (when (some identity maps)
             (reduce
               (fn* [m1 m2]
                 (reduce (fn* [m e]
                           (let [k (key e) v (val e)]
                             (if (contains? m k) (assoc m k (f (get m k) v)) (assoc m k v))))
                         (or m1 {}) (seq m2)))
               maps)))",
        &mut [take(f), maps],
    )
}

fn update_keys(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 2 {
        return Err(arity_err("update-keys", args.len()));
    }
    call_src(cx, "(fn* [m f] (reduce-kv (fn* [acc k v] (assoc acc (f k) v)) {} m))", args)
}

fn update_vals(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 2 {
        return Err(arity_err("update-vals", args.len()));
    }
    // A sorted map or a record is not editable in Clojure, so the result starts from `{}`
    // (CADR-0221, CADR-0172).
    call_src(
        cx,
        "(fn* [m f]
           (let [g (fn* [acc k v] (assoc acc k (f v)))]
             (if (or (sorted? m) (record? m)) (with-meta (reduce-kv g {} m) (meta m)) (reduce-kv g (or m {}) m))))",
        args,
    )
}

// ---- functions that take or return functions ------------------------------------------------------

fn not_any(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 2 {
        return Err(arity_err("not-any?", args.len()));
    }
    call_src(cx, "(fn* [p coll] (not (some p coll)))", args)
}

fn not_every(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 2 {
        return Err(arity_err("not-every?", args.len()));
    }
    call_src(cx, "(fn* [p coll] (not (every? p coll)))", args)
}

/// `(some-fn p & ps)`: `(or (p1 x) (p1 y) … (p2 x) …)`: the first truthy result, else the last
/// falsy one (nil with no arguments).
fn some_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.is_empty() {
        return Err(arity_err("some-fn", 0));
    }
    let ps = rest_vec(args)?;
    eval_src(
        cx,
        "(fn* [& args]
           (loop [ps (seq ps) r nil]
             (if ps
               (let [p (first ps)
                     r (loop [xs (seq args) r r]
                         (if xs (let [v (p (first xs))] (if v v (recur (next xs) v))) r))]
                 (if r r (recur (next ps) r)))
               r)))",
        &mut [("ps", ps)],
    )
}

/// `(every-pred p & ps)`: true when every predicate holds for every argument.
fn every_pred(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.is_empty() {
        return Err(arity_err("every-pred", 0));
    }
    let ps = rest_vec(args)?;
    eval_src(
        cx,
        "(fn* [& args]
           (loop [ps (seq ps)]
             (if ps (if (every? (first ps) args) (recur (next ps)) false) true)))",
        &mut [("ps", ps)],
    )
}

fn max_key(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() < 2 {
        return Err(arity_err("max-key", args.len()));
    }
    call_src(
        cx,
        "(fn* ([k x] x)
              ([k x y] (if (> (k x) (k y)) x y))
              ([k x y & more]
               (let [kx (k x) ky (k y) v (if (> kx ky) x y) kv (if (> kx ky) kx ky)]
                 (loop [v v kv kv more (seq more)]
                   (if more
                     (let [w (first more) kw (k w)]
                       (if (>= kw kv) (recur w kw (next more)) (recur v kv (next more))))
                     v)))))",
        args,
    )
}

fn min_key(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() < 2 {
        return Err(arity_err("min-key", args.len()));
    }
    call_src(
        cx,
        "(fn* ([k x] x)
              ([k x y] (if (< (k x) (k y)) x y))
              ([k x y & more]
               (let [kx (k x) ky (k y) v (if (< kx ky) x y) kv (if (< kx ky) kx ky)]
                 (loop [v v kv kv more (seq more)]
                   (if more
                     (let [w (first more) kw (k w)]
                       (if (<= kw kv) (recur w kw (next more)) (recur v kv (next more))))
                     v)))))",
        args,
    )
}

/// `(memoize f)`: results kept in an atom, keyed by the argument list.
fn memoize(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f] = args else {
        return Err(arity_err("memoize", args.len()));
    };
    eval_src(
        cx,
        "(let [mem (atom {})]
           (fn* [& args]
             (let [e (find @mem args)]
               (if e (val e) (let [ret (apply f args)] (swap! mem assoc args ret) ret)))))",
        &mut [("f", take(f))],
    )
}

fn comparator(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p] = args else {
        return Err(arity_err("comparator", args.len()));
    };
    eval_src(
        cx,
        "(fn* [x y] (cond (pred x y) -1 (pred y x) 1 :else 0))",
        &mut [("pred", take(p))],
    )
}

// ---- Rust ----------------------------------------------------------------------------------------

fn one<'a>(args: &'a [Value], name: &str) -> Result<&'a Value> {
    match args {
        [x] => Ok(x),
        _ => Err(arity_err(name, args.len())),
    }
}

/// `(empty coll)`: an empty collection of the same kind, or nil.
fn empty(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let c = one(args, "empty")?;
    if let Some(t) = c.tag().filter(|_| matches!(c, Value::Map(_))) {
        return Err(crate::Error::Eval(alloc::format!("Can't create empty: {}", t.name)));
    }
    let e = match c {
        Value::List(_) | Value::Lazy(_) => Value::list(Vec::new())?,
        Value::Vector(_) => Value::vector(Vec::new())?,
        // A sorted map or set stays sorted, by the same comparator (CADR-0221).
        Value::Map(m) => m.empty_like()?.into_value(),
        Value::Set(s) => s.empty_like()?.into_value(),
        _ => Value::Nil,
    };
    super::meta::carry(c, Ok(e))
}

fn distinct_q(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.is_empty() {
        return Err(arity_err("distinct?", 0));
    }
    // As Clojure: the items are distinct when a set of them is as large.
    let n = args.len();
    let all = rest_vec(args)?;
    let set = call_src(cx, "(fn* [v] (count (set v)))", &mut [all])?;
    Ok(Value::Bool(matches!(set, Value::Int(c) if c as usize == n)))
}

fn any_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    one(args, "any?")?;
    Ok(Value::Bool(true))
}

fn test(args: &[Value], name: &str, p: fn(&Value) -> bool) -> Result<Value> {
    Ok(Value::Bool(p(one(args, name)?)))
}

/// A map entry is a two-item vector here (DIVERGENCES row 125).
fn map_entry_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "map-entry?", |v| matches!(v, Value::Vector(s) if s.items().len() == 2))
}

fn list_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "list?", |v| matches!(v, Value::List(_)))
}

fn seqable_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "seqable?", seq::is_seqable)
}

fn indexed_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "indexed?", |v| matches!(v, Value::Vector(_)))
}

fn associative_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "associative?", |v| matches!(v, Value::Map(_) | Value::Vector(_)))
}

fn reversible_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "reversible?", |v| matches!(v, Value::Vector(_)))
}

fn ifn_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "ifn?", |v| {
        matches!(
            v,
            Value::Fn(_)
                | Value::Builtin(_)
                | Value::Keyword(_)
                | Value::Symbol(_)
                | Value::Map(_)
                | Value::Set(_)
                | Value::Vector(_)
                | Value::Var(_)
        ) && !matches!(v, Value::Map(m) if m.tag().is_some())
    })
}

/// True if `name` (a keyword's or symbol's full name) has a namespace part.
fn qualified(name: &str) -> bool {
    matches!(name.split_once('/'), Some((ns, n)) if !ns.is_empty() && !n.is_empty())
}

fn ident_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "ident?", |v| matches!(v, Value::Keyword(_) | Value::Symbol(_)))
}

fn simple_ident_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "simple-ident?", |v| matches!(v, Value::Keyword(s) | Value::Symbol(s) if !qualified(s)))
}

fn simple_keyword_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "simple-keyword?", |v| matches!(v, Value::Keyword(s) if !qualified(s)))
}

fn simple_symbol_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "simple-symbol?", |v| matches!(v, Value::Symbol(s) if !qualified(s)))
}

fn qualified_ident_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "qualified-ident?", |v| matches!(v, Value::Keyword(s) | Value::Symbol(s) if qualified(s)))
}

fn qualified_keyword_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "qualified-keyword?", |v| matches!(v, Value::Keyword(s) if qualified(s)))
}

fn qualified_symbol_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "qualified-symbol?", |v| matches!(v, Value::Symbol(s) if qualified(s)))
}

/// `int?`: a fixed-precision integer (a BigInt is not one, as in Clojure).
fn int_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "int?", |v| matches!(v, Value::Int(_)))
}

fn pos_int_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "pos-int?", |v| matches!(v, Value::Int(n) if *n > 0))
}

fn neg_int_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "neg-int?", |v| matches!(v, Value::Int(n) if *n < 0))
}

fn nat_int_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    test(args, "nat-int?", |v| matches!(v, Value::Int(n) if *n >= 0))
}
