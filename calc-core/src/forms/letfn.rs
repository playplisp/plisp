//! `letfn` (CORE-7 batch B1): `(letfn [(f [x] …) (g [y] …)] body)`, functions that see each other.
//!
//! Each name is first bound to a small forwarder over a hidden volatile (a name with a leading
//! space, which no user code can write); then each real function is made, with the forwarders in
//! scope, and stored in its volatile:
//!
//! `(let [" f" (volatile! nil) f (fn [& a] (apply (deref " f") a)) …]
//!    (vreset! " f" (fn f [x] …)) … body)`
//!
//! A function calls itself directly (its own `fn` name); it calls the others through their
//! forwarders.
use super::{FormDef, FormFn, err};
use crate::{Form, Result};
use alloc::format;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[FormDef {
    name: "letfn",
    f: FormFn::Macro(expand_letfn),
    shadowable: true,
    cost: COST_MACRO,
}];

/// As `forms::multi::COST_MACRO`: a small expander that calls nothing deep.
const COST_MACRO: usize = 9;

fn sym(s: &str) -> Form {
    Form::Symbol(s.to_string().into())
}

fn list(items: Vec<Form>) -> Form {
    Form::List(items.into())
}

fn expand_letfn(args: &[Form]) -> Result<Form> {
    let Some((Form::Vector(specs), body)) = args.split_first() else {
        return err("letfn requires a vector for its binding");
    };
    let mut binds = Vec::with_capacity(specs.len() * 4);
    let mut sets = Vec::with_capacity(specs.len() + body.len() + 2);
    sets.push(sym("clojure.core/let"));
    for spec in specs.iter() {
        let Form::List(l) = spec else {
            return err("letfn: each binding is (name [params] body…)");
        };
        let Some((name @ Form::Symbol(n), tail)) = l.split_first() else {
            return err("letfn: each binding is (name [params] body…)");
        };
        let cell = sym(&format!(" {n}"));
        binds.push(cell.clone());
        binds.push(list(vec![sym("clojure.core/volatile!"), Form::Nil]));
        binds.push(name.clone());
        binds.push(list(vec![
            sym("clojure.core/fn"),
            Form::Vector(vec![sym("&"), sym(" a")].into()),
            list(vec![
                sym("clojure.core/apply"),
                list(vec![sym("clojure.core/deref"), cell.clone()]),
                sym(" a"),
            ]),
        ]));
        let mut f = Vec::with_capacity(tail.len() + 2);
        f.push(sym("clojure.core/fn"));
        f.push(name.clone());
        f.extend(tail.iter().cloned());
        sets.push(list(vec![sym("clojure.core/vreset!"), cell, list(f)]));
    }
    // `(let [binds…] (vreset! …)… body…)`
    let mut out = Vec::with_capacity(sets.len() + body.len() + 1);
    out.push(sym("clojure.core/let"));
    out.push(Form::Vector(binds.into()));
    out.extend(sets.into_iter().skip(1));
    out.extend(body.iter().cloned());
    Ok(list(out))
}
