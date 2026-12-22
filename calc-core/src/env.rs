//! The global environment: namespaces, their vars, and the eval hooks. Contract:
//! docs/CONTRACTS.md §17.5 (moved out of `eval.rs` by clj-apps-1 T0c; frozen for the lanes, S-003).
//! `eval.rs` and `lib.rs` re-export `Env`.
use crate::mem;
use crate::value::{Gc, Name, Var};
use crate::{Value, eval};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// Cancel hook: polled every `CANCEL_EVERY` eval steps; `true` aborts the evaluation.
pub type CancelHook = Gc<dyn Fn() -> bool>;
/// Busy hook: called once per top-level evaluation, when it passes `BUSY_AFTER` steps.
pub type BusyHook = Gc<dyn Fn()>;

/// Output hook: gets the text that `println` and the others print.
pub type OutHook = Gc<dyn Fn(&str)>;

/// Source hook (CADR-0199): the text of the file at a package path (`plisp/snake/view.clj`), or
/// `None` when there is no such file. `require` calls it for a namespace that is not loaded.
pub type SourceHook = Gc<dyn Fn(&str) -> Option<String>>;
/// Where `clojure.repl/source` finds the text of a definition: (namespace, name) → its source.
pub type DefSourceHook = Gc<dyn Fn(&str, &str) -> Option<String>>;

/// Cancel poll interval, in eval steps (a power of two).
pub const CANCEL_EVERY: u32 = 256;
/// The busy hook fires when a top-level evaluation reaches this many steps.
pub const BUSY_AFTER: u32 = 2048;

/// The namespace every `Env` starts in. The prelude is interned here.
pub const USER: &str = "user";

/// The global environment: every namespace, the current one, and the hooks. Cloning an `Env`
/// shares all of it (it is a handle). `Env::default()` = `Env::new()`: one namespace, `user`, with
/// no vars; core functions are resolved from the `corelib` tables, not stored here.
#[derive(Debug, Clone)]
pub struct Env {
    inner: Gc<Inner>,
}

/// One allocation per `Env`: the hooks and the namespaces.
#[derive(Debug)]
struct Inner {
    hooks: Hooks,
    nss: RefCell<Namespaces>,
    /// Where the last error went through (`vm::Trace`).
    trace: RefCell<crate::vm::Trace>,
    /// Whether `trace` records: only while an app handler runs (`TraceScope`), the one reader of it.
    tracing: core::cell::Cell<bool>,
    /// `Env::epoch`.
    epoch: core::cell::Cell<u32>,
    /// True in an app's environment: code read there is compiled too (`vm`, CADR-0097).
    compiles: core::cell::Cell<bool>,
    /// The state of the random numbers (`corelib::random`).
    random: core::cell::Cell<u64>,
    /// True after a live edit (`vm::Slot`).
    edited: core::cell::Cell<bool>,
    /// What compiled code shares (`vm::Pool`).
    pool: Gc<RefCell<crate::vm::Pool>>,
    /// Clojure's global hierarchy (`corelib::multi`); nil until first used.
    hierarchy: RefCell<Value>,
    /// The atoms that have watches or a validator (`corelib::state`), few: a list.
    watched: RefCell<Vec<crate::corelib::state::Watched>>,
    /// The last number `gensym` gave.
    gensym: Cell<u32>,
    /// The `binding` frames, innermost last (CADR-0166): one stack, as the device has one
    /// evaluator thread.
    bindings: RefCell<Vec<(Gc<crate::value::Var>, Value)>>,
    /// The dynamic vars of `clojure.core` (CADR-0166), in the order of `CORE_VARS`.
    core_vars: [Gc<Var>; CORE_VARS.len()],
}

/// Every namespace (few: a linear list costs less heap than a map) and the current one.
#[derive(Debug)]
struct Namespaces {
    all: Vec<Gc<Namespace>>,
    current: Gc<Namespace>,
    /// How many times `ns` or `in-ns` entered a namespace (wrapping). A call that switched to
    /// its closure's namespace restores the caller's only if this has not changed (CLJ1-NS2,
    /// `ns::Home`; the B6 review's MINOR 1).
    entered: u32,
}

/// One namespace (§17.5). Made by `Env::create_ns`; `ns` (J3) marks it loaded.
#[derive(Debug)]
pub struct Namespace {
    pub name: Name,
    /// True once `ns` made it, so `require` accepts it.
    pub loaded: Cell<bool>,
    /// The vars interned here, by unqualified name.
    pub vars: RefCell<BTreeMap<Name, Gc<Var>>>,
    /// alias → namespace name (loaded or native).
    pub aliases: RefCell<BTreeMap<String, Name>>,
    /// name → `Value::Var` or `Value::Builtin`, from `:refer`.
    pub refers: RefCell<BTreeMap<String, Value>>,
}

impl Namespace {
    fn new(name: &str) -> Namespace {
        Namespace {
            name: Name::from(name),
            loaded: Cell::new(false),
            vars: RefCell::new(BTreeMap::new()),
            aliases: RefCell::new(BTreeMap::new()),
            refers: RefCell::new(BTreeMap::new()),
        }
    }
}

/// Shared by every clone of an `Env`. One step = one `eval_in` entry (or one `Cx::step`). The hot
/// path is a `Cell` increment and a mask test; the hooks are only touched every `CANCEL_EVERY`
/// steps.
#[derive(Default)]
pub(crate) struct Hooks {
    pub(crate) steps: Cell<u32>,
    pub(crate) cancel: RefCell<Option<CancelHook>>,
    pub(crate) busy: RefCell<Option<BusyHook>>,
    pub(crate) out: RefCell<Option<OutHook>>,
    /// Where `require` reads a namespace's file (CADR-0199).
    pub(crate) source: RefCell<Option<SourceHook>>,
    /// Where `source` finds a definition's text (`Env::set_def_sources`).
    pub(crate) def_sources: RefCell<Option<DefSourceHook>>,
    /// The namespaces whose files are loading, outermost first (cycle check, CADR-0199).
    pub(crate) loading: RefCell<Vec<Name>>,
    /// The text of each `with-out-str` that is running.
    pub(crate) captures: RefCell<Vec<String>>,
    /// The value being thrown, and where the text of its error is (`corelib::errors`).
    pub(crate) thrown: RefCell<Option<(usize, Value)>>,
    /// The last patterns compiled (`corelib::regexfn`).
    pub(crate) patterns: RefCell<Vec<Value>>,
    /// This instance's host functions (`host.rs`, LIB1-T4): per `Env`, never per thread (TB-16-F3).
    pub(crate) host: crate::host::Table,
}

impl core::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Hooks")
            .field("steps", &self.steps.get())
            .finish_non_exhaustive()
    }
}

/// SplitMix64's output function.
fn split_mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The names of `Inner::core_vars`, in order: the printer's vars, then the REPL's (`*1` … `*e`,
/// set by the REPL host, `Env::repl_result`), then `*repl*`.
const CORE_VARS: [&str; 8] = [
    "*print-length*",
    "*print-level*",
    "*print-namespace-maps*",
    "*1",
    "*2",
    "*3",
    "*e",
    "*repl*",
];
const PRINT_NS_MAPS: usize = 2;
const STAR1: usize = 3;
const STAR_E: usize = 6;
const REPL: usize = 7;

/// A dynamic var of `clojure.core`: its root is nil, or false for the two flags (as Clojure).
fn core_var(name: &'static str) -> Gc<Var> {
    let flag = matches!(name, "*print-namespace-maps*" | "*repl*");
    Gc::new(Var {
        ns: Name::from("clojure.core"),
        name: Name::from(name),
        root: RefCell::new(Some(if flag { Value::Bool(false) } else { Value::Nil })),
        dynamic: Cell::new(true),
        meta: Default::default(),
    })
}

impl Default for Env {
    fn default() -> Self {
        let user = Namespace::new(USER);
        user.loaded.set(true);
        let user = Gc::new(user);
        let mut all = Vec::new();
        all.push(user.clone());
        Env {
            inner: Gc::new(Inner {
                hooks: Hooks::default(),
                nss: RefCell::new(Namespaces {
                    all,
                    current: user,
                    entered: 0,
                }),
                trace: Default::default(),
                tracing: core::cell::Cell::new(false),
                epoch: core::cell::Cell::new(0),
                compiles: core::cell::Cell::new(false),
                random: core::cell::Cell::new(0),
                edited: core::cell::Cell::new(false),
                pool: Gc::default(),
                hierarchy: RefCell::new(Value::Nil),
                watched: RefCell::new(Vec::new()),
                gensym: Cell::new(0),
                bindings: RefCell::new(Vec::new()),
                core_vars: CORE_VARS.map(core_var),
            }),
        }
    }
}

impl Env {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mix `x` into the random numbers: the clock, when a person does something.
    pub(crate) fn stir(&self, x: u64) {
        self.inner.random.set(split_mix(
            self.inner.random.get().wrapping_add(0x9E37_79B9_7F4A_7C15) ^ x,
        ));
    }

    /// The next 64 random bits (SplitMix64).
    pub(crate) fn next_random(&self) -> u64 {
        let s = self.inner.random.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.inner.random.set(s);
        split_mix(s)
    }

    /// Record where errors go through, until the guard drops (which also forgets what was recorded). Only an
    /// app handler call reads the trace (`clojure_app::place`), so only it records: REPL turns, scripts and live
    /// edits pin no failed closures, whatever order they re-arm and read in.
    pub(crate) fn trace_scope(&self) -> TraceScope<'_> {
        TraceScope { env: self, prev: self.inner.tracing.replace(true) }
    }

    pub(crate) fn tracing(&self) -> bool {
        self.inner.tracing.get()
    }

    pub(crate) fn trace(&self) -> &RefCell<crate::vm::Trace> {
        &self.inner.trace
    }

    /// The global hierarchy (`derive` with two arguments), nil until first used.
    pub(crate) fn hierarchy(&self) -> &RefCell<Value> {
        &self.inner.hierarchy
    }

    /// The atoms that have watches or a validator (`corelib::state`).
    pub(crate) fn watched(&self) -> &RefCell<Vec<crate::corelib::state::Watched>> {
        &self.inner.watched
    }

    /// The next `gensym` number.
    pub(crate) fn next_gensym(&self) -> u32 {
        let n = self.inner.gensym.get().wrapping_add(1);
        self.inner.gensym.set(n);
        n
    }

    /// The dynamic var of `clojure.core` called `name` (`*print-length*` …), if there is one.
    pub(crate) fn core_var(&self, name: &str) -> Option<Gc<Var>> {
        let i = CORE_VARS.iter().position(|n| *n == name)?;
        Some(self.inner.core_vars[i].clone())
    }

    /// `*print-length*` and `*print-level*` now: a non-negative integer each, else no cap.
    pub(crate) fn print_caps(&self) -> crate::printer::Caps {
        let cap = |i: usize| match self.var_value(&self.inner.core_vars[i]) {
            Some(Value::Int(n)) if n >= 0 => Some(usize::try_from(n).unwrap_or(usize::MAX)),
            _ => None,
        };
        let ns_maps = matches!(
            self.var_value(&self.inner.core_vars[PRINT_NS_MAPS]),
            Some(v) if !matches!(v, Value::Nil | Value::Bool(false))
        );
        crate::printer::Caps { length: cap(0), level: cap(1), ns_maps }
    }

    /// Make this `Env` a REPL's, as `clojure.main/repl` does: one outermost `binding` frame for
    /// `*print-length*`, `*print-level*` (nil) and `*print-namespace-maps*` and `*repl*` (true),
    /// so `(set! *print-length* 3)` works and lasts. Once; a second call does nothing.
    pub fn enter_repl(&self) {
        if self.is_bound_now(&self.inner.core_vars[REPL]) {
            return;
        }
        let v = &self.inner.core_vars;
        let frame = [
            (v[0].clone(), Value::Nil),
            (v[1].clone(), Value::Nil),
            (v[PRINT_NS_MAPS].clone(), Value::Bool(true)),
            (v[REPL].clone(), Value::Bool(true)),
        ];
        let mut stack = self.inner.bindings.borrow_mut();
        if crate::mem::reserve(&mut stack, frame.len()).is_ok() {
            // Under every frame a form pushes: they all pop back to their own base.
            stack.splice(0..0, frame);
        }
    }

    /// A REPL printed `v`: `*3` takes `*2`, `*2` takes `*1`, `*1` takes `v` (moved, never copied).
    pub fn repl_result(&self, v: Value) {
        let v1 = &self.inner.core_vars[STAR1];
        let v2 = &self.inner.core_vars[STAR1 + 1];
        let v3 = &self.inner.core_vars[STAR1 + 2];
        let p1 = v1.root.borrow_mut().replace(v);
        let p2 = v2.root.borrow_mut().replace(p1.unwrap_or(Value::Nil));
        let p3 = v3.root.borrow_mut().replace(p2.unwrap_or(Value::Nil));
        drop(p3);
    }

    /// A REPL showed the error `e`: `*e` becomes its exception value (the one thrown, or one made
    /// for an error of the language's own). Kept as it was if `mem` refuses room for a new one.
    pub fn repl_error(&self, e: &crate::Error) {
        let ex = match crate::corelib::errors::caught(self, e) {
            Ok(x) => x,
            Err(_) => match e {
                crate::Error::StackOverflow => crate::corelib::errors::bare("StackOverflowError"),
                crate::Error::OutOfMemory => crate::corelib::errors::bare("OutOfMemoryError"),
                _ => return,
            },
        };
        let old = self.inner.core_vars[STAR_E].root.borrow_mut().replace(ex);
        drop(old);
    }

    /// `v` as a REPL prints it: `pr` under `*print-length*`, `*print-level*` and
    /// `*print-namespace-maps*`.
    pub fn print_repl(&self, v: &Value) -> alloc::string::String {
        crate::printer::print_with(v, false, self.print_caps())
    }

    /// The names of the dynamic vars of `clojure.core` (`*print-length*` … `*repl*`); `*ns*` is
    /// not a var here (CADR-0166 Decision 7).
    pub fn core_var_names() -> &'static [&'static str] {
        &CORE_VARS
    }

    /// `*1`, `*2`, `*3` (index 0 to 2): the var, whose root a REPL sets (sessions save it).
    pub fn star(&self, i: usize) -> &Gc<Var> {
        &self.inner.core_vars[STAR1 + i]
    }

    /// The `binding` frames (CADR-0166), innermost last.
    pub(crate) fn bindings(&self) -> &RefCell<Vec<(Gc<crate::value::Var>, Value)>> {
        &self.inner.bindings
    }

    /// The value of `var` now: its innermost `binding` frame when it is dynamic and bound, else
    /// its root (`None` while unbound). A var that is not dynamic costs one flag test.
    #[inline]
    pub(crate) fn var_value(&self, var: &crate::value::Var) -> Option<Value> {
        if var.dynamic.get() {
            return self.bound_value(var);
        }
        var.root.borrow().clone()
    }

    #[inline(never)]
    fn bound_value(&self, var: &crate::value::Var) -> Option<Value> {
        let frames = self.inner.bindings.borrow();
        match frames.iter().rev().find(|(v, _)| core::ptr::eq(&**v, var)) {
            Some((_, x)) => Some(x.clone()),
            None => var.root.borrow().clone(),
        }
    }

    /// Change the innermost `binding` frame of `var` to `value` (`set!`, `var-set`); `Err(value)`
    /// when no frame binds it. The old value is dropped after the stack is released.
    pub(crate) fn set_bound(&self, var: &crate::value::Var, value: Value) -> Result<(), Value> {
        let old = {
            let mut frames = self.inner.bindings.borrow_mut();
            match frames.iter_mut().rev().find(|(v, _)| core::ptr::eq(&**v, var)) {
                Some((_, x)) => core::mem::replace(x, value),
                None => return Err(value),
            }
        };
        drop(old);
        Ok(())
    }

    /// True when a `binding` frame binds `var` (`thread-bound?`).
    pub(crate) fn is_bound_now(&self, var: &crate::value::Var) -> bool {
        self.inner.bindings.borrow().iter().any(|(v, _)| core::ptr::eq(&**v, var))
    }

    pub(crate) fn hooks(&self) -> &Hooks {
        &self.inner.hooks
    }

    /// A fresh `Env` with `prelude::PRELUDE` evaluated, one form per line (CONTRACTS §14.4). A
    /// prelude form that fails to read or evaluate is a bug in the prelude, not a user error: the
    /// form is skipped (never a panic) and the tests assert that none does.
    pub fn with_prelude() -> Self {
        // A power cycle builds this `Env` while the old one is still live: start from a fresh
        // ceiling so the prelude is never refused (§18.4).
        mem::rearm();
        let env = Self::new();
        for line in crate::prelude::PRELUDE.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(form) = crate::reader::read(line) {
                let _ = eval::eval(&form, &env);
            }
        }
        env
    }

    /// Install the cancel and busy hooks (shared by all clones of this `Env`). `cancel` is called
    /// every `CANCEL_EVERY` (256) eval steps and returns `true` to abort with
    /// `Error::Eval("cancelled")`; `busy` is called once per top-level `eval`, after `BUSY_AFTER`
    /// (2048) steps. Both are held as `Gc` handles, so nothing is allocated per call. A hook must
    /// not call back into `eval` with this `Env`. The step counter resets at each top-level `eval`.
    pub fn set_hooks(&self, cancel: CancelHook, busy: BusyHook) {
        *self.inner.hooks.cancel.borrow_mut() = Some(cancel);
        *self.inner.hooks.busy.borrow_mut() = Some(busy);
    }

    /// Take both hooks out (to put them back later with `set_hooks`).
    pub(crate) fn take_hooks(&self) -> (Option<CancelHook>, Option<BusyHook>) {
        let h = &self.inner.hooks;
        (h.cancel.borrow_mut().take(), h.busy.borrow_mut().take())
    }

    /// Remove both hooks.
    pub fn clear_hooks(&self) {
        *self.inner.hooks.cancel.borrow_mut() = None;
        *self.inner.hooks.busy.borrow_mut() = None;
    }

    /// Install (or remove) the output hook, shared by all clones of this `Env` (CADR-0129). It is
    /// called with each piece of text as it is printed, and must not call back into `eval`.
    pub fn set_out(&self, out: Option<OutHook>) {
        *self.inner.hooks.out.borrow_mut() = out;
    }

    /// Install (or remove) the source hook, shared by all clones of this `Env` (CADR-0199): with
    /// one, `ns` and `require` load a namespace that is not loaded from its file. It must not call
    /// back into `eval`.
    pub fn set_source(&self, source: Option<SourceHook>) {
        *self.inner.hooks.source.borrow_mut() = source;
    }

    /// Where `clojure.repl/source` finds the text of the person's definitions: the REPL host
    /// keeps them (`editor::Defs`).
    pub fn set_def_sources(&self, hook: Option<DefSourceHook>) {
        *self.inner.hooks.def_sources.borrow_mut() = hook;
    }

    /// The text of the definition of `ns/name`, if the host kept it.
    pub(crate) fn source_of(&self, ns: &str, name: &str) -> Option<String> {
        let hook = self.inner.hooks.def_sources.borrow().clone();
        hook.and_then(|h| h(ns, name))
    }

    /// What `print` does with its text.
    pub(crate) fn print(&self, text: &str) -> crate::Result<()> {
        if let Some(c) = self.inner.hooks.captures.borrow_mut().last_mut() {
            mem::reserve_str(c, text.len())?;
            c.push_str(text);
            return Ok(());
        }
        let out = self.inner.hooks.out.borrow().clone();
        if let Some(out) = out
            && !text.is_empty()
        {
            out(text);
        }
        Ok(())
    }

    /// The var named `name` in the current namespace, if `def` has created it.
    pub fn var(&self, name: &str) -> Option<Gc<Var>> {
        self.inner
            .nss
            .borrow()
            .current
            .vars
            .borrow()
            .get(name)
            .cloned()
    }

    /// `def`: create the var in the current namespace, or re-root the existing one (same
    /// `Gc<Var>`, new value). Returns it.
    pub fn intern(&self, name: &str, value: Value) -> Gc<Var> {
        self.intern_name(&Name::from(name), value)
    }

    /// `intern`, sharing the caller's copy of the name.
    pub(crate) fn intern_name(&self, name: &Name, value: Value) -> Gc<Var> {
        if let Some(v) = self.var(name) {
            // A var that had no value hid no special form; with one it does.
            let empty = v.root.borrow_mut().replace(value).is_none();
            if empty && crate::forms::find(name).is_some() {
                self.names_changed();
            }
            return v;
        }
        let ns = self.current_ns();
        let v = Gc::new(Var {
            ns: ns.name.clone(),
            name: name.clone(),
            root: RefCell::new(Some(value)),
            dynamic: core::cell::Cell::new(false),
            meta: Default::default(),
        });
        ns.vars.borrow_mut().insert(name.clone(), v.clone());
        self.names_changed();
        v
    }

    /// The current namespace (`user` until `ns` or `in-ns` changes it).
    pub fn current_ns(&self) -> Gc<Namespace> {
        self.inner.nss.borrow().current.clone()
    }

    /// Make `ns` the current namespace.
    pub fn set_current_ns(&self, ns: Gc<Namespace>) {
        self.inner.nss.borrow_mut().current = ns;
    }

    /// `ns` / `in-ns`: make `ns` current and count the entry (`entries`), even when `ns` is
    /// already current. A call's switch to its closure's namespace uses `set_current_ns`.
    pub fn enter_ns(&self, ns: Gc<Namespace>) {
        let mut n = self.inner.nss.borrow_mut();
        n.current = ns;
        n.entered = n.entered.wrapping_add(1);
        drop(n);
        self.names_changed();
    }

    /// Changes when what a name means may have changed (a new var, refer or alias): compiled code
    /// (`vm`) holds for one value of it.
    pub fn epoch(&self) -> u32 {
        self.inner.epoch.get()
    }

    /// Exact `eval::tick` step count from the most recent top-level `eval` (PLI-349 VM bounding box).
    #[doc(hidden)]
    #[inline(always)]
    pub fn last_steps(&self) -> u32 {
        self.inner.hooks.steps.get()
    }

    /// Code read in this environment runs in the VM too, not only image code (the app host).
    pub(crate) fn compile_all(&self) {
        self.inner.compiles.set(true);
    }

    /// Code typed or loaded here (REPL, `plisp` scripts, `--eval`) runs in the VM too, as an app's code does.
    ///
    /// Marked edited too: each function compiled afterwards has a pool of its own that goes when it goes,
    /// so redefining at the REPL does not fill the shared pool, which never shrinks (as `live_eval`).
    pub fn compile_user_code(&self) {
        self.compile_all();
        self.set_edited();
    }

    /// From now on the code read here is an edit.
    pub(crate) fn set_edited(&self) {
        self.inner.edited.set(true);
    }

    pub(crate) fn edited(&self) -> bool {
        self.inner.edited.get()
    }

    pub(crate) fn compiles(&self) -> bool {
        self.inner.compiles.get()
    }

    pub(crate) fn pool(&self) -> &Gc<RefCell<crate::vm::Pool>> {
        &self.inner.pool
    }

    pub(crate) fn names_changed(&self) {
        self.inner.epoch.set(self.inner.epoch.get().wrapping_add(1));
    }

    /// How many times `enter_ns` ran (wrapping).
    pub fn entries(&self) -> u32 {
        self.inner.nss.borrow().entered
    }

    /// Put back the current namespace and the `entries` count saved before a nested load, as Clojure's
    /// `load` binds `*ns*`: an embedding host's nested eval (LIB1) leaves its caller where it was.
    pub fn restore_ns(&self, ns: Gc<Namespace>, entries: u32) {
        let mut n = self.inner.nss.borrow_mut();
        n.current = ns;
        n.entered = entries;
    }

    /// Every namespace in this `Env`, in creation order.
    pub fn namespaces(&self) -> Vec<Gc<Namespace>> {
        self.inner.nss.borrow().all.to_vec()
    }

    /// The namespace called `name`, if it exists in this `Env`.
    pub fn find_ns(&self, name: &str) -> Option<Gc<Namespace>> {
        self.inner
            .nss
            .borrow()
            .all
            .iter()
            .find(|ns| &*ns.name == name)
            .cloned()
    }

    /// Take the namespace called `name` out of this `Env` (`remove-ns`). Closures keep their home
    /// namespace alive.
    pub(crate) fn remove_ns(&self, name: &str) -> Option<Gc<Namespace>> {
        let mut nss = self.inner.nss.borrow_mut();
        let at = nss.all.iter().position(|ns| &*ns.name == name)?;
        Some(nss.all.remove(at))
    }

    /// Find or create the namespace called `name` (a new one is not `loaded`). The caller checks
    /// `mem` first when `name` is input-controlled (§18.5).
    pub fn create_ns(&self, name: &str) -> Gc<Namespace> {
        if let Some(ns) = self.find_ns(name) {
            return ns;
        }
        let ns = Gc::new(Namespace::new(name));
        self.inner.nss.borrow_mut().all.push(ns.clone());
        ns
    }
}

/// See `Env::trace_scope`.
pub(crate) struct TraceScope<'a> {
    env: &'a Env,
    prev: bool,
}

impl Drop for TraceScope<'_> {
    fn drop(&mut self) {
        self.env.inner.tracing.set(self.prev);
        if !self.prev
            && let Ok(mut t) = self.env.inner.trace.try_borrow_mut()
        {
            t.clear();
        }
    }
}
