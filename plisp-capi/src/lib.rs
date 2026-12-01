//! plisp-capi: the C library of p'lisp (LIB1 batch 2, `docs/plans/lib1-2.md`).
//!
//! `include/plisp.h` (in `plisp-embed`, CADR-0225, CADR-0243) and `include/plisp_nrepl.h` (here) are the frozen
//! C surface; this crate implements exactly those declarations as `extern "C"` functions over `plisp-embed`
//! and `plisp-nrepl`, and builds as a static and a shared library. It uses `std` (TCP for nREPL, the host's
//! allocator); the `no_std` crates stay `no_std`.
//!
//! **Stub (LIB1-C0).** Owners: `capi.rs` LIB1-C1 (every `plisp.h` call), `nrepl.rs` LIB1-C3 (the
//! `plisp_nrepl_*` calls, a TCP loopback `Transport`, and an `Evaluator` over `plisp-embed`), this file and
//! the C tests LIB1-C4 (integration).

pub mod capi;
pub mod nrepl;
