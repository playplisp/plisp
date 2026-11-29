//! `defmulti` and `defmethod` (CORE-7 batch B10, CADR-0150). The tables and the dispatch are
//! `corelib::multi`; these two macros only build its calls.
//!
//! `(defmulti name doc? attrs? dispatch-fn & {:default d :hierarchy h})` is a special form: when
//! `name` already holds a multimethod it gives nil and keeps it and its methods, as Clojure does;
//! else it evaluates `(def name (clojure.core/let [ mm (plisp.multi/new 'name dispatch-fn d h)]
//!   (clojure.core/fn [&  args] (plisp.multi/dispatch  mm  args))))`. The hidden names (a leading space) are the mark
//! `corelib::multi` checks: no user function has the parameter vector `[&  args]`.
//!
//! `(defmethod name dv & fn-tail)` → `(plisp.multi/add name dv (clojure.core/fn & fn-tail))`.
use super::{FormDef, FormFn, Tail, err};
use crate::corelib::multi::{ARGS, is_multi};
use crate::eval::Cx;
use crate::value::Locals;
use crate::{Form, Result, Value};
use alloc::format;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[
    FormDef {
        name: "defmulti",
        f: FormFn::Special(sf_defmulti),
        shadowable: true,
        cost: COST_DEFMULTI,
    },
    FormDef {
        name: "defmethod",
        f: FormFn::Macro(expand_defmethod),
        shadowable: true,
        cost: COST_MACRO,
    },
];

/// As `compat::COST_MACRO`: both expanders are small and call nothing deep (re-measure with the
/// thumbv8m release build when they change).
const COST_MACRO: usize = 9;
/// `sf_defmulti` builds the `def` form (as an expander) and evaluates it with `cx.eval`, which
/// pays its own `COST_FORM`: the macro figure covers it.
const COST_DEFMULTI: usize = 9;

fn sym(s: &str) -> Form {
    Form::Symbol(s.to_string().into())
}

fn list(items: Vec<Form>) -> Form {
    Form::List(items.into())
}

fn sf_defmulti<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let def = expand_defmulti(args)?;
    if let Some(Form::Symbol(name)) = args.first() {
        let local = match crate::value::split_ns(name) {
            (Some(ns), n) if *cx.env().current_ns().name == *ns => crate::value::Name::try_from_str(n).ok(),
            (Some(_), _) => None,
            (None, _) => Some(name.clone()),
        };
        if let Some(var) = local.and_then(|l| cx.env().var(&l))
            && var.root.borrow().as_ref().is_some_and(is_multi)
        {
            return Ok(Tail::Value(Value::Nil));
        }
    }
    Ok(Tail::Value(cx.eval(&def, locals)?))
}

/// The `def` form `defmulti` evaluates.
fn expand_defmulti(args: &[Form]) -> Result<Form> {
    let Some((name @ Form::Symbol(_), mut rest)) = args.split_first() else {
        return err("defmulti needs a name");
    };
    if let Some((Form::Str(_), r)) = rest.split_first() {
        rest = r;
    }
    if let Some((Form::Map(_), r)) = rest.split_first() {
        rest = r;
    }
    let Some((dispatch, opts)) = rest.split_first() else {
        return err(&format!("Wrong number of args ({}) passed to: defmulti", args.len()));
    };
    if opts.len() % 2 != 0 {
        return err("defmulti options must be keyword-value pairs");
    }
    let mut default = Form::Keyword("default".into());
    let mut hierarchy = Form::Nil;
    for pair in opts.chunks(2) {
        match &pair[0] {
            Form::Keyword(k) if k.as_ref() == "default" => default = pair[1].clone(),
            Form::Keyword(k) if k.as_ref() == "hierarchy" => hierarchy = pair[1].clone(),
            other => {
                let mut s = alloc::string::String::new();
                crate::expand::print_form(other, &mut s);
                return err(&format!("defmulti has no option {s}"));
            }
        }
    }
    let mm = sym(" mm");
    let argv = sym(ARGS);
    let state = list(vec![
        sym("plisp.multi/new"),
        list(vec![sym("quote"), name.clone()]),
        dispatch.clone(),
        default,
        hierarchy,
    ]);
    let body = list(vec![sym("plisp.multi/dispatch"), mm.clone(), argv.clone()]);
    let f = list(vec![sym("clojure.core/fn"), Form::Vector(vec![sym("&"), argv].into()), body]);
    let value = list(vec![sym("clojure.core/let"), Form::Vector(vec![mm, state].into()), f]);
    Ok(list(vec![sym("def"), name.clone(), value]))
}

fn expand_defmethod(args: &[Form]) -> Result<Form> {
    let [name, dv, tail @ ..] = args else {
        return err(&format!("Wrong number of args ({}) passed to: defmethod", args.len()));
    };
    let mut f = Vec::with_capacity(tail.len() + 1);
    f.push(sym("clojure.core/fn"));
    f.extend(tail.iter().cloned());
    Ok(list(vec![sym("plisp.multi/add"), name.clone(), dv.clone(), list(f)]))
}
