//! The heap meter — docs/CONTRACTS.md §18 (S-106, S-107, S-109, S-110).
//!
//! MS3 bodies: counting with LlffHeap rounding, the low flag (live bytes and flag share one
//! atomic word, §18.4 option a), the bare-metal hard refusal past `HEAP_BUDGET`, and on std hosts
//! the size header, scoped counting, `overshoots` and native `realloc`/`alloc_zeroed`.
//!
//! One meter per process: the counters are module statics, and a target installs exactly one
//! `Metered<_>` as its `#[global_allocator]`. calc-core itself never installs an allocator.
//!
//! **Instances** (LIB1-T2, CADR-0225 §3). A program that embeds several p'lisp instances gives each a
//! [`Instance`] with its own cap. While [`Instance::enter`]'s guard lives, that instance is the
//! thread's current one: every counted allocation is charged to it (on bare metal also to the process meter; on std hosts only to it),
//! [`check`] and the `reserve` helpers refuse past its cap, and [`low`] is true while it is over its
//! cap, so an evaluation stops with `Error::OutOfMemory` and the instance stays usable. Each block
//! records its owner, so a free gives the bytes back to the instance that allocated them, whichever
//! instance is current then. On std hosts the owner sits in `Metered`'s existing header (no extra
//! bytes); on bare metal it needs [`InstanceMetered`], which adds one header per block, so the calc
//! firmware (plain `Metered`) is unchanged. With no instance current the meter works as before.
//!
//! **Std hosts (PLI-358).** There a block an instance owns is counted by the instance only, not by the process
//! meter, and while an instance is current its cap is the only limit: the calculator's 256 KB `HEAP_BUDGET`
//! and `SOFT_LIMIT` bind `Scope` users and bare metal, not an embedded instance. Bare metal keeps the hard
//! `HEAP_BUDGET` refusal for everything, instances included.
use crate::{Error, Result};
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use portable_atomic::{
    AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

/// calc-core's live-heap budget on every target (S-106): the RP2350's 256 KB heap.
pub const HEAP_BUDGET: usize = 256 * 1024;

/// Bytes above `SOFT_LIMIT` kept for the error path: one eval step + the error + the drop of the
/// partial values + the print + one history entry (S-107). The ceiling cap always leaves
/// `RESERVE / 2`, so that half is sized (MS9, CONTRACTS §18.4): `RESERVE / 2 >= (S + E) / (1 - f)`
/// with S = 4 KB (the unchecked single-step overshoot; the `lab run mem` G11 sweeps measure
/// ~2.4 KB, CONTRACTS §18.4), E = 12 KB (the editor's infallible error-path allocations, MS2) and f = 0.15 (the
/// T-F1 fragmentation, 0.124 measured in QEMU): 18.8 KB, so `RESERVE / 2` = 20 KB.
pub const RESERVE: usize = 40 * 1024;

/// Past this many live bytes the meter sets the low flag. Always `HEAP_BUDGET - RESERVE`.
pub const SOFT_LIMIT: usize = HEAP_BUDGET - RESERVE;

/// The low flag clears only when live bytes fall below `ceiling() - HYSTERESIS` (inside one form:
/// a free must be real, not one block's flicker). Confirmed by MS9.
pub const HYSTERESIS: usize = 2 * 1024;

/// Room a form gets when it **starts** above `SOFT_LIMIT - GRACE` (the previous form's print and
/// history entry used part of the reserve), so that `(def a1 nil)` and `(+ 1 1)` can still run
/// (each needs well under 1 KB: read, a small history entry, the print). Confirmed by MS9.
pub const GRACE: usize = 2 * 1024;

/// LlffHeap's smallest block (thumbv8m).
pub const MIN_BLOCK: usize = 8;

/// The bytes a request of `size` really takes in LlffHeap: at least `MIN_BLOCK`, rounded up to a
/// multiple of 4. The meter counts this, never `Layout::size` (test matrix F4, F5).
pub const fn block_size(size: usize) -> usize {
    let r = size.saturating_add(3) & !3;
    if r < MIN_BLOCK { MIN_BLOCK } else { r }
}

/// The ceiling `rearm()` sets for an entry that starts with `in_use` live bytes:
/// `min(HEAP_BUDGET - RESERVE / 2, max(SOFT_LIMIT, in_use + GRACE))`.
pub const fn ceiling_for(in_use: usize) -> usize {
    let cap = HEAP_BUDGET - RESERVE / 2;
    let grace = in_use.saturating_add(GRACE);
    let want = if grace > SOFT_LIMIT { grace } else { SOFT_LIMIT };
    if want > cap { cap } else { want }
}

/// What an evaluation that starts near its lower ceiling may still add, `GRACE` at a time, before it
/// is refused (`ceiling_leaving`): enough forms to free something.
pub const CREEP: usize = 8 * 1024;

/// One step may pass a ceiling by about this much before the flag stops it (`RESERVE`'s S).
pub const OVERSHOOT: usize = 4 * 1024;

/// The ceiling `rearm_leaving(room)` sets. An app's handler that `rearm`s after the evaluation has at
/// least `room` bytes to `SOFT_LIMIT`, one step's overshoot included. The last `CREEP` bytes below it
/// are given `GRACE` at a time. An evaluation that starts above it (the app grew) gets nothing more:
/// then the app must free some of its own.
pub const fn ceiling_leaving(in_use: usize, room: usize) -> usize {
    let cap = SOFT_LIMIT.saturating_sub(room).saturating_sub(OVERSHOOT);
    let soft = cap.saturating_sub(CREEP);
    let grace = in_use.saturating_add(GRACE);
    let want = if grace > soft { grace } else { soft };
    if want > cap { cap } else { want }
}

/// The metering wrapper a target installs as its `#[global_allocator]` around its own allocator
/// (`Metered<LlffHeap>` on calc-qemu and the firmware, `Metered<std::alloc::System>` on std hosts).
pub struct Metered<A> {
    inner: A,
}

impl<A> Metered<A> {
    pub const fn new(inner: A) -> Self {
        Metered { inner }
    }

    /// The wrapped allocator: for `LlffHeap::init`, and for the idle fragmentation probe, which
    /// must bypass the meter (§18.7).
    pub const fn inner(&self) -> &A {
        &self.inner
    }
}

// ---- the counters: one word holds the live bytes AND the low flag (§18.4 option a) -----------------

/// The flag bit of `Meter::state`; the live bytes are the other bits. On a 32-bit target that is
/// 31 bits of live bytes (2 GiB), far above `HEAP_BUDGET`.
const FLAG: usize = 1 << (usize::BITS - 1);
const MASK: usize = !FLAG;

/// The meter's state. The process has exactly one (`METER`); unit tests build a local one so they
/// never touch the process meter that other lib tests (Editor, Env) read.
struct Meter {
    /// Live counted bytes (`MASK` bits) and the low flag (`FLAG` bit). Every change is one
    /// compare-exchange, so the flag always agrees with the byte count stored next to it.
    state: AtomicUsize,
    peak: AtomicUsize,
    ceiling: AtomicUsize,
}

static METER: Meter = Meter::new();
#[cfg(not(target_os = "none"))]
static OVERSHOOTS: AtomicUsize = AtomicUsize::new(0);

impl Meter {
    const fn new() -> Meter {
        Meter {
            state: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            ceiling: AtomicUsize::new(SOFT_LIMIT),
        }
    }

    /// Take `sub` bytes off and put `add` bytes on, in one compare-exchange that also decides the
    /// flag from the new total (§18.4 "No stale flag", option a). A growth (`add > sub`) that
    /// leaves the total above the ceiling sets the flag; a net free that leaves it below
    /// `ceiling - HYSTERESIS` clears it; anything else keeps it. With `limit`, a growth that would
    /// leave the total above `limit` changes nothing and returns `None` (the bare-metal hard
    /// refusal). Returns the new total and the flag bit as it was before.
    fn apply(&self, sub: usize, add: usize, limit: Option<usize>) -> Option<(usize, usize)> {
        let mut cur = self.state.load(Relaxed);
        loop {
            debug_assert!(sub <= cur & MASK, "freed more than is counted");
            let nu = (cur & MASK).saturating_sub(sub).saturating_add(add).min(MASK);
            if add > sub {
                if let Some(l) = limit {
                    if nu > l {
                        return None;
                    }
                }
            }
            let c = self.ceiling.load(Acquire);
            let mut flag = cur & FLAG;
            if add > sub {
                if nu > c {
                    flag = FLAG;
                }
            } else if sub > add && nu < c.saturating_sub(HYSTERESIS) {
                flag = 0;
            }
            match self.state.compare_exchange_weak(cur, nu | flag, Relaxed, Relaxed) {
                Ok(_) => {
                    if add > sub {
                        self.peak.fetch_max(nu, Relaxed);
                    }
                    return Some((nu, cur & FLAG));
                }
                Err(actual) => cur = actual,
            }
        }
    }

    /// Undo a growth of `bs` bytes whose allocation the inner allocator then refused: take the
    /// bytes off and restore the flag bit `was` it had before, unless the total is still above
    /// the ceiling.
    #[cfg_attr(not(target_os = "none"), allow(dead_code))]
    fn undo(&self, bs: usize, was: usize) {
        let mut cur = self.state.load(Relaxed);
        loop {
            let nu = (cur & MASK).saturating_sub(bs);
            let c = self.ceiling.load(Acquire);
            // Above the ceiling keep what is there; below the band the flag is clear; inside the
            // band keep the earlier flag only if it is still set (an interrupt free may have
            // cleared it legitimately while the allocation was in flight).
            let flag = if nu > c {
                cur & FLAG
            } else if nu < c.saturating_sub(HYSTERESIS) {
                0
            } else {
                was & cur & FLAG
            };
            match self.state.compare_exchange_weak(cur, nu | flag, Relaxed, Relaxed) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }

    /// `ceiling := ceiling_for(live bytes)` and clear the flag. A rearm on one thread while
    /// another thread does counted work is out of scope (§18.4: one entry at a time). The Release
    /// store pairs with the Acquire loads in `apply`, so a thread that allocates after the rearm
    /// sees the new ceiling. If the flag is already clear the CAS just rewrites the same value.
    fn rearm(&self) {
        self.rearm_to(ceiling_for)
    }

    /// `rearm` with the ceiling `to` gives for the live bytes.
    fn rearm_to(&self, to: impl Fn(usize) -> usize) {
        let mut cur = self.state.load(Relaxed);
        loop {
            self.ceiling.store(to(cur & MASK), Release);
            match self.state.compare_exchange_weak(cur, cur & MASK, Release, Relaxed) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }
}

fn apply(sub: usize, add: usize, limit: Option<usize>) -> Option<(usize, usize)> {
    METER.apply(sub, add, limit)
}

// Bare metal: count every allocation, refuse (null) past HEAP_BUDGET, no header, and the default
// `realloc` / `alloc_zeroed` (alloc + copy + dealloc through these two methods).
//
// SAFETY: `alloc` and `dealloc` forward the caller's layout unchanged to `inner`; the counters are
// only bookkeeping. `dealloc` subtracts `block_size(layout.size())`, which is exactly what `alloc`
// added for the same layout (the GlobalAlloc contract guarantees the same layout comes back).
#[cfg(target_os = "none")]
unsafe impl<A: GlobalAlloc> GlobalAlloc for Metered<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let bs = block_size(layout.size());
        let Some((_, was)) = apply(0, bs, Some(HEAP_BUDGET)) else {
            return core::ptr::null_mut();
        };
        let p = unsafe { self.inner.alloc(layout) };
        if p.is_null() {
            METER.undo(bs, was);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        apply(block_size(layout.size()), 0, None);
        unsafe { self.inner.dealloc(ptr, layout) }
    }
}

/// Std hosts: a header of `max(16, align)` bytes in front of every block (counted or not) that
/// stores the counted size (`block_size(size)`, 0 = not counted). Never returns null by itself.
#[cfg(not(target_os = "none"))]
mod host {
    use super::*;

    #[inline]
    pub fn hdr(align: usize) -> usize {
        if align > 16 { align } else { 16 }
    }

    /// The layout of header + block, or `None` on overflow.
    pub fn outer(size: usize, align: usize) -> Option<Layout> {
        Layout::from_size_align(size.checked_add(hdr(align))?, align).ok()
    }

    /// What a block allocated now counts for: `block_size(size)` inside a scope, else 0.
    #[inline]
    pub fn count_now(size: usize) -> usize {
        if super::counted() { block_size(size) } else { 0 }
    }

    /// Add `add` and take `sub` (std never refuses), counting an overshoot of the budget.
    pub fn account(sub: usize, add: usize) {
        if sub == 0 && add == 0 {
            return;
        }
        if let Some((nu, _)) = apply(sub, add, None) {
            if add > sub && nu > HEAP_BUDGET {
                OVERSHOOTS.fetch_add(1, Relaxed);
            }
        }
    }

    /// Where the owner tag sits in the header (after the counted size; the header is at least 16
    /// bytes, so it fits on 32- and 64-bit hosts alike).
    const OWNER_AT: usize = 8;

    /// Write the counted size and the owner tag into the header at `base`; return the user pointer.
    ///
    /// # Safety
    /// `base` points to at least `hdr(align)` writable bytes.
    #[inline]
    pub unsafe fn stamp(base: *mut u8, align: usize, counted: usize, owner: u32) -> *mut u8 {
        unsafe {
            (base as *mut usize).write_unaligned(counted);
            (base.add(OWNER_AT) as *mut u32).write_unaligned(owner);
            base.add(hdr(align))
        }
    }

    /// Read the counted size and the owner tag from the header in front of the user pointer `ptr`.
    ///
    /// # Safety
    /// `ptr` came from `stamp` with the same `align`.
    #[inline]
    pub unsafe fn counted_of(ptr: *mut u8, align: usize) -> (*mut u8, usize, u32) {
        unsafe {
            let base = ptr.sub(hdr(align));
            let n = (base as *const usize).read_unaligned();
            let owner = (base.add(OWNER_AT) as *const u32).read_unaligned();
            (base, n, owner)
        }
    }
}

// SAFETY: every block is `hdr(align)` bytes larger than the caller's and the pointer handed out is
// `hdr(align)` bytes past the inner block's start, so it keeps the caller's alignment (`hdr` is a
// multiple of `align`: 16 when align <= 16, else align itself). `dealloc` / `realloc` step back by
// the same amount and pass the inner allocator exactly the layout it allocated (`size + hdr`,
// same align). The header is read and written unaligned (it sits at the inner block's start, which
// is only `align`-aligned).
#[cfg(not(target_os = "none"))]
unsafe impl<A: GlobalAlloc> GlobalAlloc for Metered<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(outer) = host::outer(layout.size(), layout.align()) else {
            return core::ptr::null_mut();
        };
        let base = unsafe { self.inner.alloc(outer) };
        if base.is_null() {
            return base;
        }
        mark_installed();
        let n = host::count_now(layout.size());
        let owner = charge(n);
        // A block an instance owns is the instance's, not the process meter's (PLI-358).
        if owner == 0 {
            host::account(0, n);
        }
        unsafe { host::stamp(base, layout.align(), n, owner) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let Some(outer) = host::outer(layout.size(), layout.align()) else {
            return core::ptr::null_mut();
        };
        // The inner allocator zeroes the header too; `stamp` then overwrites it.
        let base = unsafe { self.inner.alloc_zeroed(outer) };
        if base.is_null() {
            return base;
        }
        mark_installed();
        let n = host::count_now(layout.size());
        let owner = charge(n);
        // A block an instance owns is the instance's, not the process meter's (PLI-358).
        if owner == 0 {
            host::account(0, n);
        }
        unsafe { host::stamp(base, layout.align(), n, owner) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let (base, n, owner) = unsafe { host::counted_of(ptr, layout.align()) };
        if owner == 0 {
            host::account(n, 0);
        }
        credit(owner, n);
        // `outer` cannot fail here: the same layout was accepted by `alloc`.
        if let Some(outer) = host::outer(layout.size(), layout.align()) {
            unsafe { self.inner.dealloc(base, outer) }
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let align = layout.align();
        let (Some(old_outer), Some(new_outer)) = (
            host::outer(layout.size(), align),
            host::outer(new_size, align),
        ) else {
            return core::ptr::null_mut();
        };
        let (base, old_n, old_owner) = unsafe { host::counted_of(ptr, align) };
        let nb = unsafe { self.inner.realloc(base, old_outer, new_outer.size()) };
        if nb.is_null() {
            return nb; // the old block is untouched and keeps its header and its count
        }
        // §18.3: free of the old size + allocation of the new size. Whether the new block is
        // counted, and whose it is, follows the scope and the instance of the thread that
        // reallocates it.
        let new_n = host::count_now(new_size);
        credit(old_owner, old_n);
        let owner = charge(new_n);
        // Process meter: only the blocks no instance owns (PLI-358).
        host::account(if old_owner == 0 { old_n } else { 0 }, if owner == 0 { new_n } else { 0 });
        unsafe { host::stamp(nb, align, new_n, owner) }
    }
}

/// calc-core's live bytes now (sum of `block_size` of every counted block; on std hosts not the blocks an
/// [`Instance`] owns).
pub fn in_use() -> usize {
    METER.state.load(Relaxed) & MASK
}

/// The highest `in_use()` since the last `reset_peak()`.
pub fn peak() -> usize {
    METER.peak.load(Relaxed)
}

/// Restart the peak from the live bytes now (not from zero), as `CountingHeap` did.
pub fn reset_peak() {
    METER.peak.store(in_use(), Relaxed);
    // An allocation that raced between the load and the store may have been lost: take it back.
    METER.peak.fetch_max(in_use(), Relaxed);
}

/// The current form's ceiling (set by `rearm`; `SOFT_LIMIT` until the first `rearm`).
pub fn ceiling() -> usize {
    METER.ceiling.load(Acquire)
}

/// Bytes a counted allocation can still take before it crosses the ceiling:
/// `ceiling().saturating_sub(in_use())`.
pub fn headroom() -> usize {
    ceiling().saturating_sub(in_use())
}

/// Called once per top-level entry, **before read**: by `rep` and by the Editor's evaluate path
/// (never by `eval` or `eval_in`). Sets the ceiling to `ceiling_for(in_use())` and clears the low
/// flag; it does not clear the test hook.
pub fn rearm() {
    METER.rearm()
}

/// `rearm` for the person's own evaluation while an app runs (CLC1, WS-RT-15): `room` bytes below
/// `SOFT_LIMIT` stay free, so the app's next call, which `rearm`s, can show the error.
pub fn rearm_leaving(room: usize) {
    METER.rearm_to(|in_use| ceiling_leaving(in_use, room))
}

/// Std hosts only: how many counted allocations were granted although they took `in_use()` past
/// `HEAP_BUDGET` (a std meter never returns null, §18.3). Harnesses and tests assert it stays 0.
/// Always 0 on bare metal, where such an allocation is refused instead.
pub fn overshoots() -> usize {
    #[cfg(not(target_os = "none"))]
    {
        OVERSHOOTS.load(Relaxed)
    }
    #[cfg(target_os = "none")]
    {
        0
    }
}

/// The low-memory flag. `eval_in` reads it on every step (§18.4). True when a counted allocation
/// left `in_use() > ceiling()`, until a free brings `in_use()` below `ceiling() - HYSTERESIS` or
/// the next `rearm()`; also true while the test hook is on.
#[inline]
pub fn low() -> bool {
    // On a std host an instance's cap replaces the process ceiling while it is current (PLI-358):
    // the 256 KB calculator budget is for `Scope` users and the firmware, not for a desktop host.
    forced() || (METER.state.load(Relaxed) & FLAG != 0 && !instance_rules()) || instance_over_cap()
}

/// True on a std host while an [`Instance`] is current on this thread: its cap is the only limit then.
/// Always false on bare metal, where the 256 KB `HEAP_BUDGET` is the real heap and stays a hard limit.
#[inline]
fn instance_rules() -> bool {
    cfg!(not(target_os = "none")) && current_slot().is_some()
}

/// Test hook: force `low()` on (or off again). On std hosts it acts on the calling thread only,
/// so parallel tests do not see each other's hook; on bare metal it is global. Not for product
/// code.
#[doc(hidden)]
pub fn force_low(on: bool) {
    imp::set_forced(on)
}

#[inline]
fn forced() -> bool {
    imp::forced()
}

/// Whether an allocation made now, on this thread, is calc-core's and so counted: always on bare
/// metal; on std hosts only inside a `Scope`.
#[inline]
pub fn counted() -> bool {
    imp::counted()
}

/// RAII marker: while one is alive on a thread, that thread's allocations are calc-core's
/// (counted). Scopes nest. A no-op on bare metal, where everything is counted. Not `Send`.
pub struct Scope {
    _not_send: core::marker::PhantomData<*const ()>,
}

impl Scope {
    pub fn enter() -> Scope {
        imp::enter();
        Scope {
            _not_send: core::marker::PhantomData,
        }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        imp::leave();
    }
}

/// Run `f` inside a `Scope`.
pub fn scoped<R>(f: impl FnOnce() -> R) -> R {
    let _s = Scope::enter();
    f()
}

/// Run `f` with this thread's scope suspended: on std hosts its allocations are not calc-core's
/// and do not count, even inside a `Scope`; a block it allocates is stamped 0 and so subtracts
/// nothing when it is freed later. For a host's **storage** that lives on the heap only because
/// the host has no flash: the in-memory snapshot store (`MemoryServices::save_state`, the sim's
/// store, calc-host's state file path). On the device that store is flash, not heap (§18.3).
/// Bare metal: a no-op, everything counts. Do not drop an outer `Scope` inside `f`: the restore
/// at the end of `f` would put back the old depth and count again on a scope that is gone.
pub fn uncounted<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            imp::restore(self.0);
        }
    }
    let _r = Restore(imp::suspend());
    f()
}

// ---- S-110 helpers: reserve first, then build ------------------------------------------------

/// `Err(OutOfMemory)` if a counted allocation of `bytes` would cross the ceiling. For built-ins
/// whose allocation is not a `Vec` (a BigInt result, an `Rc<[T]>`). Always `Ok` when `counted()`
/// is false (a std host outside a scope).
pub fn check(bytes: usize) -> Result<()> {
    if counted() {
        let bs = block_size(bytes);
        if !instance_rules() && in_use().saturating_add(bs) > ceiling() {
            return Err(Error::OutOfMemory);
        }
        // The current instance's cap (LIB1-T2).
        if let Some(s) = current_slot()
            && s.in_use.load(Relaxed).saturating_add(bs) > s.cap.load(Relaxed)
        {
            return Err(Error::OutOfMemory);
        }
    }
    Ok(())
}

/// Grow a buffer of `elem` bytes per item from `cap` to at least `need` items: the new capacity
/// is `max(2 * cap, need)` when `amortized`, else `need`. `check`s its bytes first. Returns the
/// number of items to pass to `try_reserve_exact` (0 = no growth needed).
fn grow(len: usize, cap: usize, additional: usize, elem: usize, amortized: bool) -> Result<usize> {
    let need = len.checked_add(additional).ok_or(Error::OutOfMemory)?;
    if need <= cap {
        return Ok(0);
    }
    let target = if amortized { need.max(cap.saturating_mul(2)) } else { need };
    check(target.checked_mul(elem).ok_or(Error::OutOfMemory)?)?;
    Ok(target - len)
}

/// `Vec::try_reserve` behind the meter: computes the new capacity itself (`max(2 * cap,
/// len + additional)`), `check`s it, then `try_reserve_exact`s it. `Err(OutOfMemory)` on a
/// refusal by the meter or the allocator, or on a capacity overflow.
pub fn reserve<T>(v: &mut Vec<T>, additional: usize) -> Result<()> {
    let n = grow(v.len(), v.capacity(), additional, core::mem::size_of::<T>(), true)?;
    v.try_reserve_exact(n).map_err(|_| Error::OutOfMemory)
}

/// `Vec::try_reserve_exact` behind the meter (new capacity `len + additional`).
pub fn reserve_exact<T>(v: &mut Vec<T>, additional: usize) -> Result<()> {
    let n = grow(v.len(), v.capacity(), additional, core::mem::size_of::<T>(), false)?;
    v.try_reserve_exact(n).map_err(|_| Error::OutOfMemory)
}

/// An empty `Vec` with room for exactly `n` items, behind the meter.
pub fn with_capacity<T>(n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    reserve_exact(&mut v, n)?;
    Ok(v)
}

/// `String::try_reserve` behind the meter (same capacity rule as `reserve`).
pub fn reserve_str(s: &mut String, additional: usize) -> Result<()> {
    let n = grow(s.len(), s.capacity(), additional, 1, true)?;
    s.try_reserve_exact(n).map_err(|_| Error::OutOfMemory)
}

// ---- instances (LIB1-T2, CADR-0225 §3) ---------------------------------------------------------

/// How many instances may exist at once in one process.
pub const MAX_INSTANCES: usize = 64;

/// One instance's counters. A slot is reused after its `Instance` drops; `generation` moves on then,
/// so a block the old instance allocated and frees later credits nobody.
struct Slot {
    used: portable_atomic::AtomicBool,
    /// The low 24 bits go into every owner tag this slot hands out.
    generation: portable_atomic::AtomicU32,
    in_use: AtomicUsize,
    peak: AtomicUsize,
    cap: AtomicUsize,
}

impl Slot {
    const fn new() -> Slot {
        Slot {
            used: portable_atomic::AtomicBool::new(false),
            generation: portable_atomic::AtomicU32::new(0),
            in_use: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            cap: AtomicUsize::new(usize::MAX),
        }
    }
}

static SLOTS: [Slot; MAX_INSTANCES] = [const { Slot::new() }; MAX_INSTANCES];

/// True once a meter that charges instances has run: `Metered` on a std host, `InstanceMetered` on
/// bare metal.
static INSTALLED: portable_atomic::AtomicBool = portable_atomic::AtomicBool::new(false);

#[inline]
fn mark_installed() {
    if !INSTALLED.load(Relaxed) {
        INSTALLED.store(true, Relaxed);
    }
}

/// True when this program's global allocator can charge instances (`Metered` on a std host,
/// [`InstanceMetered`] on bare metal) and has allocated at least once. A host refuses a heap cap
/// without it, so a cap is never silently ignored (CADR-0225 §2). Plain `Metered` on bare metal
/// (the calc firmware) answers false.
pub fn installed() -> bool {
    INSTALLED.load(Relaxed)
}

/// An owner tag: slot index + 1 in the low 8 bits, the slot's generation in the high 24. 0 = nobody.
fn tag_of(index: usize, generation: u32) -> u32 {
    (generation & 0x00ff_ffff) << 8 | (index as u32 + 1)
}

/// The slot a tag names, if it still belongs to the instance that made the tag.
fn slot_of(tag: u32) -> Option<&'static Slot> {
    let i = (tag & 0xff) as usize;
    if i == 0 {
        return None;
    }
    let s = SLOTS.get(i - 1)?;
    (s.generation.load(Relaxed) & 0x00ff_ffff == tag >> 8).then_some(s)
}

/// The current instance's slot on this thread, if one is current.
#[inline]
fn current_slot() -> Option<&'static Slot> {
    match imp::current() {
        0 => None,
        t => slot_of(t),
    }
}

/// True while the current instance holds more than its cap.
#[inline]
fn instance_over_cap() -> bool {
    match current_slot() {
        Some(s) => s.in_use.load(Relaxed) > s.cap.load(Relaxed),
        None => false,
    }
}

/// Charge `n` counted bytes to the current instance; its tag for the block's header (0 if none).
#[inline]
fn charge(n: usize) -> u32 {
    if n == 0 {
        return 0;
    }
    let t = imp::current();
    if let Some(s) = slot_of(t) {
        let nu = s.in_use.fetch_add(n, Relaxed).saturating_add(n);
        s.peak.fetch_max(nu, Relaxed);
        t
    } else {
        0
    }
}

/// Give `n` bytes back to the instance `tag` names, if it still exists.
#[inline]
fn credit(tag: u32, n: usize) {
    if n == 0 {
        return;
    }
    if let Some(s) = slot_of(tag) {
        let mut cur = s.in_use.load(Relaxed);
        while let Err(actual) =
            s.in_use.compare_exchange_weak(cur, cur.saturating_sub(n), Relaxed, Relaxed)
        {
            cur = actual;
        }
    }
}

/// One instance's share of the heap (CADR-0225 §3): a cap, and the bytes its allocations hold now.
/// Not `Clone`; dropping it frees its slot, and blocks it still owns then credit nobody when freed.
pub struct Instance {
    index: usize,
    tag: u32,
}

impl Instance {
    /// A new instance with room for `cap` live bytes (`usize::MAX` for no cap). `Err(OutOfMemory)`
    /// when `MAX_INSTANCES` already exist.
    pub fn new(cap: usize) -> Result<Instance> {
        for (index, s) in SLOTS.iter().enumerate() {
            if s.used.compare_exchange(false, true, Acquire, Relaxed).is_ok() {
                let generation = s.generation.fetch_add(1, Relaxed).wrapping_add(1);
                s.in_use.store(0, Relaxed);
                s.peak.store(0, Relaxed);
                s.cap.store(cap, Relaxed);
                return Ok(Instance { index, tag: tag_of(index, generation) });
            }
        }
        Err(Error::OutOfMemory)
    }

    fn slot(&self) -> &'static Slot {
        &SLOTS[self.index]
    }

    /// Make this instance the thread's current one until the guard drops; the previous one (if any)
    /// is current again then. Guards nest. Also enters a [`Scope`], so its allocations count on std
    /// hosts.
    pub fn enter(&self) -> Entered<'_> {
        let scope = Scope::enter();
        let prev = imp::set_current(self.tag);
        Entered {
            prev,
            _scope: scope,
            _instance: core::marker::PhantomData,
        }
    }

    /// Live bytes charged to this instance.
    pub fn in_use(&self) -> usize {
        self.slot().in_use.load(Relaxed)
    }

    /// The highest `in_use` since it was made.
    pub fn peak(&self) -> usize {
        self.slot().peak.load(Relaxed)
    }

    pub fn cap(&self) -> usize {
        self.slot().cap.load(Relaxed)
    }

    /// Change the cap. Bytes already held stay; past the cap only new allocations are refused.
    pub fn set_cap(&self, cap: usize) {
        self.slot().cap.store(cap, Relaxed)
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let s = self.slot();
        // A later free of a block this instance owned names an old generation: it credits nobody.
        s.generation.fetch_add(1, Relaxed);
        s.used.store(false, Release);
    }
}

/// While it lives, its instance is the thread's current one (`Instance::enter`). Not `Send`.
pub struct Entered<'a> {
    prev: u32,
    _scope: Scope,
    _instance: core::marker::PhantomData<&'a Instance>,
}

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        imp::set_current(self.prev);
    }
}

/// Bare metal: the meter for a program that embeds instances (the Pico static library of LIB1 batch
/// 2), in place of `Metered`. It counts as `Metered` does and refuses past `HEAP_BUDGET` the same way,
/// and puts a header of `max(4, align)` bytes in front of every block to hold its owner tag, so a free
/// credits the instance that allocated the block. That header is the cost of per-instance caps on
/// bare metal; the calc firmware keeps plain `Metered` and pays nothing.
#[cfg(target_os = "none")]
pub struct InstanceMetered<A> {
    inner: A,
}

#[cfg(target_os = "none")]
impl<A> InstanceMetered<A> {
    pub const fn new(inner: A) -> Self {
        InstanceMetered { inner }
    }

    /// The wrapped allocator (for `LlffHeap::init`).
    pub const fn inner(&self) -> &A {
        &self.inner
    }

    /// The header in front of a block of alignment `align`: room for the owner tag, keeping the
    /// alignment.
    pub const fn header(align: usize) -> usize {
        if align > 4 { align } else { 4 }
    }
}

// SAFETY: every block is `header(align)` bytes larger than the caller's and the pointer handed out
// is `header(align)` bytes past the inner block's start, so it keeps the caller's alignment
// (`header` is a multiple of `align`). `dealloc` steps back by the same amount and passes the inner
// allocator exactly the layout it allocated. The counted size is `block_size` of the whole inner
// block, recomputed from the layout on free. The owner tag is read and written as a `u32` at the
// inner block's start, which is at least 4-aligned (`header` >= 4 and the outer align is >= 4).
#[cfg(target_os = "none")]
unsafe impl<A: GlobalAlloc> GlobalAlloc for InstanceMetered<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let h = Self::header(layout.align());
        let Some(outer) = layout
            .size()
            .checked_add(h)
            .and_then(|n| Layout::from_size_align(n, layout.align().max(4)).ok())
        else {
            return core::ptr::null_mut();
        };
        let bs = block_size(outer.size());
        let Some((_, was)) = apply(0, bs, Some(HEAP_BUDGET)) else {
            return core::ptr::null_mut();
        };
        let base = unsafe { self.inner.alloc(outer) };
        if base.is_null() {
            METER.undo(bs, was);
            return base;
        }
        mark_installed();
        let owner = charge(bs);
        unsafe {
            (base as *mut u32).write(owner);
            base.add(h)
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let h = Self::header(layout.align());
        let size = layout.size() + h;
        let bs = block_size(size);
        unsafe {
            let base = ptr.sub(h);
            let owner = (base as *const u32).read();
            apply(bs, 0, None);
            credit(owner, bs);
            // The same layout `alloc` accepted, so this cannot fail.
            if let Ok(outer) = Layout::from_size_align(size, layout.align().max(4)) {
                self.inner.dealloc(base, outer)
            }
        }
    }
}

// ---- per-target state ------------------------------------------------------------------------

#[cfg(target_os = "none")]
mod imp {
    use portable_atomic::{AtomicBool, Ordering::Relaxed};

    static FORCED: AtomicBool = AtomicBool::new(false);

    pub fn set_forced(on: bool) {
        FORCED.store(on, Relaxed)
    }
    #[inline]
    pub fn forced() -> bool {
        FORCED.load(Relaxed)
    }
    #[inline]
    pub fn counted() -> bool {
        true
    }
    pub fn enter() {}
    pub fn leave() {}
    pub fn suspend() -> u32 {
        0
    }
    pub fn restore(_: u32) {}

    // One thread on bare metal: the current instance is a plain static.
    static CURRENT: portable_atomic::AtomicU32 = portable_atomic::AtomicU32::new(0);

    #[inline]
    pub fn current() -> u32 {
        CURRENT.load(Relaxed)
    }
    pub fn set_current(tag: u32) -> u32 {
        CURRENT.swap(tag, Relaxed)
    }
}

#[cfg(not(target_os = "none"))]
mod imp {
    use core::cell::Cell;

    // `const` init and no destructor, so these are safe to read from inside a global allocator
    // and during thread teardown (MS3 relies on this).
    std::thread_local! {
        static FORCED: Cell<bool> = const { Cell::new(false) };
        static DEPTH: Cell<u32> = const { Cell::new(0) };
        /// The current instance's owner tag (0 = none), LIB1-T2.
        static CURRENT: Cell<u32> = const { Cell::new(0) };
    }

    pub fn set_forced(on: bool) {
        let _ = FORCED.try_with(|f| f.set(on));
    }
    #[inline]
    pub fn forced() -> bool {
        FORCED.try_with(Cell::get).unwrap_or(false)
    }
    #[inline]
    pub fn counted() -> bool {
        DEPTH.try_with(|d| d.get() > 0).unwrap_or(false)
    }
    pub fn enter() {
        let _ = DEPTH.try_with(|d| d.set(d.get().saturating_add(1)));
    }
    pub fn leave() {
        let _ = DEPTH.try_with(|d| d.set(d.get().saturating_sub(1)));
    }
    /// Set the scope depth to 0; return the old depth for `restore`.
    pub fn suspend() -> u32 {
        DEPTH.try_with(|d| d.replace(0)).unwrap_or(0)
    }
    pub fn restore(depth: u32) {
        let _ = DEPTH.try_with(|d| d.set(depth));
    }
    #[inline]
    pub fn current() -> u32 {
        CURRENT.try_with(Cell::get).unwrap_or(0)
    }
    /// Set the current instance; return the one before.
    pub fn set_current(tag: u32) -> u32 {
        CURRENT.try_with(|c| c.replace(tag)).unwrap_or(0)
    }
}

// These tests drive a LOCAL `Meter`, never the process `METER`: other lib tests (Editor, Env)
// read the process meter in parallel.
#[cfg(all(test, not(target_os = "none")))]
mod tests {
    use super::*;

    fn flag(m: &Meter) -> bool {
        m.state.load(Relaxed) & FLAG != 0
    }
    fn used(m: &Meter) -> usize {
        m.state.load(Relaxed) & MASK
    }

    #[test]
    fn bare_metal_refusal_rule_changes_nothing_when_refused() {
        let m = Meter::new();
        let r = m.apply(0, HEAP_BUDGET, Some(HEAP_BUDGET));
        assert_eq!(r.map(|x| x.0), Some(HEAP_BUDGET));
        assert!(flag(&m), "past the ceiling sets the flag");
        assert_eq!(m.apply(0, 1, Some(HEAP_BUDGET)), None, "one byte past the budget is refused");
        assert_eq!(used(&m), HEAP_BUDGET, "a refusal changes nothing");
        m.apply(HEAP_BUDGET, 0, None);
        assert!(!flag(&m));
    }

    #[test]
    fn undo_restores_the_flag_the_growth_set() {
        let m = Meter::new();
        m.apply(0, SOFT_LIMIT - 8, None);
        let (_, was) = m.apply(0, 16, Some(HEAP_BUDGET)).unwrap();
        assert_eq!(was, 0);
        assert!(flag(&m), "the growth crossed the ceiling");
        m.undo(16, was);
        assert!(!flag(&m), "the refused allocation leaves no stale flag");
        assert_eq!(used(&m), SOFT_LIMIT - 8);
        // A flag that was already set stays set while still above the ceiling.
        m.apply(0, 100, None);
        assert!(flag(&m));
        let (_, was) = m.apply(0, 16, Some(HEAP_BUDGET)).unwrap();
        assert_eq!(was, FLAG);
        m.undo(16, was);
        assert!(flag(&m));
    }

    #[test]
    fn undo_does_not_resurrect_a_flag_an_interrupt_free_cleared() {
        let m = Meter::new();
        m.apply(0, SOFT_LIMIT + 100, None);
        let (_, was) = m.apply(0, 16, Some(HEAP_BUDGET)).unwrap();
        assert_eq!(was, FLAG);
        // An interrupt frees a lot while the inner allocation is in flight: the flag clears.
        m.apply(5000, 0, None);
        assert!(!flag(&m));
        m.undo(16, was);
        assert!(!flag(&m), "below the band: no stale flag");
        // Inside the band with the flag already clear: it stays clear.
        let m = Meter::new();
        m.apply(0, SOFT_LIMIT + 100, None);
        let (_, was) = m.apply(0, 16, Some(HEAP_BUDGET)).unwrap();
        m.apply(1500, 0, None); // total SOFT - 1384: inside the band, flag still set
        assert!(flag(&m));
        m.apply(1, 0, None);
        m.state.fetch_and(MASK, Relaxed); // model a clear by a concurrent free
        m.undo(16, was);
        assert!(!flag(&m));
    }

    #[test]
    fn flag_follows_the_same_word_as_the_counter() {
        let m = Meter::new();
        let c = m.ceiling.load(Relaxed);
        m.apply(0, c, None);
        assert!(!flag(&m), "at the ceiling is not past it");
        m.apply(0, 1, None);
        assert!(flag(&m));
        m.apply(1, 0, None);
        assert!(flag(&m), "inside the hysteresis band the flag stays");
        m.apply(HYSTERESIS - 1, 0, None);
        assert!(flag(&m));
        m.apply(1, 0, None);
        assert!(flag(&m), "exactly ceiling - HYSTERESIS is not below it");
        m.apply(1, 0, None);
        assert!(!flag(&m), "below ceiling - HYSTERESIS it clears");
        m.rearm();
        assert_eq!(used(&m), c - HYSTERESIS - 1);
    }

    #[test]
    fn an_evaluation_leaves_room_for_the_app() {
        const ROOM: usize = 24 * 1024;
        let cap = SOFT_LIMIT - ROOM - OVERSHOOT;
        assert_eq!(ceiling_leaving(0, ROOM), cap - CREEP);
        assert_eq!(ceiling_leaving(cap - CREEP, ROOM), cap - CREEP + GRACE);
        assert_eq!(ceiling_leaving(SOFT_LIMIT, ROOM), cap);
        assert_eq!(ceiling_leaving(1, usize::MAX), 0);
        // forms that each keep all they may: they end at the cap, and the app then has its room
        let m = Meter::new();
        for _ in 0..40 {
            m.rearm_to(|n| ceiling_leaving(n, ROOM));
            let free = m.ceiling.load(Relaxed).saturating_sub(used(&m));
            m.apply(0, free, None);
            assert!(!flag(&m));
        }
        assert_eq!(used(&m), cap);
        m.apply(0, OVERSHOOT, None);
        assert!(flag(&m), "past the cap is refused");
        m.rearm();
        assert!(!flag(&m));
        m.apply(0, ROOM, None);
        assert!(!flag(&m), "the app's call has its room after one step's overshoot");
        m.apply(0, 1, None);
        assert!(flag(&m), "and no more");
        // freeing gives the person forms again
        m.apply(ROOM + OVERSHOOT + 1 + 2 * GRACE, 0, None);
        m.rearm_to(|n| ceiling_leaving(n, ROOM));
        m.apply(0, GRACE, None);
        assert!(!flag(&m));
    }
}
