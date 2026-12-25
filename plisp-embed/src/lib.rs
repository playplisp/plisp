//! plisp-embed: p'lisp as a library, the Lua way (LIB1; `docs/plans/lib1-1.md`).
//!
//! A program opens instances side by side ([`Plisp`]), gives each its own step budget and heap cap
//! ([`Config`]), stops any of them from another thread ([`Interrupter`]), registers host functions per
//! instance ([`HostFn`]), and passes values in and out as typed handles ([`Val`]) with EDN text for every
//! other kind (CADR-0223). The C surface is `include/plisp.h`, frozen by hand (CADR-0225, proposed); batch 2
//! wraps this crate to match it.
//!
//! **How a host function reaches its instance** (CADR-0225 §1.6). A `Plisp` is a handle to one shared
//! instance (`Rc<Inner>`, interior mutability), so every method takes `&self`, as every C call takes
//! `plisp *p`. `register` wraps the user's [`HostFn`] in a `calc_core::host::HostFn` trampoline that holds
//! a **weak** reference to its own instance (the instance owns the `Env`, the `Env` owns its host table, so
//! a strong one would be a cycle). When a script calls the host function, the trampoline upgrades the weak
//! reference, turns the `Value` arguments into handles inside an implicit frame, calls the user's function
//! with `&Plisp`, and turns the result back. No thread-local is needed here, so the crate stays `no_std`.
//! Both sides are `Fn`: a function that keeps state uses a `Cell` or `RefCell`, which keeps re-entry sound.
//!
//! **Native stack.** Recursion is limited by a count, not by the stack: a thread with less than about 224 KB
//! (release) or 2 MB (debug) of native stack aborts on a deeply recursive script instead of returning an
//! error. Run eval on a thread of at least 1 MB (release) or 8 MB (debug); measurements and an example are in
//! this crate's README.
//!
//! **Stub (LIB1-T0).** The shapes here are what the LIB1 lanes build against; bodies are `todo!()`.
//! Owners: `limits.rs` LIB1-T3, `val.rs` LIB1-T5, this file LIB1-T7 (integration).
//! Seam: `docs/integration-contracts/rt-host-contract.md`.
#![no_std]

extern crate alloc;

pub mod limits;
pub mod val;

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use core::cell::{Cell, RefCell};

pub use limits::Interrupter;

/// What `Plisp::eval_each_in_ns` returns: the values, how the call ended, the namespace after it, and whether the named
/// namespace was missing.
pub type EachResult = (alloc::vec::Vec<Val>, Result<(), Status>, String, bool);

/// A sink for printed text (`Plisp::set_out`).
pub type OutSink = alloc::rc::Rc<dyn Fn(&str)>;

/// A host's interrupt poll (`Plisp::set_poll`): true means stop the running call.
pub type OutPoll = alloc::rc::Rc<dyn Fn() -> bool>;

/// Limits for one instance. Zero means "no limit" for each field (`plisp_config` in `plisp.h`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Config {
    /// Evaluation steps per top-level [`Plisp::eval`] or [`Plisp::call`] (LIB1-T3).
    pub step_budget: u32,
    /// Bytes of heap this instance may hold (LIB1-T2; needs calc-core's metered allocator, CADR-0225).
    pub heap_cap: usize,
}

/// Why a call did not give a value. The numbers are `plisp.h`'s `PLISP_*` codes, so `Ok` is 0 and the
/// C layer passes them through unchanged.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Ok = 0,
    /// The script, or a host function, raised an error ([`Plisp::error`] says which).
    Error = 1,
    /// The call used up its step budget. The instance stays usable.
    Steps = 2,
    /// An [`Interrupter`] stopped the call. The instance stays usable.
    Interrupted = 3,
    /// The heap cap, or the heap, refused. The instance stays usable, **unless memory the host holds keeps it
    /// over its cap**: everything allocated while a call runs counts, including what a host function keeps
    /// (a cache, a `Vec` in a closure). Then every call answers `NoMem` until the host frees that memory or
    /// raises the cap ([`Plisp::set_heap_cap`]). [`Plisp::error`] says so.
    NoMem = 4,
    /// A wrong kind, a stale or foreign handle, or a frame that is not live.
    BadHandle = 5,
    /// A panic was caught at the C boundary (batch 2). Only free is left.
    Panic = 6,
}

impl Status {
    /// The status for a `plisp_status` code; an unknown code is `Error` (a host function's bad return).
    pub const fn from_code(code: i32) -> Status {
        match code {
            0 => Status::Ok,
            2 => Status::Steps,
            3 => Status::Interrupted,
            4 => Status::NoMem,
            5 => Status::BadHandle,
            6 => Status::Panic,
            _ => Status::Error,
        }
    }

    /// The `plisp_status` code.
    pub const fn code(self) -> i32 {
        self as i32
    }

    /// What a host function's `Err(status)` becomes for the script (`plisp_fn` in `plisp.h`): `NoMem`
    /// passes through, every other status is `Error`.
    pub const fn from_host(self) -> Status {
        match self {
            Status::NoMem => Status::NoMem,
            _ => Status::Error,
        }
    }
}

/// A handle to a value in one instance (`plisp_val`). Opaque: only `Val::NIL` (0) has a fixed meaning,
/// so LIB1-T5 may pack a slot, a generation and an instance tag into the bits.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Val(pub u32);

impl Val {
    pub const NIL: Val = Val(0);
}

/// A mark in the handle table (`plisp_frame`), opaque: [`Plisp::frame_pop`] releases every handle made
/// since.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Frame(pub u32);

/// What a handle holds (`plisp_kind`). Everything not listed is `Other`: use [`Plisp::print_edn`].
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Nil = 0,
    Bool = 1,
    /// An integer that fits `i64`; a larger one is `Other`.
    Int = 2,
    String = 3,
    Keyword = 4,
    Symbol = 5,
    Vector = 6,
    Map = 7,
    Other = 8,
    /// A Clojure double (CADR-0243).
    Double = 9,
}

/// Why [`Plisp::open`] failed (`plisp_open` and `plisp_open_error`): `NoMem` or `Error`, and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenError {
    pub status: Status,
    pub message: String,
}

/// A host function: the calling instance (to make and read values) and the argument handles in, one handle
/// out. `Err(Status::Error)` after [`Plisp::set_error`] is the script's error; `Err(Status::NoMem)` passes
/// through; any other `Err` is treated as `Error` ([`Status::from_host`]). Handles it makes are released
/// when it returns, except the one it returns. Inside it, `eval` and `call` on the same instance return
/// `Err(Status::Error)` until LIB1-T4 decides re-entry.
pub type HostFn = Box<dyn Fn(&Plisp, &[Val]) -> Result<Val, Status>>;

/// One instance's state, shared by its `Plisp` handle and, weakly, by its host-function trampolines.
struct Inner {
    /// The heap share (CADR-0225 §3), when a cap was asked for or the meter is installed. Declared first so
    /// that it is dropped last: everything below frees into it.
    heap: Option<calc_core::mem::Instance>,
    env: calc_core::Env,
    limits: limits::Limits,
    vals: RefCell<val::Handles>,
    error: RefCell<String>,
    /// Calls running now on this instance: 1 for a top-level `eval` or `call`, more inside host functions.
    depth: Cell<u32>,
    loader: RefCell<Option<Rc<Loader>>>,
    /// The message of a loader that refused during the running call; it wins over calc-core's "Could not locate".
    loader_error: RefCell<Option<String>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Free the instance's values while it is still the current heap instance, so they credit it.
        let _g = self.heap.as_ref().map(|h| h.enter());
        drop(core::mem::take(self.vals.get_mut()));
    }
}

/// One p'lisp instance (`plisp*`). Not `Send`: one thread at a time; [`Plisp::interrupter`] is the
/// cross-thread part. Dropping it frees the instance; an `Interrupter` may outlive it.
pub struct Plisp {
    inner: Rc<Inner>,
}

/// While it lives, the instance is the thread's current heap instance (when it has one).
type HeapGuard<'a> = Option<calc_core::mem::Entered<'a>>;

impl Plisp {
    /// A new instance with the core library loaded (`plisp_open`). `heap_cap > 0` without calc-core's heap
    /// meter installed is refused with `Status::Error` (CADR-0225 §2).
    pub fn open(config: Config) -> Result<Plisp, OpenError> {
        let metered = calc_core::mem::installed();
        if config.heap_cap > 0 && !metered {
            return Err(OpenError {
                status: Status::Error,
                message: String::from(
                    "heap_cap needs calc-core's metered allocator installed as the global allocator",
                ),
            });
        }
        let heap = if metered {
            let cap = if config.heap_cap == 0 { usize::MAX } else { config.heap_cap };
            Some(calc_core::mem::Instance::new(cap).map_err(|_| OpenError {
                status: Status::NoMem,
                message: String::from("too many instances"),
            })?)
        } else {
            None
        };
        let env = {
            let _g = heap.as_ref().map(|h| h.enter());
            calc_core::Env::with_prelude()
        };
        let limits = limits::Limits::new(config.step_budget);
        limits.install(&env);
        Ok(Plisp {
            inner: Rc::new(Inner {
                heap,
                env,
                limits,
                vals: RefCell::new(val::Handles::new()),
                error: RefCell::new(String::new()),
                depth: Cell::new(0),
                loader: RefCell::new(None),
                loader_error: RefCell::new(None),
            }),
        })
    }

    fn heap(&self) -> HeapGuard<'_> {
        self.inner.heap.as_ref().map(|h| h.enter())
    }

    fn set_err(&self, msg: String) {
        *self.inner.error.borrow_mut() = msg;
    }

    /// Run `f` as a call on this instance: the heap guard, the step budget at the outermost call only (a host
    /// function's nested call keeps counting its caller's steps), and the stop reason over calc-core's error.
    fn run(&self, f: impl FnOnce(&calc_core::Env) -> calc_core::Result<calc_core::Value>) -> Result<Val, Status> {
        let _g = self.heap();
        let i = &self.inner;
        let outer = i.depth.get() == 0;
        if outer {
            if let Err(s) = i.limits.begin() {
                self.set_err(String::from("interrupted"));
                return Err(s);
            }
            calc_core::mem::rearm();
            i.loader_error.borrow_mut().take();
        }
        // A nested call (from a host function) runs as Clojure's `load` does, with `*ns*` bound: its `ns` forms
        // do not move the caller, whose code is still running.
        let saved = (!outer).then(|| (i.env.current_ns(), i.env.entries()));
        i.depth.set(i.depth.get() + 1);
        let r = f(&i.env);
        i.depth.set(i.depth.get() - 1);
        if let Some((ns, n)) = saved {
            i.env.restore_ns(ns, n);
        }
        // Code that caught the stop and then ended still ended because of it: the host must hear that, or it leaves motors running.
        let r = match r {
            Ok(_) if outer && i.limits.stopped() => Err(calc_core::Error::Eval("cancelled".into())),
            r => r,
        };
        match r {
            Ok(v) => {
                self.set_err(String::new());
                i.vals.borrow_mut().push(v)
            }
            Err(e) => {
                let stop = if outer { i.limits.take_stop() } else { None };
                let status = stop.unwrap_or_else(|| val::status_of(&e));
                let loader_said = i.loader_error.take();
                self.set_err(match status {
                    Status::Steps => String::from("step budget used up"),
                    Status::Interrupted => String::from("interrupted"),
                    // A loader that refused (plisp_set_error) names why, instead of "Could not locate".
                    Status::NoMem => self.no_mem_message(),
                    _ => loader_said.unwrap_or_else(|| alloc::format!("{e}")),
                });
                Err(status)
            }
        }
    }

    /// Read and evaluate every form in `src`; the last value (nil for no forms) (`plisp_eval`).
    pub fn eval(&self, src: &str) -> Result<Val, Status> {
        self.run(|env| {
            let all = calc_core::read(&alloc::format!("(do {src}\n)"))?;
            let calc_core::value::Form::List(items) = all else {
                return Ok(calc_core::Value::Nil);
            };
            let mut last = calc_core::Value::Nil;
            for form in items.iter().skip(1) {
                last = calc_core::eval(form, env)?;
            }
            Ok(last)
        })
    }

    /// Evaluate `src` in namespace `ns` (an editor's session) and put the instance's own namespace back
    /// afterwards; the namespace the code ended in is returned with the result. For nREPL.
    pub fn eval_in_ns(&self, ns: Option<&str>, src: &str) -> (Result<Val, Status>, String) {
        let env = &self.inner.env;
        let (prev, entries) = (env.current_ns(), env.entries());
        let enter = match ns {
            Some(n) if !n.is_empty() && n.chars().all(|c| !c.is_whitespace() && !"()'\"".contains(c)) => {
                alloc::format!("(in-ns '{n}) ")
            }
            _ => String::new(),
        };
        let r = self.eval(&alloc::format!("{enter}{src}"));
        let after = alloc::string::ToString::to_string(&*env.current_ns().name);
        env.restore_ns(prev, entries);
        (r, after)
    }

    /// As [`Plisp::eval_in_ns`], but with the value of every top-level form that finished, in order, as nREPL sends
    /// them (one `value` per form). When a form fails, the values before it are returned with its status, and the
    /// forms after it do not run. No forms give no values. A `ns` that does not exist runs nothing and sets the last
    /// field (checked inside the same call, so a pending interrupt or the step budget still applies to the code).
    pub fn eval_each_in_ns(&self, ns: Option<&str>, src: &str) -> EachResult {
        let env = &self.inner.env;
        let (prev, entries) = (env.current_ns(), env.entries());
        // Enter the namespace inside the same call as the code, so a pending interrupt or the step budget applies to
        // the code and not to a helper eval that would swallow it.
        let enter = match ns {
            Some(n) if !n.is_empty() && n.chars().all(|c| !c.is_whitespace() && !"()'\"".contains(c)) => {
                alloc::format!("(in-ns '{n}) ")
            }
            _ => String::new(),
        };
        let skip = usize::from(!enter.is_empty());
        let done = RefCell::new(alloc::vec::Vec::new());
        let missing = Cell::new(false);
        let r = self.run(|env| {
            if let Some(n) = ns
                && (enter.is_empty() || !env.namespaces().iter().any(|x| &*x.name == n))
            {
                missing.set(true);
                return Ok(calc_core::Value::Nil);
            }
            let all = calc_core::read(&alloc::format!("(do {enter}{src}\n)"))?;
            let calc_core::value::Form::List(items) = all else {
                return Ok(calc_core::Value::Nil);
            };
            for (i, form) in items.iter().skip(1).enumerate() {
                let v = match calc_core::eval(form, env) {
                    Ok(v) => v,
                    Err(e) => {
                        // A stop by interrupt or step budget is not an exception of the code: `*e` stays.
                        if !self.inner.limits.stopped() {
                            env.repl_error(&e);
                        }
                        return Err(e);
                    }
                };
                // `*1` to `*3` as a REPL keeps them (the namespace form in front of the code is not a result).
                if i >= skip {
                    env.repl_result(v.clone());
                }
                done.borrow_mut().push(v);
            }
            Ok(calc_core::Value::Nil)
        });
        // The namespace the code ended in, but only if the `in-ns` in front of it ran: a read error, an interrupt or a
        // missing namespace stops before it, and the caller's namespace stays what it was.
        let entered = enter.is_empty() || !done.borrow().is_empty();
        let after = match ns {
            Some(n) if !entered => alloc::string::ToString::to_string(n),
            _ => alloc::string::ToString::to_string(&*env.current_ns().name),
        };
        env.restore_ns(prev, entries);
        let mut vals = alloc::vec::Vec::new();
        for v in done.into_inner().into_iter().skip(skip) {
            match self.inner.vals.borrow_mut().push(v) {
                Ok(h) => vals.push(h),
                Err(_) => break,
            }
        }
        (vals, r.map(|_| ()), after, missing.get())
    }

    /// The name of the instance's current namespace, read without running any code (so it cannot consume a pending
    /// interrupt).
    pub fn current_ns_name(&self) -> String {
        alloc::string::ToString::to_string(&*self.inner.env.current_ns().name)
    }

    /// Call the function `f` with `args` (`plisp_call`).
    pub fn call(&self, f: Val, args: &[Val]) -> Result<Val, Status> {
        let (fv, mut av) = {
            let vals = self.inner.vals.borrow();
            let fv = vals.get(f)?.clone();
            let mut av = alloc::vec::Vec::new();
            av.try_reserve(args.len()).map_err(|_| Status::NoMem)?;
            for a in args {
                av.push(vals.get(*a)?.clone());
            }
            (fv, av)
        };
        self.run(|env| calc_core::Cx::new(env).call(&fv, &mut av))
    }

    /// Install (or remove) the sink for text that p'lisp code prints (`println`, `print`, ...). It runs on the
    /// evaluating thread, once per piece of text, and must not call back into the instance. With none, printed text
    /// is dropped. The nREPL adapter uses it to send `out` replies.
    pub fn set_out(&self, out: Option<OutSink>) {
        self.inner.env.set_out(out);
    }

    /// Install (or remove) a poll for an interrupt that comes by another channel than `Interrupter`, such as a request
    /// on a socket. It runs on the evaluating thread at every cancel check (every 256 steps) and must be cheap, and
    /// must not call back into the instance. When it returns true the call stops with `Status::Interrupted`.
    pub fn set_poll(&self, poll: Option<OutPoll>) {
        self.inner.limits.set_poll(poll);
    }

    /// For a host function that waits: true when a stop was asked for (by `Interrupter` or the poll). The function should then
    /// return `Err(Status::Interrupted)` at once; the call ends as interrupted.
    pub fn interrupt_wanted(&self) -> bool {
        self.inner.limits.interrupt_wanted()
    }

    /// True once the running call has been told to stop and is on its way out (code that catches errors can still run a few steps).
    pub fn stopping(&self) -> bool {
        self.inner.limits.stopped()
    }

    /// A handle any thread may use to stop this instance's running call (`plisp_interrupter_get`).
    pub fn interrupter(&self) -> Interrupter {
        self.inner.limits.interrupter()
    }

    /// Why the last call did not succeed; empty after a success (`plisp_error`).
    pub fn error(&self) -> String {
        self.inner.error.borrow().clone()
    }

    /// From inside a host function: the message that goes with its `Err(Status::Error)` (`plisp_set_error`).
    pub fn set_error(&self, msg: &str) {
        self.set_err(String::from(msg));
    }

    /// Define the var `ns/name` in this instance only (`plisp_register`). Again replaces it.
    pub fn register(&self, ns: &str, name: &str, f: HostFn) -> Result<(), Status> {
        let weak = Rc::downgrade(&self.inner);
        let label = alloc::format!("{ns}/{name}");
        let tramp: calc_core::host::HostFn = calc_core::value::Gc::new(
            move |args: &mut [calc_core::Value]| -> calc_core::Result<calc_core::Value> {
                let Some(inner) = weak.upgrade() else {
                    return Err(calc_core::Error::Eval(alloc::format!("{label}: its instance is gone")));
                };
                let p = Plisp { inner };
                let frame = p.inner.vals.borrow_mut().begin_call().map_err(|_| calc_core::Error::OutOfMemory)?;
                let mut hs = alloc::vec::Vec::new();
                for a in args.iter() {
                    let pushed = p.inner.vals.borrow_mut().push(a.clone());
                    match pushed {
                        Ok(h) => hs.push(h),
                        Err(_) => {
                            // Give back the floor and the handles made so far: the instance stays usable.
                            let _ = p.inner.vals.borrow_mut().end_call(frame, Val::NIL);
                            return Err(calc_core::Error::OutOfMemory);
                        }
                    }
                }
                p.set_err(String::new());
                let r = f(&p, &hs);
                let out = match r {
                    Ok(h) => {
                        let mut vals = p.inner.vals.borrow_mut();
                        let v = vals.get(h).cloned();
                        let _ = vals.end_call(frame, Val::NIL);
                        v.map_err(|_| calc_core::Error::Eval(alloc::format!("{label}: returned a bad handle")))
                    }
                    Err(s) => {
                        let _ = p.inner.vals.borrow_mut().end_call(frame, Val::NIL);
                        match s.from_host() {
                            Status::NoMem => Err(calc_core::Error::OutOfMemory),
                            _ => {
                                let msg = p.error();
                                Err(calc_core::Error::Eval(if msg.is_empty() {
                                    alloc::format!("{label} failed")
                                } else {
                                    msg
                                }))
                            }
                        }
                    }
                };
                out
            },
        );
        let _g = self.heap();
        calc_core::host::register(&self.inner.env, ns, name, tramp).map(|_| ()).map_err(|e| {
            let status = val::status_of(&e);
            self.set_err(if status == Status::NoMem { self.no_mem_message() } else { alloc::format!("{e}") });
            status
        })
    }

    /// Mark the handle table (`plisp_frame_push`).
    pub fn frame_push(&self) -> Frame {
        self.inner.vals.borrow_mut().mark().unwrap_or(Frame(0))
    }

    /// Release every handle made since `f` (`plisp_frame_pop`). `BadHandle` if `f` is not live, or, inside a
    /// host function, was made before it started.
    pub fn frame_pop(&self, f: Frame) -> Result<(), Status> {
        let _g = self.heap();
        self.inner.vals.borrow_mut().release(f)
    }

    fn with_vals<T>(&self, f: impl FnOnce(&mut val::Handles) -> Result<T, Status>) -> Result<T, Status> {
        let _g = self.heap();
        f(&mut self.inner.vals.borrow_mut())
    }

    // ---- typed constructors (CADR-0223) ---------------------------------------------------------------

    pub fn bool(&self, b: bool) -> Result<Val, Status> {
        self.with_vals(|v| v.bool(b))
    }

    pub fn int(&self, i: i64) -> Result<Val, Status> {
        self.with_vals(|v| v.int(i))
    }

    pub fn string(&self, s: &str) -> Result<Val, Status> {
        self.with_vals(|v| v.string(s))
    }

    /// The name without its colon; `"ns/name"` makes a qualified keyword.
    pub fn keyword(&self, name: &str) -> Result<Val, Status> {
        self.with_vals(|v| v.keyword(name))
    }

    pub fn symbol(&self, name: &str) -> Result<Val, Status> {
        self.with_vals(|v| v.symbol(name))
    }

    pub fn vector(&self, items: &[Val]) -> Result<Val, Status> {
        self.with_vals(|v| v.vector(items))
    }

    /// A later duplicate key wins.
    pub fn map(&self, pairs: &[(Val, Val)]) -> Result<Val, Status> {
        self.with_vals(|v| v.map(pairs))
    }

    // ---- typed accessors --------------------------------------------------------------------------------

    pub fn kind_of(&self, v: Val) -> Result<Kind, Status> {
        self.inner.vals.borrow().kind_of(v)
    }

    pub fn to_bool(&self, v: Val) -> Result<bool, Status> {
        self.inner.vals.borrow().to_bool(v)
    }

    pub fn to_int(&self, v: Val) -> Result<i64, Status> {
        self.inner.vals.borrow().to_int(v)
    }

    pub fn to_string(&self, v: Val) -> Result<String, Status> {
        self.inner.vals.borrow().to_string(v)
    }

    pub fn to_name(&self, v: Val) -> Result<String, Status> {
        self.inner.vals.borrow().to_name(v)
    }

    pub fn count(&self, coll: Val) -> Result<usize, Status> {
        self.inner.vals.borrow().count(coll)
    }

    pub fn nth(&self, vec: Val, i: usize) -> Result<Val, Status> {
        self.with_vals(|v| v.nth(vec, i))
    }

    pub fn get(&self, map: Val, key: Val) -> Result<Val, Status> {
        self.with_vals(|v| v.map_get(map, key))
    }

    pub fn entry(&self, map: Val, i: usize) -> Result<(Val, Val), Status> {
        self.with_vals(|v| v.entry(map, i))
    }

    // ---- doubles and the package loader (CADR-0243; LIB1-C2 and LIB1-C4 build them) -------------------

    /// A Clojure double (`plisp_double`).
    pub fn double(&self, d: f64) -> Result<Val, Status> {
        self.with_vals(|v| v.double(d))
    }

    /// A vector of doubles (`plisp_doubles`): a Vector3, a Quaternion, a Color in one call.
    pub fn doubles(&self, xs: &[f64]) -> Result<Val, Status> {
        self.with_vals(|v| v.doubles(xs))
    }

    /// A double, or an integer that fits, as `f64` (`plisp_to_double`).
    pub fn to_double(&self, v: Val) -> Result<f64, Status> {
        self.inner.vals.borrow().to_double(v)
    }

    /// A vector of numbers into `buf`; the count. `buf` too short: `Err(Status::Error)`, and
    /// [`Plisp::count`] gives the size needed (`plisp_to_doubles`).
    pub fn to_doubles(&self, v: Val, buf: &mut [f64]) -> Result<usize, Status> {
        self.inner.vals.borrow().to_doubles(v, buf)
    }

    /// Where `require` gets a namespace's source (`plisp_set_loader`); `None` clears it. The loader returns
    /// `Ok(Some(source))`, `Ok(None)` when it has none, or `Err(message)`.
    pub fn set_loader(&self, f: Option<Loader>) -> Result<(), Status> {
        let Some(f) = f else {
            *self.inner.loader.borrow_mut() = None;
            self.inner.env.set_source(None);
            return Ok(());
        };
        let f = Rc::new(f);
        *self.inner.loader.borrow_mut() = Some(f.clone());
        let weak = Rc::downgrade(&self.inner);
        // calc-core asks for a file, `game/vec_math.clj` then `.cljc`; the loader is asked once, for the
        // namespace `game.vec-math`.
        self.inner.env.set_source(Some(calc_core::value::Gc::new(move |path: &str| {
            let stem = path.strip_suffix(".clj")?;
            let ns: String = stem.chars().map(|c| match c {
                '/' => '.',
                '_' => '-',
                c => c,
            }).collect();
            let inner = weak.upgrade()?;
            let p = Plisp { inner };
            match f(&p, &ns) {
                Ok(src) => src,
                Err(msg) => {
                    *p.inner.loader_error.borrow_mut() = Some(msg);
                    None
                }
            }
        })));
        Ok(())
    }

    /// Read one EDN form as a value, not evaluated (`plisp_read_edn`).
    pub fn read_edn(&self, s: &str) -> Result<Val, Status> {
        self.with_vals(|v| v.read_edn(s))
    }

    /// Print a value as EDN text (`plisp_print_edn`).
    pub fn print_edn(&self, v: Val) -> Result<String, Status> {
        self.inner.vals.borrow().print_edn(v)
    }

    /// The steps the last top-level call used, as the hook counted them (multiples of 256). For tests.
    pub fn steps_used(&self) -> u32 {
        self.inner.limits.used()
    }

    /// The message for `NoMem`. When the instance holds more than its cap, the memory is not the script's: a host
    /// function kept it, and every call refuses until it is freed or the cap is raised.
    fn no_mem_message(&self) -> String {
        match self.inner.heap.as_ref() {
            Some(h) if h.in_use() > h.cap() => alloc::format!(
                "out of memory: this instance holds {} bytes, over its heap cap of {}. Memory a host function keeps \
                 counts against the cap: free it, or raise the heap cap",
                h.in_use(),
                h.cap()
            ),
            Some(h) if h.cap() != usize::MAX => {
                alloc::format!(
                    "out of memory: the heap cap of {} bytes (this instance holds {} now)",
                    h.cap(),
                    h.in_use()
                )
            }
            _ => String::from("out of memory"),
        }
    }

    /// Change the heap cap (0 = no cap). Bytes already held stay; calls refuse again only past the new cap. A host
    /// whose instance answers `NoMem` to everything because the host itself holds memory can free it, or raise
    /// the cap here. Without calc-core's metered allocator there is no cap to change: `Err(Status::Error)`.
    pub fn set_heap_cap(&self, cap: usize) -> Result<(), Status> {
        match self.inner.heap.as_ref() {
            Some(h) => {
                h.set_cap(if cap == 0 { usize::MAX } else { cap });
                Ok(())
            }
            None => Err(Status::Error),
        }
    }

    /// Live bytes charged to this instance, when calc-core's meter is installed (0 otherwise).
    pub fn heap_in_use(&self) -> usize {
        self.inner.heap.as_ref().map_or(0, |h| h.in_use())
    }
}

/// A package loader (`plisp_loader`, CADR-0243): the namespace name in, its source out.
pub type Loader = Box<dyn Fn(&Plisp, &str) -> Result<Option<String>, String>>;

/// The C layer's copy-out rule (`plisp.h`, "Copy-out strings"): how many bytes of `text` to write into a
/// buffer of `cap` bytes, leaving room for the NUL and never cutting a code point. 0 when `cap` is 0.
pub fn copy_out_len(text: &str, cap: usize) -> usize {
    if cap == 0 {
        return 0;
    }
    let mut n = text.len().min(cap - 1);
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_codes_match_plisp_h() {
        let all = [
            (Status::Ok, 0),
            (Status::Error, 1),
            (Status::Steps, 2),
            (Status::Interrupted, 3),
            (Status::NoMem, 4),
            (Status::BadHandle, 5),
            (Status::Panic, 6),
        ];
        for (s, code) in all {
            assert_eq!(s.code(), code);
            assert_eq!(Status::from_code(code), s);
        }
        assert_eq!(Status::from_code(99), Status::Error);
        assert_eq!(Val::NIL, Val(0));
    }

    #[test]
    fn a_host_status_other_than_nomem_is_an_error() {
        assert_eq!(Status::NoMem.from_host(), Status::NoMem);
        for s in [
            Status::Ok,
            Status::Steps,
            Status::Interrupted,
            Status::BadHandle,
            Status::Panic,
        ] {
            assert_eq!(s.from_host(), Status::Error);
        }
    }

    #[test]
    fn copy_out_never_cuts_a_code_point() {
        let s = "aé€"; // 1 + 2 + 3 bytes
        assert_eq!(copy_out_len(s, 0), 0);
        assert_eq!(copy_out_len(s, 1), 0);
        assert_eq!(copy_out_len(s, 2), 1);
        assert_eq!(copy_out_len(s, 3), 1); // 'é' needs 2 bytes and the NUL 1
        assert_eq!(copy_out_len(s, 4), 3);
        assert_eq!(copy_out_len(s, 6), 3);
        assert_eq!(copy_out_len(s, 7), 6);
        assert_eq!(copy_out_len(s, 100), 6);
    }

    /// The header is the frozen C surface: each Rust code above appears there with the same number.
    #[test]
    fn plisp_h_carries_the_same_codes() {
        let h = include_str!("../include/plisp.h");
        for line in [
            "#define PLISP_OK          0",
            "#define PLISP_ERROR       1",
            "#define PLISP_STEPS       2",
            "#define PLISP_INTERRUPTED 3",
            "#define PLISP_NOMEM       4",
            "#define PLISP_BAD_HANDLE  5",
            "#define PLISP_PANIC       6",
            "#define PLISP_NIL ((plisp_val)0)",
            "#define PLISP_K_NIL     0",
            "#define PLISP_K_BOOL    1",
            "#define PLISP_K_INT     2",
            "#define PLISP_K_STRING  3",
            "#define PLISP_K_KEYWORD 4",
            "#define PLISP_K_SYMBOL  5",
            "#define PLISP_K_VECTOR  6",
            "#define PLISP_K_MAP     7",
            "#define PLISP_K_OTHER   8",
            "#define PLISP_K_DOUBLE  9",
        ] {
            assert!(h.contains(line), "plisp.h lacks `{line}`");
        }
        assert_eq!(Kind::Other as i32, 8);
        assert_eq!(Kind::Map as i32, 7);
        assert_eq!(Kind::Double as i32, 9);
    }
}
