//! `defn-`, `if-not`, `declare`, `cond->`, `some->`, `some->>` (CLJ1-FRM1; contract request
//! WS-RT-10, the forms the cartridge apps use). Every row is `shadowable`, as the macros are in
//! Clojure.
//!
//! **Locals clearing (CADR-0065 Decision 5).** `defn-` makes a closure, so the pass keeps it
//! opaque and pins every local it names (it is not in `fnarity::NO_CAPTURE`). The other rows make
//! no closure and evaluate each sub-form at most once, now: `if-not` is modelled like `when`
//! (its sub-forms in source order, so the marks stay right if a var turns it into a call), and
//! `declare`, `cond->`, `some->` and `some->>` are opaque without a pin (every symbol in them is
//! a use, nothing in them is cleared, and the name of a closure-making row anywhere in them pins
//! their locals: `(cond-> xs true lazy-seq)` is `(lazy-seq xs)` in Clojure).
//!
//! **The threading rows are `Special`, not macros.** Clojure's `cond->` binds the value to a
//! gensym in a `let`; here each step runs as one form: the step threaded with a hidden local
//! ` threadedN` (`thread_steps`, as `->` / `->>` build it) in a new frame that binds it to the
//! value so far. The name starts with a space, so no user form can name it (CADR-0065 Decision
//! 5), and `N` is one more than any hidden local the scope can already see (`hidden_name`), so a
//! step that is itself a threading form never reads the inner value under the outer name (the
//! B5 review's MAJOR 1). When the step's head evaluates the threaded argument once, now
//! (`threaded`), the step reads it as `( clear " threadedN")`, which hands the value over and
//! leaves `nil` in the frame, so the frame does not hold a seq's head while the step walks it.
use super::{FormDef, FormFn, Tail, cond, err, fnarity};
use crate::eval::{self, Cx};
use crate::value::{Frame, Gc, Locals, Name, Var};
use crate::{Form, Result, Value, mem};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::cell::RefCell;

pub const FORMS: &[FormDef] = &[
    FormDef {
        name: "defn-",
        f: FormFn::Macro(expand_defn_private),
        shadowable: true,
        cost: super::COST_DEFN,
    },
    FormDef {
        name: "if-not",
        f: FormFn::Special(sf_if_not),
        shadowable: true,
        cost: COST_IF_NOT,
    },
    FormDef {
        name: "declare",
        f: FormFn::Special(sf_declare),
        shadowable: true,
        cost: 0,
    },
    FormDef {
        name: "cond->",
        f: FormFn::Special(sf_cond_thread),
        shadowable: true,
        cost: COST_THREAD_STEP,
    },
    FormDef {
        name: "some->",
        f: FormFn::Special(sf_some_first),
        shadowable: true,
        cost: COST_THREAD_STEP,
    },
    FormDef {
        name: "some->>",
        f: FormFn::Special(sf_some_last),
        shadowable: true,
        cost: COST_THREAD_STEP,
    },
];

// Row costs in 64-byte units (see `forms/mod.rs`), thumbv8m release (register pushes + `sub
// sp`), measured by CLJ1-FRM1 on 2026-11-20. `defn-` is `defn`'s expander behind a tail branch,
// so it costs what `defn` costs. `declare` evaluates nothing (its `sf_declare` 152 B and
// `eval::def_room` are leaves), so it pays nothing, as `quote` does.
/// `sf_if_not` 88 B (the test path; the branch is `Tail::Eval`) → 2 units.
const COST_IF_NOT: usize = 2;
/// The row down to `cx.eval` of a step: `sf_cond_thread` 152 + `step` 224 = 376 B; `sf_some_*`
/// 24 + `some_thread` 120 + `step` 224 = 368 B → 6 units (re-measured after the B5 review fix).
/// `hidden_name` (72 B), `threaded` (120 B) + `once_at` (48 B a level, at most
/// `ONCE_DEPTH` + 1 levels), `thread_steps` (176 B) and the frame's allocation
/// are leaves under `step` that return before the step runs.
const COST_THREAD_STEP: usize = 6;

/// The hidden local that holds the threaded value while a step runs.
const THREADED: &str = " threaded";

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

/// `(defn- name doc? [params*] body*)`: a `defn`. p'lisp has no var metadata and no private
/// vars yet, so the var is public (DIVERGENCES row 77).
fn expand_defn_private(args: &[Form]) -> Result<Form> {
    super::expand_defn_meta(args, Some(Form::Keyword("private".to_string().into())))
}

/// `(if-not test then else?)`: `then` when `test` is `nil` or `false`, else `else` (missing:
/// `nil`); the branch in tail position.
fn sf_if_not<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    if !(2..=3).contains(&args.len()) {
        return err(&format!(
            "Wrong number of args ({}) passed to: if-not",
            args.len()
        ));
    }
    let branch = if truthy(&cx.eval(&args[0], locals)?) {
        args.get(2)
    } else {
        Some(&args[1])
    };
    Ok(match branch {
        Some(f) => Tail::Eval(f, locals.clone()),
        None => Tail::Value(Value::Nil),
    })
}

/// `(declare name*)`: creates each var that does not exist yet in the current namespace, with no
/// value (unbound), so a `defn` before the var's own `defn` can name it. A var that exists keeps
/// its value. Using an unbound var is `Unable to resolve symbol: name` until it is defined
/// (DIVERGENCES row 76). The value is the last var, or `nil` with no names.
pub(super) fn sf_declare<'f>(args: &'f [Form], cx: &mut Cx<'_>, _locals: &Locals) -> Result<Tail<'f>> {
    let env = cx.env();
    let mut last = Value::Nil;
    for a in args {
        // A hidden name (it starts with a space: only a threading step can put one here, as in
        // `(some->> 5 (declare))`) is refused, as Clojure refuses `(declare 5)`.
        let Form::Symbol(full) = a else {
            return err("First argument to def must be a Symbol");
        };
        if full.starts_with(' ') {
            return err("First argument to def must be a Symbol");
        }
        let name = match crate::value::split_ns(full) {
            (Some(ns), name) => {
                if *env.current_ns().name != *ns {
                    return err("Can't create defs outside of current ns");
                }
                crate::value::Name::try_from_str(name)?
            }
            (None, _) => full.clone(),
        };
        let name = &name;
        let var = match env.var(name) {
            Some(v) => v,
            None => {
                // The `def` room check for a new name (the `Var`, its names, a map node).
                eval::def_room(env, name, &mut Value::Nil)?;
                let ns = env.current_ns();
                let v = Gc::new(Var {
                    ns: ns.name.clone(),
                    name: name.clone(),
                    root: RefCell::new(None),
                    dynamic: core::cell::Cell::new(false),
                    meta: Default::default(),
                });
                ns.vars.borrow_mut().insert(name.clone(), v.clone());
                env.names_changed();
                v
            }
        };
        last = Value::Var(var);
    }
    Ok(Tail::Value(last))
}

/// Rows that evaluate each argument form at most once, now, in place, and make no closure: as
/// the head of a step they read the threaded argument once, so the step may take it out of its
/// frame. Left out on purpose (the B5 review): `quote` (it would return the internal form as
/// data), `declare` (it does not evaluate its arguments), and every row that moves its
/// arguments or makes them steps (`->`, `->>`, `cond->`, `some->`, `some->>`), so the clear
/// form is never threaded as a step.
const ONCE: &[&str] = &[
    "def", "if", "do", "let", "recur", "when", "when-not", "cond", "case", "and", "or", "if-let",
    "when-let", "if-not",
];

/// What a step reads the threaded value as. The value becomes a direct argument of the step's
/// root (the step list, or `(s v)` for a step `s` that is not a list), so only the root's head
/// decides who reads it. A head that is a call (a symbol that names no registry row, or any
/// other form) evaluates each argument once, now; so does a head in `ONCE`. Then the step reads
/// `( clear name)`: it hands the value over and leaves `nil` in the frame, so the frame does not
/// hold a seq's head while the step walks it (`(some->> xs (reduce (fn [a b] …) 0))` clears:
/// the `fn` is a sibling argument and never names the hidden local). Any other row as the head
/// (`fn`, `lazy-seq`, `for` make a closure that may read it later, many times; `loop`, `doseq`,
/// `dotimes` run a body many times; the threading rows make it a step) gets the plain symbol,
/// and the frame keeps the value while the step runs (and while a closure the step made lives).
///
/// One exception keeps `(cond-> xs true (->> (map inc) (reduce +)))` clearing: with `last`
/// false the value becomes the *value form* of a threading head, never one of its steps.
/// `cond->`, `some->` and `some->>` evaluate it once, first, and pass it on in their own hidden
/// local, so it clears. `->` / `->>` nest each step around the one before it, so the value ends
/// up inside *every* step: it clears only if every step passes the same test (the first step
/// receives the value, each later one the step before it, in the position the head sets).
///
/// **The invariant** (CADR-0065 Decision 5): the hidden local is read as `( clear …)` only when
/// the threaded form evaluates the value's position exactly once, before the step returns, and
/// nothing (a closure, a loop body, a later step) can evaluate it again; that holds when every
/// form on the path from the step root to the value is a call, a `ONCE` row, or a threading row
/// that gets it as its value form and whose steps all pass the same test (`once_at`).
#[inline(never)]
fn threaded(s: &Form, name: &Name, last: bool) -> Result<Form> {
    let once = once_at(s, last, 0);
    let sym = Form::Symbol(name.to_string().into());
    if !once {
        return Ok(sym);
    }
    let mut clear: Vec<Form> = mem::with_capacity(2)?;
    clear.push(Form::Symbol(fnarity::CLEAR.to_string().into()));
    clear.push(sym);
    Ok(Form::List(clear.into()))
}

/// How deep `once_at` follows `->` / `->>` steps; deeper is "not once" (the plain local, which
/// is always safe). Keeps the check a small leaf: at most `ONCE_DEPTH` frames of `once_at`.
const ONCE_DEPTH: usize = 8;

/// True when the value, threaded into `s` (first position, or last with `last`), is evaluated
/// exactly once, now, and nothing can evaluate it later (the invariant on `threaded`). Each arm:
/// - the head is not a symbol, or a symbol that names no registry row: a call, which evaluates
///   each argument once, now (the value is a direct argument, never the head);
/// - a `ONCE` row: each argument at most once, now, in place;
/// - `cond->` / `some->` / `some->>` in first position: the value is the value form, evaluated
///   once, first; later steps read their own hidden local, which their own `threaded` decides;
/// - `->` / `->>` in first position: the value is inside every step after expansion, so every
///   step must pass, each in the position this head sets (`(-> v)` is `v`, once);
/// - anything else (a closure-making row, a loop row, `quote`, `declare`, a threading row in
///   last position, where the value becomes a step): false.
fn once_at(s: &Form, last: bool, depth: usize) -> bool {
    let head = match s {
        Form::List(items) => items.first(),
        other => Some(other),
    };
    let Some(Form::Symbol(h)) = head else {
        return true;
    };
    // The row's own name, never the text: `clojure.core/lazy-seq` is `lazy-seq` (CLJ1-NS2,
    // `forms::find`), so it reads the plain local.
    let Some(def) = super::find(h) else {
        return true;
    };
    if ONCE.contains(&def.name) {
        return true;
    }
    match def.name {
        "cond->" | "some->" | "some->>" => !last,
        "->" | "->>" if !last && depth < ONCE_DEPTH => match s {
            Form::List(items) => {
                let inner_last = def.name == "->>";
                items[1..]
                    .iter()
                    .all(|st| once_at(st, inner_last, depth + 1))
            }
            // A bare `->` step: `(-> v)` is `v`.
            _ => true,
        },
        _ => false,
    }
}

/// A hidden name that no binding `locals` can see has: ` threaded<N>`, with `N` one more than
/// the largest such `N` in scope (0 when there is none). A step that is itself a threading form
/// then binds a new name, and the outer value, threaded in as a step of the inner form, still
/// reads the outer binding (the B5 review's MAJOR 1). A closure's captured hidden locals are in
/// its scope too, so they count.
///
/// **Cost** (the B5 merge review's NIT 2). Parent links never change, and each hidden frame is
/// made on a chain whose hidden frames all have smaller numbers (by this rule, inductively), so
/// the *nearest* hidden frame of any chain has the largest number: the walk stops there. It
/// tests one byte of each name until it meets a leading space. So the cost is the frames (and
/// their bindings) above the nearest hidden frame, or the whole lexical chain when there is
/// none: the same walk that resolving any global symbol already makes from this scope
/// (`eval::local` misses every frame first), and it allocates nothing.
#[inline(never)]
fn hidden_name(locals: &Locals) -> Result<Name> {
    let mut next: u32 = 0;
    let mut frame = locals;
    'walk: while let Some(f) = frame {
        for (n, _) in f.bindings.borrow().iter() {
            if !n.starts_with(' ') {
                continue;
            }
            if let Some(k) = n.strip_prefix(THREADED).and_then(|d| d.parse::<u32>().ok()) {
                next = k.saturating_add(1);
                break 'walk;
            }
        }
        frame = &f.parent;
    }
    // The text and its `Gc<str>` copy, at most 10 digits: checked before anything is built.
    mem::check(2 * (THREADED.len() + 10) + 64)?;
    let s = format!("{THREADED}{next}");
    Ok(Name::from(s.as_str()))
}

/// One step: `s` threaded with the value `v` (first or `last` position), evaluated in a frame on
/// `locals` that binds a fresh hidden name (`hidden_name`) to `v`. Not in tail position (a
/// `recur` in a step is an error, as in Clojure, where the step is a `let` init).
#[inline(never)]
fn step(cx: &mut Cx<'_>, locals: &Locals, s: &Form, v: Value, last: bool) -> Result<Value> {
    let name = hidden_name(locals)?;
    let form = cond::thread_steps(&threaded(s, &name, last)?, core::slice::from_ref(s), last)?;
    mem::check(core::mem::size_of::<Frame>() + 128)?;
    let mut b: Vec<(Name, Value)> = mem::with_capacity(1)?;
    b.push((name, v));
    let scope = Some(Gc::new(Frame::new(b, locals.clone())));
    cx.eval(&form, &scope)
}

/// `(cond-> x test step …)`: `x`, then each `test` in turn (they do not see the value); each
/// true one threads the value so far through its `step` as `->` does. An odd number of forms
/// after `x` is an error, as in JVM Clojure (bb ignores the last test: DIVERGENCES row 78).
fn sf_cond_thread<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((x, clauses)) = args.split_first() else {
        return err("Wrong number of args (0) passed to: cond->");
    };
    if clauses.len() % 2 != 0 {
        return err("cond-> requires an even number of forms after the value");
    }
    let mut v = cx.eval(x, locals)?;
    for pair in clauses.chunks_exact(2) {
        if truthy(&cx.eval(&pair[0], locals)?) {
            v = step(cx, locals, &pair[1], v, false)?;
        }
    }
    Ok(Tail::Value(v))
}

/// `(some-> x step*)` / `(some->> x step*)`: `->` / `->>`, stopping with `nil` at the first
/// `nil` value (`false` threads on).
fn some_thread<'f>(
    name: &str,
    args: &'f [Form],
    cx: &mut Cx<'_>,
    locals: &Locals,
    last: bool,
) -> Result<Tail<'f>> {
    let Some((x, steps)) = args.split_first() else {
        return err(&format!("Wrong number of args (0) passed to: {name}"));
    };
    let mut v = cx.eval(x, locals)?;
    for s in steps {
        if matches!(v, Value::Nil) {
            break;
        }
        v = step(cx, locals, s, v, last)?;
    }
    Ok(Tail::Value(v))
}

fn sf_some_first<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    some_thread("some->", args, cx, locals, false)
}

fn sf_some_last<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    some_thread("some->>", args, cx, locals, true)
}

#[cfg(test)]
mod tests {
    use crate::{Env, Error, eval, print, read};
    use alloc::string::String;

    fn run(env: &Env, src: &str) -> core::result::Result<String, Error> {
        crate::mem::rearm();
        Ok(print(&eval(&read(src)?, env)?))
    }

    /// JVM Clojure asserts an even count of `cond->` clauses; bb ignores the last test, so this
    /// is a unit test, not a transcript case (DIVERGENCES row 78).
    #[test]
    fn cond_thread_refuses_an_odd_clause_count() {
        let env = Env::new();
        assert_eq!(run(&env, "(cond-> 1 true inc)").as_deref(), Ok("2"));
        assert!(matches!(run(&env, "(cond-> 1 true)"), Err(Error::Eval(_))));
        assert!(matches!(
            run(&env, "(cond-> 1 true inc false)"),
            Err(Error::Eval(_))
        ));
        // A step is not in tail position (JVM Clojure: a `let` init). bb loops for ever here.
        assert_eq!(
            run(&env, "(loop [i 0] (cond-> i true (recur)))").unwrap_err(),
            Error::Eval("Can only recur from tail position".into())
        );
    }

    /// A declared var has no value: it does not shadow a form, and `defn` later gives it one.
    #[test]
    fn declare_makes_an_unbound_var() {
        let env = Env::new();
        assert_eq!(run(&env, "(declare x)").as_deref(), Ok("#'user/x"));
        assert!(env.var("x").unwrap().root.borrow().is_none());
        assert_eq!(
            run(&env, "x").unwrap_err(),
            Error::Eval("Unable to resolve symbol: x".into())
        );
        // An existing var keeps its value.
        run(&env, "(def y 5)").unwrap();
        run(&env, "(declare y)").unwrap();
        assert_eq!(run(&env, "y").as_deref(), Ok("5"));
        // `(declare when)` does not hide the form: the var has no value.
        run(&env, "(declare when)").unwrap();
        assert_eq!(run(&env, "(when 1 2)").as_deref(), Ok("2"));
        assert!(matches!(run(&env, "(declare 1)"), Err(Error::Eval(_))));
        assert!(matches!(run(&env, "(declare a/b)"), Err(Error::Eval(_))));
    }

    /// The hidden local of a threading step cannot be read by a user symbol, and the value is
    /// cleared out of its frame when the step takes it.
    #[test]
    fn the_threaded_local_is_hidden() {
        let env = Env::new();
        assert_eq!(run(&env, "(cond-> 1 true (+ 2))").as_deref(), Ok("3"));
        assert!(matches!(run(&env, "(some-> 1 (+ threaded))"), Err(_)));
        // A closure a step makes reads the value every time it runs (not cleared after one).
        assert_eq!(
            run(&env, "(let [g (some->> 7 (fn [y]))] [(g 0) (g 0)])").as_deref(),
            Ok("[7 7]")
        );
        assert_eq!(
            run(
                &env,
                "(let [s (cond-> [1 2] true lazy-seq)] [(first s) (first s)])"
            )
            .as_deref(),
            Ok("[1 1]")
        );
        // Which steps take the value over (`( clear …)`) and which read the plain local.
        let name = crate::value::Name::from(" threaded0");
        let shown = |src: &str| {
            let f = super::threaded(&read(src).unwrap(), &name, true).unwrap();
            print(&super::super::form_to_value(&f).unwrap())
        };
        // The head decides: a call or a `ONCE` row clears, even with a closure as a sibling.
        assert_eq!(shown("(reduce +)"), "( clear  threaded0)");
        assert_eq!(
            shown("(reduce (fn [a b] (+ a b)) 0)"),
            "( clear  threaded0)"
        );
        assert_eq!(shown("(when 1 (last))"), "( clear  threaded0)");
        assert_eq!(shown("inc"), "( clear  threaded0)");
        assert_eq!(shown("(fn [y])"), " threaded0");
        assert_eq!(shown("lazy-seq"), " threaded0");
        assert_eq!(shown("(->> lazy-seq)"), " threaded0");
        assert_eq!(shown("(doseq [i [1 2]])"), " threaded0");
        assert_eq!(shown("(quote)"), " threaded0");
        // In first position the value is a threading head's value form: it clears when the
        // head passes it on once (`->>` into a call), not when it lands in a closure.
        let first = |src: &str| {
            let f = super::threaded(&read(src).unwrap(), &name, false).unwrap();
            print(&super::super::form_to_value(&f).unwrap())
        };
        assert_eq!(first("(->> (reduce +))"), "( clear  threaded0)");
        assert_eq!(first("(-> (-> inc))"), "( clear  threaded0)");
        assert_eq!(first("(some-> inc)"), "( clear  threaded0)");
        assert_eq!(first("(->> (fn [y]))"), " threaded0");
        assert_eq!(first("(-> lazy-seq)"), " threaded0");
        assert_eq!(first("(->> (-> 1))"), " threaded0");
        // The B5 re-review: every step of `->` / `->>` must pass, not only the first.
        assert_eq!(first("(->> (map inc) (reduce +))"), "( clear  threaded0)");
        assert_eq!(first("(->> (vector) (fn [_]))"), " threaded0");
        assert_eq!(first("(->> (map inc) (fn [_]))"), " threaded0");
        assert_eq!(first("(-> (vector) (->> (fn [_])))"), " threaded0");
        assert_eq!(
            first("(-> (vector) (->> (map inc)) (some-> inc))"),
            "( clear  threaded0)"
        );
        // A later step's `some->>` gets the value as its value form under `->`, as a step
        // under `->>`.
        assert_eq!(first("(-> (vector) (some->> inc))"), "( clear  threaded0)");
        assert_eq!(first("(->> (vector) (some->> inc))"), " threaded0");
        for nested in [
            "(-> 1)",
            "(->> 1)",
            "(cond-> 1 true)",
            "(some-> 1)",
            "(some->> 1)",
        ] {
            assert_eq!(shown(nested), " threaded0", "{nested}");
        }
        // The B5 review's MAJOR 1: a nested threading form binds its own name, so the outer
        // value threaded in as its step is the outer one.
        for (src, want) in [
            (
                "(some->> (fn [_] :outer) (cond-> (fn [_] :inner) (do (fn []) true)))",
                ":outer",
            ),
            (
                "(some->> (fn [_] :outer) (some-> (fn [_] :inner) (do)))",
                ":outer",
            ),
            ("(some->> inc (some-> 1))", "2"),
            ("(some->> inc (cond-> 1 true))", "2"),
            ("(some->> inc (-> 1))", "2"),
            ("(some->> inc (->> 1))", "2"),
            ("(some->> inc (some->> (some-> 1)))", "2"),
            ("(some-> 1 (some-> (some-> inc inc)))", "3"),
        ] {
            assert_eq!(run(&env, src).as_deref(), Ok(want), "{src}");
        }
        // NIT 5: `quote` as a step gives a symbol, never the internal clear form; a hidden name
        // cannot be declared.
        assert_eq!(
            run(&env, "(some->> 5 (quote))").as_deref(),
            Ok(" threaded0")
        );
        assert!(matches!(
            run(&env, "(some->> 5 (declare))"),
            Err(Error::Eval(_))
        ));
    }

    /// The B5 merge review's NIT 1: a threading step that names the hidden local where a form
    /// takes a name is refused (JVM Clojure errors on the value there): no var, no namespace and
    /// no closure self-name gets a hidden name.
    #[test]
    fn a_hidden_name_is_never_a_defined_name() {
        let env = Env::new();
        for src in [
            "(some-> 5 (defn [] 1))",
            "(some-> 5 (fn [] 1))",
            "(some-> 5 (ns))",
            // Deeper than `ONCE_DEPTH`: the plain hidden symbol reaches `def`'s name position;
            // `eval::def_room`, the gate of every var, refuses it.
            "(some-> 5 (-> (-> (-> (-> (-> (-> (-> (-> (-> (-> (def 1))))))))))))",
            "(some-> 5 (def 1))",
        ] {
            assert!(matches!(run(&env, src), Err(Error::Eval(_))), "{src}");
        }
        assert!(env.var(" threaded0").is_none());
        assert!(env.find_ns(" threaded0").is_none());
        assert_eq!(&*env.current_ns().name, "user");
        // The plain forms still work.
        assert_eq!(run(&env, "((fn f [] 1))").as_deref(), Ok("1"));
        assert_eq!(run(&env, "(defn g [] 2)").as_deref(), Ok("#'user/g"));
        // `for`'s step closure has an internal self-name: still made.
        assert_eq!(run(&env, "(first (for [x [1 2]] x))").as_deref(), Ok("1"));
    }

    /// The B5 merge review's NIT 2: the nearest hidden frame has the largest number, so a deeper
    /// nesting still gets a fresh name after a closure call.
    #[test]
    fn hidden_names_count_up_from_the_nearest() {
        let env = Env::new();
        assert_eq!(
            run(&env, "(some-> 1 (some-> (some-> (some-> inc inc) inc)))").as_deref(),
            Ok("4")
        );
        assert_eq!(
            run(&env, "(let [g (some->> 7 (fn [y]))] (some-> 1 (some-> g)))").as_deref(),
            Ok("7")
        );
    }
}
