//! `try` (CADR-0130) and `with-out-str` (CADR-0129). The VM runs both as a tree; the
//! locals-clearing pass models them (`fnarity` `try_form`).
use super::{FormDef, FormFn, Tail};
use crate::corelib::errors;
use crate::eval::{Cx, Flow, recur_not_tail};
use crate::value::{Frame, Gc, Locals, Name};
use crate::{Error, Form, Result, Value, mem};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[
    FormDef {
        name: "try",
        f: FormFn::Special(sf_try),
        shadowable: false,
        cost: COST,
    },
    FormDef {
        name: "with-out-str",
        f: FormFn::Special(sf_with_out_str),
        shadowable: true,
        cost: COST,
    },
];

/// `sf_try` 176 B + `handle` 128 + `body` 48 + `Cx::eval_body` 64 = 416 B (thumbv8m release) → 7
/// units; `sf_with_out_str` 104 + 48 + 64 is under it.
const COST: usize = 7;

fn err<T>(msg: &str) -> Result<T> {
    Err(Error::Eval(msg.to_string()))
}

/// A clause: `(catch …)` or `(finally …)`, without its head.
fn clause<'f>(f: &'f Form, name: &str) -> Option<&'f [Form]> {
    match f {
        Form::List(v) => match v.split_first() {
            Some((Form::Symbol(h), rest)) if h == name => Some(rest),
            _ => None,
        },
        _ => None,
    }
}

/// A body that is not in tail position: a `recur` cannot leave it.
#[inline(never)]
fn body(forms: &[Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Value> {
    match cx.eval_body(forms, locals)? {
        Flow::Value(v) => Ok(v),
        Flow::Recur(vals) => Err(recur_not_tail(vals)),
    }
}

/// The parts of a `try`: the body, the `catch` clauses, the `finally` body.
type Parts<'f> = (&'f [Form], &'f [Form], Option<&'f [Form]>);

#[inline(never)]
fn parts(args: &[Form]) -> Result<Parts<'_>> {
    let is_clause = |f: &Form| clause(f, "catch").is_some() || clause(f, "finally").is_some();
    let n = args.iter().position(is_clause).unwrap_or(args.len());
    let (forms, mut clauses) = args.split_at(n);
    let mut last = None;
    if let Some((f, rest)) = clauses.split_last()
        && let Some(b) = clause(f, "finally")
    {
        last = Some(b);
        clauses = rest;
    }
    for c in clauses {
        let Some(c) = clause(c, "catch") else {
            return err(match clause(c, "finally") {
                Some(_) => "finally clause must be last in try expression",
                None => "Only catch or finally clause can follow catch in try expression",
            });
        };
        let [class, Form::Symbol(name), ..] = c else {
            return err("catch requires a class and a name");
        };
        if name.contains('/') {
            return Err(Error::Eval(format!("Can't bind qualified name: {}", &**name)));
        }
        match class {
            Form::Symbol(s) if errors::find_class(s).is_some() => {}
            Form::Keyword(k) if k == "default" => {}
            Form::Symbol(s) => return Err(Error::Eval(format!("Unable to resolve classname: {}", &**s))),
            _ => return err("catch requires a class and a name"),
        }
    }
    Ok((forms, clauses, last))
}

/// `(try body* (catch Class e body*)* (finally body*)?)`.
fn sf_try<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let (forms, clauses, last) = parts(args)?;
    let mut out = body(forms, cx, locals);
    if let Err(e) = out {
        out = handle(e, clauses, cx, locals);
    }
    if let Some(last) = last
        && !out.as_ref().is_err_and(|e| errors::uncatchable(cx.env(), e))
    {
        // what is being thrown is kept while the body runs
        let thrown = cx.env().hooks().thrown.take();
        let trace = cx.env().trace().take();
        body(last, cx, locals)?;
        cx.env().hooks().thrown.replace(thrown);
        cx.env().trace().replace(trace);
    }
    out.map(Tail::Value)
}

/// The first clause that takes `e`, or `e` again.
#[inline(never)]
fn handle(e: Error, clauses: &[Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Value> {
    if clauses.is_empty() || errors::uncatchable(cx.env(), &e) {
        return Err(e);
    }
    let v = errors::caught(cx.env(), &e)?;
    for c in clauses {
        let Some([class, Form::Symbol(name), forms @ ..]) = clause(c, "catch") else {
            continue;
        };
        let class = match class {
            Form::Symbol(s) => errors::find_class(s),
            _ => None,
        };
        if errors::catches(class, &v) {
            drop(cx.env().hooks().thrown.take());
            // a later error names its own lines (CADR-0125)
            cx.env().trace().borrow_mut().clear();
            let mut b: Vec<(Name, Value)> = mem::with_capacity(1)?;
            mem::check(core::mem::size_of::<Frame>() + name.len() + 64)?;
            b.push((Name::from(&**name), v));
            let scope = Some(Gc::new(Frame::new(b, locals.clone())));
            return body(forms, cx, &scope);
        }
    }
    Err(e)
}

/// `(with-out-str body*)`: what the body prints, as a string.
fn sf_with_out_str<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let env = cx.env();
    mem::reserve(&mut env.hooks().captures.borrow_mut(), 1)?;
    env.hooks().captures.borrow_mut().push(String::new());
    let out = body(args, cx, locals);
    let text = env.hooks().captures.borrow_mut().pop().unwrap_or_default();
    out?;
    mem::check(text.len() + 16)?;
    Ok(Tail::Value(Value::string(&text)))
}
