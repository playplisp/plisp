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
use core::cell::RefCell;

pub use limits::Interrupter;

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
    /// The heap cap, or the heap, refused. The instance stays usable.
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
    _env: calc_core::Env,
    _limits: limits::Limits,
    _vals: RefCell<val::Handles>,
    _hosts: RefCell<alloc::vec::Vec<HostFn>>,
    _error: RefCell<String>,
}

/// One p'lisp instance (`plisp*`). Not `Send`: one thread at a time; [`Plisp::interrupter`] is the
/// cross-thread part. Dropping it frees the instance; an `Interrupter` may outlive it.
pub struct Plisp {
    _inner: Rc<Inner>,
}

impl Plisp {
    /// A new instance with the core library loaded (`plisp_open`). `heap_cap > 0` without calc-core's heap
    /// meter installed is refused with `Status::Error` (CADR-0225 §2).
    pub fn open(config: Config) -> Result<Plisp, OpenError> {
        let _ = config;
        todo!("LIB1-T7")
    }

    /// Read and evaluate every form in `src`; the last value (nil for no forms) (`plisp_eval`).
    pub fn eval(&self, src: &str) -> Result<Val, Status> {
        let _ = src;
        todo!("LIB1-T7")
    }

    /// Call the function `f` with `args` (`plisp_call`).
    pub fn call(&self, f: Val, args: &[Val]) -> Result<Val, Status> {
        let _ = (f, args);
        todo!("LIB1-T7")
    }

    /// A handle any thread may use to stop this instance's running call (`plisp_interrupter_get`).
    pub fn interrupter(&self) -> Interrupter {
        todo!("LIB1-T7")
    }

    /// Why the last call did not succeed; empty after a success (`plisp_error`).
    pub fn error(&self) -> String {
        todo!("LIB1-T7")
    }

    /// From inside a host function: the message that goes with its `Err(Status::Error)` (`plisp_set_error`).
    pub fn set_error(&self, msg: &str) {
        let _ = msg;
        todo!("LIB1-T7")
    }

    /// Define the var `ns/name` in this instance only (`plisp_register`). Again replaces it.
    pub fn register(&self, ns: &str, name: &str, f: HostFn) -> Result<(), Status> {
        let _ = (ns, name, f);
        todo!("LIB1-T7")
    }

    /// Mark the handle table (`plisp_frame_push`).
    pub fn frame_push(&self) -> Frame {
        todo!("LIB1-T7")
    }

    /// Release every handle made since `f` (`plisp_frame_pop`). `BadHandle` if `f` is not live, or, inside a
    /// host function, was made before it started.
    pub fn frame_pop(&self, f: Frame) -> Result<(), Status> {
        let _ = f;
        todo!("LIB1-T7")
    }

    // ---- typed constructors (CADR-0223) ---------------------------------------------------------------

    pub fn bool(&self, b: bool) -> Result<Val, Status> {
        let _ = b;
        todo!("LIB1-T7")
    }

    pub fn int(&self, i: i64) -> Result<Val, Status> {
        let _ = i;
        todo!("LIB1-T7")
    }

    pub fn string(&self, s: &str) -> Result<Val, Status> {
        let _ = s;
        todo!("LIB1-T7")
    }

    /// The name without its colon; `"ns/name"` makes a qualified keyword.
    pub fn keyword(&self, name: &str) -> Result<Val, Status> {
        let _ = name;
        todo!("LIB1-T7")
    }

    pub fn symbol(&self, name: &str) -> Result<Val, Status> {
        let _ = name;
        todo!("LIB1-T7")
    }

    pub fn vector(&self, items: &[Val]) -> Result<Val, Status> {
        let _ = items;
        todo!("LIB1-T7")
    }

    /// Key, value pairs; a later duplicate key wins.
    pub fn map(&self, pairs: &[(Val, Val)]) -> Result<Val, Status> {
        let _ = pairs;
        todo!("LIB1-T7")
    }

    // ---- typed accessors (wrong kind = BadHandle) -----------------------------------------------------

    pub fn kind_of(&self, v: Val) -> Result<Kind, Status> {
        let _ = v;
        todo!("LIB1-T7")
    }

    pub fn to_bool(&self, v: Val) -> Result<bool, Status> {
        let _ = v;
        todo!("LIB1-T7")
    }

    pub fn to_int(&self, v: Val) -> Result<i64, Status> {
        let _ = v;
        todo!("LIB1-T7")
    }

    pub fn to_string(&self, v: Val) -> Result<String, Status> {
        let _ = v;
        todo!("LIB1-T7")
    }

    /// A keyword's or a symbol's name, without the colon, namespace included.
    pub fn to_name(&self, v: Val) -> Result<String, Status> {
        let _ = v;
        todo!("LIB1-T7")
    }

    /// Items of a vector, or entries of a map.
    pub fn count(&self, coll: Val) -> Result<usize, Status> {
        let _ = coll;
        todo!("LIB1-T7")
    }

    pub fn nth(&self, vec: Val, i: usize) -> Result<Val, Status> {
        let _ = (vec, i);
        todo!("LIB1-T7")
    }

    /// The value at `key`; nil when absent.
    pub fn get(&self, map: Val, key: Val) -> Result<Val, Status> {
        let _ = (map, key);
        todo!("LIB1-T7")
    }

    /// Entry `i` of a map, in the map's own order.
    pub fn entry(&self, map: Val, i: usize) -> Result<(Val, Val), Status> {
        let _ = (map, i);
        todo!("LIB1-T7")
    }

    // ---- EDN for every other kind ---------------------------------------------------------------------

    /// Read one EDN form as a value, not evaluated (`plisp_read_edn`).
    pub fn read_edn(&self, s: &str) -> Result<Val, Status> {
        let _ = s;
        todo!("LIB1-T7")
    }

    // ---- doubles and the package loader (CADR-0243; LIB1-C2 and LIB1-C4 build them) -------------------

    /// A Clojure double (`plisp_double`).
    pub fn double(&self, d: f64) -> Result<Val, Status> {
        let _ = d;
        todo!("LIB1-C4")
    }

    /// A vector of doubles (`plisp_doubles`).
    pub fn doubles(&self, xs: &[f64]) -> Result<Val, Status> {
        let _ = xs;
        todo!("LIB1-C4")
    }

    /// A double, or an integer that fits, as `f64` (`plisp_to_double`).
    pub fn to_double(&self, v: Val) -> Result<f64, Status> {
        let _ = v;
        todo!("LIB1-C4")
    }

    /// A vector of numbers into `buf`; the count. `buf` too short: `Err(Status::Error)`, and
    /// [`Plisp::count`] gives the size needed (`plisp_to_doubles`).
    pub fn to_doubles(&self, v: Val, buf: &mut [f64]) -> Result<usize, Status> {
        let _ = (v, buf);
        todo!("LIB1-C4")
    }

    /// Where `require` gets a namespace's source (`plisp_set_loader`); `None` clears it. The loader returns
    /// `Ok(Some(source))`, `Ok(None)` when it has none, or `Err(message)`.
    pub fn set_loader(&self, f: Option<Loader>) -> Result<(), Status> {
        let _ = f;
        todo!("LIB1-C4")
    }

    /// Print a value as EDN text (`plisp_print_edn`).
    pub fn print_edn(&self, v: Val) -> Result<String, Status> {
        let _ = v;
        todo!("LIB1-T7")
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
