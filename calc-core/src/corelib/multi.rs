//! Multimethods and hierarchies (CORE-7 batch B10, CADR-0150), as Clojure 1.12 has them.
//!
//! **No new value type.** A hierarchy is the map Clojure uses
//! (`{:parents {} :descendants {} :ancestors {}}`). A multimethod is a closure that `defmulti`
//! (`forms::multi`) builds around an atom, its state: a map with `:name`, `:dispatch`, `:default`,
//! `:hierarchy` (nil for the global one, or a var or an atom that holds one), `:methods` and
//! `:prefers`. The closure's one arity is `[& " args"]`: a hidden name, so no user function looks
//! like a multimethod. Called with the sentinel (`plisp.multi/dispatch` itself) as its only
//! argument, it gives its state, which is how `get-method`, `methods` and the rest reach it.
//!
//! **The global hierarchy** lives in the `Env` (`Env::hierarchy`), as Clojure's lives in a var.
//! Maps and sets change through the core rows (`assoc`, `conj`, …, `call`), so their key rules and
//! memory checks apply unchanged. Dispatch has no cache: each call looks through the method table
//! (a few entries in an app), which is a divergence in speed only.
use super::{CoreFn, arity_err, errors};
use crate::eval::Cx;
use crate::printer::{print, print_bare};
use crate::{Error, Result, Value};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// The internal entry points `defmulti` and `defmethod` expand to.
const N_NEW: &str = "plisp.multi/new";
pub(crate) const N_DISPATCH: &str = "plisp.multi/dispatch";
const N_ADD: &str = "plisp.multi/add";

/// The hidden rest parameter of a multimethod's closure (`forms::multi`).
pub(crate) const ARGS: &str = " args";

macro_rules! row {
    ($name:expr, $f:ident) => {
        CoreFn { name: $name, f: $f }
    };
}

pub const FNS: &[CoreFn] = &[
    row!("make-hierarchy", make_hierarchy),
    row!("isa?", isa_q),
    row!("parents", parents),
    row!("ancestors", ancestors),
    row!("descendants", descendants),
    row!("derive", derive),
    row!("underive", underive),
    row!("get-method", get_method),
    row!("methods", methods),
    row!("remove-method", remove_method),
    row!("remove-all-methods", remove_all_methods),
    row!("prefer-method", prefer_method),
    row!("prefers", prefers_fn),
];

/// The `plisp.multi` native namespace: what the two macros expand to.
pub const NS_FNS: &[CoreFn] = &[row!(N_NEW, new), row!(N_DISPATCH, dispatch), row!(N_ADD, add)];

// ---- helpers ------------------------------------------------------------------------------------

fn kw(s: &str) -> Value {
    Value::keyword(s)
}

/// Call the public core row `name`.
fn call(cx: &mut Cx<'_>, name: &str, mut args: Vec<Value>) -> Result<Value> {
    let r = super::core(name).ok_or_else(|| Error::Eval(format!("Unable to resolve symbol: {name}")))?;
    cx.call(&Value::Builtin(r.name), &mut args)
}

fn get(m: &Value, k: &Value) -> Value {
    super::maps::get(m, k).unwrap_or(Value::Nil)
}

fn field(m: &Value, k: &str) -> Value {
    get(m, &kw(k))
}

fn items(s: &Value) -> Vec<Value> {
    match s {
        Value::Set(s) => s.items().to_vec(),
        _ => Vec::new(),
    }
}

fn contains(cx: &mut Cx<'_>, s: &Value, v: &Value) -> Result<bool> {
    if !matches!(s, Value::Set(_)) {
        return Ok(false);
    }
    Ok(matches!(call(cx, "contains?", vec![s.clone(), v.clone()])?, Value::Bool(true)))
}

fn empty_map() -> Result<Value> {
    Value::map(Vec::new())
}

fn empty_set() -> Result<Value> {
    Value::set(Vec::new())
}

/// `(not-empty s)` for a set or nil.
fn not_empty(s: Value) -> Value {
    match &s {
        Value::Set(d) if !d.items().is_empty() => s,
        _ => Value::Nil,
    }
}

/// An exception of `class` with `message`, thrown.
fn throw(cx: &mut Cx<'_>, class: &'static str, message: &str) -> Error {
    match errors::make(class, Value::string(message), Value::Nil, Value::Nil) {
        Ok(v) => errors::throw_value(cx.env(), v),
        Err(e) => e,
    }
}

/// How a dispatch value or a tag appears in a message: as `str` shows it.
fn shown(v: &Value) -> String {
    match v {
        Value::Str(_) => print_bare(v),
        _ => print(v),
    }
}

fn new_hierarchy() -> Result<Value> {
    Value::map(vec![
        (kw("parents"), empty_map()?),
        (kw("descendants"), empty_map()?),
        (kw("ancestors"), empty_map()?),
    ])
}

/// The global hierarchy, made on first use.
fn global(cx: &mut Cx<'_>) -> Result<Value> {
    let cell = cx.env().hierarchy();
    if matches!(*cell.borrow(), Value::Nil) {
        let h = new_hierarchy()?;
        *cell.borrow_mut() = h;
    }
    Ok(cell.borrow().clone())
}

fn set_global(cx: &mut Cx<'_>, h: Value) {
    let old = cx.env().hierarchy().replace(h);
    drop(old);
}

// ---- hierarchies --------------------------------------------------------------------------------

fn make_hierarchy(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if !args.is_empty() {
        return Err(arity_err("make-hierarchy", args.len()));
    }
    new_hierarchy()
}

/// How deep `isa?` (through nested vectors) and `prefers` (through parents) may recurse: these
/// rows recurse on the device stack, so a deep input is an error, not a stack overflow.
/// 16 levels of the two frames (about 150 B each, thumbv8m release) stay near 2.4 KB, which
/// `eval::COST_BUILTIN` does not count: keep it small.
const MAX_DEPTH: usize = 16;

fn too_deep() -> Error {
    Error::Eval("hierarchy or dispatch value nested too deeply".into())
}

fn isa(cx: &mut Cx<'_>, h: &Value, child: &Value, parent: &Value) -> Result<bool> {
    isa_at(cx, h, child, parent, 0)
}

fn isa_at(cx: &mut Cx<'_>, h: &Value, child: &Value, parent: &Value, depth: usize) -> Result<bool> {
    if depth > MAX_DEPTH {
        return Err(too_deep());
    }
    cx.step()?;
    if crate::seq::equiv(cx, child.clone(), parent.clone())? {
        return Ok(true);
    }
    let anc = get(&field(h, "ancestors"), child);
    if contains(cx, &anc, parent)? {
        return Ok(true);
    }
    if let (Value::Vector(c), Value::Vector(p)) = (child, parent)
        && c.items().len() == p.items().len()
    {
        for (a, b) in c.items().iter().zip(p.items()) {
            if !isa_at(cx, h, a, b, depth + 1)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    Ok(false)
}

fn isa_q(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let ok = match args {
        [c, p] => {
            let h = global(cx)?;
            isa(cx, &h, c, p)?
        }
        [h, c, p] => isa(cx, h, c, p)?,
        _ => return Err(arity_err("isa?", args.len())),
    };
    Ok(Value::Bool(ok))
}

/// `parents`, `ancestors`, `descendants`: `(not-empty (get (key h) tag))`.
fn relation(cx: &mut Cx<'_>, args: &mut [Value], key: &str, name: &str) -> Result<Value> {
    let (h, tag) = match args {
        [t] => (global(cx)?, t.clone()),
        [h, t] => (h.clone(), t.clone()),
        _ => return Err(arity_err(name, args.len())),
    };
    Ok(not_empty(get(&field(&h, key), &tag)))
}

fn parents(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    relation(cx, args, "parents", "parents")
}

fn ancestors(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    relation(cx, args, "ancestors", "ancestors")
}

fn descendants(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    relation(cx, args, "descendants", "descendants")
}

/// Clojure's `tf`: every `k` in `source` and `(sources source)` gets `target` and
/// `(targets target)` added to `(targets k)`.
fn tf(cx: &mut Cx<'_>, m: Value, source: &Value, sources: &Value, target: &Value, targets: &Value) -> Result<Value> {
    let mut ks = vec![source.clone()];
    ks.extend(items(&get(sources, source)));
    let mut adds = vec![target.clone()];
    adds.extend(items(&get(targets, target)));
    let mut m = m;
    for k in ks {
        let mut s = match get(targets, &k) {
            Value::Nil => empty_set()?,
            s => s,
        };
        for a in &adds {
            s = call(cx, "conj", vec![s, a.clone()])?;
        }
        m = call(cx, "assoc", vec![m, k, s])?;
    }
    Ok(m)
}

fn derive_in(cx: &mut Cx<'_>, h: Value, tag: &Value, parent: &Value) -> Result<Value> {
    if crate::seq::equiv(cx, tag.clone(), parent.clone())? {
        return Err(throw(cx, "AssertionError", "Assert failed: (not= tag parent)"));
    }
    let tp = field(&h, "parents");
    let td = field(&h, "descendants");
    let ta = field(&h, "ancestors");
    if contains(cx, &get(&tp, tag), parent)? {
        return Ok(h);
    }
    if contains(cx, &get(&ta, tag), parent)? {
        let m = format!("{} already has {} as ancestor", shown(tag), shown(parent));
        return Err(throw(cx, "Exception", &m));
    }
    if contains(cx, &get(&ta, parent), tag)? {
        let m = format!("Cyclic derivation: {} has {} as ancestor", shown(parent), shown(tag));
        return Err(throw(cx, "Exception", &m));
    }
    let ps = match get(&tp, tag) {
        Value::Nil => empty_set()?,
        s => s,
    };
    let ps = call(cx, "conj", vec![ps, parent.clone()])?;
    let tp = call(cx, "assoc", vec![tp, tag.clone(), ps])?;
    let ta2 = tf(cx, ta.clone(), tag, &td, parent, &ta)?;
    let td2 = tf(cx, td.clone(), parent, &ta, tag, &td)?;
    Value::map(vec![(kw("parents"), tp), (kw("ancestors"), ta2), (kw("descendants"), td2)])
}

/// JVM Clojure asserts that the global forms get namespaced names; Babashka, which the app
/// runner and the oracle use, does not, and neither does p'lisp (DIVERGENCES).
fn derive(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [t, p] => {
            let h = global(cx)?;
            let h = derive_in(cx, h, t, p)?;
            set_global(cx, h);
            Ok(Value::Nil)
        }
        [h, t, p] => derive_in(cx, h.clone(), t, p),
        _ => Err(arity_err("derive", args.len())),
    }
}

fn underive_in(cx: &mut Cx<'_>, h: Value, tag: &Value, parent: &Value) -> Result<Value> {
    let pm = field(&h, "parents");
    let cp = get(&pm, tag);
    if !contains(cx, &cp, parent)? {
        return Ok(h);
    }
    let cp = call(cx, "disj", vec![cp, parent.clone()])?;
    let pm = if items(&cp).is_empty() {
        call(cx, "dissoc", vec![pm, tag.clone()])?
    } else {
        call(cx, "assoc", vec![pm, tag.clone(), cp])?
    };
    let pairs: Vec<(Value, Value)> = match &pm {
        Value::Map(m) => m.entries().to_vec(),
        _ => Vec::new(),
    };
    let mut out = new_hierarchy()?;
    for (k, ps) in pairs {
        for p in items(&ps) {
            out = derive_in(cx, out, &k, &p)?;
        }
    }
    Ok(out)
}

fn underive(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [t, p] => {
            let h = global(cx)?;
            let h = underive_in(cx, h, t, p)?;
            set_global(cx, h);
            Ok(Value::Nil)
        }
        [h, t, p] => underive_in(cx, h.clone(), t, p),
        _ => Err(arity_err("underive", args.len())),
    }
}

// ---- multimethods -------------------------------------------------------------------------------

/// `(plisp.multi/new 'name dispatch-fn default hierarchy)`: a new state atom.
fn new(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [name, f, default, h] = args else {
        return Err(arity_err(N_NEW, args.len()));
    };
    if !matches!(h, Value::Nil | Value::Atom(_) | Value::Var(_)) {
        let m = format!("{} cannot be cast to clojure.lang.IRef", print(h));
        return Err(throw(cx, "ClassCastException", &m));
    }
    let m = Value::map(vec![
        (kw("name"), name.clone()),
        (kw("dispatch"), f.clone()),
        (kw("default"), default.clone()),
        (kw("hierarchy"), h.clone()),
        (kw("methods"), empty_map()?),
        (kw("prefers"), empty_map()?),
    ])?;
    Ok(Value::atom(m))
}

fn deref(v: &Value) -> Value {
    match v {
        Value::Atom(a) => a.borrow().clone(),
        Value::Var(v) => v.root.borrow().clone().unwrap_or(Value::Nil),
        other => other.clone(),
    }
}

fn hierarchy_of(cx: &mut Cx<'_>, state: &Value) -> Result<Value> {
    match field(state, "hierarchy") {
        Value::Nil => global(cx),
        r @ (Value::Atom(_) | Value::Var(_)) => Ok(deref(&r)),
        other => {
            let m = format!("{} cannot be cast to clojure.lang.IDeref", print(&other));
            Err(throw(cx, "ClassCastException", &m))
        }
    }
}

fn name_of(state: &Value) -> String {
    let n = field(state, "name");
    let s = print_bare(&n);
    match s.rsplit_once('/') {
        Some((_, n)) if !n.is_empty() => n.into(),
        _ => s,
    }
}

/// `prefers` of MultiFn: x is preferred to y in `table`, directly or through parents.
fn prefers(cx: &mut Cx<'_>, h: &Value, table: &Value, x: &Value, y: &Value) -> Result<bool> {
    prefers_at(cx, h, table, x, y, 0)
}

fn prefers_at(cx: &mut Cx<'_>, h: &Value, table: &Value, x: &Value, y: &Value, depth: usize) -> Result<bool> {
    if depth > MAX_DEPTH {
        return Err(too_deep());
    }
    cx.step()?;
    if contains(cx, &get(table, x), y)? {
        return Ok(true);
    }
    for p in items(&get(&field(h, "parents"), y)) {
        if prefers_at(cx, h, table, x, &p, depth + 1)? {
            return Ok(true);
        }
    }
    for p in items(&get(&field(h, "parents"), x)) {
        if prefers_at(cx, h, table, &p, y, depth + 1)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn dominates(cx: &mut Cx<'_>, h: &Value, table: &Value, x: &Value, y: &Value) -> Result<bool> {
    Ok(prefers(cx, h, table, x, y)? || isa(cx, h, x, y)?)
}

/// The method for dispatch value `dv`, as `MultiFn.getMethod` finds it.
fn find(cx: &mut Cx<'_>, state: &Value, dv: &Value) -> Result<Value> {
    let h = hierarchy_of(cx, state)?;
    let table = field(state, "prefers");
    let entries: Vec<(Value, Value)> = match field(state, "methods") {
        Value::Map(m) => m.entries().to_vec(),
        _ => Vec::new(),
    };
    let mut best: Option<(Value, Value)> = None;
    for (k, f) in entries {
        if !isa(cx, &h, dv, &k)? {
            continue;
        }
        let take = match &best {
            None => true,
            Some((bk, _)) => dominates(cx, &h, &table, &k, bk)?,
        };
        if take {
            best = Some((k.clone(), f));
        }
        let bk = best.as_ref().map(|b| b.0.clone()).unwrap_or(Value::Nil);
        if !dominates(cx, &h, &table, &bk, &k)? {
            let m = format!(
                "Multiple methods in multimethod '{}' match dispatch value: {} -> {} and {}, and neither is preferred",
                name_of(state),
                shown(dv),
                shown(&k),
                shown(&bk)
            );
            return Err(throw(cx, "IllegalArgumentException", &m));
        }
    }
    if let Some((_, f)) = best {
        return Ok(f);
    }
    Ok(get(&field(state, "methods"), &field(state, "default")))
}

/// The multimethod's closure body: `(plisp.multi/dispatch state args)`.
fn dispatch(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [state, rest] = args else {
        return Err(arity_err(N_DISPATCH, args.len()));
    };
    let mut xs = crate::seq::to_vec(cx, core::mem::replace(rest, Value::Nil))?;
    if let [Value::Builtin(s)] = xs.as_slice()
        && *s == N_DISPATCH
    {
        return Ok(state.clone());
    }
    let m = method_for(cx, state, &xs)?;
    cx.call(&m, &mut xs)
}

/// The method for one call. Out of line, so a recursive multimethod's `dispatch` frame (on the
/// stack once per level) stays inside `eval::BUILTIN_FRAME`; `find`'s large frame is gone
/// before the method runs.
// Measured 2026-11-26 (thumbv8m release): `dispatch` 128 B, `method_for` with `find` 224 B.
#[inline(never)]
fn method_for(cx: &mut Cx<'_>, state: &Value, xs: &[Value]) -> Result<Value> {
    let st = deref(state);
    let f = field(&st, "dispatch");
    let mut dargs = xs.to_vec();
    let dv = cx.call(&f, &mut dargs)?;
    match find(cx, &st, &dv)? {
        Value::Nil => {
            let m = format!("No method in multimethod '{}' for dispatch value: {}", name_of(&st), shown(&dv));
            Err(throw(cx, "IllegalArgumentException", &m))
        }
        m => Ok(m),
    }
}

/// True for a multimethod's closure (the parameter vector `[&  args]`, see the module comment).
pub(crate) fn is_multi(v: &Value) -> bool {
    match v {
        Value::Fn(c) => {
            c.arities.len() == 1
                && matches!(&*c.arities[0].params, [crate::Form::Symbol(a), crate::Form::Symbol(b)]
                    if &**a == "&" && &**b == ARGS)
        }
        _ => false,
    }
}

/// The state atom of multimethod `mf`, or the error Clojure gives for something else.
fn state_of(cx: &mut Cx<'_>, mf: &Value) -> Result<Value> {
    if !is_multi(mf) {
        let m = format!("{} cannot be cast to clojure.lang.MultiFn", print(mf));
        return Err(throw(cx, "ClassCastException", &m));
    }
    let mut a = [Value::Builtin(N_DISPATCH)];
    cx.call(mf, &mut a)
}

fn swap_field(cx: &mut Cx<'_>, atom: &Value, key: &str, v: Value) -> Result<()> {
    let st = deref(atom);
    let st = call(cx, "assoc", vec![st, kw(key), v])?;
    if let Value::Atom(a) = atom {
        let old = a.replace(st);
        drop(old);
    }
    Ok(())
}

/// `(plisp.multi/add mf dv f)`: `defmethod`.
fn add(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [mf, dv, f] = args else {
        return Err(arity_err(N_ADD, args.len()));
    };
    let atom = state_of(cx, mf)?;
    let ms = field(&deref(&atom), "methods");
    let ms = call(cx, "assoc", vec![ms, dv.clone(), f.clone()])?;
    swap_field(cx, &atom, "methods", ms)?;
    Ok(mf.clone())
}

fn get_method(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [mf, dv] = args else {
        return Err(arity_err("get-method", args.len()));
    };
    let atom = state_of(cx, mf)?;
    find(cx, &deref(&atom), dv)
}

fn methods(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [mf] = args else {
        return Err(arity_err("methods", args.len()));
    };
    let atom = state_of(cx, mf)?;
    Ok(field(&deref(&atom), "methods"))
}

fn prefers_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [mf] = args else {
        return Err(arity_err("prefers", args.len()));
    };
    let atom = state_of(cx, mf)?;
    Ok(field(&deref(&atom), "prefers"))
}

fn remove_method(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [mf, dv] = args else {
        return Err(arity_err("remove-method", args.len()));
    };
    let atom = state_of(cx, mf)?;
    let ms = field(&deref(&atom), "methods");
    let ms = call(cx, "dissoc", vec![ms, dv.clone()])?;
    swap_field(cx, &atom, "methods", ms)?;
    Ok(mf.clone())
}

fn remove_all_methods(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [mf] = args else {
        return Err(arity_err("remove-all-methods", args.len()));
    };
    let atom = state_of(cx, mf)?;
    swap_field(cx, &atom, "methods", empty_map()?)?;
    swap_field(cx, &atom, "prefers", empty_map()?)?;
    Ok(mf.clone())
}

fn prefer_method(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [mf, x, y] = args else {
        return Err(arity_err("prefer-method", args.len()));
    };
    let atom = state_of(cx, mf)?;
    let st = deref(&atom);
    let h = hierarchy_of(cx, &st)?;
    let table = field(&st, "prefers");
    if prefers(cx, &h, &table, y, x)? {
        let m = format!(
            "Preference conflict in multimethod '{}': {} is already preferred to {}",
            name_of(&st),
            shown(y),
            shown(x)
        );
        return Err(throw(cx, "IllegalStateException", &m));
    }
    let s = match get(&table, x) {
        Value::Nil => empty_set()?,
        s => s,
    };
    let s = call(cx, "conj", vec![s, y.clone()])?;
    let table = call(cx, "assoc", vec![table, x.clone(), s])?;
    swap_field(cx, &atom, "prefers", table)?;
    Ok(mf.clone())
}
