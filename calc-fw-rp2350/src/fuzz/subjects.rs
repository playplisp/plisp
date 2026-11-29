//! The stores under test, as `Subject`s for the runner.
//!
//! - The `Store` operations, which `lfs_store.rs` runs. The journal and its `Store`, the CADR-0054
//!   baseline, are deleted; their measured rates are `lfs_store::BASELINE`.
//! - `NaiveSubject`: a store with no power-cut safety (erase, then write in place). It is the
//!   harness's own check: the runner must find its failures.
//! - `TrustingSubject`, `TailSubject`: more checks of the harness (risk 2; cuts in work that
//!   only the live subject does).

use super::flash::TearFlash;
use super::rng::Rng;
use super::runner::Subject;
use crate::store::crc32;

const SECTOR_SIZE: usize = 4096;

/// A payload of `len` bytes (at least 4) that starts with the step number, so no two steps
/// save the same bytes.
#[cfg_attr(not(feature = "store1-littlefs"), allow(dead_code))]
pub fn payload(rng: &mut Rng, step: usize, len: usize) -> Vec<u8> {
    let len = len.max(4);
    let mut p = Vec::with_capacity(len);
    p.extend_from_slice(&(step as u32).to_le_bytes());
    let fill = rng.byte();
    p.extend((4..len).map(|i| fill.wrapping_add(i as u8)));
    p
}

/// Sizes: inline files, files across blocks, and the largest snapshot (first chosen for the
/// journal's cases).
#[cfg_attr(not(feature = "store1-littlefs"), allow(dead_code))]
pub fn snapshot_len(rng: &mut Rng, max: usize) -> usize {
    match rng.below(100) {
        0..=39 => rng.range(4, 300),
        40..=64 => rng.range(300, 2000),
        65..=84 => rng.range(3000, 4300),
        85..=94 => rng.range(8000, 12_000),
        _ => rng.range(max - 2000, max),
    }
}

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "store1-littlefs"), allow(dead_code))]
pub enum StoreOp {
    /// `save_state` with these bytes.
    State(Vec<u8>),
    /// `pref_set("k", n)`.
    Pref(u32),
}

/// The editor snapshot limit (`SNAPSHOT_MAX`); the envelope adds the preferences.
#[cfg_attr(not(feature = "store1-littlefs"), allow(dead_code))]
const SNAPSHOT_MAX: usize = 32 * 1024;

/// The store's state: the preference "k" and the editor snapshot (empty = none).
#[cfg_attr(not(feature = "store1-littlefs"), allow(dead_code))]
pub type StoreState = (Option<u32>, Vec<u8>);

#[cfg_attr(not(feature = "store1-littlefs"), allow(dead_code))]
pub fn store_op(rng: &mut Rng, step: usize) -> StoreOp {
    if rng.below(10) < 3 {
        StoreOp::Pref(step as u32)
    } else {
        let len = snapshot_len(rng, SNAPSHOT_MAX);
        StoreOp::State(payload(rng, step, len))
    }
}

#[cfg_attr(not(feature = "store1-littlefs"), allow(dead_code))]
pub fn store_next(prev: &StoreState, op: &StoreOp) -> StoreState {
    match op {
        StoreOp::State(b) => (prev.0, b.clone()),
        StoreOp::Pref(n) => (Some(*n), prev.1.clone()),
    }
}

/// Two sectors, A/B, with a sequence and a CRC: safe against `Clean` cuts. But it skips the
/// erase when the target sector already reads 0xFF, so it trusts a half-erased sector (risk 2).
/// The harness's check that the `Risk2` profile can find that failure.
pub struct TrustingSubject(TearFlash);

const TRUST_HEAD: usize = 12;

impl TrustingSubject {
    /// (sector, sequence, payload) of the newest valid record.
    fn newest(&mut self) -> Option<(usize, u32, Vec<u8>)> {
        let mut best: Option<(usize, u32, Vec<u8>)> = None;
        for s in 0..2 {
            let mut h = [0u8; TRUST_HEAD];
            self.0.read(s * SECTOR_SIZE, &mut h).ok()?;
            let word = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
            let (seq, len, crc) = (word(0), word(4) as usize, word(8));
            if len > SECTOR_SIZE - TRUST_HEAD {
                continue;
            }
            let mut p = vec![0u8; len];
            self.0.read(s * SECTOR_SIZE + TRUST_HEAD, &mut p).ok()?;
            if crc32(&[&h[..8], &p]) == crc && best.as_ref().is_none_or(|b| seq > b.1) {
                best = Some((s, seq, p));
            }
        }
        best
    }
}

impl Subject for TrustingSubject {
    type Op = Vec<u8>;
    type State = Option<Vec<u8>>;
    const NAME: &'static str = "trusting A/B (harness self-check)";
    const FLASH_BYTES: usize = 2 * SECTOR_SIZE;
    const ERASE_BYTES: usize = SECTOR_SIZE;

    fn initial() -> Self::State {
        None
    }
    fn gen_op(rng: &mut Rng, step: usize) -> Vec<u8> {
        let len = rng.range(4, 1000);
        payload(rng, step, len)
    }
    fn next_state(_: &Self::State, op: &Vec<u8>) -> Self::State {
        Some(op.clone())
    }
    fn mount(flash: TearFlash) -> Self {
        TrustingSubject(flash)
    }
    fn apply(&mut self, op: &Vec<u8>) -> bool {
        let (target, seq) = match self.newest() {
            Some((s, seq, _)) => (1 - s, seq + 1),
            None => (0, 1),
        };
        let at = target * SECTOR_SIZE;
        let mut sector = vec![0u8; SECTOR_SIZE];
        if self.0.read(at, &mut sector).is_err() {
            return false;
        }
        if sector.iter().any(|&b| b != 0xFF) && self.0.erase(at, at + SECTOR_SIZE).is_err() {
            return false;
        }
        let mut rec = Vec::with_capacity(TRUST_HEAD + op.len());
        rec.extend_from_slice(&seq.to_le_bytes());
        rec.extend_from_slice(&(op.len() as u32).to_le_bytes());
        let crc = crc32(&[&rec[..8], op]);
        rec.extend_from_slice(&crc.to_le_bytes());
        rec.extend_from_slice(op);
        self.0.program(at, &rec).is_ok()
    }
    fn observe(&mut self) -> Self::State {
        self.newest().map(|(_, _, p)| p)
    }
    fn flash(&mut self) -> &mut TearFlash {
        &mut self.0
    }
    fn unmount(self) -> TearFlash {
        self.0
    }
}

/// Erase, then write a length and the payload at offset 0. Not power-cut safe on purpose.
pub struct NaiveSubject(TearFlash);

impl Subject for NaiveSubject {
    type Op = Vec<u8>;
    type State = Option<Vec<u8>>;
    const NAME: &'static str = "naive (harness self-check)";
    const FLASH_BYTES: usize = SECTOR_SIZE;
    const ERASE_BYTES: usize = SECTOR_SIZE;

    fn initial() -> Self::State {
        None
    }
    fn gen_op(rng: &mut Rng, step: usize) -> Vec<u8> {
        let len = rng.range(4, 1000);
        payload(rng, step, len)
    }
    fn next_state(_: &Self::State, op: &Vec<u8>) -> Self::State {
        Some(op.clone())
    }
    fn mount(flash: TearFlash) -> Self {
        NaiveSubject(flash)
    }
    fn apply(&mut self, op: &Vec<u8>) -> bool {
        let f = &mut self.0;
        f.erase(0, SECTOR_SIZE).is_ok()
            && f.program(0, &(op.len() as u32).to_le_bytes()).is_ok()
            && f.program(4, op).is_ok()
    }
    fn observe(&mut self) -> Self::State {
        let mut len = [0u8; 4];
        self.0.read(0, &mut len).ok()?;
        let len = u32::from_le_bytes(len) as usize;
        if len > SECTOR_SIZE - 4 {
            return None;
        }
        let mut p = vec![0u8; len];
        self.0.read(4, &mut p).ok()?;
        Some(p)
    }
    fn flash(&mut self) -> &mut TearFlash {
        &mut self.0
    }
    fn unmount(self) -> TearFlash {
        self.0
    }
}

thread_local! {
    /// `apply` calls of `ChangingSubject` on this thread, twin replays included.
    static CHANGING_CALLS: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
}

/// Not a function of its flash and its calls: every second `apply` on the thread (twin calls
/// included) does `TAIL_HEAD` more bytes of work. The twin cannot match it, so the runner's
/// `twin_misses` must see it, both when the twin measures too little and too much.
pub struct ChangingSubject(TearFlash);

impl Subject for ChangingSubject {
    type Op = ();
    type State = ();
    const NAME: &'static str = "changing (harness self-check)";
    const FLASH_BYTES: usize = SECTOR_SIZE;
    const ERASE_BYTES: usize = SECTOR_SIZE;

    fn initial() {}
    fn gen_op(_: &mut Rng, _: usize) {}
    fn next_state(_: &(), _: &()) {}
    fn mount(flash: TearFlash) -> Self {
        ChangingSubject(flash)
    }
    fn apply(&mut self, _: &()) -> bool {
        let n = CHANGING_CALLS.with(|c| {
            c.set(c.get() + 1);
            c.get()
        });
        let len = if n % 2 == 0 { 2 * TAIL_HEAD } else { TAIL_HEAD };
        self.0.program(0, &vec![0u8; len]).is_ok()
    }
    fn observe(&mut self) {}
    fn flash(&mut self) -> &mut TearFlash {
        &mut self.0
    }
    fn unmount(self) -> TearFlash {
        self.0
    }
}

/// The work of the first `apply` after a mount (in bytes programmed); later ones do twice that.
pub const TAIL_HEAD: usize = 64;

thread_local! {
    /// `TailSubject` cuts that came after at least one byte of the tail, on this thread.
    pub static TAIL_CUTS: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
}

/// The runner's check for live RAM state (runner.rs, "The twin"): the first `apply` after a
/// mount programs `TAIL_HEAD` bytes; every later one programs `TAIL_HEAD` more (the tail), as
/// a store with RAM state can do. A fresh mount of a copy of the flash never does the tail, so
/// a cut range measured that way never reaches into it. It stores nothing (`State = ()`).
pub struct TailSubject(TearFlash, u32);

impl Subject for TailSubject {
    type Op = ();
    type State = ();
    const NAME: &'static str = "tail (harness self-check)";
    const FLASH_BYTES: usize = SECTOR_SIZE;
    const ERASE_BYTES: usize = SECTOR_SIZE;

    fn initial() {}
    fn gen_op(_: &mut Rng, _: usize) {}
    fn next_state(_: &(), _: &()) {}
    fn mount(flash: TearFlash) -> Self {
        TailSubject(flash, 0)
    }
    fn apply(&mut self, _: &()) -> bool {
        // Program 0x00 over 0x00 again: work, with no change to the bits after the first time.
        let zeros = [0u8; TAIL_HEAD];
        self.1 += 1;
        if self.0.program(0, &zeros).is_err() {
            return false;
        }
        if self.1 == 1 {
            return true;
        }
        let before = self.0.programmed;
        let r = self.0.program(TAIL_HEAD, &zeros);
        if r.is_err() && self.0.programmed > before {
            TAIL_CUTS.with(|c| c.set(c.get() + 1));
        }
        r.is_ok()
    }
    fn observe(&mut self) {}
    fn flash(&mut self) -> &mut TearFlash {
        &mut self.0
    }
    fn unmount(self) -> TearFlash {
        self.0
    }
}

/// How `RefuseSubject` misbehaves on every third step (runner.rs, "A refused save").
pub const SILENT_DROP: u8 = 0;
/// Writes the new state, then returns not-ok.
pub const REFUSE_WRITES: u8 = 1;
/// Returns not-ok and keeps the old state (what CADR-0054 decision 2 allows).
pub const REFUSE_KEEPS: u8 = 2;

/// `TrustingSubject` (safe against `Clean` cuts), but on every third step (the step number at
/// the start of the payload) it misbehaves as `MODE` says: `SILENT_DROP` returns Ok and does not
/// write; `REFUSE_WRITES` writes and returns not-ok; `REFUSE_KEEPS` returns not-ok and does not
/// write. The harness's check of the refusal rules. A function of its flash and its calls.
pub struct RefuseSubject<const MODE: u8>(TrustingSubject);

impl<const MODE: u8> Subject for RefuseSubject<MODE> {
    type Op = Vec<u8>;
    type State = Option<Vec<u8>>;
    const NAME: &'static str = [
        "silent drop (harness self-check)",
        "refuse but write (harness self-check)",
        "refuse and keep (harness self-check)",
    ][MODE as usize];
    const FLASH_BYTES: usize = TrustingSubject::FLASH_BYTES;
    const ERASE_BYTES: usize = TrustingSubject::ERASE_BYTES;

    fn initial() -> Self::State {
        None
    }
    fn gen_op(rng: &mut Rng, step: usize) -> Vec<u8> {
        TrustingSubject::gen_op(rng, step)
    }
    fn next_state(_: &Self::State, op: &Vec<u8>) -> Self::State {
        Some(op.clone())
    }
    fn mount(flash: TearFlash) -> Self {
        RefuseSubject(TrustingSubject::mount(flash))
    }
    fn apply(&mut self, op: &Vec<u8>) -> bool {
        let step = u32::from_le_bytes([op[0], op[1], op[2], op[3]]);
        if step % 3 != 0 {
            return self.0.apply(op);
        }
        match MODE {
            SILENT_DROP => true,
            REFUSE_WRITES => {
                self.0.apply(op);
                false
            }
            _ => false,
        }
    }
    fn observe(&mut self) -> Self::State {
        self.0.observe()
    }
    fn flash(&mut self) -> &mut TearFlash {
        self.0.flash()
    }
    fn unmount(self) -> TearFlash {
        self.0.unmount()
    }
}
