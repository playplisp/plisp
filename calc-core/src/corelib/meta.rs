//! Metadata (CORE-7 batch B6 part 2, CADR-0167): `meta` `with-meta` `vary-meta` `alter-meta!`
//! `reset-meta!`, and `carry`, which keeps the metadata of a collection on the new collection
//! that `conj`, `assoc` … build. A var's metadata is what the program gave it, plus `:ns` and
//! `:name` (and `:arglists` of a fn root, `:dynamic`), made when `meta` asks; an atom's lives in
//! the list of watched atoms on the `Env` (`state.rs`).
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::seq::type_name;
use crate::value::{Gc, Meta, Var};
use crate::{Error, Result, Value};
use crate::mem;
use alloc::format;
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "meta",
        f: meta,
    },
    CoreFn {
        name: "with-meta",
        f: with_meta,
    },
    CoreFn {
        name: "vary-meta",
        f: |cx, args| {
            if args.len() < 2 {
                return Err(arity_err("vary-meta", args.len()));
            }
            super::collmore::call_src(
                cx,
                "(fn* [x f & args] (clojure.core/with-meta x (clojure.core/apply f (clojure.core/meta x) args)))",
                args,
            )
        },
    },
    CoreFn {
        name: "reset-meta!",
        f: reset_meta,
    },
    CoreFn {
        name: "alter-meta!",
        f: |cx, args| {
            if args.len() < 2 {
                return Err(arity_err("alter-meta!", args.len()));
            }
            super::collmore::call_src(
                cx,
                "(fn* [r f & args] (clojure.core/reset-meta! r (clojure.core/apply f (clojure.core/meta r) args)))",
                args,
            )
        },
    },
];

/// `(meta x)`: the metadata map of `x`, or `nil`.
fn meta(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [x] = args else {
        return Err(arity_err("meta", args.len()));
    };
    let x = &*x;
    match x {
        Value::Var(v) if !super::types::is_reduced(x) => var_meta(v),
        Value::Atom(a) => Ok(super::state::atom_meta(cx, a).map_or(Value::Nil, Value::Map)),
        _ => Ok(x.meta().map_or(Value::Nil, |m| Value::Map(m.clone()))),
    }
}

fn is_key(k: &Value, name: &str) -> bool {
    matches!(k, Value::Keyword(k) if &**k == name)
}

/// The metadata of `v`: `:ns`, `:name`, then `:arglists` when the root is a fn and `:dynamic`
/// when it is dynamic (unless the stored map has them), then the stored map.
#[inline(never)]
pub(crate) fn var_meta(v: &Gc<Var>) -> Result<Value> {
    let stored = crate::forms::dynamic::stored_entries(v)?;
    let held = |k: &str| stored.iter().any(|(e, _)| is_key(e, k));
    let mut e: Vec<(Value, Value)> = Vec::new();
    mem::reserve_exact(&mut e, 4 + stored.len())?;
    e.push((Value::keyword_static("ns"), Value::symbol(&v.ns)));
    e.push((Value::keyword_static("name"), Value::symbol(&v.name)));
    if !held("arglists")
        && let Some(Value::Fn(c)) = &*v.root.borrow()
    {
        let mut lists = Vec::new();
        mem::reserve_exact(&mut lists, c.arities.len())?;
        for a in c.arities.iter() {
            lists.push(crate::forms::form_to_value(&crate::Form::Vector(a.params.clone()))?);
        }
        e.push((Value::keyword_static("arglists"), Value::list(lists)?));
    }
    if v.dynamic.get() && !held("dynamic") {
        e.push((Value::keyword_static("dynamic"), Value::Bool(true)));
    }
    e.extend(stored);
    Value::map(e)
}

/// `(reset-meta! ref m)`: the metadata of a var or an atom is now `m`. For a var, `:ns` and
/// `:name` are not stored (`meta` adds them), and `:dynamic` sets or clears the flag.
fn reset_meta(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [r, m] = args else {
        return Err(arity_err("reset-meta!", args.len()));
    };
    let map = match &*m {
        Value::Nil => None,
        Value::Map(mm) => Some(mm.clone()),
        other => {
            return Err(Error::Eval(format!(
                "{} cannot be cast to clojure.lang.IPersistentMap",
                type_name(other)
            )));
        }
    };
    match &*r {
        Value::Var(v) if !super::types::is_reduced(r) => {
            let mut e: Vec<(Value, Value)> = Vec::new();
            if let Some(mm) = &map {
                mem::reserve_exact(&mut e, mm.entries().len())?;
                e.extend(
                    mm.entries()
                        .iter()
                        .filter(|(k, _)| !is_key(k, "ns") && !is_key(k, "name"))
                        .cloned(),
                );
            }
            let dynamic = e
                .iter()
                .any(|(k, x)| is_key(k, "dynamic") && !matches!(x, Value::Nil | Value::Bool(false)));
            v.dynamic.set(dynamic);
            crate::forms::dynamic::set_meta(v, e)?;
        }
        Value::Atom(a) => {
            let a = a.clone();
            super::state::set_atom_meta(cx, &a, map)?;
        }
        other => {
            return Err(Error::Eval(format!(
                "{} cannot be cast to clojure.lang.IReference",
                type_name(other)
            )));
        }
    }
    Ok(core::mem::replace(m, Value::Nil))
}

/// `(with-meta x m)`: `x` with the map `m` (or none, for `nil`) as its metadata.
fn with_meta(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [x, m] = args else {
        return Err(arity_err("with-meta", args.len()));
    };
    let m: Meta = match m {
        Value::Nil => None,
        Value::Map(m) => Some(m.clone()),
        other => {
            return Err(Error::Eval(format!(
                "{} cannot be cast to clojure.lang.IPersistentMap",
                type_name(other)
            )));
        }
    };
    let kind = type_name(x);
    let x = core::mem::replace(x, Value::Nil);
    x.with_meta(m).unwrap_or_else(|| {
        Err(Error::Eval(format!(
            "with-meta: a {kind} cannot hold metadata here (DIVERGENCES 132)"
        )))
    })
}

/// `new` with the metadata of `old`, when `old` has some and `new` is a collection without any:
/// what `conj` `assoc` `dissoc` `disj` `into` and `empty` give back (CADR-0167 Decision 3).
#[inline(never)]
pub(crate) fn carry(old: &Value, new: Result<Value>) -> Result<Value> {
    // Taking the `Result` keeps the callers' frames as they were: they pass theirs through.
    let new = new?;
    let holds = matches!(
        new,
        Value::List(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_)
    );
    let new = match old.meta() {
        Some(m) if holds && new.meta().is_none() => {
            let m = m.clone();
            match new.with_meta(Some(m)) {
                Some(r) => r?,
                None => return Err(Error::Eval("metadata on a value that holds none".into())),
            }
        }
        _ => new,
    };
    // A record stays a record (CADR-0172): `conj`, `into` and `merge` onto it keep its type.
    match old.tag() {
        Some(t) if matches!((old, &new), (Value::Map(_), Value::Map(_))) && new.tag().is_none() => {
            let t = t.clone();
            new.with_tag(Some(t))
        }
        _ => Ok(new),
    }
}
