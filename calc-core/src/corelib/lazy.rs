//! Lazy producers (CONTRACTS §17.6, §17.7): the function `seq` (T8, S-011); `range` `map` `filter`
//! `take` `drop` `take-while` `drop-while` `concat` `iterate` `repeat` and internal step rows
//! (`"plisp.lazy/map-step"`). Lane J4, tasks CLJ1-T8, CLJ1-T9.
//!
//! **How a producer works (CLJ1-T9).** The public row (`map`, `take`, ...) only builds a pending
//! lazy seq `Value::lazy(<step row>, args)` and realises nothing. The step row runs when the seq is
//! forced (`lazy::force`): it reads one item, and returns a realised `Value::cons(item, <next
//! pending cell>)`, or `nil` at the end. Every step row obeys the `force` invariant (`lazy.rs`):
//! its `args` are its own few arguments (a function, a count, the input at **this** position),
//! never one value per element, and the next cell's args hold the input after the item, so no
//! cell holds the head of its input (CONTRACTS §17.6). The step is one `cx.call` from `force`,
//! which counts an eval step (§18.4); a step that skips items counts one more per item skipped.
//!
//! **Skipping steps** (`filter`, `drop`, `drop-while`) can run through thousands of items inside
//! one step. `force` keeps the cell's `args` until the step ends (it needs them to put back after
//! an error), so those args must not name the input head: they name an atom (the *box*) that the
//! step empties, walks forward with a local cursor, and refills with a position it can restart
//! from (the matched item, or where an error stopped it). Dropping the box then frees nothing that
//! the cursor passed, and the realised cells behind the cursor are freed as it moves on.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::value::{CHUNK, LazyState};
use crate::{Error, Result, Value, mem, seq};
use alloc::vec::Vec;

const SEQ: CoreFn = CoreFn {
    name: "seq",
    f: seq_fn,
};

/// Bytes `mem::check` reserves before a step builds its next cells (a cons cell, a lazy cell, an
/// args array and the vector that fills it; each is about 100 B, so this is generous).
const CELL: usize = 384;

pub(super) const N_MAP: &str = "plisp.lazy/map-step";
pub(super) const N_FILTER: &str = "plisp.lazy/filter-step";
const N_TAKE: &str = "plisp.lazy/take-step";
const N_DROP: &str = "plisp.lazy/drop-step";
const N_TAKE_WHILE: &str = "plisp.lazy/take-while-step";
const N_DROP_WHILE: &str = "plisp.lazy/drop-while-step";
const N_MAPN: &str = "plisp.lazy/mapn-step";
const N_CONCAT: &str = "plisp.lazy/concat-step";
const N_ITERATE: &str = "plisp.lazy/iterate-step";
const N_REPEAT: &str = "plisp.lazy/repeat-step";
const N_REPEAT_INF: &str = "plisp.lazy/repeat-inf-step";
pub(super) const N_RANGE: &str = "plisp.lazy/range-step";

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

/// The producers and their internal step rows, plus any extra rows.
macro_rules! table {
    ($($extra:expr),*) => {
        [
            SEQ,
            row!("range", range),
            row!("map", map),
            row!("filter", filter),
            row!("take", take),
            row!("drop", drop_fn),
            row!("take-while", take_while),
            row!("drop-while", drop_while),
            row!("concat", concat),
            row!("iterate", iterate),
            row!("repeat", repeat),
            row!(N_RANGE, range_step),
            row!(N_MAP, map_step),
            row!(N_MAPN, mapn_step),
            row!(N_FILTER, filter_step),
            row!(N_TAKE, take_step),
            row!(N_DROP, drop_step),
            row!(N_TAKE_WHILE, take_while_step),
            row!(N_DROP_WHILE, drop_while_step),
            row!(N_CONCAT, concat_step),
            row!(N_ITERATE, iterate_step),
            row!(N_REPEAT, repeat_step),
            row!(N_REPEAT_INF, repeat_inf_step),
            $($extra),*
        ]
    };
}

#[cfg(not(test))]
pub const FNS: &[CoreFn] = &table!();

/// Unit tests add one internal row, `plisp.lazy/test-cons` (a bare `Value::cons`), to build
/// self-referencing and infinite seqs before CLJ1-T12's `cons` exists. Internal: no symbol
/// resolves to it (tests bind it to a var by hand).
#[cfg(test)]
pub const FNS: &[CoreFn] = &table!(row!("plisp.lazy/test-cons", test_cons));

/// `(seq coll)`: `nil` when `coll` is empty, else a seq over its items (`seq::seq`).
fn seq_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [coll] => seq::seq(cx, coll),
        _ => Err(arity_err("seq", args.len())),
    }
}

// ---- helpers --------------------------------------------------------------------------------------

pub(super) fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

fn cast_err(v: &Value) -> Error {
    Error::Eval(alloc::format!(
        "{} cannot be cast to java.lang.Number",
        seq::type_name(v)
    ))
}

/// A whole number that fits an `i64`: other numbers are outside this lane's range (a divergence,
/// recorded in the T9 report), anything else is the Clojure cast error.
fn int(v: &Value) -> Result<i64> {
    match v {
        Value::Int(n) => Ok(*n),
        Value::BigInt(_) | Value::Ratio(_) | Value::Decimal(_) => Err(Error::Eval(
            "expects a whole number that fits 64 bits".into(),
        )),
        other => Err(cast_err(other)),
    }
}

/// `n` as an argument array of a step: `Int`.
fn int_at(args: &[Value], i: usize, name: &str) -> Result<i64> {
    match args.get(i) {
        Some(v) => int(v),
        None => Err(arity_err(name, args.len())),
    }
}

/// A pending lazy seq of step row `step` over `args` (reserves first, §18.5).
fn lazy_of(step: &'static str, args: Vec<Value>) -> Result<Value> {
    mem::check(CELL)?;
    Ok(Value::lazy(Value::Builtin(step), args))
}

fn lazy2(step: &'static str, a: Value, b: Value) -> Result<Value> {
    mem::check(CELL)?;
    Ok(Value::lazy(Value::Builtin(step), alloc::vec![a, b]))
}

/// A realised cell: `first`, then the pending `rest` (or `nil`).
fn cell(first: Value, rest: Value) -> Result<Value> {
    mem::check(CELL)?;
    Value::cons(first, rest)
}

/// The first item of `coll` and the seq after it, or `None` when it is empty. The rest of a lazy
/// seq is not realised.
fn head(cx: &mut Cx<'_>, coll: &Value) -> Result<Option<(Value, Value)>> {
    let s = seq::seq(cx, coll)?;
    if matches!(s, Value::Nil) {
        return Ok(None);
    }
    let x = seq::first(cx, &s)?;
    let r = seq::rest(cx, &s)?;
    Ok(Some((x, r)))
}

/// A run of realised items at the head of a seq that Clojure chunks (CADR-0175): the rest of a
/// chunk, or a vector's items up to the next multiple of `CHUNK` (as a vector's chunked seq).
pub(super) struct Run {
    /// The vector or the chunk that holds the items.
    holder: Value,
    from: usize,
    to: usize,
    /// The seq after the run: `nil` or a lazy seq.
    pub(super) after: Value,
}

impl Run {
    pub(super) fn items(&self) -> &[Value] {
        match &self.holder {
            Value::Vector(v) => &v.items()[self.from..self.to],
            h => h.as_chunk().map_or(&[], |c| &c.items[self.from..self.to]),
        }
    }
}

/// The run at the head of `s` (a value from `seq::seq`), or `None` when `s` is not chunked: a
/// list, a map, a set, a string, a cons cell, an unchunked producer. Allocates at most the cursor
/// after a vector's run.
pub(super) fn run_of(s: &Value) -> Result<Option<Run>> {
    let Value::Lazy(l) = s else {
        return Ok(None);
    };
    let st = l.cell.try_borrow().map_err(|_| crate::lazy::running())?;
    let LazyState::At { coll, at } = &*st else {
        return Ok(None);
    };
    let at = *at;
    if let Value::Vector(v) = coll {
        let len = v.items().len();
        let to = ((at / CHUNK + 1) * CHUNK).min(len);
        if at >= to {
            return Ok(None);
        }
        let after = if to < len {
            mem::check(CELL)?;
            Value::seq_at(coll.clone(), to)
        } else {
            Value::Nil
        };
        return Ok(Some(Run { holder: coll.clone(), from: at, to, after }));
    }
    Ok(match coll.as_chunk() {
        Some(c) if at < c.items.len() => Some(Run {
            holder: coll.clone(),
            from: at,
            to: c.items.len(),
            after: c.rest.clone(),
        }),
        _ => None,
    })
}

/// `f` applied to one item.
pub(super) fn call1(cx: &mut Cx<'_>, f: &Value, x: Value) -> Result<Value> {
    let mut a = [x];
    cx.call(f, &mut a)
}

/// The box of a skipping step (module comment): an atom that holds the input position.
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

/// Put a value into a box. Allocates nothing (the box holds `nil` or the cursor just taken).
/// This store deliberately has no `mem::low()` check, an exception to the §18 store order: it
/// runs on the error path too, where a refused store would lose the cursor and a retry would
/// truncate the seq; as it only replaces `nil` by a handle that already exists, it cannot grow
/// the heap.
fn rebox(b: &Value, v: Value) {
    if let Value::Atom(a) = b {
        *a.borrow_mut() = v;
    }
}

fn take_arg(args: &mut [Value], i: usize) -> Value {
    core::mem::replace(&mut args[i], Value::Nil)
}

// ---- range ----------------------------------------------------------------------------------------

/// `(range)`, `(range end)`, `(range start end)`, `(range start end step)` over whole numbers.
fn range(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (start, end, step) = match args {
        [] => (0, None, 1),
        [e] => (0, Some(int(e)?), 1),
        [s, e] => (int(s)?, Some(int(e)?), 1),
        [s, e, st] => (int(s)?, Some(int(e)?), int(st)?),
        _ => return Err(arity_err("range", args.len())),
    };
    range_cell(start, end, step)
}

fn range_cell(start: i64, end: Option<i64>, step: i64) -> Result<Value> {
    let end = end.map_or(Value::Nil, Value::Int);
    lazy_of(
        N_RANGE,
        alloc::vec![Value::Int(start), end, Value::Int(step)],
    )
}

/// Whether the range at `cur` is over (a zero step never ends unless `cur == end`).
pub(super) fn range_done(cur: i64, end: Option<i64>, step: i64) -> bool {
    match end {
        None => false,
        Some(e) if step > 0 => cur >= e,
        Some(e) if step < 0 => cur <= e,
        Some(e) => cur == e,
    }
}

fn range_step(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let cur = int_at(args, 0, "range")?;
    let end = match args.get(1) {
        Some(Value::Nil) => None,
        _ => Some(int_at(args, 1, "range")?),
    };
    let step = int_at(args, 2, "range")?;
    if range_done(cur, end, step) {
        return Ok(Value::Nil);
    }
    // A finite range is chunked, as Clojure's `LongRange` (CADR-0175); `(range)` is not, nor is
    // a step of 0, which Clojure makes a `Repeat` (realised one item at a time).
    if let Some(e) = end.filter(|_| step != 0) {
        let left = (e as i128 - cur as i128 + step as i128 - step.signum() as i128) / step as i128;
        mem::check(CELL)?;
        let mut items = mem::with_capacity(left.clamp(1, CHUNK as i128) as usize)?;
        let mut c = cur;
        loop {
            items.push(Value::Int(c));
            let next = c.checked_add(step).filter(|n| !range_done(*n, end, step));
            match next {
                Some(n) if items.len() < CHUNK => c = n,
                Some(n) => return Value::chunk(items, range_cell(n, end, step)?),
                None => return Value::chunk(items, Value::Nil),
            }
        }
    }
    // `rest` is `nil` when the next value is past the end (or past `i64`): one cell fewer.
    let rest = match cur.checked_add(step) {
        Some(next) if !range_done(next, end, step) => range_cell(next, end, step)?,
        _ => Value::Nil,
    };
    cell(Value::Int(cur), rest)
}

// ---- map ------------------------------------------------------------------------------------------

/// `(map f coll)` and `(map f c1 c2 ...)`; stops at the shortest.
fn map(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "map", args);
    }
    if args.len() < 2 {
        return Err(arity_err("map", args.len()));
    }
    if args.len() == 2 {
        return lazy2(N_MAP, take_arg(args, 0), take_arg(args, 1));
    }
    // Several collections: the args stay two values, `f` and ONE vector of the collections
    // (rule 5), so `(apply map f rows)` with thousands of rows keeps one copy of the handles.
    let mut v = mem::with_capacity(args.len() - 1)?;
    for a in args[1..].iter_mut() {
        v.push(core::mem::replace(a, Value::Nil));
    }
    lazy2(N_MAPN, take_arg(args, 0), Value::vector(v)?)
}

fn map_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f, coll] = args else {
        return Err(arity_err("map", args.len()));
    };
    let s = seq::seq(cx, coll)?;
    // A chunked input gives a chunked output: `f` runs on the whole run (CADR-0175).
    if let Some(run) = run_of(&s)? {
        mem::check(CELL)?;
        let mut ys = mem::with_capacity(run.to - run.from)?;
        for x in run.items() {
            cx.step()?;
            ys.push(call1(cx, f, x.clone())?);
        }
        let tail = match run.after {
            Value::Nil => Value::Nil,
            after => lazy2(N_MAP, f.clone(), after)?,
        };
        return Value::chunk(ys, tail);
    }
    let Some((x, r)) = head(cx, &s)? else {
        return Ok(Value::Nil);
    };
    let y = call1(cx, f, x)?;
    let tail = lazy2(N_MAP, f.clone(), r)?;
    cell(y, tail)
}

fn mapn_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f, Value::Vector(colls)] = args else {
        return Err(arity_err("map", args.len()));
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
    let y = cx.call(f, &mut xs)?;
    drop(xs);
    let tail = lazy2(N_MAPN, f.clone(), Value::vector(next)?)?;
    cell(y, tail)
}

// ---- filter, drop, drop-while: skipping steps (module comment, "Skipping steps") --------------------

fn filter(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "filter", args);
    }
    match args {
        [_, _] => {
            let b = boxed(take_arg(args, 1))?;
            lazy2(N_FILTER, take_arg(args, 0), b)
        }
        _ => Err(arity_err("filter", args.len())),
    }
}

fn filter_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [pred, b] = args else {
        return Err(arity_err("filter", args.len()));
    };
    let mut cur = unbox(b);
    let r = filter_run(cx, pred, &mut cur);
    rebox(b, cur);
    r
}

/// Walk `cur` to the next item `pred` accepts. `cur` ends at a position the walk can restart from
/// with the same result: the matched item, or where an error stopped it.
fn filter_run(cx: &mut Cx<'_>, pred: &Value, cur: &mut Value) -> Result<Value> {
    loop {
        cx.step()?;
        let s = seq::seq(cx, cur)?;
        if matches!(s, Value::Nil) {
            return Ok(Value::Nil);
        }
        // A chunked input: test the whole run, keep a chunk of what passed (CADR-0175). `cur`
        // moves only past a run that is done, so an error restarts at this run.
        if let Some(run) = run_of(&s)? {
            let mut kept: Vec<Value> = Vec::new();
            for x in run.items() {
                cx.step()?;
                if truthy(&call1(cx, pred, x.clone())?) {
                    if kept.is_empty() {
                        mem::reserve_exact(&mut kept, run.to - run.from)?;
                    }
                    kept.push(x.clone());
                }
            }
            if kept.is_empty() {
                *cur = run.after;
                continue;
            }
            let tail = match run.after {
                Value::Nil => Value::Nil,
                after => lazy2(N_FILTER, pred.clone(), boxed(after)?)?,
            };
            *cur = s;
            return Value::chunk(kept, tail);
        }
        let x = seq::first(cx, &s)?;
        let keep = call1(cx, pred, x.clone())?;
        let r = seq::rest(cx, &s)?;
        if truthy(&keep) {
            let tail = lazy2(N_FILTER, pred.clone(), boxed(r)?)?;
            let out = cell(x, tail)?;
            *cur = s;
            return Ok(out);
        }
        *cur = r;
    }
}

fn drop_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "drop", args);
    }
    match args {
        [_, _] => {
            let n = boxed(take_arg(args, 0))?;
            let c = boxed(take_arg(args, 1))?;
            lazy2(N_DROP, n, c)
        }
        _ => Err(arity_err("drop", args.len())),
    }
}

fn drop_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, b] = args else {
        return Err(arity_err("drop", args.len()));
    };
    let mut cur = unbox(b);
    // `k` is kept in its box too, so a retry after an error resumes where the walk stopped.
    let nv = unbox(n);
    let mut k = match int(&nv) {
        Ok(k) => k,
        Err(e) => {
            rebox(n, nv);
            rebox(b, cur);
            return Err(e);
        }
    };
    let r = drop_run(cx, &mut k, &mut cur);
    rebox(n, Value::Int(k));
    rebox(b, cur.clone());
    r.map(|end| if end { Value::Nil } else { cur })
}

/// Skip `k` items of `cur`. `true` when the input ended first.
fn drop_run(cx: &mut Cx<'_>, k: &mut i64, cur: &mut Value) -> Result<bool> {
    while *k > 0 {
        cx.step()?;
        let s = seq::seq(cx, cur)?;
        if matches!(s, Value::Nil) {
            return Ok(true);
        }
        *cur = seq::rest(cx, &s)?;
        *k -= 1;
    }
    Ok(false)
}

fn drop_while(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "drop-while", args);
    }
    match args {
        [_, _] => {
            let b = boxed(take_arg(args, 1))?;
            lazy2(N_DROP_WHILE, take_arg(args, 0), b)
        }
        _ => Err(arity_err("drop-while", args.len())),
    }
}

fn drop_while_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [pred, b] = args else {
        return Err(arity_err("drop-while", args.len()));
    };
    let mut cur = unbox(b);
    let r = drop_while_run(cx, pred, &mut cur);
    rebox(b, cur.clone());
    r.map(|end| if end { Value::Nil } else { cur })
}

/// Skip items while `pred` accepts them. `true` when the input ended first; otherwise `cur` is the
/// seq from the first item `pred` refuses.
fn drop_while_run(cx: &mut Cx<'_>, pred: &Value, cur: &mut Value) -> Result<bool> {
    loop {
        cx.step()?;
        let s = seq::seq(cx, cur)?;
        if matches!(s, Value::Nil) {
            return Ok(true);
        }
        let x = seq::first(cx, &s)?;
        if !truthy(&call1(cx, pred, x)?) {
            *cur = s;
            return Ok(false);
        }
        *cur = seq::rest(cx, &s)?;
    }
}

// ---- take, take-while -------------------------------------------------------------------------------

fn take(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "take", args);
    }
    match args {
        [_, _] => lazy2(N_TAKE, take_arg(args, 0), take_arg(args, 1)),
        _ => Err(arity_err("take", args.len())),
    }
}

fn take_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = int_at(args, 0, "take")?;
    if n <= 0 {
        return Ok(Value::Nil);
    }
    let Some(coll) = args.get(1) else {
        return Err(arity_err("take", args.len()));
    };
    let Some((x, r)) = head(cx, coll)? else {
        return Ok(Value::Nil);
    };
    // The last item needs no tail: nothing keeps the input past it.
    let tail = if n == 1 {
        Value::Nil
    } else {
        lazy2(N_TAKE, Value::Int(n - 1), r)?
    };
    cell(x, tail)
}

fn take_while(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "take-while", args);
    }
    match args {
        [_, _] => lazy2(N_TAKE_WHILE, take_arg(args, 0), take_arg(args, 1)),
        _ => Err(arity_err("take-while", args.len())),
    }
}

fn take_while_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [pred, coll] = args else {
        return Err(arity_err("take-while", args.len()));
    };
    let Some((x, r)) = head(cx, coll)? else {
        return Ok(Value::Nil);
    };
    if !truthy(&call1(cx, pred, x.clone())?) {
        return Ok(Value::Nil);
    }
    let tail = lazy2(N_TAKE_WHILE, pred.clone(), r)?;
    cell(x, tail)
}

// ---- concat -----------------------------------------------------------------------------------------

/// `(concat c1 c2 ...)`. A cell's args are two values (force invariant, rule 5): the current
/// collection, and ONE seq of the collections still to come (a cons chain built here, so a step
/// is O(1) however many collections there are). A later collection is not touched until
/// the earlier ones are used up.
fn concat(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.is_empty() {
        return lazy2(N_CONCAT, Value::Nil, Value::Nil);
    }
    let first = take_arg(args, 0);
    // A chain of cons cells built from the end (not a vector cursor, which would keep every
    // collection, the one being walked included, alive until the end): a step that moves past a
    // collection drops the cell that held it.
    let mut more = Value::Nil;
    for a in args[1..].iter_mut().rev() {
        more = cell(core::mem::replace(a, Value::Nil), more)?;
    }
    lazy2(N_CONCAT, first, more)
}

fn concat_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [cur, more] = args else {
        return Err(arity_err("concat", args.len()));
    };
    let (mut cur, mut more) = (cur.clone(), more.clone());
    loop {
        cx.step()?;
        if let Some((x, r)) = head(cx, &cur)? {
            let tail = lazy2(N_CONCAT, r, more)?;
            return cell(x, tail);
        }
        match head(cx, &more)? {
            None => return Ok(Value::Nil),
            Some((c, m)) => (cur, more) = (c, m),
        }
    }
}

// ---- iterate, repeat ----------------------------------------------------------------------------------

/// `(iterate f x)`: `x`, then `(f x)`, ... `f` runs when the next item is asked for, not before.
fn iterate(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [_, _] => {
            let (f, x) = (take_arg(args, 0), take_arg(args, 1));
            let tail = lazy2(N_ITERATE, f, x.clone())?;
            cell(x, tail)
        }
        _ => Err(arity_err("iterate", args.len())),
    }
}

/// The cell after `prev`: `(f prev)` and a tail that holds it.
fn iterate_step(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f, prev] = args else {
        return Err(arity_err("iterate", args.len()));
    };
    let y = call1(cx, f, prev.clone())?;
    let tail = lazy2(N_ITERATE, f.clone(), y.clone())?;
    cell(y, tail)
}

/// `(repeat x)` forever, `(repeat n x)` n times.
fn repeat(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [_] => lazy_of(N_REPEAT_INF, alloc::vec![take_arg(args, 0)]),
        [_, _] => lazy2(N_REPEAT, take_arg(args, 0), take_arg(args, 1)),
        _ => Err(arity_err("repeat", args.len())),
    }
}

fn repeat_inf_step(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [x] = args else {
        return Err(arity_err("repeat", args.len()));
    };
    let tail = lazy_of(N_REPEAT_INF, alloc::vec![x.clone()])?;
    cell(x.clone(), tail)
}

fn repeat_step(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = int_at(args, 0, "repeat")?;
    let Some(x) = args.get(1) else {
        return Err(arity_err("repeat", args.len()));
    };
    if n <= 0 {
        return Ok(Value::Nil);
    }
    let tail = if n == 1 {
        Value::Nil
    } else {
        lazy2(N_REPEAT, Value::Int(n - 1), x.clone())?
    };
    cell(x.clone(), tail)
}

#[cfg(test)]
fn test_cons(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [x, rest] => Value::cons(
            core::mem::replace(x, Value::Nil),
            core::mem::replace(rest, Value::Nil),
        ),
        _ => Err(arity_err("plisp.lazy/test-cons", args.len())),
    }
}

#[cfg(test)]
mod tests {
    use crate::{Env, Error, print, read};
    use alloc::string::String;

    fn run(env: &Env, src: &str) -> core::result::Result<String, Error> {
        crate::mem::rearm();
        Ok(print(&crate::eval(&read(src)?, env)?))
    }

    #[test]
    fn producers_check_their_arity() {
        let env = Env::new();
        // One argument is the transducer arity (CORE-7 B7), so no arity error there.
        for (form, name) in [
            ("(map)", "map"),
            ("(filter)", "filter"),
            ("(take)", "take"),
            ("(drop 1 2 3)", "drop"),
            ("(take-while)", "take-while"),
            ("(drop-while)", "drop-while"),
            ("(iterate inc)", "iterate"),
            ("(repeat)", "repeat"),
            ("(range 1 2 3 4)", "range"),
        ] {
            let e = run(&env, form).unwrap_err();
            assert!(
                matches!(&e, Error::Eval(m) if m.contains(name)),
                "{form}: {e:?}"
            );
        }
    }

    #[test]
    fn building_a_producer_realises_nothing_and_a_failed_step_retries() {
        let env = Env::new();
        run(&env, "(def c (atom 0))").unwrap();
        run(&env, "(def boom (atom true))").unwrap();
        run(
            &env,
            "(def f (filter (fn [x] (swap! c inc) (if (= x 3) @boom true)) (range 10)))",
        )
        .unwrap();
        run(&env, "(def m (map inc (filter inc (iterate inc 0))))").unwrap();
        assert_eq!(run(&env, "@c").as_deref(), Ok("0"));
        // `@boom` is truthy, so every item is kept: no failure yet.
        assert_eq!(run(&env, "(take 2 f)").as_deref(), Ok("(0 1)"));
        run(&env, "(reset! boom nil)").unwrap();
        run(
            &env,
            "(def d (drop-while (fn [x] (if (= x 2) (/ 1 0) true)) (range 5)))",
        )
        .unwrap();
        assert_eq!(run(&env, "d").unwrap_err().kind(), "eval");
        // The skipping step put its cursor back: the same error again, not a truncated seq.
        assert_eq!(run(&env, "d").unwrap_err().kind(), "eval");
        run(
            &env,
            "(def g (drop 2 (filter (fn [x] (if @boom true (/ 1 0))) (range 5))))",
        )
        .unwrap();
        assert_eq!(run(&env, "g").unwrap_err().kind(), "eval");
        run(&env, "(reset! boom true)").unwrap();
        assert_eq!(run(&env, "g").as_deref(), Ok("(2 3 4)"));
    }

    #[test]
    fn range_edges() {
        let env = Env::new();
        assert_eq!(
            run(&env, "(range 9223372036854775805 9223372036854775807)").as_deref(),
            Ok("(9223372036854775805 9223372036854775806)")
        );
        assert_eq!(
            run(&env, "(take 2 (range 9223372036854775806))").as_deref(),
            Ok("(0 1)")
        );
        assert_eq!(run(&env, "(range \"a\")").unwrap_err().kind(), "eval");
    }
}
