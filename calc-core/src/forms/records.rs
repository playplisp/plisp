//! `defrecord`, `deftype` and `reify` (CADR-0172 parts 2 and 3). They expand to plain code; the
//! values are made by `corelib::proto` (`plisp.proto/record`, `inst`, `reify`).
//!
//! - `(defrecord R [a b] P (m [this x] body…) …)` →
//!   ```text
//!   (do (let [ t (plisp.proto/deftag 'R [:a :b])]
//!         (def ->R (fn ->R [ f0  f1] (plisp.proto/record  t  f0  f1)))
//!         (def map->R (fn map->R [ m] (plisp.proto/from-map  t  m))))
//!       (alter-var-root (var P) assoc-in [:impls (plisp.proto/tname 'R)]
//!         {:m (fn ([ s0  s1] (let [a (get  s0 :a) b (get  s0 :b) this  s0 x  s1] body…)))})
//!       (plisp.proto/tname 'R))
//!   ```
//!   The fields are locals inside the methods, and the method's own parameters shadow them, as
//!   in Clojure.
//! - `deftype` is the same with `->T` only, `plisp.proto/inst`, and `(plisp.proto/field  s0 0)`
//!   for a field.
//! - `(reify P (m [this] …) …)` → `(plisp.proto/reify (hash-map (get P :qname) {:m (fn …)} …))`:
//!   its methods close over the locals where it is, so each value keeps its own.
//!
//! As in Clojure, a method with more than one arity is written once per arity (`(m [this] …)
//! (m [this x] …)`); the `extend-type` form `(m ([this] …) ([this x] …))` is taken too. Only
//! protocols can be implemented: `Object` and Java interfaces cannot (DIVERGENCES).
use super::protocols::{kw, list, quote, sym, var_of};
use super::{FormDef, FormFn, err};
use crate::{Form, Result};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[
    FormDef { name: "defrecord", f: FormFn::Macro(defrecord), shadowable: true, cost: COST },
    FormDef { name: "deftype", f: FormFn::Macro(deftype), shadowable: true, cost: COST },
    FormDef { name: "reify", f: FormFn::Macro(reify), shadowable: true, cost: COST },
];

/// As `forms::protocols::COST`.
const COST: usize = 9;

/// A hidden local: a reader cannot make a name that starts with a space.
fn hidden(prefix: &str, i: usize) -> Form {
    sym(&format!(" {prefix}{i}"))
}

/// How a method sees the fields of `this`.
#[derive(Clone, Copy)]
enum Fields<'a> {
    /// `(get this :a)`.
    Record(&'a [String]),
    /// `(plisp.proto/field this 0)`.
    Type(&'a [String]),
    /// None: `reify` closes over its locals.
    None,
}

/// One protocol and its methods, grouped by name: `(name, arities)`, each arity `(params, body)`.
struct Group<'a> {
    proto: &'a Form,
    methods: Vec<(String, Vec<(&'a [Form], &'a [Form])>)>,
}

/// The groups `P methods… Q methods…` after the fields.
fn groups<'a>(what: &str, specs: &'a [Form]) -> Result<Vec<Group<'a>>> {
    let mut out: Vec<Group<'a>> = Vec::new();
    for f in specs {
        match f {
            Form::Symbol(p) => {
                let short = p.rsplit(['.', '/']).next().unwrap_or(p);
                if short == "Object" {
                    return err(&format!(
                        "{what}: Object methods (toString, equals, hashCode) are not supported; implement a protocol"
                    ));
                }
                out.push(Group { proto: f, methods: Vec::new() });
            }
            Form::List(items) => {
                let Some(g) = out.last_mut() else {
                    return err(&format!("{what}: a protocol name comes before its methods"));
                };
                let Some((Form::Symbol(m), rest)) = items.split_first() else {
                    return err(&format!("{what}: a method is a list like (m [this] body)"));
                };
                let mut arities = Vec::new();
                match rest.split_first() {
                    Some((Form::Vector(ps), body)) => arities.push((&ps[..], body)),
                    _ if !rest.is_empty() && rest.iter().all(|a| matches!(a, Form::List(_))) => {
                        for a in rest {
                            #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
                            let Form::List(a) = a else { unreachable!() };
                            match a.split_first() {
                                Some((Form::Vector(ps), body)) => arities.push((&ps[..], body)),
                                _ => return err(&format!("{what}: method {m} needs a parameter vector")),
                            }
                        }
                    }
                    _ => return err(&format!("{what}: method {m} needs a parameter vector")),
                }
                let name = String::from(&**m);
                match g.methods.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, a)) => a.extend(arities),
                    None => g.methods.push((name, arities)),
                }
            }
            // Options such as `:load-ns true` are taken and ignored, as are their values.
            Form::Keyword(_) | Form::Bool(_) => {}
            _ => return err(&format!("{what}: expected a protocol name or a method")),
        }
    }
    Ok(out)
}

/// `(fn ([ s0  s1] (let [fields… this  s0 x  s1] body…)) …)`.
fn method_fn(what: &str, name: &str, arities: &[(&[Form], &[Form])], fields: Fields<'_>) -> Result<Form> {
    // No self-name: inside the body `name` is the protocol function, which dispatches again.
    let mut fun = vec![sym("clojure.core/fn")];
    for (params, body) in arities {
        if params.is_empty() {
            return err(&format!("{what}: method {name} needs at least one parameter (this)"));
        }
        if params.iter().any(|p| matches!(p, Form::Symbol(s) if &**s == "&")) {
            return err(&format!("{what}: method {name} cannot take & args"));
        }
        let names: Vec<Form> = (0..params.len()).map(|i| hidden("s", i)).collect();
        let mut binds = Vec::new();
        let this = names[0].clone();
        match fields {
            Fields::Record(fs) => {
                for f in fs {
                    binds.push(sym(f));
                    binds.push(list(vec![sym("clojure.core/get"), this.clone(), kw(f)]));
                }
            }
            Fields::Type(fs) => {
                for (i, f) in fs.iter().enumerate() {
                    binds.push(sym(f));
                    binds.push(list(vec![sym("plisp.proto/field"), this.clone(), Form::Int(i as i64)]));
                }
            }
            Fields::None => {}
        }
        for (p, n) in params.iter().zip(names.iter()) {
            binds.push(p.clone());
            binds.push(n.clone());
        }
        let mut let_form = vec![sym("clojure.core/let"), Form::Vector(binds.into())];
        let_form.extend(body.iter().cloned());
        fun.push(list(vec![Form::Vector(names.into()), list(let_form)]));
    }
    Ok(list(fun))
}

/// `{:m (fn …) …}` for one group.
fn method_map(what: &str, g: &Group<'_>, fields: Fields<'_>) -> Result<Form> {
    let mut entries = Vec::new();
    for (name, arities) in &g.methods {
        entries.push((kw(name), method_fn(what, name, arities, fields)?));
    }
    Ok(Form::Map(entries.into()))
}

/// The name and field names of `defrecord`/`deftype`.
fn head<'a>(what: &str, args: &'a [Form]) -> Result<(&'a Form, Vec<String>, &'a [Form])> {
    let [name @ Form::Symbol(_), Form::Vector(fs), rest @ ..] = args else {
        return err(&format!("{what} needs a name and a vector of fields"));
    };
    let mut fields = Vec::new();
    for f in fs.iter() {
        match f {
            Form::Symbol(s) if fields.iter().any(|f: &String| f == &**s) => {
                return err(&format!("{what}: duplicate field {s}"));
            }
            Form::Symbol(s) if !s.contains('/') && &**s != "&" => fields.push(String::from(&**s)),
            _ => return err(&format!("{what}: a field is a plain symbol")),
        }
    }
    Ok((name, fields, rest))
}

/// `(plisp.proto/tname 'R)`: the type's full name, `user.R`.
fn tname(name: &Form) -> Form {
    list(vec![sym("plisp.proto/tname"), quote(name.clone())])
}

/// `(def ->R (fn ->R [ f0  f1] (plisp.proto/<make>  t  f0  f1)))`.
fn ctor(prefix: &str, name: &str, make: &str, n: usize) -> Form {
    let fname = format!("{prefix}{name}");
    let ps: Vec<Form> = (0..n).map(|i| hidden("f", i)).collect();
    let mut call = vec![sym(make), hidden("t", 0)];
    call.extend(ps.iter().cloned());
    list(vec![
        sym("def"),
        sym(&fname),
        list(vec![sym("clojure.core/fn"), sym(&fname), Form::Vector(ps.into()), list(call)]),
    ])
}

fn define(what: &str, args: &[Form], record: bool) -> Result<Form> {
    let (name, fields, specs) = head(what, args)?;
    #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
    let Form::Symbol(n) = name else { unreachable!() };
    let groups = groups(what, specs)?;
    let field_kws: Vec<Form> = fields.iter().map(|f| kw(f)).collect();
    let deftag = list(vec![sym("plisp.proto/deftag"), quote(name.clone()), Form::Vector(field_kws.into())]);
    let mut lets = vec![sym("clojure.core/let"), Form::Vector(vec![hidden("t", 0), deftag].into())];
    if record {
        lets.push(ctor("->", n, "plisp.proto/record", fields.len()));
        let m = hidden("m", 0);
        lets.push(list(vec![
            sym("def"),
            sym(&format!("map->{n}")),
            list(vec![
                sym("clojure.core/fn"),
                sym(&format!("map->{n}")),
                Form::Vector(vec![m.clone()].into()),
                list(vec![sym("plisp.proto/from-map"), hidden("t", 0), m]),
            ]),
        ]));
    } else {
        lets.push(ctor("->", n, "plisp.proto/inst", fields.len()));
    }
    let mut out = vec![sym("do"), list(lets)];
    let fields = if record { Fields::Record(&fields) } else { Fields::Type(&fields) };
    for g in &groups {
        out.push(list(vec![
            sym("clojure.core/alter-var-root"),
            var_of(g.proto)?,
            sym("clojure.core/assoc-in"),
            Form::Vector(vec![kw("impls"), tname(name)].into()),
            method_map(what, g, fields)?,
        ]));
    }
    out.push(tname(name));
    Ok(list(out))
}

fn defrecord(args: &[Form]) -> Result<Form> {
    define("defrecord", args, true)
}

fn deftype(args: &[Form]) -> Result<Form> {
    define("deftype", args, false)
}

fn reify(args: &[Form]) -> Result<Form> {
    let groups = groups("reify", args)?;
    let mut hm = vec![sym("clojure.core/hash-map")];
    for g in &groups {
        hm.push(list(vec![sym("clojure.core/get"), g.proto.clone(), kw("qname")]));
        hm.push(method_map("reify", g, Fields::None)?);
    }
    Ok(list(vec![sym("plisp.proto/reify"), list(hm)]))
}
