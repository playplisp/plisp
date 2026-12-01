//! Dynamic vars (CORE-7 batch B8, CADR-0166): `(def ^:dynamic *x* …)`, `binding`, `var`
//! (`#'x`), `set!` and `with-redefs`.
//!
//! The reader turns `(def ^:dynamic name …)` (and `defonce`, `declare`) into
//! `(" dynamic" [name] (def name …))`: a hidden head (a leading space), which runs the `def` and
//! sets the var's `dynamic` flag. `binding` pushes
//! one frame per var on the `Env`'s binding stack, runs its body, and pops the frames on every
//! way out (a value, an error, a cancel); a read of a dynamic var looks there first
//! (`Env::var_value`).
use super::{FormDef, FormFn, Tail, err};
use crate::eval::Cx;
use crate::value::{Gc, Locals, StoredMeta, Var};
use crate::{Error, Form, Result, Value, mem};
use alloc::format;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[
    FormDef {
        name: " dynamic",
        f: FormFn::Special(sf_dynamic),
        shadowable: false,
        cost: COST_DYNAMIC,
    },
    FormDef {
        name: "binding",
        f: FormFn::Special(sf_binding),
        shadowable: true,
        cost: COST_BINDING,
    },
    FormDef {
        name: "set!",
        f: FormFn::Special(sf_set),
        shadowable: true,
        cost: COST_SET,
    },
    FormDef {
        name: "with-redefs",
        f: FormFn::Macro(expand_with_redefs),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "with-bindings",
        f: FormFn::Macro(expand_with_bindings),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "bound-fn",
        f: FormFn::Macro(expand_bound_fn),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "with-local-vars",
        f: FormFn::Macro(expand_with_local_vars),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "var",
        f: FormFn::Special(sf_var),
        shadowable: true,
        cost: 0,
    },
];

// Row costs in 64-byte units (see `forms/mod.rs`), measured on thumbv8m release (register
// pushes + `sub sp`).
/// `sf_dynamic` down to its `cx.eval` of the `def` form (which pays its own cost).
const COST_DYNAMIC: usize = 2;
/// `sf_binding` 128 B + `run` 104 B = 232 B down to the `cx.eval` of a body form → 4 units.
const COST_BINDING: usize = 4;

/// `sf_set` 104 B down to its `cx.eval` of the value.
const COST_SET: usize = 2;
/// As `forms::multi::COST_MACRO`: `expand_with_redefs` is 120 B and calls nothing deep.
const COST_MACRO: usize = 9;

/// `(set! v expr)`: the innermost `binding` frame of the var `v` becomes the value of `expr`.
fn sf_set<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let [Form::Symbol(s), expr] = args else {
        return err("set! requires a var and a value");
    };
    if crate::eval::is_local(s, locals) {
        return Err(Error::Eval(format!("Cannot assign to non-mutable: {s}")));
    }
    let var = var_of(cx, s)?;
    let v = cx.eval(expr, locals)?;
    crate::corelib::vars::set_bound(cx, &var, v).map(Tail::Value)
}

/// `(with-redefs [a va …] body…)` →
/// `(with-redefs-fn (hash-map (var a) va …) (fn* [] body…))`, as Clojure.
fn st(s: &'static str) -> Form {
    Form::Symbol(crate::value::Text::from_static(s))
}

/// `(head items…)`, counted by `mem`.
fn call_of(head: &'static str, items: &[Form]) -> Result<Form> {
    let mut v: Vec<Form> = Vec::new();
    mem::reserve_exact(&mut v, items.len() + 1)?;
    v.push(st(head));
    v.extend_from_slice(items);
    Ok(Form::List(v.into()))
}

/// `(fn* [] body…)`.
fn thunk(body: &[Form]) -> Result<Form> {
    let mut v: Vec<Form> = Vec::new();
    mem::reserve_exact(&mut v, body.len() + 2)?;
    v.push(st("fn*"));
    v.push(Form::Vector(Vec::new().into()));
    v.extend_from_slice(body);
    Ok(Form::List(v.into()))
}

/// `(with-bindings {#'*a* 1} body…)` → `(with-bindings* {…} (fn* [] body…))`.
fn expand_with_bindings(args: &[Form]) -> Result<Form> {
    let Some((m, body)) = args.split_first() else {
        return err("with-bindings requires a map of vars");
    };
    call_of("clojure.core/with-bindings*", &[m.clone(), thunk(body)?])
}

/// `(bound-fn name? [params] body…)` → `(bound-fn* (fn name? [params] body…))`.
fn expand_bound_fn(args: &[Form]) -> Result<Form> {
    call_of("clojure.core/bound-fn*", &[call_of("clojure.core/fn", args)?])
}

/// `(with-local-vars [x 1 y 2] body…)` → `(let [x (plisp.vars/local 'x) y …]
/// (with-bindings* (hash-map x 1 y 2) (fn* [] body…)))`.
fn expand_with_local_vars(args: &[Form]) -> Result<Form> {
    let Some((Form::Vector(pairs), body)) = args.split_first() else {
        return err("with-local-vars requires a vector for its binding");
    };
    if pairs.len() % 2 != 0 {
        return err("with-local-vars requires an even number of forms in binding vector");
    }
    let mut names: Vec<Form> = Vec::new();
    mem::reserve_exact(&mut names, pairs.len())?;
    let mut map: Vec<Form> = Vec::new();
    mem::reserve_exact(&mut map, pairs.len())?;
    for pair in pairs.chunks(2) {
        if !matches!(&pair[0], Form::Symbol(s) if !s.contains('/')) {
            return err("with-local-vars requires a simple symbol for each var");
        }
        names.push(pair[0].clone());
        names.push(call_of("plisp.vars/local", &[call_of("quote", &[pair[0].clone()])?])?);
        map.push(pair[0].clone());
        map.push(pair[1].clone());
    }
    let inner = call_of(
        "clojure.core/with-bindings*",
        &[call_of("clojure.core/hash-map", &map)?, thunk(body)?],
    )?;
    call_of("clojure.core/let", &[Form::Vector(names.into()), inner])
}

fn expand_with_redefs(args: &[Form]) -> Result<Form> {
    let Some((Form::Vector(pairs), body)) = args.split_first() else {
        return err("with-redefs requires a vector for its binding");
    };
    if pairs.len() % 2 != 0 {
        return err("with-redefs requires an even number of forms in binding vector");
    }
    let sym = |s: &'static str| Form::Symbol(crate::value::Text::from_static(s));
    let mut map: Vec<Form> = Vec::new();
    mem::reserve_exact(&mut map, pairs.len() + 1)?;
    map.push(sym("clojure.core/hash-map"));
    for pair in pairs.chunks(2) {
        let mut v: Vec<Form> = Vec::new();
        mem::reserve_exact(&mut v, 2)?;
        v.push(sym("clojure.core/var"));
        v.push(pair[0].clone());
        map.push(Form::List(v.into()));
        map.push(pair[1].clone());
    }
    let mut f: Vec<Form> = Vec::new();
    mem::reserve_exact(&mut f, body.len() + 2)?;
    f.push(sym("fn*"));
    f.push(Form::Vector(Vec::new().into()));
    f.extend(body.iter().cloned());
    let mut out: Vec<Form> = Vec::new();
    mem::reserve_exact(&mut out, 3)?;
    out.push(sym("clojure.core/with-redefs-fn"));
    out.push(Form::List(map.into()));
    out.push(Form::List(f.into()));
    Ok(Form::List(out.into()))
}

/// `(" dynamic" [name [meta…] …] (def …))`: the inner form runs, then each var named gets the
/// metadata its name carried (CADR-0167), and is dynamic when that says `:dynamic` (CADR-0166).
fn sf_dynamic<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let [Form::Vector(named), inner] = args else {
        return err("dynamic requires names and a form");
    };
    let made = cx.eval(inner, locals)?;
    // A `defn` has already set the docstring's metadata: the name's adds to it. After `def`,
    // `defonce` or `declare` the name's metadata is the var's whole metadata, as in Clojure.
    let keep = matches!(inner, Form::List(f) if matches!(f.first(), Some(Form::Symbol(h)) if matches!(&**h, "defn" | "defn-")));
    for pair in named.chunks(2) {
        if let [Form::Symbol(s), Form::Vector(metas)] = pair
            && let Some(v) = crate::ns::find_var(cx.env(), s)
        {
            if !keep {
                v.meta.clear();
            }
            name_meta(cx, &v, metas, locals)?;
        }
    }
    Ok(Tail::Value(made))
}

/// The metadata forms of a var's name, merged onto its metadata: `:k` is `{:k true}`, a symbol
/// or string is `{:tag …}` (not evaluated), a map is evaluated. Out of line: it runs only for
/// names with metadata.
#[inline(never)]
fn name_meta(cx: &mut Cx<'_>, var: &Gc<Var>, metas: &[Form], locals: &Locals) -> Result<()> {
    // A docstring and `:private` (`defn`, `defn-`) stay text: no map, no copy (WS-RT-17).
    if matches!(var.meta.get(), StoredMeta::None)
        && let Some(m) = small_meta(metas)
    {
        var.meta.set(m);
        return Ok(());
    }
    let mut entries = stored_entries(var)?;
    let tag = || Value::keyword_static("tag");
    for m in metas {
        let add: Vec<(Value, Value)> = match m {
            Form::Keyword(k) => alloc::vec![(Value::keyword(k), Value::Bool(true))],
            Form::Symbol(t) => alloc::vec![(tag(), Value::symbol(t))],
            Form::Str(t) => alloc::vec![(tag(), Value::string(t))],
            // `sf_dynamic` 104 B + `name_meta` 216 B = 320 B over the row's 2 units: 3 more.
            Form::Map(_) => match cx.deeper(3)?.eval(m, locals)? {
                Value::Map(mm) => {
                    mem::check(mm.entries().len() * core::mem::size_of::<(Value, Value)>())?;
                    mm.entries().to_vec()
                }
                _ => Vec::new(),
            },
            _ => return err("Metadata must be Symbol,Keyword,String or Map"),
        };
        for (k, v) in add {
            mem::reserve(&mut entries, 1)?;
            match entries.iter_mut().find(|(ek, _)| *ek == k) {
                Some(e) => e.1 = v,
                None => entries.push((k, v)),
            }
        }
    }
    let dynamic = entries.iter().any(|(k, v)| {
        matches!(k, Value::Keyword(k) if &**k == "dynamic") && !matches!(v, Value::Nil | Value::Bool(false))
    });
    if dynamic {
        var.dynamic.set(true);
    }
    set_meta(var, entries)
}

/// `[{:doc "…"}]`, `[:private]` or both, in that order, as `StoredMeta::Doc`; else `None`.
fn small_meta(metas: &[Form]) -> Option<StoredMeta> {
    let (doc, rest) = match metas {
        [Form::Map(m), rest @ ..] => match &m[..] {
            [(Form::Keyword(k), Form::Str(d))] if &**k == "doc" => (Some(d.clone()), rest),
            _ => return None,
        },
        _ => (None, metas),
    };
    let private = match rest {
        [] => false,
        [Form::Keyword(k)] if &**k == "private" => true,
        _ => return None,
    };
    (doc.is_some() || private).then_some(StoredMeta::Doc { doc, private })
}

/// The metadata stored on `var`, as entries: `[:doc "…"]` and `[:private true]` for a kept
/// docstring and `:private`.
pub(crate) fn stored_entries(var: &Var) -> Result<Vec<(Value, Value)>> {
    let mut e = Vec::new();
    match var.meta.get() {
        StoredMeta::None => {}
        StoredMeta::Doc { doc, private } => {
            mem::check(doc.as_ref().map_or(0, |d| d.len()))?;
            mem::reserve_exact(&mut e, 2)?;
            if let Some(d) = doc {
                e.push((Value::keyword_static("doc"), Value::string(&d)));
            }
            if private {
                e.push((Value::keyword_static("private"), Value::Bool(true)));
            }
        }
        StoredMeta::Map(m) => {
            mem::reserve_exact(&mut e, m.entries().len())?;
            e.extend_from_slice(m.entries());
        }
    }
    Ok(e)
}

/// Replace the metadata of `var` with `entries` (none: no metadata).
pub(crate) fn set_meta(var: &Var, entries: Vec<(Value, Value)>) -> Result<()> {
    let m = if entries.is_empty() {
        StoredMeta::None
    } else {
        match Value::map(entries)? {
            Value::Map(m) => StoredMeta::Map(m),
            _ => StoredMeta::None,
        }
    };
    var.meta.set(m);
    Ok(())
}

/// The var `s` names, else Clojure's error.
fn var_of(cx: &Cx<'_>, s: &str) -> Result<Gc<Var>> {
    crate::ns::find_var(cx.env(), s)
        .ok_or_else(|| Error::Eval(format!("Unable to resolve var: {s} in this context")))
}

/// `(var x)`, `#'x`: the var itself.
fn sf_var<'f>(args: &'f [Form], cx: &mut Cx<'_>, _locals: &Locals) -> Result<Tail<'f>> {
    let [Form::Symbol(s)] = args else {
        return err("var requires a symbol");
    };
    Ok(Tail::Value(Value::Var(var_of(cx, s)?)))
}

/// `(binding [v1 e1 v2 e2 …] body…)`: each `e` is evaluated in order, then all the frames are
/// pushed together (each var must be dynamic), the body runs, and the frames are popped on every way out.
fn sf_binding<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((Form::Vector(pairs), body)) = args.split_first() else {
        return err("binding requires a vector for its binding");
    };
    if pairs.len() % 2 != 0 {
        return err("binding requires an even number of forms in binding vector");
    }
    let mut frame: Vec<(Gc<Var>, Value)> = Vec::new();
    mem::reserve_exact(&mut frame, pairs.len() / 2)?;
    for pair in pairs.chunks(2) {
        let Form::Symbol(s) = &pair[0] else {
            return err("binding requires a symbol for each var");
        };
        let var = var_of(cx, s)?;
        let v = cx.eval(&pair[1], locals)?;
        frame.push((var, v));
    }
    // As Clojure, after every value is made.
    if let Some((var, _)) = frame.iter().find(|(v, _)| !v.dynamic.get()) {
        return Err(Error::Eval(format!(
            "Can't dynamically bind non-dynamic var: {}/{}",
            var.ns, var.name
        )));
    }
    let env = cx.env();
    let base = {
        let mut stack = env.bindings().borrow_mut();
        mem::reserve(&mut stack, frame.len())?;
        let base = stack.len();
        stack.extend(frame);
        base
    };
    let out = run(body, cx, locals);
    // The values are dropped after the stack is released.
    let popped = env.bindings().borrow_mut().split_off(base);
    drop(popped);
    out.map(Tail::Value)
}

/// The body, as a `do` that is not in tail position (the frames must be popped after it).
#[inline(never)]
fn run(body: &[Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Value> {
    let mut last = Value::Nil;
    for f in body {
        last = cx.eval(f, locals)?;
    }
    Ok(last)
}
