//! Sorted maps and sets (CORE-7 batch B9, CADR-0221): `sorted-map` `sorted-map-by` `sorted-set`
//! `sorted-set-by` `sorted?` `subseq` `rsubseq`, and the key-order lookup that `corelib::maps` and
//! `corelib::coll` use for them.
//!
//! A sorted map is a `MapData` (a sorted set a `SetData`) whose entries are kept in key order and
//! whose `index` slot holds the comparator instead of a hash table (`hashidx::Index::Sorted`). So
//! everything that walks a map (`seq`, the printer, `=`, `reduce`, `keys`) already sees key order,
//! and only adding and finding a key differ: a binary search that calls the comparator, one eval
//! step per comparison. Adding a key moves the entries above it up one place (a `memmove`), which
//! on the device's map sizes costs less than a tree's nodes would (two pointers and a colour per
//! entry).
//!
//! The comparator is `compare` (stored as `nil`) or any function, called as Clojure's
//! `AFunction.compare` does: a number is its sign (as `intValue`), `true` is `-1`, and anything
//! else asks `(f b a)`: `1` if that is true, else `0`.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::value::{MapData, SetData};
use crate::{Error, Result, Value, mem, numbers};
use alloc::vec::Vec;
use core::cmp::Ordering;

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("sorted-map", sorted_map),
    row!("sorted-map-by", sorted_map_by),
    row!("sorted-set", sorted_set),
    row!("sorted-set-by", sorted_set_by),
    row!("sorted?", sorted_q),
    row!("subseq", subseq),
    row!("rsubseq", rsubseq),
];

fn take(v: &mut Value) -> Value {
    core::mem::replace(v, Value::Nil)
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

/// The sign of a comparator's numeric result, as Java's `intValue` would give it: `0.5` is `0`,
/// and a long keeps its low 32 bits.
fn number_sign(n: &Value) -> Option<i64> {
    if let Value::Int(i) = n {
        // `intValue` keeps the low 32 bits: 2^32 is 0.
        return Some(i64::from((*i as i32).signum()));
    }
    let up = numbers::num_cmp(n, &Value::Int(1))?;
    let down = numbers::num_cmp(n, &Value::Int(-1))?;
    Some(if up != Ordering::Less {
        1
    } else if down != Ordering::Greater {
        -1
    } else {
        0
    })
}

/// `(cmp a b)` as a sign: `compare` when `cmp` is nil, else the function as `AFunction.compare`.
pub(crate) fn compare_with(cx: &mut Cx<'_>, cmp: &Value, a: &Value, b: &Value) -> Result<i64> {
    if matches!(cmp, Value::Nil) {
        return Ok(super::cmp::compare_values(cx, a, b)?.signum());
    }
    let r = cx.call(cmp, &mut [a.clone(), b.clone()])?;
    match r {
        Value::Bool(true) => Ok(-1),
        Value::Bool(false) => {
            let back = cx.call(cmp, &mut [b.clone(), a.clone()])?;
            Ok(if truthy(&back) { 1 } else { 0 })
        }
        other => number_sign(&other).ok_or_else(|| {
            Error::Eval(alloc::format!(
                "{} cannot be cast to java.lang.Number",
                crate::seq::type_name(&other)
            ))
        }),
    }
}

/// Where `key` is among `n` keys in order (`key_at(i)`): `Ok(i)` when key `i` compares equal,
/// else `Err(i)`, the place it would go. Binary search, one comparator call per probe.
fn search(
    cx: &mut Cx<'_>,
    cmp: &Value,
    n: usize,
    key_at: &dyn Fn(usize) -> Value,
    key: &Value,
) -> Result<core::result::Result<usize, usize>> {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        // (new, stored), as `PersistentTreeMap.add` and `seqFrom` call `doCompare`.
        match compare_with(cx, cmp, key, &key_at(mid))? {
            0 => return Ok(Ok(mid)),
            c if c < 0 => hi = mid,
            _ => lo = mid + 1,
        }
    }
    Ok(Err(lo))
}

/// `search` in a sorted map ordered by `cmp`.
pub(crate) fn locate_entry(
    cx: &mut Cx<'_>,
    cmp: &Value,
    m: &MapData,
    key: &Value,
) -> Result<core::result::Result<usize, usize>> {
    let e = m.entries();
    search(cx, cmp, e.len(), &|i| e[i].0.clone(), key)
}

/// `search` in a sorted set ordered by `cmp`.
pub(crate) fn locate_item(
    cx: &mut Cx<'_>,
    cmp: &Value,
    s: &SetData,
    item: &Value,
) -> Result<core::result::Result<usize, usize>> {
    let e = s.items();
    search(cx, cmp, e.len(), &|i| e[i].clone(), item)
}

// ---- constructors ---------------------------------------------------------------------------------

fn build_map(cx: &mut Cx<'_>, cmp: Value, kvs: &mut [Value]) -> Result<Value> {
    if kvs.len() % 2 != 0 {
        return Err(Error::Eval(alloc::format!("No value supplied for key: {}", crate::print(&kvs[kvs.len() - 1]))));
    }
    let mut out = MapData::sorted(cmp)?;
    for kv in kvs.chunks_mut(2) {
        let (k, v) = (take(&mut kv[0]), take(&mut kv[1]));
        super::maps::prep_key(cx, &k)?;
        super::maps::put(cx, &mut out, k, v)?;
    }
    Ok(out.into_value())
}

fn build_set(cx: &mut Cx<'_>, cmp: Value, items: &mut [Value]) -> Result<Value> {
    let mut out = SetData::sorted(cmp)?;
    for x in items.iter_mut() {
        let x = take(x);
        super::maps::prep_key(cx, &x)?;
        super::maps::add_item(cx, &mut out, x)?;
    }
    Ok(out.into_value())
}

/// `(sorted-map & kvs)`.
fn sorted_map(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    build_map(cx, Value::Nil, args)
}

/// `(sorted-map-by comparator & kvs)`.
fn sorted_map_by(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((c, kvs)) = args.split_first_mut() else {
        return Err(arity_err("sorted-map-by", 0));
    };
    build_map(cx, take(c), kvs)
}

/// `(sorted-set & ks)`.
fn sorted_set(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    build_set(cx, Value::Nil, args)
}

/// `(sorted-set-by comparator & ks)`.
fn sorted_set_by(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((c, ks)) = args.split_first_mut() else {
        return Err(arity_err("sorted-set-by", 0));
    };
    build_set(cx, take(c), ks)
}

/// True for a sorted map or set.
pub(crate) fn is_sorted(v: &Value) -> bool {
    match v {
        Value::Map(m) => m.comparator().is_some(),
        Value::Set(s) => s.comparator().is_some(),
        _ => false,
    }
}

/// `(sorted? x)`.
fn sorted_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [x] => Ok(Value::Bool(is_sorted(x))),
        _ => Err(arity_err("sorted?", args.len())),
    }
}

// ---- subseq and rsubseq ---------------------------------------------------------------------------

/// A sorted collection's keys and items, and its comparator, for `subseq` and `rseq`.
struct View {
    cmp: Value,
    keys: Vec<Value>,
    /// What a seq over the collection yields: `[k v]` vectors for a map, the items for a set.
    coll: Value,
}

impl View {
    fn of(v: &Value) -> Result<View> {
        let (cmp, keys) = match v {
            Value::Map(m) if m.comparator().is_some() => {
                let mut k = mem::with_capacity(m.entries().len())?;
                k.extend(m.entries().iter().map(|e| e.0.clone()));
                (m.comparator().cloned().unwrap_or(Value::Nil), k)
            }
            Value::Set(s) if s.comparator().is_some() => {
                let mut k = mem::with_capacity(s.items().len())?;
                k.extend(s.items().iter().cloned());
                (s.comparator().cloned().unwrap_or(Value::Nil), k)
            }
            other => {
                return Err(Error::Eval(alloc::format!(
                    "{} cannot be cast to clojure.lang.Sorted",
                    crate::seq::type_name(other)
                )));
            }
        };
        Ok(View { cmp, keys, coll: v.clone() })
    }

    fn item(&self, i: usize) -> Result<Value> {
        match &self.coll {
            Value::Map(m) => {
                let (k, v) = &m.entries()[i];
                Value::vector(alloc::vec![k.clone(), v.clone()])
            }
            Value::Set(s) => Ok(s.items()[i].clone()),
            _ => Ok(Value::Nil),
        }
    }

    /// `(test (cmp (key i) key) 0)`: Clojure's `mk-bound-fn`.
    fn include(&self, cx: &mut Cx<'_>, test: &Value, key: &Value, i: usize) -> Result<bool> {
        let c = compare_with(cx, &self.cmp, &self.keys[i], key)?;
        Ok(truthy(&cx.call(test, &mut [Value::Int(c), Value::Int(0)])?))
    }

    /// The first position whose key is at or above `key` (`seqFrom key true`).
    fn from_up(&self, cx: &mut Cx<'_>, key: &Value) -> Result<usize> {
        let k = &self.keys;
        Ok(match search(cx, &self.cmp, k.len(), &|i| k[i].clone(), key)? {
            Ok(i) | Err(i) => i,
        })
    }

    /// The last position whose key is at or below `key` (`seqFrom key false`), if any.
    fn from_down(&self, cx: &mut Cx<'_>, key: &Value) -> Result<Option<usize>> {
        let k = &self.keys;
        Ok(match search(cx, &self.cmp, k.len(), &|i| k[i].clone(), key)? {
            Ok(i) => Some(i),
            Err(i) => i.checked_sub(1),
        })
    }

    /// The items at `positions`, as a list.
    fn list(&self, positions: impl Iterator<Item = usize>) -> Result<Value> {
        let mut out = Vec::new();
        for i in positions {
            mem::reserve(&mut out, 1)?;
            out.push(self.item(i)?);
        }
        Value::list(out)
    }
}

fn is_builtin(v: &Value, names: &[&str]) -> bool {
    matches!(v, Value::Builtin(n) if names.contains(n))
}

/// `(subseq sc test key)`, `(subseq sc start-test start-key end-test end-key)`: the items of a
/// sorted collection in order, bounded as `clojure.core/subseq` (`nil` or `()` as Clojure gives).
fn subseq(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [sc, test, key] => {
            let v = View::of(sc)?;
            let n = v.keys.len();
            if is_builtin(test, &[">", ">="]) {
                let p = v.from_up(cx, key)?;
                if p == n {
                    return Ok(Value::Nil);
                }
                let start = if v.include(cx, test, key, p)? { p } else { p + 1 };
                if start == n {
                    return Ok(Value::Nil);
                }
                v.list(start..n)
            } else {
                let mut end = 0;
                while end < n && v.include(cx, test, key, end)? {
                    end += 1;
                }
                v.list(0..end)
            }
        }
        [sc, st, sk, et, ek] => {
            let v = View::of(sc)?;
            let n = v.keys.len();
            let p = v.from_up(cx, sk)?;
            if p == n {
                return Ok(Value::Nil);
            }
            let start = if v.include(cx, st, sk, p)? { p } else { p + 1 };
            let mut end = start;
            while end < n && v.include(cx, et, ek, end)? {
                end += 1;
            }
            v.list(start..end)
        }
        _ => Err(arity_err("subseq", args.len())),
    }
}

/// `(rsubseq sc test key)`, `(rsubseq sc start-test start-key end-test end-key)`: as `subseq`,
/// in reverse order.
fn rsubseq(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [sc, test, key] => {
            let v = View::of(sc)?;
            let n = v.keys.len();
            if is_builtin(test, &["<", "<="]) {
                let Some(p) = v.from_down(cx, key)? else { return Ok(Value::Nil) };
                let start = if v.include(cx, test, key, p)? {
                    p + 1
                } else if p == 0 {
                    return Ok(Value::Nil);
                } else {
                    p
                };
                v.list((0..start).rev())
            } else {
                let mut low = n;
                while low > 0 && v.include(cx, test, key, low - 1)? {
                    low -= 1;
                }
                v.list((low..n).rev())
            }
        }
        [sc, st, sk, et, ek] => {
            let v = View::of(sc)?;
            let Some(p) = v.from_down(cx, ek)? else { return Ok(Value::Nil) };
            // One past the first (highest) position kept.
            let top = if v.include(cx, et, ek, p)? { p + 1 } else { p };
            let mut low = top;
            while low > 0 && v.include(cx, st, sk, low - 1)? {
                low -= 1;
            }
            v.list((low..top).rev())
        }
        _ => Err(arity_err("rsubseq", args.len())),
    }
}

/// `(rseq sc)` for a sorted map or set: its items, last first; nil when empty.
pub(crate) fn rseq(v: &Value) -> Result<Value> {
    let view = View::of(v)?;
    if view.keys.is_empty() {
        return Ok(Value::Nil);
    }
    view.list((0..view.keys.len()).rev())
}

/// `transient` refuses a sorted collection, as Clojure's `PersistentTreeMap` is not editable.
pub(crate) fn not_editable(v: &Value) -> Error {
    let t = if matches!(v, Value::Map(_)) {
        "clojure.lang.PersistentTreeMap"
    } else {
        "clojure.lang.PersistentTreeSet"
    };
    Error::Eval(alloc::format!("{t} cannot be cast to clojure.lang.IEditableCollection"))
}
