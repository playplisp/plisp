//! Namespace functions (CORE-7 batch B8 part 3, CADR-0166 Decision 7): `the-ns` `find-ns`
//! `create-ns` `all-ns` `ns-name` `ns-interns` `ns-publics` `ns-refers` `ns-aliases` `ns-map`
//! `resolve` `ns-resolve` `find-var` `intern` `ns-unmap` `ns-unalias` `alias` `remove-ns`
//! `refer` `special-symbol?` `find-keyword`.
//!
//! They read the `Env` as it is. A namespace is a value only as its name symbol. `clojure.core`
//! and the native namespaces (`clojure.string` …) are built-in rows, not vars: they exist, but
//! their maps are empty, and `resolve` of a core name gives the built-in itself
//! (DIVERGENCES 131).
use crate::Text;
use super::{CoreFn, arity_err};
use crate::env::Namespace;
use crate::eval::Cx;
use crate::ns::{check_ns_name, is_native};
use crate::value::{Gc, Name};
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::vec::Vec;

/// A namespace an argument names.
enum Ns {
    /// One in the `Env`.
    Env(Gc<Namespace>),
    /// `clojure.core` or a native namespace (rows, not vars).
    Rows(Text),
}

fn ns_name_of(v: &Value, who: &str) -> Result<Text> {
    match v {
        Value::Symbol(s) => Ok(s.clone()),
        _ => Err(Error::Eval(format!("{who} expects a namespace symbol"))),
    }
}

/// The namespace `v` names, if it exists.
fn find(cx: &Cx<'_>, v: &Value, who: &str) -> Result<Option<Ns>> {
    let name = ns_name_of(v, who)?;
    if let Some(ns) = cx.env().find_ns(&name) {
        return Ok(Some(Ns::Env(ns)));
    }
    Ok(is_native(&name).then_some(Ns::Rows(name)))
}

/// The namespace `v` names, else Clojure's error.
fn the(cx: &Cx<'_>, v: &Value, who: &str) -> Result<Ns> {
    match find(cx, v, who)? {
        Some(ns) => Ok(ns),
        None => Err(Error::Eval(format!(
            "No namespace: {} found",
            ns_name_of(v, who)?
        ))),
    }
}

fn sym_of(ns: &Ns) -> Value {
    match ns {
        Ns::Env(n) => Value::symbol(&n.name),
        Ns::Rows(n) => Value::Symbol(n.clone()),
    }
}

/// A map from pairs, metered.
fn map_of(pairs: impl Iterator<Item = (Value, Value)>, n: usize) -> Result<Value> {
    let mut out = Vec::new();
    mem::reserve_exact(&mut out, n)?;
    out.extend(pairs.take(n));
    Value::map(out)
}

/// `ns-interns` / `ns-publics`: name → var, hidden names (a leading space) left out.
fn interns(cx: &Cx<'_>, v: &Value, who: &str) -> Result<Value> {
    let Ns::Env(ns) = the(cx, v, who)? else {
        return Value::map(Vec::new());
    };
    let vars = ns.vars.borrow();
    let shown = || vars.iter().filter(|(k, _)| !k.starts_with(' '));
    let n = shown().count();
    map_of(shown().map(|(k, var)| (Value::symbol(k), Value::Var(var.clone()))), n)
}

fn refers(cx: &Cx<'_>, v: &Value) -> Result<Value> {
    let Ns::Env(ns) = the(cx, v, "ns-refers")? else {
        return Value::map(Vec::new());
    };
    let r = ns.refers.borrow();
    map_of(r.iter().map(|(k, x)| (Value::symbol(k), x.clone())), r.len())
}

fn aliases(cx: &Cx<'_>, v: &Value) -> Result<Value> {
    let Ns::Env(ns) = the(cx, v, "ns-aliases")? else {
        return Value::map(Vec::new());
    };
    let a = ns.aliases.borrow();
    map_of(a.iter().map(|(k, t)| (Value::symbol(k), Value::symbol(t))), a.len())
}

/// `ns-map`: the interns and the refers (the refers win on a clash, as they shadow nothing here).
fn ns_map(cx: &Cx<'_>, v: &Value) -> Result<Value> {
    let Ns::Env(ns) = the(cx, v, "ns-map")? else {
        return Value::map(Vec::new());
    };
    let vars = ns.vars.borrow();
    let r = ns.refers.borrow();
    let mut out = Vec::new();
    mem::reserve_exact(&mut out, vars.len() + r.len())?;
    for (k, var) in vars.iter().filter(|(k, _)| !k.starts_with(' ')) {
        if !r.contains_key(&**k) {
            out.push((Value::symbol(k), Value::Var(var.clone())));
        }
    }
    for (k, x) in r.iter() {
        out.push((Value::symbol(k), x.clone()));
    }
    Value::map(out)
}

/// What `sym` names from `ns`: a var, or a core or native row; nil when nothing.
fn resolve_in(cx: &Cx<'_>, ns: &Namespace, sym: &Value) -> Result<Value> {
    let Value::Symbol(s) = sym else {
        return Err(Error::Eval("resolve expects a symbol".into()));
    };
    if let Some(v) = crate::ns::find_var_in(cx.env(), ns, s) {
        return Ok(Value::Var(v));
    }
    let (qual, name) = crate::value::split_ns(s);
    let row = match qual {
        None => match ns.refers.borrow().get(&**s) {
            Some(x @ Value::Builtin(_)) => return Ok(x.clone()),
            _ => super::core(s),
        },
        Some(q) => {
            let aliased = ns.aliases.borrow().get(q).cloned();
            let target: &str = aliased.as_deref().unwrap_or(q);
            if target == "clojure.core" {
                super::core(name)
            } else {
                super::native(target, name)
            }
        }
    };
    Ok(row.map(|r| Value::Builtin(r.name)).unwrap_or(Value::Nil))
}

fn resolve(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // `(resolve env sym)`: the env map (locals) is ignored, as there are none at run time.
    let sym = match args {
        [s] | [_, s] => s,
        _ => return Err(arity_err("resolve", args.len())),
    };
    resolve_in(cx, &cx.env().current_ns(), sym)
}

fn ns_resolve(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (ns, sym) = match args {
        [n, s] | [n, _, s] => (n, s),
        _ => return Err(arity_err("ns-resolve", args.len())),
    };
    match the(cx, ns, "ns-resolve")? {
        Ns::Env(ns) => resolve_in(cx, &ns, sym),
        Ns::Rows(n) => {
            let Value::Symbol(s) = &*sym else {
                return Err(Error::Eval("ns-resolve expects a symbol".into()));
            };
            let row = if &*n == "clojure.core" { super::core(s) } else { super::native(&n, s) };
            Ok(row.map(|r| Value::Builtin(r.name)).unwrap_or(Value::Nil))
        }
    }
}

fn find_var(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [Value::Symbol(s)] = args else {
        return match args {
            [_] => Err(Error::Eval("find-var expects a symbol".into())),
            _ => Err(arity_err("find-var", args.len())),
        };
    };
    let (Some(q), name) = crate::value::split_ns(s) else {
        return Err(Error::Eval("Symbol must be namespace-qualified".into()));
    };
    if let Some(ns) = cx.env().find_ns(q) {
        return Ok(ns.vars.borrow().get(name).map(|v| Value::Var(v.clone())).unwrap_or(Value::Nil));
    }
    if q == "clojure.core"
        && let Some(v) = cx.env().core_var(name)
    {
        return Ok(Value::Var(v));
    }
    if is_native(q) {
        let row = if q == "clojure.core" { super::core(name) } else { super::native(q, name) };
        return Ok(row.map(|r| Value::Builtin(r.name)).unwrap_or(Value::Nil));
    }
    Err(Error::Eval(format!("No such namespace: {q}")))
}

/// `(intern ns name)` / `(intern ns name val)`: the var `name` in `ns`, made if needed; with a
/// value, its root becomes `val`.
fn intern(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if !(2..=3).contains(&args.len()) {
        return Err(arity_err("intern", args.len()));
    }
    let ns = match the(cx, &args[0], "intern")? {
        Ns::Env(ns) => ns,
        Ns::Rows(n) => return Err(Error::Eval(format!("Can't intern in {n}"))),
    };
    let Value::Symbol(s) = &args[1] else {
        return Err(Error::Eval("intern expects a symbol".into()));
    };
    // A hidden name (a leading space) is refused: `corelib::types` keeps one (`reduced`).
    if s.starts_with(' ') || crate::value::split_ns(s).0.is_some() {
        return Err(Error::Eval(format!("Can't intern {s}")));
    }
    let name = Name::try_from_str(s)?;
    let env = cx.env();
    let prev = env.current_ns();
    env.set_current_ns(ns.clone());
    let made = (|| {
        match args.get_mut(2) {
            Some(v) => {
                let mut v = core::mem::replace(v, Value::Nil);
                crate::eval::def_room(env, &name, &mut v)?;
                Ok(env.intern_name(&name, v))
            }
            None => match env.var(&name) {
                Some(var) => Ok(var),
                None => {
                    crate::eval::def_room(env, &name, &mut Value::Nil)?;
                    let var = env.intern_name(&name, Value::Nil);
                    var.root.replace(None);
                    Ok(var)
                }
            },
        }
    })();
    env.set_current_ns(prev);
    made.map(Value::Var)
}

fn ns_unmap(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, Value::Symbol(s)] = args else {
        return Err(arity_err("ns-unmap", args.len()));
    };
    if let Ns::Env(ns) = the(cx, n, "ns-unmap")? {
        let old = ns.vars.borrow_mut().remove(&**s);
        let gone = ns.refers.borrow_mut().remove(&**s);
        drop((old, gone));
        cx.env().names_changed();
    }
    Ok(Value::Nil)
}

fn ns_unalias(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [n, Value::Symbol(s)] = args else {
        return Err(arity_err("ns-unalias", args.len()));
    };
    if let Ns::Env(ns) = the(cx, n, "ns-unalias")? {
        drop(ns.aliases.borrow_mut().remove(&**s));
        cx.env().names_changed();
    }
    Ok(Value::Nil)
}

/// `(alias 'a 'some.ns)` in the current namespace.
fn alias(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [Value::Symbol(a), target] = args else {
        return Err(arity_err("alias", args.len()));
    };
    let target = sym_of(&the(cx, target, "alias")?);
    #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
    let Value::Symbol(t) = &target else { unreachable!() };
    let env = cx.env();
    let ns = env.current_ns();
    let mut aliases = ns.aliases.borrow_mut();
    match aliases.get(&**a) {
        Some(old) if **old != **t => Err(Error::Eval(format!(
            "Alias {a} already exists in namespace {}, aliasing {old}",
            ns.name
        ))),
        Some(_) => Ok(Value::Nil),
        None => {
            mem::check(64 + a.len() + t.len())?;
            aliases.insert(alloc::string::String::from(&**a), Name::try_from_str(t)?);
            drop(aliases);
            env.names_changed();
            Ok(Value::Nil)
        }
    }
}

fn remove_ns(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("remove-ns", args.len()));
    };
    let name = ns_name_of(v, "remove-ns")?;
    if is_native(&name) {
        return Err(Error::Eval(format!("Cannot remove {name} namespace")));
    }
    let env = cx.env();
    if *env.current_ns().name == *name {
        return Err(Error::Eval(format!("Cannot remove the current namespace {name}")));
    }
    let gone = env.remove_ns(&name);
    env.names_changed();
    Ok(gone.map(|ns| Value::symbol(&ns.name)).unwrap_or(Value::Nil))
}

/// `(refer 'ns)`, `(refer 'ns :only [a b])`, `(refer 'ns :exclude [c])`, `:rename {a b}`: the
/// vars of `ns` become names of the current namespace.
fn refer(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((target, opts)) = args.split_first() else {
        return Err(arity_err("refer", 0));
    };
    let ns = the(cx, target, "refer")?;
    #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
    let Value::Symbol(tname) = sym_of(&ns) else { unreachable!() };
    if opts.len() % 2 != 0 {
        return Err(Error::Eval("refer requires keyword options in pairs".into()));
    }
    let (mut only, mut exclude, mut rename) = (None, None, None);
    for pair in opts.chunks(2) {
        match &pair[0] {
            Value::Keyword(k) if &**k == "only" => only = Some(&pair[1]),
            Value::Keyword(k) if &**k == "exclude" => exclude = Some(&pair[1]),
            Value::Keyword(k) if &**k == "rename" => rename = Some(&pair[1]),
            other => {
                return Err(Error::Eval(format!(
                    "refer: unknown option {}",
                    crate::printer::print(other)
                )));
            }
        }
    }
    let names: Vec<Text> = match (&ns, only) {
        (_, Some(list)) => symbols(list)?,
        (Ns::Env(n), None) => {
            let vars = n.vars.borrow();
            let mut out = Vec::new();
            mem::reserve_exact(&mut out, vars.len())?;
            out.extend(vars.keys().filter(|k| !k.starts_with(' ')).map(|k| Text::from(&**k)));
            out
        }
        // Every row of a native namespace, by its short name.
        (Ns::Rows(n), None) if &**n == "clojure.core" => Vec::new(),
        (Ns::Rows(n), None) => {
            let rows = super::NATIVE_NS.iter().find(|x| x.name == &**n).map(|x| x.fns).unwrap_or(&[]);
            let mut out = Vec::new();
            mem::reserve_exact(&mut out, rows.len())?;
            out.extend(rows.iter().map(|r| Text::from_static(crate::value::split_ns(r.name).1)));
            out
        }
    };
    let skip = match exclude {
        Some(list) => symbols(list)?,
        None => Vec::new(),
    };
    let env = cx.env();
    let here = env.current_ns();
    // Referring a namespace into itself adds nothing, as in Clojure.
    if matches!(&ns, Ns::Env(n) if Gc::ptr_eq(n, &here)) {
        return Ok(Value::Nil);
    }
    for n in names.iter().filter(|n| !skip.iter().any(|s| s == *n)) {
        if n.starts_with(' ') {
            return Err(Error::Eval(format!("{n} does not exist")));
        }
        let v = crate::ns::refer_value(env, &tname, n)?;
        let mut name: Text = n.clone();
        if let Some(Value::Map(m)) = rename
            && let Some((_, Value::Symbol(to))) =
                m.entries().iter().find(|(k, _)| matches!(k, Value::Symbol(k) if k == n))
        {
            name = to.clone();
        }
        if let Some(own) = here.vars.borrow().get(&*name) {
            return Err(Error::Eval(format!(
                "{name} already refers to: #'{}/{} in namespace: {}",
                own.ns, own.name, here.name
            )));
        }
        mem::check(64 + name.len())?;
        here.refers.borrow_mut().insert(alloc::string::String::from(&*name), v);
    }
    env.names_changed();
    Ok(Value::Nil)
}

/// The symbols of a vector or list.
fn symbols(v: &Value) -> Result<Vec<Text>> {
    let items: &[Value] = match v {
        Value::Vector(s) => s.items(),
        Value::Nil => &[],
        _ => return Err(Error::Eval("refer expects a vector of symbols".into())),
    };
    let mut out = Vec::new();
    mem::reserve_exact(&mut out, items.len())?;
    for x in items {
        match x {
            Value::Symbol(s) => out.push(s.clone()),
            _ => return Err(Error::Eval("refer expects a vector of symbols".into())),
        }
    }
    Ok(out)
}

/// Clojure 1.12's `Compiler/specials`.
const SPECIALS: &[&str] = &[
    "def", "loop*", "recur", "if", "case*", "let*", "letfn*", "do", "fn*", "quote", "var",
    "clojure.core/import*", ".", "set!", "deftype*", "reify*", "try", "throw", "monitor-enter",
    "monitor-exit", "catch", "finally", "new", "&",
];

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "the-ns",
        f: |cx, args| match args {
            [v] => Ok(sym_of(&the(cx, v, "the-ns")?)),
            _ => Err(arity_err("the-ns", args.len())),
        },
    },
    CoreFn {
        name: "find-ns",
        f: |cx, args| match args {
            [v] => Ok(find(cx, v, "find-ns")?.map(|n| sym_of(&n)).unwrap_or(Value::Nil)),
            _ => Err(arity_err("find-ns", args.len())),
        },
    },
    CoreFn {
        name: "create-ns",
        f: |cx, args| match args {
            [v] => {
                let name = ns_name_of(v, "create-ns")?;
                if let Some(ns) = find(cx, v, "create-ns")? {
                    return Ok(sym_of(&ns));
                }
                check_ns_name(&name)?;
                mem::check(256 + 3 * name.len())?;
                cx.env().create_ns(&name);
                Ok(Value::Symbol(name))
            }
            _ => Err(arity_err("create-ns", args.len())),
        },
    },
    CoreFn {
        name: "all-ns",
        f: |cx, args| {
            if !args.is_empty() {
                return Err(arity_err("all-ns", args.len()));
            }
            let all = cx.env().namespaces();
            let mut out = Vec::new();
            mem::reserve_exact(&mut out, all.len() + 1 + super::NATIVE_NS.len())?;
            out.push(Value::symbol_static("clojure.core"));
            // The `plisp.*` native namespaces hold internal rows: left out.
            out.extend(
                super::NATIVE_NS.iter().filter(|n| n.name.starts_with("clojure.")).map(|n| Value::symbol(n.name)),
            );
            out.extend(all.iter().filter(|n| !n.name.starts_with(' ')).map(|n| Value::symbol(&n.name)));
            Value::list(out)
        },
    },
    CoreFn {
        name: "ns-name",
        f: |cx, args| match args {
            [v] => Ok(sym_of(&the(cx, v, "ns-name")?)),
            _ => Err(arity_err("ns-name", args.len())),
        },
    },
    CoreFn {
        name: "ns-interns",
        f: |cx, args| match args {
            [v] => interns(cx, v, "ns-interns"),
            _ => Err(arity_err("ns-interns", args.len())),
        },
    },
    CoreFn {
        name: "ns-publics",
        f: |cx, args| match args {
            [v] => interns(cx, v, "ns-publics"),
            _ => Err(arity_err("ns-publics", args.len())),
        },
    },
    CoreFn {
        name: "ns-refers",
        f: |cx, args| match args {
            [v] => refers(cx, v),
            _ => Err(arity_err("ns-refers", args.len())),
        },
    },
    CoreFn {
        name: "ns-aliases",
        f: |cx, args| match args {
            [v] => aliases(cx, v),
            _ => Err(arity_err("ns-aliases", args.len())),
        },
    },
    CoreFn {
        name: "ns-map",
        f: |cx, args| match args {
            [v] => ns_map(cx, v),
            _ => Err(arity_err("ns-map", args.len())),
        },
    },
    CoreFn { name: "resolve", f: resolve },
    CoreFn { name: "ns-resolve", f: ns_resolve },
    CoreFn { name: "find-var", f: find_var },
    CoreFn { name: "intern", f: intern },
    CoreFn { name: "ns-unmap", f: ns_unmap },
    CoreFn { name: "ns-unalias", f: ns_unalias },
    CoreFn { name: "alias", f: alias },
    CoreFn { name: "remove-ns", f: remove_ns },
    CoreFn { name: "refer", f: refer },
    CoreFn {
        name: "special-symbol?",
        f: |_cx, args| match args {
            [Value::Symbol(s)] => Ok(Value::Bool(SPECIALS.contains(&&**s))),
            [_] => Ok(Value::Bool(false)),
            _ => Err(arity_err("special-symbol?", args.len())),
        },
    },
    CoreFn {
        name: "find-keyword",
        f: |_cx, args| match args {
            [a @ (Value::Str(_) | Value::Symbol(_))] => Ok(Value::keyword(a.name_str().unwrap_or(""))),
            [n @ (Value::Str(_) | Value::Symbol(_)), s @ (Value::Str(_) | Value::Symbol(_))] => {
                Ok(Value::keyword(&format!("{}/{}", n.name_str().unwrap_or(""), s.name_str().unwrap_or(""))))
            }
            [_] | [_, _] => Err(Error::Eval("find-keyword expects strings".into())),
            _ => Err(arity_err("find-keyword", args.len())),
        },
    },
];
