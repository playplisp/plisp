//! Example: p'lisp hosted inside a Windows mod DLL.
//!
//! The game (or mod loader) sees five C functions. The plugin keeps one p'lisp instance per thread,
//! gives scripts a host function `game/log` that calls back into the loader, and calls the script's
//! `on-tick` each frame. No Rust panic crosses the C boundary. Pointer arguments must be NUL-terminated
//! strings or NULL (NULL gives -1); the plugin cannot check that a non-NULL pointer is valid.
//!
//! Return codes of `mod_eval`, `mod_load_script` and `mod_tick`: 0 ok, 1 script error, 2 step budget used up,
//! 3 interrupted, 4 out of memory, 5 bad handle, -1 not initialised, busy, NULL or panic, -2 file unreadable.
//! The instance stays usable after 1 to 4.
//!
//! Limits: `on-tick` is looked up in the namespace the last script left current, so a script that ends
//! in another `(ns ...)` moves it. Do not call `mod_init` or `mod_shutdown` from inside the log callback.
use plisp_embed::{Config, Plisp};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Steps one call may use. Change it for your mod.
const STEP_BUDGET: u32 = 1_000_000;

/// Bytes of heap the p'lisp instance may hold (64 MB). A script past it gets code 4 and the instance stays usable.
/// `heap_cap` works only because the plugin installs calc-core's metering allocator below.
const HEAP_CAP: usize = 64 * 1024 * 1024;

#[global_allocator]
static ALLOC: calc_core::mem::Metered<std::alloc::System> = calc_core::mem::Metered::new(std::alloc::System);

/// The loader's logging callback: `void log(const char* utf8_nul_terminated, void* ud)`.
pub type LogCb = extern "C" fn(*const c_char, *mut c_void);

struct State {
    p: Plisp,
}
thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

fn guard<T>(default: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(default)
}

/// Run `f` on the instance inside a handle frame, so handles made during the call are released after
/// it (the handle table is finite: without this a per-frame call runs out after about 20,000 ticks).
fn with_frame<T>(default: T, f: impl FnOnce(&Plisp) -> T) -> T {
    STATE.with(|s| {
        let Ok(s) = s.try_borrow() else { return default };
        let Some(st) = s.as_ref() else { return default };
        let fr = st.p.frame_push();
        let r = f(&st.p);
        let _ = st.p.frame_pop(fr);
        r
    })
}

/// Open the instance. `log` may be NULL. Returns 0 on success, 3 if one is already open.
#[unsafe(no_mangle)]
pub extern "C" fn mod_init(log: Option<LogCb>, ud: *mut c_void) -> i32 {
    guard(-1, || {
        if STATE.with(|s| s.try_borrow().map(|s| s.is_some()).unwrap_or(true)) {
            return 3;
        }
        let p = match Plisp::open(Config { step_budget: STEP_BUDGET, heap_cap: HEAP_CAP }) {
            Ok(p) => p,
            Err(e) => {
                if let Some(cb) = log {
                    let c = CString::new(format!("p'lisp did not open: {}", e.message).replace('\0', " ")).unwrap();
                    cb(c.as_ptr(), ud);
                }
                return 1;
            }
        };
        let ud = ud as usize;
        // (game/log "text") -> nil, calls the C callback
        let r = p.register("game", "log", Box::new(move |p, args| {
            let s = match args.first() {
                Some(v) => p.to_string(*v).unwrap_or_else(|_| p.print_edn(*v).unwrap_or_default()),
                None => String::new(),
            };
            if let Some(cb) = log {
                let c = CString::new(s.replace('\0', " ")).unwrap();
                cb(c.as_ptr(), ud as *mut c_void);
            }
            Ok(plisp_embed::Val(0))
        }));
        if r.is_err() {
            return 2;
        }
        STATE.with(|s| *s.borrow_mut() = Some(State { p }));
        0
    })
}

/// The error text, or a fallback when the call set none (printing a value can fail without a message).
fn msg(p: &Plisp) -> String {
    let e = p.error();
    if e.is_empty() { "result cannot be printed".to_string() } else { e }
}

fn cstr(p: *const c_char) -> Option<String> {
    if p.is_null() { None } else { Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()) }
}

/// Evaluate source text; on success writes the EDN of the result into `out` (cap bytes, NUL-ended).
/// Returns a code from the list at the top of this file; on a non-zero code `out` holds the message.
///
/// # Safety
/// `src` must be NULL or a NUL-terminated string. `out` must be NULL or point to `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mod_eval(src: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    guard(-1, || {
        let Some(src) = cstr(src) else { return -1 };
        with_frame(-1, |p| {
            let (code, text) = match p.eval(&src) {
                Ok(v) => match p.print_edn(v) {
                    Ok(t) => (0, t),
                    Err(st) => (st as i32, msg(p)),
                },
                Err(st) => (st as i32, msg(p)),
            };
            put(out, cap, &text);
            code
        })
    })
}

/// Read a .clj file from disk and evaluate it. Same results as `mod_eval`; -2 = file unreadable.
///
/// # Safety
/// Same as `mod_eval`, for `path`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mod_load_script(path: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    guard(-1, || {
        let Some(path) = cstr(path) else { return -1 };
        match std::fs::read_to_string(&path) {
            Ok(src) => {
                let c = CString::new(src.replace('\0', " ")).unwrap();
                unsafe { mod_eval(c.as_ptr(), out, cap) }
            }
            Err(e) => {
                put(out, cap, &format!("{path}: {e}"));
                -2
            }
        }
    })
}

/// Call the script's `on-tick` with `dt` (a double). same codes; 1 also when there is no `on-tick`.
///
/// # Safety
/// `out` must be NULL or point to `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mod_tick(dt: f64, out: *mut c_char, cap: usize) -> i32 {
    guard(-1, || {
        with_frame(-1, |p| {
            let r = p.eval("on-tick").and_then(|f| {
                let a = p.double(dt)?;
                p.call(f, &[a])
            });
            match r {
                Ok(v) => {
                    match p.print_edn(v) {
                        Ok(t) => {
                            put(out, cap, &t);
                            0
                        }
                        Err(st) => {
                            put(out, cap, &msg(p));
                            st as i32
                        }
                    }
                }
                Err(st) => {
                    put(out, cap, &p.error());
                    st as i32
                }
            }
        })
    })
}

/// Free the instance. Does nothing if called from inside a script callback.
#[unsafe(no_mangle)]
pub extern "C" fn mod_shutdown() {
    guard((), || {
        STATE.with(|s| {
            if let Ok(mut s) = s.try_borrow_mut() {
                *s = None;
            }
        })
    })
}

fn put(out: *mut c_char, cap: usize, text: &str) {
    if out.is_null() || cap == 0 {
        return;
    }
    let mut n = text.len().min(cap - 1);
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), out as *mut u8, n);
        *out.add(n) = 0;
    }
}
