//! The AudioWorklet's wasm module: one `calc_audio::Engine` behind raw `extern "C"` exports, fed by
//! wire batches the main thread posts (S-204). Contract: docs/CONTRACTS.md §19.11. The export
//! names and signatures are frozen (T0b); the bodies belong to lane W (T10).
//!
//! The worklet is single-threaded: every export runs on the audio rendering thread, one at a time.
//! That is the whole safety argument for the global state below.
//!
//! Protocol (§19.11): `cae_init(rate)` once; write a batch into `cae_input_ptr()` and call
//! `cae_push(len)`, which returns the bytes consumed (less than `len` = the ring is full: keep the
//! rest, render, push the rest again); `cae_render(frames)` returns a pointer to `frames`
//! interleaved stereo `i16` frames (`frames <= RENDER_MAX`).

use core::cell::UnsafeCell;

use calc_audio::{Engine, RATE_DEVICE, WIRE_BATCH_MAX, wire};

/// The most frames one `cae_render` call renders.
pub const RENDER_MAX: usize = 256;

struct State {
    engine: Engine,
    input: [u8; WIRE_BATCH_MAX],
    output: [i16; RENDER_MAX * 2],
    /// Records dropped by a decode error or an oversized batch (they never reached the engine).
    wire_rejected: u32,
}

struct Global(UnsafeCell<State>);

// SAFETY: in the worklet, every export runs on one thread, one call at a time (module doc).
// On a host `cargo test` runs tests on parallel threads, so **every test that calls an export
// must stay inside the one `#[test]` below**. A second such test is a data race on `STATE`.
unsafe impl Sync for Global {}

static STATE: Global = Global(UnsafeCell::new(State {
    engine: Engine::new(RATE_DEVICE),
    input: [0; WIRE_BATCH_MAX],
    output: [0; RENDER_MAX * 2],
    wire_rejected: 0,
}));

/// Run `f` with the one `&mut State`. Exports call this once each and never call another export
/// inside `f`, so no two `&mut State` exist at the same time.
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    // SAFETY: single-threaded, non-reentrant exports (see `Global`); the borrow ends with `f`.
    f(unsafe { &mut *STATE.0.get() })
}

/// Reset the engine at the AudioContext's `sampleRate` (S-205).
#[unsafe(no_mangle)]
pub extern "C" fn cae_init(rate: u32) {
    with_state(|s| {
        s.engine = Engine::new(rate);
        s.wire_rejected = 0;
    })
}

/// The fixed `WIRE_BATCH_MAX`-byte buffer the worklet writes a batch into. The pointer is made
/// without a `&mut State`, so writes through it do not conflict with the exports' borrows.
#[unsafe(no_mangle)]
pub extern "C" fn cae_input_ptr() -> *mut u8 {
    // SAFETY: a raw place projection; no reference to `State` is created.
    unsafe { core::ptr::addr_of_mut!((*STATE.0.get()).input) as *mut u8 }
}

/// Decode and push `input[..len]`. Returns the bytes consumed. A decode error drops the batch from
/// that byte on, and a `len` above `WIRE_BATCH_MAX` drops the whole batch; both count in
/// `cae_rejected` and report the whole batch consumed (so the worklet never retries them).
#[unsafe(no_mangle)]
pub extern "C" fn cae_push(len: u32) -> u32 {
    with_state(|s| {
        if len as usize > WIRE_BATCH_MAX {
            s.wire_rejected = s.wire_rejected.saturating_add(1);
            return len;
        }
        let engine = &mut s.engine;
        match wire::decode(&s.input[..len as usize], |t, _| engine.push(t).is_ok()) {
            Ok(n) => n as u32,
            Err(_) => {
                s.wire_rejected = s.wire_rejected.saturating_add(1);
                len
            }
        }
    })
}

/// Render `frames` (clamped to `RENDER_MAX`) and return a pointer to them, interleaved L, R.
#[unsafe(no_mangle)]
pub extern "C" fn cae_render(frames: u32) -> *const i16 {
    with_state(|s| {
        let n = (frames as usize).min(RENDER_MAX) * 2;
        s.engine.render(&mut s.output[..n]);
        s.output.as_ptr()
    })
}

/// Frames rendered since `cae_init`.
#[unsafe(no_mangle)]
pub extern "C" fn cae_frame() -> u64 {
    with_state(|s| s.engine.frame())
}

/// Commands the engine ignored, plus batches cut by a decode error or refused as too long.
#[unsafe(no_mangle)]
pub extern "C" fn cae_rejected() -> u32 {
    with_state(|s| s.engine.stats().rejected.saturating_add(s.wire_rejected))
}

/// `push` calls refused because the engine's ring was full.
#[unsafe(no_mangle)]
pub extern "C" fn cae_pending_full() -> u32 {
    with_state(|s| s.engine.stats().pending_full)
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc_audio::{Command, Timed};

    /// Copy `bytes` into the input buffer, as the worklet does. The pointer is fetched fresh for
    /// each write, so no Rust borrow of the buffer lives across an export call.
    fn write_input(bytes: &[u8]) {
        assert!(bytes.len() <= WIRE_BATCH_MAX);
        // SAFETY: the buffer is WIRE_BATCH_MAX bytes; no export runs during the copy.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), cae_input_ptr(), bytes.len()) }
    }

    /// The exports share one global; this one test drives them all, in order (see `Global`).
    #[test]
    fn exports_drive_the_engine() {
        cae_init(48_000);
        assert_eq!(cae_frame(), 0);

        let batch = [Timed::now(Command::AllOff), Timed::at(5, Command::SongStop)];
        let mut buf = [0u8; WIRE_BATCH_MAX];
        let n = wire::encode(&batch, &mut buf).unwrap();
        write_input(&buf[..n]);
        assert_eq!(cae_push(n as u32), n as u32);

        let p = cae_render(128);
        // SAFETY: cae_render returned 128 frames; no export runs while `out` lives.
        let out = unsafe { core::slice::from_raw_parts(p, 256) };
        assert!(out.iter().all(|&s| s == 0), "the T0b stub engine is silent");
        assert_eq!(cae_frame(), 128);
        cae_render(10_000);
        assert_eq!(
            cae_frame(),
            128 + RENDER_MAX as u64,
            "frames clamp to RENDER_MAX"
        );

        write_input(&[0x07]); // a bad `at` byte
        assert_eq!(cae_push(4), 4, "a decode error drops the rest of the batch");
        assert_eq!(cae_rejected(), 1);

        let too_long = WIRE_BATCH_MAX as u32 + 1;
        assert_eq!(
            cae_push(too_long),
            too_long,
            "an oversized batch is dropped, not retried"
        );
        assert_eq!(cae_rejected(), 2);
        assert_eq!(cae_pending_full(), 0);

        cae_init(44_100);
        assert_eq!((cae_frame(), cae_rejected()), (0, 0));
    }
}
