//! calc-sim web sound: the AudioWorklet backend (docs/CONTRACTS.md §19.3, §19.11; S-203, S-204,
//! S-205). Owned by lane W (SND1-T10). Built for `wasm32` only (`lib.rs`).
//!
//! The engine runs in the worklet (`audio-worklet.js` + `calc-audio-web`'s wasm). This side only
//! encodes `calc_audio::wire` batches and hands them to the page. The page's script (`index.html`,
//! `window.calcAudio`) owns the `AudioContext`: it creates and resumes it inside the first
//! pointer, touch or key event (the autoplay rule; Safari needs `resume` in the handler itself),
//! then fetches the worklet's wasm, loads the module and posts the batches. Until the worklet is
//! ready the page queues them. Commands sent in one UI frame leave as one batch (one flush on the
//! microtask after the first `send`).
//!
//! Deviation from the T10 brief: the `AudioContext`, the wasm `fetch` and `addModule` live in
//! `index.html`'s `window.calcAudio` script, not here, because Safari needs `resume()` inside the
//! gesture handler and no Rust code runs early enough to install that handler.
//!
//! `WebAudio` implements `AudioBackend`, like the desktop `audio::Audio`. Wiring it into
//! `audio::Audio::send` for `wasm32` is the one hook `audio.rs` still needs (see the T10 report).

use crate::audio::AudioBackend;
use calc_audio::{Timed, wire};
use std::cell::{Cell, RefCell};
use wasm_bindgen::{JsCast, JsValue};

/// Commands held between a `send` and the end-of-task flush. More are refused (`send` = false).
const PENDING_MAX: usize = 1024;
/// The longest wire record: `at` Frame (9 bytes) + `PcmData` (tag, offset, len, 16 data = 20).
const RECORD_MAX: usize = 29;
/// Commands per encoded batch: `BATCH_CMDS` longest records (3 712 bytes) fit `WIRE_BATCH_MAX`.
const BATCH_CMDS: usize = 128;
const _: () = assert!(BATCH_CMDS * RECORD_MAX <= calc_audio::WIRE_BATCH_MAX);

thread_local! {
    static PENDING: RefCell<Vec<Timed>> = const { RefCell::new(Vec::new()) };
    static FLUSH_SCHEDULED: Cell<bool> = const { Cell::new(false) };
}

/// Encode `cmds` into wire batches, each within `WIRE_BATCH_MAX` bytes.
pub fn encode_batches(cmds: &[Timed]) -> Vec<Vec<u8>> {
    let mut batches = Vec::new();
    let mut buf = [0u8; calc_audio::WIRE_BATCH_MAX];
    for chunk in cmds.chunks(BATCH_CMDS) {
        // `BATCH_CMDS` records always fit; a failure here would be a wire-format change.
        if let Ok(n) = wire::encode(chunk, &mut buf) {
            batches.push(buf[..n].to_vec());
        }
    }
    batches
}

/// Hand one batch to the page: `window.calcAudio.send(Uint8Array)`. False when the page has no
/// `calcAudio` (an embed host without the script): the sim stays silent.
fn post(bytes: &[u8]) -> bool {
    let call = || -> Option<()> {
        let audio =
            js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("calcAudio")).ok()?;
        let send = js_sys::Reflect::get(&audio, &JsValue::from_str("send"))
            .ok()?
            .dyn_into::<js_sys::Function>()
            .ok()?;
        send.call1(&audio, &js_sys::Uint8Array::from(bytes)).ok()?;
        Some(())
    };
    call().is_some()
}

/// True when the page's worklet runs, so a batch sent now is heard.
pub fn ready() -> bool {
    js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("calcAudio"))
        .and_then(|a| js_sys::Reflect::get(&a, &JsValue::from_str("ready")))
        .is_ok_and(|r| r.is_truthy())
}

/// Tell the page whether sound is on: while it is off the page makes no `AudioContext`.
pub fn enable(on: bool) {
    let call = || -> Option<()> {
        let audio =
            js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("calcAudio")).ok()?;
        let f = js_sys::Reflect::get(&audio, &JsValue::from_str("enable"))
            .ok()?
            .dyn_into::<js_sys::Function>()
            .ok()?;
        f.call1(&audio, &JsValue::from_bool(on)).ok()?;
        Some(())
    };
    call();
}

fn flush() {
    FLUSH_SCHEDULED.with(|s| s.set(false));
    let cmds = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    for batch in encode_batches(&cmds) {
        post(&batch);
    }
}

/// The web backend. Zero-sized: the queue is thread-local, so any copy sends to the same place.
#[derive(Default, Clone, Copy)]
pub struct WebAudio;

impl AudioBackend for WebAudio {
    fn send(&mut self, t: Timed) -> bool {
        let queued = PENDING.with(|p| {
            let mut p = p.borrow_mut();
            if p.len() >= PENDING_MAX {
                return false;
            }
            p.push(t);
            true
        });
        if queued && !FLUSH_SCHEDULED.with(|s| s.replace(true)) {
            wasm_bindgen_futures::spawn_local(async { flush() });
        }
        queued
    }
}
