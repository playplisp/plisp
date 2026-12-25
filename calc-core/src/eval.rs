//! The evaluator. Contract: docs/CONTRACTS.md §11.3, §17.3 (registries, `Cx`, tail position and
//! `recur`), §18 (memory guard rails). Contracts lane. Special forms live in the `forms` registry,
//! core functions in the `corelib` registry, the global environment in `env.rs`; this file only
//! dispatches through them, so no lane edits it (clj-apps-1 T0c, S-014).
use crate::corelib;
use crate::destructure;
use crate::forms::{self, FormFn, Tail, fnarity};
use crate::mem;
use crate::seq;
use crate::value::{param_name, Arity, Closure, Frame, Gc, Locals, Name};
use crate::{Error, Form, Result, Value};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;

pub use crate::env::{BUSY_AFTER, BusyHook, CANCEL_EVERY, CancelHook, Env};

// ---- Depth budget -------------------------------------------------------------------------
//
// `depth` is a stack-cost counter in units of 64 bytes, not a plain nesting count: every
// recursion site adds the measured thumbv8m-release size of the Rust frames between one `eval_in`
// and the next (see the constants). Heavy paths therefore hit the limit sooner, and the worst
// path stays within the 128 KB budget. Frame sizes are register pushes + `sub sp`, from
// `cargo rustc --release -p calc-core --target thumbv8m.main-none-eabihf -- --emit asm`.
//
// Measured by clj-apps-1 T0c after the registry rewrite (bytes): eval_in 104 (was 80: the `Flow`
// return and the inline `if` dispatch), eval_list 152-160 between builds, 160 used (was 192;
// it now also evaluates the arguments, so `eval_args`, 120, is gone), call_closure 120, eval_init 96, eval_vector 104,
// eval_data 152, eval_leaf 80 (a leaf), bind_call 184, bind_recur 144, bind_one 56, call_other
// 36, call_value 16, Cx::call 72, Cx::eval_body 64, expand 128, forms::pick_branch 96, the `def`
// row 112, the `swap!` row 144 (the other base rows 16-96). `Cx::eval` and `flow_value` are
// inlined into their callers. The plain recursion `(inc (f (dec n)))` costs ARGS 6 + BODY 6 + 1
// parameter = 13 units a level, as before (ARGS 7 + CALL 5 + 1), so `(f n)` still passes to
// n = 114 (CONTRACTS §11.3), and a 255-deep argument nest is still a stack overflow (T-S4).

/// The head of a call: `eval_in` + `eval_list` = 264 B → 5 units.
const COST_HEAD: usize = 5;
/// An argument: `eval_in` + `eval_list` = 264 B → 5 units, charged 6 so that a 255-deep argument
/// nest stays a depth error as the memory spike measured it (T-S4: 255 × 6 > 1500).
const COST_ARGS: usize = 6;
/// A closure body called from a list (its last form): `eval_in` + `eval_list` + `call_closure` =
/// 384 B → 6 units (plus `COST_PER_PARAM` per parameter). Re-measured by CLJ1-NS2 (thumbv8m
/// release, 2026-11-21): `call_closure` grew 120 → 128 B for the namespace guard (`ns::Home`),
/// and 104 + 152 + 128 = 384 B is still 6 units. With `eval_list` at the 160 B that some builds
/// give it, the sum is 392 B: 8 B a level over the charge, under 1 KB at the n = 114 limit, inside
/// the leaf margin `MAX_EVAL_DEPTH` keeps.
pub(crate) const COST_BODY: usize = 6;
/// A body form before the last: `eval_init`'s frame (96 B), on top of the body's cost → 2 units.
const COST_INIT: usize = 2;
/// `if` test: `eval_in` + `forms::pick_branch` = 200 B → 4 units (`if` is dispatched straight from
/// `eval_in`, not through `eval_list`).
const COST_IF: usize = 4;
/// Vector, map and set elements: `eval_in` + `eval_vector` (104) or `eval_data` (152) = 256 B → 4.
const COST_VEC: usize = 4;
/// A special form or macro: `eval_in` + `eval_list` = 264 B → 5 units (`Cx::eval` is inlined into
/// the row). The row's own frames (the row, its helpers, a macro's `expand`) are its `cost`,
/// rounded up to 64-byte units (`forms/mod.rs`).
pub const COST_FORM: usize = 5;
/// The largest frame a core-function row may have and still be covered by `COST_BUILTIN` and
/// `COST_CX_CALL` (bytes, thumbv8m release).
pub const BUILTIN_FRAME: usize = 192;
/// A core function called from a list, for what the row then calls through its `cx`: `eval_in` +
/// `eval_list` + `call_other` + the row (≤ `BUILTIN_FRAME`) = 104 + 160 + 36 + 192 = 492 B → 8.
pub(crate) const COST_BUILTIN: usize = 8;
/// `cx.call`: `Cx::call` + `call_value` + max(`call_closure` (128 since CLJ1-NS2), `call_other` + a row ≤
/// `BUILTIN_FRAME` (228)) = 72 + 16 + 228 = 316 B → 5 units.
const COST_CX_CALL: usize = 5;
/// The handle a call gives `destructure::bind` (evaluating an `:or` default, J2): `bind_call`
/// (184) + `bind_one` (56) + `bind` with ≤ 272 B of its own = 512 B → 8 units, on top of the
/// call's depth.
const COST_BIND: usize = 8;

/// The force path (CLJ1-CF1 part 2): the Rust frames between a core row (covered by
/// `COST_BUILTIN`) or a `Cx` handle and the `Cx::call` (covered by `COST_CX_CALL`) that runs a
/// lazy seq's thunk; `lazy::call` charges it. Measured by CF1 (thumbv8m release, 2026-11-20):
/// `lazy::force` 416 (settle, chain, read, collapse inlined), `lazy::call` 160, `seq::uncons`
/// 256, `seq::seq` / `first` / `next` / `rest` 144, `seq::cursor` 136, `seq::Walk::next_item`
/// 104, `seq::to_vec` 136, `seq::realize` 456. The paths: a row's `seq` → `uncons` → `force` →
/// `call` = 976 B; `next` → `cursor` → `seq` → … = 1256 B; the deep walk `realize` →
/// `next_item` → `uncons` → `force` → `call` = 1392 B (`eval`'s print walk and `eval_data`'s
/// `realize_all`), the worst → 22 units. Charged on every realisation, so a thunk that realises
/// the next seq inside itself costs 22 more units a level than before (T8 charged none).
pub const COST_FORCE: usize = 22;
/// `=`'s realising walk (`seq::equiv`): the frames between the `=` row and `lazy::force` at the
/// top level of the comparison: `seq::equiv` 24 + `value::val_equiv` 80 + `value::seq_equiv` 312
/// + `value::Walk::step` 224 + `CxRealise::force` 24 = 664 B → 11 units (CF1, thumbv8m release).
pub const COST_EQUIV_FORCE: usize = 11;
/// `=`'s realising walk: one nesting level of the comparison, charged when a cell that deep is
/// realised. The worst level is a map entry against a seq (`seq_equiv` 312 + `item_equiv` 224 +
/// `entry_equiv` 224 + `item_equiv` 224 + `val_equiv` 80 = 1064 B per two levels); a seq in a
/// seq is 392 B (`seq_equiv` + `val_equiv`). 532 B → 9 units.
pub const COST_EQUIV_LEVEL: usize = 9;

/// A call also pays one unit per parameter: its frame is heap (~48 B per binding), and the heap is
/// 256 KB, so a many-parameter self-recursion must hit the limit before it exhausts memory.
const COST_PER_PARAM: usize = 1;

/// Bound on the stack-cost counter. 1500 units = 96 KB of eval frames at the worst path, leaving
/// ~32 KB of the 128 KB budget for the editor/reader above it and the leaf frames below it (a
/// `Form` deep clone in `make_fn`/`expand_defn` measured ~9 KB, built-ins a few hundred bytes).
/// `(fact 100)` costs ~13 units per recursion, so it fits.
pub const MAX_EVAL_DEPTH: usize = 1500;

fn err<T>(msg: &str) -> Result<T> {
    Err(Error::Eval(msg.to_string()))
}

pub(crate) const RECUR_NOT_TAIL: &str = "Can only recur from tail position";

// ---- The evaluation handle -------------------------------------------------------------------

/// What a body in tail position produced: a value, or a `recur` for the enclosing `fn`/`loop`.
#[derive(Debug)]
pub enum Flow {
    Value(Value),
    Recur(Vec<Value>),
}

/// The evaluation handle that special forms and core functions get (§17.3): the `Env` and the
/// stack-cost depth (§11.3), so every recursion through it is charged and bounded.
pub struct Cx<'e> {
    env: &'e Env,
    depth: usize,
}

impl<'e> Cx<'e> {
    /// A top-level handle (depth 0), for entry points and tests. Forms and core functions get
    /// theirs from the evaluator.
    pub fn new(env: &'e Env) -> Cx<'e> {
        Cx { env, depth: 0 }
    }

    pub fn env(&self) -> &'e Env {
        self.env
    }

    /// The stack-cost depth this handle evaluates at (units of 64 B, bounded by
    /// `MAX_EVAL_DEPTH`). A row whose own leaf recursion is deep checks it first (`quote`).
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Evaluate `form` in a non-tail position. A `recur` that reaches here is eval error
    /// "Can only recur from tail position".
    #[inline(always)]
    pub fn eval(&mut self, form: &Form, locals: &Locals) -> Result<Value> {
        eval_value(form, self.env, locals, self.depth)
    }

    /// Evaluate `body` as an implicit `do` whose last form is in tail position. Empty → nil.
    pub fn eval_body(&mut self, body: &[Form], locals: &Locals) -> Result<Flow> {
        run_body(body, self.env, locals, self.depth)
    }

    /// Call any callable: Builtin, Fn, and (via the `corelib::maps::invoke` hook) Keyword, Map,
    /// Set. The callee may take the values out of `args` (they are left as Nil). Counts one step.
    pub fn call(&mut self, f: &Value, args: &mut [Value]) -> Result<Value> {
        if self.depth >= MAX_EVAL_DEPTH {
            return Err(Error::StackOverflow);
        }
        tick(self.env)?;
        call_value(f, args, self.env, self.depth + COST_CX_CALL)
    }

    /// One evaluation step: the §18 low-memory check, then counts toward `CANCEL_EVERY` /
    /// `BUSY_AFTER` and polls the cancel hook. A looping built-in calls it once per item.
    pub fn step(&mut self) -> Result<()> {
        tick(self.env)
    }

    /// Charge a copy of `items` items to the step count, `COPY_PER_STEP` (64) items to a step. A built-in that
    /// copies a whole collection to add one item does `items` units of work in what counts as one step, so
    /// a loop of such calls (`(reduce conj () xs)`) outran any step budget (quadratic time, found by the
    /// hostile-input fuzz sweep). Charging the copy makes that loop end at the budget, as a loop of
    /// `items`-step bodies does.
    pub fn charge(&mut self, items: usize) -> Result<()> {
        tick_n(self.env, items / COPY_PER_STEP)
    }

    /// A handle `units` deeper (64 B each), for Rust frames that sit between this handle and its
    /// next `call` without passing through `eval_in`: the force path (`COST_FORCE`) and `=`'s
    /// walk (`COST_EQUIV_FORCE`, `COST_EQUIV_LEVEL`). Past `MAX_EVAL_DEPTH` it is
    /// `StackOverflow`, before anything runs (CLJ1-CF1 part 2).
    pub fn deeper(&self, units: usize) -> Result<Cx<'e>> {
        let depth = self.depth.saturating_add(units);
        if depth >= MAX_EVAL_DEPTH {
            return Err(Error::StackOverflow);
        }
        Ok(Cx {
            env: self.env,
            depth,
        })
    }
}

/// Evaluate one top-level form in `env` (no locals). Errors are `Err(Error::Eval(..))`, or
/// `OutOfMemory` / `StackOverflow` (§18). Never panics. It does not call `mem::rearm` (the entry
/// does, §18.4); it realises a lazy result for printing (§17.2) and checks the low flag once more
/// before it returns `Ok`.
pub fn eval(form: &Form, env: &Env) -> Result<Value> {
    env.hooks().steps.set(0);
    // one nobody caught
    drop(env.hooks().thrown.take());
    let v = flow_value(eval_in(form, env, &None, 0)?)?;
    seq::realize_for_print(&mut Cx::new(env), &v)?;
    if mem::low() {
        return Err(Error::OutOfMemory);
    }
    Ok(v)
}

/// Slow path of the step counter, reached every `CANCEL_EVERY` steps (and so never inlined into
/// `eval_in`'s frame). `n` is the new step count.
#[cold]
#[inline(never)]
fn step_hooks(env: &Env, n: u32) -> Result<()> {
    let cancel = env.hooks().cancel.borrow().clone();
    if let Some(c) = cancel {
        if c() {
            return err("cancelled");
        }
    }
    if n == BUSY_AFTER {
        let busy = env.hooks().busy.borrow().clone();
        if let Some(b) = busy {
            b();
        }
    }
    Ok(())
}

/// Items copied per step that `Cx::charge` counts.
pub const COPY_PER_STEP: usize = 64;

/// `n` steps at once: the low flag, then the counter, and one poll of the hooks for each multiple of
/// `CANCEL_EVERY` it passes (so the budget counts them exactly as `n` calls of `tick` would).
pub(crate) fn tick_n(env: &Env, n: usize) -> Result<()> {
    if n == 0 {
        return Ok(());
    }
    if mem::low() {
        return Err(Error::OutOfMemory);
    }
    let old = u64::from(env.hooks().steps.get());
    let new = old.wrapping_add(n as u64);
    env.hooks().steps.set(new as u32);
    let every = u64::from(CANCEL_EVERY);
    let mut at = old / every;
    let to = new / every;
    while at < to {
        at += 1;
        step_hooks(env, (at * every) as u32)?;
    }
    Ok(())
}

/// One step: the low flag (§18.4), then the counter (one `Cell` increment and a mask test).
#[inline(always)]
pub(crate) fn tick(env: &Env) -> Result<()> {
    if mem::low() {
        return Err(Error::OutOfMemory);
    }
    let n = env.hooks().steps.get().wrapping_add(1);
    env.hooks().steps.set(n);
    if n % CANCEL_EVERY == 0 {
        step_hooks(env, n)?;
    }
    Ok(())
}

#[inline(always)]
fn flow_value(f: Flow) -> Result<Value> {
    match f {
        Flow::Value(v) => Ok(v),
        Flow::Recur(vals) => Err(recur_not_tail(vals)),
    }
}

/// Out of line, so the drop of the values and the message stay out of every caller's frame.
#[cold]
#[inline(never)]
pub(crate) fn recur_not_tail(vals: Vec<Value>) -> Error {
    drop(vals);
    Error::Eval(RECUR_NOT_TAIL.to_string())
}

/// `eval_in` in a non-tail position.
#[inline(always)]
fn eval_value(form: &Form, env: &Env, locals: &Locals, depth: usize) -> Result<Value> {
    flow_value(eval_in(form, env, locals, depth)?)
}

/// What `eval_list` hands back to the trampoline in `eval_in`.
enum Next<'f> {
    Done(Flow),
    /// A special form's `Tail::Eval`: evaluate this next, at the same depth.
    Eval(&'f Form, Locals),
}

/// The recursive core. Kept small: everything bulky lives in `#[inline(never)]` helpers. A form
/// that returns `Tail::Eval` (`if`, later `do`, `let`, `when`, …) does not recurse: the loop
/// continues with that form, at no depth and no stack.
pub(crate) fn eval_in(form: &Form, env: &Env, locals: &Locals, depth: usize) -> Result<Flow> {
    if depth >= MAX_EVAL_DEPTH {
        return Err(Error::StackOverflow);
    }
    tick(env)?;
    let mut form = form;
    let mut held: Locals;
    let mut locals = locals;
    loop {
        return match form {
            // `if` (the hottest form, never shadowable) skips `eval_list`: its test costs
            // `eval_in` + the `if` row only, as before the registries (§11.3's figures hold).
            Form::List(items) if matches!(items.first(), Some(Form::Symbol(h)) if h == "if") => {
                let mut cx = Cx {
                    env,
                    depth: depth + COST_IF,
                };
                match forms::pick_branch(&items[1..], &mut cx, locals)? {
                    Some(next) => {
                        form = next;
                        continue;
                    }
                    None => Ok(Flow::Value(Value::Nil)),
                }
            }
            Form::List(items) => match eval_list(items, env, locals, depth)? {
                Next::Done(flow) => Ok(flow),
                Next::Eval(next, l) => {
                    held = l;
                    locals = &held;
                    form = next;
                    continue;
                }
            },
            Form::Vector(items) => eval_vector(items, env, locals, depth).map(Flow::Value),
            Form::Str(_) | Form::Keyword(_) | Form::Map(_) | Form::Set(_) => {
                eval_data(form, env, locals, depth).map(Flow::Value)
            }
            _ => eval_leaf(form, env, locals, depth).map(Flow::Value),
        };
    }
}

/// Scalars and symbols: no recursion, kept out of `eval_in`'s frame.
#[inline(never)]
fn eval_leaf(form: &Form, env: &Env, locals: &Locals, depth: usize) -> Result<Value> {
    Ok(match form {
        Form::Nil => Value::Nil,
        Form::Bool(b) => Value::Bool(*b),
        Form::Int(n) => Value::Int(*n),
        Form::Char(c) => Value::Char(*c),
        Form::BigInt(b) => Value::BigInt((**b).clone()),
        // STUB(rev5 L3): literals via the exact constructors; L3 may add caps/atoms around them.
        Form::Ratio(n, d) => return Value::ratio((**n).clone(), (**d).clone()),
        Form::Decimal(u, s) => return Value::decimal((**u).clone(), *s, false),
        Form::Double(b) => Value::Double(f64::from_bits(*b)),
        // Locals first, then `ns::resolve_global` (§17.5).
        Form::Symbol(s) => {
            if let Some(v) = local(s, locals) {
                return Ok(v);
            }
            return crate::ns::resolve_global(&mut Cx { env, depth }, s);
        }
        _ => return err("not a leaf form"),
    })
}

/// Evaluate `body` as an implicit `do`; the last form is in tail position. Empty → nil.
#[inline(always)]
fn run_body(body: &[Form], env: &Env, locals: &Locals, depth: usize) -> Result<Flow> {
    let Some((last, init)) = body.split_last() else {
        return Ok(Flow::Value(Value::Nil));
    };
    if !init.is_empty() {
        eval_init(init, env, locals, depth + COST_INIT)?;
    }
    eval_in(last, env, locals, depth)
}

/// The forms of a body before its last one, for their effects. Out of line, so the caller's frame
/// holds one result slot only (the last form is on the recursion path; these are not).
#[inline(never)]
fn eval_init(forms: &[Form], env: &Env, locals: &Locals, depth: usize) -> Result<()> {
    for f in forms {
        eval_value(f, env, locals, depth)?;
    }
    Ok(())
}

fn local(s: &str, locals: &Locals) -> Option<Value> {
    let mut frame = locals;
    while let Some(f) = frame {
        if let Some(v) = f.get(s) {
            return Some(v);
        }
        frame = &f.parent;
    }
    None
}

/// True if some frame of `locals` binds `s` (a cleared local still counts: CADR-0065).
pub(crate) fn is_local(s: &str, locals: &Locals) -> bool {
    let mut frame = locals;
    while let Some(f) = frame {
        if f.binds(s) {
            return true;
        }
        frame = &f.parent;
    }
    false
}

/// True if `s` is bound as a local or as a var of the current namespace (so it shadows a
/// `shadowable` form, §17.3).
fn shadowed(s: &str, env: &Env, locals: &Locals) -> bool {
    is_local(s, locals) || env.var(s).is_some_and(|v| v.root.borrow().is_some())
}

#[inline(never)]
fn eval_vector(items: &[Form], env: &Env, locals: &Locals, depth: usize) -> Result<Value> {
    let mut out = Vec::new();
    mem::reserve_exact(&mut out, items.len())?;
    for a in items {
        out.push(eval_value(a, env, locals, depth + COST_VEC)?);
    }
    Value::vector(out)
}

/// Strings and keywords evaluate to themselves; a map or set literal evaluates its keys, values
/// and items in source order (CONTRACTS §17.1). Two keys (items) that are `=` after evaluation are
/// the eval error `Duplicate key: <key>`, as in Clojure (the reader already rejects two equal
/// literal forms). A key is realised before it is compared and stored (§17.1).
#[inline(never)]
fn eval_data(form: &Form, env: &Env, locals: &Locals, depth: usize) -> Result<Value> {
    match form {
        Form::Str(s) => {
            mem::check(s.len() + 16)?;
            Ok(Value::string(s))
        }
        // The form's own name: no copy, and none at all for a name in flash (CADR-0238).
        Form::Keyword(k) => Ok(Value::keyword_text(k.clone())),
        Form::Map(pairs) => {
            let mut out: Vec<(Value, Value)> = Vec::new();
            mem::reserve_exact(&mut out, pairs.len())?;
            for (kf, vf) in pairs {
                let k = eval_value(kf, env, locals, depth + COST_VEC)?;
                seq::realize_all(&mut Cx { env, depth }, &k)?;
                let v = eval_value(vf, env, locals, depth + COST_VEC)?;
                for (k2, _) in &out {
                    if k.try_equiv(k2)? {
                        return Err(duplicate_key(&k));
                    }
                }
                out.push((k, v));
            }
            Value::map(out)
        }
        Form::Set(items) => {
            let mut out: Vec<Value> = Vec::new();
            mem::reserve_exact(&mut out, items.len())?;
            for f in items {
                let v = eval_value(f, env, locals, depth + COST_VEC)?;
                seq::realize_all(&mut Cx { env, depth }, &v)?;
                for w in &out {
                    if v.try_equiv(w)? {
                        return Err(duplicate_key(&v));
                    }
                }
                out.push(v);
            }
            Value::set(out)
        }
        _ => err("not a data literal"),
    }
}

#[cold]
pub(crate) fn duplicate_key(k: &Value) -> Error {
    Error::Eval(format!("Duplicate key: {}", crate::printer::print(k)))
}

/// A list: a registry form (§17.3), or a call.
#[inline(never)]
fn eval_list<'f>(items: &'f [Form], env: &Env, locals: &Locals, depth: usize) -> Result<Next<'f>> {
    let Some((head, rest)) = items.split_first() else {
        return Ok(Next::Done(Flow::Value(Value::list(Vec::new())?)));
    };
    if let Form::Symbol(h) = head {
        // `find` reads `clojure.core/when` as `when` (CLJ1-NS2); `shadowed` takes the text as
        // written, so a local `when` hides `when` but not `clojure.core/when`, as in Clojure.
        if let Some(def) = forms::find(h) {
            // A `shadowable` row loses to a local or a current-namespace var of the same name.
            if !def.shadowable || !shadowed(h, env, locals) {
                let depth = depth + COST_FORM + def.cost;
                return match def.f {
                    FormFn::Special(f) => Ok(match f(rest, &mut Cx { env, depth }, locals)? {
                        Tail::Value(v) => Next::Done(Flow::Value(v)),
                        Tail::Eval(next, l) => Next::Eval(next, l),
                        Tail::Recur(vals) => Next::Done(Flow::Recur(vals)),
                    }),
                    FormFn::Macro(m) => expand(m, rest, env, locals, depth).map(Next::Done),
                };
            }
        }
    }
    let f = eval_value(head, env, locals, depth + COST_HEAD)?;
    // The arguments are evaluated here, not in a helper: one frame less on the hottest path.
    let mut args = Vec::new();
    mem::reserve_exact(&mut args, rest.len())?;
    for a in rest {
        args.push(eval_value(a, env, locals, depth + COST_ARGS)?);
    }
    let v = match &f {
        Value::Fn(c) => call_closure(c, &mut args, env, depth + COST_BODY)?,
        _ => call_other(&f, &mut args, env, depth + COST_BUILTIN)?,
    };
    Ok(Next::Done(Flow::Value(v)))
}

/// A macro's expansion, evaluated in tail position (a `recur` in it passes through).
#[inline(never)]
fn expand(
    m: forms::MacroFn,
    rest: &[Form],
    env: &Env,
    locals: &Locals,
    depth: usize,
) -> Result<Flow> {
    let expanded = m(rest)?;
    eval_in(&expanded, env, locals, depth)
}

// ---- Calls ------------------------------------------------------------------------------------

pub(crate) fn at(env: &Env, depth: usize) -> Cx<'_> {
    Cx { env, depth }
}

/// `(#'f x)`: out of line, so `call_other`'s frame does not grow.
#[cold]
#[inline(never)]
fn call_var(v: &crate::value::Var, args: &mut [Value], cx: &mut Cx<'_>) -> Result<Value> {
    match cx.env.var_value(v) {
        Some(g) => cx.call(&g, args),
        None => Err(Error::Eval(alloc::format!("Attempting to call unbound fn: #'{}/{}", v.ns, v.name))),
    }
}

/// `cx.call`'s dispatch.
#[inline(never)]
pub(crate) fn call_value(f: &Value, args: &mut [Value], env: &Env, depth: usize) -> Result<Value> {
    match f {
        Value::Fn(c) => call_closure(c, args, env, depth),
        _ => call_other(f, args, env, depth),
    }
}

/// Every callable that is not a closure: a core-function row, or callable data (keywords, maps,
/// sets) through the `corelib::maps::invoke` hook (§17.7). `depth` already covers the row's frame.
#[inline(never)]
fn call_other(f: &Value, args: &mut [Value], env: &Env, depth: usize) -> Result<Value> {
    let mut cx = Cx { env, depth };
    match f {
        Value::Builtin(name) => match corelib::by_builtin(name) {
            Some(row) => (row.f)(&mut cx, args),
            None => err("not a function"),
        },
        Value::Keyword(_) | Value::Map(_) | Value::Set(_) | Value::Transient(_) => {
            corelib::maps::invoke(&mut cx, f, args)
        }
        // `(v i)` is `(nth v i)` with no default, as in Clojure (compat memo row 5).
        Value::Vector(s) => match args {
            [Value::Int(i)] => match usize::try_from(*i).ok().and_then(|a| s.items().get(a)) {
                Some(v) => Ok(v.clone()),
                None => Err(Error::Eval(alloc::format!(
                    "Index {i} out of bounds for length {}",
                    s.items().len()
                ))),
            },
            [_] => err("Key must be integer"),
            _ => Err(corelib::arity_err(
                "clojure.lang.PersistentVector",
                args.len(),
            )),
        },
        // `(#'f x)` calls the var's value (CADR-0166); `cx.call` charges each step, so a var
        // whose value is itself ends in a stack overflow error.
        Value::Var(v) if !corelib::types::is_reduced(f) => call_var(v, args, &mut cx),
        _ => err("not a function"),
    }
}

/// Call a closure: pick the arity (`fnarity::select`), bind the parameters in a new frame (self
/// name first, then the patterns through `destructure::bind`), and run the body; a `recur` that
/// reaches the body's tail rebinds the parameters and runs the body again, in constant stack.
/// The whole call, binding included, runs in the closure's own namespace; `_home` puts the
/// caller's back on every way out (CLJ1-NS2, `ns::Home`).
#[inline(never)]
fn call_closure(c: &Gc<Closure>, args: &mut [Value], env: &Env, depth: usize) -> Result<Value> {
    let _home = crate::ns::Home::enter(env, c);
    #[cfg(feature = "profile")]
    let _running = crate::prof::enter(c);
    if let Ok(ar) = fnarity::select(c, args.len()) {
        if let Some(p) = crate::vm::proto(c, ar, env, depth) {
            let r = crate::vm::run(&p, c.env(), args, env, depth + params_cost(ar));
            if r.is_err() {
                crate::vm::passed(env, c, ar);
            }
            return r;
        }
    }
    let (mut frame, ar) = bind_call(c, args, env, depth)?;
    // The body is an implicit `do`. The frame is heap: charge it per parameter.
    let inner = depth + params_cost(ar);
    loop {
        match run_body(&ar.body, env, &frame, inner)? {
            Flow::Value(v) => return Ok(v),
            Flow::Recur(vals) => frame = bind_recur(c, ar, vals, env, depth)?,
        }
    }
}

#[inline(always)]
fn params_cost(ar: &Arity) -> usize {
    (ar.required + usize::from(ar.variadic)) * COST_PER_PARAM
}

pub(crate) fn arity_index(c: &Closure, ar: &Arity) -> usize {
    c.arities
        .iter()
        .position(|a| core::ptr::eq(a, ar))
        .unwrap_or(0)
}

/// One parameter, in one of the two passes of a call or a `recur`: a plain-symbol parameter (a
/// cached name, or any symbol) binds in the first pass, a pattern (`destructure::bind`) in the
/// second, and `value` is taken (left `nil`) in the pass that binds it. Clojure's `fn` binds
/// every plain parameter first, then destructures each pattern in order (a `let` over the
/// arguments), so a pattern's `:or` default or key expression sees every plain parameter, and
/// a pattern's name hides a plain parameter of the same name (the B7 review's MAJOR M1,
/// CADR-0065 Decision 5). `destructure::bind` evaluates in `c.env()` with `out` on top.
fn bind_one(
    cx: &mut Cx<'_>,
    c: &Closure,
    pattern: &Form,
    name: Option<&Name>,
    value: &mut Value,
    patterns: bool,
    out: &mut Vec<(Name, Value)>,
) -> Result<()> {
    match name {
        Some(n) => {
            if !patterns {
                mem::reserve(out, 1)?;
                out.push((n.clone(), core::mem::replace(value, Value::Nil)));
            }
            Ok(())
        }
        _ if patterns == !matches!(pattern, Form::Symbol(_)) => {
            let v = core::mem::replace(value, Value::Nil);
            destructure::bind(cx, c.env(), pattern, v, out)
        }
        _ => Ok(()),
    }
}

/// Pick the arity (`fnarity::select`) and build the call frame: self-name first (if named), then
/// the parameters; the rest arguments of a variadic call bind as a `List` (`nil` when there are
/// none), as in Clojure (§17.4). Parent = the closure's captured scope.
#[inline(never)]
fn bind_call<'c>(
    c: &'c Gc<Closure>,
    args: &mut [Value],
    env: &Env,
    depth: usize,
) -> Result<(Locals, &'c Arity)> {
    let ar = fnarity::select(c, args.len())?;
    let mut cx = Cx {
        env,
        depth: depth + params_cost(ar) + COST_BIND,
    };
    let mut out = mem::with_capacity(ar.params.len() + usize::from(c.name.is_some()))?;
    if let Some(n) = &c.name {
        out.push((n.clone(), Value::Fn(c.clone())));
    }
    let (fixed, rest) = args.split_at_mut(ar.required.min(args.len()));
    let mut rest_value = if ar.variadic {
        Some(if rest.is_empty() {
            Value::Nil
        } else {
            let mut items = mem::with_capacity(rest.len())?;
            items.extend(rest.iter_mut().map(|a| core::mem::replace(a, Value::Nil)));
            Value::list(items)?
        })
    } else {
        None
    };
    let p = ar.required + 1;
    // Plain parameters first, then the patterns (`bind_one`).
    for patterns in [false, true] {
        for (i, a) in fixed.iter_mut().enumerate() {
            bind_one(
                &mut cx,
                c,
                &ar.params[i],
                param_name(&ar.params[i]),
                a,
                patterns,
                &mut out,
            )?;
        }
        if let Some(v) = rest_value.as_mut() {
            bind_one(
                &mut cx,
                c,
                &ar.params[p],
                param_name(&ar.params[p]),
                v,
                patterns,
                &mut out,
            )?;
        }
    }
    let frame = Some(Gc::new(Frame::new(out, c.env().clone())));
    Ok((frame, ar))
}

/// A `recur` frame: the values bind one to one (the rest pattern takes its value as given). The
/// count must be the arity's (`Mismatched argument count to recur`).
#[inline(never)]
fn bind_recur(
    c: &Gc<Closure>,
    ar: &Arity,
    mut vals: Vec<Value>,
    env: &Env,
    depth: usize,
) -> Result<Locals> {
    let cx = &mut Cx {
        env,
        depth: depth + params_cost(ar) + COST_BIND,
    };
    let n = ar.required + usize::from(ar.variadic);
    if vals.len() != n {
        return Err(Error::Eval(format!(
            "Mismatched argument count to recur, expected: {n} args, got: {}",
            vals.len()
        )));
    }
    let mut out = mem::with_capacity(ar.params.len() + usize::from(c.name.is_some()))?;
    if let Some(n) = &c.name {
        out.push((n.clone(), Value::Fn(c.clone())));
    }
    // Plain parameters first, then the patterns, as a call binds them (`bind_one`).
    for patterns in [false, true] {
        for (i, a) in vals.iter_mut().enumerate() {
            let p = if i < ar.required { i } else { ar.required + 1 };
            bind_one(cx, c, &ar.params[p], param_name(&ar.params[p]), a, patterns, &mut out)?;
        }
    }
    Ok(Some(Gc::new(Frame::new(out, c.env().clone()))))
}

// ---- Helpers for the CORE rows (forms/mod.rs) --------------------------------------------------

/// Worst heap one `Env::intern` of a new name takes besides the name bytes: the `Var` and its `Rc`
/// header (~100 B), two block roundings, and a BTreeMap node (11 slots of String + `Gc`, ~400 B;
/// a split can allocate two).
const INTERN_FIXED_BYTES: usize = 2048;

/// The `def` room check, out of line so the `def` row's frame stays small. A new name checks the
/// whole intern (`Var`, two names, a BTreeMap leaf split up to the root, the label). An existing
/// var allocates nothing in `intern`, so it checks only the label of a fresh unlabelled fn: at the
/// floor `(def a1 nil)` must still run to free memory (T-X1).
///
/// It is also the one gate every var the evaluator makes passes (`def`, so `defn` and `defn-`,
/// and `declare`): a name with a leading space is an internal name (only a threading step can
/// put one here, CLJ1-FRM1) and is refused, as JVM Clojure refuses `(def 5 1)`.
#[inline(never)]
pub(crate) fn def_room(env: &Env, name: &Name, v: &mut Value) -> Result<()> {
    if name.starts_with(' ') {
        return err("First argument to def must be a Symbol");
    }
    if mem::low() {
        return Err(Error::OutOfMemory);
    }
    let is_new = env.var(name).is_none();
    if is_new {
        mem::check(INTERN_FIXED_BYTES + 3 * name.len())?;
    }
    // A fresh, unlabelled fn takes the var's name (only when nothing else shares it).
    if let Value::Fn(c) = v {
        if let Some(c) = Gc::get_mut(c) {
            if c.label.is_none() {
                if !is_new {
                    mem::check(mem::block_size(name.len()) + 32)?;
                }
                c.label = Some(name.clone());
            }
        }
    }
    Ok(())
}

/// `fn` / `fn*`: the arities through `fnarity::parse`, then the closure, made in the current
/// namespace of `env` (its body runs there, CLJ1-NS2). Also the thunk of `lazy-seq` and the step
/// of `for`.
#[inline(never)]
pub(crate) fn make_fn(env: &Env, args: &[Form], locals: &Locals) -> Result<Value> {
    // The parameters and body are deep-copied below (their top-level slices exist twice for a
    // moment, `fnarity::copy`), and every plain parameter gets a cached `Name` (its slot slice
    // also twice): refuse first if that would cross the ceiling (T-H13).
    mem::check(
        forms_bytes(args)
            + slice_bytes(args)
            + 2 * param_bytes(args)
            + core::mem::size_of::<Closure>()
            + 2 * core::mem::size_of::<Arity>()
            + 64,
    )?;
    // `parse` also runs the locals-clearing analysis over each body (CADR-0065); `locals` (the
    // scope the closure captures) tells it which head symbols a local shadows.
    let (name, arities) = fnarity::parse(args, locals)?;
    if env.edited() {
        arities.iter().for_each(|a| a.proto.own_pool());
    }
    let c = Closure::new(name, Gc::from(arities), locals.clone())?.with_home(&env.current_ns());
    Ok(Value::Fn(Gc::new(c)))
}

/// The top-level slices `fnarity::copy` makes for `args` (a body, a parameter vector, or a list
/// of arities): one `Form` slot per element.
fn slice_bytes(args: &[Form]) -> usize {
    let slots: usize = args
        .iter()
        .map(|f| match f {
            Form::Vector(v) | Form::List(v) => v.len() + 1,
            _ => 1,
        })
        .sum();
    slots * core::mem::size_of::<Form>() + 32
}

/// Heap of the cached parameter names of `args` (a `fn`'s forms): for every parameter vector, a
/// slot per element plus each symbol's `Name`.
fn param_bytes(args: &[Form]) -> usize {
    let one = |ps: &[Form]| -> usize {
        ps.iter()
            .map(|p| match p {
                Form::Symbol(s) => {
                    core::mem::size_of::<Option<Name>>() + mem::block_size(s.len() + 16)
                }
                _ => core::mem::size_of::<Option<Name>>(),
            })
            .sum::<usize>()
            + 32
    };
    args.iter()
        .map(|f| match f {
            Form::Vector(ps) => one(ps),
            Form::List(items) => match items.first() {
                Some(Form::Vector(ps)) => one(ps),
                _ => 0,
            },
            _ => 0,
        })
        .sum()
}

/// Heap a deep copy of `forms` takes (one `Form` slot per node, plus symbol and string text and
/// BigInt digits). Recurses only as deep as the reader allows (256), with a small frame.
#[inline(never)]
pub(crate) fn forms_bytes(forms: &[Form]) -> usize {
    let mut total = forms.len() * core::mem::size_of::<Form>() + 16;
    for f in forms {
        total += form_bytes(f);
    }
    total
}

fn form_bytes(f: &Form) -> usize {
    match f {
        Form::Symbol(s) | Form::Str(s) | Form::Keyword(s) => mem::block_size(s.len()),
        Form::BigInt(b) => b.bits() as usize / 8 + 16,
        Form::Ratio(n, d) => (n.bits() + d.bits()) as usize / 8 + 32,
        Form::Decimal(u, _) => u.bits() as usize / 8 + 16,
        Form::List(items) | Form::Vector(items) | Form::Set(items) => forms_bytes(items),
        Form::Map(pairs) => {
            pairs.len() * 2 * core::mem::size_of::<Form>()
                + 16
                + pairs
                    .iter()
                    .map(|(k, v)| form_bytes(k) + form_bytes(v))
                    .sum::<usize>()
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn kw(s: &str) -> Form {
        Form::Keyword(s.to_string().into())
    }

    #[test]
    fn data_literals_evaluate() {
        let env = Env::new();
        assert_eq!(
            eval(&Form::Str("a".to_string().into()), &env),
            Ok(Value::string("a"))
        );
        assert_eq!(eval(&kw("ns/a"), &env), Ok(Value::keyword_static("ns/a")));
        let m = Form::Map(
            (vec![
                (
                    kw("a"),
                    Form::List((vec![Form::Symbol("inc".to_string().into()), Form::Int(1)]).into()),
                ),
                (kw("b"), Form::Int(3)),
            ])
            .into(),
        );
        let want = Value::map(vec![
            (Value::keyword_static("a"), Value::Int(2)),
            (Value::keyword_static("b"), Value::Int(3)),
        ])
        .unwrap();
        assert_eq!(eval(&m, &env), Ok(want));
        let s = Form::Set((vec![Form::Int(1), Form::Int(2)]).into());
        assert_eq!(
            eval(&s, &env),
            Ok(Value::set(vec![Value::Int(1), Value::Int(2)]).unwrap())
        );
    }

    #[test]
    fn keywords_maps_and_sets_reach_the_callable_hook() {
        // CLJ1-T10 filled `corelib::maps::invoke`: a keyword, map or set called on one
        // argument is a lookup, so a missing key gives nil.
        let env = Env::new();
        let call = |head: Form| Form::List((vec![head, Form::Map(vec![].into())]).into());
        assert_eq!(eval(&call(kw("a")), &env), Ok(Value::Nil));
        assert_eq!(eval(&call(Form::Map(vec![].into())), &env), Ok(Value::Nil));
        assert_eq!(eval(&call(Form::Set(vec![].into())), &env), Ok(Value::Nil));
        // Through `cx.call` too: a keyword with no argument is an error, not a lookup.
        let k = Value::keyword_static("a");
        assert!(Cx::new(&env).call(&k, &mut []).is_err());
        assert_eq!(
            Cx::new(&env).call(&Value::Int(1), &mut []),
            Err(Error::Eval("not a function".to_string()))
        );
    }

    #[test]
    fn evaluated_duplicate_keys_are_an_error() {
        let env = Env::new();
        let inc1 = Form::List((vec![Form::Symbol("inc".to_string().into()), Form::Int(0)]).into());
        let m = Form::Map((vec![(Form::Int(1), Form::Nil), (inc1.clone(), Form::Nil)]).into());
        assert_eq!(eval(&m, &env).unwrap_err().kind(), "eval");
        let s = Form::Set((vec![Form::Int(1), inc1]).into());
        assert_eq!(eval(&s, &env).unwrap_err().kind(), "eval");
    }
}
