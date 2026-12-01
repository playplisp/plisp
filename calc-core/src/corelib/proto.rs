//! Protocols (CORE-7, CADR-0172 part 1), as Clojure 1.12 has them.
//!
//! A protocol is a var holding a map, as in Clojure: `:name`, `:sigs` and `:impls`, a map from a
//! type name (a symbol) to a map of method keywords to functions. `extend` and its friends
//! (`forms::protocols`) update `:impls` with `alter-var-root`. A protocol method is a function
//! that calls `plisp.proto/call` with the protocol's var, the method keyword and its arguments;
//! `call` looks up the first argument's type, then its parents in the fixed table below, then
//! `java.lang.Object` (never for `nil`).
//!
//! Type names are the names `type` gives (`seq::type_name`), and the short forms Clojure code
//! writes (`String`, `Long`, `Object`). They are only names: no class is loaded, no Java runs.
//!
//! Records and types (CADR-0172 parts 2 and 3): `defrecord`, `deftype` and `reify`
//! (`forms::records`) expand to the `plisp.proto/` functions below. A record is a map with a
//! `TypeTag` (its name and fields); it dispatches on its own name, then the map interfaces. A
//! `deftype` value is an `Obj::Inst`; a `reify` value is one too, and keeps its own method maps.
use super::{CoreFn, arity_err, errors};
use crate::eval::Cx;
use crate::printer::print;
use crate::value::{Gc, Inst, Obj, TypeTag};
use crate::{Error, Result, Value};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const OBJECT: &str = "java.lang.Object";

/// Each built-in type and its parents, nearest first (`java.lang.Object` is implied).
const TYPES: &[(&str, &[&str])] = &[
    ("java.lang.Long", &["java.lang.Number"]),
    ("clojure.lang.BigInt", &["java.lang.Number"]),
    ("clojure.lang.Ratio", &["java.lang.Number"]),
    ("java.math.BigDecimal", &["java.lang.Number"]),
    ("java.lang.Boolean", &[]),
    ("java.lang.String", &["java.lang.CharSequence"]),
    ("java.lang.Character", &[]),
    ("clojure.lang.Keyword", &["clojure.lang.Named", "clojure.lang.IFn"]),
    ("clojure.lang.Symbol", &["clojure.lang.Named", "clojure.lang.IFn"]),
    (
        "clojure.lang.PersistentList",
        &[
            "clojure.lang.IPersistentList",
            "clojure.lang.ISeq",
            "clojure.lang.Sequential",
            "clojure.lang.IPersistentCollection",
            "clojure.lang.Seqable",
            "java.util.List",
            "java.util.Collection",
        ],
    ),
    (
        "clojure.lang.LazySeq",
        &[
            "clojure.lang.ISeq",
            "clojure.lang.Sequential",
            "clojure.lang.IPersistentCollection",
            "clojure.lang.Seqable",
            "java.util.List",
            "java.util.Collection",
        ],
    ),
    (
        "clojure.lang.PersistentVector",
        &[
            "clojure.lang.IPersistentVector",
            "clojure.lang.Sequential",
            "clojure.lang.Associative",
            "clojure.lang.IPersistentCollection",
            "clojure.lang.Seqable",
            "clojure.lang.IFn",
            "java.util.List",
            "java.util.Collection",
        ],
    ),
    (
        "clojure.lang.PersistentArrayMap",
        &[
            "clojure.lang.IPersistentMap",
            "clojure.lang.Associative",
            "clojure.lang.IPersistentCollection",
            "clojure.lang.Seqable",
            "clojure.lang.IFn",
            "java.util.Map",
        ],
    ),
    (
        "clojure.lang.PersistentHashSet",
        &[
            "clojure.lang.IPersistentSet",
            "clojure.lang.IPersistentCollection",
            "clojure.lang.Seqable",
            "clojure.lang.IFn",
            "java.util.Set",
            "java.util.Collection",
        ],
    ),
    ("clojure.lang.IFn", &["clojure.lang.Fn"]),
    ("clojure.lang.Var", &["clojure.lang.IDeref", "clojure.lang.IFn"]),
    ("clojure.lang.Atom", &["clojure.lang.IAtom", "clojure.lang.IDeref"]),
    ("clojure.lang.Delay", &["clojure.lang.IDeref"]),
    ("clojure.lang.Volatile", &["clojure.lang.IDeref"]),
    (
        "java.lang.Throwable",
        &["clojure.lang.ExceptionInfo", "java.lang.RuntimeException", "java.lang.Exception"],
    ),
    ("java.util.regex.Pattern", &[]),
];

/// What a record answers to after its own name (Clojure's records are maps).
const RECORD_PARENTS: &[&str] = &[
    "clojure.lang.IRecord",
    "clojure.lang.IPersistentMap",
    "clojure.lang.Associative",
    "clojure.lang.IPersistentCollection",
    "clojure.lang.Seqable",
    "java.util.Map",
];

pub const FNS: &[CoreFn] = &[
    CoreFn { name: "satisfies?", f: satisfies },
    CoreFn { name: "extends?", f: extends },
    CoreFn { name: "extenders", f: extenders },
];

/// What the protocol forms expand to.
pub const NS_FNS: &[CoreFn] = &[
    CoreFn { name: "plisp.proto/call", f: call },
    CoreFn { name: "plisp.proto/tname", f: tname },
    CoreFn { name: "plisp.proto/deftag", f: deftag },
    CoreFn { name: "plisp.proto/record", f: record },
    CoreFn { name: "plisp.proto/from-map", f: from_map },
    CoreFn { name: "plisp.proto/inst", f: inst },
    CoreFn { name: "plisp.proto/field", f: field },
    CoreFn { name: "plisp.proto/reify", f: reify },
];

/// The full name of a type a program writes: `String` → `java.lang.String`. A dotted name or
/// `nil` stays; any other short name is a type of the current namespace (`R` → `user.R`).
fn full_name(cx: &mut Cx<'_>, s: &str) -> Result<String> {
    if s == "nil" || s.contains('.') {
        return Ok(String::from(s));
    }
    let short = |n: &&str| n.rsplit('.').next() == Some(s);
    let known = core::iter::once(OBJECT)
        .chain(TYPES.iter().flat_map(|(t, ps)| core::iter::once(*t).chain(ps.iter().copied())))
        .chain(RECORD_PARENTS.iter().copied())
        .find(|n| short(n));
    if let Some(n) = known {
        return Ok(String::from(n));
    }
    let ns = cx.env().current_ns().name.clone();
    crate::mem::check(ns.len() + s.len() + 1)?;
    Ok(format!("{ns}.{s}"))
}

/// The type names `v` answers to, nearest first. A record also answers to the map interfaces.
fn chain_of(name: &str, record: bool, out: &mut Vec<&'static str>, own: &mut Option<String>) {
    if let Some((t, ps)) = TYPES.iter().find(|(t, _)| *t == name) {
        out.push(t);
        out.extend(ps.iter().copied());
    } else {
        *own = Some(String::from(name));
        if record {
            out.extend(RECORD_PARENTS.iter().copied());
        }
    }
}

/// What a value is, for dispatch.
struct Kind<'a> {
    name: &'a str,
    is_nil: bool,
    record: bool,
}

fn kind_of(x: &Value) -> Kind<'_> {
    Kind {
        name: type_of(x),
        is_nil: matches!(x, Value::Nil),
        record: matches!(x, Value::Map(m) if m.tag().is_some()),
    }
}

/// The method map a `reify` value `x` gives protocol map `p`, or nil.
fn reified(p: &Value, x: &Value) -> Value {
    match x {
        Value::Obj(o) => match &**o {
            Obj::Inst(i) if !matches!(i.impls, Value::Nil) => get(&i.impls, &get(p, &Value::keyword_static("qname"))),
            _ => Value::Nil,
        },
        _ => Value::Nil,
    }
}

/// The implementation of `method` (a keyword) for `x` in protocol map `p`, or nil.
fn find_impl(p: &Value, method: &Value, k: Kind<'_>) -> Value {
    let Kind { name: type_name, is_nil, record } = k;
    let impls = get(p, &Value::keyword_static("impls"));
    let mut names = Vec::new();
    let mut own = None;
    chain_of(type_name, record, &mut names, &mut own);
    let try_name = |n: &str| {
        let m = get(&impls, &Value::symbol(n));
        if method_is_nil(method) { m } else { get(&m, method) }
    };
    if let Some(o) = &own {
        let f = try_name(o);
        if !matches!(f, Value::Nil) {
            return f;
        }
    }
    for n in names {
        let f = try_name(n);
        if !matches!(f, Value::Nil) {
            return f;
        }
    }
    if is_nil { Value::Nil } else { try_name(OBJECT) }
}

/// `nil` as the method asks for the type's whole method map (`satisfies?`).
fn method_is_nil(m: &Value) -> bool {
    matches!(m, Value::Nil)
}

fn get(m: &Value, k: &Value) -> Value {
    super::maps::get(m, k).unwrap_or(Value::Nil)
}

/// The name `type` gives: a record's or type's own name, else the built-in one.
fn type_of(v: &Value) -> &str {
    match v.tag() {
        Some(t) => &t.name,
        None => crate::seq::type_name(v),
    }
}

/// The protocol map a var holds.
fn proto_of(cx: &mut Cx<'_>, v: &Value) -> Value {
    match v {
        Value::Var(var) => cx.env().var_value(var).unwrap_or(Value::Nil),
        other => other.clone(),
    }
}

/// `(plisp.proto/call #'P :m x & args)`: the method `:m` of `x`'s type, called with `x` and args.
fn call(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() < 3 {
        return Err(arity_err("plisp.proto/call", args.len()));
    }
    let f = method_for(cx, args)?;
    let mut rest: Vec<Value> = args[2..].to_vec();
    cx.call(&f, &mut rest)
}

/// Out of line, so a recursive protocol method's `call` frame stays small.
#[inline(never)]
fn method_for(cx: &mut Cx<'_>, args: &[Value]) -> Result<Value> {
    let p = proto_of(cx, &args[0]);
    let x = &args[2];
    let own = reified(&p, x);
    if !matches!(own, Value::Nil) {
        let f = get(&own, &args[1]);
        if !matches!(f, Value::Nil) {
            return Ok(f);
        }
    }
    let f = find_impl(&p, &args[1], kind_of(x));
    if !matches!(f, Value::Nil) {
        return Ok(f);
    }
    let class = if matches!(x, Value::Nil) { "nil" } else { type_of(x) };
    let msg = format!(
        "No implementation of method: {} of protocol: {} found for class: {class}",
        print(&args[1]),
        print(&args[0])
    );
    Err(throw(cx, &msg))
}

fn throw(cx: &mut Cx<'_>, message: &str) -> Error {
    match errors::make("IllegalArgumentException", Value::string(message), Value::Nil, Value::Nil) {
        Ok(v) => errors::throw_value(cx.env(), v),
        Err(e) => e,
    }
}

/// `(plisp.proto/tname 'String)` → `java.lang.String`.
fn tname(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [Value::Nil] => Ok(Value::symbol_static("nil")),
        [Value::Symbol(s)] => {
            let s = String::from(&**s);
            Ok(Value::symbol(&full_name(cx, &s)?))
        }
        [other] => Err(Error::Eval(format!("a type is named by a symbol, not {}", print(other)))),
        _ => Err(arity_err("plisp.proto/tname", args.len())),
    }
}

/// `(satisfies? P x)`: true if `x`'s type, a parent or `Object` extends `P`.
fn satisfies(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p, x] = args else { return Err(arity_err("satisfies?", args.len())) };
    let p = proto_of(cx, p);
    if !matches!(reified(&p, x), Value::Nil) {
        return Ok(Value::Bool(true));
    }
    let m = find_impl(&p, &Value::Nil, kind_of(x));
    Ok(Value::Bool(!matches!(m, Value::Nil)))
}

/// `(extends? P t)`, `t` a type name as `type` gives it or a short name (`'String`).
fn extends(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p, t] = args else { return Err(arity_err("extends?", args.len())) };
    let p = proto_of(cx, p);
    let name = match t {
        Value::Nil => String::from("nil"),
        Value::Symbol(s) => {
            let s = String::from(&**s);
            full_name(cx, &s)?
        }
        other => return Err(Error::Eval(format!("a type is named by a symbol, not {}", print(other)))),
    };
    let m = find_impl(&p, &Value::Nil, Kind { name: &name, is_nil: name == "nil", record: false });
    Ok(Value::Bool(!matches!(m, Value::Nil)))
}

/// `(extenders P)`: the type names that extend `P`, or nil.
fn extenders(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p] = args else { return Err(arity_err("extenders", args.len())) };
    let impls = get(&proto_of(cx, p), &Value::keyword_static("impls"));
    match &impls {
        Value::Map(m) if !m.entries().is_empty() => {
            Value::list(m.entries().iter().map(|(k, _)| k.clone()).collect())
        }
        _ => Ok(Value::Nil),
    }
}

// ---- Records and types (CADR-0172 parts 2 and 3) -------------------------------------------

/// The tag of the template `deftag` made.
fn tag_of(t: &Value) -> Result<Gc<TypeTag>> {
    match t.tag() {
        Some(t) => Ok(t.clone()),
        None => Err(Error::Eval(format!("not a record or type: {}", print(t)))),
    }
}

/// `(plisp.proto/deftag 'R [:a :b])`: an empty record of the new type `<ns>.R`, the template
/// that its constructors copy the type from. Never seen by a program.
fn deftag(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [Value::Symbol(s), Value::Vector(fs)] = args else {
        return Err(arity_err("plisp.proto/deftag", args.len()));
    };
    let s = String::from(&**s);
    let name = full_name(cx, &s)?;
    let mut fields = Vec::new();
    crate::mem::reserve_exact(&mut fields, fs.items().len())?;
    fields.extend(fs.items().iter().cloned());
    let tag = Gc::new(TypeTag { name: name.as_str().into(), fields });
    Value::map(Vec::new())?.with_tag(Some(tag))
}

/// `(plisp.proto/record t a b)`: the record `{:a a :b b}` of `t`'s type.
fn record(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((t, vals)) = args.split_first_mut() else {
        return Err(arity_err("plisp.proto/record", 0));
    };
    let tag = tag_of(t)?;
    if vals.len() != tag.fields.len() {
        return Err(arity_err("plisp.proto/record", vals.len()));
    }
    let mut e = Vec::new();
    crate::mem::reserve_exact(&mut e, vals.len())?;
    for (f, v) in tag.fields.iter().zip(vals.iter_mut()) {
        e.push((f.clone(), core::mem::replace(v, Value::Nil)));
    }
    Value::map(e)?.with_tag(Some(tag))
}

/// `(plisp.proto/from-map t m)`: what `map->R` gives: the fields in order (nil when `m` has no
/// such key), then `m`'s other entries.
fn from_map(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [t, m] = args else {
        return Err(arity_err("plisp.proto/from-map", args.len()));
    };
    let tag = tag_of(t)?;
    let entries: &[(Value, Value)] = match &*m {
        Value::Nil => &[],
        Value::Map(m) => m.entries(),
        other => {
            return Err(Error::Eval(format!(
                "{} cannot be cast to java.util.Map",
                crate::seq::type_name(other)
            )));
        }
    };
    let mut e = Vec::new();
    crate::mem::reserve_exact(&mut e, tag.fields.len() + entries.len())?;
    for f in tag.fields.iter() {
        cx.step()?;
        let v = entries.iter().find(|(k, _)| k.equiv(f)).map_or(Value::Nil, |(_, v)| v.clone());
        e.push((f.clone(), v));
    }
    for (k, v) in entries {
        if !tag.fields.iter().any(|f| f.equiv(k)) {
            e.push((k.clone(), v.clone()));
        }
    }
    Value::map(e)?.with_tag(Some(tag))
}

fn obj(tag: Gc<TypeTag>, fields: Vec<Value>, impls: Value) -> Value {
    Value::Obj(Gc::new(Obj::Inst(Inst { tag, fields, impls })))
}

/// `(plisp.proto/inst t a b)`: a `deftype` value of `t`'s type with fields `a` and `b`.
fn inst(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let Some((t, vals)) = args.split_first_mut() else {
        return Err(arity_err("plisp.proto/inst", 0));
    };
    let tag = tag_of(t)?;
    if vals.len() != tag.fields.len() {
        return Err(arity_err("plisp.proto/inst", vals.len()));
    }
    let mut fields = Vec::new();
    crate::mem::reserve_exact(&mut fields, vals.len())?;
    fields.extend(vals.iter_mut().map(|v| core::mem::replace(v, Value::Nil)));
    Ok(obj(tag, fields, Value::Nil))
}

/// `(plisp.proto/field x 0)`: field 0 of a `deftype` value, inside its methods.
fn field(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [x, Value::Int(i)] = args else {
        return Err(arity_err("plisp.proto/field", args.len()));
    };
    if let Value::Obj(o) = &*x
        && let Obj::Inst(inst) = &**o
        && let Some(v) = usize::try_from(*i).ok().and_then(|i| inst.fields.get(i))
    {
        return Ok(v.clone());
    }
    Err(Error::Eval(format!("no field {i} in {}", print(x))))
}

/// `(plisp.proto/reify impls)`: a `reify` value, `impls` a map from protocol names to method
/// maps. Its type is `<ns>.reify`.
fn reify(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [impls] = args else {
        return Err(arity_err("plisp.proto/reify", args.len()));
    };
    let name = full_name(cx, "reify")?;
    let tag = Gc::new(TypeTag { name: name.as_str().into(), fields: Vec::new() });
    Ok(obj(tag, Vec::new(), core::mem::replace(impls, Value::Nil)))
}
