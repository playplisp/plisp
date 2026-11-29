//! Vars as values (CORE-7 batch B8, CADR-0166): `var?` `var-get` `bound?` `thread-bound?`,
//! `var-set` `alter-var-root` `with-redefs-fn`, and `deref` of a var (`base.rs`). A `reduced` is a var inside (`types.rs`), but not a var here.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::value::{Gc, Var};
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::vec::Vec;

/// The var `v` is, unless it is a `reduced`.
fn as_var(v: &Value) -> Option<&Var> {
    match v {
        Value::Var(var) if !super::types::is_reduced(v) => Some(var),
        _ => None,
    }
}

fn want_var<'a>(name: &str, v: &'a Value) -> Result<&'a Var> {
    as_var(v).ok_or_else(|| Error::Eval(format!("{name} expects a var")))
}

/// The value of `var` now (a `binding` frame first), else Clojure's unbound error.
pub(super) fn get(cx: &Cx<'_>, var: &Var) -> Result<Value> {
    cx.env()
        .var_value(var)
        .ok_or_else(|| Error::Eval(format!("Var {}/{} is unbound.", var.ns, var.name)))
}

/// `deref` of a var (`base.rs`), or `None` when `v` is not one.
pub(super) fn deref(cx: &Cx<'_>, v: &Value) -> Option<Result<Value>> {
    as_var(v).map(|var| get(cx, var))
}

/// `var-set` and `set!`: the innermost `binding` frame of `var` becomes `value`; with no frame,
/// Clojure's error.
pub(crate) fn set_bound(cx: &Cx<'_>, var: &Var, value: Value) -> Result<Value> {
    match cx.env().set_bound(var, value.clone()) {
        Ok(()) => Ok(value),
        Err(_) => Err(Error::Eval(format!(
            "Can't change/establish root binding of: {} with set",
            var.name
        ))),
    }
}

/// Set the root of `var`, giving the old one. A var that had no value may now hide a special
/// form, as `def` (`Env::intern_name`).
fn swap_root(cx: &Cx<'_>, var: &Var, value: Option<Value>) -> Option<Value> {
    let some = value.is_some();
    let old = var.root.replace(value);
    if old.is_none() != !some {
        cx.env().names_changed();
    }
    old
}

/// `(alter-var-root v f & args)`: the root becomes `(apply f root args)`. An unbound root is
/// passed as nil (DIVERGENCES 131).
fn alter_var_root(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() < 2 {
        return Err(arity_err("alter-var-root", args.len()));
    }
    let var = match &args[0] {
        Value::Var(v) if as_var(&args[0]).is_some() => v.clone(),
        _ => return Err(Error::Eval("alter-var-root expects a var".into())),
    };
    let f = core::mem::replace(&mut args[1], Value::Nil);
    let root = var.root.borrow().clone().unwrap_or(Value::Nil);
    let mut call: Vec<Value> = Vec::new();
    mem::reserve_exact(&mut call, args.len() - 1)?;
    call.push(root);
    call.extend(args[2..].iter_mut().map(|a| core::mem::replace(a, Value::Nil)));
    // The row's frame is 200 B (thumbv8m release), 8 B over `BUILTIN_FRAME`: one more unit.
    let new = cx.deeper(1)?.call(&f, &mut call)?;
    drop(swap_root(cx, &var, Some(new.clone())));
    Ok(new)
}

/// `(with-redefs-fn {#'a va …} f)`: each root is replaced, `f` is called with no arguments,
/// and every root is put back on every way out (`with-redefs` expands to it).
fn with_redefs_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [m, f] = args else {
        return Err(arity_err("with-redefs-fn", args.len()));
    };
    let m = core::mem::replace(m, Value::Nil);
    let f = core::mem::replace(f, Value::Nil);
    let entries: &[(Value, Value)] = match &m {
        Value::Map(m) => m.entries(),
        Value::Nil => &[],
        _ => return Err(Error::Eval("with-redefs-fn expects a map of vars".into())),
    };
    let mut old: Vec<(Gc<Var>, Option<Value>)> = Vec::new();
    mem::reserve_exact(&mut old, entries.len())?;
    for (k, _) in entries {
        match k {
            Value::Var(v) if as_var(k).is_some() => old.push((v.clone(), None)),
            _ => return Err(Error::Eval("with-redefs-fn expects a map of vars".into())),
        }
    }
    for (slot, (_, v)) in old.iter_mut().zip(entries) {
        slot.1 = swap_root(cx, &slot.0, Some(v.clone()));
    }
    // The row's frame is 152 B (thumbv8m release), inside `BUILTIN_FRAME`.
    let out = cx.call(&f, &mut []);
    // Put back last first, so a var named twice gets its first root.
    for (var, root) in old.into_iter().rev() {
        drop(swap_root(cx, &var, root));
    }
    out
}

/// `(get-thread-bindings)`: every var a `binding` frame binds, with its innermost value.
fn get_thread_bindings(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if !args.is_empty() {
        return Err(arity_err("get-thread-bindings", args.len()));
    }
    let frames = cx.env().bindings().borrow();
    let mut e: Vec<(Value, Value)> = Vec::new();
    mem::reserve_exact(&mut e, frames.len())?;
    for (var, v) in frames.iter().rev() {
        if !e.iter().any(|(k, _)| matches!(k, Value::Var(k) if Gc::ptr_eq(k, var))) {
            e.push((Value::Var(var.clone()), v.clone()));
        }
    }
    drop(frames);
    Value::map(e)
}

/// `(with-bindings* {#'*a* 1 …} f & args)`: `f` called with `args` inside one `binding` frame per
/// var; the frames are popped on every way out.
fn with_bindings_star(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [m, f, rest @ ..] = args else {
        return Err(arity_err("with-bindings*", args.len()));
    };
    let m = core::mem::replace(m, Value::Nil);
    let f = core::mem::replace(f, Value::Nil);
    let entries: &[(Value, Value)] = match &m {
        Value::Map(m) => m.entries(),
        Value::Nil => &[],
        _ => return Err(Error::Eval("with-bindings* expects a map of vars".into())),
    };
    let mut frame: Vec<(Gc<Var>, Value)> = Vec::new();
    mem::reserve_exact(&mut frame, entries.len())?;
    for (k, v) in entries {
        match k {
            Value::Var(var) if as_var(k).is_some() => {
                if !var.dynamic.get() {
                    return Err(Error::Eval(format!(
                        "Can't dynamically bind non-dynamic var: {}/{}",
                        var.ns, var.name
                    )));
                }
                frame.push((var.clone(), v.clone()));
            }
            _ => return Err(Error::Eval("with-bindings* expects a map of vars".into())),
        }
    }
    let env = cx.env();
    let base = {
        let mut stack = env.bindings().borrow_mut();
        mem::reserve(&mut stack, frame.len())?;
        let base = stack.len();
        stack.extend(frame);
        base
    };
    let out = cx.call(&f, rest);
    let popped = cx.env().bindings().borrow_mut().split_off(base);
    drop(popped);
    out
}

/// `(plisp.vars/local 'x)`: a var for `with-local-vars`, in no namespace's table, dynamic so that
/// its frame holds its value.
fn local_var(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [Value::Symbol(s)] = args else {
        return Err(arity_err("plisp.vars/local", args.len()));
    };
    mem::check(s.len() + 64)?;
    let ns = cx.env().current_ns().name.clone();
    Ok(Value::Var(Gc::new(Var {
        ns,
        name: crate::value::Name::try_from_str(s)?,
        root: core::cell::RefCell::new(None),
        dynamic: core::cell::Cell::new(true),
        meta: Default::default(),
    })))
}

/// What `with-local-vars` expands to.
pub const NS_FNS: &[CoreFn] = &[CoreFn { name: "plisp.vars/local", f: local_var }];

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "get-thread-bindings",
        f: get_thread_bindings,
    },
    CoreFn {
        name: "with-bindings*",
        f: with_bindings_star,
    },
    CoreFn {
        name: "bound-fn*",
        f: |cx, args| {
            if args.len() != 1 {
                return Err(arity_err("bound-fn*", args.len()));
            }
            super::collmore::call_src(
                cx,
                "(fn* [f] (let [b (clojure.core/get-thread-bindings)] (fn* [& args] (clojure.core/apply clojure.core/with-bindings* b f args))))",
                args,
            )
        },
    },
    CoreFn {
        name: "var-set",
        f: |cx, args| match args {
            [v, x] => {
                let x = core::mem::replace(x, Value::Nil);
                set_bound(cx, want_var("var-set", v)?, x)
            }
            _ => Err(arity_err("var-set", args.len())),
        },
    },
    CoreFn {
        name: "alter-var-root",
        f: alter_var_root,
    },
    CoreFn {
        name: "with-redefs-fn",
        f: with_redefs_fn,
    },
    CoreFn {
        name: "var?",
        f: |_cx, args| match args {
            [v] => Ok(Value::Bool(as_var(v).is_some())),
            _ => Err(arity_err("var?", args.len())),
        },
    },
    CoreFn {
        name: "var-get",
        f: |cx, args| match args {
            [v] => get(cx, want_var("var-get", v)?),
            _ => Err(arity_err("var-get", args.len())),
        },
    },
    CoreFn {
        name: "bound?",
        f: |cx, args| {
            if args.is_empty() {
                return Err(arity_err("bound?", 0));
            }
            for v in args.iter() {
                if cx.env().var_value(want_var("bound?", v)?).is_none() {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        },
    },
    CoreFn {
        name: "thread-bound?",
        f: |cx, args| {
            if args.is_empty() {
                return Err(arity_err("thread-bound?", 0));
            }
            for v in args.iter() {
                if !cx.env().is_bound_now(want_var("thread-bound?", v)?) {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        },
    },
];
