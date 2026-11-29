//! `when`, `when-not`, `cond`, `case`, `and`, `or`, `if-let`, `when-let`, `->`, `->>`
//! (CONTRACTS §17.3, §17.7). Lane J1, task T5. All rows are `Special` and return their last
//! sub-form as `Tail::Eval` (no stack, `recur` passes through), except `->` and `->>`: they build a
//! new form, which a `Special` cannot lend out, so they are `Macro` rows.
use super::{FormDef, FormFn, Tail, err};
use crate::destructure;
use crate::eval::{self, Cx};
use crate::value::{Frame, Gc, Locals};
use crate::{Error, Form, Result, Value, mem};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[
    FormDef {
        name: "when",
        f: FormFn::Special(sf_when),
        shadowable: true,
        cost: COST_WHEN,
    },
    FormDef {
        name: "when-not",
        f: FormFn::Special(sf_when_not),
        shadowable: true,
        cost: COST_WHEN,
    },
    FormDef {
        name: "cond",
        f: FormFn::Special(sf_cond),
        shadowable: true,
        cost: COST_COND,
    },
    FormDef {
        name: "case",
        f: FormFn::Special(sf_case),
        shadowable: true,
        cost: COST_CASE,
    },
    FormDef {
        name: "and",
        f: FormFn::Special(sf_and),
        shadowable: true,
        cost: COST_AND_OR,
    },
    FormDef {
        name: "or",
        f: FormFn::Special(sf_or),
        shadowable: true,
        cost: COST_AND_OR,
    },
    FormDef {
        name: "if-let",
        f: FormFn::Special(sf_if_let),
        shadowable: true,
        cost: COST_LET_TEST,
    },
    FormDef {
        name: "when-let",
        f: FormFn::Special(sf_when_let),
        shadowable: true,
        cost: COST_LET_TEST,
    },
    FormDef {
        name: "->",
        f: FormFn::Macro(expand_thread_first),
        shadowable: true,
        cost: COST_THREAD,
    },
    FormDef {
        name: "->>",
        f: FormFn::Macro(expand_thread_last),
        shadowable: true,
        cost: COST_THREAD,
    },
];

// Row costs in 64-byte units (see `forms/mod.rs`): the row's own Rust frames down to its
// `cx.eval` calls. Measured 2026-11-20 on thumbv8m release (register pushes + `sub sp`):
// - `sf_when` / `sf_when_not` 96 B; `body_tail` 104 B (its non-last body forms evaluate below
//   it, the row's frame stays) = 200 B -> 4. The test path is the row alone, 96 B.
// - `sf_cond` 96 B -> 2. `sf_and` / `sf_or` 104 B -> 2. `sf_case` 120 B -> 2 (`const_equiv`, which
//   allocates, runs after the evaluation of `e` and is off the recursive path).
// - `sf_if_let` 60 + `let_test` 120 = 180 B -> 3; `sf_when_let` 56 + `let_test` 120 = 176 B -> 3
//   (its body path, 56 + `body_tail` 104, is smaller). A `destructure::bind` `:or` default
//   evaluates below `let_test`; J2 must account for that frame (`eval::COST_BIND`).
// - `->` / `->>` are macros: `eval::expand` (128 B) stays on the stack while the expansion
//   evaluates, and the expander (`thread` 176 B + wrapper 8 B) runs on top of it before that, so
//   the cost covers the peak: `eval_in` + `eval_list` 264 + 128 + 184 = 576 B = `COST_FORM` 5 +
//   4 units.
const COST_WHEN: usize = 4;
const COST_COND: usize = 2;
const COST_CASE: usize = 2;
const COST_AND_OR: usize = 2;
const COST_LET_TEST: usize = 3;
const COST_THREAD: usize = 4;

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

/// The body of `when` / `when-let`: all but the last form for effect, the last in tail position;
/// an empty body is `nil`.
fn body_tail<'f>(body: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((last, init)) = body.split_last() else {
        return Ok(Tail::Value(Value::Nil));
    };
    for f in init {
        cx.eval(f, locals)?;
    }
    Ok(Tail::Eval(last, locals.clone()))
}

/// `(when test body*)`.
fn sf_when<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((test, body)) = args.split_first() else {
        return err("Wrong number of args (0) passed to: when");
    };
    if !truthy(&cx.eval(test, locals)?) {
        return Ok(Tail::Value(Value::Nil));
    }
    body_tail(body, cx, locals)
}

/// `(when-not test body*)`.
fn sf_when_not<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((test, body)) = args.split_first() else {
        return err("Wrong number of args (0) passed to: when-not");
    };
    if truthy(&cx.eval(test, locals)?) {
        return Ok(Tail::Value(Value::Nil));
    }
    body_tail(body, cx, locals)
}

/// `(cond test expr ...)`: the first truthy test's expression, in tail position; none is `nil`.
fn sf_cond<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    if args.len() % 2 != 0 {
        return err("cond requires an even number of forms");
    }
    for pair in args.chunks_exact(2) {
        if truthy(&cx.eval(&pair[0], locals)?) {
            return Ok(Tail::Eval(&pair[1], locals.clone()));
        }
    }
    Ok(Tail::Value(Value::Nil))
}

/// `(and x*)`: the first falsy value, else the last form in tail position; `(and)` is `true`.
fn sf_and<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((last, init)) = args.split_last() else {
        return Ok(Tail::Value(Value::Bool(true)));
    };
    for f in init {
        let v = cx.eval(f, locals)?;
        if !truthy(&v) {
            return Ok(Tail::Value(v));
        }
    }
    Ok(Tail::Eval(last, locals.clone()))
}

/// `(or x*)`: the first truthy value, else the last form in tail position; `(or)` is `nil`.
fn sf_or<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((last, init)) = args.split_last() else {
        return Ok(Tail::Value(Value::Nil));
    };
    for f in init {
        let v = cx.eval(f, locals)?;
        if truthy(&v) {
            return Ok(Tail::Value(v));
        }
    }
    Ok(Tail::Eval(last, locals.clone()))
}

/// `[pattern test]` of `if-let` / `when-let`: evaluates `test`; `Some(scope)` (the pattern bound in
/// a new frame on `locals`) if it is truthy.
fn let_test(
    form: &str,
    binding: Option<&Form>,
    cx: &mut Cx<'_>,
    locals: &Locals,
) -> Result<Option<Locals>> {
    let Some(Form::Vector(b)) = binding else {
        return err(&format!("{form} requires a vector for its binding"));
    };
    let [pattern, test] = &b[..] else {
        return err(&format!(
            "{form} requires exactly 2 forms in binding vector"
        ));
    };
    let v = cx.eval(test, locals)?;
    if !truthy(&v) {
        return Ok(None);
    }
    let mut out = Vec::new();
    destructure::bind(cx, locals, pattern, v, &mut out)?;
    mem::check(core::mem::size_of::<Frame>() + 64)?;
    Ok(Some(Some(Gc::new(Frame::new(out, locals.clone())))))
}

/// `(if-let [pattern test] then else?)`: `then` sees the binding, `else` does not.
fn sf_if_let<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    if args.len() < 2 || args.len() > 3 {
        return err(&format!(
            "Wrong number of args ({}) passed to: if-let",
            args.len()
        ));
    }
    Ok(match let_test("if-let", args.first(), cx, locals)? {
        Some(scope) => Tail::Eval(&args[1], scope),
        None => match args.get(2) {
            Some(e) => Tail::Eval(e, locals.clone()),
            None => Tail::Value(Value::Nil),
        },
    })
}

/// `(when-let [pattern test] body*)`.
fn sf_when_let<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    if args.is_empty() {
        return err("Wrong number of args (0) passed to: when-let");
    }
    match let_test("when-let", args.first(), cx, locals)? {
        Some(scope) => body_tail(&args[1..], cx, &scope),
        None => Ok(Tail::Value(Value::Nil)),
    }
}

/// `(case e test result ... default?)`: tests are constants, not evaluated; a list is a group of
/// constants. No match and no default is `No matching clause: <e>`.
fn sf_case<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((e, clauses)) = args.split_first() else {
        return err("Wrong number of args (0) passed to: case");
    };
    let v = cx.eval(e, locals)?;
    for pair in clauses.chunks_exact(2) {
        let hit = match &pair[0] {
            Form::List(group) => {
                let mut hit = false;
                for t in group {
                    if const_equiv(t, &v)? {
                        hit = true;
                        break;
                    }
                }
                hit
            }
            t => const_equiv(t, &v)?,
        };
        if hit {
            return Ok(Tail::Eval(&pair[1], locals.clone()));
        }
    }
    if clauses.len() % 2 == 1 {
        return Ok(Tail::Eval(&clauses[clauses.len() - 1], locals.clone()));
    }
    err(&format!("No matching clause: {}", crate::print(&v)))
}

/// Is the constant `test` (as data, unevaluated) equal to `v`?
#[inline(never)]
fn const_equiv(test: &Form, v: &Value) -> Result<bool> {
    super::form_to_value(test)?.try_equiv(v)
}

// ---- threading ------------------------------------------------------------------------------

fn expand_thread_first(args: &[Form]) -> Result<Form> {
    thread(args, false)
}

fn expand_thread_last(args: &[Form]) -> Result<Form> {
    thread(args, true)
}

/// The deepest a threaded form may nest: the reader's `MAX_DEPTH` (`reader.rs`, private).
const THREAD_MAX_DEPTH: usize = 256;

/// Nesting levels of `form` (0 for a leaf), counted only up to `THREAD_MAX_DEPTH + 1`, so the
/// recursion is bounded whatever the input.
fn nest(form: &Form, depth: usize) -> usize {
    if depth > THREAD_MAX_DEPTH {
        return depth;
    }
    match form {
        Form::List(v) | Form::Vector(v) | Form::Set(v) => v
            .iter()
            .map(|f| nest(f, depth + 1))
            .max()
            .unwrap_or(depth + 1)
            .max(depth + 1),
        Form::Map(p) => p
            .iter()
            .map(|(k, v)| nest(k, depth + 1).max(nest(v, depth + 1)))
            .max()
            .unwrap_or(depth + 1)
            .max(depth + 1),
        _ => depth,
    }
}

/// `(-> x step*)` / `(->> x step*)`: `(f a)` takes `x` as its second form (`->`) or its last
/// (`->>`); any other step `s` becomes `(s x)`. `(-> x)` is `x`.
fn thread(args: &[Form], last: bool) -> Result<Form> {
    let Some((x, steps)) = args.split_first() else {
        return no_args(last);
    };
    thread_impl(x, steps, last)
}

/// The error of `(->)` / `(->>)`, out of line (cold).
#[cold]
#[inline(never)]
fn no_args(last: bool) -> Result<Form> {
    err(&format!(
        "Wrong number of args (0) passed to: {}",
        if last { "->>" } else { "->" }
    ))
}

/// `thread` with `x` and the steps apart, so a caller that builds `x` need not copy the steps
/// into one slice first (`forms/more.rs`, CLJ1-FRM1: one step of `cond->`, `some->`, `some->>`).
/// A leaf there: it returns before the step is evaluated.
#[inline(never)]
pub(super) fn thread_steps(x: &Form, steps: &[Form], last: bool) -> Result<Form> {
    thread_impl(x, steps, last)
}

/// The body of `thread`, inlined into it so `->` / `->>` keep one expander frame (`COST_THREAD`
/// as measured by T5).
#[inline(always)]
fn thread_impl(x: &Form, steps: &[Form], last: bool) -> Result<Form> {
    // Each step wraps the result in one more list, so the result nests `nest(x) + steps` deep (or
    // more, through a deep step). Refuse before building anything what the reader would refuse
    // (`THREAD_MAX_DEPTH`): `forms_bytes`, `quote` and the recursive drop of `Form` assume it.
    // `StackOverflow`, the static error a too-deep value is (`value.rs` `too_deep`).
    let n = steps.len();
    let mut deepest = nest(x, 0).saturating_add(n);
    for (i, s) in steps.iter().enumerate() {
        // A list step keeps its own level; any other step `s` becomes `(s acc)`, one level deeper.
        let own = nest(s, 0) + usize::from(!matches!(s, Form::List(_)));
        deepest = deepest.max(own.saturating_add(n - 1 - i));
    }
    if deepest > THREAD_MAX_DEPTH {
        return Err(Error::StackOverflow);
    }
    // The expansion moves `x` into the result and copies every step once.
    mem::check(
        eval::forms_bytes(core::slice::from_ref(x))
            + eval::forms_bytes(steps)
            + steps.len() * 64
            + 256,
    )?;
    let mut acc = x.clone();
    for step in steps {
        acc = match step {
            Form::List(items) => {
                let Some((head, rest)) = items.split_first() else {
                    return Err(Error::Eval(
                        "Can't thread through an empty list".to_string(),
                    ));
                };
                let mut out = mem::with_capacity(items.len() + 1)?;
                out.push(head.clone());
                if last {
                    out.extend_from_slice(rest);
                    out.push(acc);
                } else {
                    out.push(acc);
                    out.extend_from_slice(rest);
                }
                Form::List(crate::value::Slice::from(out).at_line(items.line()))
            }
            other => {
                let mut out = mem::with_capacity(2)?;
                out.push(other.clone());
                out.push(acc);
                Form::List(out.into())
            }
        };
    }
    Ok(acc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn sym(s: &str) -> Form {
        Form::Symbol(s.to_string().into())
    }

    /// `(-> x inc ...)` with `steps` steps, as `thread` gets it (head symbol excluded).
    fn args(x: Form, steps: usize) -> Vec<Form> {
        let mut a = vec![x];
        a.extend((0..steps).map(|_| sym("inc")));
        a
    }

    /// Build the forms with `make` and thread them, on a big stack (Debug frames are large, as in
    /// the `forms/mod.rs` tests). Forms share their names (`Rc`), so they are built in the thread.
    fn run(make: impl FnOnce() -> Vec<Form> + Send + 'static, last: bool) -> Result<()> {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || thread(&make(), last).map(|_| ()))
            .unwrap()
            .join()
            .unwrap()
    }

    #[test]
    fn thread_refuses_forms_deeper_than_the_reader_limit() {
        // Exactly the limit works; one more is the static stack error, built before anything.
        for last in [false, true] {
            assert!(run(|| args(Form::Int(1), THREAD_MAX_DEPTH), last).is_ok());
            assert_eq!(
                run(|| args(Form::Int(1), THREAD_MAX_DEPTH + 1), last).unwrap_err(),
                Error::StackOverflow
            );
            assert_eq!(
                run(|| args(Form::Int(1), 1500), last).unwrap_err(),
                Error::StackOverflow
            );
        }
        // A deep `x` counts: 100 levels + 156 steps fits, 157 does not.
        fn deep_x() -> Form {
            let mut x = Form::Int(1);
            for _ in 0..100 {
                x = Form::List(vec![x].into());
            }
            x
        }
        assert!(run(|| args(deep_x(), 156), false).is_ok());
        assert_eq!(run(|| args(deep_x(), 157), false).unwrap_err(), Error::StackOverflow);
    }

    #[test]
    fn a_non_list_step_adds_one_level() {
        // A vector step `[[...]]` of `levels` levels becomes `([[...]] acc)`: `levels + 1` deep.
        fn step(levels: usize) -> Form {
            let mut s = Form::Vector(vec![].into());
            for _ in 1..levels {
                s = Form::Vector(vec![s].into());
            }
            s
        }
        for last in [false, true] {
            let ok = || vec![Form::Int(1), step(THREAD_MAX_DEPTH - 1)];
            assert!(run(ok, last).is_ok());
            let deep = || vec![Form::Int(1), step(THREAD_MAX_DEPTH)];
            assert_eq!(run(deep, last).unwrap_err(), Error::StackOverflow);
        }
    }
}
