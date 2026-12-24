//! The `plisp.h` calls as `extern "C"` (LIB1-C1, CADR-0225, CADR-0243) over `plisp-embed`.
//!
//! A `plisp*` is a `Box<Instance>`. Every call takes it as a shared reference (the instance keeps its state in
//! cells), so a host function that calls back into its own instance never aliases a `&mut`. Every call runs
//! inside `catch_unwind`: a panic becomes `PLISP_PANIC`, after which only `plisp_error` and `plisp_free` work.
//! On any status other than `PLISP_OK` the out-parameters are left unchanged.
#![allow(clippy::missing_safety_doc, non_camel_case_types, unused_unsafe)]

use plisp_embed::{Config, Frame, Interrupter, Kind, Plisp, Status, Val, copy_out_len};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub type plisp_status = i32;
pub type plisp_val = u32;
pub type plisp_frame = u32;
pub type plisp_kind = i32;

/// `plisp_config`.
#[repr(C)]
pub struct plisp_config {
    pub step_budget: u32,
    pub heap_cap: usize,
}

/// `plisp_fn`.
pub type plisp_fn = Option<
    unsafe extern "C" fn(
        p: *mut Instance,
        args: *const plisp_val,
        nargs: usize,
        out: *mut plisp_val,
        userdata: *mut c_void,
    ) -> plisp_status,
>;

/// `plisp_loader`.
pub type plisp_loader = Option<
    unsafe extern "C" fn(
        p: *mut Instance,
        userdata: *mut c_void,
        ns: *const c_char,
        len: usize,
        out: *mut plisp_val,
    ) -> plisp_status,
>;

/// What a `plisp*` points at.
pub struct Instance {
    p: Plisp,
    /// `plisp_error`'s text, NUL-terminated; replaced by each call.
    err: RefCell<CString>,
    pub(crate) panicked: Cell<bool>,
    /// Host functions and loaders of this instance running now (`plisp_free` does nothing inside one).
    in_host: Cell<u32>,
}

/// `plisp_interrupter*`: a boxed, reference-counted interrupt flag.
pub struct plisp_interrupter(Interrupter);

const OK: plisp_status = 0;
const BAD: plisp_status = Status::BadHandle as i32;
const PANIC: plisp_status = Status::Panic as i32;

thread_local! {
    static OPEN_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', " ")).unwrap_or_default()
}

fn describe(s: Status) -> &'static str {
    match s {
        Status::Ok => "",
        Status::Error => "error",
        Status::Steps => "step budget used up",
        Status::Interrupted => "interrupted",
        Status::NoMem => "out of memory",
        Status::BadHandle => "bad handle: a wrong kind, a stale or foreign handle, or a frame that is not live",
        Status::Panic => "internal fault caught at the C boundary",
    }
}

impl Instance {
    /// The instance itself, for `nrepl.rs`.
    pub(crate) fn plisp(&self) -> &Plisp {
        &self.p
    }

    pub(crate) fn set_err(&self, s: &str) {
        *self.err.borrow_mut() = cstring(s);
    }
}

/// Run `f` on the instance at `p`: a NULL `p` is `PLISP_BAD_HANDLE`, a panicked instance `PLISP_PANIC`.
/// `script` says whether the error text comes from the instance (eval, call, register) or from the status.
unsafe fn with(
    p: *const Instance,
    script: bool,
    f: impl FnOnce(&Instance) -> Result<(), Status>,
) -> plisp_status {
    let Some(inst) = (unsafe { p.as_ref() }) else {
        return BAD;
    };
    if inst.panicked.get() {
        return PANIC;
    }
    match catch_unwind(AssertUnwindSafe(|| f(inst))) {
        Ok(Ok(())) => {
            inst.set_err("");
            OK
        }
        Ok(Err(s)) => {
            let msg = if script { inst.p.error() } else { String::new() };
            inst.set_err(if msg.is_empty() { describe(s) } else { &msg });
            s as i32
        }
        Err(_) => {
            inst.panicked.set(true);
            inst.set_err(describe(Status::Panic));
            PANIC
        }
    }
}

/// `out` must be non-NULL; written only on success.
unsafe fn put<T>(out: *mut T, v: T) -> Result<(), Status> {
    if out.is_null() {
        return Err(Status::BadHandle);
    }
    unsafe { out.write(v) };
    Ok(())
}

unsafe fn bytes<'a>(s: *const c_char, len: usize) -> Result<&'a [u8], Status> {
    if len == 0 {
        return Ok(&[]);
    }
    if s.is_null() {
        return Err(Status::BadHandle);
    }
    Ok(unsafe { std::slice::from_raw_parts(s.cast::<u8>(), len) })
}

unsafe fn text<'a>(s: *const c_char, len: usize) -> Result<&'a str, Status> {
    std::str::from_utf8(unsafe { bytes(s, len)? }).map_err(|_| Status::Error)
}

unsafe fn cstr<'a>(s: *const c_char) -> Result<&'a str, Status> {
    if s.is_null() {
        return Err(Status::BadHandle);
    }
    unsafe { CStr::from_ptr(s) }.to_str().map_err(|_| Status::Error)
}

unsafe fn slice<'a, T>(xs: *const T, n: usize) -> Result<&'a [T], Status> {
    if n == 0 {
        return Ok(&[]);
    }
    if xs.is_null() {
        return Err(Status::BadHandle);
    }
    Ok(unsafe { std::slice::from_raw_parts(xs, n) })
}

/// The copy-out rule (`plisp.h`, "Copy-out strings").
unsafe fn copy_out(s: &str, buf: *mut c_char, cap: usize, len: *mut usize) -> Result<(), Status> {
    if len.is_null() || (cap > 0 && buf.is_null()) {
        return Err(Status::BadHandle);
    }
    if cap > 0 {
        let n = copy_out_len(s, cap);
        unsafe {
            std::ptr::copy_nonoverlapping(s.as_ptr(), buf.cast::<u8>(), n);
            *buf.add(n) = 0;
        }
    }
    unsafe { *len = s.len() };
    Ok(())
}

// ---- Instances --------------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_open(cfg: *const plisp_config, out: *mut *mut Instance) -> plisp_status {
    let set_open_err = |m: &str| OPEN_ERROR.with(|e| *e.borrow_mut() = m.to_string());
    if out.is_null() {
        set_open_err("out is NULL");
        return BAD;
    }
    unsafe { *out = std::ptr::null_mut() };
    let config = match unsafe { cfg.as_ref() } {
        Some(c) => Config {
            step_budget: c.step_budget,
            heap_cap: c.heap_cap,
        },
        None => Config::default(),
    };
    match catch_unwind(|| Plisp::open(config)) {
        Ok(Ok(p)) => {
            set_open_err("");
            let inst = Box::new(Instance {
                p,
                err: RefCell::new(CString::default()),
                panicked: Cell::new(false),
                in_host: Cell::new(0),
            });
            unsafe { *out = Box::into_raw(inst) };
            OK
        }
        Ok(Err(e)) => {
            set_open_err(&e.message);
            e.status as i32
        }
        Err(_) => {
            set_open_err(describe(Status::Panic));
            PANIC
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_open_error(buf: *mut c_char, cap: usize, len: *mut usize) -> plisp_status {
    OPEN_ERROR.with(|e| match unsafe { copy_out(&e.borrow(), buf, cap, len) } {
        Ok(()) => OK,
        Err(s) => s as i32,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_free(p: *mut Instance) {
    let Some(inst) = (unsafe { p.as_ref() }) else {
        return;
    };
    if inst.in_host.get() > 0 {
        return;
    }
    let b = unsafe { Box::from_raw(p) };
    // A panic while freeing must not cross into C.
    let _ = catch_unwind(AssertUnwindSafe(|| drop(b)));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_eval(p: *mut Instance, src: *const c_char, len: usize, out: *mut plisp_val) -> plisp_status {
    unsafe {
        with(p, true, |i| {
            if out.is_null() {
                return Err(Status::BadHandle);
            }
            let s = text(src, len)?;
            let v = i.p.eval(s)?;
            put(out, v.0)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_call(
    p: *mut Instance,
    f: plisp_val,
    args: *const plisp_val,
    nargs: usize,
    out: *mut plisp_val,
) -> plisp_status {
    unsafe {
        with(p, true, |i| {
            if out.is_null() {
                return Err(Status::BadHandle);
            }
            let a: Vec<Val> = slice(args, nargs)?.iter().map(|x| Val(*x)).collect();
            let v = i.p.call(Val(f), &a)?;
            put(out, v.0)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_error(p: *const Instance) -> *const c_char {
    match unsafe { p.as_ref() } {
        Some(i) => err_ptr(&i.err),
        None => c"bad handle: NULL instance".as_ptr(),
    }
}

/// The `CString`'s buffer, stable until the next `set_err` replaces it.
fn err_ptr(err: &RefCell<CString>) -> *const c_char {
    // SAFETY: no borrow of the cell is held across calls.
    unsafe { (*err.as_ptr()).as_ptr() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_set_error(p: *mut Instance, msg: *const c_char, len: usize) {
    let Some(inst) = (unsafe { p.as_ref() }) else {
        return;
    };
    if let Ok(b) = unsafe { bytes(msg, len) } {
        let s = String::from_utf8_lossy(b);
        inst.p.set_error(&s);
        inst.set_err(&s);
    }
}

// ---- Interrupting -------------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_interrupter_get(p: *mut Instance) -> *mut plisp_interrupter {
    match unsafe { p.as_ref() } {
        Some(i) => Box::into_raw(Box::new(plisp_interrupter(i.p.interrupter()))),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_interrupter_fire(i: *mut plisp_interrupter) {
    if let Some(i) = unsafe { i.as_ref() } {
        i.0.interrupt();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_interrupter_release(i: *mut plisp_interrupter) {
    if !i.is_null() {
        drop(unsafe { Box::from_raw(i) });
    }
}

// ---- Host functions -----------------------------------------------------------------------------------------

/// Counts a host callback as running, so `plisp_free` inside it does nothing.
struct InHost<'a>(&'a Instance);
impl<'a> InHost<'a> {
    fn new(i: &'a Instance) -> Self {
        i.in_host.set(i.in_host.get() + 1);
        InHost(i)
    }
}
impl Drop for InHost<'_> {
    fn drop(&mut self) {
        self.0.in_host.set(self.0.in_host.get() - 1);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_register(
    p: *mut Instance,
    ns: *const c_char,
    name: *const c_char,
    f: plisp_fn,
    userdata: *mut c_void,
) -> plisp_status {
    let me = p as usize;
    let ud = userdata as usize;
    unsafe {
        with(p, true, |i| {
            let (ns, name) = (cstr(ns)?, cstr(name)?);
            let Some(f) = f else {
                return Err(Status::BadHandle);
            };
            i.p.register(
                ns,
                name,
                Box::new(move |_pl: &Plisp, args: &[Val]| {
                    // SAFETY: the instance outlives its registered functions (they die with its env).
                    let inst = &*(me as *const Instance);
                    let _h = InHost::new(inst);
                    let raw: Vec<plisp_val> = args.iter().map(|v| v.0).collect();
                    let mut out: plisp_val = 0;
                    let st = f(me as *mut Instance, raw.as_ptr(), raw.len(), &mut out, ud as *mut c_void);
                    if st == OK { Ok(Val(out)) } else { Err(Status::from_code(st)) }
                }),
            )
        })
    }
}

// ---- Frames -------------------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_frame_push(p: *mut Instance) -> plisp_frame {
    let mut f = 0;
    unsafe {
        with(p, false, |i| {
            f = i.p.frame_push().0;
            Ok(())
        })
    };
    f
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_frame_pop(p: *mut Instance, f: plisp_frame) -> plisp_status {
    unsafe { with(p, false, |i| i.p.frame_pop(Frame(f))) }
}

// ---- Values in ----------------------------------------------------------------------------------------------

macro_rules! make {
    ($p:expr, $out:expr, $e:expr) => {
        unsafe {
            with($p, false, |i| {
                if $out.is_null() {
                    return Err(Status::BadHandle);
                }
                #[allow(clippy::redundant_closure_call)]
                let v: Val = ($e)(i)?;
                put($out, v.0)
            })
        }
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_bool(p: *mut Instance, b: bool, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.bool(b))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_int(p: *mut Instance, n: i64, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.int(n))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_string(p: *mut Instance, s: *const c_char, len: usize, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.string(unsafe { text(s, len)? }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_keyword(p: *mut Instance, s: *const c_char, len: usize, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.keyword(unsafe { text(s, len)? }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_symbol(p: *mut Instance, s: *const c_char, len: usize, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.symbol(unsafe { text(s, len)? }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_vector(p: *mut Instance, items: *const plisp_val, n: usize, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| {
        let xs: Vec<Val> = unsafe { slice(items, n)? }.iter().map(|x| Val(*x)).collect();
        i.p.vector(&xs)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_map(p: *mut Instance, kvs: *const plisp_val, npairs: usize, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| {
        let flat = unsafe { slice(kvs, npairs.checked_mul(2).ok_or(Status::NoMem)?)? };
        let pairs: Vec<(Val, Val)> = flat.chunks_exact(2).map(|c| (Val(c[0]), Val(c[1]))).collect();
        i.p.map(&pairs)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_double(p: *mut Instance, d: f64, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.double(d))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_doubles(p: *mut Instance, xs: *const f64, n: usize, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.doubles(unsafe { slice(xs, n)? }))
}

// ---- Values out ---------------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_kind_of(p: *const Instance, v: plisp_val, out: *mut plisp_kind) -> plisp_status {
    unsafe { with(p, false, |i| put(out, i.p.kind_of(Val(v))? as Kind as i32)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_to_bool(p: *const Instance, v: plisp_val, out: *mut bool) -> plisp_status {
    unsafe { with(p, false, |i| put(out, i.p.to_bool(Val(v))?)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_to_int(p: *const Instance, v: plisp_val, out: *mut i64) -> plisp_status {
    unsafe { with(p, false, |i| put(out, i.p.to_int(Val(v))?)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_to_double(p: *const Instance, v: plisp_val, out: *mut f64) -> plisp_status {
    unsafe { with(p, false, |i| put(out, i.p.to_double(Val(v))?)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_to_doubles(
    p: *const Instance,
    v: plisp_val,
    buf: *mut f64,
    cap: usize,
    n: *mut usize,
) -> plisp_status {
    unsafe {
        with(p, false, |i| {
            if n.is_null() || (cap > 0 && buf.is_null()) {
                return Err(Status::BadHandle);
            }
            // A vector only: a map has a count too, but is the wrong kind.
            if i.p.kind_of(Val(v))? != Kind::Vector {
                return Err(Status::BadHandle);
            }
            let need = i.p.count(Val(v))?;
            if need > cap {
                // The one non-OK status that sets an out-parameter (plisp.h): the size the caller needs.
                *n = need;
                return Err(Status::Error);
            }
            let mut tmp = vec![0.0; need];
            let got = i.p.to_doubles(Val(v), &mut tmp)?;
            std::ptr::copy_nonoverlapping(tmp.as_ptr(), buf, got);
            put(n, got)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_to_string(p: *const Instance, v: plisp_val, buf: *mut c_char, cap: usize, len: *mut usize) -> plisp_status {
    unsafe { with(p, false, |i| copy_out(&i.p.to_string(Val(v))?, buf, cap, len)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_to_name(p: *const Instance, v: plisp_val, buf: *mut c_char, cap: usize, len: *mut usize) -> plisp_status {
    unsafe { with(p, false, |i| copy_out(&i.p.to_name(Val(v))?, buf, cap, len)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_count(p: *const Instance, coll: plisp_val, n: *mut usize) -> plisp_status {
    unsafe { with(p, false, |i| put(n, i.p.count(Val(coll))?)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_nth(p: *mut Instance, vec: plisp_val, idx: usize, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.nth(Val(vec), idx))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_get(p: *mut Instance, map: plisp_val, key: plisp_val, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.get(Val(map), Val(key)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_entry(p: *mut Instance, map: plisp_val, idx: usize, key: *mut plisp_val, val: *mut plisp_val) -> plisp_status {
    unsafe {
        with(p, false, |i| {
            if key.is_null() || val.is_null() {
                return Err(Status::BadHandle);
            }
            let (k, v) = i.p.entry(Val(map), idx)?;
            put(key, k.0)?;
            put(val, v.0)
        })
    }
}

// ---- EDN ----------------------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_read_edn(p: *mut Instance, s: *const c_char, len: usize, out: *mut plisp_val) -> plisp_status {
    make!(p, out, |i: &Instance| i.p.read_edn(unsafe { text(s, len)? }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_print_edn(p: *const Instance, v: plisp_val, buf: *mut c_char, cap: usize, len: *mut usize) -> plisp_status {
    unsafe { with(p, false, |i| copy_out(&i.p.print_edn(Val(v))?, buf, cap, len)) }
}

// ---- Packages -----------------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_set_loader(p: *mut Instance, f: plisp_loader, userdata: *mut c_void) -> plisp_status {
    let me = p as usize;
    let ud = userdata as usize;
    unsafe {
        with(p, true, |i| {
            let Some(f) = f else {
                return i.p.set_loader(None);
            };
            i.p.set_loader(Some(Box::new(move |pl: &Plisp, ns: &str| {
                // SAFETY: the loader lives in the instance's env, so the instance is alive while it runs.
                let inst = &*(me as *const Instance);
                let _h = InHost::new(inst);
                let frame = pl.frame_push();
                let mut out: plisp_val = Val::NIL.0;
                let st = f(me as *mut Instance, ud as *mut c_void, ns.as_ptr().cast(), ns.len(), &mut out);
                let r = if st != OK {
                    let m = pl.error();
                    Err(if m.is_empty() { format!("the loader failed on {ns}") } else { m })
                } else if out == Val::NIL.0 {
                    Ok(None)
                } else {
                    pl.to_string(Val(out))
                        .map(Some)
                        .map_err(|_| format!("the loader gave {ns} a value that is not a string"))
                };
                let _ = pl.frame_pop(frame);
                r
            })))
        })
    }
}
