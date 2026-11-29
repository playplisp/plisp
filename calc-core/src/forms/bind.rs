//! `do`, `let`, `loop`, `recur` (CONTRACTS §17.3, §17.7). Lane J1, task T4. Each row sets its own
//! frame `cost` (see `forms/mod.rs`); `do` and `let` return their last form as `Tail::Eval`, and
//! `recur` returns `Tail::Recur`. `loop` runs its body through `cx.eval_body` and catches the
//! `recur` itself, so it runs in constant stack. Bindings go through `destructure::bind`.
use super::{FormDef, FormFn, Tail, fnarity};
use crate::destructure;
use crate::eval::{Cx, Flow};
use crate::value::{Frame, Gc, Locals, clear_local};
use crate::{Error, Form, Result, Value, mem};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[
    FormDef {
        name: "do",
        f: FormFn::Special(sf_do),
        shadowable: false,
        cost: COST_DO,
    },
    FormDef {
        name: "let",
        f: FormFn::Special(sf_let),
        shadowable: false,
        cost: COST_LET,
    },
    FormDef {
        name: "loop",
        f: FormFn::Special(sf_loop),
        shadowable: false,
        cost: COST_LOOP,
    },
    FormDef {
        name: "recur",
        f: FormFn::Special(sf_recur),
        shadowable: false,
        cost: COST_RECUR,
    },
    // Locals clearing (CLJ1-CF3, CADR-0065). The name starts with a space: the reader can never
    // produce it, so only the analysis in `forms::fnarity` writes this form.
    FormDef {
        name: fnarity::CLEAR,
        f: FormFn::Special(sf_clear),
        shadowable: false,
        cost: COST_CLEAR,
    },
];

// Row costs in 64-byte units (see `forms/mod.rs`): the row's own Rust frames down to its
// `cx.eval` / `cx.eval_body` calls. Measured 2026-11-20 on thumbv8m release (push + `sub sp`):
// `sf_do` 104 B, `sf_recur` 104 B; `sf_let` 104 + `bind_all` 104 = 208 B; `sf_loop` 96 +
// `Cx::eval_body` 64 = 160 B on the body path, 96 + `bind_all` 104 = 200 B on the init path
// (`rebind` 96 and `bind_pair` 76 are leaves, off the recursive path). A `destructure::bind`
// `:or` default evaluates below `bind_pair`; J2 must account for that frame (`eval::COST_BIND`).
// Re-measured by CLJ1-CF3 (2026-11-20): `sf_let` 112 B (+ `bind_all` 104 = 216 B, still 4).
const COST_DO: usize = 2;
const COST_LET: usize = 4;
const COST_LOOP: usize = 4;
const COST_RECUR: usize = 2;
/// `( clear x)` evaluates nothing; its fallback `ns::resolve_global` is a leaf, as from
/// `eval_leaf`. `sf_clear` 80 B → 2 units (CLJ1-CF3, thumbv8m release, 2026-11-20).
const COST_CLEAR: usize = 2;
/// A top-level `let` on its cleared copy: `let_copy` 60 B + `bind_all` 104 B or `Cx::eval_body`
/// 64 B between the row's charge and the body = 164 B → 3 units, on top of `COST_LET` (which
/// covers `sf_let`, now 112 B). Measured by CLJ1-CF3 (thumbv8m release, 2026-11-20).
const COST_LET_COPY: usize = 3;

fn err<T>(msg: &str) -> Result<T> {
    Err(Error::Eval(msg.to_string()))
}

/// `(do expr*)`: evaluates all but the last for effect; the last is evaluated next, in tail
/// position. `(do)` is `nil`.
fn sf_do<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((last, init)) = args.split_last() else {
        return Ok(Tail::Value(Value::Nil));
    };
    for f in init {
        cx.eval(f, locals)?;
    }
    Ok(Tail::Eval(last, locals.clone()))
}

/// The binding vector and the body of `let` / `loop`.
fn split_bindings<'f>(form: &str, args: &'f [Form]) -> Result<(&'f [Form], &'f [Form])> {
    let Some(Form::Vector(b)) = args.first() else {
        return err(&format!("{form} requires a vector for its binding"));
    };
    if b.len() % 2 != 0 {
        return err(&format!(
            "{form} requires an even number of forms in binding vector"
        ));
    }
    Ok((b, &args[1..]))
}

/// Bind one pattern to `val` in a new frame on top of `scope`.
fn bind_pair(cx: &mut Cx<'_>, scope: &Locals, pattern: &Form, val: Value) -> Result<Locals> {
    let mut out = Vec::new();
    destructure::bind(cx, scope, pattern, val, &mut out)?;
    mem::check(core::mem::size_of::<Frame>() + 64)?;
    Ok(Some(Gc::new(Frame::new(out, scope.clone()))))
}

/// Evaluate each `pattern init` pair in turn, each seeing the bindings before it.
fn bind_all(cx: &mut Cx<'_>, bindings: &[Form], locals: &Locals) -> Result<Locals> {
    let mut scope = locals.clone();
    for pair in bindings.chunks_exact(2) {
        let v = cx.eval(&pair[1], &scope)?;
        scope = bind_pair(cx, &scope, &pair[0], v)?;
    }
    Ok(scope)
}

/// `(let [pattern init ...] body*)`: the body is an implicit `do`, its last form in tail position.
///
/// A `let` with no locals around it (top level, `locals` is `None`) has had no locals-clearing
/// analysis: no `fn` body contains it. It runs the analysis itself (CADR-0065) on a copy of its
/// forms, so `(let [xs (range 1000000)] (last xs))` does not hold the head while `last` walks.
/// A `let` inside a `fn` was analysed with the `fn`'s body and takes the plain path.
fn sf_let<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let (bindings, body) = split_bindings("let", args)?;
    if locals.is_none() && !bindings.is_empty() {
        if let Some(copy) = fnarity::clear_top_let(args)? {
            return let_copy(&copy, cx);
        }
    }
    let scope = bind_all(cx, bindings, locals)?;
    let Some((last, init)) = body.split_last() else {
        return Ok(Tail::Value(Value::Nil));
    };
    for f in init {
        cx.eval(f, &scope)?;
    }
    Ok(Tail::Eval(last, scope))
}

/// A top-level `let` on its cleared copy (`sf_let`). The copy is owned here, so its last form
/// cannot be handed back as `Tail::Eval`: the body runs through `cx.eval_body`, and a `recur` in
/// its tail passes on as `Tail::Recur` (a `let` at top level can sit in a binding-free `loop`).
#[inline(never)]
fn let_copy<'f>(copy: &[Form], cx: &mut Cx<'_>) -> Result<Tail<'f>> {
    let (bindings, body) = split_bindings("let", copy)?;
    let mut cx = cx.deeper(COST_LET_COPY)?;
    let scope = bind_all(&mut cx, bindings, &None)?;
    Ok(match cx.eval_body(body, &scope)? {
        Flow::Value(v) => Tail::Value(v),
        Flow::Recur(vals) => Tail::Recur(vals),
    })
}

/// `( clear name)`: the internal form that locals clearing (CADR-0065, `forms::fnarity`) puts in
/// place of a symbol at the last use of a local. It evaluates to the local's value and takes the
/// value out of its frame (`value::clear_local`), so the frame no longer keeps it alive. With no
/// local of that name in scope (only when a var shadows the `shadowable` form the analysis
/// assumed), it resolves the symbol as a plain symbol would.
fn sf_clear<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let [Form::Symbol(s)] = args else {
        return err("bad clear form");
    };
    match clear_local(locals, s) {
        Some(v) => Ok(Tail::Value(v)),
        None => crate::ns::resolve_global(cx, s).map(Tail::Value),
    }
}

/// `(loop [pattern init ...] body*)`: like `let`; a `recur` in tail position of the body rebinds
/// the patterns and runs the body again, in constant stack.
fn sf_loop<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let (bindings, body) = split_bindings("loop", args)?;
    let patterned = bindings
        .chunks_exact(2)
        .any(|p| !matches!(p[0], Form::Symbol(_)));
    let mut scope = if patterned {
        // Two calls from here, so the init path and the rebind path stay as deep as before.
        let vals = loop_entry(cx, bindings, locals)?;
        rebind(cx, bindings, locals, vals)?
    } else {
        bind_all(cx, bindings, locals)?
    };
    loop {
        cx.step()?;
        match cx.eval_body(body, &scope)? {
            Flow::Value(v) => return Ok(Tail::Value(v)),
            Flow::Recur(vals) => scope = rebind(cx, bindings, locals, vals)?,
        }
    }
}

/// The entry of a `loop` with a pattern, as Clojure's `loop` macro expands it: a `let` of the
/// inits in order (each pattern bound after its init, so a later init sees it); `sf_loop` then
/// binds the values again as a `recur` binds them (`rebind`), and the body sees that second
/// scope. So a pattern's `:or` default sees every plain loop local, and its forms run twice on
/// entry, as in Clojure (CLJ1-CLR1, CADR-0065 Decision 5). The first scope is dropped here.
#[inline(never)]
fn loop_entry(cx: &mut Cx<'_>, bindings: &[Form], locals: &Locals) -> Result<Vec<Value>> {
    let mut vals: Vec<Value> = mem::with_capacity(bindings.len() / 2)?;
    let mut scope = locals.clone();
    for pair in bindings.chunks_exact(2) {
        let v = cx.eval(&pair[1], &scope)?;
        vals.push(v.clone());
        scope = bind_pair(cx, &scope, &pair[0], v)?;
    }
    Ok(vals)
}

/// A `recur` into a `loop`: the values bind one to one, every plain-symbol local first, then each
/// pattern in order (Clojure's `loop` re-destructures in a `let` inside `loop*`, whose plain
/// locals are already bound), so a pattern's `:or` default sees the new value of every plain
/// local and a pattern's name hides a plain local of the same name.
#[inline(never)]
fn rebind(
    cx: &mut Cx<'_>,
    bindings: &[Form],
    locals: &Locals,
    mut vals: Vec<Value>,
) -> Result<Locals> {
    let n = bindings.len() / 2;
    if vals.len() != n {
        return err(&format!(
            "Mismatched argument count to recur, expected: {n} args, got: {}",
            vals.len()
        ));
    }
    let mut scope = locals.clone();
    for patterns in [false, true] {
        for (pair, v) in bindings.chunks_exact(2).zip(vals.iter_mut()) {
            if patterns != matches!(pair[0], Form::Symbol(_)) {
                let v = core::mem::replace(v, Value::Nil);
                scope = bind_pair(cx, &scope, &pair[0], v)?;
            }
        }
    }
    Ok(scope)
}

/// `(recur expr*)`: evaluates its arguments; the enclosing `fn` or `loop` rebinds them. Anywhere
/// but tail position the evaluator turns this into `Can only recur from tail position`.
fn sf_recur<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let mut vals = mem::with_capacity(args.len())?;
    for a in args {
        vals.push(cx.eval(a, locals)?);
    }
    Ok(Tail::Recur(vals))
}
