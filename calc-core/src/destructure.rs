//! Destructuring (CONTRACTS §17.4, S-007). `fn` parameters, `let` bindings and `loop` bindings all
//! go through `bind`. Lane J2, task CLJ1-T6.
//!
//! **Vector patterns** `[a b & rest :as all]`, nested. Without `&` each element is read with `nth`
//! semantics (a vector, list, string, lazy seq or `nil`; a map, set or number is an error, as in
//! Clojure). With `&` the value is walked as a seq with `first` and `next`, one cell at a time, so
//! `(let [[a b & r] (range)] …)` realises only what Clojure realises. `:as` binds the whole value;
//! anything after `:as` is ignored, as Clojure does.
//!
//! **Map patterns** `{:keys [a :b c/d] :strs [e] :syms [f] :ns/keys [g] :or {a 1} :as m k :key
//! [x y] :k2}`, nested. A `nil` (or any value that is not a map, set, vector or string) binds every
//! name to `nil` or its `:or` default. A `List` or lazy seq is turned into a map first, as Clojure
//! 1.11 does (that is how `& {:keys [a]}` keyword arguments work). As in Clojure, an `:or` default
//! is evaluated every time, also when the key is present (it is an argument of `get`).
//!
//! Locals clearing (CADR-0065): `bind` only pushes the names a pattern names. A name that a
//! pattern binds is `Pass` in `forms::fnarity` (never cleared), so nothing here needs a mark.
//! `bind` itself drops the value it was given as soon as it has what it needs, so a walk of a lazy
//! seq does not keep its head unless the pattern says `:as`.
use crate::eval::Cx;
use crate::seq::{self, Walk};
use crate::value::{Frame, Gc, Locals, Name, split_ns};
use crate::{Error, Form, Result, Value, mem};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Stack units (64 B) one nesting level of a pattern costs, charged with `Cx::deeper`. Measured
/// by CLJ1-T6 (thumbv8m release, 2026-11-21): `bind` 328 B (`bind_vector`, `bind_map` and
/// `bind_name` are inlined into it), and below it at most `key_value` 64 B, `seq::first` 144 B or
/// `nth_values` 160 B (each then enters `cx.eval` or the force path, which charge themselves):
/// 328 + 160 = 488 B, so 8 units = 512 B. A pattern 187 levels deep reaches `MAX_EVAL_DEPTH`
/// and is `!! stack overflow`.
const COST_PATTERN: usize = 8;

fn err<T>(msg: &str) -> Result<T> {
    Err(Error::Eval(msg.to_string()))
}

fn unsupported<T>() -> Result<T> {
    err("Unsupported binding form")
}

/// Bind `pattern` to `value`, appending plain bindings to `out` in order. `locals` is the scope
/// that `:or` defaults and key expressions are evaluated in (with `out`'s earlier bindings
/// visible).
pub fn bind(
    cx: &mut Cx<'_>,
    locals: &Locals,
    pattern: &Form,
    value: Value,
    out: &mut Vec<(Name, Value)>,
) -> Result<()> {
    match pattern {
        Form::Symbol(s) if is_binding_symbol(s) => push(out, s.clone(), value),
        Form::Symbol(s) if s != "&" && split_ns(s).0.is_some() => {
            Err(Error::Eval(format!("Can't let qualified name: {s}")))
        }
        Form::Vector(items) => {
            let mut cx = cx.deeper(COST_PATTERN)?;
            bind_vector(&mut cx, locals, items, value, out)
        }
        Form::Map(pairs) => {
            let mut cx = cx.deeper(COST_PATTERN)?;
            bind_map(&mut cx, locals, pairs, value, out)
        }
        _ => unsupported(),
    }
}

fn push(out: &mut Vec<(Name, Value)>, name: Name, value: Value) -> Result<()> {
    mem::reserve(out, 1)?;
    out.push((name, value));
    Ok(())
}

/// The scope an `:or` default or a key expression runs in: `locals` with `out`'s bindings so far
/// on top (a copy of the pairs: `out` is not a frame yet).
fn scope(locals: &Locals, out: &[(Name, Value)]) -> Result<Locals> {
    if out.is_empty() {
        return Ok(locals.clone());
    }
    mem::check(
        core::mem::size_of::<Frame>() + 64 + out.len() * core::mem::size_of::<(Name, Value)>(),
    )?;
    let mut copy = mem::with_capacity(out.len())?;
    copy.extend(out.iter().cloned());
    Ok(Some(Gc::new(Frame::new(copy, locals.clone()))))
}

// ---- vector patterns ---------------------------------------------------------------------------

/// A vector pattern split into its parts.
struct VecPat<'f> {
    elems: Vec<&'f Form>,
    rest: Option<&'f Form>,
    as_pat: Option<&'f Form>,
}

fn parse_vector(items: &[Form]) -> Result<VecPat<'_>> {
    let mut p = VecPat {
        elems: mem::with_capacity(items.len())?,
        rest: None,
        as_pat: None,
    };
    let mut i = 0;
    while i < items.len() {
        match &items[i] {
            Form::Symbol(s) if s == "&" => {
                if p.rest.is_some() {
                    return err("Unsupported binding form, only :as can follow & parameter");
                }
                let Some(r) = items.get(i + 1) else {
                    return unsupported();
                };
                p.rest = Some(r);
                i += 2;
            }
            Form::Keyword(k) if k == "as" => {
                // Whatever follows the `:as` pattern is ignored, as in Clojure.
                let Some(a) = items.get(i + 1) else {
                    return unsupported();
                };
                p.as_pat = Some(a);
                return Ok(p);
            }
            other => {
                if p.rest.is_some() {
                    return err("Unsupported binding form, only :as can follow & parameter");
                }
                p.elems.push(other);
                i += 1;
            }
        }
    }
    Ok(p)
}

fn bind_vector(
    cx: &mut Cx<'_>,
    locals: &Locals,
    items: &[Form],
    value: Value,
    out: &mut Vec<(Name, Value)>,
) -> Result<()> {
    let pat = parse_vector(items)?;
    // `:as` needs the whole value at the end; otherwise it is dropped as soon as it is walked.
    let whole = pat.as_pat.map(|_| value.clone());
    if pat.rest.is_some() {
        // `(seq value)`, then `first` and `next` for each element (Clojure's expansion).
        let mut s = seq::seq(cx, &value)?;
        drop(value);
        for elem in &pat.elems {
            let first = seq::first(cx, &s)?;
            s = seq::next(cx, &s)?;
            bind(cx, locals, elem, first, out)?;
        }
        if let Some(r) = pat.rest {
            bind(cx, locals, r, s, out)?;
        }
    } else if pat.elems.is_empty() {
        drop(value);
    } else {
        let vals = nth_values(cx, value, pat.elems.len())?;
        for (elem, v) in pat.elems.iter().zip(vals) {
            bind(cx, locals, elem, v, out)?;
        }
    }
    if let (Some(p), Some(w)) = (pat.as_pat, whole) {
        bind(cx, locals, p, w, out)?;
    }
    Ok(())
}

/// The first `n` items of `value` as `(nth value i nil)` gives them: `nil` past the end.
fn nth_values(cx: &mut Cx<'_>, value: Value, n: usize) -> Result<Vec<Value>> {
    let mut vals: Vec<Value> = mem::with_capacity(n)?;
    match &value {
        Value::Nil => vals.resize(n, Value::Nil),
        Value::Vector(s) | Value::List(s) => {
            for i in 0..n {
                vals.push(s.items().get(i).cloned().unwrap_or(Value::Nil));
            }
        }
        Value::Str(s) => {
            let mut chars = s.chars();
            for _ in 0..n {
                vals.push(chars.next().map_or(Value::Nil, Value::Char));
            }
        }
        Value::Lazy(_) => {
            let mut walk = Walk::new(cx, value)?;
            for _ in 0..n {
                vals.push(walk.next_item(cx)?.unwrap_or(Value::Nil));
            }
        }
        other => {
            return Err(Error::Eval(format!(
                "nth not supported on this type: {}",
                seq::type_name(other)
            )));
        }
    }
    Ok(vals)
}

// ---- map patterns ------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Names {
    Keys,
    Strs,
    Syms,
}

/// A map pattern's value as a map: a `List` or lazy seq is read as keyword arguments (Clojure
/// 1.11: none is `nil`, one is the map itself, more are key/value pairs), anything else is used as
/// it is.
fn to_map(cx: &mut Cx<'_>, value: Value) -> Result<Value> {
    match value {
        Value::List(_) | Value::Lazy(_) => {
            let mut items = seq::to_vec(cx, value)?;
            match items.len() {
                0 => Value::map(Vec::new()),
                1 => Ok(items.pop().unwrap_or(Value::Nil)),
                n if n % 2 == 1 && matches!(items[n - 1], Value::Map(_)) => {
                    // Keyword arguments with a trailing map: the map's entries win.
                    let trailing = items.pop().unwrap_or(Value::Nil);
                    let base = cx.call(&Value::Builtin("hash-map"), &mut items)?;
                    cx.call(&Value::Builtin("merge"), &mut [base, trailing])
                }
                _ => cx.call(&Value::Builtin("hash-map"), &mut items),
            }
        }
        other => Ok(other),
    }
}

/// `(get m key)`; a collection key is realised first so that it compares by value.
fn get_key(cx: &mut Cx<'_>, m: &Value, key: &Value) -> Result<Option<Value>> {
    if matches!(
        key,
        Value::List(_) | Value::Vector(_) | Value::Map(_) | Value::Set(_) | Value::Lazy(_)
    ) {
        seq::realize_all(cx, key)?;
    }
    Ok(crate::corelib::maps::get(m, key))
}

/// The `:or` default for the local `name`, if the pattern gives one.
fn default_for<'f>(or: Option<&'f [(Form, Form)]>, name: &str) -> Option<&'f Form> {
    or?.iter()
        .find(|(k, _)| matches!(k, Form::Symbol(s) if s == name))
        .map(|(_, d)| d)
}

fn bind_map(
    cx: &mut Cx<'_>,
    locals: &Locals,
    pairs: &[(Form, Form)],
    value: Value,
    out: &mut Vec<(Name, Value)>,
) -> Result<()> {
    let mut as_pat = None;
    let mut or: Option<&[(Form, Form)]> = None;
    for (k, v) in pairs {
        match k {
            Form::Keyword(kw) if kw == "as" => as_pat = Some(v),
            // A non-map `:or` gives no defaults (bb ignores it).
            Form::Keyword(kw) if kw == "or" => {
                if let Form::Map(d) = v {
                    or = Some(d);
                }
            }
            _ => {}
        }
    }
    let m = to_map(cx, value)?;
    // `:as` is bound first, so an `:or` default can name it.
    if let Some(p) = as_pat {
        bind(cx, locals, p, m.clone(), out)?;
    }
    for (k, v) in pairs {
        match k {
            Form::Keyword(kw) if kw == "as" || kw == "or" => {}
            Form::Keyword(kw) => {
                let (mkns, kind) = split_ns(kw);
                let kind = match kind {
                    "keys" => Names::Keys,
                    "strs" => Names::Strs,
                    "syms" => Names::Syms,
                    _ => return unsupported(),
                };
                let Form::Vector(items) = v else {
                    return unsupported();
                };
                for item in items {
                    bind_name(cx, locals, kind, mkns, item, &m, or, out)?;
                }
            }
            Form::Symbol(s) if is_binding_symbol(s) => {
                let key = key_value(cx, locals, v, out)?;
                let dflt = match default_for(or, s) {
                    Some(d) => Some(cx.eval(d, &scope(locals, out)?)?),
                    None => None,
                };
                let got = get_key(cx, &m, &key)?.or(dflt);
                push(out, s.clone(), got.unwrap_or(Value::Nil))?;
            }
            Form::Vector(_) | Form::Map(_) => {
                let key = key_value(cx, locals, v, out)?;
                let got = get_key(cx, &m, &key)?.unwrap_or(Value::Nil);
                bind(cx, locals, k, got, out)?;
            }
            _ => return unsupported(),
        }
    }
    Ok(())
}

/// One name of a `:keys` / `:strs` / `:syms` vector: `a`, `a/b` or `:a` (`:ns/keys` puts its
/// namespace on every key). The local is the part after the `/`.
#[allow(clippy::too_many_arguments)]
fn bind_name(
    cx: &mut Cx<'_>,
    locals: &Locals,
    kind: Names,
    mkns: Option<&str>,
    item: &Form,
    m: &Value,
    or: Option<&[(Form, Form)]>,
    out: &mut Vec<(Name, Value)>,
) -> Result<()> {
    let (text, is_kw) = match item {
        Form::Symbol(s) => (s, false),
        Form::Keyword(s) => (s, true),
        _ => return unsupported(),
    };
    let (ns, local) = split_ns(text);
    if local == "&" {
        return unsupported();
    }
    let full: String = match (kind, mkns.or(ns)) {
        (Names::Strs, _) => {
            if is_kw {
                format!(":{text}")
            } else {
                text.to_string()
            }
        }
        (_, Some(n)) => format!("{n}/{local}"),
        (_, None) => local.to_string(),
    };
    mem::check(full.len() + 16)?;
    let key = match kind {
        Names::Keys => Value::keyword(&full),
        Names::Strs => Value::string(&full),
        Names::Syms => Value::symbol(&full),
    };
    let dflt = match default_for(or, local) {
        Some(d) => Some(cx.eval(d, &scope(locals, out)?)?),
        None => None,
    };
    let got = get_key(cx, m, &key)?.or(dflt);
    push(out, crate::value::local_name(text)?, got.unwrap_or(Value::Nil))
}

/// The key a `{local key-expression}` entry reads: a literal directly, any other form evaluated
/// in the scope so far.
fn key_value(
    cx: &mut Cx<'_>,
    locals: &Locals,
    form: &Form,
    out: &[(Name, Value)],
) -> Result<Value> {
    match form {
        Form::Keyword(k) => {
            mem::check(k.len() + 16)?;
            Ok(Value::keyword(k))
        }
        Form::Int(i) => Ok(Value::Int(*i)),
        Form::Char(c) => Ok(Value::Char(*c)),
        Form::Nil => Ok(Value::Nil),
        _ => cx.eval(form, &scope(locals, out)?),
    }
}

// ---- parameter vectors -------------------------------------------------------------------------

/// A parameter vector's arity: (patterns before `&`, whether `&` is there). Rejects a misplaced
/// `&` (`[&]`, `[a &]`, `[& a b]`, `[& a & b]`) and any parameter that is not a plain symbol, a
/// vector pattern or a map pattern (eval error `Unsupported binding form`), so a bad parameter
/// vector fails when the `fn` is made, not when it is called.
pub fn param_arity(params: &[Form]) -> Result<(usize, bool)> {
    let amp = params
        .iter()
        .position(|p| matches!(p, Form::Symbol(s) if s == "&"));
    for (i, p) in params.iter().enumerate() {
        if Some(i) == amp {
            continue;
        }
        if !matches!(p, Form::Vector(_) | Form::Map(_))
            && !matches!(p, Form::Symbol(s) if is_binding_symbol(s))
        {
            return unsupported();
        }
    }
    match amp {
        None => Ok((params.len(), false)),
        Some(i) if i + 2 == params.len() => Ok((i, true)),
        Some(_) => Err(Error::Eval(
            "Invalid parameter list: & must be followed by exactly one pattern".to_string(),
        )),
    }
}

/// A symbol that can be bound: not `&`, not qualified (`a/b`).
fn is_binding_symbol(s: &str) -> bool {
    s != "&" && split_ns(s).0.is_none()
}
