//! Fused `reduce` over a `range` / `map` / `filter` pipeline (WS-RT VM Phase 4, lane B).
//!
//! `(reduce + (map f (filter p (range n))))` builds three lazy cells and, per 32 items, three
//! chunk vectors. When nothing else can see those intermediate seqs, the walk can skip them: it
//! runs the stages over one 32-item batch at a time in two reused buffers.
//!
//! **What stays the same (the rule this file is built on).**
//!
//! 1. *Order of calls.* The batch is Clojure's chunk (CADR-0175): `map` runs `f` over a whole
//!    chunk before anything downstream sees it, and `filter` tests a whole chunk. A fused batch
//!    does the same, in the same order: all `p` calls of a batch, then all `f` calls of what it
//!    kept, then the reducing calls. Errors, `reduced` and the empty and one-item `reduce` rules
//!    are the same too.
//! 2. *Step count.* The pipeline counts the same `eval::tick`s as the lazy walk: one for each
//!    cell the walk would force, one for each loop pass of a `filter`, two for each item a stage
//!    handles, one for each item `reduce` takes, and one for the end of the walk. That keeps the
//!    fuel and preemption points of the VM box (Gate D) where they were. `tests/fuse_reduce.rs`
//!    checks it on many shapes.
//!
//! **When it applies.** Only to a pipeline that nobody else holds and whose source is a finite
//! `range` with a non-zero step: every `Rc` count of every lazy cell (and of a `filter` box) is 1,
//! so no one can read a cell later and see that it was not cached. A cell that is shared (a
//! `def`, a `let` local that is read again, a second reference) stops the fusion: the whole call
//! then takes the normal walk, which caches. Any other source (a vector, `take`, an endless
//! `range`, `map` over several collections) takes the normal walk too, so its step count and
//! chunking rules need no copy here.
use super::lazy::{N_FILTER, N_MAP, N_RANGE, call1, range_done, truthy};
use crate::eval::Cx;
use crate::value::{CHUNK, Gc, LazyState};
use crate::{Error, Result, Value, mem};
use alloc::vec::Vec;

/// Most stages one fused pipeline has; a longer one takes the normal walk.
const MAX_STAGES: usize = 16;

enum Kind {
    Map(Value),
    Filter(Value),
}

/// A stage, with what the end-of-walk step count needs from the last batch it saw.
struct Stage {
    kind: Kind,
    /// The last batch this stage received ended its seq (the seq after it is `nil`).
    ended: bool,
    /// `filter`: how many items the last batch kept.
    kept: usize,
}

/// What `look` found at the head of a value.
enum Peeled {
    Map(Value, Value),
    Filter(Value, Value),
    Range(i64, i64, i64),
}

/// Is `v` an unshared lazy cell over a pending `map`, `filter` or `range` row, with every cell
/// below it unshared too, down to a finite `range`? Reads only: it clones nothing, so the counts
/// it checks are the real ones.
fn probe(v: &Value, left: usize) -> bool {
    let Value::Lazy(l) = v else {
        return false;
    };
    if Gc::strong_count(l) != 1 || Gc::weak_count(l) != 0 {
        return false;
    }
    let Ok(cell) = l.cell.try_borrow() else {
        return false;
    };
    let LazyState::Pending {
        f: Value::Builtin(name),
        args,
    } = &*cell
    else {
        return false;
    };
    if Gc::strong_count(args) != 1 {
        return false;
    }
    match (*name, &args[..]) {
        (n, [_, inner]) if n == N_MAP => left > 0 && probe(inner, left - 1),
        (n, [_, Value::Atom(b)]) if n == N_FILTER && Gc::strong_count(b) == 1 => {
            left > 0 && b.try_borrow().is_ok_and(|inner| probe(&inner, left - 1))
        }
        (n, [Value::Int(cur), Value::Int(end), Value::Int(step)]) if n == N_RANGE => {
            *step != 0 && !range_done(*cur, Some(*end), *step)
        }
        _ => false,
    }
}

/// The parts of the cell at the head of `v`: cloned handles. `probe` said it is fusable.
fn look(v: &Value) -> Option<Peeled> {
    let Value::Lazy(l) = v else {
        return None;
    };
    let cell = l.cell.try_borrow().ok()?;
    let LazyState::Pending {
        f: Value::Builtin(name),
        args,
    } = &*cell
    else {
        return None;
    };
    match (*name, &args[..]) {
        (n, [f, inner]) if n == N_MAP => Some(Peeled::Map(f.clone(), inner.clone())),
        (n, [p, Value::Atom(b)]) if n == N_FILTER => {
            Some(Peeled::Filter(p.clone(), b.try_borrow().ok()?.clone()))
        }
        (n, [Value::Int(cur), Value::Int(end), Value::Int(step)]) if n == N_RANGE => {
            Some(Peeled::Range(*cur, *end, *step))
        }
        _ => None,
    }
}

/// `(reduce f init coll)` fused, or `None` (nothing taken, nothing run) when `coll` is not a
/// fusable pipeline. `init` is `None` for the two-argument form.
pub(super) fn reduce(
    cx: &mut Cx<'_>,
    f: &Value,
    init: &mut Option<Value>,
    coll: &mut Value,
) -> Result<Option<Value>> {
    if !probe(coll, MAX_STAGES) {
        return Ok(None);
    }
    let mut cur = core::mem::replace(coll, Value::Nil);
    let mut stages: Vec<Stage> = mem::with_capacity(MAX_STAGES)?;
    let (at, end, step) = loop {
        // `look` clones the parts; the old `cur` drops at the assignment, so the inner value is
        // unshared again for the next pass.
        match look(&cur).ok_or_else(lost)? {
            Peeled::Map(g, inner) => {
                stages.push(Stage {
                    kind: Kind::Map(g),
                    ended: false,
                    kept: 0,
                });
                cur = inner;
            }
            Peeled::Filter(p, inner) => {
                stages.push(Stage {
                    kind: Kind::Filter(p),
                    ended: false,
                    kept: 0,
                });
                cur = inner;
            }
            Peeled::Range(start, end, step) => break (start, end, step),
        }
    };
    drop(cur);
    stages.reverse();
    run(cx, f, init.take(), &mut stages, at, end, step).map(Some)
}

/// Cannot happen: `probe` checked the same cells a moment ago.
fn lost() -> Error {
    Error::Eval("fused reduce: the pipeline changed under it".into())
}

fn run(
    cx: &mut Cx<'_>,
    f: &Value,
    mut acc: Option<Value>,
    stages: &mut [Stage],
    mut at: i64,
    end: i64,
    step: i64,
) -> Result<Value> {
    let mut a: Vec<Value> = mem::with_capacity(CHUNK)?;
    let mut b: Vec<Value> = mem::with_capacity(CHUNK)?;
    let mut live = true;
    while live {
        // The range cell is forced: one step.
        cx.step()?;
        // One chunk, as `range_step`: at most CHUNK values, stopping at the end or the edge of i64.
        let mut c = at;
        loop {
            a.push(Value::Int(c));
            match c
                .checked_add(step)
                .filter(|n| !range_done(*n, Some(end), step))
            {
                Some(n) if a.len() < CHUNK => c = n,
                Some(n) => {
                    at = n;
                    break;
                }
                None => {
                    live = false;
                    break;
                }
            }
        }
        let ended = !live;
        for st in stages.iter_mut() {
            b.clear();
            st.ended = ended;
            match &st.kind {
                Kind::Map(g) => {
                    // The map cell is forced: one step; then two for each item.
                    cx.step()?;
                    for x in a.drain(..) {
                        cx.step()?;
                        b.push(call1(cx, g, x)?);
                    }
                }
                Kind::Filter(p) => {
                    // One pass of the filter loop; two for each item; one more to force the
                    // cell that gives a non-empty result.
                    cx.step()?;
                    for x in a.drain(..) {
                        cx.step()?;
                        if truthy(&call1(cx, p, x.clone())?) {
                            b.push(x);
                        }
                    }
                    st.kept = b.len();
                    if !b.is_empty() {
                        cx.step()?;
                    }
                }
            }
            core::mem::swap(&mut a, &mut b);
            if a.is_empty() {
                // A filter kept nothing: the stages after it see no batch.
                break;
            }
        }
        for item in a.drain(..) {
            // The walk takes the item.
            cx.step()?;
            acc = Some(match acc.take() {
                None => item,
                Some(v) => {
                    let mut call = [v, item];
                    let r = cx.call(f, &mut call)?;
                    if let Some(inner) = super::types::unreduce(&r) {
                        return Ok(inner);
                    }
                    r
                }
            });
        }
    }
    // The end of the walk: the cells the lazy walk would still force to learn it is over, and
    // the step that finds the end.
    for st in stages.iter() {
        let more = match st.kind {
            Kind::Map(_) => usize::from(!st.ended),
            Kind::Filter(_) => 2 * usize::from(st.kept == 0 || !st.ended),
        };
        for _ in 0..more {
            cx.step()?;
        }
    }
    cx.step()?;
    match acc {
        Some(v) => Ok(v),
        None => cx.call(f, &mut []),
    }
}
