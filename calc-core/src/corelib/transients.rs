//! Transients: `transient` `persistent!` `conj!` `assoc!` `dissoc!` `disj!` `pop!`.
//!
//! A `Value::Transient` is a cell that holds a vector, map or set (an atom's storage, so it has
//! identity, depth 0 and a flat drop). The `!` functions change the collection in the cell and
//! return the same transient, so a program that ignores the result sees the change too.
//! `persistent!` takes the collection out; the empty cell is what "used after persistent!" means.
//!
//! The collection is copied at the first change if something else holds it, and never after that:
//! a reader (`peek`) holds it only while it reads. While a change runs the collection is out of its
//! cell, so no borrow is held when a lazy key or item is realised.
use super::{CoreFn, arity_err, coll, maps};
use crate::eval::Cx;
use crate::seq::type_name;
use crate::value::{AtomCell, Gc};
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn { name: "transient", f: transient },
    CoreFn { name: "persistent!", f: persistent },
    CoreFn { name: "conj!", f: conj },
    CoreFn { name: "assoc!", f: assoc },
    CoreFn { name: "dissoc!", f: dissoc },
    CoreFn { name: "disj!", f: disj },
    CoreFn { name: "pop!", f: pop },
];

fn cast<T>(v: &Value, to: &str) -> Result<T> {
    Err(Error::Eval(format!("{} cannot be cast to clojure.lang.{to}", type_name(v))))
}

fn take(v: &mut Value) -> Value {
    core::mem::replace(v, Value::Nil)
}

fn spent<T>() -> Result<T> {
    Err(Error::Eval("Transient used after persistent! call".to_string()))
}

/// The collection in a transient, for a reader that drops it before it returns.
pub(crate) fn peek(c: &AtomCell) -> Result<Value> {
    match &*c.borrow() {
        Value::Nil => spent(),
        v => Ok(v.clone()),
    }
}

/// `v` as a collection that nothing else holds: a copy if something does.
fn own(v: &mut Value) -> Result<()> {
    let alone = match v {
        Value::Vector(g) => Gc::get_mut(g).is_some(),
        Value::Set(g) => Gc::get_mut(g).is_some(),
        Value::Map(g) => Gc::get_mut(g).is_some(),
        _ => true,
    };
    if !alone {
        *v = match &*v {
            Value::Vector(g) => Value::vector(copy(g.items())?)?,
            Value::Set(g) => Value::set(copy(g.items())?)?,
            Value::Map(g) => Value::map(copy(g.entries())?)?,
            _ => return Ok(()),
        };
    }
    Ok(())
}

fn copy<T: Clone>(items: &[T]) -> Result<Vec<T>> {
    let mut out = mem::with_capacity(items.len())?;
    out.extend(items.iter().cloned());
    Ok(out)
}

/// Run `f` on the collection of the transient `t`, then give `t` back. What `f` changed before an
/// error stays changed, as in Clojure.
fn change(t: &mut Value, to: &str, f: impl FnOnce(&mut Value) -> Result<()>) -> Result<Value> {
    let Value::Transient(c) = &*t else {
        return cast(t, to);
    };
    let mut held = c.replace(Value::Nil);
    if matches!(held, Value::Nil) {
        return spent();
    }
    let done = own(&mut held).and_then(|()| f(&mut held));
    *c.borrow_mut() = held;
    done.map(|()| take(t))
}

/// The transient's own type does not fit `to`: the error names the transient, as in Clojure.
fn wrong<T>(held: &Value, to: &str) -> Result<T> {
    cast(&Value::transient(held.clone()), to)
}

/// `(transient coll)`.
fn transient(_: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [c] if super::sorted::is_sorted(c) => Err(super::sorted::not_editable(c)),
        // A record is not editable, as in Clojure (CADR-0172).
        [c @ Value::Map(_)] if c.tag().is_some() => cast(c, "IEditableCollection"),
        [c @ (Value::Vector(_) | Value::Map(_) | Value::Set(_))] => Ok(Value::transient(take(c))),
        [c] => cast(c, "IEditableCollection"),
        _ => Err(arity_err("transient", args.len())),
    }
}

/// `(persistent! t)`.
fn persistent(_: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [Value::Transient(c)] => match c.replace(Value::Nil) {
            Value::Nil => spent(),
            // A new collection with no metadata, as in Clojure (CADR-0167).
            v if v.meta().is_some() => v.with_meta(None).unwrap_or(Ok(Value::Nil)),
            v => Ok(v),
        },
        [v] => cast(v, "ITransientCollection"),
        _ => Err(arity_err("persistent!", args.len())),
    }
}

/// `(conj!)`, `(conj! t)`, `(conj! t x)`.
fn conj(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [] => Ok(Value::transient(Value::vector(Vec::new())?)),
        [t] => Ok(take(t)),
        [t, x] => {
            let x = take(x);
            change(t, "ITransientCollection", |held| coll::conj_in_place(cx, held, x))
        }
        _ => Err(arity_err("conj!", args.len())),
    }
}

/// `(assoc! t k v & kvs)`. As in Clojure, a last key with no value gets `nil`.
fn assoc(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n < 3 {
        return Err(arity_err("assoc!", n));
    }
    #[allow(clippy::expect_used, reason = "audited: the case is ruled out just above")]
    let (t, kvs) = args.split_first_mut().expect("n >= 3");
    change(t, "ITransientAssociative", |held| {
        for kv in kvs.chunks_mut(2) {
            let mut pair = [take(&mut kv[0]), kv.get_mut(1).map_or(Value::Nil, take)];
            if !maps::assoc_in_place(cx, held, &mut pair)? {
                return wrong(held, "ITransientAssociative");
            }
        }
        Ok(())
    })
}

/// `(dissoc! t k & ks)`.
fn dissoc(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() < 2 {
        return Err(arity_err("dissoc!", args.len()));
    }
    #[allow(clippy::expect_used, reason = "audited: the case is ruled out just above")]
    let (t, ks) = args.split_first_mut().expect("checked");
    change(t, "ITransientMap", |held| {
        for k in ks.iter() {
            maps::prep_key(cx, k)?;
            let Value::Map(g) = &mut *held else {
                return wrong(held, "ITransientMap");
            };
            let at = maps::find_entry(Some(cx), g, k)?;
            if let (Some(i), Some(m)) = (at, Gc::get_mut(g)) {
                m.remove(i);
            }
        }
        Ok(())
    })
}

/// `(disj! t & ks)`.
fn disj(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((t, ks)) = args.split_first_mut() else {
        return Err(arity_err("disj!", 0));
    };
    if ks.is_empty() {
        return Ok(take(t));
    }
    change(t, "ITransientSet", |held| {
        for k in ks.iter() {
            maps::prep_key(cx, k)?;
            let Value::Set(g) = &mut *held else {
                return wrong(held, "ITransientSet");
            };
            let at = maps::find_item(Some(cx), g, k)?;
            if let (Some(i), Some(s)) = (at, Gc::get_mut(g)) {
                s.remove(i);
            }
        }
        Ok(())
    })
}

/// `(pop! t)`.
fn pop(_: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [t] = args else {
        return Err(arity_err("pop!", args.len()));
    };
    change(t, "ITransientVector", |held| {
        let Value::Vector(g) = &mut *held else {
            return wrong(held, "ITransientVector");
        };
        match Gc::get_mut(g).and_then(|s| s.pop()) {
            Some(_) => Ok(()),
            None => Err(Error::Eval("Can't pop empty vector".to_string())),
        }
    })
}
