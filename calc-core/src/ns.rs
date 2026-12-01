//! Namespaces: `ns`, `in-ns`, `require` and global symbol resolution (CONTRACTS §17.5, S-003).
//! Stub by T0c; the rest by lane J3, task CLJ1-T7.
//!
//! `require` accepts a namespace that is native (`clojure.string`), `clojure.core` or loaded
//! (made by `ns`), and loads any other one from its file through the host's source hook
//! (`Env::set_source`, CADR-0199). Everything a form needs is checked before anything changes, so a
//! refused `ns` or `require` leaves the namespaces as they were. (Clojure's `ns` enters the new
//! namespace before it requires; here a failed `ns` does not enter it: row 74.)
use crate::corelib;
use crate::env::Namespace;
use crate::eval::Cx;
use crate::forms::{FormDef, FormFn, Tail};
use crate::value::{Gc, Locals, Name, Var};
use crate::{Env, Error, Form, Result, Value, mem};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// `ns`, `in-ns`, `require` (J3). They are rows, not values: `(map require …)` fails (row 73).
/// Costs are Rust frames of the row itself, in 64-byte units (S-014): `ns` evaluates nothing;
/// `in-ns` and `require` call `cx.eval` once per argument, not recursively.
pub const FORMS: &[FormDef] = &[
    FormDef {
        name: "ns",
        f: FormFn::Special(sf_ns),
        shadowable: true,
        cost: 2,
    },
    FormDef {
        name: "in-ns",
        f: FormFn::Special(sf_in_ns),
        shadowable: true,
        cost: 2,
    },
    FormDef {
        name: "require",
        f: FormFn::Special(sf_require),
        shadowable: true,
        cost: 4,
    },
];

fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error::Eval(msg.into()))
}

pub(crate) fn unresolved(sym: &str) -> Error {
    Error::Eval(format!("Unable to resolve symbol: {sym}"))
}

/// True for a namespace that lives in the corelib tables, not in the `Env`.
pub(crate) fn is_native(name: &str) -> bool {
    name == "clojure.core" || corelib::NATIVE_NS.iter().any(|n| n.name == name)
}

// ---- Resolution -------------------------------------------------------------------------------

/// Resolve a symbol that is not a local. Unqualified `s` → the current namespace's vars → its
/// refers → `corelib::core(s)` → eval error `Unable to resolve symbol: s`. Qualified `a/s` → `a` as
/// an alias of the current namespace, else as a namespace name; then `clojure.core` →
/// `corelib::core(s)`; a native namespace → `corelib::native`; a namespace in the `Env` → its var
/// `s` (`No such var: a/s`); otherwise `No such namespace: a` (§17.5).
pub fn resolve_global(cx: &mut Cx<'_>, sym: &str) -> Result<Value> {
    let env = cx.env();
    let ns = env.current_ns();
    let (qual, name) = crate::value::split_ns(sym);
    let Some(qual) = qual else {
        if let Some(v) = ns.vars.borrow().get(sym) {
            return env.var_value(v).ok_or_else(|| unresolved(sym));
        }
        if let Some(v) = ns.refers.borrow().get(sym) {
            return match v {
                Value::Var(var) => env.var_value(var).ok_or_else(|| unresolved(sym)),
                other => Ok(other.clone()),
            };
        }
        if let Some(row) = corelib::core(sym) {
            return Ok(Value::Builtin(row.name));
        }
        return core_dynamic(env, sym).unwrap_or_else(|| Err(unresolved(sym)));
    };
    let aliased = ns.aliases.borrow().get(qual).cloned();
    let target: &str = aliased.as_deref().unwrap_or(qual);
    let no_var = || Error::Eval(format!("No such var: {sym}"));
    if target == "clojure.core" {
        if let Some(v) = core_dynamic(env, name) {
            return v;
        }
        return corelib::core(name)
            .map(|r| Value::Builtin(r.name))
            .ok_or_else(no_var);
    }
    if is_native(target) {
        return corelib::native(target, name)
            .map(|r| Value::Builtin(r.name))
            .ok_or_else(no_var);
    }
    match env.find_ns(target) {
        Some(other) => {
            let var = other.vars.borrow().get(name).cloned();
            match var {
                Some(v) => env.var_value(&v).ok_or_else(|| unresolved(sym)),
                None => Err(no_var()),
            }
        }
        None => err(format!("No such namespace: {qual}")),
    }
}

// ---- A call runs in the closure's namespace (CLJ1-NS2) -----------------------------------------

/// A closure's body runs with the namespace it was made in current, so its global names resolve
/// there (as in Clojure, where they resolve when the `fn` is compiled). `eval::call_closure`
/// makes one of these for every call, before it binds the parameters (an `:or` default is part
/// of the body), and drops it on every way out: a value, an error, after any number of `recur`s.
/// Lazy-seq thunks and `for` steps are closures made by `make_fn`, so their bodies run in their
/// own namespace whenever they are realised.
///
/// Leaving puts the caller's namespace back only if no `ns` or `in-ns` ran during the call
/// (`Env::entries` is unchanged): a body that entered a namespace keeps it, as Clojure keeps
/// `*ns*` after `(defn go [] (in-ns 'b))` (bb: `b`) — also when it entered its own home, or a
/// function it called did (the B6 review's MINOR 1: a pointer compare with the home could not
/// tell that from "nothing changed"). Nothing allocates: on the common path (the closure was
/// made in the current namespace) it is one `RefCell` read and a pointer compare; a switch adds
/// two count changes and three short `RefCell` reads or writes. Cost measured on thumbv8m:
/// CONTRACTS §11.1 (the `Closure` line).
pub(crate) struct Home<'e> {
    env: &'e Env,
    /// (the caller's namespace, `Env::entries` at the switch) when the call switched.
    switched: Option<(Gc<Namespace>, u32)>,
}

impl<'e> Home<'e> {
    /// Enter `c`'s home namespace, if it has one and it is not current.
    #[inline(always)]
    pub(crate) fn enter(env: &'e Env, c: &crate::value::Closure) -> Home<'e> {
        let cur = env.current_ns();
        if c.is_home(&cur) {
            return Home {
                env,
                switched: None,
            };
        }
        Home {
            env,
            switched: switch(env, c, cur),
        }
    }
}

/// The switch itself, out of line: the common path never runs it.
#[inline(never)]
fn switch(
    env: &Env,
    c: &crate::value::Closure,
    cur: Gc<Namespace>,
) -> Option<(Gc<Namespace>, u32)> {
    let home = c.home()?;
    env.set_current_ns(home);
    Some((cur, env.entries()))
}

impl Drop for Home<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        if let Some((prev, entries)) = self.switched.take() {
            leave(self.env, prev, entries);
        }
    }
}

#[inline(never)]
fn leave(env: &Env, prev: Gc<Namespace>, entries: u32) {
    if env.entries() == entries {
        env.set_current_ns(prev);
    }
}

// ---- Spec parsing -----------------------------------------------------------------------------

/// A spec item, borrowed from the form (`ns`) or the evaluated value (`require`). Nesting is
/// bounded (`MAX_SPEC_DEPTH`), so building one recurses a constant number of times.
enum Item<'a> {
    Sym(&'a str),
    Kw(&'a str),
    Seq(Vec<Item<'a>>),
    Other,
}

/// A spec is a vector (`[name :as a :refer [x]]`) holding a vector (the refer list): two levels.
const MAX_SPEC_DEPTH: usize = 2;

fn too_deep<T>() -> Result<T> {
    err("Unsupported ns spec: too deeply nested")
}

fn from_form(f: &Form, depth: usize) -> Result<Item<'_>> {
    Ok(match f {
        Form::Symbol(s) => Item::Sym(s),
        Form::Keyword(s) => Item::Kw(s),
        Form::List(v) | Form::Vector(v) => {
            if depth >= MAX_SPEC_DEPTH {
                return too_deep();
            }
            let mut out = Vec::new();
            mem::reserve_exact(&mut out, v.len())?;
            for x in v {
                out.push(from_form(x, depth + 1)?);
            }
            Item::Seq(out)
        }
        _ => Item::Other,
    })
}

fn from_value(v: &Value, depth: usize) -> Result<Item<'_>> {
    Ok(match v {
        Value::Symbol(s) => Item::Sym(s),
        Value::Keyword(s) => Item::Kw(s),
        Value::List(s) | Value::Vector(s) => {
            if depth >= MAX_SPEC_DEPTH {
                return too_deep();
            }
            let items = s.items();
            let mut out = Vec::new();
            mem::reserve_exact(&mut out, items.len())?;
            for x in items {
                out.push(from_value(x, depth + 1)?);
            }
            Item::Seq(out)
        }
        _ => Item::Other,
    })
}

/// One parsed require spec.
struct Req<'a> {
    target: &'a str,
    alias: Option<&'a str>,
    refers: Vec<&'a str>,
}

/// The specs, and whether `:reload` or `:reload-all` was given (load the files again).
fn parse_specs<'a>(items: Vec<Item<'a>>) -> Result<(Vec<Req<'a>>, bool)> {
    let mut out = Vec::new();
    let mut reload = false;
    mem::reserve_exact(&mut out, items.len())?;
    for item in items {
        match item {
            Item::Kw("reload" | "reload-all") => reload = true,
            Item::Kw("verbose") => {}
            Item::Kw(k) => return err(format!("Unsupported require option :{k}")),
            Item::Sym(name) => out.push(Req {
                target: name,
                alias: None,
                refers: Vec::new(),
            }),
            Item::Seq(v) => out.push(parse_vector_spec(v)?),
            Item::Other => return err("Unsupported ns spec: expected a symbol or a vector"),
        }
    }
    Ok((out, reload))
}

fn parse_vector_spec<'a>(v: Vec<Item<'a>>) -> Result<Req<'a>> {
    let mut it = v.into_iter();
    let Some(Item::Sym(target)) = it.next() else {
        return err("Unsupported ns spec: a vector spec starts with a namespace name");
    };
    let mut req = Req {
        target,
        alias: None,
        refers: Vec::new(),
    };
    while let Some(opt) = it.next() {
        let Item::Kw(k) = opt else {
            return err("Unsupported ns spec: expected an option keyword");
        };
        let Some(arg) = it.next() else {
            return err(format!("Missing value for :{k} in require"));
        };
        match (k, arg) {
            ("as", Item::Sym(a)) if crate::value::split_ns(a).0.is_none() => req.alias = Some(a),
            ("as", _) => return err(":as takes an unqualified symbol"),
            ("refer", Item::Seq(names)) => {
                mem::reserve_exact(&mut req.refers, names.len())?;
                for n in names {
                    match n {
                        Item::Sym(s) if crate::value::split_ns(s).0.is_none() => req.refers.push(s),
                        _ => return err(":refer takes a vector of unqualified symbols"),
                    }
                }
            }
            // Every `clojure.repl` name already works unqualified.
            ("refer", Item::Kw("all")) if target == "clojure.repl" => {}
            ("refer", Item::Kw("all")) => return err(":refer :all is not supported"),
            ("refer", _) => return err(":refer takes a vector of symbols"),
            (other, _) => return err(format!("Unsupported require option :{other}")),
        }
    }
    Ok(req)
}

// ---- Loading files (CADR-0199) ----------------------------------------------------------------

/// The package path of namespace `name`'s file, without the extension: dots become `/` and `-`
/// becomes `_`, as in Clojure (`plisp.snake-art` → `plisp/snake_art`; CADR-0199 Decision 1).
pub fn ns_path(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '.' => '/',
            '-' => '_',
            c => c,
        })
        .collect()
}

/// Load the file of each spec's namespace that is not loaded yet (with `:reload`, of every one
/// the source hook has). Without a source hook nothing loads, and `plan` refuses what is missing.
#[inline(never)]
fn load_missing(cx: &mut Cx<'_>, reqs: &[Req<'_>], entering: &str, reload: bool) -> Result<()> {
    for r in reqs {
        let env = cx.env();
        if env.hooks().source.borrow().is_none() {
            return Ok(());
        }
        if r.target == entering || is_native(r.target) {
            continue;
        }
        let loading = env.hooks().loading.borrow().iter().any(|n| **n == *r.target);
        if reload || loading || !env.find_ns(r.target).is_some_and(|n| n.loaded.get()) {
            load_ns(cx, r.target)?;
        }
    }
    Ok(())
}

/// Stack-cost units (64 B) of one file load.
const LOAD_COST: usize = 9;

/// Read and evaluate namespace `name`'s file, `.clj` first, then `.cljc`. No file: nothing
/// happens (`plan` says "Could not locate"). `*ns*` is put back on every way out; a failed load
/// leaves what it defined but not the "loaded" mark (Decision 6).
#[inline(never)]
fn load_ns(cx: &mut Cx<'_>, name: &str) -> Result<()> {
    let env = cx.env();
    {
        let loading = env.hooks().loading.borrow();
        // Clojure skips a file that requires itself.
        if loading.last().is_some_and(|n| **n == *name) {
            return Ok(());
        }
        if loading.iter().any(|n| **n == *name) {
            return Err(cyclic(&loading, name));
        }
    }
    let Some(hook) = env.hooks().source.borrow().clone() else {
        return Ok(());
    };
    let path = ns_path(name);
    let Some(text) = hook(&format!("{path}.clj")).or_else(|| hook(&format!("{path}.cljc"))) else {
        return Ok(());
    };
    mem::check(name.len() + 16)?;
    env.hooks().loading.borrow_mut().push(Name::from(name));
    let prev = env.current_ns();
    // The frames between this file's forms and the `require` that loads it (`sf_require`,
    // `load_missing`, `load_ns`: about 530 B on thumbv8m) are charged, so a deep chain of
    // requires stops with the depth error (Decision 7).
    let r = cx.deeper(LOAD_COST).and_then(|mut cx| eval_file(&mut cx, name, &text));
    env.set_current_ns(prev);
    env.hooks().loading.borrow_mut().pop();
    if r.is_err() {
        if let Some(ns) = env.find_ns(name) {
            ns.loaded.set(false);
        }
    }
    r
}

/// bb's message: `Cyclic load dependency: [ a ]->b->[ a ]` (JVM Clojure names the paths).
#[cold]
fn cyclic(loading: &[Name], name: &str) -> Error {
    let mut chain = String::new();
    for n in loading.iter().map(|n| &**n).chain([name]) {
        if !chain.is_empty() {
            chain.push_str("->");
        }
        if n == name {
            chain.push_str(&format!("[ {n} ]"));
        } else {
            chain.push_str(n);
        }
    }
    Error::Eval(format!("Cyclic load dependency: {chain}"))
}

/// Every top-level form of the file, read one at a time in the namespace current at that point.
/// The first must be `(ns <name> …)` (Decision 5).
fn eval_file(cx: &mut Cx<'_>, name: &str, text: &str) -> Result<()> {
    let mut pos = 0;
    let mut first = true;
    loop {
        let here = cx.env().current_ns().name.clone();
        let Some((form, end)) = crate::reader::read_from(text, pos, here)? else {
            break;
        };
        if first && !names_ns(&form, name) {
            break;
        }
        first = false;
        cx.eval(&form, &None)?;
        pos = end;
    }
    if first {
        let p = ns_path(name);
        return err(format!("namespace '{name}' not found after loading '/{p}'"));
    }
    Ok(())
}

/// True if `form` is `(ns name …)`.
fn names_ns(form: &Form, name: &str) -> bool {
    match form {
        Form::List(v) => matches!(
            (v.first(), v.get(1)),
            (Some(Form::Symbol(h)), Some(Form::Symbol(n))) if **h == *"ns" && **n == *name
        ),
        _ => false,
    }
}

// ---- Applying a plan --------------------------------------------------------------------------

/// What a set of specs will do to a namespace, fully resolved and checked.
struct Plan<'a> {
    aliases: Vec<(&'a str, &'a str)>,
    refers: Vec<(&'a str, Value)>,
}

/// Check every spec against `env` and resolve the refers. `ns` is the namespace the specs apply
/// to when it exists already; `entering` is its name when `ns` will make it (so a spec may name it).
fn plan<'a>(
    env: &Env,
    reqs: &[Req<'a>],
    ns: Option<&Gc<Namespace>>,
    entering: &str,
) -> Result<Plan<'a>> {
    let mut aliases = Vec::new();
    let mut refers = Vec::new();
    for r in reqs {
        let known = r.target == entering
            || is_native(r.target)
            || env.find_ns(r.target).is_some_and(|n| n.loaded.get());
        if !known {
            return err(format!("Could not locate {}", r.target));
        }
        if let Some(a) = r.alias {
            let bound = ns.and_then(|n| n.aliases.borrow().get(a).cloned());
            if let Some(old) = bound {
                if *old != *r.target {
                    return err(format!(
                        "Alias {a} already exists in namespace {entering}, aliased to {old}"
                    ));
                }
            }
            if aliases.iter().any(|&(b, t)| b == a && t != r.target) {
                return err(format!("Alias {a} already exists in this require"));
            }
            mem::reserve_exact(&mut aliases, 1)?;
            aliases.push((a, r.target));
        }
        for &sym in &r.refers {
            // `doc` `dir` `source` are macros that work everywhere: their refer is a no-op.
            if r.target == "clojure.repl" && corelib::repl::MACROS.contains(&sym) {
                continue;
            }
            let v = refer_value(env, r.target, sym)?;
            mem::reserve_exact(&mut refers, 1)?;
            refers.push((sym, v));
        }
    }
    Ok(Plan { aliases, refers })
}

/// `*ns*`: the current namespace, as its name symbol (CADR-0166 Decision 7). Not a var: a user
/// `def` of `*ns*` shadows it.
#[cold]
#[inline(never)]
fn current_ns_symbol(env: &Env) -> Value {
    Value::symbol(&env.current_ns().name)
}

/// `*ns*` and the dynamic vars of `clojure.core` (`*print-length*` …), read now; `None` for any
/// other name. Out of line: only a miss of the core rows reaches it.
#[cold]
#[inline(never)]
fn core_dynamic(env: &Env, name: &str) -> Option<Result<Value>> {
    if name == "*ns*" {
        return Some(Ok(current_ns_symbol(env)));
    }
    let var = env.core_var(name)?;
    Some(env.var_value(&var).ok_or_else(|| unresolved(name)))
}

/// The var `sym` names, as `resolve_global` finds it (`var`, `binding`, CADR-0166): a var of
/// the current namespace, a referred var, or a var of a namespace in the `Env` (by alias or
/// name). A core or native row is not a var: `None`.
pub(crate) fn find_var(env: &Env, sym: &str) -> Option<Gc<Var>> {
    find_var_in(env, &env.current_ns(), sym)
}

/// `find_var`, as seen from the namespace `ns` (`ns-resolve`).
pub(crate) fn find_var_in(env: &Env, ns: &Namespace, sym: &str) -> Option<Gc<Var>> {
    let (qual, name) = crate::value::split_ns(sym);
    let Some(qual) = qual else {
        if let Some(v) = ns.vars.borrow().get(sym) {
            return Some(v.clone());
        }
        return match ns.refers.borrow().get(sym) {
            Some(Value::Var(v)) => Some(v.clone()),
            _ => env.core_var(sym),
        };
    };
    let aliased = ns.aliases.borrow().get(qual).cloned();
    let target: &str = aliased.as_deref().unwrap_or(qual);
    if target == "clojure.core" {
        return env.core_var(name);
    }
    env.find_ns(target)?.vars.borrow().get(name).cloned()
}

pub(crate) fn refer_value(env: &Env, target: &str, sym: &str) -> Result<Value> {
    let missing = || Error::Eval(format!("{sym} does not exist"));
    if target == "clojure.core" {
        return corelib::core(sym)
            .map(|r| Value::Builtin(r.name))
            .ok_or_else(missing);
    }
    if is_native(target) {
        return corelib::native(target, sym)
            .map(|r| Value::Builtin(r.name))
            .ok_or_else(missing);
    }
    let ns = env.find_ns(target).ok_or_else(missing)?;
    let var = ns.vars.borrow().get(sym).cloned();
    var.map(Value::Var).ok_or_else(missing)
}

/// The bytes `commit` stores; the caller checks them (with any namespace it makes) in ONE
/// `mem::check` before it changes anything (§18.4).
fn plan_bytes(plan: &Plan<'_>) -> usize {
    plan.aliases
        .iter()
        .map(|(a, t)| 160 + 2 * (a.len() + t.len()))
        .chain(plan.refers.iter().map(|(s, _)| 160 + 2 * s.len()))
        .sum()
}

/// Store the plan. The room was checked by the caller.
fn commit(ns: &Gc<Namespace>, plan: Plan<'_>) {
    for (a, t) in plan.aliases {
        ns.aliases.borrow_mut().insert(a.to_string(), Name::from(t));
    }
    for (s, v) in plan.refers {
        ns.refers.borrow_mut().insert(s.to_string(), v);
    }
}

// ---- The rows ---------------------------------------------------------------------------------

/// A namespace name `ns` and `in-ns` may make: unqualified, and not one the corelib owns.
pub(crate) fn check_ns_name(name: &str) -> Result<()> {
    // A hidden name (a leading space: only a threading step can put one here, CLJ1-FRM1).
    if crate::value::split_ns(name).0.is_some() || name.starts_with(' ') {
        return err(format!("Invalid namespace name: {name}"));
    }
    if is_native(name) {
        return err(format!("Can't create namespace {name}"));
    }
    Ok(())
}

/// `(ns name doc? attr-map? (:require spec*)*)` → `nil`. See CONTRACTS §17.5 and DIVERGENCES
/// rows 73–75 for what is refused.
fn sf_ns<'f>(args: &'f [Form], cx: &mut Cx<'_>, _locals: &Locals) -> Result<Tail<'f>> {
    let Some(Form::Symbol(name)) = args.first() else {
        return err("ns requires a namespace name symbol");
    };
    check_ns_name(name)?;
    let mut rest = &args[1..];
    if let [Form::Str(_), more @ ..] = rest {
        rest = more;
    }
    if let [Form::Map(_), more @ ..] = rest {
        rest = more;
    }
    let mut items = Vec::new();
    for clause in rest {
        let Form::List(parts) = clause else {
            return err("Unsupported ns clause: expected a list such as (:require …)");
        };
        match parts.first() {
            Some(Form::Keyword(k)) if k == "require" => {
                mem::reserve_exact(&mut items, parts.len() - 1)?;
                for spec in &parts[1..] {
                    items.push(from_form(spec, 0)?);
                }
            }
            // Every core name is referred, and a `def` in the namespace wins over it: `:exclude`
            // has nothing to do (DIVERGENCES).
            Some(Form::Keyword(k)) if k == "refer-clojure" => match &parts[1..] {
                [] => {}
                [Form::Keyword(x), Form::Vector(names)]
                    if x == "exclude" && names.iter().all(|n| matches!(n, Form::Symbol(_))) => {}
                _ => return err(":refer-clojure takes only :exclude and a vector of symbols"),
            },
            Some(Form::Keyword(k)) => return err(format!("Unsupported ns directive :{k}")),
            _ => return err("Unsupported ns clause: expected a keyword first"),
        }
    }
    let (reqs, reload) = parse_specs(items)?;
    load_missing(cx, &reqs, name, reload)?;
    let env = cx.env();
    let existing = env.find_ns(name);
    let plan = plan(env, &reqs, existing.as_ref(), name)?;
    let made = if existing.is_some() {
        0
    } else {
        256 + 3 * name.len()
    };
    mem::check(made + plan_bytes(&plan))?;
    let ns = env.create_ns(name);
    commit(&ns, plan);
    cx.env().names_changed();
    ns.loaded.set(true);
    env.enter_ns(ns);
    Ok(Tail::Value(Value::Nil))
}

/// `(in-ns 'name)`: create (not loaded) and enter; `nil` (Clojure returns the namespace: row 73).
fn sf_in_ns<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let [arg] = args else {
        return Err(corelib::arity_err("in-ns", args.len()));
    };
    let v = cx.eval(arg, locals)?;
    let Value::Symbol(name) = &v else {
        return err("in-ns requires a symbol");
    };
    check_ns_name(name)?;
    let env = cx.env();
    if env.find_ns(name).is_none() {
        mem::check(256 + 3 * name.len())?;
    }
    let ns = env.create_ns(name);
    env.enter_ns(ns);
    Ok(Tail::Value(Value::Nil))
}

/// `(require 'spec …)`: the arguments are evaluated like a function's, then applied to the
/// current namespace. `nil`.
fn sf_require<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let mut vals: Vec<Value> = Vec::new();
    mem::reserve_exact(&mut vals, args.len())?;
    for a in args {
        vals.push(cx.eval(a, locals)?);
    }
    let mut items = Vec::new();
    mem::reserve_exact(&mut items, vals.len())?;
    for v in &vals {
        items.push(from_value(v, 0)?);
    }
    let (reqs, reload) = parse_specs(items)?;
    let here = cx.env().current_ns();
    load_missing(cx, &reqs, &here.name, reload)?;
    let env = cx.env();
    let ns = env.current_ns();
    let plan = plan(env, &reqs, Some(&ns), &ns.name)?;
    mem::check(plan_bytes(&plan))?;
    commit(&ns, plan);
    cx.env().names_changed();
    Ok(Tail::Value(Value::Nil))
}

#[cfg(test)]
mod tests {
    use crate::{Env, Error, mem, print, read};
    use alloc::string::String;

    fn run(env: &Env, src: &str) -> core::result::Result<String, Error> {
        mem::rearm();
        Ok(print(&crate::eval(&read(src)?, env)?))
    }

    fn eval_err(env: &Env, src: &str) -> String {
        match run(env, src) {
            Err(Error::Eval(m)) => m,
            other => panic!("{src}: {other:?}"),
        }
    }

    #[test]
    fn a_refused_ns_neither_creates_nor_enters() {
        let env = Env::new();
        assert!(eval_err(&env, "(ns bad (:require [nope]))").contains("Could not locate nope"));
        assert_eq!(&*env.current_ns().name, "user");
        assert!(env.find_ns("bad").is_none());
        for src in [
            "(ns bad (:refer-clojure :only [inc]))",
            "(ns bad (:require [clojure.string :refer :all]))",
            "(ns bad (:require [clojure.string :rename {a b}]))",
            "(ns bad (:require [clojure.string :as]))",
            "(ns bad (:require [clojure.string :as a/b]))",
            "(ns bad (:require [clojure.string :refer [a/b]]))",
            "(ns bad (:require [[a] :as x]))",
            "(ns bad (:require [clojure.string :refer [[x]]]))",
            "(ns bad (:require 1))",
            "(ns bad x)",
            "(ns a/b)",
            "(ns clojure.core)",
            "(ns clojure.string)",
            "(ns 1)",
            "(in-ns 1)",
            "(in-ns 'a/b)",
            "(in-ns)",
            "(in-ns 'a 'b)",
        ] {
            assert!(
                matches!(run(&env, src), Err(Error::Eval(_))),
                "{src}: {:?}",
                run(&env, src)
            );
        }
        assert!(env.find_ns("bad").is_none());
        assert_eq!(&*env.current_ns().name, "user");
    }

    #[test]
    fn aliases_do_not_rebind_and_vars_must_be_loaded() {
        let env = Env::new();
        run(&env, "(do (ns a) (def x 1) (ns b) (def y 2) (ns c))").unwrap();
        run(&env, "(require '[a :as q])").unwrap();
        run(&env, "(require '[a :as q])").unwrap();
        assert!(eval_err(&env, "(require '[b :as q])").contains("Alias q already exists"));
        assert_eq!(run(&env, "q/x").as_deref(), Ok("1"));
        // `in-ns` makes a namespace that is not loaded: it cannot be required until `ns` makes it.
        run(&env, "(in-ns 'bare)").unwrap();
        run(&env, "(in-ns 'c)").unwrap();
        assert!(eval_err(&env, "(require 'bare)").contains("Could not locate bare"));
        run(&env, "(ns bare)").unwrap();
        run(&env, "(in-ns 'c)").unwrap();
        run(&env, "(require 'bare)").unwrap();
    }

    #[test]
    fn two_aliases_of_one_name_in_one_call_are_refused() {
        let env = Env::new();
        run(&env, "(do (ns q) (ns q2))").unwrap();
        assert!(eval_err(&env, "(require '[q :as a] '[user :as a])").contains("Alias a"));
        assert!(env.current_ns().aliases.borrow().is_empty());
        run(&env, "(require '[q :as a] '[q :as a])").unwrap();
    }

    #[test]
    fn a_namespace_may_require_itself_and_deep_specs_are_refused() {
        let env = Env::new();
        run(&env, "(ns self (:require [self :as me]))").unwrap();
        run(&env, "(def v 3)").unwrap();
        assert_eq!(run(&env, "me/v").as_deref(), Ok("3"));
        // A vector nested too deep is an error, never a deep recursion.
        assert!(eval_err(&env, "(require '[a [b [c [d [e]]]]])").contains("too deeply"));
    }

    /// CLJ1-NS2: a call runs in the closure's namespace, and the caller's comes back on return
    /// and on error, unless the body entered another namespace itself.
    #[test]
    fn a_call_runs_in_its_closures_namespace_and_the_callers_comes_back() {
        let env = Env::new();
        run(
            &env,
            "(do (ns a) (def v :a) (defn f [] v) (defn bad [] (inc v)) (defn go [] (in-ns 'b) 1) (in-ns 'user) nil)",
        )
        .unwrap();
        run(&env, "(def v :user)").unwrap();
        assert_eq!(run(&env, "[(a/f) v]").as_deref(), Ok("[:a :user]"));
        assert_eq!(&*env.current_ns().name, "user");
        assert!(matches!(run(&env, "(a/bad)"), Err(Error::Eval(_))));
        assert_eq!(&*env.current_ns().name, "user");
        assert_eq!(run(&env, "(a/go)").as_deref(), Ok("1"));
        assert_eq!(&*env.current_ns().name, "b");
    }

    #[test]
    fn ns_forms_are_shadowable_and_the_namespace_is_reachable_by_name() {
        let env = Env::new();
        assert_eq!(run(&env, "((fn [ns] (inc ns)) 1)").as_deref(), Ok("2"));
        run(&env, "(do (def require 5) nil)").unwrap();
        assert_eq!(run(&env, "require").as_deref(), Ok("5"));
        assert_eq!(run(&env, "user/require").as_deref(), Ok("5"));
    }
}
