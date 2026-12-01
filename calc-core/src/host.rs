//! Host functions per instance: the program that embeds p'lisp gives it functions (LIB1, CADR-0223,
//! CADR-0225; `docs/integration-contracts/rt-host-contract.md` §2).
//!
//! Each `Env` holds its own table of `HostFn`s (in its hooks, so clones of one `Env` share it and another
//! `Env` never does). This replaces, for embedded hosts, the native-module hook of `native.rs`, which is one
//! per thread (TB-16-F3). `register` adds one row and defines a var `ns/name` whose value is
//! `(fn [& args] (plisp.embed/call index "name" args))`, so scripts call `(my.host/answer 1 2)`.
//! `plisp.embed/call` looks the row up in the calling instance's table; the name must match the row's, so a
//! stale index never runs the wrong function.
//!
//! The builtin lives in the native namespace `plisp.embed`, not `plisp.host` as the plan first said: the app
//! prelude already defines a Clojure namespace `plisp.host` (`clojure_app_prelude.clj`), and a native namespace
//! of the same name stops every app's prelude from loading.
//!
//! **Re-entry (LIB1-T4 finding, `rt-host-contract.md` Q1).** A host function may evaluate on its own `Env`:
//! nothing is borrowed while it runs, and the var's fn has no home namespace, so the nested code runs in
//! the caller's namespace. Two costs come with it, so the nesting is bounded here (`MAX_NEST`): a nested
//! `eval::eval` starts again at stack-cost depth 0 (`eval.rs` `MAX_EVAL_DEPTH` bounds each level, not the
//! sum), and it resets the step counter that the cancel hook is polled from (so a stop can land up to 256
//! steps later; a budget that counts in its own hook, as `plisp-embed`'s does, must not reset per nested
//! call). A call past `MAX_NEST` levels is an eval error, never a stack overflow of the host.
use crate::corelib::CoreFn;
use crate::eval::Cx;
use crate::value::{Gc, Name};
use crate::{Env, Error, Result, Value};
use alloc::format;
use alloc::vec::Vec;

/// One host function as calc-core sees it: the evaluated arguments in, one value or an error out. `Fn`, not
/// `FnMut`, like the user-level `plisp_embed::HostFn`, so a re-entrant call never aliases a `&mut`.
///
/// calc-core never sees the instance. `plisp-embed` builds this as a trampoline that holds a weak
/// reference to its own instance and calls the user's function with it (CADR-0225 §1.6;
/// `rt-host-contract.md` §2.3). An `Error::Eval` becomes the script's error and `Error::OutOfMemory` stays
/// out of memory; the stop reasons (steps, interrupt) are `plisp-embed`'s, not calc-core's (S-502).
pub type HostFn = Gc<dyn Fn(&mut [Value]) -> Result<Value>>;

/// How deep host calls may nest in one `Env` (a host function that evaluates code that calls a host
/// function …). Each level may use a whole `MAX_EVAL_DEPTH` of stack, so this stays small.
pub const MAX_NEST: u8 = 4;

/// One row of an `Env`'s host table.
pub(crate) struct Row {
    ns: Name,
    name: Name,
    f: HostFn,
}

/// The per-`Env` host state, kept in the `Env`'s hooks.
#[derive(Default)]
pub(crate) struct Table {
    rows: core::cell::RefCell<Vec<Row>>,
    /// Host calls running now in this `Env` (re-entry depth).
    nest: core::cell::Cell<u8>,
}

/// Register `f` as `ns/name` in `env`'s own host table (shared by clones of `env`, never by another
/// instance). Returns the row's index. Registering the same `ns/name` again replaces the function and keeps
/// the index. `ns` and `name` must be plain symbols (`my.host`, `answer`); `name` has no `/` or `.`.
///
/// `f` lives as long as `env`. A function that must reach `env` (to evaluate again) holds it weakly, or
/// through a slot the host empties: a strong clone of `env` inside `f` is a cycle, and `env` is never freed.
pub fn register(env: &Env, ns: &str, name: &str, f: HostFn) -> Result<u16> {
    if !is_symbol(ns, true) || !is_symbol(name, false) {
        return Err(Error::Eval(format!(
            "host: cannot register {ns}/{name}: not a namespace and a name"
        )));
    }
    if crate::corelib::is_native_ns(ns) || ns == "clojure.core" {
        return Err(Error::Eval(format!(
            "host: cannot register {ns}/{name}: {ns} is built in"
        )));
    }
    let table = &env.hooks().host;
    let found = table
        .rows
        .borrow()
        .iter()
        .position(|r| &*r.ns == ns && &*r.name == name);
    if let Some(i) = found {
        // The var may have been redefined by a script since: point it at the host again. First, so a
        // refusal leaves the row as it was.
        define(env, ns, name, i as u16)?;
        let old = core::mem::replace(&mut table.rows.borrow_mut()[i].f, f);
        drop(old);
        return Ok(i as u16);
    }
    let i = table.rows.borrow().len();
    let Ok(index) = u16::try_from(i) else {
        return Err(Error::Eval(format!(
            "host: cannot register {ns}/{name}: the table is full"
        )));
    };
    {
        let mut rows = table.rows.borrow_mut();
        crate::mem::reserve(&mut rows, 1)?;
        rows.push(Row {
            ns: Name::from(ns),
            name: Name::from(name),
            f,
        });
    }
    if let Err(e) = define(env, ns, name, index) {
        // No var points at the row: take it out again, so a failed register leaves nothing behind.
        let row = table.rows.borrow_mut().pop();
        drop(row);
        return Err(e);
    }
    Ok(index)
}

/// Define the var `ns/name` that calls row `index`. The fn has no home namespace (`Closure::new` alone), so
/// a call does not switch namespace: a host function that evaluates code runs it in the caller's
/// namespace. Its body names only `plisp.embed/call` (qualified) and its own parameter. The caller's
/// current namespace is kept (no entry is counted).
fn define(env: &Env, ns: &str, name: &str, index: u16) -> Result<()> {
    // Built by `make_fn` from the parameters and body, not by evaluating `(fn …)`: no special form is
    // resolved in the caller's namespace (a script's `(def fn …)` there cannot change it), and the step
    // count is untouched (`register` may run inside a host call). The body names no special form either:
    // the name goes as a string, and the fn is anonymous.
    let src = format!("([& args] (plisp.embed/call {index} \"{name}\" args))");
    let crate::value::Form::List(parts) = crate::reader::read(&src)? else {
        return Err(Error::Eval(format!("host: {ns}/{name}: not a fn")));
    };
    let Value::Fn(made) = crate::eval::make_fn(env, &parts, &None)? else {
        return Err(Error::Eval(format!("host: {ns}/{name}: not a fn")));
    };
    let mut f = crate::value::Closure::new(None, made.arities.clone(), made.env().clone())?;
    f.label = Some(Name::from(name));
    if env.find_ns(ns).is_none() {
        crate::mem::check(256 + 3 * ns.len())?;
    }
    let target = env.create_ns(ns);
    target.loaded.set(true);
    let caller = env.current_ns();
    env.set_current_ns(target);
    env.intern(name, Value::Fn(Gc::new(f)));
    env.set_current_ns(caller);
    Ok(())
}

/// True for a plain symbol: a letter or one of `*+!-_?<>=` first, then those, digits and `'` (and `.` in a
/// namespace name). No `/`, so neither part can name another namespace.
fn is_symbol(s: &str, dots: bool) -> bool {
    let first = |c: char| c.is_alphabetic() || "*+!-_?<>=".contains(c);
    let rest = |c: char| first(c) || c.is_ascii_digit() || c == '\'' || (dots && c == '.');
    let mut cs = s.chars();
    let ok = match cs.next() {
        Some(c) => first(c) && cs.all(rest),
        None => false,
    };
    // `-1`, `+2` and the like read as numbers; `.` at either end is not a namespace.
    ok && !s.ends_with('.')
        && !(s.len() > 1 && s.starts_with(['-', '+']) && s[1..].starts_with(|c: char| c.is_ascii_digit()))
        && !matches!(s, "nil" | "true" | "false" | "&")
}

pub const FNS: &[CoreFn] = &[CoreFn {
    name: "plisp.embed/call",
    f: call,
}];

/// Leaves the nesting count as it found it, on every path out of `call`.
struct Nest<'a>(&'a core::cell::Cell<u8>);

impl Drop for Nest<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

/// `(plisp.embed/call index "name" args)`: run row `index` of the calling instance's host table with the
/// items of `args` (a vector, a list or nil). The name (a string or a symbol) must be the row's; it is also
/// for errors.
fn call(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    let [Value::Int(i), name, argv] = args else {
        return Err(crate::corelib::arity_err("plisp.embed/call", n));
    };
    let name: &str = match name {
        Value::Str(s) => s,
        Value::Symbol(t) => t.as_str(),
        _ => return Err(crate::corelib::arity_err("plisp.embed/call", n)),
    };
    let table = &cx.env().hooks().host;
    let f = {
        let rows = table.rows.borrow();
        let row = usize::try_from(*i).ok().and_then(|i| rows.get(i));
        match row {
            Some(r) if &*r.name == name => r.f.clone(),
            _ => {
                return Err(Error::Eval(format!(
                    "plisp.embed/call: no host function {name} at {i} in this instance"
                )));
            }
        }
    };
    let mut items: Vec<Value> = match argv {
        Value::Nil => Vec::new(),
        Value::Vector(s) | Value::List(s) => {
            let mut v = Vec::new();
            crate::mem::reserve(&mut v, s.items().len())?;
            v.extend(s.items().iter().cloned());
            v
        }
        other => {
            return Err(Error::Eval(format!(
                "plisp.embed/call: {name}: arguments are a {}, not a vector",
                crate::seq::type_name(other)
            )));
        }
    };
    if table.nest.get() >= MAX_NEST {
        return Err(Error::Eval(format!(
            "plisp.embed/call: {name}: host calls nested more than {MAX_NEST} deep"
        )));
    }
    table.nest.set(table.nest.get() + 1);
    let _nest = Nest(&table.nest);
    // No borrow is held here: `f` may register, evaluate or call back into this `Env`.
    f(&mut items)
}

#[cfg(test)]
mod tests {
    use super::is_symbol;

    #[test]
    fn plain_symbols_only() {
        for ok in ["answer", "my.host", "a-b?", "*x*", "->y", "a1"] {
            assert!(is_symbol(ok, true), "{ok}");
        }
        assert!(!is_symbol("my.host", false));
        for bad in ["", "a/b", "1a", "-1", "+2", "a b", "nil", "&", "a.", "(x)", "a\"b", ":k"] {
            assert!(!is_symbol(bad, true), "{bad}");
        }
    }
}
