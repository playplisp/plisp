//! Seq functions (CONTRACTS §17.7): `first` `rest` `next` `second` `last` `cons` `reduce` `apply`
//! `some` `every?` (CLJ1-T12); `mapv` `filterv` `reverse` `sort` `sort-by` `distinct` `frequencies`
//! `group-by` `partition` `keep` (T13). Lane J6.
//!
//! Every function walks its collection through the `seq` API only. A function that walks to the
//! end (or until a hit) moves the collection out of `args` into a `seq::Walk`, so realised cells
//! behind the walk are freed (§17.6, head retention). `Walk::next_item` counts one eval step per
//! item and `cx.call` counts one more per callback (§18.4), so cancel and low memory work inside
//! `reduce`, `apply`, `some` and `every?`. `some` and `every?` stop at the first hit and realise
//! nothing past it.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::{Result, Value, mem, seq};
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "first",
        f: first,
    },
    CoreFn {
        name: "rest",
        f: rest,
    },
    CoreFn {
        name: "next",
        f: next,
    },
    CoreFn {
        name: "second",
        f: second,
    },
    CoreFn {
        name: "last",
        f: last,
    },
    CoreFn {
        name: "cons",
        f: cons,
    },
    CoreFn {
        name: "reduce",
        f: reduce,
    },
    CoreFn {
        name: "apply",
        f: apply,
    },
    CoreFn {
        name: "some",
        f: some,
    },
    CoreFn {
        name: "every?",
        f: every,
    },
    // CLJ1-T13, and the compat memo's row 2 extras (`remove` `butlast` `mapcat` `not-empty`).
    CoreFn {
        name: "mapv",
        f: mapv,
    },
    CoreFn {
        name: "filterv",
        f: filterv,
    },
    CoreFn {
        name: "reverse",
        f: reverse,
    },
    CoreFn {
        name: "sort",
        f: sort,
    },
    CoreFn {
        name: "sort-by",
        f: sort_by,
    },
    CoreFn {
        name: "distinct",
        f: distinct,
    },
    CoreFn {
        name: "frequencies",
        f: frequencies,
    },
    CoreFn {
        name: "group-by",
        f: group_by,
    },
    CoreFn {
        name: "partition",
        f: partition,
    },
    CoreFn {
        name: "partition-all",
        f: partition_all,
    },
    CoreFn {
        name: "keep",
        f: keep,
    },
    CoreFn {
        name: "remove",
        f: remove,
    },
    CoreFn {
        name: "butlast",
        f: butlast,
    },
    CoreFn {
        name: "mapcat",
        f: mapcat,
    },
    CoreFn {
        name: "not-empty",
        f: not_empty,
    },
];

/// Clojure truthiness: everything but `nil` and `false`.
fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

fn take(v: &mut Value) -> Value {
    core::mem::replace(v, Value::Nil)
}

fn first(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [c] => seq::first(cx, c),
        _ => Err(arity_err("first", args.len())),
    }
}

fn rest(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [c] => seq::rest(cx, c),
        _ => Err(arity_err("rest", args.len())),
    }
}

fn next(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [c] => seq::next(cx, c),
        _ => Err(arity_err("next", args.len())),
    }
}

/// `(second coll)` = `(first (next coll))`, without keeping the cursor.
fn second(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [c] => {
            let n = seq::next(cx, c)?;
            seq::first(cx, &n)
        }
        _ => Err(arity_err("second", args.len())),
    }
}

/// `(last coll)`: walks the whole seq, holding only the item most recently seen.
fn last(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [c] => {
            let mut walk = seq::Walk::new(cx, take(c))?;
            let mut last = Value::Nil;
            while let Some(v) = walk.next_item(cx)? {
                last = v;
            }
            Ok(last)
        }
        _ => Err(arity_err("last", args.len())),
    }
}

/// `(cons x coll)`: a realised cell. `coll` must be seqable (`nil` is the empty seq).
fn cons(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [x, coll] => {
            if !seq::is_seqable(coll) {
                return Err(seq::not_seqable(coll));
            }
            Value::cons(take(x), take(coll))
        }
        _ => Err(arity_err("cons", args.len())),
    }
}

/// `(reduce f coll)` and `(reduce f init coll)`. With no `init`, an empty `coll` gives `(f)` and a
/// one-item `coll` gives that item without calling `f`. A `(reduced x)` result stops the walk and gives `x` (see `types.rs`). The
/// accumulator and the item are passed in a two-element array on the stack: nothing is allocated
/// per item beyond what `f` and the walk's own cell do.
fn reduce(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (f, init, coll) = match args {
        [f, coll] => (f, None, coll),
        [f, init, coll] => (f, Some(take(init)), coll),
        _ => return Err(arity_err("reduce", args.len())),
    };
    // A range/map/filter pipeline that nobody else holds runs without its intermediate seqs.
    let mut init = init;
    if let Some(v) = super::fuse::reduce(cx, f, &mut init, coll)? {
        return Ok(v);
    }
    let mut walk = seq::Walk::new(cx, take(coll))?;
    let mut acc = match init {
        Some(v) => v,
        None => match walk.next_item(cx)? {
            Some(v) => v,
            None => return cx.call(f, &mut []),
        },
    };
    while let Some(item) = walk.next_item(cx)? {
        let mut call = [acc, item];
        acc = cx.call(f, &mut call)?;
        if let Some(inner) = super::types::unreduce(&acc) {
            return Ok(inner);
        }
    }
    Ok(acc)
}

/// `(apply f args)`, `(apply f a b ... args)`: the last argument is walked into the argument
/// vector, which reserves through `mem` as it grows.
fn apply(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [f, middle @ .., tail] = args else {
        return Err(arity_err("apply", args.len()));
    };
    let mut call: Vec<Value> = Vec::new();
    mem::reserve_exact(&mut call, middle.len())?;
    for m in middle.iter_mut() {
        call.push(take(m));
    }
    let mut walk = seq::Walk::new(cx, take(tail))?;
    while let Some(v) = walk.next_item(cx)? {
        mem::reserve(&mut call, 1)?;
        call.push(v);
    }
    cx.call(f, &mut call)
}

/// `(some pred coll)`: the first truthy `(pred x)`, else `nil`.
fn some(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [f, coll] => {
            let mut walk = seq::Walk::new(cx, take(coll))?;
            while let Some(item) = walk.next_item(cx)? {
                let mut call = [item];
                let r = cx.call(f, &mut call)?;
                if truthy(&r) {
                    return Ok(r);
                }
            }
            Ok(Value::Nil)
        }
        _ => Err(arity_err("some", args.len())),
    }
}

/// `(every? pred coll)`: `false` at the first falsey `(pred x)`, else `true`.
fn every(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [f, coll] => {
            let mut walk = seq::Walk::new(cx, take(coll))?;
            while let Some(item) = walk.next_item(cx)? {
                let mut call = [item];
                if !truthy(&cx.call(f, &mut call)?) {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        }
        _ => Err(arity_err("every?", args.len())),
    }
}

#[cfg(test)]
mod tests {
    use crate::value::Gc;
    use crate::{Env, Error, mem, print};
    use core::cell::Cell;

    fn run(env: &Env, src: &str) -> core::result::Result<alloc::string::String, Error> {
        mem::rearm();
        Ok(print(&crate::eval(&crate::read(src)?, env)?))
    }

    const NAT: &str = "(defn nat [n] (lazy-seq (cons n (nat (inc n)))))";

    #[test]
    fn looping_consumers_poll_cancel_inside_an_infinite_seq() {
        for form in [
            "(reduce + (nat 0))",
            "(last (nat 0))",
            "(apply + (nat 0))",
            "(some (fn [x] false) (nat 0))",
            "(every? (fn [x] true) (nat 0))",
        ] {
            let env = Env::new();
            run(&env, NAT).unwrap();
            let polls = Gc::new(Cell::new(0u32));
            let p = polls.clone();
            env.set_hooks(
                Gc::new(move || {
                    p.set(p.get() + 1);
                    p.get() >= 3
                }),
                Gc::new(|| {}),
            );
            assert_eq!(
                run(&env, form),
                Err(Error::Eval("cancelled".into())),
                "{form}"
            );
            assert_eq!(polls.get(), 3, "{form}");
        }
    }

    #[test]
    fn some_realises_nothing_past_the_hit() {
        let env = Env::new();
        run(&env, "(def c (atom 0))").unwrap();
        run(
            &env,
            "(defn nat [n] (lazy-seq (swap! c inc) (cons n (nat (inc n)))))",
        )
        .unwrap();
        assert_eq!(
            run(&env, "(some (fn [x] (if (= x 4) :hit nil)) (nat 0))").as_deref(),
            Ok(":hit")
        );
        assert_eq!(run(&env, "@c").as_deref(), Ok("5"));
    }

    #[test]
    fn reduce_over_a_long_lazy_seq_keeps_the_heap_flat() {
        let env = Env::new();
        run(
            &env,
            "(defn upto [n m] (lazy-seq (if (= n m) nil (cons n (upto (inc n) m)))))",
        )
        .unwrap();
        assert_eq!(
            run(&env, "(reduce + (upto 0 20000))").as_deref(),
            Ok("199990000")
        );
    }

    #[test]
    fn arity_errors_name_the_function() {
        let env = Env::new();
        for (form, name) in [
            ("(rest)", "rest"),
            ("(next 1 2)", "next"),
            ("(second)", "second"),
            ("(last)", "last"),
            ("(cons 1)", "cons"),
            ("(reduce +)", "reduce"),
            ("(apply +)", "apply"),
            ("(some 1)", "some"),
            ("(every?)", "every?"),
        ] {
            assert_eq!(
                run(&env, form),
                Err(Error::Eval(alloc::format!(
                    "Wrong number of args ({}) passed to: {name}",
                    form.split_whitespace().count() - 1
                ))),
                "{form}"
            );
        }
    }
}

// ---- CLJ1-T13 and the compat extras -------------------------------------------------------------
//
// Most of these are a small Clojure source evaluated in a frame that binds their arguments
// (`src`), as `corelib/fns.rs` does: lazy ones build a self-recursive `fn*` that closes over
// nothing but its own arguments, so no lazy cell holds the head of the input. `sort` and
// `sort-by` are native: a merge sort through `cmp::compare_values` or the caller's comparator.

/// Evaluate the form in `text` in a frame that binds each `(name, value)` of `binds`.
fn src(cx: &mut Cx<'_>, text: &str, binds: &mut [(&str, Value)]) -> Result<Value> {
    use crate::value::{Frame, Gc, Locals, Name};
    let form = crate::reader::read(text)?;
    let names: usize = binds.iter().map(|(n, _)| n.len()).sum();
    mem::check(names + 64 * (binds.len() + 1))?;
    let mut b: Vec<(Name, Value)> = mem::with_capacity(binds.len())?;
    for (n, v) in binds.iter_mut() {
        b.push((Name::from(*n), take(v)));
    }
    let locals: Locals = Some(Gc::new(Frame::new(b, None)));
    cx.eval(&form, &locals)
}

/// `src` for a function of no captures, then call it with `args` (moved out).
fn call_src(cx: &mut Cx<'_>, text: &str, args: &mut [Value]) -> Result<Value> {
    let f = src(cx, text, &mut [])?;
    let mut owned: Vec<Value> = mem::with_capacity(args.len())?;
    owned.extend(args.iter_mut().map(take));
    cx.call(&f, &mut owned)
}

/// `(mapv f coll & colls)`: a vector of `(map f coll …)`.
fn mapv(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() < 2 {
        return Err(arity_err("mapv", args.len()));
    }
    call_src(cx, "(fn* [f & colls] (vec (apply map f colls)))", args)
}

/// `(filterv pred coll)`: a vector of `(filter pred coll)`.
fn filterv(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 2 {
        return Err(arity_err("filterv", args.len()));
    }
    call_src(cx, "(fn* [pred coll] (vec (filter pred coll)))", args)
}

/// `(reverse coll)`: a list of the items, last first (`()` for an empty or `nil` collection).
fn reverse(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("reverse", args.len()));
    }
    // Not `(reduce conj () coll)`: adding to the front of a list copies it, so that was quadratic.
    let mut items = match take(&mut args[0]) {
        Value::Nil => Vec::new(),
        coll => seq::to_vec(cx, coll)?,
    };
    items.reverse();
    Value::list(items)
}

/// How `sort` compares two items: `compare`, or the caller's comparator. A comparator that
/// returns a boolean is read as Clojure's `AFunction.compare` does: `(f a b)` true is "less",
/// else `(f b a)` true is "greater", else equal. A number is its sign.
fn order(cx: &mut Cx<'_>, cmp: Option<&Value>, a: &Value, b: &Value) -> Result<i64> {
    let Some(f) = cmp else {
        return crate::corelib::cmp::compare_values(cx, a, b);
    };
    match cx.call(f, &mut [a.clone(), b.clone()])? {
        Value::Bool(true) => Ok(-1),
        Value::Bool(false) => match cx.call(f, &mut [b.clone(), a.clone()])? {
            Value::Bool(true) => Ok(1),
            _ => Ok(0),
        },
        // Java reads a number result with `intValue()`: the low 32 bits of a long, a fraction
        // truncated toward zero (review of #116). A BigInt's low bits are not taken: its sign is.
        Value::Int(n) => Ok(i64::from((n as i32).signum())),
        other if other.is_number() => {
            if crate::corelib::cmp::compare_values(cx, &other, &Value::Int(1))? >= 0 {
                Ok(1)
            } else if crate::corelib::cmp::compare_values(cx, &other, &Value::Int(-1))? <= 0 {
                Ok(-1)
            } else {
                Ok(0)
            }
        }
        // Clojure casts the result to Number: nil is a NullPointerException there.
        Value::Nil => Err(crate::Error::Eval("Cannot cast nil to java.lang.Number".into())),
        other => Err(crate::Error::Eval(alloc::format!(
            "{} cannot be cast to java.lang.Number",
            seq::type_name(&other)
        ))),
    }
}

/// A stable bottom-up merge sort: the order of `keys` as indices, with fallible comparisons.
/// The two index buffers are reserved through `mem`.
fn merge_sort(cx: &mut Cx<'_>, cmp: Option<&Value>, keys: &[Value]) -> Result<Vec<usize>> {
    let n = keys.len();
    let mut idx: Vec<usize> = mem::with_capacity(n)?;
    idx.extend(0..n);
    let mut buf: Vec<usize> = mem::with_capacity(n)?;
    buf.resize(n, 0);
    let mut width = 1;
    while width < n {
        let mut lo = 0;
        while lo < n {
            let mid = (lo + width).min(n);
            let hi = (lo + 2 * width).min(n);
            let (mut i, mut j, mut k) = (lo, mid, lo);
            while i < mid && j < hi {
                cx.step()?;
                if order(cx, cmp, &keys[idx[j]], &keys[idx[i]])? < 0 {
                    buf[k] = idx[j];
                    j += 1;
                } else {
                    buf[k] = idx[i];
                    i += 1;
                }
                k += 1;
            }
            buf[k..k + (mid - i)].copy_from_slice(&idx[i..mid]);
            k += mid - i;
            buf[k..k + (hi - j)].copy_from_slice(&idx[j..hi]);
            lo = hi;
        }
        core::mem::swap(&mut idx, &mut buf);
        width *= 2;
    }
    Ok(idx)
}

/// The items in sorted order as a list (Clojure's `sort` gives a seq; `()` when empty).
fn sorted(cx: &mut Cx<'_>, cmp: Option<&Value>, items: &[Value], keys: &[Value]) -> Result<Value> {
    let order = merge_sort(cx, cmp, keys)?;
    let mut out: Vec<Value> = mem::with_capacity(items.len())?;
    out.extend(order.into_iter().map(|i| items[i].clone()));
    Value::list(out)
}

/// `(sort coll)`, `(sort comparator coll)`.
fn sort(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (cmp, coll) = match args {
        [coll] => (None, take(coll)),
        [c, coll] => (Some(take(c)), take(coll)),
        _ => return Err(arity_err("sort", args.len())),
    };
    let items = seq::to_vec(cx, coll)?;
    sorted(cx, cmp.as_ref(), &items, &items)
}

/// `(sort-by keyfn coll)`, `(sort-by keyfn comparator coll)`: `keyfn` runs once per item.
fn sort_by(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (keyfn, cmp, coll) = match args {
        [k, coll] => (take(k), None, take(coll)),
        [k, c, coll] => (take(k), Some(take(c)), take(coll)),
        _ => return Err(arity_err("sort-by", args.len())),
    };
    let items = seq::to_vec(cx, coll)?;
    let mut keys: Vec<Value> = mem::with_capacity(items.len())?;
    for x in &items {
        keys.push(cx.call(&keyfn, &mut [x.clone()])?);
    }
    sorted(cx, cmp.as_ref(), &items, &keys)
}

/// `(distinct coll)`: lazy, each item the first time it appears.
fn distinct(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 0 {
        return super::xform::xf(cx, "distinct", args);
    }
    if args.len() != 1 {
        return Err(arity_err("distinct", args.len()));
    }
    call_src(
        cx,
        "(fn* step
           ([coll] (step coll #{}))
           ([xs seen]
            (lazy-seq
              (loop [s (seq xs)]
                (when s
                  (let [x (first s)]
                    (if (contains? seen x)
                      (recur (next s))
                      (cons x (step (rest s) (conj seen x))))))))))",
        args,
    )
}

/// `(frequencies coll)`: a map of each distinct item to how many times it appears.
fn frequencies(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("frequencies", args.len()));
    }
    call_src(
        cx,
        "(fn* [coll] (reduce (fn* [m x] (assoc m x (inc (get m x 0)))) {} coll))",
        args,
    )
}

/// `(group-by f coll)`: a map of each `(f x)` to the vector of the items that gave it.
fn group_by(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 2 {
        return Err(arity_err("group-by", args.len()));
    }
    call_src(
        cx,
        "(fn* [f coll]
           (reduce (fn* [m x] (let [k (f x)] (assoc m k (conj (get m k []) x)))) {} coll))",
        args,
    )
}

/// `(partition n coll)`, `(partition n step coll)`, `(partition n step pad coll)`: lazy.
fn partition(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if !(2..=4).contains(&args.len()) {
        return Err(arity_err("partition", args.len()));
    }
    call_src(
        cx,
        "(fn* p
           ([n coll] (p n n coll))
           ([n step coll]
            (lazy-seq
              (when-let [s (seq coll)]
                (let [c (take n s)]
                  (when (= n (count c))
                    (cons c (p n step (drop step s))))))))
           ([n step pad coll]
            (lazy-seq
              (when-let [s (seq coll)]
                (let [c (take n s)]
                  (if (= n (count c))
                    (cons c (p n step pad (drop step s)))
                    (list (take n (concat c pad)))))))))",
        args,
    )
}

/// `(partition-all n coll)`, `(partition-all n step coll)`: lazy; the last part may be short.
fn partition_all(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "partition-all", args);
    }
    if !(2..=3).contains(&args.len()) {
        return Err(arity_err("partition-all", args.len()));
    }
    call_src(
        cx,
        "(fn* p
           ([n coll] (p n n coll))
           ([n step coll]
            (lazy-seq
              (when-let [s (seq coll)]
                (cons (take n s) (p n step (drop step s)))))))",
        args,
    )
}

/// `(keep f coll)`: lazy, the non-nil results of `(f x)`.
fn keep(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "keep", args);
    }
    if args.len() != 2 {
        return Err(arity_err("keep", args.len()));
    }
    call_src(
        cx,
        "(fn* k [f coll]
           (lazy-seq
             (loop [s (seq coll)]
               (when s
                 (let [x (f (first s))]
                   (if (nil? x) (recur (next s)) (cons x (k f (rest s)))))))))",
        args,
    )
}

/// `(remove pred coll)`: lazy, the items for which `pred` is falsey.
fn remove(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "remove", args);
    }
    let [pred, coll] = args else {
        return Err(arity_err("remove", args.len()));
    };
    // The negated predicate closes over `pred` only, so `filter`'s cells hold no input head.
    let not_pred = src(cx, "(fn* [x] (not (pred x)))", &mut [("pred", take(pred))])?;
    call_src(
        cx,
        "(fn* [p coll] (filter p coll))",
        &mut [not_pred, take(coll)],
    )
}

/// `(butlast coll)`: every item but the last, as a seq, or `nil`.
fn butlast(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("butlast", args.len()));
    }
    call_src(
        cx,
        "(fn* [coll]
           (loop [ret [] s (seq coll)]
             (if (next s) (recur (conj ret (first s)) (next s)) (seq ret))))",
        args,
    )
}

/// `(mapcat f coll & colls)`: the results of `(map f coll …)` concatenated, lazily (an infinite
/// input works; `apply concat` spread every result into arguments first: review of #116).
fn mapcat(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // The transducer arity (CORE-7 B7).
    if args.len() == 1 {
        return super::xform::xf(cx, "mapcat", args);
    }
    if args.len() < 2 {
        return Err(arity_err("mapcat", args.len()));
    }
    call_src(
        cx,
        // One cell per item, never a `concat` of a `concat`: walking those nests one level per
        // result, and 2,000 results overflowed the stack.
        "(fn* [f & colls]
           ((fn* step [cur cs]
              (lazy-seq
                (loop [cur (seq cur) cs cs]
                  (if cur
                    (cons (first cur) (step (rest cur) cs))
                    (let [s (seq cs)]
                      (when s (recur (seq (first s)) (rest s))))))))
            nil (apply map f colls)))",
        args,
    )
}

/// `(not-empty coll)`: `coll`, or `nil` when it is empty.
fn not_empty(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("not-empty", args.len()));
    }
    call_src(cx, "(fn* [coll] (when (seq coll) coll))", args)
}
