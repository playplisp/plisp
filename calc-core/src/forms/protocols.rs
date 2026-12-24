//! `defprotocol`, `extend-type`, `extend-protocol` and `extend` (CADR-0172 part 1). They expand
//! to plain code; the dispatch is `corelib::proto`.
//!
//! - `(defprotocol P doc? opts* (m [this] [this x] doc?) …)` →
//!   `(do (def P {:name 'P :sigs {:m '([this] [this x])} :impls {}})
//!        (defn m ([ p0] (plisp.proto/call (var P) :m  p0)) …) … 'P)`.
//!   The parameters are hidden names, so a destructuring pattern in a signature is harmless.
//! - `(extend-type T P (m [this] body…) (m ([a] …) ([a b] …)) Q …)` →
//!   `(do (alter-var-root (var P) assoc-in [:impls (plisp.proto/tname 'T)] {:m (fn …)}) … nil)`.
//! - `(extend-protocol P T1 methods… T2 methods…)` is `extend-type` once per type.
//! - `(extend T P {:m f} Q {…})` is the same with the method maps given as values.
use super::{FormDef, FormFn, err};
use crate::{Form, Result};
use alloc::format;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[
    FormDef { name: "defprotocol", f: FormFn::Macro(defprotocol), shadowable: true, cost: COST },
    FormDef { name: "extend-type", f: FormFn::Macro(extend_type), shadowable: true, cost: COST },
    FormDef { name: "extend-protocol", f: FormFn::Macro(extend_protocol), shadowable: true, cost: COST },
    FormDef { name: "extend", f: FormFn::Macro(extend), shadowable: true, cost: COST },
];

/// As `forms::letfn::COST_MACRO`: a small expander that calls nothing deep.
const COST: usize = 9;

pub(super) fn sym(s: &str) -> Form {
    Form::Symbol(s.to_string().into())
}

pub(super) fn kw(s: &str) -> Form {
    Form::Keyword(s.to_string().into())
}

pub(super) fn list(items: Vec<Form>) -> Form {
    Form::List(items.into())
}

pub(super) fn quote(f: Form) -> Form {
    list(vec![sym("quote"), f])
}

fn name_of(f: &Form) -> Option<&str> {
    match f {
        Form::Symbol(s) => Some(s),
        _ => None,
    }
}

/// `(var P)`.
pub(super) fn var_of(p: &Form) -> Result<Form> {
    match p {
        Form::Symbol(_) => Ok(list(vec![sym("var"), p.clone()])),
        _ => err("a protocol is named by a symbol"),
    }
}

fn defprotocol(args: &[Form]) -> Result<Form> {
    let Some((p @ Form::Symbol(pname), rest)) = args.split_first() else {
        return err("defprotocol needs a name");
    };
    // A docstring, then option pairs (`:extend-via-metadata true`), then the signatures.
    let mut rest = rest;
    if let Some((Form::Str(_), r)) = rest.split_first() {
        rest = r;
    }
    while let [Form::Keyword(_), _, r @ ..] = rest {
        rest = r;
    }
    let mut out = vec![sym("do")];
    let mut sigs = Vec::new();
    let mut methods = Vec::new();
    for sig in rest {
        let Form::List(items) = sig else {
            return err(&format!("defprotocol {pname}: a method is a list like (m [this])"));
        };
        let Some((Form::Symbol(m), arities)) = items.split_first() else {
            return err(&format!("defprotocol {pname}: a method needs a name"));
        };
        let vecs: Vec<&Form> = arities.iter().filter(|a| matches!(a, Form::Vector(_))).collect();
        if vecs.is_empty() {
            return err(&format!("defprotocol {pname}: method {m} needs a parameter vector"));
        }
        let mut fn_arities = Vec::new();
        for v in &vecs {
            #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
            let Form::Vector(ps) = v else { unreachable!() };
            if ps.is_empty() {
                return err(&format!("defprotocol {pname}: method {m} needs at least one parameter"));
            }
            if ps.iter().any(|p| name_of(p) == Some("&")) {
                return err(&format!("defprotocol {pname}: method {m} cannot take & args"));
            }
            let names: Vec<Form> = (0..ps.len()).map(|i| sym(&format!(" p{i}"))).collect();
            let mut call = vec![sym("plisp.proto/call"), var_of(p)?, kw(m)];
            call.extend(names.iter().cloned());
            fn_arities.push(list(vec![Form::Vector(names.into()), list(call)]));
        }
        sigs.push((kw(m), quote(list(vecs.into_iter().cloned().collect()))));
        let mut defn = vec![sym("clojure.core/defn"), Form::Symbol(m.clone())];
        defn.extend(fn_arities);
        methods.push(list(defn));
    }
    let map = Form::Map(
        vec![
            (kw("name"), quote(p.clone())),
            // The full name, `user.P`: what a `reify` value keys its methods by (CADR-0172).
            (kw("qname"), list(vec![sym("plisp.proto/tname"), quote(p.clone())])),
            (kw("sigs"), Form::Map(sigs.into())),
            (kw("impls"), Form::Map(Vec::new().into())),
        ]
        .into(),
    );
    out.push(list(vec![sym("def"), p.clone(), map]));
    out.extend(methods);
    out.push(quote(p.clone()));
    Ok(list(out))
}

/// `(m [this] body…)` or `(m ([a] …) ([a b] …))` → `(:m, (fn …))`.
fn method(f: &Form) -> Result<(Form, Form)> {
    let Form::List(items) = f else {
        return err("a method is a list like (m [this] body)");
    };
    let Some((Form::Symbol(m), body)) = items.split_first() else {
        return err("a method needs a name");
    };
    // No self-name: inside the body `m` is the protocol function, which dispatches again.
    let mut fun = vec![sym("clojure.core/fn")];
    fun.extend(body.iter().cloned());
    Ok((kw(m), list(fun)))
}

/// `(alter-var-root (var P) assoc-in [:impls (plisp.proto/tname 'T)] mmap)`.
fn extend_one(t: &Form, p: &Form, mmap: Form) -> Result<Form> {
    let tname = list(vec![sym("plisp.proto/tname"), quote(t.clone())]);
    Ok(list(vec![
        sym("clojure.core/alter-var-root"),
        var_of(p)?,
        sym("clojure.core/assoc-in"),
        Form::Vector(vec![kw("impls"), tname].into()),
        mmap,
    ]))
}

/// The groups `P methods… Q methods…` of `extend-type`.
fn groups(t: &Form, specs: &[Form], out: &mut Vec<Form>) -> Result<()> {
    let mut i = 0;
    while i < specs.len() {
        let p = &specs[i];
        if !matches!(p, Form::Symbol(_)) {
            return err("extend-type: a protocol name comes before its methods");
        }
        i += 1;
        let mut ms = Vec::new();
        while let Some(f @ Form::List(_)) = specs.get(i) {
            ms.push(method(f)?);
            i += 1;
        }
        out.push(extend_one(t, p, Form::Map(ms.into()))?);
    }
    Ok(())
}

fn extend_type(args: &[Form]) -> Result<Form> {
    let Some((t, specs)) = args.split_first() else {
        return err("extend-type needs a type");
    };
    let mut out = vec![sym("do")];
    groups(t, specs, &mut out)?;
    out.push(Form::Nil);
    Ok(list(out))
}

fn extend_protocol(args: &[Form]) -> Result<Form> {
    let Some((p, specs)) = args.split_first() else {
        return err("extend-protocol needs a protocol");
    };
    let mut out = vec![sym("do")];
    let mut i = 0;
    while i < specs.len() {
        let t = &specs[i];
        if !matches!(t, Form::Symbol(_) | Form::Nil) {
            return err("extend-protocol: a type name comes before its methods");
        }
        i += 1;
        let mut ms = Vec::new();
        while let Some(f @ Form::List(_)) = specs.get(i) {
            ms.push(method(f)?);
            i += 1;
        }
        out.push(extend_one(t, p, Form::Map(ms.into()))?);
    }
    out.push(Form::Nil);
    Ok(list(out))
}

fn extend(args: &[Form]) -> Result<Form> {
    let Some((t, pairs)) = args.split_first() else {
        return err("extend needs a type");
    };
    if pairs.len() % 2 != 0 {
        return err("extend takes a type, then protocols and method maps in pairs");
    }
    let mut out = vec![sym("do")];
    for pair in pairs.chunks(2) {
        out.push(extend_one(t, &pair[0], pair[1].clone())?);
    }
    out.push(Form::Nil);
    Ok(list(out))
}
