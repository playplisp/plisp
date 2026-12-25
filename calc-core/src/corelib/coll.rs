//! Generic collections (CONTRACTS §17.7): `conj` `into` `count` `contains?` `empty?` `nth` `vec`
//! `vector` `list` `hash-set` `disj`, and the cartridge additions `set` `peek` `pop` `take-last`
//! `subvec`. Lane J5, task T11.
//!
//! The pattern is T10's (`maps.rs`). A map or set is its entries in insertion order (S-005,
//! CADR-0024): `conj` of an item a set already holds changes nothing and keeps its place, a
//! removed and re-added item goes to the end. Every change copies the vector (copy-on-write) and
//! reserves it through `mem` before it fills it, so a refused reservation is `!! out of memory`,
//! never a panic. A lookup is a linear `equiv` scan that counts one eval step per item looked at.
//! A walk over a lazy or infinite seq (`count`, `into`, `vec`, `set`, `take-last`, `nth`) goes
//! through `seq::Walk`: one eval step per item, and the walk owns the seq's head (taken out of
//! `args`), so cells behind it are freed and `(count (range))` stops on cancel or the step
//! budget. Nothing here recurses.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::seq::{self, Walk, type_name};
use super::maps::{find_entry, find_item};
use crate::value::{Gc, MapData, SetData};
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "conj",
        f: conj,
    },
    CoreFn {
        name: "into",
        f: into,
    },
    CoreFn {
        name: "count",
        f: count,
    },
    CoreFn {
        name: "contains?",
        f: contains,
    },
    CoreFn {
        name: "empty?",
        f: empty_p,
    },
    CoreFn {
        name: "nth",
        f: nth,
    },
    CoreFn {
        name: "vec",
        f: vec_fn,
    },
    CoreFn {
        name: "vector",
        f: vector,
    },
    CoreFn {
        name: "list",
        f: list,
    },
    CoreFn {
        name: "hash-set",
        f: hash_set,
    },
    CoreFn {
        name: "set",
        f: set_fn,
    },
    CoreFn {
        name: "disj",
        f: disj,
    },
    CoreFn {
        name: "peek",
        f: peek,
    },
    CoreFn {
        name: "pop",
        f: pop,
    },
    CoreFn {
        name: "take-last",
        f: take_last,
    },
    CoreFn {
        name: "subvec",
        f: subvec,
    },
];

/// `i` as an index, or `None` when it is negative or does not fit a `usize` on this target. A bare
/// `i as usize` wraps on a 32-bit target (thumbv8m, wasm32) and `4294967296` would read as `0`; a
/// value that does not fit is out of bounds for every collection.
pub(crate) fn to_index(i: i64) -> Option<usize> {
    usize::try_from(i).ok()
}

/// `to_index` for a `bits`-wide `usize`, so a 64-bit host test can check the 32-bit rule.
#[cfg(test)]
fn to_index_w(i: i64, bits: u32) -> Option<usize> {
    let a = to_index(i)?;
    (bits >= usize::BITS || (a as u64) < 1u64 << bits).then_some(a)
}

fn err<T>(msg: String) -> Result<T> {
    Err(Error::Eval(msg))
}

fn cast<T>(v: &Value, to: &str) -> Result<T> {
    err(format!("{} cannot be cast to {to}", type_name(v)))
}

fn take(v: &mut Value) -> Value {
    core::mem::replace(v, Value::Nil)
}

/// Realise a key or item that is a collection, so that comparing it by value is sound.
fn prep(cx: &mut Cx<'_>, k: &Value) -> Result<()> {
    match k {
        Value::List(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_) | Value::Lazy(_) => {
            seq::realize_all(cx, k)
        }
        _ => Ok(()),
    }
}

/// Set `key` to `val` in a map being built: replace in place, or append. `key` is prepared.
fn put(cx: &mut Cx<'_>, out: &mut MapData, key: Value, val: Value) -> Result<()> {
    super::maps::put(cx, out, key, val)
}

/// Add `item` to a set being built unless it holds an equal one. `item` is prepared.
fn add_unique(cx: &mut Cx<'_>, out: &mut SetData, item: Value) -> Result<()> {
    super::maps::add_item(cx, out, item)
}

fn copy_items(items: &[Value], extra: usize) -> Result<Vec<Value>> {
    let mut out = mem::with_capacity(items.len().saturating_add(extra))?;
    out.extend(items.iter().cloned());
    Ok(out)
}

/// How many items `v` is known to hold without walking it (0 for a lazy seq or a string).
fn size_hint(v: &Value) -> usize {
    match v {
        Value::List(s) | Value::Vector(s) => s.items().len(),
        Value::Set(s) => s.items().len(),
        Value::Map(m) => m.entries().len(),
        _ => 0,
    }
}

// ---- conj and into --------------------------------------------------------------------------------

/// A collection being added to, one item at a time (`conj` and `into` share it). Each kind adds as
/// Clojure does: a list at the front, a vector at the end, a set only if the item is new, a map by
/// entry, a seq by `cons`.
enum Acc {
    /// `nil` or a list: the items added so far, in the order they came (the last one ends up first).
    List {
        base: Value,
        added: Vec<Value>,
    },
    Vector(Vec<Value>),
    Set(SetData),
    Map(MapData),
    /// A lazy seq: every item is a `cons` cell in front of it.
    Seq(Value),
}

impl Acc {
    /// Start from `coll`; `extra` is how many items are about to be added (a size hint).
    fn new(cx: &mut Cx<'_>, coll: &Value, extra: usize) -> Result<Acc> {
        // Starting from a held collection copies it: that is work, charged as steps (`Cx::charge`).
        // (A list is not copied here: `finish` copies it and charges for it.)
        if !matches!(coll, Value::List(_)) {
            cx.charge(size_hint(coll))?;
        }
        Ok(match coll {
            Value::Nil | Value::List(_) => Acc::List {
                base: coll.clone(),
                added: mem::with_capacity(extra)?,
            },
            Value::Vector(s) => Acc::Vector(copy_items(s.items(), extra)?),
            Value::Set(s) => Acc::Set(s.copy_with_room(extra)?),
            Value::Map(m) => Acc::Map(m.copy_with_room(extra)?),
            Value::Lazy(_) => Acc::Seq(coll.clone()),
            other => return cast(other, "clojure.lang.IPersistentCollection"),
        })
    }

    fn add(&mut self, cx: &mut Cx<'_>, item: Value) -> Result<()> {
        match self {
            Acc::List { added, .. } => {
                mem::reserve(added, 1)?;
                added.push(item);
            }
            Acc::Vector(out) => {
                mem::reserve(out, 1)?;
                out.push(item);
            }
            Acc::Set(out) => {
                prep(cx, &item)?;
                add_unique(cx, out, item)?;
            }
            Acc::Map(out) => add_to_map(cx, item, &mut |cx, k, v| put(cx, out, k, v))?,
            Acc::Seq(rest) => {
                let tail = core::mem::replace(rest, Value::Nil);
                *rest = Value::cons(item, tail)?;
            }
        }
        Ok(())
    }

    fn finish(self, cx: &mut Cx<'_>) -> Result<Value> {
        match self {
            Acc::List { base, added } => {
                if added.is_empty() {
                    return Ok(base);
                }
                let old: &[Value] = match &base {
                    Value::List(s) => s.items(),
                    _ => &[],
                };
                // A list is a `Vec`: adding to the front copies the old items (`(reduce conj () xs)` is
                // quadratic), so the copy is charged as steps.
                cx.charge(old.len())?;
                let mut out = mem::with_capacity(added.len().saturating_add(old.len()))?;
                out.extend(added.into_iter().rev());
                out.extend(old.iter().cloned());
                Value::list(out)
            }
            Acc::Vector(out) => Value::vector(out),
            Acc::Set(out) => Ok(out.into_value()),
            Acc::Map(out) => Ok(out.into_value()),
            Acc::Seq(rest) => Ok(rest),
        }
    }
}

fn pair(item: &Value) -> Result<(Value, Value)> {
    match item {
        Value::Vector(s) if s.items().len() == 2 => {
            Ok((s.items()[0].clone(), s.items()[1].clone()))
        }
        Value::Vector(_) => err("Vector arg to map conj must be a pair".to_string()),
        other => err(format!(
            "{} cannot be cast to java.util.Map$Entry",
            type_name(other)
        )),
    }
}

/// What adds one entry to a map being built; the key is prepared.
type Put<'a> = &'a mut dyn FnMut(&mut Cx<'_>, Value, Value) -> Result<()>;

/// `conj` of one argument onto a map: a 2-item vector (an entry), a map (all its entries), `nil`
/// (nothing), or a seq of entries.
fn add_to_map(cx: &mut Cx<'_>, item: Value, put: Put<'_>) -> Result<()> {
    match &item {
        Value::Nil => Ok(()),
        Value::Vector(_) => {
            let (k, v) = pair(&item)?;
            prep(cx, &k)?;
            put(cx, k, v)
        }
        Value::Map(m) => {
            for (k, v) in m.entries() {
                cx.step()?;
                put(cx, k.clone(), v.clone())?;
            }
            Ok(())
        }
        Value::List(_) | Value::Lazy(_) => {
            let mut w = Walk::new(cx, item)?;
            while let Some(e) = w.next_item(cx)? {
                let (k, v) = pair(&e)?;
                prep(cx, &k)?;
                put(cx, k, v)?;
            }
            Ok(())
        }
        other => err(format!(
            "Don't know how to create ISeq from: {}",
            type_name(other)
        )),
    }
}

/// `conj!`: add one item to a vector, map or set that nothing else holds.
pub(super) fn conj_in_place(cx: &mut Cx<'_>, coll: &mut Value, item: Value) -> Result<()> {
    cx.step()?;
    match coll {
        Value::Vector(g) => match Gc::get_mut(g) {
            Some(s) => s.push(item),
            None => Err(Error::Eval(SHARED.to_string())),
        },
        Value::Set(g) => {
            prep(cx, &item)?;
            let at = match super::maps::locate_item(cx, g, &item)? {
                Ok(_) => return Ok(()),
                Err(i) => i,
            };
            match Gc::get_mut(g) {
                Some(s) => s.insert(at, item),
                None => Err(Error::Eval(SHARED.to_string())),
            }
        }
        Value::Map(g) => add_to_map(cx, item, &mut |cx, k, v| {
            let at = super::maps::locate_entry(cx, g, &k)?;
            match (at, Gc::get_mut(g)) {
                (Ok(i), Some(m)) => m.set(i, v),
                (Err(i), Some(m)) => m.insert(i, k, v),
                (_, None) => Err(Error::Eval(SHARED.to_string())),
            }
        }),
        other => cast(other, "clojure.lang.ITransientCollection"),
    }
}

/// Cannot happen: `transients::change` owns the collection.
const SHARED: &str = "a transient's collection is shared";

/// `(conj)`, `(conj coll)`, `(conj coll x & xs)`.
fn conj(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args.len() {
        0 => return Value::vector(Vec::new()),
        1 => return Ok(take(&mut args[0])),
        _ => {}
    }
    // A vector that nothing else holds grows in place (`maps::assoc_pairs`).
    let (head, items) = args.split_at_mut(1);
    if let Value::Vector(g) = &mut head[0]
        && let Some(s) = Gc::get_mut(g)
    {
        let mut added = Ok(());
        for a in items {
            added = cx.step().and_then(|()| s.push(take(a)));
            if added.is_err() {
                break;
            }
        }
        // after an error the half-changed vector is dropped here
        let v = take(&mut head[0]);
        return added.map(|()| v);
    }
    // So do a map or set that nothing else holds (CADR-0175: with the index, that makes
    // `(reduce conj #{} xs)` linear, not quadratic).
    let unique = match &mut head[0] {
        Value::Map(g) => Gc::get_mut(g).is_some(),
        Value::Set(g) => Gc::get_mut(g).is_some(),
        _ => false,
    };
    if unique {
        let mut added = Ok(());
        for a in items {
            added = conj_in_place(cx, &mut head[0], take(a));
            if added.is_err() {
                break;
            }
        }
        let v = take(&mut head[0]);
        return added.map(|()| v);
    }
    let mut acc = Acc::new(cx, &args[0], args.len() - 1)?;
    for a in args[1..].iter_mut() {
        cx.step()?;
        acc.add(cx, take(a))?;
    }
    super::meta::carry(&args[0], acc.finish(cx))
}

/// `(into)`, `(into to)`, `(into to from)`: `(reduce conj to from)`, walking `from` item by item.
fn into(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [] => Value::vector(Vec::new()),
        [to] => Ok(take(to)),
        [to, from] => {
            let mut acc = Acc::new(cx, to, size_hint(from))?;
            let mut w = Walk::new(cx, take(from))?;
            while let Some(item) = w.next_item(cx)? {
                acc.add(cx, item)?;
            }
            super::meta::carry(to, acc.finish(cx))
        }
        // `(into to xform from)`: `(transduce xform conj to from)` (CORE-7 B7).
        [_, _, _] => super::collmore::call_src(
            cx,
            "(fn* [to xform from] (let [rf (xform conj)] (rf (reduce rf to from))))",
            args,
        ),
        _ => Err(arity_err("into", args.len())),
    }
}

// ---- count, contains?, empty?, nth ------------------------------------------------------------------

/// A transient is read as the collection it holds.
fn read_transient(c: &mut Value) -> Result<()> {
    if let Value::Transient(t) = &*c {
        *c = super::transients::peek(t)?;
    }
    Ok(())
}

/// `(count coll)`.
fn count(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [c] = args else {
        return Err(arity_err("count", args.len()));
    };
    read_transient(c)?;
    let n = match &*c {
        Value::Nil => 0,
        Value::List(s) | Value::Vector(s) => s.items().len(),
        Value::Set(s) => s.items().len(),
        Value::Map(m) => m.entries().len(),
        Value::Str(s) => s.chars().count(),
        Value::Lazy(_) => {
            let mut w = Walk::new(cx, take(c))?;
            let mut n = 0usize;
            while w.next_item(cx)?.is_some() {
                n += 1;
            }
            n
        }
        other => {
            return err(format!(
                "count not supported on this type: {}",
                type_name(other)
            ));
        }
    };
    Ok(Value::Int(n as i64))
}

/// `(contains? coll key)`: a key of a map, a member of a set, an index of a vector or string.
fn contains(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [c, k] = args else {
        return Err(arity_err("contains?", args.len()));
    };
    read_transient(c)?;
    let found = match &*c {
        Value::Nil => false,
        Value::Map(m) => {
            prep(cx, k)?;
            find_entry(Some(cx), m, k)?.is_some()
        }
        Value::Set(s) => {
            prep(cx, k)?;
            find_item(Some(cx), s, k)?.is_some()
        }
        Value::Vector(s) => {
            matches!(k, Value::Int(i) if to_index(*i).is_some_and(|a| a < s.items().len()))
        }
        Value::Str(s) => match k {
            Value::Int(i) => to_index(*i).is_some_and(|a| s.chars().nth(a).is_some()),
            _ => false,
        },
        other => {
            return err(format!(
                "contains? not supported on type: {}",
                type_name(other)
            ));
        }
    };
    Ok(Value::Bool(found))
}

/// `(empty? coll)`: `(not (seq coll))`. A lazy seq realises its first cell only.
fn empty_p(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [c] = args else {
        return Err(arity_err("empty?", args.len()));
    };
    read_transient(c)?;
    Ok(Value::Bool(match &*c {
        Value::Nil => true,
        Value::List(s) | Value::Vector(s) => s.items().is_empty(),
        Value::Set(s) => s.items().is_empty(),
        Value::Map(m) => m.entries().is_empty(),
        Value::Str(s) => s.is_empty(),
        other => matches!(seq::seq(cx, other)?, Value::Nil),
    }))
}

/// `(nth coll i)`, `(nth coll i default)`. A lazy seq is walked to the index, item by item.
fn nth(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n != 2 && n != 3 {
        return Err(arity_err("nth", n));
    }
    let i = match &args[1] {
        Value::Int(i) => *i,
        other => {
            return err(format!(
                "nth: index must be an integer, not {}",
                type_name(other)
            ));
        }
    };
    let has_default = n == 3;
    let oob = |len: Option<usize>| -> Result<Value> {
        match len {
            Some(l) => err(format!("Index {i} out of bounds for length {l}")),
            None => err(format!("Index {i} out of bounds")),
        }
    };
    let at = to_index(i);
    #[allow(clippy::expect_used, reason = "audited: the case is ruled out just above")]
    let (c, rest) = args.split_first_mut().expect("n >= 2");
    read_transient(c)?;
    let found: Option<Value> = match &*c {
        Value::Nil => {
            return Ok(if has_default {
                take(&mut rest[1])
            } else {
                Value::Nil
            });
        }
        Value::List(s) | Value::Vector(s) => match at.and_then(|a| s.items().get(a)) {
            Some(v) => Some(v.clone()),
            None if has_default => None,
            None => return oob(Some(s.items().len())),
        },
        Value::Str(s) => match at.and_then(|a| s.chars().nth(a)) {
            Some(ch) => Some(Value::Char(ch)),
            None if has_default => None,
            None => return oob(Some(s.chars().count())),
        },
        Value::Lazy(_) => {
            let mut hit = None;
            if let Some(a) = at {
                let mut w = Walk::new(cx, take(c))?;
                let mut k = 0usize;
                while let Some(item) = w.next_item(cx)? {
                    if k == a {
                        hit = Some(item);
                        break;
                    }
                    k += 1;
                }
            }
            match hit {
                Some(v) => Some(v),
                None if has_default => None,
                None => return oob(None),
            }
        }
        other => {
            return err(format!(
                "nth not supported on this type: {}",
                type_name(other)
            ));
        }
    };
    Ok(match found {
        Some(v) => v,
        None => take(&mut rest[1]),
    })
}

// ---- constructors ---------------------------------------------------------------------------------

/// `(vec coll)`: a vector is returned as it is; anything else is walked into a new one.
fn vec_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [c] = args else {
        return Err(arity_err("vec", args.len()));
    };
    match &*c {
        // `vec` of a vector drops its metadata, as in Clojure (CADR-0167).
        Value::Vector(_) if c.meta().is_some() => match take(c).with_meta(None) {
            Some(r) => r,
            None => Value::vector(Vec::new()),
        },
        Value::Vector(_) => Ok(take(c)),
        Value::Nil => Value::vector(Vec::new()),
        _ => Value::vector(seq::to_vec(cx, take(c))?),
    }
}

/// `(vector & xs)`.
fn vector(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let mut out = mem::with_capacity(args.len())?;
    out.extend(args.iter_mut().map(take));
    Value::vector(out)
}

/// `(list & xs)`.
fn list(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let mut out = mem::with_capacity(args.len())?;
    out.extend(args.iter_mut().map(take));
    Value::list(out)
}

/// `(hash-set & xs)`: a repeated item keeps the place of its first use.
fn hash_set(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let mut out = SetData::with_capacity(args.len())?;
    for a in args.iter_mut() {
        let item = take(a);
        prep(cx, &item)?;
        add_unique(cx, &mut out, item)?;
    }
    Ok(out.into_value())
}

/// `(set coll)`: a set is returned as it is; anything else is walked item by item.
fn set_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [c] = args else {
        return Err(arity_err("set", args.len()));
    };
    match &*c {
        // `set` of a set drops its metadata, as `vec` does (CADR-0167).
        Value::Set(_) if c.meta().is_some() => match take(c).with_meta(None) {
            Some(r) => r,
            None => Value::set(Vec::new()),
        },
        Value::Set(_) => Ok(take(c)),
        Value::Nil => Value::set(Vec::new()),
        _ => {
            let mut out = SetData::with_capacity(size_hint(c))?;
            let mut w = Walk::new(cx, take(c))?;
            while let Some(item) = w.next_item(cx)? {
                prep(cx, &item)?;
                add_unique(cx, &mut out, item)?;
            }
            Ok(out.into_value())
        }
    }
}

/// `(disj set)`, `(disj set k & ks)`: `nil` stays `nil`; a set where nothing matched is returned
/// as it is.
fn disj(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((coll, ks)) = args.split_first_mut() else {
        return Err(arity_err("disj", 0));
    };
    match coll {
        Value::Nil => Ok(Value::Nil),
        Value::Set(s) => {
            let mut out: Option<SetData> = None;
            for k in ks.iter() {
                prep(cx, k)?;
                let cur: &SetData = out.as_ref().unwrap_or(s);
                if let Some(i) = find_item(Some(cx), cur, k)? {
                    if out.is_none() {
                        cx.charge(s.items().len())?;
                        out = Some(s.copy_with_room(0)?);
                    }
                    if let Some(v) = out.as_mut() {
                        v.remove(i);
                    }
                }
            }
            match out {
                Some(v) => super::meta::carry(coll, Ok(v.into_value())),
                None => Ok(take(coll)),
            }
        }
        other => cast(other, "clojure.lang.IPersistentSet"),
    }
}

// ---- stacks and slices ----------------------------------------------------------------------------

/// `(peek coll)`: the last item of a vector, the first of a list, `nil` for `nil` or empty.
fn peek(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [c] = args else {
        return Err(arity_err("peek", args.len()));
    };
    match &*c {
        Value::Nil => Ok(Value::Nil),
        Value::Vector(s) => Ok(s.items().last().cloned().unwrap_or(Value::Nil)),
        Value::List(s) => Ok(s.items().first().cloned().unwrap_or(Value::Nil)),
        other => cast(other, "clojure.lang.IPersistentStack"),
    }
}

/// `(pop coll)`: a vector without its last item, a list without its first. `nil` stays `nil`; an
/// empty vector or list is an error, as in Clojure.
fn pop(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [c] = args else {
        return Err(arity_err("pop", args.len()));
    };
    match &*c {
        Value::Nil => Ok(Value::Nil),
        Value::Vector(s) => match s.items().split_last() {
            None => err("Can't pop empty vector".to_string()),
            Some((_, init)) => {
                cx.charge(init.len())?;
                super::meta::carry(c, Value::vector(copy_items(init, 0)?))
            }
        },
        Value::List(s) => match s.items().split_first() {
            None => err("Can't pop empty list".to_string()),
            Some((_, tail)) => {
                cx.charge(tail.len())?;
                Value::list(copy_items(tail, 0)?)
            }
        },
        other => cast(other, "clojure.lang.IPersistentStack"),
    }
}

/// `(take-last n coll)`: the last `n` items as a seq, `nil` when there are none. The walk keeps a
/// ring of at most `n` items, so it holds neither the head nor more than it returns.
fn take_last(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, c] = args else {
        return Err(arity_err("take-last", args.len()));
    };
    let cap = match &*n {
        Value::Int(i) if *i <= 0 => 0,
        Value::Int(i) => usize::try_from(*i).unwrap_or(usize::MAX),
        other => return cast(other, "java.lang.Number"),
    };
    let mut ring: Vec<Value> = Vec::new();
    let mut pos = 0usize;
    let mut w = Walk::new(cx, take(c))?;
    while let Some(item) = w.next_item(cx)? {
        if cap == 0 {
            continue;
        }
        if ring.len() < cap {
            mem::reserve(&mut ring, 1)?;
            ring.push(item);
        } else {
            ring[pos] = item;
            pos = (pos + 1) % cap;
        }
    }
    if ring.is_empty() {
        return Ok(Value::Nil);
    }
    ring.rotate_left(pos);
    Value::list(ring)
}

/// `(subvec v start)`, `(subvec v start end)`: a copy of the slice (the end is exclusive).
fn subvec(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n != 2 && n != 3 {
        return Err(arity_err("subvec", n));
    }
    let Value::Vector(s) = &args[0] else {
        return cast(&args[0], "clojure.lang.IPersistentVector");
    };
    let len = s.items().len();
    let idx = |v: &Value| -> Result<i64> {
        match v {
            Value::Int(i) => Ok(*i),
            other => cast(other, "java.lang.Number"),
        }
    };
    let start = idx(&args[1])?;
    let end = if n == 3 { idx(&args[2])? } else { len as i64 };
    if start < 0 || end > len as i64 || start > end {
        return err(format!(
            "Index {start}..{end} out of bounds for length {len}"
        ));
    }
    cx.charge(end as usize - start as usize)?;
    Value::vector(copy_items(&s.items()[start as usize..end as usize], 0)?)
}

#[cfg(test)]
mod tests {
    use crate::eval::Cx;
    use crate::{Env, Error, mem, print};
    use alloc::rc::Rc;
    use alloc::string::String;
    use core::cell::Cell;

    fn run(env: &Env, src: &str) -> Result<String, Error> {
        mem::rearm();
        Ok(print(&crate::eval(&crate::read(src)?, env)?))
    }

    #[test]
    fn walks_over_an_endless_seq_are_cancelled() {
        let env = Env::new();
        let polls = Rc::new(Cell::new(0u32));
        let p = polls.clone();
        env.set_hooks(
            Rc::new(move || {
                p.set(p.get() + 1);
                p.get() > 4
            }),
            Rc::new(|| {}),
        );
        let cancelled = Error::Eval("cancelled".into());
        for form in [
            "(count (range))",
            "(into [] (range))",
            "(vec (range))",
            "(set (range))",
            "(take-last 2 (range))",
            "(nth (range) 1000000000)",
        ] {
            polls.set(0);
            assert_eq!(run(&env, form).unwrap_err(), cancelled, "{form}");
        }
        env.clear_hooks();
    }

    #[test]
    fn a_long_walk_holds_no_head() {
        let env = Env::new();
        mem::scoped(|| {
            let before = mem::in_use();
            mem::reset_peak();
            assert_eq!(run(&env, "(count (range 20000))").as_deref(), Ok("20000"));
            assert_eq!(
                run(&env, "(take-last 2 (range 20000))").as_deref(),
                Ok("(19998 19999)")
            );
            let used = mem::peak().saturating_sub(before);
            assert!(used < 16 * 1024, "peak {used} B");
        });
    }

    #[test]
    fn a_refused_reservation_is_out_of_memory() {
        let env = Env::new();
        mem::scoped(|| {
            mem::force_low(true);
            let r = run(&env, "(vec (range 100))");
            let r2 = run(&env, "(into [] [1 2 3])");
            mem::force_low(false);
            assert_eq!(r.unwrap_err(), Error::OutOfMemory);
            assert_eq!(r2.unwrap_err(), Error::OutOfMemory);
        });
    }

    /// An index past 32 bits is out of bounds, never wrapped (`i as usize` on a 32-bit target).
    #[test]
    fn an_index_past_32_bits_is_out_of_bounds() {
        use super::{to_index, to_index_w};
        let big = 1i64 << 32;
        assert_eq!(to_index_w(big, 32), None);
        assert_eq!(to_index_w(big + 1, 32), None);
        assert_eq!(to_index_w(u32::MAX as i64, 32), Some(u32::MAX as usize));
        assert_eq!(to_index_w(-1, 32), None);
        assert_eq!(to_index(-1), None);
        assert_eq!(to_index(3), Some(3));
        let env = Env::new();
        for (form, want) in [
            ("(nth [10 20] 4294967296 :d)", ":d"),
            ("(nth \"ab\" 4294967297 :d)", ":d"),
            ("(contains? [10 20] 4294967297)", "false"),
            ("(contains? \"ab\" 4294967296)", "false"),
            ("(get [1 2] 4294967296)", "nil"),
            ("(get \"ab\" 4294967296)", "nil"),
        ] {
            assert_eq!(run(&env, form).as_deref(), Ok(want), "{form}");
        }
        for form in ["(nth [10 20] 4294967296)", "(assoc [1 2] 4294967296 9)"] {
            assert_eq!(run(&env, form).unwrap_err().kind(), "eval", "{form}");
        }
    }

    #[test]
    fn rows_check_their_arity() {
        let env = Env::new();
        for form in [
            "(count)",
            "(count 1 2)",
            "(contains? [1])",
            "(empty?)",
            "(nth [1])",
            "(vec)",
            "(set)",
            "(disj)",
            "(peek)",
            "(pop [1] 2)",
            "(take-last 1)",
            "(subvec [1])",
        ] {
            assert_eq!(run(&env, form).unwrap_err().kind(), "eval", "{form}");
        }
        let _ = Cx::new(&env);
    }
}
