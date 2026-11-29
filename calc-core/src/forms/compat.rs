//! Small `clojure.core` macros (CORE-7 batch B1, `docs/workstreams/WS-RT/clojure-core-coverage.md`
//! §2): `as->`, `cond->>`, `condp`, `when-some`, `if-some`, `when-first`, `comment`, `while`,
//! `assert`, `lazy-cat`, `doto`, and `defonce` (a `Special`: it reads the var before it decides).
//!
//! **Every macro row expands into forms the evaluator already knows** (`let`, `if`, `loop`,
//! `throw`, …). In a compiled function the VM runs them as a `Tree` op (its macro arm in
//! `vm.rs` takes only `->` and `->>` today); results are the same, only slower. None is in
//! `fnarity::NO_CAPTURE`: the locals-clearing pass treats them as opaque and pins the locals they
//! name, which is always correct, never a use after clear.
//!
//! **Hygiene.** A value the expansion keeps is bound to a hidden local whose name starts with a
//! space (CADR-0065 Decision 5), so no user form can name it. Its number is one more than any
//! hidden name in the macro's own arguments (`fresh`): `cond->>` and `doto` put their hidden
//! local into a step, and the step may be another of these macros, which must not bind the same
//! name around it (the B1 review's MAJOR 1; `more.rs` `hidden_name` does the same for `->>`).
//! Core functions and shadowable forms in an expansion are written `clojure.core/…`, which a
//! local or a var of the same name does not hide.
use super::{FormDef, FormFn, Tail, cond, err};
use crate::eval::Cx;
use crate::value::Locals;
use crate::{Form, Result, Value};
use alloc::format;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[
    FormDef {
        name: "as->",
        f: FormFn::Macro(expand_as),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "cond->>",
        f: FormFn::Macro(expand_cond_thread_last),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "condp",
        f: FormFn::Macro(expand_condp),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "when-some",
        f: FormFn::Macro(expand_when_some),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "if-some",
        f: FormFn::Macro(expand_if_some),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "when-first",
        f: FormFn::Macro(expand_when_first),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "comment",
        f: FormFn::Macro(expand_comment),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "while",
        f: FormFn::Macro(expand_while),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "assert",
        f: FormFn::Macro(expand_assert),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "lazy-cat",
        f: FormFn::Macro(expand_lazy_cat),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "doto",
        f: FormFn::Macro(expand_doto),
        shadowable: true,
        cost: COST_MACRO,
    },
    FormDef {
        name: "defonce",
        f: FormFn::Special(sf_defonce),
        shadowable: true,
        cost: COST_DEFONCE,
    },
];

// Row costs in 64-byte units (see `forms/mod.rs`). A macro row's expander runs on top of
// `eval::expand` (128 B) before the expansion evaluates, as for `->` (`cond.rs` `COST_THREAD`),
// so the cost covers that peak. Measured 2026-11-25 on thumbv8m release (register pushes +
// `sub sp`): `expand_cond_thread_last` 224 B + `cond::thread_steps` (176 B, `COST_THREAD`'s
// figure) = 400 B is the deepest; `expand_when_some` 112 + `if_some` 160 + `fresh` 48 = 320 B;
// `expand_condp` 248 + `fresh` 48 = 296 B; the others are under 200 B. 128 + 400 = 528 B, rounded
// up: 9 units for every macro row.
const COST_MACRO: usize = 9;
/// `sf_defonce` 104 B down to its `cx.eval` of the `def` form (which pays its own `COST_FORM`).
const COST_DEFONCE: usize = 2;

/// A hidden local name, `" h<N>"`, with `N` one more than the number of any hidden `" h<k>"`
/// in `args` (a leading space: no user form can name one). The walk uses a heap stack, not
/// recursion, so a deep form costs no device stack.
fn fresh(args: &[Form]) -> u32 {
    let mut top = 0u32;
    let mut work: Vec<&Form> = args.iter().collect();
    while let Some(f) = work.pop() {
        match f {
            Form::Symbol(s) => {
                if let Some(n) = s.as_ref().strip_prefix(" h").and_then(|d| d.parse::<u32>().ok()) {
                    top = top.max(n.saturating_add(1));
                }
            }
            Form::List(v) | Form::Vector(v) | Form::Set(v) => work.extend(v.iter()),
            Form::Map(p) => {
                for (k, v) in p.iter() {
                    work.push(k);
                    work.push(v);
                }
            }
            _ => {}
        }
    }
    top
}

fn hidden(n: u32) -> Form {
    Form::Symbol(format!(" h{n}").into())
}

fn sym(s: &str) -> Form {
    Form::Symbol(s.to_string().into())
}

fn list(items: Vec<Form>) -> Form {
    Form::List(items.into())
}

fn vector(items: Vec<Form>) -> Form {
    Form::Vector(items.into())
}

fn arity(n: usize, name: &str) -> Result<Form> {
    err(&format!("Wrong number of args ({n}) passed to: {name}"))
}

/// `(as-> expr name form* last)` → `(let [name expr name form …] last)`; with no forms, `name`.
fn expand_as(args: &[Form]) -> Result<Form> {
    let [expr, name, steps @ ..] = args else {
        return arity(args.len(), "as->");
    };
    // As Clojure: every step but the last is bound; the last is the body, in tail position.
    let (body, init) = match steps.split_last() {
        Some((last, init)) => (last.clone(), init),
        None => (name.clone(), steps),
    };
    let mut binds = Vec::with_capacity(2 + 2 * init.len());
    binds.push(name.clone());
    binds.push(expr.clone());
    for s in init {
        binds.push(name.clone());
        binds.push(s.clone());
    }
    Ok(list(vec![sym("let"), vector(binds), body]))
}

/// `(cond->> expr test step …)` → `(let [ h expr  h (if test (->> h step)  h) …] (if test (->> h
/// step)  h))`, each step threaded as `->>` threads it.
fn expand_cond_thread_last(args: &[Form]) -> Result<Form> {
    let Some((expr, clauses)) = args.split_first() else {
        return arity(0, "cond->>");
    };
    if clauses.len() % 2 != 0 {
        return err("cond->> requires an even number of forms after the expression");
    }
    let v = hidden(fresh(args));
    let mut binds = Vec::with_capacity(2 + clauses.len());
    binds.push(v.clone());
    binds.push(expr.clone());
    let mut body = v.clone();
    let n = clauses.len() / 2;
    for (i, pair) in clauses.chunks(2).enumerate() {
        let step = cond::thread_steps(&v, core::slice::from_ref(&pair[1]), true)?;
        let test = list(vec![sym("if"), pair[0].clone(), step, v.clone()]);
        // As Clojure: the last step is the body, in tail position.
        if i + 1 == n {
            body = test;
        } else {
            binds.push(v.clone());
            binds.push(test);
        }
    }
    Ok(list(vec![sym("let"), vector(binds), body]))
}

/// `(condp pred expr c r … default?)`: the first `c` for which `(pred c expr)` is truthy gives
/// `r`; with `c :>> f` it gives `(f (pred c expr))`. No match: the default, else an
/// `IllegalArgumentException` "No matching clause: <expr>".
fn expand_condp(args: &[Form]) -> Result<Form> {
    let [pred, expr, clauses @ ..] = args else {
        return arity(args.len(), "condp");
    };
    let n = fresh(args);
    let (p, e, hit) = (hidden(n), hidden(n + 1), hidden(n + 2));
    // Parse the clauses into (test, result, is_arrow), plus the default.
    let mut rows: Vec<(&Form, &Form, bool)> = Vec::new();
    let mut i = 0;
    let mut default = None;
    while i < clauses.len() {
        let rest = &clauses[i..];
        match rest {
            [only] => {
                default = Some(only.clone());
                i += 1;
            }
            [t, Form::Keyword(k), f, ..] if k.as_ref() == ">>" => {
                rows.push((t, f, true));
                i += 3;
            }
            [t, Form::Keyword(k)] if k.as_ref() == ">>" => {
                // `(condp = x 1 :>>)`: `:>>` is the result, as in Clojure.
                rows.push((t, &rest[1], false));
                i += 2;
            }
            [t, r, ..] => {
                rows.push((t, r, false));
                i += 2;
            }
            [] => break,
        }
    }
    let mut acc = default.unwrap_or_else(|| {
        list(vec![
            sym("clojure.core/throw"),
            list(vec![
                sym("IllegalArgumentException."),
                list(vec![
                    sym("clojure.core/str"),
                    Form::Str("No matching clause: ".into()),
                    e.clone(),
                ]),
            ]),
        ])
    });
    for (t, r, arrow) in rows.into_iter().rev() {
        let call = list(vec![p.clone(), t.clone(), e.clone()]);
        acc = if arrow {
            list(vec![
                sym("clojure.core/if-let"),
                vector(vec![hit.clone(), call]),
                list(vec![r.clone(), hit.clone()]),
                acc,
            ])
        } else {
            list(vec![sym("if"), call, r.clone(), acc])
        };
    }
    Ok(list(vec![
        sym("let"),
        vector(vec![p, pred.clone(), e, expr.clone()]),
        acc,
    ]))
}

/// The binding vector of `if-some` / `when-some` / `when-first`: exactly one pattern and one
/// expression.
fn one_binding<'a>(args: &'a [Form], name: &str) -> Result<(&'a Form, &'a Form, &'a [Form])> {
    let Some((Form::Vector(b), body)) = args.split_first() else {
        return err(&format!("{name} requires a vector for its binding"));
    };
    let [pat, expr] = &b[..] else {
        return err(&format!("{name} requires exactly 2 forms in binding vector"));
    };
    Ok((pat, expr, body))
}

/// `(if-some [pat expr] then else?)` → `(let [ v expr] (if (nil?  v) else (let [pat  v] then)))`.
fn if_some(args: &[Form], pat: &Form, expr: &Form, then: Form, otherwise: Form) -> Form {
    let v = hidden(fresh(args));
    list(vec![
        sym("let"),
        vector(vec![v.clone(), expr.clone()]),
        list(vec![
            sym("if"),
            list(vec![sym("clojure.core/nil?"), v.clone()]),
            otherwise,
            list(vec![sym("let"), vector(vec![pat.clone(), v]), then]),
        ]),
    ])
}

fn expand_if_some(args: &[Form]) -> Result<Form> {
    let (pat, expr, rest) = one_binding(args, "if-some")?;
    let (then, otherwise) = match rest {
        [t] => (t.clone(), Form::Nil),
        [t, e] => (t.clone(), e.clone()),
        _ => return arity(args.len(), "if-some"),
    };
    Ok(if_some(args, pat, expr, then, otherwise))
}

fn do_body(body: &[Form]) -> Form {
    let mut v = Vec::with_capacity(body.len() + 1);
    v.push(sym("do"));
    v.extend(body.iter().cloned());
    list(v)
}

fn expand_when_some(args: &[Form]) -> Result<Form> {
    let (pat, expr, body) = one_binding(args, "when-some")?;
    Ok(if_some(args, pat, expr, do_body(body), Form::Nil))
}

/// `(when-first [pat coll] body*)` → `(when-let [ s (seq coll)] (let [pat (first  s)] body*))`.
fn expand_when_first(args: &[Form]) -> Result<Form> {
    let (pat, coll, body) = one_binding(args, "when-first")?;
    let s = hidden(fresh(args));
    let mut inner = vec![
        sym("let"),
        vector(vec![
            pat.clone(),
            list(vec![sym("clojure.core/first"), s.clone()]),
        ]),
    ];
    inner.extend(body.iter().cloned());
    Ok(list(vec![
        sym("clojure.core/when-let"),
        vector(vec![s, list(vec![sym("clojure.core/seq"), coll.clone()])]),
        list(inner),
    ]))
}

/// `(comment …)` is `nil`; its forms are never evaluated.
fn expand_comment(_args: &[Form]) -> Result<Form> {
    Ok(Form::Nil)
}

/// `(while test body*)` → `(loop [] (when test body* (recur)))`.
fn expand_while(args: &[Form]) -> Result<Form> {
    let Some((test, body)) = args.split_first() else {
        return arity(0, "while");
    };
    let mut w = Vec::with_capacity(body.len() + 3);
    w.push(sym("clojure.core/when"));
    w.push(test.clone());
    w.extend(body.iter().cloned());
    w.push(list(vec![sym("recur")]));
    Ok(list(vec![sym("loop"), vector(Vec::new()), list(w)]))
}

/// `(assert x)` / `(assert x message)`: an `AssertionError` "Assert failed: <message>\n<x>"
/// (Clojure's text) when `x` is false or `nil`; else `nil`.
fn expand_assert(args: &[Form]) -> Result<Form> {
    let (x, msg) = match args {
        [x] => (x, None),
        [x, m] => (x, Some(m)),
        _ => return arity(args.len(), "assert"),
    };
    // The source is printed when the assertion fails, by the value printer (`pr-str` of the quoted
    // form), so literals print as Clojure prints them (`0.5`, not the form printer's `5E-1`).
    let src = list(vec![
        sym("clojure.core/pr-str"),
        list(vec![sym("quote"), x.clone()]),
    ]);
    let mut text = vec![sym("clojure.core/str"), Form::Str("Assert failed: ".into())];
    if let Some(m) = msg {
        text.push(m.clone());
        text.push(Form::Str("\n".into()));
    }
    text.push(src);
    let text = list(text);
    Ok(list(vec![
        sym("clojure.core/when-not"),
        x.clone(),
        list(vec![
            sym("clojure.core/throw"),
            list(vec![sym("AssertionError."), text]),
        ]),
    ]))
}

/// `(lazy-cat a b …)` → `(concat (lazy-seq a) (lazy-seq b) …)`.
fn expand_lazy_cat(args: &[Form]) -> Result<Form> {
    let mut v = Vec::with_capacity(args.len() + 1);
    v.push(sym("clojure.core/concat"));
    for a in args {
        v.push(list(vec![sym("clojure.core/lazy-seq"), a.clone()]));
    }
    Ok(list(v))
}

/// `(doto x (f a) g …)` → `(let [ v x] (f  v a) (g  v) …  v)`.
fn expand_doto(args: &[Form]) -> Result<Form> {
    let Some((x, steps)) = args.split_first() else {
        return arity(0, "doto");
    };
    let v = hidden(fresh(args));
    let mut body = Vec::with_capacity(steps.len() + 3);
    body.push(sym("let"));
    body.push(vector(vec![v.clone(), x.clone()]));
    for s in steps {
        body.push(match s {
            Form::List(items) if !items.is_empty() => {
                let mut c = Vec::with_capacity(items.len() + 1);
                c.push(items[0].clone());
                c.push(v.clone());
                c.extend(items[1..].iter().cloned());
                list(c)
            }
            other => list(vec![other.clone(), v.clone()]),
        });
    }
    body.push(v);
    Ok(list(body))
}

/// `(defonce name expr)`: when `name` already has a value in the current namespace, `nil`, and
/// `expr` is not evaluated (Clojure's `(when-not (.hasRoot v) (def name expr))`); else
/// `(def name expr)`.
fn sf_defonce<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let [Form::Symbol(name), expr] = args else {
        return err(&format!("Wrong number of args ({}) passed to: defonce", args.len()));
    };
    // `user/x` in `user` is `x`; any other qualified name goes to `def`, which refuses it.
    let local = match crate::value::split_ns(name) {
        (Some(ns), n) if *cx.env().current_ns().name == *ns => crate::value::Name::try_from_str(n).ok(),
        (Some(_), _) => None,
        (None, _) => Some(name.clone()),
    };
    if let Some(local) = local {
        if let Some(var) = cx.env().var(&local) {
            if var.root.borrow().is_some() {
                return Ok(Tail::Value(Value::Nil));
            }
        }
    }
    let def = list(vec![sym("def"), Form::Symbol(name.clone()), expr.clone()]);
    Ok(Tail::Value(cx.eval(&def, locals)?))
}
