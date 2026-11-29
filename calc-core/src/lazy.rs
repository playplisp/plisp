//! Realising lazy seqs (CONTRACTS §17.1, §17.6, S-006). Lane J4, task CLJ1-T8. A store into the
//! cell follows the §18 order: compute, clone, check `mem::low()`, store, then allocate nothing.
//!
//! **The `force` invariant (CLJ1-T1 for CLJ1-T8; `docs/design/gc-memo.md` §5 item 6, CADR-0034).**
//!
//! 1. `Pending → Running` **moves** `f` and `args` out of the cell
//!    (`core::mem::replace(&mut *cell, LazyState::Running)`). Never clone them, and never call
//!    `f` while the cell is still borrowed: `f` may read this same seq.
//! 2. A realised cell (`Empty`, `Cons`, `At`) keeps **no reference to its inputs**: `f` and
//!    `args` drop when the realisation succeeds. This is what keeps the `fib` frontier cycle at
//!    about three cells per redefinition instead of the whole realised prefix (gc-memo §1.2).
//! 3. A failure (an eval error, `OutOfMemory`, a cancel) **moves `f` and `args` back**
//!    (`Running → Pending`) with no allocation, so the error path stays allocation-free (§18.4)
//!    and a later `force` can try again.
//! 4. Meeting `Running` is the eval error below; it never re-enters `f`.
//! 5. **Keep `args` short**: the seq function's own arguments (a handful), never one item per
//!    element of the input. Dropping a `Pending` cell rescans its `args` (O(k²) in their number,
//!    `value.rs` `lazy_take`); put many values in one vector argument instead.
//!
//! Dropping a cell in any state is flat and allocation-free (`value.rs`, `dismantle`).
//!
//! **Chains (CLJ1-T8).** A thunk may return another lazy seq, whose thunk returns another, and
//! so on (a user `filter` that skips 10,000 items). `force` realises such a chain in a loop, never
//! by recursion, in constant heap. The first inner cell whose thunk returns a lazy seq becomes
//! the chain's **anchor**: it stays `Running` (its inputs dropped) until the chain ends. Every
//! later inner cell, once its thunk has run, **forwards to the anchor**
//! (`At { coll: <anchor>, at: 0 }`, a realised state that holds no input, rule 2). At the end the
//! anchor, the last inner cell and the forced cell all get the final state. So a cell that
//! something still holds is at most **one hop** from a realised state, at any chain length
//! (`seq::uncons`, the printer and `equiv` follow one `At` hop easily; they all stop at
//! `value::MAX_HOPS`). The forwarders that nothing holds are freed as the loop moves on.
//!
//! If the chain fails, the failing cell gets its inputs back (rule 3) and the anchor forwards to
//! it, so forcing any cell of the chain later realises the rest from there. When such a later
//! chain first follows forwarders before it runs a thunk, those forwarders are re-pointed at its
//! end (`collapse`): at the final state on success, at the failing cell on failure. So failed
//! retries never stack hops in front of the result (CLJ1-CF1 part 3).
//!
//! **Arguments.** `cx.call` needs a mutable slice and `args` is shared (`Gc<[Value]>`), so the
//! call gets a copy of the argument *handles* (reference-count increments, no allocation for up to
//! `INLINE_ARGS` arguments). `args` itself stays moved out of the cell, held here for rule 3.
use crate::eval::Cx;
use crate::value::{Gc, LazySeq, LazyState, MAX_HOPS};
use crate::{Error, Result, Value, mem, seq};
use alloc::string::ToString;

/// Arguments up to this many are copied into a buffer on the stack for the call; more go into a
/// `mem`-checked `Vec` (rule 5 says they are few).
const INLINE_ARGS: usize = 4;

/// Realise `ls` once (`Pending → Running → Empty | Cons | At`) and cache the result. Meeting
/// `Running` is eval error `lazy seq realised inside its own realisation`. On any error the cell
/// is `Pending` again, with the same `f` and `args` (moved back), and the error propagates.
pub fn force(cx: &mut Cx<'_>, ls: &LazySeq) -> Result<()> {
    let Some((f, args)) = take_pending(ls)? else {
        return Ok(());
    };
    match realise(cx, &f, &args) {
        // The §18 store: the state is computed (and its values cloned) already.
        Ok(state) if !mem::low() => {
            set(ls, state)?;
            // Rule 2: the inputs drop now (flat, allocation-free drops).
            drop(f);
            drop(args);
            Ok(())
        }
        Ok(state) => {
            drop(state);
            put_back(ls, f, args);
            Err(Error::OutOfMemory)
        }
        Err(e) => {
            put_back(ls, f, args);
            Err(e)
        }
    }
}

/// The eval error for meeting a cell that is being realised.
pub(crate) fn running() -> Error {
    Error::Eval("lazy seq realised inside its own realisation".to_string())
}

/// `Pending → Running`, moving `f` and `args` out (rule 1). `None` when the cell is realised
/// already; the `running` error when it is being realised (rule 4).
fn take_pending(ls: &LazySeq) -> Result<Option<(Value, Gc<[Value]>)>> {
    let Ok(mut cell) = ls.cell.try_borrow_mut() else {
        return Err(running());
    };
    match &*cell {
        LazyState::Pending { .. } => {}
        LazyState::Running => return Err(running()),
        LazyState::Empty | LazyState::Cons { .. } | LazyState::At { .. } => return Ok(None),
    }
    match core::mem::replace(&mut *cell, LazyState::Running) {
        LazyState::Pending { f, args } => Ok(Some((f, args))),
        // Checked just above, under the same borrow.
        _ => Err(running()),
    }
}

/// `Running → Pending` with the inputs moved back (rule 3). Allocates nothing. It runs on an
/// error path that already returns an error, so a refused store (see `set`) adds none.
fn put_back(ls: &LazySeq, f: Value, args: Gc<[Value]>) {
    let _refused = set(ls, LazyState::Pending { f, args });
}

/// Store `state` into a cell that this module holds `Running`. Nothing else borrows it then
/// (every borrow elsewhere is a short read with no call inside). If one did, the store cannot
/// happen: that is a bug, so debug builds stop, and release builds return the `running` error
/// (never a panic); the cell stays `Running`, so its readers see that error too.
fn set(ls: &LazySeq, state: LazyState) -> Result<()> {
    match ls.cell.try_borrow_mut() {
        Ok(mut cell) => {
            *cell = state;
            Ok(())
        }
        Err(_) => {
            debug_assert!(
                false,
                "a lazy cell was borrowed while it was being realised"
            );
            Err(running())
        }
    }
}

/// `set` on a cell held as a `Value::Lazy`; anything else is left alone.
fn set_value(v: &Value, state: LazyState) -> Result<()> {
    match v {
        Value::Lazy(l) => set(l, state),
        _ => Ok(()),
    }
}

/// True when `a` and `b` are the same lazy cell.
fn same_cell(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Lazy(x), Value::Lazy(y)) => core::ptr::eq::<LazySeq>(&**x, &**y),
        _ => false,
    }
}

/// Call `f` with `args`, then settle the result into a realised state (the chain loop).
fn realise(cx: &mut Cx<'_>, f: &Value, args: &Gc<[Value]>) -> Result<LazyState> {
    let r = call(cx, f, args)?;
    settle(cx, r)
}

/// `f` called with a copy of the handles in `args` (see the module comment, "Arguments"). The
/// call runs `COST_FORCE` units deeper than `cx` (CLJ1-CF1 part 2): the frames of the force path
/// above it (`seq`/`uncons` or the `realize` walk, `force`, this `call`) are not `eval_in`
/// frames, so without the charge a recursive realisation (a thunk that realises the next seq
/// inside itself) would reach the device's stack guard before the depth budget.
#[inline(never)]
fn call(cx: &mut Cx<'_>, f: &Value, args: &Gc<[Value]>) -> Result<Value> {
    let mut cx = cx.deeper(crate::eval::COST_FORCE)?;
    let n = args.len();
    if n <= INLINE_ARGS {
        let mut buf: [Value; INLINE_ARGS] = [const { Value::Nil }; INLINE_ARGS];
        for (b, a) in buf.iter_mut().zip(args.iter()) {
            *b = a.clone();
        }
        cx.call(f, &mut buf[..n])
    } else {
        let mut v = mem::with_capacity(n)?;
        v.extend(args.iter().cloned());
        cx.call(f, &mut v)
    }
}

/// The realised state of the seq of `r` (`seq` of the thunk's result, §17.6). A lazy `r` is
/// followed, and realised if it is `Pending`, in a loop (module comment, "Chains"). On success
/// the chain's anchor gets the final state too; on a failure it forwards to the cell where the
/// chain stopped (which has its inputs back), and the error propagates.
fn settle(cx: &mut Cx<'_>, r: Value) -> Result<LazyState> {
    let mut cur = r;
    let mut anchor: Option<Value> = None;
    let mut entry: Option<Value> = None;
    let res = chain(cx, &mut cur, &mut anchor, &mut entry);
    match res {
        Ok(st) => {
            if let Some(a) = &anchor {
                set_value(a, clone_state(&st))?;
            }
            if let Some(en) = entry {
                collapse(en, None, || clone_state(&st));
            }
            Ok(st)
        }
        Err(e) => {
            // `cur` is the lazy cell the chain stopped at. If that is the anchor itself (a
            // thunk returned an earlier link), the anchor has no inputs to go back to: it stays
            // `Running`, and its readers get the `running` error.
            let at_anchor = anchor.as_ref().is_some_and(|a| same_cell(a, &cur));
            if matches!(cur, Value::Lazy(_)) && !at_anchor {
                if let Some(a) = &anchor {
                    let _refused = set_value(
                        a,
                        LazyState::At {
                            coll: cur.clone(),
                            at: 0,
                        },
                    );
                }
                if let Some(en) = entry {
                    collapse(en, Some(&cur), || LazyState::At {
                        coll: cur.clone(),
                        at: 0,
                    });
                }
            }
            Err(e)
        }
    }
}

/// Re-point the forwarders that `chain` followed before it ran a thunk (CLJ1-CF1 part 3). The
/// path starts at `entry`, the first forwarder `chain` met, and goes through `At` hops to the
/// cell where the chain ran on (an anchor of an earlier, failed chain, or a cell given its inputs
/// back). Each forwarder on it gets `make()`: the final state on success, a forward to the
/// failing cell `stop` on failure. Without this, every failed retry whose chain got one link
/// further added one hop in front of the result (`s` → `c1` → `c2` → …), and after 64 retries
/// the readers stopped at their hop cap. With it, a held cell is again at most one hop away.
///
/// Stores only handle clones (no allocation), into cells that nothing borrows (they are realised
/// forwarders); a cell that is busy, or not a forwarder, ends the walk. Bounded by `MAX_HOPS`.
fn collapse(entry: Value, stop: Option<&Value>, make: impl Fn() -> LazyState) {
    let mut cell = entry;
    for _ in 0..=MAX_HOPS {
        if stop.is_some_and(|s| same_cell(s, &cell)) {
            return;
        }
        let Value::Lazy(l) = &cell else {
            return;
        };
        let next = {
            let Ok(mut c) = l.cell.try_borrow_mut() else {
                return;
            };
            let next = match &*c {
                LazyState::At {
                    coll: next @ Value::Lazy(_),
                    ..
                } => next.clone(),
                _ => return,
            };
            // The old state's handle drops here; `next` still holds that cell.
            *c = make();
            next
        };
        cell = next;
    }
}

/// What `chain` found in a cell it read.
enum Read {
    /// A realised state: the end of the chain.
    Done(LazyState),
    /// A forwarder: follow it.
    Follow(Value),
    /// Not realised: run its thunk.
    Pending,
}

fn read(inner: &LazySeq) -> Result<Read> {
    let Ok(cell) = inner.cell.try_borrow() else {
        return Err(running());
    };
    Ok(match &*cell {
        LazyState::Running => return Err(running()),
        LazyState::Pending { .. } => Read::Pending,
        LazyState::At {
            coll: coll @ Value::Lazy(_),
            ..
        } => Read::Follow(coll.clone()),
        st => Read::Done(clone_state(st)),
    })
}

/// The loop behind `settle`. `cur` is the value being settled; when it returns an error, `cur`
/// is the lazy cell where it stopped. `anchor` is set when the first inner cell's thunk returns
/// another lazy seq. `entry` is set to the first forwarder followed (`collapse`).
fn chain(
    cx: &mut Cx<'_>,
    cur: &mut Value,
    anchor: &mut Option<Value>,
    entry: &mut Option<Value>,
) -> Result<LazyState> {
    // Forwarding hops followed since the last thunk call. Forwarders point at the anchor (one
    // hop) or, after a failure, at the cell that failed; the bound is the readers' one cap
    // (`MAX_HOPS`).
    let mut hops = 0;
    loop {
        let inner = match &*cur {
            Value::Lazy(inner) => inner.clone(),
            // Only the thunk's own result can be a non-lazy value here.
            _ => return state_of(core::mem::replace(cur, Value::Nil)),
        };
        match read(&inner)? {
            Read::Done(st) => return Ok(st),
            Read::Follow(next) => {
                hops += 1;
                if hops > MAX_HOPS {
                    return Err(Error::StackOverflow);
                }
                if entry.is_none() {
                    *entry = Some(cur.clone());
                }
                *cur = next;
                continue;
            }
            Read::Pending => {}
        }
        hops = 0;
        let Some((f, args)) = take_pending(&inner)? else {
            // Realised between the read and the take: cannot happen (no call in between); read
            // it again.
            continue;
        };
        let got = match call(cx, &f, &args) {
            Ok(v) => v,
            Err(e) => {
                put_back(&inner, f, args);
                return Err(e);
            }
        };
        // The §18 store order: what is stored is a handle clone or `got` itself; check the flag;
        // store; then only drops.
        match got {
            Value::Lazy(_) => {
                if mem::low() {
                    put_back(&inner, f, args);
                    return Err(Error::OutOfMemory);
                }
                match anchor {
                    // The first link stays `Running` as the anchor.
                    None => *anchor = Some(cur.clone()),
                    Some(a) => {
                        let fwd = LazyState::At {
                            coll: a.clone(),
                            at: 0,
                        };
                        if let Err(e) = set(&inner, fwd) {
                            put_back(&inner, f, args);
                            return Err(e);
                        }
                    }
                }
                drop(f);
                drop(args);
                *cur = got;
            }
            // The end of the chain: this cell gets the final state (`settle` gives it to the
            // anchor, `force` to the forced cell).
            other => {
                let st = match state_of(other) {
                    Ok(st) => st,
                    Err(e) => {
                        put_back(&inner, f, args);
                        return Err(e);
                    }
                };
                if mem::low() {
                    put_back(&inner, f, args);
                    return Err(Error::OutOfMemory);
                }
                if let Err(e) = set(&inner, clone_state(&st)) {
                    put_back(&inner, f, args);
                    return Err(e);
                }
                drop(f);
                drop(args);
                return Ok(st);
            }
        }
    }
}

/// The realised state for a value that is not a lazy seq: `Empty` for `nil` and an empty
/// collection, an `At` cursor at 0 otherwise. Not seqable → `Don't know how to create ISeq from`.
fn state_of(v: Value) -> Result<LazyState> {
    let empty = match &v {
        Value::Nil => true,
        Value::List(s) | Value::Vector(s) => s.items().is_empty(),
        Value::Map(m) => m.entries().is_empty(),
        Value::Set(s) => s.items().is_empty(),
        Value::Str(s) => s.is_empty(),
        // A step's chunk (CADR-0175), never empty.
        Value::Obj(_) if v.as_chunk().is_some() => false,
        _ => return Err(seq::not_seqable(&v)),
    };
    Ok(if empty {
        LazyState::Empty
    } else {
        LazyState::At { coll: v, at: 0 }
    })
}

/// A realised state's handles, cloned (reference counts only; no allocation).
fn clone_state(st: &LazyState) -> LazyState {
    match st {
        LazyState::Cons { first, rest } => LazyState::Cons {
            first: first.clone(),
            rest: rest.clone(),
        },
        LazyState::At { coll, at } => LazyState::At {
            coll: coll.clone(),
            at: *at,
        },
        // `settle` hands back only realised states.
        LazyState::Empty | LazyState::Pending { .. } | LazyState::Running => LazyState::Empty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Env, print, read};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    fn run(env: &Env, src: &str) -> core::result::Result<String, Error> {
        crate::mem::rearm();
        Ok(print(&crate::eval(&read(src)?, env)?))
    }

    /// The value of the var `name`.
    fn root(env: &Env, name: &str) -> Value {
        env.var(name).unwrap().root.borrow().clone().unwrap()
    }

    fn state(v: &Value) -> &'static str {
        let Value::Lazy(l) = v else {
            return "not lazy";
        };
        match &*l.cell.borrow() {
            LazyState::Pending { .. } => "pending",
            LazyState::Running => "running",
            LazyState::Empty => "empty",
            LazyState::Cons { .. } => "cons",
            LazyState::At { .. } => "at",
        }
    }

    #[test]
    fn force_realises_once_and_drops_its_inputs() {
        let env = Env::new();
        run(&env, "(def c (atom 0))").unwrap();
        run(&env, "(def s (lazy-seq (swap! c inc) [1 2]))").unwrap();
        let s = root(&env, "s");
        assert_eq!(state(&s), "pending");
        let Value::Lazy(l) = &s else { unreachable!() };
        force(&mut Cx::new(&env), l).unwrap();
        assert_eq!(state(&s), "at");
        force(&mut Cx::new(&env), l).unwrap();
        assert_eq!(run(&env, "s").as_deref(), Ok("(1 2)"));
        assert_eq!(run(&env, "@c").as_deref(), Ok("1"));
    }

    #[test]
    fn a_failing_thunk_moves_its_inputs_back_and_retries() {
        let env = Env::new();
        run(&env, "(def c (atom 0))").unwrap();
        run(&env, "(def bad (lazy-seq (swap! c inc) (/ 1 0)))").unwrap();
        assert_eq!(run(&env, "bad").unwrap_err().kind(), "eval");
        let bad = root(&env, "bad");
        assert_eq!(state(&bad), "pending");
        // Clojure retries the thunk (CONTRACTS §17.1); bb does not (a divergence of bb's).
        assert_eq!(run(&env, "bad").unwrap_err().kind(), "eval");
        assert_eq!(run(&env, "@c").as_deref(), Ok("2"));
        // A result that is not seqable fails the same way, and stays pending.
        run(&env, "(def one (lazy-seq 1))").unwrap();
        assert_eq!(
            run(&env, "one").unwrap_err(),
            Error::Eval("Don't know how to create ISeq from: java.lang.Long".into())
        );
        let one = root(&env, "one");
        assert_eq!(state(&one), "pending");
    }

    #[test]
    fn meeting_running_is_the_eval_error() {
        let env = Env::new();
        // The thunk realises its own seq (Clojure prints `()` here: a divergence).
        run(&env, "(def a (lazy-seq a))").unwrap();
        assert_eq!(run(&env, "a").unwrap_err(), running());
        let a = root(&env, "a");
        assert_eq!(state(&a), "pending");
        run(&env, "(def b (lazy-seq (seq b)))").unwrap();
        assert_eq!(run(&env, "b").unwrap_err(), running());
        // The env still works.
        assert_eq!(run(&env, "(lazy-seq [1])").as_deref(), Ok("(1)"));
    }

    #[test]
    fn a_chain_of_lazy_seqs_realises_in_a_loop() {
        // 100,000 nested thunks on a 2 MB thread: recursion would overflow it.
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(|| {
                let env = Env::new();
                run(
                    &env,
                    "(defn deep [n] (lazy-seq (if (zero? n) [n] (deep (dec n)))))",
                )
                .unwrap();
                assert_eq!(run(&env, "(deep 100000)").as_deref(), Ok("(0)"));
                // An inner cell that something still holds forwards to its successor.
                run(&env, "(def d (deep 2))").unwrap();
                assert_eq!(run(&env, "(seq d)").as_deref(), Ok("(0)"));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// Review fix (B1 BLOCKER): a cell of a chain that a var or an atom holds must read as the
    /// final seq, at any chain length (the readers stop at fixed hop counts: 64 and 128).
    #[test]
    fn held_cells_of_a_long_chain_are_one_hop_from_the_result() {
        let env = Env::new();
        run(&env, "(def mid (atom nil))").unwrap();
        run(
            &env,
            "(defn deep [n] (lazy-seq (if (zero? n) [n] \
             (if (= n 100) (reset! mid (deep (dec n))) (deep (dec n))))))",
        )
        .unwrap();
        for n in [200, 1000] {
            run(&env, &alloc::format!("(def e (deep {n}))")).unwrap();
            run(&env, "(def p (lazy-seq e))").unwrap();
            assert_eq!(run(&env, "p").as_deref(), Ok("(0)"), "n={n}");
            assert_eq!(run(&env, "e").as_deref(), Ok("(0)"), "n={n}");
            assert_eq!(run(&env, "(= e [0])").as_deref(), Ok("true"), "n={n}");
            assert_eq!(run(&env, "(= e p)").as_deref(), Ok("true"), "n={n}");
            assert_eq!(run(&env, "(seq e)").as_deref(), Ok("(0)"), "n={n}");
            // A cell from the middle of the chain (held by the atom): one hop to the anchor.
            let mid = run(&env, "@mid").unwrap();
            assert_eq!(mid, "(0)", "n={n}");
            assert_eq!(run(&env, "(= @mid [0])").as_deref(), Ok("true"), "n={n}");
            let Value::Atom(a) = root(&env, "mid") else {
                panic!()
            };
            let held = a.borrow().clone();
            let Value::Lazy(l) = &held else { panic!() };
            match &*l.cell.borrow() {
                LazyState::At {
                    coll: Value::Lazy(to),
                    ..
                } => {
                    assert!(
                        !matches!(
                            &*to.cell.borrow(),
                            LazyState::At {
                                coll: Value::Lazy(_),
                                ..
                            }
                        ),
                        "n={n}: two hops"
                    );
                }
                _ => {}
            }
        }
        // Forcing the chain from its head directly (no outer cell) works the same.
        run(&env, "(def h (deep 300))").unwrap();
        assert_eq!(run(&env, "(seq h)").as_deref(), Ok("(0)"));
        assert_eq!(run(&env, "@mid").as_deref(), Ok("(0)"));
    }

    /// A chain that fails past its anchor: the failing link gets its inputs back, the anchor
    /// forwards to it, and forcing again resumes there.
    #[test]
    fn a_failure_past_the_anchor_resumes_from_the_failing_link() {
        let env = Env::new();
        run(&env, "(def boom (atom true))").unwrap();
        run(
            &env,
            "(defn deep [n] (lazy-seq (if (zero? n) (if @boom (/ 1 0) [0]) \
             (deep (dec n)))))",
        )
        .unwrap();
        run(&env, "(def e (deep 50))").unwrap();
        run(&env, "(def p (lazy-seq e))").unwrap();
        assert_eq!(run(&env, "p").unwrap_err().kind(), "eval");
        assert_eq!(state(&root(&env, "p")), "pending");
        assert_eq!(state(&root(&env, "e")), "at");
        run(&env, "(reset! boom false)").unwrap();
        assert_eq!(run(&env, "e").as_deref(), Ok("(0)"));
        assert_eq!(run(&env, "p").as_deref(), Ok("(0)"));
    }

    /// KNOWN ISSUE (B1 re-review, recorded in the hand-over): a cyclic chain that fails at its
    /// anchor leaves the anchor `Running` for good, because its inputs dropped when it became
    /// the anchor (keeping them would hold a skipping filter's input for the whole chain).
    /// §17.1 wants it `Pending` again. This test pins the current behaviour.
    #[test]
    fn known_issue_a_failure_at_the_anchor_leaves_it_running() {
        let env = Env::new();
        run(&env, "(def a (lazy-seq b))").unwrap();
        run(&env, "(def b (lazy-seq c))").unwrap();
        run(&env, "(def c (lazy-seq b))").unwrap();
        assert_eq!(run(&env, "a").unwrap_err(), running());
        assert_eq!(state(&root(&env, "a")), "pending");
        assert_eq!(state(&root(&env, "b")), "running");
        run(&env, "(def c (lazy-seq [1]))").unwrap();
        assert_eq!(run(&env, "b").unwrap_err(), running());
    }

    /// CLJ1-CF1 part 3: each forcing of `p` gets one link further before it fails (link `k`
    /// fails while `@n` is `k - 1`). Before CF1 every failure left one more forwarding hop in
    /// front of the result (`s` → `c1` → `c2` → …), so after 65 failures `s` printed `(...` and
    /// `=` gave false. Now the hops collapse at each re-anchor: `s` is one hop from the result.
    #[test]
    fn failed_retries_add_no_forwarding_hops() {
        let env = Env::new();
        run(&env, "(def n (atom 0))").unwrap();
        run(
            &env,
            "(defn c [k] (lazy-seq (if (= k 66) [k] \
             (if (= k (inc @n)) (do (swap! n inc) (/ 1 0)) (c (inc k))))))",
        )
        .unwrap();
        run(&env, "(def s (c 0))").unwrap();
        run(&env, "(def p (lazy-seq s))").unwrap();
        for i in 0..65 {
            assert_eq!(run(&env, "p").unwrap_err().kind(), "eval", "retry {i}");
            assert!(hops(&root(&env, "s")) <= 1, "retry {i}");
        }
        assert_eq!(run(&env, "@n").as_deref(), Ok("65"));
        assert_eq!(run(&env, "p").as_deref(), Ok("(66)"));
        assert_eq!(run(&env, "s").as_deref(), Ok("(66)"));
        assert_eq!(run(&env, "(= s [66])").as_deref(), Ok("true"));
        assert_eq!(run(&env, "(= p s)").as_deref(), Ok("true"));
        assert_eq!(run(&env, "(seq s)").as_deref(), Ok("(66)"));
        assert!(hops(&root(&env, "s")) <= 1);
        // The same through `seq` on `s` directly (no outer cell).
        run(&env, "(reset! n 0)").unwrap();
        run(&env, "(def s (c 0))").unwrap();
        for _ in 0..65 {
            assert_eq!(run(&env, "(seq s)").unwrap_err().kind(), "eval");
        }
        assert_eq!(run(&env, "s").as_deref(), Ok("(66)"));
        assert_eq!(run(&env, "(= s [66])").as_deref(), Ok("true"));
    }

    /// Forwarding hops from `v` to a cell that is not a forwarder.
    fn hops(v: &Value) -> usize {
        let mut cur = v.clone();
        let mut n = 0;
        loop {
            let Value::Lazy(l) = cur.clone() else {
                return n;
            };
            let next = match &*l.cell.borrow() {
                LazyState::At {
                    coll: c @ Value::Lazy(_),
                    ..
                } => c.clone(),
                _ => return n,
            };
            n += 1;
            cur = next;
        }
    }

    /// CLJ1-CF1 part 2: a thunk that realises the next seq inside itself nests the force path once
    /// per item. The force path is charged (`COST_FORCE`), so the depth budget stops it with
    /// `StackOverflow` well before the real stack: the deepest nesting that fits is pinned here,
    /// so a change of the charge (or of the eval costs on this path) shows.
    #[test]
    fn a_nested_realisation_is_charged_to_the_depth_budget() {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                let env = Env::new();
                run(
                    &env,
                    "(defn d [n] (lazy-seq (if (zero? n) nil (cons n (seq (d (dec n)))))))",
                )
                .unwrap();
                assert_eq!(run(&env, "(first (d 20))").as_deref(), Ok("20"));
                assert_eq!(
                    run(&env, "(first (d 100000))").unwrap_err(),
                    Error::StackOverflow
                );
                let mut best = 0;
                for n in 1..200 {
                    if run(&env, &alloc::format!("(first (d {n}))")).is_err() {
                        break;
                    }
                    best = n;
                }
                assert_eq!(
                    best, NESTED_REALISATION_LIMIT,
                    "the nested-realisation limit moved"
                );
                assert_eq!(run(&env, "(first (d 3))").as_deref(), Ok("3"));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// Measured by `a_nested_realisation_is_charged_to_the_depth_budget` (CF1, 2026-11-20): 35
    /// levels at `COST_FORCE` 22. With no charge (before CF1) it was 77: about 171 KB of real
    /// thumbv8m stack, past the 128 KB guard; 35 levels are about 78 KB.
    const NESTED_REALISATION_LIMIT: usize = 35;

    /// CLJ1-CF1 part 4: one hop cap (`MAX_HOPS`) for every reader. A cell `k` forwarders in front
    /// of a vector is read by the printer, `first` and `=` alike, or by none of them.
    #[test]
    fn every_reader_stops_at_the_same_hop_cap() {
        let env = Env::new();
        let chain = |k: usize| {
            let mut v = Value::seq_at(
                Value::vector(alloc::vec![Value::Int(1), Value::Int(2)]).unwrap(),
                0,
            );
            for _ in 0..k {
                v = Value::seq_at(v, 0);
            }
            v
        };
        let two = || Value::vector(alloc::vec![Value::Int(1), Value::Int(2)]).unwrap();
        // Each reader's loop takes one turn per cell: `k` forwarders, the cursor, the vector.
        let fits = MAX_HOPS - 2;
        let v = chain(fits);
        assert_eq!(print(&v), "(1 2)");
        assert_eq!(seq::first(&mut Cx::new(&env), &v), Ok(Value::Int(1)));
        assert_eq!(seq::equiv(&mut Cx::new(&env), v.clone(), two()), Ok(true));
        assert!(v.equiv(&two()));
        let v = chain(fits + 1);
        assert_ne!(print(&v), "(1 2)");
        assert_eq!(
            seq::first(&mut Cx::new(&env), &v),
            Err(Error::StackOverflow)
        );
        assert_eq!(
            seq::equiv(&mut Cx::new(&env), v.clone(), two()),
            Err(Error::StackOverflow)
        );
        assert!(!v.equiv(&two()));
    }

    #[test]
    fn a_chain_failure_restores_the_failing_link() {
        let env = Env::new();
        run(&env, "(def c (atom 0))").unwrap();
        run(&env, "(def inner (lazy-seq (swap! c inc) (/ 1 0)))").unwrap();
        run(&env, "(def outer (lazy-seq inner))").unwrap();
        assert_eq!(run(&env, "outer").unwrap_err().kind(), "eval");
        let inner = root(&env, "inner");
        let outer = root(&env, "outer");
        assert_eq!((state(&outer), state(&inner)), ("pending", "pending"));
        assert_eq!(run(&env, "@c").as_deref(), Ok("1"));
        // A realised inner cell is copied, not re-run.
        run(&env, "(def i2 (lazy-seq (swap! c inc) [7]))").unwrap();
        run(&env, "(def o2 (lazy-seq i2))").unwrap();
        assert_eq!(run(&env, "i2").as_deref(), Ok("(7)"));
        assert_eq!(run(&env, "o2").as_deref(), Ok("(7)"));
        assert_eq!(run(&env, "@c").as_deref(), Ok("2"));
    }

    #[test]
    fn the_low_flag_refuses_the_store_and_keeps_the_cell_pending() {
        let env = Env::new();
        run(&env, "(def s (lazy-seq [1]))").unwrap();
        let s = root(&env, "s");
        let Value::Lazy(l) = &s else { unreachable!() };
        crate::mem::force_low(true);
        let r = force(&mut Cx::new(&env), l);
        crate::mem::force_low(false);
        assert_eq!(r, Err(Error::OutOfMemory));
        assert_eq!(state(&s), "pending");
        assert_eq!(run(&env, "s").as_deref(), Ok("(1)"));
    }

    #[test]
    fn many_args_are_passed_through_a_checked_vec() {
        let env = Env::new();
        let f = run(&env, "(def f (fn [a b c d e] [a b c d e]))");
        assert!(f.is_ok());
        let fv = root(&env, "f");
        let args: Vec<Value> = (1..=5).map(Value::Int).collect();
        let s = Value::lazy(fv, args);
        env.intern("s5", s);
        assert_eq!(run(&env, "s5").as_deref(), Ok("(1 2 3 4 5)"));
        let three = Value::lazy(Value::Builtin("+"), vec![Value::Int(1), Value::Int(2)]);
        env.intern("bad3", three);
        assert_eq!(run(&env, "bad3").unwrap_err().kind(), "eval");
    }
}
