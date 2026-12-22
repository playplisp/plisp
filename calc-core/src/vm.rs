//! The register VM for function bodies (`docs/design/bytecode-vm-memo.md`, V1). A closure whose
//! body is in a code image, or that runs in an app (installed code and live edits too, CADR-0097),
//! is compiled the first time it runs; code typed at the REPL, in `plisp` scripts and in `calc-host` is too
//! (`Env::compile_user_code`, CADR-0334). A form the compiler does not know becomes
//! a `Tree` op: the tree evaluator runs it over a frame made from the registers in scope. A `fn`
//! in such a body is a `Site`: its code is parsed, cleared and compiled once, and each closure made
//! there has one flat frame of the locals it names, read by index (`Up`). A pattern is bound by
//! `destructure::bind`, as in the tree evaluator, into the registers of its names.
//!
//! **Code words in flash** (V4b): a function compiles at its first call, on the device too. Code
//! words name pool entries by a number local to the function (`link`), so they are the same
//! wherever the function runs. If `vm_code.rs` (made on the host from the baked games) holds the
//! same words, the heap copy is dropped and the function runs them from flash. A table that does
//! not match costs heap only, never a wrong result.
//!
//! What must match the tree evaluator, and how:
//! - **Names** (§17.5): a var is read through its root at each use. Which var or core row a name
//!   means is fixed at compile time for one `Env::epoch`, which any new var, refer, alias or
//!   `in-ns` changes. A call after a change compiles again; a function that is running looks the
//!   name up (`Var`, `Core`). Which special form a head means is fixed for the whole call.
//! - **Locals clearing** (CADR-0065): `( clear x)` moves the register out; no temporary keeps a
//!   value past its use; a `Tree` that holds the last use of a local takes it. A pass over the
//!   code words (`last_uses`) then moves every other register at its last read, which the form
//!   analysis cannot do for a `cond` or `case` branch (a program may redefine those names; here
//!   the form is fixed for the call). So a collection is unshared when a core function gets it,
//!   and `assoc` and `conj` can change it in place.
//! - **Memory** (§18): every allocation goes through `mem`; a refusal while compiling leaves the
//!   function to the tree evaluator.
//! - **Depth** (§11.3): the `COST_` constants below are measured frames.
use crate::corelib::{self, CoreFn};
use crate::eval::{self, Flow};
use crate::forms;
use crate::value::{Arity, Closure, Frame, Gc, Locals, Name, Slice, Text, Var, param_name};
use crate::{Env, Error, Form, Result, Value, mem};
use alloc::boxed::Box;
use alloc::rc::Weak;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A register. A function that needs more than 254 stays with the tree evaluator.
type R = u8;
/// A place in `Proto::ops`.
type Pc = u16;

/// What the compiled functions of one `Env` share: each constant, var, name and core row once.
/// Code names them by index.
#[derive(Default)]
pub struct Pool {
    consts: Vec<Value>,
    /// Weak: a var's function holds this code, so a strong count would be a cycle that keeps a
    /// closed app's whole environment alive.
    vars: Vec<(Weak<Var>, Text)>,
    globals: Vec<Text>,
    rows: Vec<&'static CoreFn>,
    /// Nil-filled register buffers that calls inside a running call reuse, so a call costs no
    /// allocation (`run`). Freed when the outermost call returns: nothing stays at rest.
    spare: Vec<Vec<Value>>,
    /// How many `run`s are on the stack.
    active: u32,
}

/// At most this many spare register buffers, of at most `SPARE_REGS` registers each.
const SPARE: usize = 16;
const SPARE_REGS: usize = 32;

// What `run` charges for what it calls, in 64-byte units: thumbv8m release frames, 2026-11-23:
// `run` 328, `tree` 136, `call_value` 16, `call_closure` 128, `call_other` 76, a core row at most
// `eval::BUILTIN_FRAME` (192). The caller's charge covers the frames down to `call_closure`.
/// A closure: `run` 240 + `call_value` 16 + `call_closure` 120 = 376 B, measured on thumbv8m, rustc 1.99.0
/// (prologues, 2026-12-17). Six units are 384 B. The old 8 units (a tree call's rate) held `run` at 328 B.
const COST_FN: usize = 6;
/// Any other callable: `run` + `call_value` + `call_other` + a row = 612 B.
const COST_OTHER: usize = 10;
/// A core row called directly: `run` + the row = 520 B.
const COST_ROW: usize = 9;
/// A pattern's `:or` default or key: `run` + `bind` 168 + `destructure::bind` (at most 328 B, `destructure.rs`) = 824 B.
const COST_PAT: usize = 13;
/// `core_moved`'s own frame, 136 B.
const COST_MOVED: usize = 3;
/// A tree: `run` + `tree` = 464 B.
const COST_TREE: usize = 8;
/// How deep a form may nest before the compiler leaves it to the tree evaluator: the compiler
/// recurses once a level, about 450 B, at any eval depth.
const MAX_NEST: usize = 24;

/// Which closures run in the VM: `IMAGES` (the product: image code, and all code of an app), or for the tests that compare the two
/// evaluators `ALL` (every closure that can be compiled) or `OFF`.
pub static MODE: portable_atomic::AtomicU8 = portable_atomic::AtomicU8::new(IMAGES);
pub const IMAGES: u8 = 0;
pub const ALL: u8 = 1;
pub const OFF: u8 = 2;

/// Toggle for the compile-time unboxed speculative `i64` loop lane (`PLI-349` Phase 3).
#[doc(hidden)]
pub static UNBOXED: portable_atomic::AtomicBool = portable_atomic::AtomicBool::new(true);

#[cfg(not(target_os = "none"))]
static UNBOXED_ENTRIES: portable_atomic::AtomicUsize = portable_atomic::AtomicUsize::new(0);
#[cfg(not(target_os = "none"))]
static UNBOXED_DEOPTS: portable_atomic::AtomicUsize = portable_atomic::AtomicUsize::new(0);
#[cfg(not(target_os = "none"))]
static UNBOXED_EXITS: portable_atomic::AtomicUsize = portable_atomic::AtomicUsize::new(0);

/// Host-only counters for unboxed loop `(entries, deopts, exits)` (`(0, 0, 0)` on `target_os = "none"`).
#[doc(hidden)]
pub fn unboxed_stats() -> (usize, usize, usize) {
    #[cfg(not(target_os = "none"))]
    {
        use portable_atomic::Ordering::Relaxed;
        (
            UNBOXED_ENTRIES.load(Relaxed),
            UNBOXED_DEOPTS.load(Relaxed),
            UNBOXED_EXITS.load(Relaxed),
        )
    }
    #[cfg(target_os = "none")]
    {
        (0, 0, 0)
    }
}

/// Reset host-only unboxed loop stats (no-op on `target_os = "none"`).
#[doc(hidden)]
pub fn reset_unboxed_stats() {
    #[cfg(not(target_os = "none"))]
    {
        use portable_atomic::Ordering::Relaxed;
        UNBOXED_ENTRIES.store(0, Relaxed);
        UNBOXED_DEOPTS.store(0, Relaxed);
        UNBOXED_EXITS.store(0, Relaxed);
    }
}

#[inline(always)]
fn stat_entry() {
    #[cfg(not(target_os = "none"))]
    UNBOXED_ENTRIES.fetch_add(1, portable_atomic::Ordering::Relaxed);
}

#[inline(always)]
fn stat_deopt() {
    #[cfg(not(target_os = "none"))]
    UNBOXED_DEOPTS.fetch_add(1, portable_atomic::Ordering::Relaxed);
}

#[inline(always)]
fn stat_exit() {
    #[cfg(not(target_os = "none"))]
    UNBOXED_EXITS.fetch_add(1, portable_atomic::Ordering::Relaxed);
}

/// The bytecode of an arity, with the name epoch it was compiled for. `None` inside: this arity
/// runs in the tree evaluator.
#[derive(Debug, Clone, Default)]
pub struct Slot {
    code: core::cell::RefCell<Option<(u32, Option<Gc<Proto>>)>>,
    /// Made by a `Site`: every closure of this arity has a captured frame of the same names.
    site: core::cell::Cell<bool>,
    /// Made after a live edit: its code has a pool of its own, which goes when it goes. The shared
    /// pool never shrinks, so edit after edit would fill it.
    own: core::cell::Cell<bool>,
}

impl Slot {
    pub(crate) fn own_pool(&self) {
        self.own.set(true);
    }
}

/// Where a captured value comes from: a register, or the maker's own captured frame.
#[derive(Clone, Copy)]
enum Src {
    Reg(R),
    Up(u16),
}

/// A destructuring pattern: what to bind, the locals its `:or` defaults and keys may read (as a
/// tree's), and a register for each name it binds.
struct Pat {
    form: Form,
    scope: Vec<(Name, R, bool)>,
    to: Vec<(Name, R)>,
}

/// A `case`: each constant with its clause, and the default (or the error).
struct Case {
    /// Each constant (its place in the pool: the same keyword in many functions is kept once) and
    /// its clause.
    tests: Box<[(u16, Pc)]>,
    default: Option<Pc>,
}

/// A `fn` form in a body.
struct Site {
    /// The form without its head.
    args: Slice<Form>,
    captures: Vec<(Name, Src)>,
    /// The closure first made here, over no scope: later ones share its code.
    template: core::cell::OnceCell<Closure>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Op {
    Const(R, u16),
    /// A small integer constant, with no pool entry.
    Small(R, i16),
    Move(R, R),
    /// Last use: the register is left nil (locals clearing).
    Take(R, R),
    Var(R, u16),
    Global(R, u16),
    /// A captured value.
    Up(R, u16),
    Closure(R, u16),
    /// Take the value and bind pattern `.1` to it.
    Bind(R, u16),
    /// Take the value and jump to its clause of `.1`.
    Case(R, u16),
    Jump(Pc),
    /// Jump if falsy / truthy and keep the value; if not, drop it.
    JumpF(R, Pc),
    JumpT(R, Pc),
    /// Take the value; jump if its truth is the flag.
    Test(R, bool, Pc),
    /// Drop the values of registers `from..to`.
    Drop(R, R),
    /// Function in `.1`, `.2` arguments after it.
    Call(R, R, u8),
    Core(R, u16, R, u8),
    /// `Core` for a row with an integer fast path (`fast`): target, which (`F_`), base, row. On
    /// integers whose result fits it runs inline; on anything else it is that `Core` call.
    Fast(R, u8, R, u16),
    Vec(R, R, u8),
    Map(R, R, u8),
    Tree(R, u16, bool),
    /// Move `n` values from a base to the target's registers, tick, jump.
    Recur { to: R, from: R, n: u8, pc: Pc },
    Ret(R),
}

impl core::fmt::Debug for Pool {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Pool")
    }
}

impl core::fmt::Debug for Proto {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Proto")
    }
}

pub struct Proto {
    ops: Code,
    /// The pool entry of each number the code words use.
    link: Box<[u16]>,
    pool: Gc<RefCell<Pool>>,
    epoch: u32,
    more: Option<Box<More>>,
    regs: u16,
}

enum Code {
    Flash(&'static [Op]),
    Heap(Box<[Op]>),
}

impl core::ops::Deref for Code {
    type Target = [Op];
    fn deref(&self) -> &[Op] {
        match self {
            Code::Flash(c) => c,
            Code::Heap(c) => c,
        }
    }
}

mod table {
    #[allow(unused_imports)]
    use super::Op::{self, *};
    include!("vm_code.rs");
}

// Zero-cost layout, flash-table, and stack-cost metadata for the PLI-349 VM bounding box.
#[doc(hidden)]
pub const OP_SIZE: usize = core::mem::size_of::<Op>();
#[doc(hidden)]
pub const OP_ALIGN: usize = core::mem::align_of::<Op>();
#[doc(hidden)]
pub const PROTO_SIZE: usize = core::mem::size_of::<Proto>();
#[doc(hidden)]
pub const SLOT_SIZE: usize = core::mem::size_of::<Slot>();
#[doc(hidden)]
pub const POOL_SIZE: usize = core::mem::size_of::<Pool>();
#[doc(hidden)]
pub const CODE_LEN: usize = table::CODE.len();
#[doc(hidden)]
pub const CODE_BYTES: usize = core::mem::size_of::<Op>() * table::CODE.len();
#[doc(hidden)]
pub const RUNS_LEN: usize = table::RUNS.len();
#[doc(hidden)]
pub const RUNS_BYTES: usize = core::mem::size_of::<(u32, u16)>() * table::RUNS.len();
#[doc(hidden)]
pub const BOX_COSTS: [usize; 7] = [
    COST_FN,
    COST_OTHER,
    COST_ROW,
    COST_PAT,
    COST_MOVED,
    COST_TREE,
    MAX_NEST,
];

/// The run of the flash table equal to `ops`, if there is one. `table::RUNS` is sorted by length.
fn in_flash(ops: &[Op]) -> Option<&'static [Op]> {
    if crate::image::APPS_OFF.load(portable_atomic::Ordering::Relaxed) {
        return None;
    }
    let n = ops.len() as u16;
    let from = table::RUNS.partition_point(|r| r.1 < n);
    table::RUNS[from..]
        .iter()
        .take_while(|r| r.1 == n)
        .map(|r| &table::CODE[r.0 as usize..r.0 as usize + r.1 as usize])
        .find(|c| *c == ops)
}

/// Maximum register count supported by the unboxed speculative `i64` loop lane.
const MAX_UNBOXED_REGS: usize = 16;
/// Maximum compiled unboxed loops per function (matches `deopted_mask: u32` bit width).
const MAX_ILOOPS: usize = 32;

// Compact 12-byte micro-op kinds for `run_unboxed_loop`.
const IOP_INT: u8 = 0;
const IOP_SCALAR: u8 = 1;
const IOP_COPY: u8 = 2; // flags & 1 = is_take
const IOP_DROP: u8 = 3;
const IOP_BR: u8 = 4; // flags: bit0=when, bit1=ext, bit2=always_clear(Test), bit3=uncond(Jump), bits6..7=target[9:8]
const IOP_BIN: u8 = 5; // flags: bit0=is_imm
const IOP_CMP: u8 = 6; // flags: bit0=when, bit1=ext, bit2=is_imm, bits6..7=target[9:8]
const IOP_RECUR: u8 = 7;
const IOP_RET: u8 = 8;
const IOP_DEOPT: u8 = 9;

/// One 12-byte unboxed micro-op with pre-mutation atomic deopt PC and post-success `clear_mask`.
#[derive(Clone, Copy)]
struct IOp {
    op: u8,
    a: u8,
    b: u8,
    c: u8,
    fk: u8,
    flags: u8,
    imm: i16,
    clear_mask: u16,
    deopt_pc: Pc,
}

/// Compile-time lowered scalar `i64` loop body for one backward `Op::Recur` header.
struct ILoop {
    entry_pc: Pc,
    header_int_mask: u16,
    ops: Box<[IOp]>,
}

/// 4-byte return value from `run_unboxed_loop` (returned in `r0` on Cortex-M33 with zero `sret`).
#[derive(Clone, Copy)]
enum UnboxedExit {
    Ret(R),
    Jump(Pc),
    Deopt(Pc),
}

/// The parts most functions do not have.
struct More {
    sites: Tab<Site>,
    pats: Tab<Pat>,
    cases: Tab<Case>,
    /// Fixed parameters, if the arity is variadic: the rest are one list in the next register.
    rest: Option<usize>,
    /// A form for the tree evaluator, and the locals it can see: (name, register), outer first.
    /// `true`: the tree holds the local's last use, so the register is moved, not copied.
    trees: Tab<(Form, Vec<(Name, R, bool)>)>,
    /// The enclosing loop of each tree in tail position: (first register, count, pc).
    loops: Tab<Option<(R, u8, Pc)>>,
    /// Compile-time unboxed speculative `i64` loop bodies, keyed by backward `Recur` `entry_pc`.
    iloops: Tab<ILoop>,
}

/// A table of `More`: one exact block, or none for an empty one (a `Vec` is a word more).
struct Tab<T>(Option<Box<[T]>>);

impl<T> core::ops::Deref for Tab<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.0.as_deref().unwrap_or(&[])
    }
}

/// `More` while it is built.
#[derive(Default)]
struct Building {
    sites: Vec<Site>,
    pats: Vec<Pat>,
    cases: Vec<Case>,
    rest: Option<usize>,
    trees: Vec<(Form, Vec<(Name, R, bool)>)>,
    loops: Vec<Option<(R, u8, Pc)>>,
}

impl Building {
    /// The tables, each in one exact block (`Box<[T]>`: one word less than a `Vec`).
    fn done(self) -> Result<More> {
        fn exact<T>(v: Vec<T>) -> Result<Tab<T>> {
            if v.is_empty() {
                return Ok(Tab(None));
            }
            Ok(Tab(Some(to_boxed(v)?)))
        }
        Ok(More {
            sites: exact(self.sites)?,
            pats: exact(self.pats)?,
            cases: exact(self.cases)?,
            rest: self.rest,
            trees: exact(self.trees)?,
            loops: exact(self.loops)?,
            iloops: Tab(None),
        })
    }
}

/// For code whose `More` is empty.
const NONE: &More = &More {
    sites: Tab(None),
    pats: Tab(None),
    cases: Tab(None),
    rest: None,
    trees: Tab(None),
    loops: Tab(None),
    iloops: Tab(None),
};

impl Proto {
    fn more(&self) -> &More {
        self.more.as_deref().unwrap_or(NONE)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Const,
    Var,
    Global,
    Row,
}

struct Comp<'e> {
    env: &'e Env,
    pool: Gc<RefCell<Pool>>,
    ops: Vec<Op>,
    /// The pool entries named so far, by kind: the place is the number in the code words.
    link: Vec<(Kind, u16)>,
    regs: u16,
    p: Building,
    scope: Vec<(Name, R)>,
    /// The names of the closure's captured frame, by index.
    ups: Vec<Name>,
    next: R,
    target: Option<(R, u8, Pc)>,
    nest: usize,
    /// The line of the innermost list being compiled, and of each code word if they are asked for.
    line: u32,
    lines: Option<Vec<u32>>,
}

/// The calls an error went through, innermost first, until the host asks (`place`). Cleared before
/// each handler call, so it keeps a function alive no longer than that.
#[derive(Debug, Default)]
pub(crate) struct Trace {
    calls: [Option<(Gc<Closure>, usize, Pc)>; TRACE],
    /// Where the run that just failed stood.
    pc: Pc,
}

/// How many calls a trace keeps: a library function between two of the app's takes some.
const TRACE: usize = 8;

impl Trace {
    pub(crate) fn clear(&mut self) {
        *self = Trace::default();
    }

    /// The calls, innermost first: the function, its arity, and the place in its code words.
    pub(crate) fn calls(&self) -> impl Iterator<Item = &(Gc<Closure>, usize, Pc)> {
        self.calls.iter().flatten()
    }
}

/// An error leaves `run` at `pc`. It allocates nothing: the error may be out of memory.
#[cold]
#[inline(never)]
fn failed(env: &Env, pc: usize) {
    if env.tracing()
        && let Ok(mut t) = env.trace().try_borrow_mut() {
        t.pc = pc as Pc;
    }
}

/// The error has left `c`, which ran in the VM.
#[cold]
#[inline(never)]
pub(crate) fn passed(env: &Env, c: &Gc<Closure>, ar: &Arity) {
    if !env.tracing() {
        return;
    }
    let i = eval::arity_index(c, ar);
    if let Ok(mut t) = env.trace().try_borrow_mut() {
        // taken: an error before the first word has no place
        let pc = core::mem::take(&mut t.pc);
        if let Some(free) = t.calls.iter_mut().find(|x| x.is_none()) {
            *free = Some((c.clone(), i, pc));
        }
    }
}

/// The source line of the code word before `pc` in arity `i` of `c`, or 0. `body` is the body to
/// ask, if it is not `c`'s own (an image's forms have no lines): it must compile to the same words.
pub(crate) fn line(c: &Closure, i: usize, pc: Pc, env: &Env, body: Option<&Slice<Form>>) -> u32 {
    let Some(ar) = c.arities.get(i) else { return 0 };
    let mut lines = Vec::new();
    let Ok(Some(p)) = compile(c, ar, env, body.unwrap_or(&ar.body), Some(&mut lines)) else {
        return 0;
    };
    let same = match &*ar.proto.code.borrow() {
        Some((_, Some(q))) => q.ops[..] == p.ops[..],
        _ => false,
    };
    if same { lines.get(pc as usize).copied().unwrap_or(0) } else { 0 }
}

/// The bytecode to run for a call of `ar`, compiled if it must be. `None`: use the tree evaluator.
#[inline(never)]
pub(crate) fn proto(c: &Closure, ar: &Arity, env: &Env, depth: usize) -> Option<Gc<Proto>> {
    let mode = MODE.load(portable_atomic::Ordering::Relaxed);
    if mode == OFF || mode == IMAGES && !env.compiles() && !ar.body.is_static() && !ar.proto.site.get() {
        return None;
    }
    let epoch = env.epoch();
    if let Some((e, p)) = &*ar.proto.code.borrow()
        && *e == epoch
    {
        return p.clone();
    }
    // The compiler's own stack: MAX_NEST levels.
    if depth + 8 * MAX_NEST >= eval::MAX_EVAL_DEPTH {
        return None;
    }
    let p = match compile(c, ar, env, &ar.body, None) {
        Ok(p) => p.map(Gc::new),
        // No room: not remembered, so a later call may compile.
        Err(Error::OutOfMemory) => return None,
        // Too big for the format: it stays so.
        Err(_) => None,
    };
    *ar.proto.code.borrow_mut() = Some((epoch, p.clone()));
    p
}

/// The bytecode of an arity, or `None` if it cannot have any.
#[inline(never)]
fn compile(
    c: &Closure,
    ar: &Arity,
    env: &Env,
    body: &Slice<Form>,
    lines: Option<&mut Vec<u32>>,
) -> Result<Option<Proto>> {
    if c.name.is_some() || c.env().is_some() && !ar.proto.site.get() {
        return Ok(None);
    }
    let mut k = Comp {
        env,
        // lines are asked for once, after an error: that compile leaves the shared pool as it is
        pool: if ar.proto.own.get() || lines.is_some() {
            // a pool of its own is heap: refuse it near the limit, so the call runs in the tree evaluator
            mem::check(core::mem::size_of::<RefCell<Pool>>() + 16)?;
            Gc::default()
        } else {
            env.pool().clone()
        },
        ops: Vec::new(),
        link: Vec::new(),
        regs: 0,
        p: Building {
            rest: ar.variadic.then_some(ar.required),
            ..Building::default()
        },
        scope: Vec::new(),
        ups: Vec::new(),
        next: 0,
        target: None,
        nest: 0,
        line: 0,
        lines: lines.is_some().then(Vec::new),
    };
    if let Some(f) = c.env() {
        for (n, _) in f.bindings.borrow().iter() {
            push(&mut k.ups, n.clone())?;
        }
    }
    // A register for each parameter (`&` has none), plain names in scope first, then the patterns
    // in order, as a call binds them (`eval::bind_one`).
    let count = ar.required + usize::from(ar.variadic);
    let param = |i: usize| if i < ar.required { i } else { ar.required + 1 };
    for i in 0..count {
        let r = k.reg()?;
        match ar.params.get(param(i)) {
            Some(Form::Vector(_) | Form::Map(_)) => {}
            Some(p) if let Some(n) = param_name(p) => push(&mut k.scope, (n.clone(), r))?,
            _ => return Ok(None),
        }
    }
    k.target = Some((0, small(count)?, 0));
    for i in 0..count {
        if let Some(p @ (Form::Vector(_) | Form::Map(_))) = ar.params.get(param(i))
            && !k.pattern(p, i as R)?
        {
            return Ok(None);
        }
    }
    let d = k.reg()?;
    k.body(body, d, true)?;
    k.op(Op::Ret(d))?;
    let mut m = core::mem::take(&mut k.p).done()?;
    last_uses(&mut k.ops, k.regs, &m)?;
    peephole(&mut k.ops, &mut m, k.lines.as_mut())?;
    if k.lines.is_none() && k.regs <= MAX_UNBOXED_REGS as u16 && k.ops.len() <= MAX_LIVE {
        build_iloops(&mut k.ops, k.regs, &mut m, &k.link, &k.pool)?;
    }
    if let (Some(out), Some(v)) = (lines, k.lines.take()) {
        *out = v;
    }
    let ops = match in_flash(&k.ops) {
        Some(c) => Code::Flash(c),
        None => Code::Heap(to_boxed(k.ops)?),
    };
    let mut link = mem::with_capacity(k.link.len())?;
    link.extend(k.link.iter().map(|l| l.1));
    let plain = m.rest.is_none()
        && m.sites.is_empty()
        && m.pats.is_empty()
        && m.cases.is_empty()
        && m.trees.is_empty()
        && m.iloops.is_empty();
    mem::check(core::mem::size_of::<More>() + core::mem::size_of::<Proto>() + 32)?;
    let p = Proto {
        ops,
        link: link.into_boxed_slice(),
        pool: k.pool,
        epoch: env.epoch(),
        more: if plain { None } else { Some(Box::new(m)) },
        regs: k.regs,
    };
    Ok(Some(p))
}

fn push<T>(v: &mut Vec<T>, x: T) -> Result<()> {
    mem::reserve(v, 1)?;
    v.push(x);
    Ok(())
}

/// Give back spare capacity into an exact `Box<[T]>`, charging the meter before shrinking.
fn to_boxed<T>(v: Vec<T>) -> Result<Box<[T]>> {
    if v.len() < v.capacity() {
        mem::check(v.len() * core::mem::size_of::<T>())?;
    }
    Ok(v.into_boxed_slice())
}

/// Give back the spare capacity, through the meter: one exact copy, never a shrink in place.
fn fit<T>(v: &mut Vec<T>) -> Result<()> {
    if v.len() < v.capacity() {
        let mut exact = mem::with_capacity(v.len())?;
        exact.append(v);
        *v = exact;
    }
    Ok(())
}

/// The names pattern `f` binds, added to `out`; false for a shape this does not know. Every shape
/// `destructure::bind` accepts is here.
fn binds(f: &Form, out: &mut Vec<Name>, depth: usize) -> Result<bool> {
    fn name(s: &Name, out: &mut Vec<Name>) -> Result<bool> {
        if s == "&" || s.starts_with(' ') {
            return Ok(false);
        }
        if !out.contains(s) {
            push(out, s.clone())?;
        }
        Ok(true)
    }
    if depth > 8 {
        return Ok(false);
    }
    match f {
        Form::Symbol(s) => Ok(crate::value::split_ns(s).0.is_none() && name(s, out)?),
        Form::Vector(items) => {
            let mut as_next = false;
            for x in items.iter() {
                match x {
                    Form::Symbol(s) if s == "&" => continue,
                    Form::Keyword(k) if k == "as" && !as_next => {
                        as_next = true;
                        continue;
                    }
                    _ if !binds(x, out, depth + 1)? => return Ok(false),
                    // what follows the `:as` name is ignored
                    _ if as_next => break,
                    _ => {}
                }
            }
            Ok(true)
        }
        Form::Map(kv) => {
            for (k, v) in kv.iter() {
                let ok = match k {
                    Form::Keyword(k) if k == "or" => true,
                    Form::Keyword(k) if k == "as" => binds(v, out, depth + 1)?,
                    Form::Keyword(_) => {
                        let Form::Vector(items) = v else { return Ok(false) };
                        for x in items.iter() {
                            let (Form::Symbol(s) | Form::Keyword(s)) = x else { return Ok(false) };
                            if !name(&crate::value::local_name(s)?, out)? {
                                return Ok(false);
                            }
                        }
                        true
                    }
                    _ => binds(k, out, depth + 1)?,
                };
                if !ok {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Two constants the pool keeps once. Constants are data from code (`form_to_value`: no function,
/// no place), and two equal data behave the same, so a function that compiles again finds its
/// constants and the shared pool does not grow (review of the first version: symbol and vector
/// `case` tests were added again at every compile).
fn same_const(a: &Value, b: &Value) -> bool {
    a == b
}

/// The index of `x` in a pool, added if no item is the `same`.
fn pool<T>(v: &mut Vec<T>, x: T, same: impl Fn(&T, &T) -> bool) -> Result<u16> {
    if let Some(i) = v.iter().position(|y| same(y, &x)) {
        return index(i);
    }
    let k = index(v.len())?;
    // the pool lives as long as the app: grow by an eighth and 4, not double (spare room is heap)
    if v.len() == v.capacity() {
        mem::reserve_exact(v, v.len() / 8 + 4)?;
    }
    v.push(x);
    Ok(k)
}

/// True if `f` names `s` anywhere (so a tree needs that local).
fn names(f: &Form, s: &str, depth: usize) -> bool {
    if depth > 64 {
        return true;
    }
    match f {
        Form::Symbol(t) => &**t == s,
        Form::List(v) | Form::Vector(v) | Form::Set(v) => v.iter().any(|x| names(x, s, depth + 1)),
        Form::Map(kv) => kv.iter().any(|(k, x)| names(k, s, depth + 1) || names(x, s, depth + 1)),
        _ => false,
    }
}

/// A set of registers below 64.
#[derive(Clone, Copy, PartialEq, Default)]
struct Regs(u64);

impl Regs {
    fn has(&self, r: R) -> bool {
        self.0 & (1 << r) != 0
    }
    fn add(&mut self, r: R) {
        self.0 |= 1 << r;
    }
    fn del(&mut self, r: R) {
        self.0 &= !(1 << r);
    }
    fn join(&mut self, o: &Regs) {
        self.0 |= o.0;
    }
    #[inline(never)]
    fn run_mask(from: R, n: usize) -> u64 {
        if n == 0 || from >= 64 {
            0
        } else {
            (u64::MAX >> (64 - n.min(64))) << from
        }
    }
    fn add_run(&mut self, from: R, n: usize) {
        self.0 |= Self::run_mask(from, n);
    }
    fn del_run(&mut self, from: R, n: usize) {
        self.0 &= !Self::run_mask(from, n);
    }
}

/// The largest function `last_uses` reads: it needs 8 bytes a code word while it runs, and a set
/// holds 64 registers.
const MAX_LIVE: usize = 512;

struct LowerCx<'a> {
    ops: &'a [Op],
    live: &'a [Regs],
    m: &'a More,
    link: &'a [(Kind, u16)],
    consts: &'a [Value],
}

#[inline(always)]
fn iop_target(op: &IOp) -> Pc {
    u16::from(op.a) | (u16::from(op.flags >> 6) << 8)
}

#[inline(always)]
fn set_iop_target(op: &mut IOp, t: Pc) {
    op.a = t as u8;
    op.flags = (op.flags & 0x3F) | (((t >> 8) as u8) << 6);
}

#[inline(always)]
fn range_mask16(a: u8, b: u8) -> u16 {
    let a = (a as usize).min(MAX_UNBOXED_REGS);
    let b = (b as usize).min(MAX_UNBOXED_REGS);
    if b > a { ((1u32 << b) - (1u32 << a)) as u16 } else { 0 }
}

/// Backward liveness solver shared by `last_uses` and `build_iloops`.
#[inline(never)]
fn compute_live(ops: &[Op], regs: u16, m: &More) -> Result<Option<Vec<Regs>>> {
    let n = ops.len();
    if n > MAX_LIVE || regs > 64 {
        return Ok(None);
    }
    // what may be read at the start of each word, or later
    let mut live: Vec<Regs> = mem::with_capacity(n + 1)?;
    live.resize(n + 1, Regs::default());
    loop {
        let mut changed = false;
        for pc in (0..n).rev() {
            let mut l = after(ops, pc, &live, m);
            before(&ops[pc], &mut l, m);
            if l != live[pc] {
                live[pc] = l;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    Ok(Some(live))
}

/// Turn each `Move` that is the last read of its register into a `Take`: the registers that may be
/// read later are found backward over the code words, again until nothing changes (loops).
fn last_uses(ops: &mut [Op], regs: u16, m: &More) -> Result<()> {
    let Some(live) = compute_live(ops, regs, m)? else {
        return Ok(());
    };
    for pc in 0..ops.len() {
        if let Op::Move(d, s) = ops[pc]
            && d != s
            && !after(ops, pc, &live, m).has(s)
        {
            ops[pc] = Op::Take(d, s);
        }
    }
    Ok(())
}

/// Walk every jump, `case`, and tail-tree `loop` target PC in `ops` and `m`, either marking
/// targets in `remap` (`apply == false`) or rewriting them through `remap` (`apply == true`).
#[inline(never)]
fn visit_targets(ops: &mut [Op], m: &mut More, remap: &mut [Pc], apply: bool) {
    let mut touch = |t: &mut Pc| {
        if apply {
            if let Some(&new_pc) = remap.get(*t as usize) {
                *t = new_pc;
            }
        } else if let Some(slot) = remap.get_mut(*t as usize) {
            *slot = 1;
        }
    };
    for op in ops.iter_mut() {
        match op {
            Op::Jump(t)
            | Op::JumpF(_, t)
            | Op::JumpT(_, t)
            | Op::Test(_, _, t)
            | Op::Recur { pc: t, .. } => touch(t),
            _ => {}
        }
    }
    if let Some(cases) = m.cases.0.as_deref_mut() {
        for c in cases.iter_mut() {
            for t in c.tests.iter_mut() {
                touch(&mut t.1);
            }
            if let Some(t) = &mut c.default {
                touch(t);
            }
        }
    }
    if let Some(loops) = m.loops.0.as_deref_mut() {
        for l in loops.iter_mut().flatten() {
            touch(&mut l.2);
        }
    }
}

/// Apply Lean-4-proven in-place jump threading (`J1`, `J2`) and 2-op window compaction
/// (`D1`, `M1`, `M2`) from `calc-core/formal/VmEquiv.lean`, remapping all branch, `case`,
/// and `loop` PCs plus optional source-line entries.
#[inline(never)]
fn peephole(ops: &mut Vec<Op>, m: &mut More, mut lines: Option<&mut Vec<u32>>) -> Result<()> {
    if ops.len() < 2 || ops.len() > MAX_LIVE {
        return Ok(());
    }
    let mut remap: Vec<Pc> = mem::with_capacity(ops.len() + 1)?;
    remap.resize(ops.len() + 1, 0);

    for _ in 0..4 {
        let n = ops.len();
        let mut changed = false;

        // Step 1: In-place jump threading (J1: Jump->Jump, J2: Jump->Ret).
        for pc in 0..n {
            for _ in 0..8 {
                let Some(Op::Jump(t)) = ops.get(pc).copied() else { break };
                let ti = t as usize;
                if ti == pc {
                    break;
                }
                let Some(next) = ops.get(ti).copied() else { break };
                let replacement = match next {
                    Op::Jump(t2) if t2 != t => Op::Jump(t2),
                    Op::Ret(r) => Op::Ret(r),
                    _ => break,
                };
                if let Some(slot) = ops.get_mut(pc) {
                    *slot = replacement;
                }
                changed = true;
                if matches!(replacement, Op::Ret(_)) {
                    break;
                }
            }
        }

        // Step 2: Mark all jump, case, and tail-tree loop targets in `remap[..=n]`.
        remap.truncate(n + 1);
        remap.fill(0);
        visit_targets(ops, m, &mut remap, false);

        // Step 3: In-place window compaction (D1, M1, M2) and PC remap table build.
        let mut read_pc = 0usize;
        let mut write_pc = 0usize;
        let mut compacted = false;
        while let Some(&op0) = ops.get(read_pc) {
            let fused = if remap.get(read_pc + 1) == Some(&0)
                && let Some(&op1) = ops.get(read_pc + 1)
            {
                match (op0, op1) {
                    // D1: Drop(d, d+1); Small|Const|Move(s!=d)|Take(s!=d) -> next
                    (Op::Drop(d, d_end), next @ (Op::Small(d2, _) | Op::Const(d2, _)))
                        if usize::from(d_end) == usize::from(d) + 1 && d2 == d =>
                    {
                        Some(next)
                    }
                    (Op::Drop(d, d_end), next @ (Op::Move(d2, s) | Op::Take(d2, s)))
                        if usize::from(d_end) == usize::from(d) + 1 && d2 == d && s != d =>
                    {
                        Some(next)
                    }
                    // M1: Drop(a, b); Ret(r) with r < a || b <= r -> Ret(r)
                    (Op::Drop(a, b), Op::Ret(r)) if r < a || b <= r => Some(Op::Ret(r)),
                    // M2: Take(d, s); Ret(d) -> Ret(s)
                    (Op::Take(d, s), Op::Ret(d2)) if d2 == d => Some(Op::Ret(s)),
                    _ => None,
                }
            } else {
                None
            };

            let (out_op, step, line_src) = match fused {
                Some(op) => {
                    compacted = true;
                    (op, 2, read_pc + 1)
                }
                None => (op0, 1, read_pc),
            };
            if let Some(slot) = remap.get_mut(read_pc) {
                *slot = write_pc as Pc;
            }
            if let Some(slot) = ops.get_mut(write_pc) {
                *slot = out_op;
            }
            if let Some(ls) = lines.as_deref_mut()
                && let Some(&src) = ls.get(line_src)
                && let Some(dst) = ls.get_mut(write_pc)
            {
                *dst = src;
            }
            write_pc += 1;
            read_pc += step;
        }
        if let Some(slot) = remap.get_mut(n) {
            *slot = write_pc as Pc;
        }

        if compacted {
            ops.truncate(write_pc);
            if let Some(ls) = lines.as_deref_mut() {
                ls.truncate(write_pc);
            }
            visit_targets(ops, m, &mut remap, true);
            changed = true;
        }

        if !changed {
            break;
        }
    }
    Ok(())
}

/// Recognize eligible backward `Op::Recur` loops and lower each into a fused 3-address `ILoop`.
#[inline(never)]
fn build_iloops(
    ops: &mut [Op],
    regs: u16,
    m: &mut More,
    link: &[(Kind, u16)],
    pool: &Gc<RefCell<Pool>>,
) -> Result<()> {
    let n = ops.len();
    if n < 2 {
        return Ok(());
    }
    if !ops
        .iter()
        .enumerate()
        .any(|(pc, o)| matches!(*o, Op::Recur { pc: e, .. } if (e as usize) <= pc))
    {
        return Ok(());
    }

    let Some(live) = compute_live(ops, regs, m)? else {
        return Ok(());
    };
    let mut is_target: Vec<Pc> = mem::with_capacity(n + 1)?;
    is_target.resize(n + 1, 0);
    visit_targets(ops, m, &mut is_target, false);

    let pool_ref = pool.borrow();
    let cx = LowerCx { ops, live: &live, m, link, consts: &pool_ref.consts };
    let mut out: Vec<ILoop> = Vec::new();
    for (pc, &op) in ops.iter().enumerate() {
        if let Op::Recur { pc: entry, .. } = op
            && (entry as usize) <= pc
            && out.len() < MAX_ILOOPS
            && !ops[pc + 1..]
                .iter()
                .any(|o| matches!(*o, Op::Recur { pc: e, .. } if e == entry))
            && let Some(iloop) = lower_iloop(&cx, &mut is_target, entry, pc as Pc)?
        {
            push(&mut out, iloop)?;
        }
    }
    if !out.is_empty() {
        m.iloops = Tab(Some(to_boxed(out)?));
    }
    Ok(())
}

/// Map unary `F_INC..=F_NEG` onto binary-immediate `(fk, imm)` so `fast()` and `run_unboxed_loop` share one path.
#[cfg_attr(target_os = "none", inline(never))]
#[cfg_attr(not(target_os = "none"), inline(always))]
fn unary_as_binimm(fk: u8) -> (u8, i16) {
    match fk {
        F_INC => (F_ADD, 1),
        F_DEC => (F_SUB, 1),
        F_ZERO => (F_EQ, 0),
        F_POS => (F_GT, 0),
        _ => (F_LT, 0),
    }
}

#[inline(never)]
fn staged_reg_load(op: Op, reg: R) -> Option<(R, bool)> {
    match op {
        Op::Move(d, s) if d == reg => Some((s, false)),
        Op::Take(d, s) if d == reg => Some((s, true)),
        _ => None,
    }
}

#[inline(always)]
fn iop_zero(op: u8, deopt_pc: Pc) -> IOp {
    IOp { op, a: 0, b: 0, c: 0, fk: 0, flags: 0, imm: 0, clear_mask: 0, deopt_pc }
}

/// Encode an arbitrary 64-bit `i64` constant inline inside a single 12-byte `IOp`.
#[inline(never)]
fn iop_int(d: R, n: i64, deopt_pc: Pc) -> IOp {
    let bs = n.to_le_bytes();
    IOp {
        op: IOP_INT,
        a: d,
        b: bs[0],
        c: bs[1],
        fk: bs[2],
        flags: bs[3],
        imm: i16::from_le_bytes([bs[4], bs[5]]),
        clear_mask: u16::from_le_bytes([bs[6], bs[7]]),
        deopt_pc,
    }
}

/// Lower one candidate `[entry..=end]` region into fused 12-byte `IOp`s (`None` if non-scalar op found).
/// Reuses upper bits of `is_target[pc]` for `pc -> iop_idx` mapping to avoid a second `Vec<Pc>`.
#[inline(never)]
fn lower_iloop(
    cx: &LowerCx<'_>,
    is_target: &mut [Pc],
    entry: Pc,
    end: Pc,
) -> Result<Option<ILoop>> {
    let e0 = entry as usize;
    let e1 = end as usize;
    let rlen = e1 - e0 + 1;
    let mut iops: Vec<IOp> = mem::with_capacity(rlen)?;

    let mut pc = e0;
    while pc <= e1 {
        if let Some(slot) = is_target.get_mut(pc) {
            *slot = (*slot & 1) | ((iops.len() as Pc) << 1);
        }

        let (x, step) = if let Some(fused) = try_fuse_fast(cx, is_target, pc, e1) {
            fused
        } else {
            let p16 = pc as Pc;
            let mut x = iop_zero(IOP_DEOPT, p16);
            let Some(&op) = cx.ops.get(pc) else { return Ok(None) };
            match op {
                Op::Small(d, n) => x = iop_int(d, i64::from(n), p16),
                Op::Const(d, k) => match cx.link.get(k as usize).and_then(|l| cx.consts.get(l.1 as usize)) {
                    Some(Value::Nil) => {
                        x.op = IOP_SCALAR;
                        x.a = d;
                    }
                    Some(Value::Bool(b)) => {
                        x.op = IOP_SCALAR;
                        x.a = d;
                        x.b = if *b { 2 } else { 1 };
                    }
                    Some(Value::Int(n)) => x = iop_int(d, *n, p16),
                    _ => {} // non-scalar Const -> IOP_DEOPT
                },
                Op::Move(d, s) | Op::Take(d, s) => {
                    x.op = IOP_COPY;
                    x.a = d;
                    x.b = s;
                    x.flags = u8::from(matches!(op, Op::Take(..)));
                }
                Op::Drop(a, b) => {
                    x.op = IOP_DROP;
                    x.a = a;
                    x.b = b;
                }
                Op::Jump(t) => {
                    x.op = IOP_BR;
                    x.flags = 8;
                    set_iop_target(&mut x, t);
                }
                Op::Test(r, when, t) => {
                    x.op = IOP_BR;
                    x.b = r;
                    x.flags = u8::from(when) | 4;
                    set_iop_target(&mut x, t);
                }
                Op::JumpF(r, t) | Op::JumpT(r, t) => {
                    x.op = IOP_BR;
                    x.b = r;
                    x.flags = u8::from(matches!(op, Op::JumpT(..)));
                    set_iop_target(&mut x, t);
                }
                Op::Recur { to, from, n, pc: target } if target == entry => {
                    x.op = IOP_RECUR;
                    x.a = to;
                    x.b = from;
                    x.c = n;
                }
                Op::Ret(r) => {
                    x.op = IOP_RET;
                    x.a = r;
                }
                _ => return Ok(None),
            }
            (x, 1)
        };
        if iops.len() < iops.capacity() {
            iops.push(x);
        }
        pc += step;
    }

    // Pass 2: Patch internal vs external jump targets (uniform 10-bit target encoding).
    for op in iops.iter_mut() {
        if (op.op == IOP_BR || op.op == IOP_CMP) && (op.flags & 2 == 0) {
            let t = iop_target(op);
            if t >= entry && t <= end {
                let mapped = is_target.get(t as usize).copied().unwrap_or(0) >> 1;
                set_iop_target(op, mapped);
            } else {
                op.flags |= 2;
            }
        }
    }

    // Pass 3: Compute `header_int_mask` from entry basic block of lowered `IOp`s (with copy tracing).
    let mut header_int_mask: u16 = 0;
    let mut origin: [u8; MAX_UNBOXED_REGS] = core::array::from_fn(|r| r as u8);
    for (i, op) in iops.iter().enumerate() {
        if i > 0 && (is_target.get(op.deopt_pc as usize).copied().unwrap_or(0) & 1) != 0 {
            break;
        }
        let d = (op.a & 15) as usize;
        let s = (op.b & 15) as usize;
        let mut kill: u16 = 0;
        match op.op {
            IOP_COPY => {
                origin[d] = origin[s];
                if op.flags & 1 != 0 && d != s {
                    origin[s] = 0xFF;
                }
            }
            IOP_INT | IOP_SCALAR => kill = 1u16 << d,
            IOP_DROP => kill = range_mask16(op.a, op.b),
            IOP_BIN | IOP_CMP => {
                if origin[s] < MAX_UNBOXED_REGS as u8 {
                    header_int_mask |= 1u16 << origin[s];
                }
                let is_imm = if op.op == IOP_BIN { op.flags & 1 != 0 } else { op.flags & 4 != 0 };
                if !is_imm {
                    let s2 = (op.c & 15) as usize;
                    if origin[s2] < MAX_UNBOXED_REGS as u8 {
                        header_int_mask |= 1u16 << origin[s2];
                    }
                }
                if op.op == IOP_CMP {
                    break;
                }
                kill = op.clear_mask | (1u16 << d);
            }
            _ => break,
        }
        while kill != 0 {
            origin[kill.trailing_zeros() as usize] = 0xFF;
            kill &= kill - 1;
        }
    }

    Ok(Some(ILoop { entry_pc: entry, header_int_mask, ops: to_boxed(iops)? }))
}

/// Unified single-pass fusion for 0-2 dead-scratch staging loads + `Op::Fast` + optional trailing `Op::Test`.
#[inline(never)]
fn try_fuse_fast(cx: &LowerCx<'_>, is_target: &[Pc], pc: usize, e1: usize) -> Option<(IOp, usize)> {
    let tail = cx.ops.get(pc..=e1)?;
    let tgts = is_target.get(pc..=e1)?;
    let not_tgt = |off: usize| tgts.get(off).copied().unwrap_or(1) & 1 == 0;

    // Try 2-load prefix, then 1-load prefix, then 0-load `Op::Fast` (falling through cleanly on
    // adjacent `Op::Fast` pairs or alias mismatches so every `Op::Fast` is always lowered).
    let mut cand: Option<(usize, R, u8, R, R, bool, i16, u16, u16)> = None;

    if not_tgt(1)
        && not_tgt(2)
        && let [op0, op1, Op::Fast(dst, fk, b, _), ..] = *tail
        && fk < F_INC
        && let Some((s1, t0)) = staged_reg_load(op0, b)
    {
        let sm = (1u16 << b) | (1u16 << (b + 1));
        let cm0 = sm | if t0 { 1u16 << s1 } else { 0 };
        if let Op::Small(d, v) = op1
            && d == b + 1
        {
            cand = Some((2, dst, fk, s1, 0, true, v, cm0, sm));
        } else if let Some((s2, t1)) = staged_reg_load(op1, b + 1)
            && s2 != b
            && !(t0 && s1 != b && s2 == s1)
        {
            cand = Some((2, dst, fk, s1, s2, false, 0, cm0 | if t1 { 1u16 << s2 } else { 0 }, sm));
        }
    }

    if cand.is_none()
        && not_tgt(1)
        && let [op0, Op::Fast(dst, fk, b, _), ..] = *tail
        && fk <= F_NEG
    {
        if fk >= F_INC {
            if let Some((s1, t0)) = staged_reg_load(op0, b) {
                let (bfk, v) = unary_as_binimm(fk);
                let sm = 1u16 << b;
                cand = Some((1, dst, bfk, s1, 0, true, v, sm | if t0 { 1u16 << s1 } else { 0 }, sm));
            }
        } else {
            let sm = 1u16 << (b + 1);
            if let Op::Small(d, v) = op0
                && d == b + 1
            {
                cand = Some((1, dst, fk, b, 0, true, v, sm, sm));
            } else if let Some((s2, t1)) = staged_reg_load(op0, b + 1)
                && !(t1 && s2 == b)
            {
                cand = Some((1, dst, fk, b, s2, false, 0, sm | if t1 { 1u16 << s2 } else { 0 }, sm));
            }
        }
    }

    if cand.is_none()
        && let [Op::Fast(dst, fk, b, _), ..] = *tail
        && fk <= F_NEG
    {
        cand = if fk >= F_INC {
            let (bfk, v) = unary_as_binimm(fk);
            Some((0, dst, bfk, b, 0, true, v, 0, 0))
        } else {
            Some((0, dst, fk, b, b + 1, false, 0, 0, 0))
        };
    }

    let (fast_off, dst, fk, s1, s2, is_imm, imm, mut cm, sm) = cand?;

    let test = if (F_LT..=F_EQ).contains(&fk)
        && not_tgt(fast_off + 1)
        && let Some(&Op::Test(r, when, t)) = tail.get(fast_off + 1)
        && r == dst
    {
        Some((when, t))
    } else {
        None
    };

    let last_off = fast_off + usize::from(test.is_some());
    if sm != 0 && ((after(cx.ops, pc + last_off, cx.live, cx.m).0 as u16) & sm & !(1u16 << dst)) != 0 {
        // If a multi-op window failed liveness on a trailing Fast, falling through on `fast_off > 0`
        // lets `lower_iloop` emit `tail[0]` and try shorter prefixes at `pc + 1`.
        return None;
    }

    let mut x = iop_zero(IOP_BIN, pc as Pc);
    x.b = s1;
    x.c = s2;
    x.fk = fk;
    x.imm = imm;
    if let Some((when, t)) = test {
        cm |= 1u16 << dst;
        x.op = IOP_CMP;
        x.flags = u8::from(when) | if is_imm { 4 } else { 0 };
        set_iop_target(&mut x, t);
    } else {
        x.a = dst;
        x.flags = u8::from(is_imm);
    }
    x.clear_mask = cm;
    Some((x, last_off + 1))
}

/// What may be read after word `pc` has run.
fn after(ops: &[Op], pc: usize, live: &[Regs], m: &More) -> Regs {
    let next = live[pc + 1];
    let with = |t: Pc| {
        let mut l = next;
        l.join(&live[t as usize]);
        l
    };
    match ops[pc] {
        Op::Jump(t) => live[t as usize],
        Op::JumpF(_, t) | Op::JumpT(_, t) | Op::Test(_, _, t) => with(t),
        Op::Recur { pc: t, .. } => live[t as usize],
        Op::Ret(_) => Regs::default(),
        Op::Case(_, k) => {
            let c = &m.cases[k as usize];
            let mut l = Regs::default();
            c.tests.iter().map(|t| t.1).chain(c.default).for_each(|t| l.join(&live[t as usize]));
            l
        }
        Op::Tree(_, k, true) => match m.loops[k as usize] {
            // a `recur` in the tree sets the loop's registers, then goes to its start
            Some((to, n, t)) => {
                let mut l = live[t as usize];
                l.del_run(to, n as usize);
                l.join(&next);
                l
            }
            None => next,
        },
        _ => next,
    }
}

/// From what may be read after word `op` to what may be read before it.
fn before(op: &Op, l: &mut Regs, m: &More) {
    match *op {
        Op::Const(d, _) | Op::Small(d, _) | Op::Var(d, _) | Op::Global(d, _) | Op::Up(d, _) => l.del(d),
        Op::Move(d, s) | Op::Take(d, s) => {
            l.del(d);
            l.add(s);
        }
        Op::Closure(d, k) => {
            l.del(d);
            for (_, c) in &m.sites[k as usize].captures {
                if let Src::Reg(r) = c {
                    l.add(*r);
                }
            }
        }
        Op::Bind(r, k) => {
            let p = &m.pats[k as usize];
            p.to.iter().for_each(|x| l.del(x.1));
            p.scope.iter().for_each(|x| l.add(x.1));
            l.add(r);
        }
        Op::Case(r, _) | Op::JumpF(r, _) | Op::JumpT(r, _) | Op::Test(r, _, _) | Op::Ret(r) => l.add(r),
        Op::Jump(_) => {}
        Op::Drop(a, b) => l.del_run(a, (b - a) as usize),
        Op::Call(d, b, n) => {
            l.del(d);
            l.add_run(b, 1 + n as usize);
        }
        Op::Core(d, _, b, n) | Op::Vec(d, b, n) => {
            l.del(d);
            l.add_run(b, n as usize);
        }
        Op::Fast(d, f, b, _) => {
            l.del(d);
            l.add_run(b, fast_arity(f) as usize);
        }
        Op::Map(d, b, n) => {
            l.del(d);
            l.add_run(b, 2 * n as usize);
        }
        Op::Tree(d, k, _) => {
            l.del(d);
            m.trees[k as usize].1.iter().for_each(|x| l.add(x.1));
        }
        Op::Recur { to, from, n, .. } => {
            l.del_run(to, n as usize);
            l.add_run(from, n as usize);
        }
    }
}

/// A limit of the format: the caller leaves the function to the tree evaluator.
#[cold]
fn too_big() -> Error {
    Error::Eval(alloc::string::String::new())
}

fn small(n: usize) -> Result<u8> {
    u8::try_from(n).map_err(|_| too_big())
}

fn index(n: usize) -> Result<u16> {
    u16::try_from(n).map_err(|_| too_big())
}

/// True if `f` holds `( clear s)` (`found`), false if a binding in `f` may hide `s`: any vector
/// with `s` as an item, or a map with it as a key (a pattern). Bounded by the reader's depth.
fn clears(f: &Form, s: &str, depth: usize) -> Option<bool> {
    if depth > 64 {
        return None;
    }
    let is = |x: &Form| matches!(x, Form::Symbol(t) if &**t == s);
    let mut found = false;
    match f {
        Form::List(v) => {
            if let [Form::Symbol(h), x] = &v[..]
                && h == forms::fnarity::CLEAR
            {
                return Some(is(x));
            }
            for x in v.iter() {
                found |= clears(x, s, depth + 1)?;
            }
        }
        Form::Vector(v) | Form::Set(v) => {
            if v.iter().any(is) {
                return None;
            }
            for x in v.iter() {
                found |= clears(x, s, depth + 1)?;
            }
        }
        Form::Map(kv) => {
            for (k, x) in kv.iter() {
                if is(k) || is(x) {
                    return None;
                }
                found |= clears(k, s, depth + 1)? | clears(x, s, depth + 1)?;
            }
        }
        _ => {}
    }
    Some(found)
}

impl Comp<'_> {
    fn reg(&mut self) -> Result<R> {
        let r = self.next;
        self.next = self.next.checked_add(1).ok_or_else(too_big)?;
        self.regs = self.regs.max(u16::from(self.next));
        Ok(r)
    }

    fn op(&mut self, op: Op) -> Result<()> {
        // every place must fit a `Pc`, the one after the last too
        index(self.ops.len() + 1)?;
        if let Some(v) = &mut self.lines {
            push(v, self.line)?;
        }
        push(&mut self.ops, op)
    }

    fn local(&self, s: &str) -> Option<R> {
        self.scope.iter().rev().find(|(n, _)| &**n == s).map(|x| x.1)
    }

    fn up(&self, s: &str) -> Option<u16> {
        self.ups.iter().rposition(|n| &**n == s).map(|i| i as u16)
    }

    /// True if a parameter, a `let` name or a captured local is named `s`.
    fn bound(&self, s: &str) -> bool {
        self.local(s).is_some() || self.up(s).is_some()
    }

    #[inline(never)]
    fn site(&mut self, f: &Form, args: &[Form], d: R) -> Result<()> {
        let mut captures: Vec<(Name, Src)> = Vec::new();
        for (i, n) in self.ups.iter().enumerate() {
            if names(f, n, 0) && self.local(n).is_none() {
                push(&mut captures, (n.clone(), Src::Up(index(i)?)))?;
            }
        }
        for (i, (n, r)) in self.scope.iter().enumerate() {
            if names(f, n, 0) && !self.scope[i + 1..].iter().any(|(m, _)| m == n) {
                push(&mut captures, (n.clone(), Src::Reg(*r)))?;
            }
        }
        fit(&mut captures)?;
        let k = index(self.p.sites.len())?;
        // shared, not copied, if the form is in a code image
        let args = match crate::image::share(args) {
            Some(a) => a,
            None => {
                mem::check(eval::forms_bytes(args) + args.len() * core::mem::size_of::<Form>())?;
                forms::fnarity::copy(args)?
            }
        };
        push(&mut self.p.sites, Site { args, captures, template: Default::default() })?;
        self.op(Op::Closure(d, k))
    }

    fn here(&self) -> Pc {
        self.ops.len() as Pc
    }

    /// The function's own number for pool entry `k`.
    fn link(&mut self, kind: Kind, k: u16) -> Result<u16> {
        pool(&mut self.link, (kind, k), |a, b| a == b)
    }

    fn konst(&mut self, d: R, v: Value) -> Result<()> {
        let k = pool(&mut self.pool.borrow_mut().consts, v, same_const)?;
        let k = self.link(Kind::Const, k)?;
        self.op(Op::Const(d, k))
    }

    /// A jump to be set by `patch`.
    fn jump(&mut self, op: Op) -> Result<Pc> {
        self.op(op)?;
        Ok(self.here() - 1)
    }

    fn patch(&mut self, at: Pc) {
        let to = self.here();
        match &mut self.ops[at as usize] {
            Op::Jump(t) | Op::JumpF(_, t) | Op::JumpT(_, t) | Op::Test(_, _, t) => *t = to,
            _ => {}
        }
    }

    #[inline(never)]
    fn tree(&mut self, f: &Form, d: R, tail: bool) -> Result<()> {
        let scope = self.seen(f)?;
        let k = index(self.p.trees.len())?;
        // REPL code is on the heap: its clone is checked, after the scope above is made, so a refusal
        // leaves the heap as the tree evaluator's fallback needs it (a code image's forms are shared)
        if crate::image::share(core::slice::from_ref(f)).is_none() {
            mem::check(eval::forms_bytes(core::slice::from_ref(f)))?;
        }
        push(&mut self.p.trees, (f.clone(), scope))?;
        push(&mut self.p.loops, if tail { self.target } else { None })?;
        self.op(Op::Tree(d, k, tail))
    }

    /// The registers `f` may read, by name.
    fn seen(&self, f: &Form) -> Result<Vec<(Name, R, bool)>> {
        let mut scope: Vec<(Name, R, bool)> = mem::with_capacity(self.scope.len())?;
        for (i, (n, r)) in self.scope.iter().enumerate() {
            let hidden = self.scope[i + 1..].iter().any(|(m, _)| m == n);
            // A local the tree does not name is not handed over; a form that hides one of the core
            // forms by name is named by its head, so it is.
            if hidden || !names(f, n, 0) {
                continue;
            }
            scope.push((n.clone(), *r, clears(f, n, 0) == Some(true)));
        }
        fit(&mut scope)?;
        Ok(scope)
    }

    /// Bind pattern `f` to register `r`, its names in new registers. False: an unknown shape.
    #[inline(never)]
    fn pattern(&mut self, f: &Form, r: R) -> Result<bool> {
        let mut found = Vec::new();
        if !binds(f, &mut found, 0)? {
            return Ok(false);
        }
        let scope = self.seen(f)?;
        let mut to = mem::with_capacity(found.len())?;
        for n in found {
            let x = self.reg()?;
            to.push((n, x));
        }
        for x in &to {
            push(&mut self.scope, x.clone())?;
        }
        let k = index(self.p.pats.len())?;
        if crate::image::share(core::slice::from_ref(f)).is_none() {
            mem::check(eval::forms_bytes(core::slice::from_ref(f)))?;
        }
        push(&mut self.p.pats, Pat { form: f.clone(), scope, to })?;
        self.op(Op::Bind(r, k))?;
        Ok(true)
    }

    #[inline(never)]
    fn case(&mut self, f: &Form, e: &Form, clauses: &[Form], d: R, tail: bool) -> Result<()> {
        let mut tests = Vec::new();
        for (i, pair) in clauses.chunks_exact(2).enumerate() {
            let one = core::slice::from_ref(&pair[0]);
            let group = if let Form::List(g) = &pair[0] { &g[..] } else { one };
            for t in group {
                // a test that has no value fails when it is reached: the tree evaluator's work
                // and so is a deep one (`form_to_value` uses about 264 B a level)
                if deep(t, 8) {
                    return self.tree(f, d, tail);
                }
                let Ok(v) = forms::form_to_value(t) else { return self.tree(f, d, tail) };
                let k = pool(&mut self.pool.borrow_mut().consts, v, same_const)?;
                push(&mut tests, (k, index(i)?))?;
            }
        }
        let r = self.reg()?;
        self.expr(e, r, false)?;
        let k = self.p.cases.len();
        push(&mut self.p.cases, Case { tests: Box::default(), default: None })?;
        self.op(Op::Case(r, index(k)?))?;
        self.next = r;
        let mut starts: Vec<Pc> = Vec::new();
        let mut ends = Vec::new();
        for pair in clauses.chunks_exact(2) {
            push(&mut starts, self.here())?;
            self.expr(&pair[1], d, tail)?;
            let e = self.jump(Op::Jump(0))?;
            push(&mut ends, e)?;
        }
        if clauses.len() % 2 == 1 {
            self.p.cases[k].default = Some(self.here());
            self.expr(&clauses[clauses.len() - 1], d, tail)?;
        }
        ends.into_iter().for_each(|e| self.patch(e));
        for t in &mut tests {
            t.1 = starts[t.1 as usize];
        }
        self.p.cases[k].tests = to_boxed(tests)?;
        Ok(())
    }

    fn body(&mut self, fs: &[Form], d: R, tail: bool) -> Result<()> {
        let Some((last, init)) = fs.split_last() else {
            return self.konst(d, Value::Nil);
        };
        for f in init {
            self.expr(f, d, false)?;
            self.op(Op::Drop(d, d + 1))?;
        }
        self.expr(last, d, tail)
    }

    #[inline(never)]
    fn symbol(&mut self, s: &Text, d: R) -> Result<()> {
        if let Some(r) = self.local(s) {
            return self.op(Op::Move(d, r));
        }
        if let Some(i) = self.up(s) {
            return self.op(Op::Up(d, i));
        }
        // A var of the current namespace or one it refers to, else one of another namespace.
        let ns = self.env.current_ns();
        let mut var = match crate::value::split_ns(s) {
            (None, _) => ns.vars.borrow().get(&**s).cloned().or_else(|| match ns.refers.borrow().get(&**s) {
                Some(Value::Var(v)) => Some(v.clone()),
                _ => None,
            }),
            (Some(q), n) => {
                let alias = ns.aliases.borrow().get(q).cloned();
                let other = self.env.find_ns(alias.as_deref().unwrap_or(q));
                other.and_then(|o| o.vars.borrow().get(n).cloned())
            }
        };
        // A native namespace wins over a user one of its name (`ns::resolve_global`'s order).
        if let (Some(_), _) = crate::value::split_ns(s)
            && crate::ns::resolve_global(&mut eval::at(self.env, 0), s)
                .is_ok_and(|v| matches!(v, Value::Builtin(_)))
        {
            var = None;
        }
        if let Some(v) = var {
            let k = pool(&mut self.pool.borrow_mut().vars, (Gc::downgrade(&v), s.clone()), |a, b| Weak::ptr_eq(&a.0, &b.0) && a.1 == b.1)?;
            let k = self.link(Kind::Var, k)?;
            return self.op(Op::Var(d, k));
        }
        let k = pool(&mut self.pool.borrow_mut().globals, s.clone(), |a, b| a == b)?;
        let k = self.link(Kind::Global, k)?;
        self.op(Op::Global(d, k))
    }

    /// The core row a head names, if no local or var hides it.
    fn row(&self, s: &str) -> Option<&'static CoreFn> {
        let ns = self.env.current_ns();
        if self.bound(s)
            || crate::value::split_ns(s).0.is_some()
            || ns.vars.borrow().contains_key(s)
            || ns.refers.borrow().contains_key(s)
        {
            return None;
        }
        corelib::core(s)
    }

    /// Each of `fs` in a register of its own, side by side from the result.
    fn run(&mut self, fs: &[Form]) -> Result<R> {
        let base = self.next;
        for f in fs {
            let r = self.reg()?;
            self.expr(f, r, false)?;
        }
        Ok(base)
    }

    fn expr(&mut self, f: &Form, d: R, tail: bool) -> Result<()> {
        if self.nest >= MAX_NEST {
            return match f {
                Form::List(_) | Form::Vector(_) | Form::Map(_) | Form::Set(_) => self.tree(f, d, tail),
                _ => self.atom(f, d),
            };
        }
        let mark = self.next;
        let outer = self.line;
        if let Form::List(v) = f
            && v.line() != 0
        {
            self.line = v.line();
        }
        self.nest += 1;
        let r = match f {
            Form::Vector(v) => self.run(v).and_then(|b| {
                let n = small(v.len())?;
                self.op(Op::Vec(d, b, n))
            }),
            Form::Map(kv) if kv.iter().all(|(k, _)| matches!(k, Form::Keyword(_))) => self.map(kv, d),
            Form::List(v) if !v.is_empty() => self.list(f, v, d, tail),
            Form::List(_) | Form::Map(_) | Form::Set(_) | Form::BigInt(_) | Form::Ratio(..) | Form::Decimal(..) => {
                self.tree(f, d, tail)
            }
            _ => self.atom(f, d),
        };
        self.nest -= 1;
        self.line = outer;
        self.next = mark;
        r
    }

    #[inline(never)]
    fn map(&mut self, kv: &[(Form, Form)], d: R) -> Result<()> {
        let b = self.next;
        for (k, v) in kv {
            for x in [k, v] {
                let r = self.reg()?;
                self.expr(x, r, false)?;
            }
        }
        self.op(Op::Map(d, b, small(kv.len())?))
    }

    #[inline(never)]
    fn atom(&mut self, f: &Form, d: R) -> Result<()> {
        let v = match f {
            Form::Nil => Value::Nil,
            Form::Bool(b) => Value::Bool(*b),
            Form::Int(n) => match i16::try_from(*n) {
                Ok(n) => return self.op(Op::Small(d, n)),
                Err(_) => Value::Int(*n),
            },
            Form::Char(c) => Value::Char(*c),
            Form::Str(s) => {
                mem::check(s.len() + 16)?;
                Value::string(s)
            }
            // The form's own name: no copy, and none at all for a name in flash (CADR-0238).
            Form::Keyword(s) => Value::keyword_text(s.clone()),
            Form::Symbol(s) => return self.symbol(s, d),
            _ => return self.tree(f, d, false),
        };
        self.konst(d, v)
    }

    fn list(&mut self, f: &Form, v: &[Form], d: R, tail: bool) -> Result<()> {
        let args = &v[1..];
        if let Form::Symbol(h) = &v[0]
            && let Some(def) = forms::find(h)
            && (!def.shadowable
                || !self.bound(h) && self.env.var(h).is_none_or(|x| x.root.borrow().is_none()))
        {
            return self.form(def.name, f, args, d, tail);
        }
        if let Form::Symbol(h) = &v[0]
            && let Some(row) = self.row(h)
        {
            let b = self.run(args)?;
            let k = pool(&mut self.pool.borrow_mut().rows, row, |a, b| core::ptr::eq(*a, *b))?;
            let k = self.link(Kind::Row, k)?;
            if let Some(f) = fast_kind(row.name, args.len()) {
                return self.op(Op::Fast(d, f, b, k));
            }
            return self.op(Op::Core(d, k, b, small(args.len())?));
        }
        let b = self.run(v)?;
        self.op(Op::Call(d, b, small(args.len())?))
    }

    fn branch(&mut self, test: &Form, jump_if: bool) -> Result<Pc> {
        let r = self.reg()?;
        self.expr(test, r, false)?;
        self.next = r;
        self.jump(Op::Test(r, jump_if, 0))
    }

    fn form(&mut self, name: &str, f: &Form, a: &[Form], d: R, tail: bool) -> Result<()> {
        match (name, a) {
            ("do", _) => self.body(a, d, tail),
            ("if" | "if-not" | "when" | "when-not", [t, rest @ ..])
                if matches!(name, "when" | "when-not") || (!rest.is_empty() && rest.len() <= 2) =>
            {
                let is_when = matches!(name, "when" | "when-not");
                let j = self.branch(t, matches!(name, "if-not" | "when-not"))?;
                if is_when {
                    self.body(rest, d, tail)?;
                } else {
                    self.expr(&rest[0], d, tail)?;
                }
                let e = self.jump(Op::Jump(0))?;
                self.patch(j);
                self.body(if is_when { &[] } else { &rest[1..] }, d, tail)?;
                self.patch(e);
                Ok(())
            }
            ("cond", _) if a.len() % 2 == 0 => {
                let mut ends = Vec::new();
                for pair in a.chunks_exact(2) {
                    let j = self.branch(&pair[0], false)?;
                    self.expr(&pair[1], d, tail)?;
                    let e = self.jump(Op::Jump(0))?;
                    push(&mut ends, e)?;
                    self.patch(j);
                }
                self.konst(d, Value::Nil)?;
                ends.into_iter().for_each(|e| self.patch(e));
                Ok(())
            }
            ("and" | "or", [init @ .., last]) => {
                let r = self.reg()?;
                let mut ends = Vec::new();
                for x in init {
                    self.expr(x, r, false)?;
                    let e = self.jump(if name == "and" { Op::JumpF(r, 0) } else { Op::JumpT(r, 0) })?;
                    push(&mut ends, e)?;
                }
                self.expr(last, r, tail)?;
                ends.into_iter().for_each(|e| self.patch(e));
                self.op(Op::Take(d, r))
            }
            ("case", [e, clauses @ ..]) => self.case(f, e, clauses, d, tail),
            ("let", [Form::Vector(b), body @ ..]) if simple(b) => {
                let first = self.next;
                let n = self.bind(b)?;
                self.body(body, d, tail)?;
                self.unbind(n, first, d)
            }
            ("loop", [Form::Vector(b), body @ ..]) if plain(b) => {
                let first = self.next;
                let n = self.bind(b)?;
                let count = small(b.len() / 2)?;
                let save = self.target.replace((first, count, self.here()));
                self.body(body, d, true)?;
                self.target = save;
                self.unbind(n, first, d)
            }
            ("recur", _) if tail && self.target.is_some_and(|t| t.1 as usize == a.len()) => {
                let (to, n, pc) = self.target.unwrap_or_default();
                let from = self.run(a)?;
                self.op(Op::Recur { to, from, n, pc })
            }
            ("->" | "->>", [_, ..]) => match forms::find(name) {
                Some(forms::FormDef { f: forms::FormFn::Macro(m), .. }) if let Ok(x) = m(a) => self.expr(&x, d, tail),
                _ => self.tree(f, d, tail),
            },
            ("fn" | "fn*", [first, ..]) if !matches!(first, Form::Symbol(_)) => self.site(f, a, d),
            (forms::fnarity::CLEAR, [Form::Symbol(s)]) => match self.local(s) {
                Some(r) => self.op(Op::Take(d, r)),
                None => self.tree(f, d, tail),
            },
            _ => self.tree(f, d, tail),
        }
    }

    /// Bind `[name init ...]`; returns the scope length to go back to.
    fn bind(&mut self, b: &[Form]) -> Result<usize> {
        let n = self.scope.len();
        for pair in b.chunks_exact(2) {
            let r = self.reg()?;
            self.expr(&pair[1], r, false)?;
            match &pair[0] {
                Form::Symbol(s) => {
                    push(&mut self.scope, (s.clone(), r))?;
                }
                p => {
                    // `simple` checked the shape
                    if !self.pattern(p, r)? {
                        return Err(too_big());
                    }
                }
            }
        }
        Ok(n)
    }

    /// Leave a `let` or `loop`: its values are dropped, as its frame was.
    fn unbind(&mut self, n: usize, first: R, d: R) -> Result<()> {
        let end = self.next;
        self.scope.truncate(n);
        if end > first && !(first..end).contains(&d) {
            self.op(Op::Drop(first, end))?;
        }
        Ok(())
    }
}

/// True if `f` nests more than `n` levels.
fn deep(f: &Form, n: usize) -> bool {
    match f {
        Form::List(v) | Form::Vector(v) | Form::Set(v) => n == 0 || v.iter().any(|x| deep(x, n - 1)),
        Form::Map(kv) => n == 0 || kv.iter().any(|(k, x)| deep(k, n - 1) || deep(x, n - 1)),
        _ => false,
    }
}

/// Bindings of names and of patterns the compiler knows.
fn simple(b: &[Form]) -> bool {
    b.len() % 2 == 0
        && b.chunks_exact(2).all(|p| match &p[0] {
            Form::Vector(_) | Form::Map(_) => binds(&p[0], &mut Vec::new(), 0) == Ok(true),
            _ => plain(p),
        })
}

fn plain(b: &[Form]) -> bool {
    b.len() % 2 == 0 && b.chunks_exact(2).all(|p| matches!(&p[0], Form::Symbol(s) if s != "&" && !s.contains('/')))
}

#[inline(always)]
fn take(v: &mut Value) -> Value {
    core::mem::replace(v, Value::Nil)
}

/// `*slot = v`, without the call to drop the old value when it owns nothing (an integer, nil).
#[inline(always)]
fn put(slot: &mut Value, v: Value) {
    if matches!(slot, Value::Nil | Value::Bool(_) | Value::Int(_)) {
        core::mem::forget(core::mem::replace(slot, v))
    } else {
        *slot = v
    }
}

// The rows with an integer fast path (`Op::Fast`).
const F_ADD: u8 = 0;
const F_SUB: u8 = 1;
const F_MUL: u8 = 2;
const F_LT: u8 = 3;
const F_GT: u8 = 4;
const F_LE: u8 = 5;
const F_GE: u8 = 6;
const F_EQ: u8 = 7;
const F_QUOT: u8 = 8;
const F_REM: u8 = 9;
const F_MOD: u8 = 10;
// one argument
const F_INC: u8 = 11;
const F_DEC: u8 = 12;
const F_ZERO: u8 = 13;
const F_POS: u8 = 14;
const F_NEG: u8 = 15;

/// Which fast path a call of core row `name` with `n` arguments has.
fn fast_kind(name: &str, n: usize) -> Option<u8> {
    let f = match (name, n) {
        ("+", 2) => F_ADD,
        ("-", 2) => F_SUB,
        ("*", 2) => F_MUL,
        ("<", 2) => F_LT,
        (">", 2) => F_GT,
        ("<=", 2) => F_LE,
        (">=", 2) => F_GE,
        ("=", 2) => F_EQ,
        ("quot", 2) => F_QUOT,
        ("rem", 2) => F_REM,
        ("mod", 2) => F_MOD,
        ("inc", 1) => F_INC,
        ("dec", 1) => F_DEC,
        ("zero?", 1) => F_ZERO,
        ("pos?", 1) => F_POS,
        ("neg?", 1) => F_NEG,
        _ => return None,
    };
    Some(f)
}

#[inline(always)]
fn fast_arity(f: u8) -> u8 {
    if f >= F_INC { 1 } else { 2 }
}

/// Integer comparison shared by `fast()` and `run_unboxed_loop()`.
#[cfg_attr(target_os = "none", inline(never))]
#[cfg_attr(not(target_os = "none"), inline(always))]
fn fast_cmp(f: u8, x: i64, y: i64) -> bool {
    match f {
        F_LT => x < y,
        F_GT => x > y,
        F_LE => x <= y,
        F_GE => x >= y,
        _ => x == y,
    }
}

/// Checked `i64` arithmetic shared by `fast()` and `run_unboxed_loop()`.
#[cfg_attr(target_os = "none", inline(never))]
#[cfg_attr(not(target_os = "none"), inline(always))]
fn checked_bin_i64(f: u8, x: i64, y: i64) -> Option<i64> {
    match f {
        F_ADD => x.checked_add(y),
        F_SUB => x.checked_sub(y),
        F_MUL => x.checked_mul(y),
        F_QUOT => x.checked_div(y),
        _ => match x.checked_rem(y) {
            Some(r) if f == F_MOD && r != 0 && (r < 0) != (y < 0) => Some(r + y),
            r => r,
        },
    }
}

/// The row's result on integers, as the row gives it; `None`: the row must run (not integers,
/// an overflow, a division by zero).
#[inline(always)]
fn fast(f: u8, a: &[Value]) -> Option<Value> {
    let Value::Int(x) = a[0] else { return None };
    let (f, y) = if f >= F_INC {
        let (bf, imm) = unary_as_binimm(f);
        (bf, i64::from(imm))
    } else {
        let Value::Int(y) = a[1] else { return None };
        (f, y)
    };
    if (F_LT..=F_EQ).contains(&f) {
        Some(Value::Bool(fast_cmp(f, x, y)))
    } else {
        checked_bin_i64(f, x, y).map(Value::Int)
    }
}

#[inline(always)]
fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

#[inline(never)]
pub(crate) fn run(p: &Proto, up: &Locals, args: &mut [Value], env: &Env, depth: usize) -> Result<Value> {
    if depth >= eval::MAX_EVAL_DEPTH {
        return Err(Error::StackOverflow);
    }
    eval::tick(env)?;
    let mut regs = {
        let mut pool = p.pool.borrow_mut();
        pool.active += 1;
        pool.spare.pop().unwrap_or_default()
    };
    let r = enter(p, up, args, env, depth, &mut regs);
    // drop the values first: no pool borrow while they go; keep Nil-filled length for reuse
    let used = (p.regs as usize).min(regs.len());
    nils(&mut regs[..used]);
    debug_assert!(regs.iter().all(|v| matches!(v, Value::Nil)));
    let mut pool = p.pool.borrow_mut();
    pool.active -= 1;
    if pool.active == 0 {
        pool.spare = Vec::new();
    } else if pool.spare.len() < SPARE && regs.capacity() <= SPARE_REGS {
        pool.spare.push(regs);
    }
    r
}

#[inline(always)]
fn enter(p: &Proto, up: &Locals, args: &mut [Value], env: &Env, depth: usize, regs: &mut Vec<Value>) -> Result<Value> {
    let n = p.regs as usize;
    if regs.capacity() < n {
        mem::reserve_exact(regs, n - regs.len())?;
    }
    if regs.len() < n {
        regs.resize_with(n, || Value::Nil);
    }
    let g = &mut regs[..n];
    match p.more().rest {
        None => {
            for (dst, a) in g.iter_mut().zip(args.iter_mut()) {
                put(dst, take(a));
            }
        }
        Some(req) => variadic(g, args, req)?,
    }
    let mut pc = 0usize;
    let r = step(p, up, g, env, depth, &mut pc);
    if r.is_err() {
        failed(env, pc.saturating_sub(1));
    }
    r
}

/// `fill(Nil)`, with no call to drop a value that owns nothing.
#[inline(always)]
fn nils(a: &mut [Value]) {
    a.iter_mut().for_each(|x| put(x, Value::Nil));
}

/// `run`'s loop; `pc` stays past the word that ran last, for an error.
#[inline(always)]
fn step(p: &Proto, up: &Locals, g: &mut [Value], env: &Env, depth: usize, at: &mut usize) -> Result<Value> {
    let ops: &[Op] = &p.ops;
    let mut same_epoch = env.epoch() == p.epoch;
    let mut deopted_mask: u32 = 0;
    loop {
        let op = &ops[*at];
        *at += 1;
        match *op {
            Op::Const(d, k) => {
                let v = match &p.pool.borrow().consts[p.link[k as usize] as usize] {
                    Value::Int(n) => Value::Int(*n),
                    v => v.clone(),
                };
                put(&mut g[d as usize], v)
            }
            Op::Small(d, n) => put(&mut g[d as usize], Value::Int(n as i64)),
            Op::Move(d, s) => match g[s as usize] {
                Value::Int(n) => put(&mut g[d as usize], Value::Int(n)),
                ref v => g[d as usize] = v.clone(),
            },
            Op::Take(d, s) => {
                let v = take(&mut g[s as usize]);
                put(&mut g[d as usize], v)
            }
            Op::Drop(a, b) => g[a as usize..b as usize].fill(Value::Nil),
            Op::Var(d, k) => {
                if same_epoch {
                    var(p, k, &mut g[d as usize], env)?
                } else {
                    let name = p.pool.borrow().vars[p.link[k as usize] as usize].1.clone();
                    g[d as usize] = moved(&name, env, depth)?
                }
            }
            Op::Global(d, k) => {
                global(p, k, &mut g[d as usize], env, depth)?;
                same_epoch = env.epoch() == p.epoch;
            }
            Op::Up(d, i) => g[d as usize] = captured(up, i),
            Op::Closure(d, k) => {
                closure(p, up, g, d, k, env)?;
                same_epoch = env.epoch() == p.epoch;
            }
            Op::Bind(r, k) => {
                bind(p, up, g, r, k, env, depth)?;
                same_epoch = env.epoch() == p.epoch;
            }
            Op::Case(r, k) => *at = case(p, g, r, k)? as usize,
            Op::Jump(t) => *at = t as usize,
            Op::Test(r, _, t) | Op::JumpF(r, t) | Op::JumpT(r, t) => {
                let (is_test, when) = match *op {
                    Op::Test(_, w, _) => (true, w),
                    Op::JumpT(..) => (false, true),
                    _ => (false, false),
                };
                let taken = truthy(&g[r as usize]) == when;
                if is_test || !taken {
                    put(&mut g[r as usize], Value::Nil);
                }
                if taken {
                    *at = t as usize;
                }
            }
            // No tick: a row is no loop, and a row that loops ticks for each item itself. The
            // steps are counted at each call and each backward jump (`run`, `Recur`, `Tree`).
            Op::Core(d, row, b, _) | Op::Fast(d, _, b, row) => {
                let n = match *op {
                    Op::Fast(_, f, _, _) => {
                        if same_epoch
                            && let Some(v) = fast(f, &g[b as usize..])
                        {
                            put(&mut g[d as usize], v);
                            continue;
                        }
                        fast_arity(f)
                    }
                    Op::Core(_, _, _, n) => n,
                    _ => 0,
                };
                let row = p.pool.borrow().rows[p.link[row as usize] as usize];
                if same_epoch {
                    core_call(row, g, d, b, n, env, depth)?
                } else {
                    core_moved(row, g, d, b, n, env, depth)?
                }
                same_epoch = env.epoch() == p.epoch;
            }
            // The callee's `run` (or the evaluator it calls) counts the step.
            Op::Call(d, b, n) => {
                call(g, d, b, n, env, depth)?;
                same_epoch = env.epoch() == p.epoch;
            }
            Op::Vec(d, b, n) => vector(g, d, b, n)?,
            Op::Map(d, b, n) => map(g, d, b, n)?,
            Op::Tree(d, k, tail) => {
                let jump = tree(p, up, g, d, k, tail, env, depth)?;
                same_epoch = env.epoch() == p.epoch;
                if let Some(t) = jump {
                    eval::tick(env)?;
                    *at = t as usize;
                }
            }
            Op::Recur { to, from, n, pc: t } => {
                eval::tick(env)?;
                for i in 0..n as usize {
                    let v = take(&mut g[from as usize + i]);
                    put(&mut g[to as usize + i], v);
                }
                *at = t as usize;
                if same_epoch
                    && let Some(m) = p.more.as_deref()
                    && !m.iloops.is_empty()
                    && UNBOXED.load(portable_atomic::Ordering::Relaxed)
                {
                    match dispatch_unboxed(&m.iloops, g, env, t, &mut deopted_mask) {
                        UnboxedExit::Ret(r) => return Ok(take(&mut g[r as usize])),
                        UnboxedExit::Jump(pc) | UnboxedExit::Deopt(pc) => *at = pc as usize,
                    }
                }
            }
            Op::Ret(r) => return Ok(take(&mut g[r as usize])),
        }
    }
}

/// Out-of-line entry gate for `run_unboxed_loop`: checks per-call `deopted_mask` and
/// `header_int_mask` without growing `vm::run`'s stack frame.
#[inline(never)]
fn dispatch_unboxed(
    iloops: &[ILoop],
    g: &mut [Value],
    env: &Env,
    entry_pc: Pc,
    deopted_mask: &mut u32,
) -> UnboxedExit {
    let Some((idx, iloop)) = iloops.iter().enumerate().find(|(_, l)| l.entry_pc == entry_pc) else {
        return UnboxedExit::Jump(entry_pc);
    };
    if idx >= MAX_ILOOPS || (*deopted_mask >> idx) & 1 != 0 {
        return UnboxedExit::Jump(entry_pc);
    }
    let mut mask = iloop.header_int_mask;
    while mask != 0 {
        let r = mask.trailing_zeros() as usize;
        if !matches!(g.get(r), Some(Value::Int(_))) {
            return UnboxedExit::Jump(entry_pc);
        }
        mask &= mask - 1;
    }
    let exit = run_unboxed_loop(iloop, g, &env.hooks().steps);
    if matches!(exit, UnboxedExit::Deopt(_)) {
        *deopted_mask |= 1u32 << idx;
    }
    exit
}

/// Register file state for `run_unboxed_loop` (136 B, passed by single pointer to helpers).
struct UState {
    vals: [i64; MAX_UNBOXED_REGS],
    int_m: u16,
    bool_m: u16,
    true_m: u16,
    boxed_m: u16,
}

#[cfg_attr(target_os = "none", inline(never))]
fn unbox_init(g: &[Value], st: &mut UState) {
    for (r, slot) in g.iter().take(MAX_UNBOXED_REGS).enumerate() {
        let bit = 1u16 << r;
        match *slot {
            Value::Int(x) => {
                st.vals[r] = x;
                st.int_m |= bit;
            }
            Value::Bool(b) => {
                st.bool_m |= bit;
                if b {
                    st.true_m |= bit;
                }
            }
            Value::Nil => {}
            _ => st.boxed_m |= bit,
        }
    }
}

#[cfg_attr(target_os = "none", inline(never))]
fn materialize(g: &mut [Value], st: &UState) {
    for (r, slot) in g.iter_mut().take(MAX_UNBOXED_REGS).enumerate() {
        let bit = 1u16 << r;
        if st.boxed_m & bit == 0 {
            let v = if st.int_m & bit != 0 {
                Value::Int(st.vals[r])
            } else if st.bool_m & bit != 0 {
                Value::Bool(st.true_m & bit != 0)
            } else {
                Value::Nil
            };
            put(slot, v);
        }
    }
}

#[cold]
#[inline(never)]
fn boxed_move_take(g: &mut [Value], d: usize, s: usize, is_take: bool) {
    if d != s && d < g.len() && s < g.len() {
        let v = if is_take { take(&mut g[s]) } else { g[s].clone() };
        g[d] = v;
    }
}

#[cfg(not(target_os = "none"))]
#[cold]
#[inline(never)]
fn clear_boxed(g: &mut [Value], boxed_m: &mut u16, mask: u16) {
    let mut cb = *boxed_m & mask;
    *boxed_m &= !cb;
    while cb != 0 {
        if let Some(slot) = g.get_mut(cb.trailing_zeros() as usize) {
            put(slot, Value::Nil);
        }
        cb &= cb - 1;
    }
}

/// Clear all bits in `mask` to `Nil`, dropping any boxed slots in `g` (`r0..r3` = 0 stack args).
#[cfg_attr(target_os = "none", inline(never))]
#[cfg_attr(not(target_os = "none"), inline(always))]
fn clear_regs(g: &mut [Value], st: &mut UState, mask: u16) {
    #[cfg(not(target_os = "none"))]
    if st.boxed_m & mask != 0 {
        clear_boxed(g, &mut st.boxed_m, mask);
    }
    #[cfg(target_os = "none")]
    {
        let mut cb = st.boxed_m & mask;
        if cb != 0 {
            st.boxed_m &= !cb;
            while cb != 0 {
                if let Some(slot) = g.get_mut(cb.trailing_zeros() as usize) {
                    put(slot, Value::Nil);
                }
                cb &= cb - 1;
            }
        }
    }
    st.int_m &= !mask;
    st.bool_m &= !mask;
    st.true_m &= !mask;
}

/// Copy or take register `s` into `d` (`packed = d | (s << 4) | (is_take << 8)`, `r0..r3` = 0 stack args).
#[cfg_attr(target_os = "none", inline(never))]
#[cfg_attr(not(target_os = "none"), inline(always))]
fn unboxed_copy_reg(g: &mut [Value], st: &mut UState, packed: u16) {
    let d = (packed & 15) as usize;
    let s = ((packed >> 4) & 15) as usize;
    if d == s {
        return;
    }
    let is_take = (packed >> 8) != 0;
    let db = 1u16 << d;
    let sb = 1u16 << s;
    if st.boxed_m & sb != 0 {
        boxed_move_take(g, d, s, is_take);
        st.boxed_m |= db;
        if is_take {
            st.boxed_m &= !sb;
        }
        st.int_m &= !db;
        st.bool_m &= !db;
        st.true_m &= !db;
    } else {
        if st.boxed_m & db != 0 {
            clear_regs(g, st, db);
        }
        st.vals[d] = st.vals[s];
        #[cfg(target_os = "none")]
        for m in [&mut st.int_m, &mut st.bool_m, &mut st.true_m] {
            *m = (*m & !db) | if *m & sb != 0 { db } else { 0 };
            if is_take {
                *m &= !sb;
            }
        }
        #[cfg(not(target_os = "none"))]
        {
            st.int_m = (st.int_m & !db) | if st.int_m & sb != 0 { db } else { 0 };
            st.bool_m = (st.bool_m & !db) | if st.bool_m & sb != 0 { db } else { 0 };
            st.true_m = (st.true_m & !db) | if st.true_m & sb != 0 { db } else { 0 };
            if is_take {
                st.int_m &= !sb;
                st.bool_m &= !sb;
                st.true_m &= !sb;
            }
        }
    }
}

/// Execute `IOP_BIN` or `IOP_CMP` (`0 = deopt, 1 = fallthrough, 2 = branch taken`).
/// Outlined on `target_os = "none"` (`4 words in r0..r3`) so `run_unboxed_loop` has zero `i64` spills.
#[cfg(target_os = "none")]
#[inline(never)]
fn step_bin_cmp(g: &mut [Value], st: &mut UState, op: &IOp) -> u8 {
    let is_cmp_op = op.op == IOP_CMP;
    let is_imm = if is_cmp_op { op.flags & 4 != 0 } else { op.flags & 1 != 0 };
    let s1 = (op.b & 15) as usize;
    let y = if is_imm {
        if (st.int_m >> s1) & 1 == 0 {
            return 0;
        }
        i64::from(op.imm)
    } else {
        let s2 = (op.c & 15) as usize;
        if ((st.int_m >> s1) & (st.int_m >> s2)) & 1 == 0 {
            return 0;
        }
        st.vals[s2]
    };
    let x = st.vals[s1];
    if is_cmp_op {
        let res = fast_cmp(op.fk, x, y);
        if op.clear_mask != 0 {
            clear_regs(g, st, op.clear_mask);
        }
        if res == ((op.flags & 1) != 0) { 2 } else { 1 }
    } else {
        let d = (op.a & 15) as usize;
        let db = 1u16 << d;
        if (F_LT..=F_EQ).contains(&op.fk) {
            let res = fast_cmp(op.fk, x, y);
            clear_regs(g, st, op.clear_mask | db);
            st.bool_m |= db;
            if res {
                st.true_m |= db;
            }
        } else {
            let Some(res) = checked_bin_i64(op.fk, x, y) else {
                return 0;
            };
            clear_regs(g, st, op.clear_mask | db);
            st.vals[d] = res;
            st.int_m |= db;
        }
        1
    }
}

/// Pure leaf AOT unboxed `i64` micro-op executor (`#[inline(never)]` so `vm::run` stack stays `<= 256 B`).
#[inline(never)]
fn run_unboxed_loop(iloop: &ILoop, g: &mut [Value], steps_cell: &core::cell::Cell<u32>) -> UnboxedExit {
    stat_entry();
    let mut st = UState {
        vals: [0i64; MAX_UNBOXED_REGS],
        int_m: 0,
        bool_m: 0,
        true_m: 0,
        boxed_m: 0,
    };
    unbox_init(g, &mut st);
    #[cfg(not(target_os = "none"))]
    let mut steps = steps_cell.get();
    let mut pc = 0usize;

    let exit = loop {
        let Some(op) = iloop.ops.get(pc) else {
            break UnboxedExit::Jump(iloop.entry_pc);
        };
        pc += 1;
        match op.op {
            IOP_INT => {
                let d = (op.a & 15) as usize;
                let db = 1u16 << d;
                clear_regs(g, &mut st, db);
                let [i0, i1] = op.imm.to_le_bytes();
                let [c0, c1] = op.clear_mask.to_le_bytes();
                st.vals[d] = i64::from_le_bytes([op.b, op.c, op.fk, op.flags, i0, i1, c0, c1]);
                st.int_m |= db;
            }
            IOP_SCALAR => {
                let db = 1u16 << (op.a & 15);
                clear_regs(g, &mut st, db);
                if op.b != 0 {
                    st.bool_m |= db;
                    if op.b == 2 {
                        st.true_m |= db;
                    }
                }
            }
            IOP_COPY => {
                let p = u16::from(op.a & 15)
                    | (u16::from(op.b & 15) << 4)
                    | (u16::from(op.flags & 1) << 8);
                unboxed_copy_reg(g, &mut st, p);
            }
            IOP_DROP => {
                let mask = range_mask16(op.a, op.b);
                if mask != 0 {
                    clear_regs(g, &mut st, mask);
                }
            }
            IOP_BR => {
                let taken = if op.flags & 8 != 0 {
                    true
                } else {
                    let bit = 1u16 << (op.b & 15);
                    let cond = ((st.int_m | st.boxed_m | st.true_m) & bit) != 0;
                    let t = cond == ((op.flags & 1) != 0);
                    if (op.flags & 4 != 0) || !t {
                        clear_regs(g, &mut st, bit);
                    }
                    t
                };
                if taken {
                    let target = iop_target(op);
                    if op.flags & 2 != 0 {
                        break UnboxedExit::Jump(target);
                    }
                    pc = target as usize;
                }
            }
            IOP_BIN => {
                #[cfg(target_os = "none")]
                if step_bin_cmp(g, &mut st, op) == 0 {
                    break UnboxedExit::Deopt(op.deopt_pc);
                }
                #[cfg(not(target_os = "none"))]
                {
                    let s1 = (op.b & 15) as usize;
                    let d = (op.a & 15) as usize;
                    let db = 1u16 << d;
                    let is_imm = op.flags & 1 != 0;
                    let y = if is_imm {
                        if (st.int_m >> s1) & 1 == 0 {
                            break UnboxedExit::Deopt(op.deopt_pc);
                        }
                        i64::from(op.imm)
                    } else {
                        let s2 = (op.c & 15) as usize;
                        if ((st.int_m >> s1) & (st.int_m >> s2)) & 1 == 0 {
                            break UnboxedExit::Deopt(op.deopt_pc);
                        }
                        st.vals[s2]
                    };
                    let x = st.vals[s1];
                    if (F_LT..=F_EQ).contains(&op.fk) {
                        let res = fast_cmp(op.fk, x, y);
                        clear_regs(g, &mut st, op.clear_mask | db);
                        st.bool_m |= db;
                        if res {
                            st.true_m |= db;
                        }
                    } else {
                        let Some(res) = checked_bin_i64(op.fk, x, y) else {
                            break UnboxedExit::Deopt(op.deopt_pc);
                        };
                        let kill = op.clear_mask | db;
                        if st.boxed_m & kill != 0 {
                            clear_regs(g, &mut st, kill);
                        } else {
                            st.int_m &= !kill;
                            st.bool_m &= !kill;
                            st.true_m &= !kill;
                        }
                        st.vals[d] = res;
                        st.int_m |= db;
                    }
                }
            }
            IOP_CMP => {
                #[cfg(target_os = "none")]
                match step_bin_cmp(g, &mut st, op) {
                    0 => break UnboxedExit::Deopt(op.deopt_pc),
                    2 => {
                        let target = iop_target(op);
                        if op.flags & 2 != 0 {
                            break UnboxedExit::Jump(target);
                        }
                        pc = target as usize;
                    }
                    _ => {}
                }
                #[cfg(not(target_os = "none"))]
                {
                    let s1 = (op.b & 15) as usize;
                    let y = if op.flags & 4 != 0 {
                        if (st.int_m >> s1) & 1 == 0 {
                            break UnboxedExit::Deopt(op.deopt_pc);
                        }
                        i64::from(op.imm)
                    } else {
                        let s2 = (op.c & 15) as usize;
                        if ((st.int_m >> s1) & (st.int_m >> s2)) & 1 == 0 {
                            break UnboxedExit::Deopt(op.deopt_pc);
                        }
                        st.vals[s2]
                    };
                    let res = fast_cmp(op.fk, st.vals[s1], y);
                    if op.clear_mask != 0 {
                        clear_regs(g, &mut st, op.clear_mask);
                    }
                    if res == ((op.flags & 1) != 0) {
                        let target = iop_target(op);
                        if op.flags & 2 != 0 {
                            break UnboxedExit::Jump(target);
                        }
                        pc = target as usize;
                    }
                }
            }
            IOP_RECUR => {
                #[cfg(target_os = "none")]
                {
                    let next_steps = steps_cell.get().wrapping_add(1);
                    if mem::low() || next_steps % crate::env::CANCEL_EVERY == 0 {
                        break UnboxedExit::Jump(op.deopt_pc);
                    }
                    steps_cell.set(next_steps);
                }
                #[cfg(not(target_os = "none"))]
                {
                    let next_steps = steps.wrapping_add(1);
                    if mem::low() || next_steps % crate::env::CANCEL_EVERY == 0 {
                        break UnboxedExit::Jump(op.deopt_pc);
                    }
                    steps = next_steps;
                }
                let to = op.a as usize;
                let from = op.b as usize;
                let n = op.c as usize;
                #[cfg(not(target_os = "none"))]
                if st.boxed_m == 0 && to + n <= MAX_UNBOXED_REGS && from + n <= MAX_UNBOXED_REGS {
                    let has_bool = st.bool_m != 0;
                    let mut i = 0;
                    while i < n {
                        let d = to + i;
                        let s = from + i;
                        if d != s {
                            let clr = (1u16 << d) | (1u16 << s);
                            st.vals[d] = st.vals[s];
                            st.int_m = (st.int_m & !clr) | (((st.int_m >> s) & 1) << d);
                            if has_bool {
                                st.bool_m = (st.bool_m & !clr) | (((st.bool_m >> s) & 1) << d);
                                st.true_m = (st.true_m & !clr) | (((st.true_m >> s) & 1) << d);
                            }
                        }
                        i += 1;
                    }
                    pc = 0;
                    continue;
                }
                for i in 0..n {
                    let p = (((to + i) & 15) as u16) | ((((from + i) & 15) as u16) << 4) | 256;
                    unboxed_copy_reg(g, &mut st, p);
                }
                pc = 0;
            }
            IOP_RET => break UnboxedExit::Ret(op.a & 15),
            _ => break UnboxedExit::Deopt(op.deopt_pc),
        }
    };

    #[cfg(not(target_os = "none"))]
    steps_cell.set(steps);
    materialize(g, &st);
    if matches!(exit, UnboxedExit::Deopt(_)) {
        stat_deopt();
    } else {
        stat_exit();
    }
    exit
}

/// For the generator and its test only: it compiles everything, unmetered, into the `Env`'s pool.
/// The code words of every function of `env`, nested `fn` forms included: what the generator of
/// `vm_code.rs` writes (`tests/vm.rs`). Nested functions are compiled over a scope of nils.
#[doc(hidden)]
pub fn words(env: &Env) -> Vec<(alloc::string::String, bool)> {
    let mut out = Vec::new();
    for ns in env.namespaces() {
        let roots: Vec<Value> = ns.vars.borrow().values().filter_map(|v| v.root.borrow().clone()).collect();
        for v in &roots {
            if let Value::Fn(c) = v {
                words_of(c, env, &mut out, 0);
            }
        }
    }
    out
}

fn words_of(c: &Closure, env: &Env, out: &mut Vec<(alloc::string::String, bool)>, depth: usize) {
    let _home = crate::ns::Home::enter(env, c);
    for a in c.arities.iter() {
        let Ok(Some(p)) = compile(c, a, env, &a.body, None) else { continue };
        out.push((alloc::format!("{:?}", &p.ops[..]), matches!(p.ops, Code::Flash(_))));
        if depth > 8 {
            continue;
        }
        for site in p.more().sites.iter() {
            let b: Vec<(Name, Value)> = site.captures.iter().map(|(n, _)| (n.clone(), Value::Nil)).collect();
            let scope: Locals = if b.is_empty() { None } else { Some(Gc::new(Frame::new(b, None))) };
            if let Ok(Value::Fn(f)) = eval::make_fn(env, &site.args, &scope) {
                f.arities.iter().for_each(|a| a.proto.site.set(true));
                words_of(&f, env, out, depth + 1);
            }
        }
    }
}

/// The number of constants in `env`'s shared pool (tests).
#[doc(hidden)]
pub fn pool_len(env: &Env) -> usize {
    env.pool().borrow().consts.len()
}

/// For the benchmark, approximate: heap held by compiled code in `env`, by part, in device blocks
/// (inner vectors by length, entries as on wasm32; the forms trees keep and functions that only an
/// atom or a frame holds are not counted):
/// `[functions, proto, links, heap words, more, sites, patterns, cases, trees, loops, pool]`.
#[doc(hidden)]
pub fn census(env: &Env) -> [usize; 11] {
    let b = |n: usize| if n == 0 { 0 } else { mem::block_size(n) };
    let mut out = [0usize; 11];
    let mut seen = alloc::collections::BTreeSet::new();
    let mut todo: Vec<Gc<[Arity]>> = Vec::new();
    for ns in env.namespaces() {
        for v in ns.vars.borrow().values() {
            if let Some(Value::Fn(c)) = &*v.root.borrow() {
                todo.push(c.arities.clone());
            }
        }
    }
    while let Some(ars) = todo.pop() {
        if !seen.insert(Gc::as_ptr(&ars) as *const u8 as usize) {
            continue;
        }
        for a in ars.iter() {
            let Some((_, Some(p))) = &*a.proto.code.borrow() else { continue };
            out[0] += 1;
            out[1] += b(8 + core::mem::size_of::<Proto>());
            out[2] += b(2 * p.link.len());
            if let Code::Heap(o) = &p.ops {
                out[3] += b(core::mem::size_of::<Op>() * o.len());
            }
            let Some(m) = &p.more else { continue };
            out[4] += b(core::mem::size_of::<More>());
            out[5] += b(m.sites.len() * core::mem::size_of::<Site>());
            for x in m.sites.iter() {
                out[5] += b(x.captures.len() * core::mem::size_of::<(Name, Src)>());
            }
            out[6] += b(m.pats.len() * core::mem::size_of::<Pat>());
            for x in m.pats.iter() {
                out[6] += b(x.scope.len() * 12) + b(x.to.len() * 12);
            }
            out[7] += b(m.cases.len() * core::mem::size_of::<Case>());
            for x in m.cases.iter() {
                out[7] += b(x.tests.len() * 4);
            }
            out[8] += b(m.trees.len() * core::mem::size_of::<(Form, Vec<(Name, R, bool)>)>());
            for x in m.trees.iter() {
                out[8] += b(x.1.len() * core::mem::size_of::<(Name, R, bool)>());
            }
            out[9] += b(m.loops.len() * core::mem::size_of::<Option<(R, u8, Pc)>>())
                + b(m.iloops.len() * core::mem::size_of::<ILoop>());
            for l in m.iloops.iter() {
                out[9] += b(l.ops.len() * core::mem::size_of::<IOp>());
            }
            for site in m.sites.iter() {
                if let Some(t) = site.template.get() {
                    todo.push(t.arities.clone());
                }
            }
        }
    }
    let pool = env.pool().borrow();
    out[10] = b(pool.consts.capacity() * core::mem::size_of::<Value>())
        + b(pool.vars.capacity() * core::mem::size_of::<(Weak<Var>, Text)>())
        + b(pool.globals.capacity() * core::mem::size_of::<Text>())
        + b(pool.rows.capacity() * core::mem::size_of::<&CoreFn>());
    out
}

/// The arguments of a variadic call: the fixed ones, then the rest as one list (or nil).
#[inline(never)]
fn variadic(g: &mut [Value], args: &mut [Value], req: usize) -> Result<()> {
    let (fixed, rest) = args.split_at_mut(req.min(args.len()));
    for (dst, a) in g[..fixed.len()].iter_mut().zip(fixed.iter_mut()) {
        put(dst, take(a));
    }
    let tail = if rest.is_empty() {
        Value::Nil
    } else {
        let mut items = mem::with_capacity(rest.len())?;
        items.extend(rest.iter_mut().map(take));
        Value::list(items)?
    };
    put(&mut g[req], tail);
    Ok(())
}

/// The frame of the locals in `scope`, over the captured one.
fn frame(g: &mut [Value], scope: &[(Name, R, bool)], up: &Locals) -> Result<Locals> {
    let mut b = mem::with_capacity(scope.len())?;
    b.extend(scope.iter().map(|(n, r, last)| {
        let v = &mut g[*r as usize];
        (n.clone(), if *last { take(v) } else { v.clone() })
    }));
    mem::check(core::mem::size_of::<Frame>() + 64)?;
    Ok(Some(Gc::new(Frame::new(b, up.clone()))))
}

#[inline(never)]
fn bind(p: &Proto, up: &Locals, g: &mut [Value], r: R, k: u16, env: &Env, depth: usize) -> Result<()> {
    let pat = &p.more().pats[k as usize];
    let locals = if pat.scope.is_empty() { up.clone() } else { frame(g, &pat.scope, up)? };
    let v = take(&mut g[r as usize]);
    let mut out = mem::with_capacity(pat.to.len())?;
    crate::destructure::bind(&mut eval::at(env, depth + COST_PAT), &locals, &pat.form, v, &mut out)?;
    // a name bound twice: the last wins
    for (n, v) in out {
        match pat.to.iter().find(|(m, _)| *m == n) {
            Some((_, r)) => g[*r as usize] = v,
            None => return Err(Error::Eval(alloc::format!("a pattern bound an unknown name: {n}"))),
        }
    }
    Ok(())
}

#[inline(never)]
fn case(p: &Proto, g: &mut [Value], r: R, k: u16) -> Result<Pc> {
    let c = &p.more().cases[k as usize];
    let v = take(&mut g[r as usize]);
    let pool = p.pool.borrow();
    for (t, pc) in c.tests.iter() {
        if pool.consts[*t as usize].try_equiv(&v)? {
            return Ok(*pc);
        }
    }
    c.default
        .ok_or_else(|| Error::Eval(alloc::format!("No matching clause: {}", crate::print(&v))))
}

/// Captured value `i`. The frame is the one the site made, so it has that index.
#[inline(never)]
fn captured(up: &Locals, i: u16) -> Value {
    match up {
        Some(f) => {
            let b = f.bindings.borrow();
            debug_assert!((i as usize) < b.len(), "a captured index outside its frame");
            b.get(i as usize).map_or(Value::Nil, |x| x.1.clone())
        }
        None => {
            debug_assert!(false, "a captured value with no frame");
            Value::Nil
        }
    }
}

/// Make a closure at site `k` over the locals it names.
#[inline(never)]
fn closure(p: &Proto, up: &Locals, g: &mut [Value], d: R, k: u16, env: &Env) -> Result<()> {
    let site = &p.more().sites[k as usize];
    let scope: Locals = if site.captures.is_empty() {
        None
    } else {
        let mut b = mem::with_capacity(site.captures.len())?;
        b.extend(site.captures.iter().map(|(n, s)| {
            let v = match *s {
                Src::Reg(r) => g[r as usize].clone(),
                Src::Up(i) => captured(up, i),
            };
            (n.clone(), v)
        }));
        mem::check(core::mem::size_of::<Frame>() + 64)?;
        Some(Gc::new(Frame::new(b, None)))
    };
    g[d as usize] = match site.template.get() {
        Some(t) => {
            mem::check(core::mem::size_of::<Closure>() + 16)?;
            Value::Fn(Gc::new(t.over(scope)?.with_home(&env.current_ns())))
        }
        None => {
            let v = eval::make_fn(env, &site.args, &scope)?;
            if let Value::Fn(c) = &v {
                for a in c.arities.iter() {
                    a.proto.site.set(true);
                }
                let _ = site.template.set(c.over(None)?);
            }
            v
        }
    };
    Ok(())
}

#[inline(never)]
fn var(p: &Proto, k: u16, d: &mut Value, env: &Env) -> Result<()> {
    let pool = p.pool.borrow();
    let (v, text) = &pool.vars[p.link[k as usize] as usize];
    let root = v.upgrade().and_then(|v| env.var_value(&v));
    let root = root.ok_or_else(|| crate::ns::unresolved(text))?;
    // dropping the old value may run no code, but it must not find the pool borrowed
    drop(pool);
    *d = root;
    Ok(())
}

#[inline(never)]
fn global(p: &Proto, k: u16, d: &mut Value, env: &Env, depth: usize) -> Result<()> {
    let name = p.pool.borrow().globals[p.link[k as usize] as usize].clone();
    *d = crate::ns::resolve_global(&mut eval::at(env, depth), &name)?;
    Ok(())
}

/// A name whose meaning may have changed while the function runs.
#[cold]
#[inline(never)]
fn moved(name: &str, env: &Env, depth: usize) -> Result<Value> {
    crate::ns::resolve_global(&mut eval::at(env, depth), name)
}

/// `Core` after such a change: whatever the name means now is called.
#[cold]
#[inline(never)]
fn core_moved(row: &CoreFn, g: &mut [Value], d: R, b: R, n: u8, env: &Env, depth: usize) -> Result<()> {
    let f = moved(row.name, env, depth)?;
    let a = &mut g[b as usize..b as usize + n as usize];
    // this frame too, on top of `run` and the callee's
    let v = eval::call_value(&f, a, env, depth + COST_OTHER + COST_MOVED)?;
    a.fill(Value::Nil);
    g[d as usize] = v;
    Ok(())
}

/// The frames of these two are part of `run`'s: they are on the recursion path.
#[inline(always)]
fn core_call(row: &CoreFn, g: &mut [Value], d: R, b: R, n: u8, env: &Env, depth: usize) -> Result<()> {
    let a = &mut g[b as usize..b as usize + n as usize];
    let v = (row.f)(&mut eval::at(env, depth + COST_ROW), a)?;
    nils(a);
    g[d as usize] = v;
    Ok(())
}

#[inline(always)]
fn call(g: &mut [Value], d: R, b: R, n: u8, env: &Env, depth: usize) -> Result<()> {
    let a = &mut g[b as usize..b as usize + 1 + n as usize];
    let f = take(&mut a[0]);
    let cost = if matches!(f, Value::Fn(_)) { COST_FN } else { COST_OTHER };
    let v = eval::call_value(&f, &mut a[1..], env, depth + cost)?;
    nils(a);
    g[d as usize] = v;
    Ok(())
}

#[inline(never)]
fn vector(g: &mut [Value], d: R, b: R, n: u8) -> Result<()> {
    let mut v = mem::with_capacity(n as usize)?;
    v.extend(g[b as usize..b as usize + n as usize].iter_mut().map(take));
    g[d as usize] = Value::vector(v)?;
    Ok(())
}

#[inline(never)]
fn map(g: &mut [Value], d: R, b: R, n: u8) -> Result<()> {
    let mut v: Vec<(Value, Value)> = mem::with_capacity(n as usize)?;
    for kv in g[b as usize..b as usize + 2 * n as usize].chunks_exact_mut(2) {
        let (k, x) = kv.split_at_mut(1);
        let k = take(&mut k[0]);
        for (k2, _) in &v {
            if k.try_equiv(k2)? {
                return Err(eval::duplicate_key(&k));
            }
        }
        v.push((k, take(&mut x[0])));
    }
    g[d as usize] = Value::map(v)?;
    Ok(())
}

/// Run a form in the tree evaluator. `Some(pc)`: it ended in a `recur`, whose values are set.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn tree(
    p: &Proto,
    up: &Locals,
    g: &mut [Value],
    d: R,
    k: u16,
    tail: bool,
    env: &Env,
    depth: usize,
) -> Result<Option<Pc>> {
    let (f, scope) = &p.more().trees[k as usize];
    let locals = frame(g, scope, up)?;
    match eval::eval_in(f, env, &locals, depth + COST_TREE)? {
        Flow::Value(v) => g[d as usize] = v,
        Flow::Recur(vals) => {
            let Some((to, n, t)) = p.more().loops[k as usize].filter(|_| tail) else {
                return Err(eval::recur_not_tail(vals));
            };
            if n as usize != vals.len() {
                return Err(recur_count(n, vals.len()));
            }
            for (i, v) in vals.into_iter().enumerate() {
                g[to as usize + i] = v;
            }
            return Ok(Some(t));
        }
    }
    Ok(None)
}

#[cold]
#[inline(never)]
fn recur_count(n: u8, got: usize) -> Error {
    Error::Eval(alloc::format!("Mismatched argument count to recur, expected: {n} args, got: {got}"))
}
