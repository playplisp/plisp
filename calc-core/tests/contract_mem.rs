//! MS0 contract test (docs/CONTRACTS.md §18, S-104, S-109, S-110): the static error kinds and
//! the frozen shape of `calc_core::mem`. It checks shapes and the test hook, not the meter's
//! counting (that is MS3's `tests/mem.rs`).
use calc_core::{Error, mem};
use core::alloc::{GlobalAlloc, Layout};
use core::cell::Cell;
use core::fmt::Write as _;
use std::alloc::System;

// A counting allocator for THIS thread only (tests run on parallel threads), so a test can prove
// that a code path allocates nothing.
std::thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct CountThisThread;

unsafe impl GlobalAlloc for CountThisThread {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountThisThread = CountThisThread;

fn allocs_in(f: impl FnOnce()) -> usize {
    let before = ALLOCS.with(Cell::get);
    f();
    ALLOCS.with(Cell::get) - before
}

/// A fixed-size `fmt::Write` sink: formatting into it allocates nothing by itself.
struct Buf {
    bytes: [u8; 64],
    len: usize,
}

impl core::fmt::Write for Buf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        if end > self.bytes.len() {
            return Err(core::fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

fn display_without_alloc(e: &Error) -> (String, usize) {
    let mut b = Buf {
        bytes: [0; 64],
        len: 0,
    };
    let n = allocs_in(|| write!(b, "{e}").expect("fits"));
    (String::from_utf8(b.bytes[..b.len].to_vec()).unwrap(), n)
}

#[test]
fn memory_errors_print_the_short_text_and_allocate_nothing() {
    let (oom, n1) = display_without_alloc(&Error::OutOfMemory);
    let (so, n2) = display_without_alloc(&Error::StackOverflow);
    assert_eq!(oom, "out of memory");
    assert_eq!(so, "stack overflow");
    assert_eq!(
        (n1, n2),
        (0, 0),
        "Display of a memory error must not allocate"
    );
    // Building, cloning and dropping them allocates nothing either.
    let n = allocs_in(|| {
        let a = Error::OutOfMemory;
        let b = a.clone();
        let c = Error::StackOverflow;
        assert_eq!(a, b);
        assert_ne!(a, c);
        drop((a, b, c));
    });
    assert_eq!(n, 0);
    // `to_string` is what calc-host and the editor print after "!! ".
    assert_eq!(Error::OutOfMemory.to_string(), "out of memory");
    assert_eq!(Error::StackOverflow.to_string(), "stack overflow");
}

#[test]
fn kinds_and_line_prefixes() {
    assert_eq!(Error::OutOfMemory.kind(), "oom");
    assert_eq!(Error::StackOverflow.kind(), "stack");
    assert_eq!(Error::Read("x".into()).kind(), "read");
    assert_eq!(Error::Eval("x".into()).kind(), "eval");
    // The text a harness expects after "!! " for each `expect_error` kind (§18.6).
    assert_eq!(Error::line_prefix("read"), Some("read error:"));
    assert_eq!(Error::line_prefix("eval"), Some("eval error:"));
    assert_eq!(Error::line_prefix("oom"), Some("out of memory"));
    assert_eq!(Error::line_prefix("stack"), Some("stack overflow"));
    assert_eq!(Error::line_prefix("panic"), None);
    // Every error's Display starts with the prefix of its own kind.
    for e in [
        Error::Read("r".into()),
        Error::Eval("e".into()),
        Error::OutOfMemory,
        Error::StackOverflow,
    ] {
        let p = Error::line_prefix(e.kind()).expect("every kind has a prefix");
        assert!(e.to_string().starts_with(p), "{e} vs {p}");
    }
}

#[test]
fn budget_constants_and_rounding() {
    assert_eq!(mem::HEAP_BUDGET, 256 * 1024);
    assert_eq!(mem::SOFT_LIMIT, mem::HEAP_BUDGET - mem::RESERVE);
    const _: () = assert!(mem::RESERVE > 0 && mem::RESERVE < mem::HEAP_BUDGET / 2);
    const _: () = assert!(mem::HYSTERESIS > 0 && mem::HYSTERESIS < mem::RESERVE);
    const _: () = assert!(mem::GRACE > 0 && mem::GRACE < mem::RESERVE);
    // LlffHeap rounding: 8 B minimum, then a multiple of 4.
    assert_eq!(mem::MIN_BLOCK, 8);
    for (size, block) in [
        (0, 8),
        (1, 8),
        (8, 8),
        (9, 12),
        (12, 12),
        (13, 16),
        (4096, 4096),
    ] {
        assert_eq!(mem::block_size(size), block, "block_size({size})");
    }
    // The ceiling starts at SOFT_LIMIT, rises for a form that starts above it, and never passes
    // HEAP_BUDGET - RESERVE / 2.
    assert_eq!(mem::ceiling_for(0), mem::SOFT_LIMIT);
    assert_eq!(
        mem::ceiling_for(mem::SOFT_LIMIT - mem::GRACE),
        mem::SOFT_LIMIT
    );
    // u in (SOFT_LIMIT - GRACE, SOFT_LIMIT]: the form still gets GRACE (review finding 2).
    for u in [
        mem::SOFT_LIMIT - mem::GRACE + 1,
        mem::SOFT_LIMIT - mem::GRACE / 2,
        mem::SOFT_LIMIT,
    ] {
        assert_eq!(mem::ceiling_for(u), u + mem::GRACE, "ceiling_for({u})");
    }
    assert_eq!(
        mem::ceiling_for(mem::SOFT_LIMIT + 1),
        mem::SOFT_LIMIT + 1 + mem::GRACE
    );
    assert_eq!(
        mem::ceiling_for(mem::HEAP_BUDGET),
        mem::HEAP_BUDGET - mem::RESERVE / 2
    );
}

/// The meter's counters and flag are process-global (§18.10): every test that reads or changes
/// them holds this lock.
static METER: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn meter_lock() -> std::sync::MutexGuard<'static, ()> {
    METER.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[test]
fn the_api_exists_and_the_stub_changes_nothing() {
    let _g = meter_lock();
    // The meter functions and their types.
    let _: usize = mem::overshoots();
    let _: usize = mem::in_use();
    let _: usize = mem::peak();
    let _: usize = mem::ceiling();
    let _: usize = mem::headroom();
    let _: bool = mem::low();
    let _: bool = mem::counted();
    mem::reset_peak();
    mem::rearm();
    // Metered wraps any GlobalAlloc and passes allocations through.
    static M: mem::Metered<System> = mem::Metered::new(System);
    let _: &System = M.inner();
    let layout = Layout::from_size_align(24, 8).unwrap();
    unsafe {
        let p = M.alloc(layout);
        assert!(!p.is_null());
        p.write_bytes(0xAB, 24);
        M.dealloc(p, layout);
    }
}

#[test]
fn the_test_hook_toggles_low_on_this_thread_only() {
    let _g = meter_lock();
    assert!(!mem::low(), "nothing is metered in this test binary");
    mem::force_low(true);
    assert!(mem::low());
    mem::rearm();
    assert!(mem::low(), "rearm does not clear the test hook");
    // Another thread does not see this thread's hook (tests run in parallel).
    let other = std::thread::spawn(mem::low).join().unwrap();
    assert!(!other);
    mem::force_low(false);
    assert!(!mem::low());
}

#[test]
fn scopes_mark_this_threads_allocations_as_calc_core_s() {
    assert!(
        !mem::counted(),
        "outside a scope nothing is counted on a std host"
    );
    {
        let _outer = mem::Scope::enter();
        assert!(mem::counted());
        {
            let _inner = mem::Scope::enter();
            assert!(mem::counted());
        }
        assert!(mem::counted(), "scopes nest");
        assert!(
            !std::thread::spawn(mem::counted).join().unwrap(),
            "per thread"
        );
    }
    assert!(!mem::counted());
    assert!(mem::scoped(mem::counted));
    assert!(!mem::counted());
}

#[test]
fn reserve_helpers_report_out_of_memory() {
    let _g = meter_lock();
    let mut v: Vec<u64> = Vec::new();
    assert_eq!(mem::reserve(&mut v, 16), Ok(()));
    assert_eq!(v.capacity(), 16);
    // Amortized growth: the helper itself picks max(2 * cap, len + additional).
    v.extend(0..16);
    assert_eq!(mem::reserve(&mut v, 1), Ok(()));
    assert_eq!(v.capacity(), 32);
    assert_eq!(mem::reserve(&mut v, 0), Ok(()));
    assert_eq!(v.capacity(), 32, "no growth when it fits");
    let mut e: Vec<u8> = Vec::with_capacity(4);
    e.extend([1, 2, 3, 4]);
    assert_eq!(mem::reserve_exact(&mut e, 1), Ok(()));
    assert_eq!(e.capacity(), 5);
    assert_eq!(mem::reserve(&mut v, usize::MAX), Err(Error::OutOfMemory));
    assert_eq!(
        mem::reserve_exact(&mut v, usize::MAX / 2),
        Err(Error::OutOfMemory)
    );
    let w: Vec<u32> = mem::with_capacity(10).unwrap();
    assert!(w.capacity() >= 10);
    assert_eq!(
        mem::with_capacity::<u64>(usize::MAX).map(|_| ()),
        Err(Error::OutOfMemory)
    );
    let mut s = String::new();
    assert_eq!(mem::reserve_str(&mut s, 32), Ok(()));
    assert_eq!(
        mem::reserve_str(&mut s, usize::MAX),
        Err(Error::OutOfMemory)
    );
    assert_eq!(mem::check(1024), Ok(()));
}
