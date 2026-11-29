//! Maps (CONTRACTS §17.7): `get` `assoc` `dissoc` `update` `merge` `keys` `vals` `select-keys`
//! `get-in` `assoc-in` `update-in` `hash-map`, and the callable-data hook `invoke`. Lane J5, task
//! T10.
//!
//! A map is its entries in insertion order (S-005, CADR-0024): `assoc` of an existing key keeps
//! its place, `dissoc` then `assoc` puts the key at the end. Every change copies the entry vector
//! (copy-on-write). The vector is reserved through `mem` before it is filled. A lookup is a
//! linear `equiv` scan that counts one eval step per entry looked at (so cancel and the low-memory
//! flag stop a scan of a large map). A key that is a collection is realised first (`realize_all`),
//! so a lazy key compares by value, as in Clojure; the keys a map stores were realised when they
//! went in. Nothing here recurses: the `*-in` functions walk their path in a loop and rebuild the
//! path in a second loop, and the only call back into `cx` is `cx.call` (`update`, `update-in`),
//! which charges its own depth.
use super::coll::to_index;
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::seq::{self, type_name};
use crate::value::Gc;
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "get",
        f: get_fn,
    },
    CoreFn {
        name: "assoc",
        f: assoc,
    },
    CoreFn {
        name: "dissoc",
        f: dissoc,
    },
    CoreFn {
        name: "update",
        f: update,
    },
    CoreFn {
        name: "merge",
        f: merge,
    },
    CoreFn {
        name: "keys",
        f: keys,
    },
    CoreFn {
        name: "vals",
        f: vals,
    },
    CoreFn {
        name: "select-keys",
        f: select_keys,
    },
    CoreFn {
        name: "get-in",
        f: get_in,
    },
    CoreFn {
        name: "assoc-in",
        f: assoc_in,
    },
    CoreFn {
        name: "update-in",
        f: update_in,
    },
    CoreFn {
        name: "hash-map",
        f: hash_map,
    },
];

fn err<T>(msg: String) -> Result<T> {
    Err(Error::Eval(msg))
}

fn cast<T>(v: &Value, to: &str) -> Result<T> {
    err(format!("{} cannot be cast to {to}", type_name(v)))
}

fn take(v: &mut Value) -> Value {
    core::mem::replace(v, Value::Nil)
}

// ---- lookup --------------------------------------------------------------------------------------

/// Realise a key that is a collection, so that comparing it by value is sound.
pub(super) fn prep_key(cx: &mut Cx<'_>, k: &Value) -> Result<()> {
    match k {
        Value::List(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_) | Value::Lazy(_) => {
            seq::realize_all(cx, k)
        }
        _ => Ok(()),
    }
}

/// The index of the first entry whose key is `key` (already prepared). One step per entry when
/// `cx` is given.
pub(super) fn find_entry(
    mut cx: Option<&mut Cx<'_>>,
    entries: &[(Value, Value)],
    key: &Value,
) -> Result<Option<usize>> {
    for (i, (k, _)) in entries.iter().enumerate() {
        if let Some(c) = cx.as_mut() {
            c.step()?;
        }
        if k.try_equiv(key)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

pub(super) fn find_item(mut cx: Option<&mut Cx<'_>>, items: &[Value], key: &Value) -> Result<Option<usize>> {
    for (i, k) in items.iter().enumerate() {
        if let Some(c) = cx.as_mut() {
            c.step()?;
        }
        if k.try_equiv(key)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

/// `get` without the not-found default: `None` when the key is absent, or `coll` is not a map,
/// set, vector or string. The key must already be prepared when `cx` is given.
fn lookup_with(mut cx: Option<&mut Cx<'_>>, coll: &Value, key: &Value) -> Result<Option<Value>> {
    Ok(match coll {
        Value::Map(m) => {
            find_entry(cx.as_deref_mut(), m.entries(), key)?.map(|i| m.entries()[i].1.clone())
        }
        Value::Set(s) => {
            find_item(cx.as_deref_mut(), s.items(), key)?.map(|i| s.items()[i].clone())
        }
        Value::Vector(s) => match key {
            Value::Int(i) => to_index(*i).and_then(|a| s.items().get(a).cloned()),
            _ => None,
        },
        Value::Str(s) => match key {
            Value::Int(i) => {
                to_index(*i).and_then(|a| s.chars().nth(a).map(Value::Char))
            }
            _ => None,
        },
        _ => None,
    })
}

fn lookup(cx: &mut Cx<'_>, coll: &Value, key: &Value) -> Result<Option<Value>> {
    prep_key(cx, key)?;
    if let Value::Transient(c) = coll {
        return lookup_with(Some(cx), &super::transients::peek(c)?, key);
    }
    lookup_with(Some(cx), coll, key)
}

/// `get` on a map, set or vector (`None` for anything else), used by `invoke` and destructuring.
/// It does not realise a lazy key and counts no steps.
pub fn get(coll: &Value, key: &Value) -> Option<Value> {
    lookup_with(None, coll, key).ok().flatten()
}

// ---- building ------------------------------------------------------------------------------------

/// Set `key` to `val` in an entry vector: replace in place, or append. `key` is prepared.
fn put(cx: &mut Cx<'_>, out: &mut Vec<(Value, Value)>, key: Value, val: Value) -> Result<()> {
    match find_entry(Some(cx), out, &key)? {
        Some(i) => out[i].1 = val,
        None => {
            mem::reserve(out, 1)?;
            out.push((key, val));
        }
    }
    Ok(())
}

fn copy_entries(entries: &[(Value, Value)], extra: usize) -> Result<Vec<(Value, Value)>> {
    let mut out = mem::with_capacity(entries.len().saturating_add(extra))?;
    out.extend(entries.iter().cloned());
    Ok(out)
}

/// `assoc_pairs` on a vector or map that nothing else holds; false if something does. An error may
/// leave it half changed: the caller drops it.
pub(super) fn assoc_in_place(cx: &mut Cx<'_>, coll: &mut Value, kvs: &mut [Value]) -> Result<bool> {
    match coll {
        Value::Vector(g) => {
            let Some(s) = Gc::get_mut(g) else { return Ok(false) };
            for kv in kvs.chunks_mut(2) {
                cx.step()?;
                let i = match &kv[0] {
                    Value::Int(i) => *i,
                    _ => return err("Key must be integer".to_string()),
                };
                let (v, len) = (take(&mut kv[1]), s.items().len());
                match to_index(i) {
                    Some(a) if a < len => s.set(a, v)?,
                    Some(a) if a == len => s.push(v)?,
                    _ => return err(format!("Index {i} out of bounds [0,{len}]")),
                }
            }
        }
        Value::Map(g) => {
            let Some(m) = Gc::get_mut(g) else { return Ok(false) };
            for kv in kvs.chunks_mut(2) {
                let (k, v) = (take(&mut kv[0]), take(&mut kv[1]));
                prep_key(cx, &k)?;
                match find_entry(Some(cx), m.entries(), &k)? {
                    Some(i) => m.set(i, v)?,
                    None => m.push(k, v)?,
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// `(assoc coll k v ...)` for the key/value pairs in `kvs` (even length, taken from).
///
/// A vector or map that nothing else holds is changed in place and returned: no program can tell
/// (the caller's argument slot was the only holder). An error part way drops it.
fn assoc_pairs(cx: &mut Cx<'_>, coll: &mut Value, kvs: &mut [Value]) -> Result<Value> {
    match assoc_in_place(cx, coll, kvs) {
        Ok(true) => return Ok(take(coll)),
        Ok(false) => {}
        Err(e) => {
            *coll = Value::Nil;
            return Err(e);
        }
    }
    let coll = &*coll;
    let pairs = kvs.len() / 2;
    match coll {
        Value::Nil | Value::Map(_) => {
            let mut out = match coll {
                Value::Map(m) => copy_entries(m.entries(), pairs)?,
                _ => mem::with_capacity(pairs)?,
            };
            for kv in kvs.chunks_mut(2) {
                let (k, v) = (take(&mut kv[0]), take(&mut kv[1]));
                prep_key(cx, &k)?;
                put(cx, &mut out, k, v)?;
            }
            super::meta::carry(coll, Value::map(out))
        }
        Value::Vector(s) => {
            let mut out = mem::with_capacity(s.items().len().saturating_add(pairs))?;
            out.extend(s.items().iter().cloned());
            for kv in kvs.chunks_mut(2) {
                cx.step()?;
                let i = match &kv[0] {
                    Value::Int(i) => *i,
                    _ => return err("Key must be integer".to_string()),
                };
                let v = take(&mut kv[1]);
                // `to_index`, not `i as usize`: that wraps on a 32-bit target.
                let at = to_index(i);
                if let Some(a) = at.filter(|a| *a < out.len()) {
                    out[a] = v;
                } else if at == Some(out.len()) {
                    mem::reserve(&mut out, 1)?;
                    out.push(v);
                } else {
                    return err(format!("Index {i} out of bounds [0,{}]", out.len()));
                }
            }
            super::meta::carry(coll, Value::vector(out))
        }
        other => cast(other, "clojure.lang.Associative"),
    }
}

// ---- the functions -------------------------------------------------------------------------------

/// `(get coll k)`, `(get coll k default)`.
fn get_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [c, k] => Ok(lookup(cx, c, k)?.unwrap_or(Value::Nil)),
        [c, k, d] => Ok(lookup(cx, c, k)?.unwrap_or_else(|| take(d))),
        _ => Err(arity_err("get", args.len())),
    }
}

/// `(assoc coll k v & kvs)`.
fn assoc(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n < 3 {
        return Err(arity_err("assoc", n));
    }
    if n % 2 == 0 {
        return err(
            "assoc expects even number of arguments after map/vector, found odd number".to_string(),
        );
    }
    let (coll, kvs) = args.split_first_mut().expect("n >= 3");
    assoc_pairs(cx, coll, kvs)
}

/// `(dissoc map & ks)`: `nil` stays `nil`; a map where no key matched is returned as it is.
fn dissoc(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((coll, ks)) = args.split_first_mut() else {
        return Err(arity_err("dissoc", 0));
    };
    match coll {
        Value::Nil => Ok(Value::Nil),
        Value::Map(m) => {
            let mut out: Option<Vec<(Value, Value)>> = None;
            for k in ks.iter() {
                prep_key(cx, k)?;
                let cur: &[(Value, Value)] = out.as_deref().unwrap_or(m.entries());
                if let Some(i) = find_entry(Some(cx), cur, k)? {
                    if out.is_none() {
                        out = Some(copy_entries(m.entries(), 0)?);
                    }
                    if let Some(v) = out.as_mut() {
                        v.remove(i);
                    }
                }
            }
            match out {
                Some(v) => super::meta::carry(coll, Value::map(v)),
                None => Ok(take(coll)),
            }
        }
        other => cast(other, "clojure.lang.IPersistentMap"),
    }
}

/// `(update m k f & args)`: `(assoc m k (f (get m k) args...))`.
fn update(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n < 3 {
        return Err(arity_err("update", n));
    }
    // A map that nothing else holds lends its value to `f`, so `f` may change it in place too.
    // `f` cannot see the map, and an error drops it.
    prep_key(cx, &args[1])?;
    let (head, rest) = args.split_at_mut(1);
    if let Value::Map(g) = &mut head[0]
        && let Some(m) = Gc::get_mut(g)
        && let Some(i) = find_entry(Some(cx), m.entries(), &rest[0])?
    {
        let cur = m.lend(i);
        let was = cur.depth();
        let f = rest[1].clone();
        let done = call_with(cx, &f, cur, &mut rest[2..]).and_then(|new| m.give_back(i, was, new));
        let map = take(&mut head[0]);
        return done.map(|()| map);
    }
    let cur = lookup(cx, &args[0], &args[1])?.unwrap_or(Value::Nil);
    let new = call_with(cx, &args[2].clone(), cur, &mut args[3..])?;
    let mut kv = [take(&mut args[1]), new];
    assoc_pairs(cx, &mut args[0], &mut kv)
}

/// `(f first extra...)`, the extra arguments taken from `extra`.
fn call_with(cx: &mut Cx<'_>, f: &Value, first: Value, extra: &mut [Value]) -> Result<Value> {
    let mut call_args: Vec<Value> = Vec::new();
    mem::reserve_exact(&mut call_args, extra.len() + 1)?;
    call_args.push(first);
    call_args.extend(extra.iter_mut().map(take));
    cx.call(f, &mut call_args)
}

/// `(merge & maps)`: `nil` when every argument is `nil`; later keys win, a key keeps the place it
/// first had.
fn merge(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.iter().all(|a| matches!(a, Value::Nil)) {
        return Ok(Value::Nil);
    }
    let mut out: Vec<(Value, Value)> = match &args[0] {
        Value::Map(m) => copy_entries(m.entries(), 0)?,
        Value::Nil => Vec::new(),
        other => return cast(other, "clojure.lang.IPersistentMap"),
    };
    for a in args[1..].iter() {
        match a {
            Value::Nil => {}
            Value::Map(m) => {
                for (k, v) in m.entries() {
                    cx.step()?;
                    put(cx, &mut out, k.clone(), v.clone())?;
                }
            }
            Value::Vector(s) if s.items().len() == 2 => {
                let (k, v) = (s.items()[0].clone(), s.items()[1].clone());
                prep_key(cx, &k)?;
                put(cx, &mut out, k, v)?;
            }
            other => return cast(other, "java.util.Map$Entry"),
        }
    }
    super::meta::carry(&args[0], Value::map(out))
}

/// The entries of a map-like argument as keys or values (`which` 0 or 1).
fn keys_or_vals(cx: &mut Cx<'_>, arg: &mut Value, which: usize) -> Result<Value> {
    let mut out: Vec<Value> = Vec::new();
    match arg {
        Value::Nil => return Ok(Value::Nil),
        Value::Map(m) => {
            mem::reserve_exact(&mut out, m.entries().len())?;
            for e in m.entries() {
                cx.step()?;
                out.push(if which == 0 { e.0.clone() } else { e.1.clone() });
            }
        }
        other => {
            let mut walk = seq::Walk::new(cx, take(other))?;
            while let Some(item) = walk.next_item(cx)? {
                match &item {
                    Value::Vector(s) if s.items().len() == 2 => {
                        mem::reserve(&mut out, 1)?;
                        out.push(s.items()[which].clone());
                    }
                    bad => return cast(bad, "java.util.Map$Entry"),
                }
            }
        }
    }
    if out.is_empty() {
        Ok(Value::Nil)
    } else {
        Value::list(out)
    }
}

fn keys(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [m] => keys_or_vals(cx, m, 0),
        _ => Err(arity_err("keys", args.len())),
    }
}

fn vals(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [m] => keys_or_vals(cx, m, 1),
        _ => Err(arity_err("vals", args.len())),
    }
}

/// `(select-keys m ks)`: the entries of `m` for the keys in `ks`, in the order of `ks`.
fn select_keys(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [m, ks] = args else {
        return Err(arity_err("select-keys", args.len()));
    };
    let keys = seq::to_vec(cx, take(ks))?;
    let mut out: Vec<(Value, Value)> = Vec::new();
    for k in keys {
        match &*m {
            Value::Nil => {}
            Value::Map(_) | Value::Vector(_) => {
                if let Some(v) = lookup(cx, m, &k)? {
                    put(cx, &mut out, k, v)?;
                }
            }
            other => return cast(other, "clojure.lang.IPersistentMap"),
        }
    }
    super::meta::carry(m, Value::map(out))
}

/// `(get-in m ks)`, `(get-in m ks default)`.
fn get_in(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n != 2 && n != 3 {
        return Err(arity_err("get-in", n));
    }
    let path = seq::to_vec(cx, take(&mut args[1]))?;
    let mut cur = take(&mut args[0]);
    for k in &path {
        match lookup(cx, &cur, k)? {
            Some(v) => cur = v,
            None => {
                return Ok(if n == 3 {
                    take(&mut args[2])
                } else {
                    Value::Nil
                });
            }
        }
    }
    Ok(cur)
}

/// The containers along `path`: element `i` is the value that `path[i]` is looked up in (`m`
/// itself, then what the path has reached, `nil` where it is missing). `path` is not empty.
fn descend(cx: &mut Cx<'_>, m: Value, path: &[Value]) -> Result<Vec<Value>> {
    let mut containers: Vec<Value> = mem::with_capacity(path.len())?;
    let mut cur = m;
    for (i, k) in path.iter().enumerate() {
        containers.push(cur.clone());
        if i + 1 < path.len() {
            cur = lookup(cx, &cur, k)?.unwrap_or(Value::Nil);
        }
    }
    Ok(containers)
}

/// Put `leaf` at the end of `path`, rebuilding every container on the way back.
fn rebuild(
    cx: &mut Cx<'_>,
    containers: &[Value],
    path: &mut [Value],
    leaf: Value,
) -> Result<Value> {
    let mut result = leaf;
    for i in (0..path.len()).rev() {
        let mut kv = [take(&mut path[i]), result];
        result = assoc_pairs(cx, &mut containers[i].clone(), &mut kv)?;
    }
    Ok(result)
}

/// `(assoc-in m ks v)`. An empty path is `(assoc m nil v)`, as in Clojure.
fn assoc_in(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [m, ks, v] = args else {
        return Err(arity_err("assoc-in", args.len()));
    };
    let mut path = seq::to_vec(cx, take(ks))?;
    if path.is_empty() {
        path.push(Value::Nil);
    }
    let containers = descend(cx, take(m), &path)?;
    rebuild(cx, &containers, &mut path, take(v))
}

/// `(update-in m ks f & args)`. An empty path is `(update m nil f ...)`, as in Clojure.
fn update_in(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n < 3 {
        return Err(arity_err("update-in", n));
    }
    let mut path = seq::to_vec(cx, take(&mut args[1]))?;
    if path.is_empty() {
        path.push(Value::Nil);
    }
    let containers = descend(cx, take(&mut args[0]), &path)?;
    let last = path.len() - 1;
    let cur = lookup(cx, &containers[last], &path[last])?.unwrap_or(Value::Nil);
    let f = args[2].clone();
    let new = call_with(cx, &f, cur, &mut args[3..])?;
    rebuild(cx, &containers, &mut path, new)
}

/// `(hash-map & kvs)`: a repeated key keeps the place of its first use and the last value.
fn hash_map(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() % 2 == 1 {
        let k = crate::print(&args[args.len() - 1]);
        return err(format!("No value supplied for key: {k}"));
    }
    let mut out: Vec<(Value, Value)> = mem::with_capacity(args.len() / 2)?;
    for kv in args.chunks_mut(2) {
        let (k, v) = (take(&mut kv[0]), take(&mut kv[1]));
        prep_key(cx, &k)?;
        put(cx, &mut out, k, v)?;
    }
    Value::map(out)
}

/// The callable-data hook: `cx.call` and list evaluation send Keyword, Map and Set heads here.
/// `(:k m)`, `(:k m default)`, `(m k)`, `(m k default)`, `(s x)` — as Clojure.
pub fn invoke(cx: &mut Cx<'_>, f: &Value, args: &mut [Value]) -> Result<Value> {
    match (f, args) {
        (Value::Keyword(_), [c]) => Ok(lookup(cx, c, f)?.unwrap_or(Value::Nil)),
        (Value::Keyword(_), [c, d]) => Ok(lookup(cx, c, f)?.unwrap_or_else(|| take(d))),
        (Value::Map(_), [k]) => Ok(lookup(cx, f, k)?.unwrap_or(Value::Nil)),
        (Value::Map(_), [k, d]) => Ok(lookup(cx, f, k)?.unwrap_or_else(|| take(d))),
        (Value::Set(_), [k]) => Ok(lookup(cx, f, k)?.unwrap_or(Value::Nil)),
        (Value::Transient(c), a) => {
            let held = super::transients::peek(c)?;
            cx.call(&held, a)
        }
        (Value::Keyword(name), a) => Err(arity_err(&format!(":{name}"), a.len())),
        (_, a) => Err(arity_err(type_name(f), a.len())),
    }
}
