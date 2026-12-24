//! `plisp nrepl-server [PORT]` (docs/design/plisp-command.md §2): nREPL for stock editors over one p'lisp
//! instance, on this computer only. The server is the one the C API embeds (`plisp-capi`, CADR-0231 loopback).
use plisp_capi::capi::{
    Instance, plisp_config, plisp_free, plisp_interrupter, plisp_interrupter_fire, plisp_interrupter_get,
    plisp_open,
};
use plisp_capi::nrepl::{plisp_nrepl, plisp_nrepl_port, plisp_nrepl_start, plisp_nrepl_stop, poll_max};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU16, Ordering};

/// Set by Ctrl-C (see `main`); the poll loop sees it within a few milliseconds.
pub(crate) static STOP: AtomicBool = AtomicBool::new(false);
/// True while the server runs, so Ctrl-C stops it instead of exiting at once.
pub(crate) static RUNNING: AtomicBool = AtomicBool::new(false);
/// The port in `.nrepl-port` (0 until written): the file is removed only while it still holds this port.
static PORT: AtomicU16 = AtomicU16::new(0);
/// The instance's interrupt handle, so Ctrl-C stops a running eval (see `on_ctrl_c`).
static INTERRUPTER: AtomicPtr<plisp_interrupter> = AtomicPtr::new(std::ptr::null_mut());

fn remove_port_file() {
    let ours = PORT.load(Ordering::Relaxed);
    if ours != 0 && std::fs::read_to_string(".nrepl-port").ok().and_then(|t| t.trim().parse::<u16>().ok()) == Some(ours) {
        let _ = std::fs::remove_file(".nrepl-port");
    }
}

/// Ctrl-C while the server runs: the first press stops the eval in progress and the server; a second press exits
/// at once (the file is still removed).
pub(crate) fn on_ctrl_c() {
    plisp_capi::nrepl::STOPPING.store(true, Ordering::Relaxed);
    if STOP.swap(true, Ordering::Relaxed) {
        remove_port_file();
        std::process::exit(130);
    }
    let i = INTERRUPTER.load(Ordering::Relaxed);
    if !i.is_null() {
        unsafe { plisp_interrupter_fire(i) };
    }
}

/// True when something answers on `port` of this computer.
fn answers(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), std::time::Duration::from_millis(300)).is_ok()
}

/// The step budget is the calculator's: an endless loop in an editor stops, and an editor `interrupt` stops it sooner.
const STEP_BUDGET: u32 = 50_000_000;

pub fn serve(port: u16, quiet: bool) -> i32 {
    // A server already runs here when `.nrepl-port` names a port that answers: leave its file alone.
    if let Some(old) = std::fs::read_to_string(".nrepl-port").ok().and_then(|t| t.trim().parse::<u16>().ok())
        && answers(old)
    {
        crate::errln!("plisp: an nREPL server already runs in this folder, on port {old}. Stop it first, or use another folder.");
        return 1;
    }
    let mut p: *mut Instance = std::ptr::null_mut();
    let cfg = plisp_config { step_budget: STEP_BUDGET, heap_cap: 0 };
    if unsafe { plisp_open(&cfg, &mut p) } != 0 {
        crate::errln!("plisp: could not start p'lisp.");
        return 1;
    }
    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    if unsafe { plisp_nrepl_start(p, port, &mut n) } != 0 {
        crate::errln!("plisp: nREPL could not listen on 127.0.0.1:{port}. Is another server using it?");
        unsafe { plisp_free(p) };
        return 1;
    }
    let mut got = 0u16;
    unsafe { plisp_nrepl_port(n, &mut got) };
    // Before the file is written, so a Ctrl-C right after it finds the server ready to stop.
    RUNNING.store(true, Ordering::Relaxed);
    INTERRUPTER.store(unsafe { plisp_interrupter_get(p) }, Ordering::Relaxed);
    if let Err(e) = std::fs::write(".nrepl-port", got.to_string()) {
        RUNNING.store(false, Ordering::Relaxed);
        crate::errln!("plisp: could not write .nrepl-port here: {e}");
        unsafe { plisp_nrepl_stop(n) };
        unsafe { plisp_free(p) };
        return 1;
    }
    PORT.store(got, Ordering::Relaxed);
    if !quiet {
        crate::out(&format!("nREPL server started on port {got} (nrepl://127.0.0.1:{got}). Ctrl-C stops it.\n"));
    }
    let mut code = 0;
    while !STOP.load(Ordering::Relaxed) {
        if unsafe { poll_max(n, 5, 1) } != 0 {
            crate::errln!("plisp: the server stopped after an internal error.");
            code = 1;
            break;
        }
    }
    remove_port_file();
    // The interrupt handle is not released: a signal handler may still hold it, and the process is about to exit.
    unsafe { plisp_nrepl_stop(n) };
    unsafe { plisp_free(p) };
    code
}

/// SIGTERM (`docker stop`, `kill`): the server stops as on Ctrl-C and exits 0; anything else exits 143 at once.
/// A process that is PID 1 in a container ignores a signal it has no handler for, so without this `docker stop` waits
/// 10 s and then kills. SIGHUP is left alone (`nohup` keeps working).
#[cfg(unix)]
pub(crate) fn install_sigterm() {
    unsafe extern "C" {
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
        fn _exit(code: i32) -> !;
    }
    extern "C" fn on_term(_: i32) {
        if RUNNING.load(Ordering::Relaxed) {
            STOP.store(true, Ordering::Relaxed);
            plisp_capi::nrepl::STOPPING.store(true, Ordering::Relaxed);
            // Stops the eval in progress (an atomic store, safe here), as Ctrl-C does.
            let i = INTERRUPTER.load(Ordering::Relaxed);
            if !i.is_null() {
                unsafe { plisp_interrupter_fire(i) };
            }
        } else {
            unsafe { _exit(143) };
        }
    }
    unsafe { signal(15, on_term) };
}
#[cfg(not(unix))]
pub(crate) fn install_sigterm() {}
