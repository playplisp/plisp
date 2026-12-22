//! p'lisp hosted on Linux, for the factory rigs (CADR-0206; WS-RT-19). One station app (a
//! p'lisp app, WS-FK's) runs on a Raspberry Pi CM5 as an appliance: it boots straight into the
//! app, draws on the rig's TFT, lights its lamps, reads its buttons, and flashes, tests, fuses and
//! logs through the Linux capabilities of Services v6 (`:serial :file :tool :sign`, CADR-0215),
//! which `hosted.rs` serves; the OTP guard stays in Rust there. Seam: `docs/integration-contracts/
//! lx-pl-contract.md`.
//!
//! Harness first (CADR-0033): every Linux part has a fake (`pins::FakeLines`, `fake`), so the
//! whole station runs in `cargo test -p calc-linux` with no rig.
pub mod bundle;
pub mod codes;
pub mod edn;
pub mod fake;
pub mod font_stub;
pub mod frame;
pub mod gadget;
pub mod host;
pub mod hosted;
pub mod log;
pub mod pins;
pub mod services;
pub mod stations;
pub mod touch;
pub mod vfs;
