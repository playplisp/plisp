//! State (CORE-7 batch B5, `docs/workstreams/WS-RT/clojure-core-coverage.md` §2): `swap-vals!`
//! `reset-vals!` `compare-and-set!` `add-watch` `remove-watch` `set-validator!` `get-validator`
//! `volatile!` `volatile?` `vswap!` `vreset!` `delay?` `force` `realized?`, and `plisp.state/delay`,
//! what the `delay` macro (`forms::state`) calls.
//!
//! Every store into an atom (`reset!`, `swap!` and the rows here) goes through `store`: the
//! validator first, then the store, then the watches. An atom's watches and validator live in a
//! list on the `Env` (`Env::watched`), not in the atom, so an atom without them costs no more heap.
//! The list holds the atom, so an atom with a watch or a validator lives until both are removed
//! (DIVERGENCES 126).
//!
//! A delay whose body throws stays pending, and the next `deref` runs the body again (Clojure keeps
//! the exception and throws it again; DIVERGENCES 127).
use super::{CoreFn, arity_err, errors};
use crate::eval::Cx;
use crate::value::{AtomCell, Gc, Obj, Place, PlaceKind};
use crate::{Error, Result, Value, mem, seq};
use alloc::format;
use alloc::vec::Vec;
use core::cell::RefCell;

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("swap-vals!", swap_vals),
    row!("reset-vals!", reset_vals),
    row!("compare-and-set!", compare_and_set),
    row!("add-watch", add_watch),
    row!("remove-watch", remove_watch),
    row!("set-validator!", set_validator),
    row!("get-validator", get_validator),
    row!("volatile!", volatile),
    row!("volatile?", volatile_q),
    row!("vswap!", vswap),
    row!("vreset!", vreset),
    row!("delay?", delay_q),
    row!("force", force),
    row!("realized?", realized_q),
];

/// The `plisp.state` namespace: what the `delay` macro expands to.
pub const NS_FNS: &[CoreFn] = &[row!("plisp.state/delay", make_delay)];

/// The frames past `eval::BUILTIN_FRAME` (thumbv8m release, measured 2026-11-26) from a store
/// to the call of a watch, `store_watched` + `notify` = 112 + 280 B, and of a validator,
/// `store_watched` + `check` = 112 + 136 B, in 64-byte units, rounded up.
const COST_WATCH: usize = 7;
const COST_CHECK: usize = 4;

/// An atom with watches or a validator.
#[derive(Debug)]
pub struct Watched {
    atom: Gc<AtomCell>,
    /// `(key f)` pairs, in the order they were added; keys unique by `=`.
    watches: Vec<(Value, Value)>,
    /// A function, or nil.
    validator: Value,
    /// The atom's metadata (`:meta`, `reset-meta!`; CADR-0167 Decision 7).
    meta: crate::value::Meta,
}

fn throw(cx: &mut Cx<'_>, class: &'static str, message: &str) -> Error {
    match errors::make(class, Value::string(message), Value::Nil, Value::Nil) {
        Ok(v) => errors::throw_value(cx.env(), v),
        Err(e) => e,
    }
}

fn not_a(v: &Value, class: &str) -> Error {
    Error::Eval(format!("{} cannot be cast to {class}", seq::type_name(v)))
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

fn atom_of<'a>(v: &'a Value) -> Result<&'a Gc<AtomCell>> {
    match v {
        Value::Atom(a) => Ok(a),
        other => Err(not_a(other, "clojure.lang.IAtom")),
    }
}

fn validator_of(cx: &Cx<'_>, a: &Gc<AtomCell>) -> Value {
    let t = cx.env().watched().borrow();
    t.iter().find(|w| Gc::ptr_eq(&w.atom, a)).map_or(Value::Nil, |w| w.validator.clone())
}

/// Call the validator `f` on `v`: an error unless it gives a true value.
#[inline(never)]
fn check(cx: &mut Cx<'_>, f: &Value, v: &Value) -> Result<()> {
    if matches!(f, Value::Nil) {
        return Ok(());
    }
    if truthy(&cx.deeper(COST_CHECK)?.call(f, &mut [v.clone()])?) {
        Ok(())
    } else {
        Err(throw(cx, "IllegalStateException", "Invalid reference state"))
    }
}

/// Store `new` into `a`: the validator, the store, then the watches. Gives the old value. The atom
/// keeps its value when the validator refuses or the heap is low (§18.4: clone, check, store).
/// The plain store is inline and small; an atom with watches or a validator takes `store_watched`.
pub(crate) fn store(cx: &mut Cx<'_>, a: &Gc<AtomCell>, new: &Value) -> Result<Value> {
    if !cx.env().watched().borrow().is_empty() {
        return store_watched(cx, a, new);
    }
    let stored = new.clone();
    if mem::low() {
        return Err(Error::OutOfMemory);
    }
    Ok(core::mem::replace(&mut *a.borrow_mut(), stored))
}

#[inline(never)]
fn store_watched(cx: &mut Cx<'_>, a: &Gc<AtomCell>, new: &Value) -> Result<Value> {
    let f = validator_of(cx, a);
    check(cx, &f, new)?;
    let stored = new.clone();
    if mem::low() {
        return Err(Error::OutOfMemory);
    }
    let old = core::mem::replace(&mut *a.borrow_mut(), stored);
    notify(cx, a, &old, new)?;
    Ok(old)
}

/// Call each watch of `a` as `(f key atom old new)`. The list is read again before each call, so a
/// watch that adds or removes watches does not break the walk.
#[inline(never)]
fn notify(cx: &mut Cx<'_>, a: &Gc<AtomCell>, old: &Value, new: &Value) -> Result<()> {
    let mut i = 0;
    loop {
        let w = {
            let t = cx.env().watched().borrow();
            t.iter().find(|w| Gc::ptr_eq(&w.atom, a)).and_then(|w| w.watches.get(i).cloned())
        };
        let Some((k, f)) = w else {
            return Ok(());
        };
        // On the heap, not the stack: this frame is on the path to every watch.
        let mut args: Vec<Value> = Vec::new();
        mem::reserve_exact(&mut args, 4)?;
        args.extend([k, Value::Atom(a.clone()), old.clone(), new.clone()]);
        cx.deeper(COST_WATCH)?.call(&f, &mut args)?;
        i += 1;
    }
}

/// `(swap! a f & args)` and `swap-vals!`: the old and the new value.
pub(crate) fn swap_in(cx: &mut Cx<'_>, args: &mut [Value], name: &str) -> Result<(Value, Value)> {
    let [a, f, extra @ ..] = args else {
        return Err(arity_err(name, args.len()));
    };
    let a = atom_of(a)?.clone();
    let cur = a.borrow().clone();
    let mut call_args: Vec<Value> = Vec::new();
    mem::reserve_exact(&mut call_args, extra.len() + 1)?;
    call_args.push(cur);
    call_args.extend(extra.iter_mut().map(|v| core::mem::replace(v, Value::Nil)));
    let new = cx.call(f, &mut call_args)?;
    let old = store(cx, &a, &new)?;
    Ok((old, new))
}

/// `(atom x & {:validator f :meta m})`. The metadata is dropped (values carry none yet).
pub(crate) fn make_atom(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v, opts @ ..] = args else {
        return Err(arity_err("atom", 0));
    };
    if opts.len() % 2 != 0 {
        return Err(arity_err("atom", args.len()));
    }
    let mut validator = Value::Nil;
    let mut meta = Value::Nil;
    for pair in opts.chunks(2) {
        match &pair[0] {
            Value::Keyword(k) if &**k == "validator" => validator = pair[1].clone(),
            Value::Keyword(k) if &**k == "meta" => match &pair[1] {
                Value::Map(_) | Value::Nil => meta = pair[1].clone(),
                other => {
                    return Err(Error::Eval(format!(
                        "{} cannot be cast to clojure.lang.IPersistentMap",
                        crate::seq::type_name(other)
                    )));
                }
            },
            other => return Err(Error::Eval(format!("atom has no option {}", crate::printer::print(other)))),
        }
    }
    check(cx, &validator, v)?;
    let atom = Value::atom(core::mem::replace(v, Value::Nil));
    if !matches!(validator, Value::Nil) {
        #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
        let Value::Atom(a) = &atom else { unreachable!() };
        entry(cx, a, |w| w.validator = validator)?;
    }
    if let Value::Map(m) = meta
        && let Value::Atom(a) = &atom
    {
        entry(cx, a, |w| w.meta = Some(m))?;
    }
    Ok(atom)
}

/// Change the list entry of `a` (made if missing), then drop it if it holds nothing.
fn entry(cx: &mut Cx<'_>, a: &Gc<AtomCell>, f: impl FnOnce(&mut Watched)) -> Result<()> {
    let mut t = cx.env().watched().borrow_mut();
    let i = match t.iter().position(|w| Gc::ptr_eq(&w.atom, a)) {
        Some(i) => i,
        None => {
            mem::reserve(&mut *t, 1)?;
            t.push(Watched {
                atom: a.clone(),
                watches: Vec::new(),
                validator: Value::Nil,
                meta: None,
            });
            t.len() - 1
        }
    };
    f(&mut t[i]);
    if t[i].watches.is_empty() && matches!(t[i].validator, Value::Nil) && t[i].meta.is_none() {
        t.swap_remove(i);
    }
    Ok(())
}

fn vector2(a: Value, b: Value) -> Result<Value> {
    let mut v = mem::with_capacity(2)?;
    v.push(a);
    v.push(b);
    Value::vector(v)
}

fn swap_vals(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (old, new) = swap_in(cx, args, "swap-vals!")?;
    vector2(old, new)
}

fn reset_vals(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [a, v] = args else {
        return Err(arity_err("reset-vals!", args.len()));
    };
    let a = atom_of(a)?.clone();
    let old = store(cx, &a, v)?;
    vector2(old, core::mem::replace(v, Value::Nil))
}

/// `(compare-and-set! a old new)`: stores `new` only when the value is `old` itself (`identical?`).
fn compare_and_set(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [a, old, new] = args else {
        return Err(arity_err("compare-and-set!", args.len()));
    };
    let a = atom_of(a)?.clone();
    // As Clojure: the validator sees `new` before the compare, so an invalid `new` throws even
    // when the compare would fail.
    let f = validator_of(cx, &a);
    check(cx, &f, new)?;
    if !super::cmp::same(&a.borrow(), old) {
        return Ok(Value::Bool(false));
    }
    store(cx, &a, new)?;
    Ok(Value::Bool(true))
}

fn add_watch(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [a, k, f] = args else {
        return Err(arity_err("add-watch", args.len()));
    };
    let at = atom_of(a)?.clone();
    let (k, f) = (k.clone(), f.clone());
    {
        // Room for the pair first, so that `entry` cannot fail half done.
        let t = cx.env().watched().borrow();
        let n = t.iter().find(|w| Gc::ptr_eq(&w.atom, &at)).map_or(0, |w| w.watches.len());
        mem::check((n + 1) * core::mem::size_of::<(Value, Value)>())?;
    }
    entry(cx, &at, |w| match w.watches.iter_mut().find(|(wk, _)| wk.equiv(&k)) {
        Some(slot) => slot.1 = f,
        None => w.watches.push((k, f)),
    })?;
    Ok(a.clone())
}

fn remove_watch(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [a, k] = args else {
        return Err(arity_err("remove-watch", args.len()));
    };
    let at = atom_of(a)?.clone();
    if cx.env().watched().borrow().iter().any(|w| Gc::ptr_eq(&w.atom, &at)) {
        entry(cx, &at, |w| w.watches.retain(|(wk, _)| !wk.equiv(k)))?;
    }
    Ok(a.clone())
}

/// `(set-validator! a f)`: checks the value the atom holds now, then keeps `f` (nil removes it).
fn set_validator(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [a, f] = args else {
        return Err(arity_err("set-validator!", args.len()));
    };
    let at = atom_of(a)?.clone();
    let cur = at.borrow().clone();
    check(cx, f, &cur)?;
    let f = f.clone();
    let has = cx.env().watched().borrow().iter().any(|w| Gc::ptr_eq(&w.atom, &at));
    if has || !matches!(f, Value::Nil) {
        entry(cx, &at, |w| w.validator = f)?;
    }
    Ok(Value::Nil)
}

fn get_validator(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [a] = args else {
        return Err(arity_err("get-validator", args.len()));
    };
    let at = atom_of(a)?;
    Ok(validator_of(cx, at))
}

fn place(kind: PlaceKind, v: Value) -> Result<Value> {
    mem::check(core::mem::size_of::<Obj>() + 16)?;
    Ok(Value::Obj(Gc::new(Obj::Place(Place { kind: core::cell::Cell::new(kind), slot: RefCell::new(v) }))))
}

/// The volatile or delay `v` holds, if it is one.
pub(crate) fn place_of(v: &Value) -> Option<&Place> {
    match v {
        Value::Obj(o) => match &**o {
            Obj::Place(p) => Some(p),
            _ => None,
        },
        _ => None,
    }
}

fn is_volatile(v: &Value) -> bool {
    place_of(v).is_some_and(|p| p.kind.get() == PlaceKind::Volatile)
}

fn is_delay(v: &Value) -> bool {
    place_of(v).is_some_and(|p| p.kind.get() != PlaceKind::Volatile)
}

/// `deref` of a volatile (its value) or a delay (forced first).
#[inline(never)]
pub(crate) fn deref_place(cx: &mut Cx<'_>, p: &Place) -> Result<Value> {
    match p.kind.get() {
        PlaceKind::Volatile | PlaceKind::Done => Ok(p.slot.borrow().clone()),
        PlaceKind::Running => Err(Error::Eval("delay forced inside its own realisation".into())),
        PlaceKind::Pending => {
            let f = p.slot.borrow().clone();
            p.kind.set(PlaceKind::Running);
            let v = match cx.call(&f, &mut []) {
                Ok(v) => v,
                Err(e) => {
                    p.kind.set(PlaceKind::Pending);
                    return Err(e);
                }
            };
            let stored = v.clone();
            if mem::low() {
                p.kind.set(PlaceKind::Pending);
                return Err(Error::OutOfMemory);
            }
            // The thunk is dropped here, after the borrow ends.
            let thunk = core::mem::replace(&mut *p.slot.borrow_mut(), stored);
            p.kind.set(PlaceKind::Done);
            drop(thunk);
            Ok(v)
        }
    }
}

fn volatile(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [v] => place(PlaceKind::Volatile, core::mem::replace(v, Value::Nil)),
        _ => Err(arity_err("volatile!", args.len())),
    }
}

fn volatile_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [v] => Ok(Value::Bool(is_volatile(v))),
        _ => Err(arity_err("volatile?", args.len())),
    }
}

fn volatile_arg<'a>(v: &'a Value) -> Result<&'a Place> {
    match place_of(v) {
        Some(p) if p.kind.get() == PlaceKind::Volatile => Ok(p),
        _ => Err(not_a(v, "clojure.lang.Volatile")),
    }
}

fn set_place(p: &Place, v: &Value) -> Result<()> {
    let stored = v.clone();
    if mem::low() {
        return Err(Error::OutOfMemory);
    }
    let old = core::mem::replace(&mut *p.slot.borrow_mut(), stored);
    drop(old);
    Ok(())
}

fn vreset(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [vol, v] = args else {
        return Err(arity_err("vreset!", args.len()));
    };
    set_place(volatile_arg(vol)?, v)?;
    Ok(core::mem::replace(v, Value::Nil))
}

/// `(vswap! vol f & args)`: a function here (a macro in Clojure).
fn vswap(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [vol, f, extra @ ..] = args else {
        return Err(arity_err("vswap!", args.len()));
    };
    let cur = volatile_arg(vol)?.slot.borrow().clone();
    let mut call_args: Vec<Value> = Vec::new();
    mem::reserve_exact(&mut call_args, extra.len() + 1)?;
    call_args.push(cur);
    call_args.extend(extra.iter_mut().map(|v| core::mem::replace(v, Value::Nil)));
    let new = cx.call(f, &mut call_args)?;
    set_place(volatile_arg(vol)?, &new)?;
    Ok(new)
}

fn make_delay(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [f] => place(PlaceKind::Pending, core::mem::replace(f, Value::Nil)),
        _ => Err(arity_err("plisp.state/delay", args.len())),
    }
}

fn delay_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [v] => Ok(Value::Bool(is_delay(v))),
        _ => Err(arity_err("delay?", args.len())),
    }
}

/// `(force x)`: a delay's value, or `x` itself.
fn force(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [v] if is_delay(v) => {
            let v = core::mem::replace(v, Value::Nil);
            match place_of(&v) {
                Some(place) => deref_place(cx, place),
                None => Ok(v), // `is_delay` held a line above, so this is not reached
            }
        }
        [v] => Ok(core::mem::replace(v, Value::Nil)),
        _ => Err(arity_err("force", args.len())),
    }
}

/// `(realized? x)`: of a delay, whether it was forced; of a lazy seq, whether its first step ran.
fn realized_q(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [v] if is_delay(v) => Ok(Value::Bool(place_of(v).is_some_and(|p| p.kind.get() == PlaceKind::Done))),
        [Value::Lazy(l)] => Ok(Value::Bool(!matches!(
            l.cell.try_borrow().as_deref(),
            Ok(crate::value::LazyState::Pending { .. } | crate::value::LazyState::Running) | Err(_)
        ))),
        [v] => Err(not_a(v, "clojure.lang.IPending")),
        _ => Err(arity_err("realized?", args.len())),
    }
}

/// The metadata of atom `a` (CADR-0167 Decision 7).
pub(crate) fn atom_meta(cx: &Cx<'_>, a: &Gc<AtomCell>) -> crate::value::Meta {
    let t = cx.env().watched().borrow();
    t.iter().find(|w| Gc::ptr_eq(&w.atom, a)).and_then(|w| w.meta.clone())
}

/// Replace the metadata of atom `a`.
pub(crate) fn set_atom_meta(cx: &mut Cx<'_>, a: &Gc<AtomCell>, m: crate::value::Meta) -> Result<()> {
    entry(cx, a, |w| w.meta = m)
}
