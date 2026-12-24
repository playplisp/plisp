//! A stock-editor nREPL server over one p'lisp instance, for conformance runs (`tools/nrepl-conformance/`).
//! Usage: `cargo run -p plisp-capi --example nrepl_serve -- [PORT]`. Binds 127.0.0.1 only (`Auth::Loopback`),
//! writes `.nrepl-port` in the current folder, and polls until killed. `plisp nrepl-server` is the same server as a command
//! (`docs/design/plisp-command.md` §2); this example stays for the conformance runs.
use plisp_capi::capi::{Instance, plisp_config, plisp_open};
use plisp_capi::nrepl::{plisp_nrepl, plisp_nrepl_poll, plisp_nrepl_port, plisp_nrepl_start};

fn main() {
    let want: u16 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0);
    let mut p: *mut Instance = std::ptr::null_mut();
    // An editor `interrupt` cannot reach a running eval yet (`plisp_capi::nrepl` module docs), so a step budget is the
    // only way to stop an endless loop.
    let cfg = plisp_config { step_budget: 2_000_000, heap_cap: 0 };
    assert_eq!(unsafe { plisp_open(&cfg, &mut p) }, 0, "plisp_open");
    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_nrepl_start(p, want, &mut n) }, 0, "plisp_nrepl_start");
    let mut port = 0u16;
    assert_eq!(unsafe { plisp_nrepl_port(n, &mut port) }, 0);
    std::fs::write(".nrepl-port", port.to_string()).expect("write .nrepl-port");
    eprintln!("nrepl on 127.0.0.1:{port}");
    loop {
        unsafe { plisp_nrepl_poll(n, 5) };
    }
}
