//! More sequence functions (CORE-7 batch B2, `docs/workstreams/WS-RT/clojure-core-coverage.md`
//! §2): `cycle` `repeatedly` `interleave` `take-nth` `drop-last` `reductions` `keep-indexed`
//! `dedupe` `partition-by` `split-at` `split-with` `nthnext` `nthrest` `ffirst` `fnext` `nfirst`
//! `nnext` `list*` `run!` `dorun`; part 2: `sequential?` `counted?` `find` `tree-seq` `flatten`
//! `partitionv` `partitionv-all` `splitv-at` `bounded-count` `random-sample` `shuffle` `rseq`
//! `replace` `trampoline` `array-map`.
//!
//! **Lazy producers** follow `lazy.rs` (its module comment): the public row builds a pending cell
//! and realises nothing; a step row reads one item and returns a realised cell whose tail is the
//! next pending cell, and a cell's args never hold one value per element. Where Clojure defines a
//! function as a composition of lazy functions (`split-at` is `[(take n c) (drop n c)]`,
//! `keep-indexed` is a `keep` over `map-indexed`), this file calls those rows (`core`), so their
//! memory rules (the skipping steps' boxes) apply unchanged.
use super::{CoreFn, arity_err, types};
use crate::eval::Cx;
use crate::{Error, Result, Value, mem, seq};
use alloc::vec::Vec;

/// Bytes `mem::check` reserves before a step builds its next cells (as `lazy.rs` `CELL`).
const CELL: usize = 384;

const N_CYCLE: &str = "plisp.seq/cycle-step";
const N_REPEATEDLY: &str = "plisp.seq/repeatedly-step";
const N_REPEATEDLY_N: &str = "plisp.seq/repeatedly-n-step";
const N_INTERLEAVE: &str = "plisp.seq/interleave-step";
const N_TAKE_NTH: &str = "plisp.seq/take-nth-step";
const N_DROP_LAST: &str = "plisp.seq/drop-last-step";
const N_REDUCTIONS: &str = "plisp.seq/reductions-step";
const N_REDUCTIONS_START: &str = "plisp.seq/reductions-start";
const N_DEDUPE: &str = "plisp.seq/dedupe-step";
const N_PARTITION_BY: &str = "plisp.seq/partition-by-step";
const N_SAME_KEY: &str = "plisp.seq/same-key";
const N_TREE_SEQ: &str = "plisp.seq/tree-seq-step";
const N_SAMPLE_KEEP: &str = "plisp.seq/sample-keep";
const N_REPLACE_ONE: &str = "plisp.seq/replace-one";

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("cycle", cycle),
    row!("repeatedly", repeatedly),
    row!("interleave", interleave),
    row!("take-nth", take_nth),
    row!("drop-last", drop_last),
    row!("reductions", reductions),
    row!("keep-indexed", keep_indexed),
    row!("dedupe", dedupe),
    row!("partition-by", partition_by),
    row!("split-at", split_at),
    row!("split-with", split_with),
    row!("nthnext", nthnext),
    row!("nthrest", nthrest),
    row!("ffirst", ffirst),
    row!("fnext", fnext),
    row!("nfirst", nfirst),
    row!("nnext", nnext),
    row!("list*", list_star),
    row!("run!", run_bang),
    row!("dorun", dorun),
    row!(N_CYCLE, cycle_step),
    row!("sequential?", sequential_q),
    row!("counted?", counted_q),
    row!("find", find),
    row!("tree-seq", tree_seq),
    row!("flatten", flatten),
    row!("partitionv", partitionv),
    row!("partitionv-all", partitionv_all),
    row!("splitv-at", splitv_at),
    row!("bounded-count", bounded_count),
    row!("random-sample", random_sample),
    row!("shuffle", shuffle),
    row!("rseq", rseq),
    row!("replace", replace),
    row!("trampoline", trampoline),
    row!("array-map", array_map),
    row!(N_TREE_SEQ, tree_seq_step),
    row!(N_SAMPLE_KEEP, sample_keep),
    row!(N_REPLACE_ONE, replace_one),
    row!(N_REPEATEDLY, repeatedly_step),
    row!(N_REPEATEDLY_N, repeatedly_n_step),
    row!(N_INTERLEAVE, interleave_step),
    row!(N_TAKE_NTH, take_nth_step),
    row!(N_DROP_LAST, drop_last_step),
    row!(N_REDUCTIONS, reductions_step),
    row!(N_REDUCTIONS_START, reductions_start),
    row!(N_DEDUPE, dedupe_step),
    row!(N_PARTITION_BY, partition_by_step),
    row!(N_SAME_KEY, same_key),
];

// ---- helpers ------------------------------------------------------------------------------------

/// The public core row `name`, as a callable value. `Value::Builtin` is the row's own `name`
/// pointer (`corelib::by_builtin`), so the row is found by its text here.
fn core(name: &str) -> Result<Value> {
    super::TABLES
        .iter()
        .flat_map(|t| t.iter())
        .find(|r| r.name == name)
        .map(|r| Value::Builtin(r.name))
        .ok_or_else(|| Error::Eval(alloc::format!("internal: no core row {name}")))
}

fn call_core(cx: &mut Cx<'_>, name: &str, args: &mut [Value]) -> Result<Value> {
    let f = core(name)?;
    cx.call(&f, args)
}

fn lazy_of(step: &'static str, args: Vec<Value>) -> Result<Value> {
    mem::check(CELL)?;
    Ok(Value::lazy(Value::Builtin(step), args))
}

fn cell(first: Value, rest: Value) -> Result<Value> {
    mem::check(CELL)?;
    Value::cons(first, rest)
}

fn head(cx: &mut Cx<'_>, coll: &Value) -> Result<Option<(Value, Value)>> {
    let s = seq::seq(cx, coll)?;
    if matches!(s, Value::Nil) {
        return Ok(None);
    }
    let x = seq::first(cx, &s)?;
    let r = seq::rest(cx, &s)?;
    Ok(Some((x, r)))
}

/// The box of a skipping step: an atom that holds the input position (`lazy.rs` `boxed`).
fn boxed(v: Value) -> Result<Value> {
    mem::check(CELL)?;
    Ok(Value::atom(v))
}

/// Take the value out of a box, leaving `nil`.
fn unbox(b: &Value) -> Value {
    match b {
        Value::Atom(a) => core::mem::replace(&mut *a.borrow_mut(), Value::Nil),
        _ => Value::Nil,
    }
}

/// Put a value back into a box (the error path only; `lazy.rs` `rebox`).
fn rebox(b: &Value, v: Value) {
    if let Value::Atom(a) = b {
        *a.borrow_mut() = v;
    }
}

fn take_arg(args: &mut [Value], i: usize) -> Value {
    core::mem::replace(&mut args[i], Value::Nil)
}

fn int(v: &Value, name: &str) -> Result<i64> {
    match v {
        Value::Int(n) => Ok(*n),
        Value::BigInt(_) | Value::Ratio(_) | Value::Decimal(_) => Err(Error::Eval(
            alloc::format!("{name} expects a whole number that fits 64 bits"),
        )),
        other => Err(Error::Eval(alloc::format!(
            "{} cannot be cast to java.lang.Number",
            seq::type_name(other)
        ))),
    }
}

fn vec2(a: Value, b: Value) -> Result<Value> {
    let mut v = mem::with_capacity(2)?;
    v.push(a);
    v.push(b);
    Value::vector(v)
}

// ---- cycle, repeatedly --------------------------------------------------------------------------

/// `(cycle coll)`: the items of `coll` again and again; `()` when it is empty.
fn cycle(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [c] => {
            // Clojure 1.12 calls `(seq coll)` at once, so `(cycle 5)` fails here, not later.
            let c = seq::seq(cx, &core::mem::replace(c, Value::Nil))?;
            lazy_of(N_CYCLE, alloc::vec![c.clone(), c])
        }
        _ => Err(arity_err("cycle", args.len())),
    }
}

/// Args: the whole collection and the position in this round.
fn cycle_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [all, cur] = args else {
        return Err(arity_err("cycle", args.len()));
    };
    let item = match head(cx, cur)? {
        Some(h) => Some(h),
        None => head(cx, all)?,
    };
    let Some((x, r)) = item else {
        return Ok(Value::Nil);
    };
    let tail = lazy_of(N_CYCLE, alloc::vec![all.clone(), r])?;
    cell(x, tail)
}

/// `(repeatedly f)` forever, `(repeatedly n f)` n times: `(f)` each time an item is asked for.
fn repeatedly(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [_] => lazy_of(N_REPEATEDLY, alloc::vec![take_arg(args, 0)]),
        [_, _] => lazy_of(N_REPEATEDLY_N, alloc::vec![take_arg(args, 0), take_arg(args, 1)]),
        _ => Err(arity_err("repeatedly", args.len())),
    }
}

fn repeatedly_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f] = args else {
        return Err(arity_err("repeatedly", args.len()));
    };
    let x = cx.call(f, &mut [])?;
    let tail = lazy_of(N_REPEATEDLY, alloc::vec![f.clone()])?;
    cell(x, tail)
}

fn repeatedly_n_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, f] = args else {
        return Err(arity_err("repeatedly", args.len()));
    };
    let n = int(n, "repeatedly")?;
    if n <= 0 {
        return Ok(Value::Nil);
    }
    let x = cx.call(f, &mut [])?;
    let tail = if n == 1 {
        Value::Nil
    } else {
        lazy_of(N_REPEATEDLY_N, alloc::vec![Value::Int(n - 1), f.clone()])?
    };
    cell(x, tail)
}

// ---- interleave -----------------------------------------------------------------------------------

/// `(interleave c1 c2 …)`: the first item of each, then the second of each, …, until any one runs
/// out. One step realises one round (one item from each collection).
fn interleave(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args.len() {
        0 => Value::list(Vec::new()),
        1 => {
            // `(lazy-seq c1)`: a seq of it, realised when asked for.
            call_core(cx, "concat", args)
        }
        n => {
            let mut v = mem::with_capacity(n)?;
            for a in args.iter_mut() {
                v.push(core::mem::replace(a, Value::Nil));
            }
            lazy_of(N_INTERLEAVE, alloc::vec![Value::vector(v)?])
        }
    }
}

fn interleave_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [Value::Vector(colls)] = args else {
        return Err(arity_err("interleave", args.len()));
    };
    let colls = colls.items();
    let mut xs: Vec<Value> = mem::with_capacity(colls.len())?;
    let mut next: Vec<Value> = mem::with_capacity(colls.len())?;
    for c in colls.iter() {
        cx.step()?;
        let Some((x, r)) = head(cx, c)? else {
            return Ok(Value::Nil);
        };
        xs.push(x);
        next.push(r);
    }
    let mut acc = lazy_of(N_INTERLEAVE, alloc::vec![Value::vector(next)?])?;
    for x in xs.into_iter().rev() {
        acc = cell(x, acc)?;
    }
    Ok(acc)
}

// ---- take-nth, drop-last ----------------------------------------------------------------------------

/// `(take-nth n coll)`: the first item, then every `n`th. The skip is `drop`'s own step (its box
/// keeps no head while it walks).
fn take_nth(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "take-nth", args);
    }
    match args {
        [_, _] => lazy_of(N_TAKE_NTH, alloc::vec![take_arg(args, 0), take_arg(args, 1)]),
        _ => Err(arity_err("take-nth", args.len())),
    }
}

fn take_nth_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, coll] = args else {
        return Err(arity_err("take-nth", args.len()));
    };
    let s = seq::seq(cx, coll)?;
    if matches!(s, Value::Nil) {
        return Ok(Value::Nil);
    }
    let x = seq::first(cx, &s)?;
    let rest = call_core(cx, "drop", &mut [n.clone(), s])?;
    let tail = lazy_of(N_TAKE_NTH, alloc::vec![n.clone(), rest])?;
    cell(x, tail)
}

/// `(drop-last coll)`, `(drop-last n coll)`: every item but the last `n` (1). Walks `coll` and a
/// copy of it `n` items ahead; an item is given when the copy has one too.
fn drop_last(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (n, coll) = match args {
        [_] => (Value::Int(1), take_arg(args, 0)),
        [n, _] => {
            int(n, "drop-last")?;
            (take_arg(args, 0), take_arg(args, 1))
        }
        _ => return Err(arity_err("drop-last", args.len())),
    };
    let ahead = call_core(cx, "drop", &mut [n, coll.clone()])?;
    lazy_of(N_DROP_LAST, alloc::vec![coll, ahead])
}

fn drop_last_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [coll, ahead] = args else {
        return Err(arity_err("drop-last", args.len()));
    };
    let Some((_, ahead_rest)) = head(cx, ahead)? else {
        return Ok(Value::Nil);
    };
    let Some((x, r)) = head(cx, coll)? else {
        return Ok(Value::Nil);
    };
    let tail = lazy_of(N_DROP_LAST, alloc::vec![r, ahead_rest])?;
    cell(x, tail)
}

// ---- reductions -----------------------------------------------------------------------------------

/// `(reductions f coll)`, `(reductions f init coll)`: the intermediate values of `reduce`, `init`
/// first; a `reduced` value ends the seq with its inside.
fn reductions(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [_, _] => lazy_of(
            N_REDUCTIONS_START,
            alloc::vec![take_arg(args, 0), take_arg(args, 1)],
        ),
        [_, _, _] => {
            let (f, init, coll) = (take_arg(args, 0), take_arg(args, 1), take_arg(args, 2));
            with_init(f, init, coll)
        }
        _ => Err(arity_err("reductions", args.len())),
    }
}

/// `init`, then the pending rest; a `reduced` init is the one-item list of its inside.
fn with_init(f: Value, init: Value, coll: Value) -> Result<Value> {
    if let Some(v) = types::unreduce(&init) {
        return cell(v, Value::Nil);
    }
    let tail = lazy_of(N_REDUCTIONS, alloc::vec![f, init.clone(), coll])?;
    cell(init, tail)
}

/// The two-argument form: `(f)` for an empty `coll`, else the three-argument form from its first.
fn reductions_start(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f, coll] = args else {
        return Err(arity_err("reductions", args.len()));
    };
    match head(cx, coll)? {
        None => {
            let v = cx.call(f, &mut [])?;
            cell(v, Value::Nil)
        }
        Some((x, r)) => with_init(f.clone(), x, r),
    }
}

fn reductions_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f, acc, coll] = args else {
        return Err(arity_err("reductions", args.len()));
    };
    let Some((x, r)) = head(cx, coll)? else {
        return Ok(Value::Nil);
    };
    let y = cx.call(f, &mut [acc.clone(), x])?;
    with_init(f.clone(), y, r)
}

// ---- keep-indexed, dedupe, partition-by -----------------------------------------------------------

/// `(keep-indexed f coll)`: the non-nil results of `(f i x)`; a `keep` over a `map-indexed`.
fn keep_indexed(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "keep-indexed", args);
    }
    match args {
        [_, _] => {
            let indexed = call_core(cx, "map-indexed", args)?;
            let id = core("identity")?;
            call_core(cx, "keep", &mut [id, indexed])
        }
        _ => Err(arity_err("keep-indexed", args.len())),
    }
}

/// `(dedupe coll)`: `coll` without consecutive duplicates.
///
/// A skipping step (`lazy.rs` module comment): a run of equal items is walked inside one step, so
/// the cell's args name a box, never the input head. The box holds `[cur]` before the first item
/// and `[cur prev]` after, where `prev` is the last item given; `cur` moves forward as the walk
/// goes, so a long run is freed as it is passed, and an error leaves a position the step can
/// restart from with the same result.
fn dedupe(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 0 {
        return super::xform::xf(cx, "dedupe", args);
    }
    match args {
        [_] => {
            let mut v = mem::with_capacity(1)?;
            v.push(take_arg(args, 0));
            let b = boxed(Value::vector(v)?)?;
            lazy_of(N_DEDUPE, alloc::vec![b])
        }
        _ => Err(arity_err("dedupe", args.len())),
    }
}

fn dedupe_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [b] = args else {
        return Err(arity_err("dedupe", args.len()));
    };
    let state = unbox(b);
    let (mut cur, prev) = match &state {
        Value::Vector(v) => {
            let items = v.items();
            (
                items.first().cloned().unwrap_or(Value::Nil),
                items.get(1).cloned(),
            )
        }
        _ => (Value::Nil, None),
    };
    drop(state);
    let r = dedupe_run(cx, prev.as_ref(), &mut cur);
    if r.is_err() {
        // Put back a position to restart from: where the walk stopped, with the same `prev`.
        let mut v = alloc::vec![cur];
        v.extend(prev);
        if let Ok(st) = Value::vector(v) {
            rebox(b, st);
        }
    }
    r
}

/// Walk `cur` past the items equal to `prev`; give the next one.
fn dedupe_run(cx: &mut Cx<'_>, prev: Option<&Value>, cur: &mut Value) -> Result<Value> {
    loop {
        cx.step()?;
        let s = seq::seq(cx, cur)?;
        if matches!(s, Value::Nil) {
            return Ok(Value::Nil);
        }
        let x = seq::first(cx, &s)?;
        let same = match prev {
            Some(p) => seq::equiv(cx, p.clone(), x.clone())?,
            None => false,
        };
        let r = seq::rest(cx, &s)?;
        if !same {
            let mut v = mem::with_capacity(2)?;
            v.push(r);
            v.push(x.clone());
            let tail = lazy_of(N_DEDUPE, alloc::vec![boxed(Value::vector(v)?)?])?;
            *cur = s;
            return cell(x, tail);
        }
        *cur = r;
    }
}

/// `(partition-by f coll)`: runs of items for which `f` gives the same value. As Clojure 1.12:
/// each run is `(cons x (take-while #(= fv (f %)) (next s)))`, lazy, and the next run starts
/// at `(drop (count run) s)` when it is asked for. So `(take 3 (first (partition-by identity
/// (repeat 1))))` works, and a run is realised only by the step that needs the next one.
fn partition_by(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "partition-by", args);
    }
    match args {
        [_, _] => lazy_of(
            N_PARTITION_BY,
            alloc::vec![take_arg(args, 0), take_arg(args, 1)],
        ),
        _ => Err(arity_err("partition-by", args.len())),
    }
}

/// Args `[f coll]`: the run at `coll`. Args `[f s run]`: the run after `run`, which starts at `s`.
fn partition_by_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (f, coll) = match args {
        [f, coll] => (f.clone(), coll.clone()),
        [f, _, _] => {
            let f = f.clone();
            let run = take_arg(args, 2);
            let s = take_arg(args, 1);
            let n = call_core(cx, "count", &mut [run])?;
            (f, call_core(cx, "drop", &mut [n, s])?)
        }
        _ => return Err(arity_err("partition-by", args.len())),
    };
    let s = seq::seq(cx, &coll)?;
    drop(coll);
    if matches!(s, Value::Nil) {
        return Ok(Value::Nil);
    }
    let fst = seq::first(cx, &s)?;
    let fv = cx.call(&f, &mut [fst.clone()])?;
    let same = call_core(
        cx,
        "partial",
        &mut [Value::Builtin(N_SAME_KEY), f.clone(), fv],
    )?;
    let more = seq::next(cx, &s)?;
    let tw = call_core(cx, "take-while", &mut [same, more])?;
    let run = cell(fst, tw)?;
    let tail = lazy_of(N_PARTITION_BY, alloc::vec![f, s, run.clone()])?;
    cell(run, tail)
}

/// `(fn [f fv x] (= fv (f x)))`, partially applied by `partition-by`.
fn same_key(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f, fv, x] = args else {
        return Err(arity_err("partition-by", args.len()));
    };
    let k = cx.call(f, &mut [core::mem::replace(x, Value::Nil)])?;
    Ok(Value::Bool(seq::equiv(cx, fv.clone(), k)?))
}

// ---- split-at, split-with -------------------------------------------------------------------------

/// `(split-at n coll)`: `[(take n coll) (drop n coll)]`.
fn split_at(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, coll] = args else {
        return Err(arity_err("split-at", args.len()));
    };
    let (n, coll) = (n.clone(), coll.clone());
    let a = call_core(cx, "take", &mut [n.clone(), coll.clone()])?;
    let b = call_core(cx, "drop", &mut [n, coll])?;
    vec2(a, b)
}

/// `(split-with pred coll)`: `[(take-while pred coll) (drop-while pred coll)]`.
fn split_with(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p, coll] = args else {
        return Err(arity_err("split-with", args.len()));
    };
    let (p, coll) = (p.clone(), coll.clone());
    let a = call_core(cx, "take-while", &mut [p.clone(), coll.clone()])?;
    let b = call_core(cx, "drop-while", &mut [p, coll])?;
    vec2(a, b)
}

// ---- eager walkers ---------------------------------------------------------------------------------

/// `(nthnext coll n)`: `next` `n` times (`nil` at the end); `(nthrest coll n)`: `rest` `n` times
/// (`coll` itself for `n` ≤ 0, and the collection it stopped at when it runs out).
fn nthnext(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [_, n] = args else {
        return Err(arity_err("nthnext", args.len()));
    };
    let n = int(n, "nthnext")?;
    let mut s = seq::seq(cx, &take_arg(args, 0))?;
    let mut i = 0;
    while i < n && !matches!(s, Value::Nil) {
        cx.step()?;
        s = seq::next(cx, &s)?;
        i += 1;
    }
    Ok(s)
}

fn nthrest(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [_, n] = args else {
        return Err(arity_err("nthrest", args.len()));
    };
    let n = int(n, "nthrest")?;
    let mut s = take_arg(args, 0);
    // Clojure 1.12: `coll` itself when n is 0 or less; otherwise what is left, and `()` (never
    // `nil`) when the collection runs out: `(nthrest nil 1)`, `(nthrest [] 1)` and
    // `(nthrest [1] 5)` are all `()`, while `(nthrest nil 0)` is `nil`.
    if n <= 0 {
        return Ok(s);
    }
    let mut i = 0;
    while i < n {
        cx.step()?;
        let q = seq::seq(cx, &s)?;
        if matches!(q, Value::Nil) {
            return Value::list(Vec::new());
        }
        s = seq::rest(cx, &q)?;
        i += 1;
    }
    if matches!(seq::seq(cx, &s)?, Value::Nil) {
        return Value::list(Vec::new());
    }
    Ok(s)
}

fn one(args: &mut [Value], name: &str) -> Result<Value> {
    match args {
        [_] => Ok(take_arg(args, 0)),
        _ => Err(arity_err(name, args.len())),
    }
}

fn ffirst(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let c = one(args, "ffirst")?;
    let x = seq::first(cx, &c)?;
    seq::first(cx, &x)
}

fn fnext(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let c = one(args, "fnext")?;
    let n = seq::next(cx, &c)?;
    seq::first(cx, &n)
}

fn nfirst(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let c = one(args, "nfirst")?;
    let x = seq::first(cx, &c)?;
    seq::next(cx, &x)
}

fn nnext(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let c = one(args, "nnext")?;
    let n = seq::next(cx, &c)?;
    seq::next(cx, &n)
}

/// `(list* a b … s)`: `a`, `b`, … consed onto `(seq s)`.
fn list_star(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((last, init)) = args.split_last_mut() else {
        return Err(arity_err("list*", 0));
    };
    let mut acc = seq::seq(cx, last)?;
    for a in init.iter_mut().rev() {
        acc = cell(core::mem::replace(a, Value::Nil), acc)?;
    }
    Ok(acc)
}

/// `(run! f coll)`: `(f x)` for each item, for effect; `nil`. Stops early at a `reduced`, as
/// `reduce` does.
fn run_bang(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f, _] = args else {
        return Err(arity_err("run!", args.len()));
    };
    let f = f.clone();
    let mut s = seq::seq(cx, &take_arg(args, 1))?;
    while !matches!(s, Value::Nil) {
        cx.step()?;
        let x = seq::first(cx, &s)?;
        let y = cx.call(&f, &mut [x])?;
        if types::unreduce(&y).is_some() {
            break;
        }
        s = seq::next(cx, &s)?;
    }
    Ok(Value::Nil)
}

/// `(dorun coll)`, `(dorun n coll)`: walk the seq for its effects, keeping nothing; `nil`.
fn dorun(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (limit, coll) = match args {
        [_] => (None, take_arg(args, 0)),
        [_, _] => (Some(take_arg(args, 0)), take_arg(args, 1)),
        _ => return Err(arity_err("dorun", args.len())),
    };
    let mut s = seq::seq(cx, &coll)?;
    drop(coll);
    // As Clojure, `(seq coll)` is tested before `(pos? n)`: `(dorun :a [])` is `nil`.
    let limit = match limit {
        Some(n) if !matches!(s, Value::Nil) => Some(int(&n, "dorun")?),
        _ => None,
    };
    if limit.is_none() && args.len() == 2 {
        return Ok(Value::Nil);
    }
    let mut i = 0i64;
    // Clojure: `(dorun n coll)` walks while `(pos? n)`, then calls `next` once more.
    while !matches!(s, Value::Nil) && limit.is_none_or(|n| i < n) {
        cx.step()?;
        s = seq::next(cx, &s)?;
        i += 1;
    }
    Ok(Value::Nil)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_composed_row_exists() {
        for n in [
            "concat",
            "drop",
            "take",
            "take-while",
            "drop-while",
            "map-indexed",
            "keep",
            "identity",
        ] {
            assert!(super::core(n).is_ok(), "{n}");
        }
    }
}

// ---- part 2 ---------------------------------------------------------------------------------------

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

/// `(sequential? x)`: lists, vectors and every other seq.
fn sequential_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [x] = args else {
        return Err(arity_err("sequential?", args.len()));
    };
    Ok(Value::Bool(matches!(x, Value::List(_) | Value::Vector(_) | Value::Lazy(_))))
}

/// `(counted? x)`: the collections that know their count (lists, vectors, maps, sets).
fn counted_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [x] = args else {
        return Err(arity_err("counted?", args.len()));
    };
    Ok(Value::Bool(matches!(x, Value::List(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_))))
}

/// `(find m k)`: the entry `[k v]` of a map (or of a vector, by index), or nil.
fn find(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [m, k] = args else {
        return Err(arity_err("find", args.len()));
    };
    // A transient map is read as the map it holds, as Clojure's `find` does (CADR-0170).
    if let Value::Transient(t) = &*m {
        *m = super::transients::peek(t)?;
    }
    match m {
        Value::Nil => Ok(Value::Nil),
        // The entry's own key, which a sorted map's comparator may match with another (CADR-0221).
        Value::Map(g) => {
            super::maps::prep_key(cx, k)?;
            match super::maps::find_entry(Some(cx), g, k)? {
                Some(i) => {
                    let (ek, ev) = &g.entries()[i];
                    vec2(ek.clone(), ev.clone())
                }
                None => Ok(Value::Nil),
            }
        }
        Value::Vector(_) => match super::maps::get_with(cx, m, k)? {
            Some(v) => vec2(k.clone(), v),
            None => Ok(Value::Nil),
        },
        other => Err(Error::Eval(alloc::format!(
            "{} cannot be cast to java.util.Map",
            seq::type_name(other)
        ))),
    }
}

/// `(tree-seq branch? children root)`: the nodes of a tree, depth first, lazily. The pending
/// cell's args are `branch?`, `children` and a stack (cons cells) of the sibling seqs still to
/// walk, so no recursion grows with the tree's depth.
fn tree_seq(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [_, _, root] = args else {
        return Err(arity_err("tree-seq", args.len()));
    };
    let one = Value::list(alloc::vec![core::mem::replace(root, Value::Nil)])?;
    let stack = cell(one, Value::Nil)?;
    let _ = cx;
    lazy_of(N_TREE_SEQ, alloc::vec![take_arg(args, 0), take_arg(args, 1), stack])
}

fn tree_seq_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [b, c, stack] = args else {
        return Err(arity_err("tree-seq", args.len()));
    };
    let mut stack = core::mem::replace(stack, Value::Nil);
    loop {
        cx.step()?;
        let Some((top, below)) = head(cx, &stack)? else {
            return Ok(Value::Nil);
        };
        let Some((x, more)) = head(cx, &top)? else {
            stack = below;
            continue;
        };
        // An empty sibling list (a leaf's `rest`) is not pushed, so a chain stays one frame deep.
        let empty = match &more {
            Value::Nil => true,
            Value::List(l) | Value::Vector(l) => l.items().is_empty(),
            _ => false,
        };
        let mut next = if empty { below } else { cell(more, below)? };
        if truthy(&cx.call(b, &mut [x.clone()])?) {
            let kids = cx.call(c, &mut [x.clone()])?;
            next = cell(kids, next)?;
        }
        let tail = lazy_of(N_TREE_SEQ, alloc::vec![b.clone(), c.clone(), next])?;
        return cell(x, tail);
    }
}

/// `(flatten x)`: `(filter (complement sequential?) (rest (tree-seq sequential? seq x)))`.
fn flatten(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [_] = args else {
        return Err(arity_err("flatten", args.len()));
    };
    let sq = core("sequential?")?;
    let t = tree_seq(cx, &mut [sq.clone(), core("seq")?, take_arg(args, 0)])?;
    let r = call_core(cx, "rest", &mut [t])?;
    let keep = call_core(cx, "complement", &mut [sq])?;
    call_core(cx, "filter", &mut [keep, r])
}

/// `(partitionv …)`, `(partitionv-all …)`: `partition`, `partition-all` with vectors.
fn partitionv(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if !(2..=4).contains(&args.len()) {
        return Err(arity_err("partitionv", args.len()));
    }
    let p = call_core(cx, "partition", args)?;
    call_core(cx, "map", &mut [core("vec")?, p])
}

fn partitionv_all(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if !(2..=3).contains(&args.len()) {
        return Err(arity_err("partitionv-all", args.len()));
    }
    let p = call_core(cx, "partition-all", args)?;
    call_core(cx, "map", &mut [core("vec")?, p])
}

/// `(splitv-at n coll)`: `[(vec (take n coll)) (drop n coll)]`.
fn splitv_at(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, coll] = args else {
        return Err(arity_err("splitv-at", args.len()));
    };
    let (n, coll) = (n.clone(), coll.clone());
    let a = call_core(cx, "take", &mut [n.clone(), coll.clone()])?;
    let a = call_core(cx, "vec", &mut [a])?;
    let b = call_core(cx, "drop", &mut [n, coll])?;
    vec2(a, b)
}

/// `(bounded-count n coll)`: the count of a counted collection, else at most `n` items walked.
fn bounded_count(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, coll] = args else {
        return Err(arity_err("bounded-count", args.len()));
    };
    if matches!(coll, Value::List(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_)) {
        return call_core(cx, "count", &mut [coll.clone()]);
    }
    let n = int(n, "bounded-count")?;
    let mut i = 0i64;
    let mut s = seq::seq(cx, &core::mem::replace(coll, Value::Nil))?;
    while i < n && !matches!(s, Value::Nil) {
        cx.step()?;
        i += 1;
        s = seq::next(cx, &s)?;
    }
    Ok(Value::Int(i))
}

/// `(random-sample prob coll)`: each item kept with probability `prob`, lazily.
fn random_sample(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p, _] = args else {
        return Err(arity_err("random-sample", args.len()));
    };
    let p = p.clone();
    let keep = call_core(cx, "partial", &mut [Value::Builtin(N_SAMPLE_KEEP), p])?;
    call_core(cx, "filter", &mut [keep, take_arg(args, 1)])
}

/// `(plisp.seq/sample-keep prob _)`: `(< (rand) prob)`.
fn sample_keep(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p, _] = args else {
        return Err(arity_err("random-sample", args.len()));
    };
    let r = call_core(cx, "rand", &mut [])?;
    call_core(cx, "<", &mut [r, p.clone()])
}

/// `(shuffle coll)`: a vector of the items in a random order (Fisher–Yates, the `Env`'s
/// random numbers).
fn shuffle(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [coll] = args else {
        return Err(arity_err("shuffle", args.len()));
    };
    if !matches!(coll, Value::List(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_) | Value::Lazy(_)) {
        return Err(Error::Eval(alloc::format!(
            "{} cannot be cast to java.util.Collection",
            seq::type_name(coll)
        )));
    }
    let mut v = seq::to_vec(cx, core::mem::replace(coll, Value::Nil))?;
    for i in (1..v.len()).rev() {
        let j = ((u128::from(cx.env().next_random()) * (i as u128 + 1)) >> 64) as usize;
        v.swap(i, j);
    }
    Value::vector(v)
}

/// `(rseq v)`: the items of a vector, last first; nil when it is empty.
fn rseq(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("rseq", args.len()));
    };
    match v {
        Value::Vector(s) if s.items().is_empty() => Ok(Value::Nil),
        Value::Vector(s) => {
            let mut out = mem::with_capacity(s.items().len())?;
            out.extend(s.items().iter().rev().cloned());
            Value::list(out)
        }
        // A sorted map or set is reversible too (CADR-0221).
        sc if super::sorted::is_sorted(sc) => super::sorted::rseq(sc),
        other => Err(Error::Eval(alloc::format!(
            "{} cannot be cast to clojure.lang.Reversible",
            seq::type_name(other)
        ))),
    }
}

/// `(plisp.seq/replace-one smap x)`: `x`'s value in `smap`, or `x`.
fn replace_one(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [m, x] = args else {
        return Err(arity_err("replace", args.len()));
    };
    Ok(match super::maps::get_with(cx, m, x)? {
        Some(v) if matches!(m, Value::Map(_) | Value::Vector(_)) => v,
        _ => core::mem::replace(x, Value::Nil),
    })
}

/// `(replace smap coll)`: a vector stays a vector (eager), anything else maps lazily.
fn replace(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "replace", args);
    }
    let [m, coll] = args else {
        return Err(arity_err("replace", args.len()));
    };
    let is_vec = matches!(coll, Value::Vector(_));
    let f = call_core(cx, "partial", &mut [Value::Builtin(N_REPLACE_ONE), m.clone()])?;
    let out = call_core(cx, "map", &mut [f, take_arg(args, 1)])?;
    if is_vec { call_core(cx, "vec", &mut [out]) } else { Ok(out) }
}

/// `(trampoline f & args)`: call `f`, then call each function it returns, until a value that is
/// not a function comes back.
fn trampoline(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((f, rest)) = args.split_first_mut() else {
        return Err(arity_err("trampoline", 0));
    };
    let f = f.clone();
    let mut r = cx.call(&f, rest)?;
    while matches!(r, Value::Fn(_) | Value::Builtin(_)) {
        cx.step()?;
        r = cx.call(&r.clone(), &mut [])?;
    }
    Ok(r)
}

/// `(array-map & kvs)`: maps keep their insertion order here, so this is `hash-map`.
fn array_map(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    call_core(cx, "hash-map", args)
}
