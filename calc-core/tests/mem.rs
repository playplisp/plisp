//! MS3: the meter itself (docs/CONTRACTS.md §18.3, §18.4, §18.10). This binary installs
//! `Metered<System>` as its global allocator, so std's own allocations (the harness, `String`s in
//! failure messages) go through the meter but are counted only inside a `Scope`.
use calc_core::{Error, mem};
use core::alloc::{GlobalAlloc, Layout};
use std::alloc::System;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[global_allocator]
static G: mem::Metered<System> = mem::Metered::new(System);

/// The meter is process-global (§18.10): every test holds this for its whole body.
static METER: Mutex<()> = Mutex::new(());

/// Take the lock and start from a clean meter: nothing live, ceiling at `SOFT_LIMIT`, flag clear.
fn start() -> MutexGuard<'static, ()> {
    let g = METER.lock().unwrap_or_else(PoisonError::into_inner);
    mem::rearm();
    assert_eq!(mem::in_use(), 0, "an earlier test leaked counted bytes");
    assert_eq!(mem::ceiling(), mem::SOFT_LIMIT);
    mem::reset_peak();
    g
}

fn bytes(n: usize) -> Vec<u8> {
    Vec::with_capacity(n)
}

#[test]
fn counts_the_rounded_block_not_the_layout_size() {
    let _g = start();
    mem::scoped(|| {
        for (req, block) in [(1, 8), (7, 8), (8, 8), (9, 12), (13, 16), (4096, 4096)] {
            let before = mem::in_use();
            let v = bytes(req);
            assert_eq!(mem::in_use() - before, block, "request {req}");
            drop(v);
            assert_eq!(mem::in_use(), before);
        }
    });
}

#[test]
fn peak_and_reset_peak() {
    let _g = start();
    mem::scoped(|| {
        let a = bytes(1000);
        let b = bytes(2000);
        assert_eq!(mem::peak(), 3000);
        drop(b);
        assert_eq!(mem::peak(), 3000, "peak stays after a free");
        mem::reset_peak();
        assert_eq!(mem::peak(), 1000, "reset restarts from the live bytes, not from 0");
        let c = bytes(400);
        assert_eq!(mem::peak(), 1400);
        drop((a, c));
        assert_eq!(mem::in_use(), 0);
    });
}

#[test]
fn ceiling_rearm_and_headroom() {
    let _g = start();
    assert_eq!(mem::headroom(), mem::SOFT_LIMIT);
    // `overshoots()` only ever grows (another test may have overshot): compare against now.
    let over = mem::overshoots();
    mem::scoped(|| {
        let v = bytes(mem::SOFT_LIMIT + 4096);
        assert!(mem::low(), "a counted allocation past the ceiling sets the flag");
        assert_eq!(mem::overshoots(), over, "still below HEAP_BUDGET");
        assert_eq!(mem::headroom(), 0);
        // The next entry: ceiling rises by GRACE over the live bytes; the flag clears.
        mem::rearm();
        assert!(!mem::low());
        assert_eq!(mem::ceiling(), mem::ceiling_for(mem::in_use()));
        assert_eq!(mem::ceiling(), mem::in_use() + mem::GRACE);
        assert_eq!(mem::headroom(), mem::GRACE);
        drop(v);
    });
    mem::rearm();
    assert_eq!(mem::ceiling(), mem::SOFT_LIMIT, "an entry that starts low gets SOFT_LIMIT again");
}

#[test]
fn flag_sets_past_the_ceiling_and_clears_with_hysteresis() {
    let _g = start();
    mem::scoped(|| {
        let big = bytes(mem::SOFT_LIMIT - 100);
        assert!(!mem::low());
        let small = bytes(200);
        assert!(mem::low(), "in_use is now SOFT_LIMIT + 100");
        drop(small);
        assert!(mem::low(), "back under the ceiling but inside the band: still low");
        // Take the live bytes to exactly ceiling - HYSTERESIS: not yet below it.
        let band = mem::in_use() - (mem::ceiling() - mem::HYSTERESIS);
        let mut big = big;
        big.shrink_to(big.capacity() - band);
        assert_eq!(mem::in_use(), mem::ceiling() - mem::HYSTERESIS);
        assert!(mem::low());
        big.shrink_to(big.capacity() - 4);
        assert!(!mem::low(), "below ceiling - HYSTERESIS the flag clears");
        drop(big);
    });
    assert!(!mem::low());
}

#[test]
fn rearm_clears_the_flag_but_not_the_hook() {
    let _g = start();
    mem::scoped(|| {
        let v = bytes(mem::SOFT_LIMIT + 8);
        assert!(mem::low());
        mem::force_low(true);
        mem::rearm();
        assert!(mem::low(), "the hook is still on");
        mem::force_low(false);
        assert!(!mem::low(), "rearm cleared the real flag");
        drop(v);
    });
}

#[test]
fn std_never_returns_null_past_the_budget_it_counts_overshoots() {
    let _g = start();
    let before = mem::overshoots();
    mem::scoped(|| {
        let v = bytes(mem::HEAP_BUDGET + 4096);
        assert!(v.capacity() >= mem::HEAP_BUDGET + 4096, "granted");
        assert!(mem::in_use() > mem::HEAP_BUDGET);
        assert_eq!(mem::overshoots(), before + 1);
        assert!(mem::low());
        let w = bytes(16);
        assert_eq!(mem::overshoots(), before + 2, "every grant past the budget counts");
        drop((v, w));
    });
    assert_eq!(mem::in_use(), 0);
    mem::rearm();
}

#[test]
fn outside_a_scope_nothing_is_counted_and_freeing_inside_does_not_underflow() {
    let _g = start();
    assert!(!mem::counted());
    let outside = bytes(5000);
    assert_eq!(mem::in_use(), 0, "not counted");
    mem::scoped(|| {
        let inside = bytes(300);
        assert_eq!(mem::in_use(), 300);
        drop(outside); // allocated outside: subtracts nothing
        assert_eq!(mem::in_use(), 300);
        drop(inside);
    });
    assert_eq!(mem::in_use(), 0);
    // Allocated inside, freed outside: still subtracts.
    let inside = mem::scoped(|| {
        let v = bytes(700);
        assert_eq!(mem::in_use(), 700);
        v
    });
    assert_eq!(mem::in_use(), 700);
    drop(inside);
    assert_eq!(mem::in_use(), 0);
}

#[test]
fn realloc_across_a_scope_edge_keeps_the_totals_right() {
    let _g = start();
    // Counted block grown outside any scope: the old count goes, the new block is not counted.
    let mut v = mem::scoped(|| {
        let mut v = bytes(100);
        v.extend(0..100u8);
        v
    });
    assert_eq!(mem::in_use(), 100);
    v.reserve_exact(900);
    assert_eq!(mem::in_use(), 0);
    assert!(v.capacity() >= 1000);
    assert!(v.iter().enumerate().all(|(i, b)| *b == i as u8), "contents moved with the block");
    // Uncounted block grown inside a scope: it counts from now on, and a free outside subtracts it.
    mem::scoped(|| {
        v.reserve_exact(1500 - v.len());
        assert_eq!(mem::in_use(), mem::block_size(v.capacity()));
        let cap = v.capacity();
        v.shrink_to(40);
        assert_eq!(mem::in_use(), mem::block_size(v.capacity()));
        assert!(v.capacity() < cap);
    });
    assert!(v.iter().enumerate().all(|(i, b)| *b == i as u8));
    assert_ne!(mem::in_use(), 0);
    drop(v);
    assert_eq!(mem::in_use(), 0);
}

#[test]
fn alloc_zeroed_is_native_and_keeps_the_header() {
    let _g = start();
    mem::scoped(|| {
        let v = vec![0u8; 400]; // alloc_zeroed
        assert_eq!(mem::in_use(), 400);
        assert!(v.iter().all(|b| *b == 0));
        drop(v);
        assert_eq!(mem::in_use(), 0);
    });
    // Directly, with an alignment above the 16-byte minimum header.
    let layout = Layout::from_size_align(256, 64).unwrap();
    unsafe {
        let p = mem::scoped(|| G.alloc_zeroed(layout));
        assert!(!p.is_null());
        assert_eq!(p as usize % 64, 0);
        assert!(core::slice::from_raw_parts(p, 256).iter().all(|b| *b == 0));
        assert_eq!(mem::in_use(), 256);
        G.dealloc(p, layout); // freed outside a scope: still subtracts
        assert_eq!(mem::in_use(), 0);
        // Allocated outside, zeroed, freed inside.
        let q = G.alloc_zeroed(layout);
        assert!(!q.is_null());
        assert!(core::slice::from_raw_parts(q, 256).iter().all(|b| *b == 0));
        assert_eq!(mem::in_use(), 0);
        mem::scoped(|| G.dealloc(q, layout));
        assert_eq!(mem::in_use(), 0);
    }
}

#[test]
fn over_aligned_blocks_keep_their_alignment_and_round_trip() {
    let _g = start();
    mem::scoped(|| unsafe {
        for align in [1usize, 2, 8, 16, 32, 128, 4096] {
            let layout = Layout::from_size_align(24, align).unwrap();
            let p = G.alloc(layout);
            assert!(!p.is_null());
            assert_eq!(p as usize % align, 0, "align {align}");
            p.write_bytes(0x5A, 24);
            let q = G.realloc(p, layout, 100);
            assert!(!q.is_null());
            assert_eq!(q as usize % align, 0, "align {align} after realloc");
            assert!(core::slice::from_raw_parts(q, 24).iter().all(|b| *b == 0x5A));
            assert_eq!(mem::in_use(), 100);
            G.dealloc(q, Layout::from_size_align(100, align).unwrap());
            assert_eq!(mem::in_use(), 0);
        }
    });
}

#[test]
fn check_and_the_reserve_helpers_use_the_ceiling() {
    let _g = start();
    // Outside a scope nothing is calc-core's: check never refuses.
    assert_eq!(mem::check(mem::HEAP_BUDGET * 4), Ok(()));
    mem::scoped(|| {
        let room = mem::headroom();
        assert_eq!(mem::check(room), Ok(()));
        assert_eq!(mem::check(room + 1), Err(Error::OutOfMemory), "rounds up to the next 4");
        assert_eq!(mem::with_capacity::<u8>(mem::SOFT_LIMIT + 1).map(|_| ()), Err(Error::OutOfMemory));
        assert_eq!(mem::in_use(), 0, "a refused reservation allocates nothing");
        let v = mem::with_capacity::<u8>(mem::SOFT_LIMIT).unwrap();
        assert_eq!(mem::in_use(), mem::SOFT_LIMIT);
        assert!(!mem::low(), "exactly at the ceiling is not past it");
        assert_eq!(mem::check(1), Err(Error::OutOfMemory));
        let mut w: Vec<u8> = Vec::new();
        assert_eq!(mem::reserve(&mut w, 1), Err(Error::OutOfMemory));
        let mut s = String::new();
        assert_eq!(mem::reserve_str(&mut s, 1), Err(Error::OutOfMemory));
        drop(v);
        assert_eq!(mem::reserve(&mut w, 1), Ok(()));
        assert_eq!(mem::in_use(), 8);
    });
}

/// An allocator that wraps `System` and counts which methods `Metered` forwards to it.
struct Spy {
    allocs: AtomicUsize,
    zeroed: AtomicUsize,
    reallocs: AtomicUsize,
}

unsafe impl GlobalAlloc for Spy {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        self.allocs.fetch_add(1, Ordering::SeqCst);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        self.zeroed.fetch_add(1, Ordering::SeqCst);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        self.reallocs.fetch_add(1, Ordering::SeqCst);
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[test]
fn realloc_and_alloc_zeroed_forward_natively() {
    let _g = start();
    static SPY: mem::Metered<Spy> = mem::Metered::new(Spy {
        allocs: AtomicUsize::new(0),
        zeroed: AtomicUsize::new(0),
        reallocs: AtomicUsize::new(0),
    });
    let s = SPY.inner();
    let n = |a: &AtomicUsize| a.load(Ordering::SeqCst);
    let layout = Layout::from_size_align(64, 8).unwrap();
    unsafe {
        let p = mem::scoped(|| SPY.alloc_zeroed(layout));
        assert_eq!((n(&s.allocs), n(&s.zeroed), n(&s.reallocs)), (0, 1, 0));
        let q = mem::scoped(|| SPY.realloc(p, layout, 200));
        assert_eq!((n(&s.allocs), n(&s.zeroed), n(&s.reallocs)), (0, 1, 1));
        assert_eq!(mem::in_use(), 200);
        SPY.dealloc(q, Layout::from_size_align(200, 8).unwrap());
    }
    assert_eq!(mem::in_use(), 0);
}

#[test]
fn contention_across_the_ceiling_and_the_hysteresis_band() {
    let _g = start();
    // Four threads of ~63 KB each: together they cross the 216 KB ceiling, and as they free they
    // cross ceiling - HYSTERESIS again, over and over, never reaching HEAP_BUDGET.
    let over = mem::overshoots();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let threads: Vec<_> = (0..4usize)
        .map(|t| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                mem::scoped(|| {
                    for i in 0..300usize {
                        let a = bytes(63_000 + (t * 4));
                        let b = bytes(8 + i % 64);
                        barrier.wait(); // all four blocks are live together
                        let _ = mem::low();
                        barrier.wait();
                        drop(a);
                        drop(b);
                    }
                });
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert!(mem::peak() > mem::SOFT_LIMIT, "the threads did cross the ceiling");
    assert_eq!(mem::overshoots(), over);
    assert_eq!(mem::in_use(), 0);
    assert!(!mem::low(), "the flag agrees with an empty meter");
}

#[test]
fn counters_survive_concurrent_allocation() {
    let _g = start();
    let threads: Vec<_> = (0..4usize)
        .map(|t| {
            std::thread::spawn(move || {
                mem::scoped(|| {
                    for i in 0..2000usize {
                        let mut v: Vec<u8> = Vec::new();
                        v.extend(core::iter::repeat_n(t as u8, 1 + (i * 7 + t) % 300));
                        let w = vec![0u8; 64 + i % 17];
                        drop(v);
                        drop(w);
                    }
                });
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(mem::in_use(), 0, "every add was matched by its subtract");
    assert!(!mem::low());
    assert!(mem::peak() > 0);
}

/// MS9 ruling: the hosts' snapshot store is storage, not heap (§18.3). `uncounted` suspends the
/// scope; a block made inside it subtracts nothing when freed, also inside a scope later.
#[test]
fn uncounted_suspends_the_scope_and_the_store_is_not_heap() {
    use calc_core::{MemoryServices, Services};
    let _g = start();
    mem::scoped(|| {
        let v = mem::uncounted(|| {
            assert!(!mem::counted());
            bytes(4096)
        });
        assert!(mem::counted(), "the scope is back after `uncounted`");
        assert_eq!(mem::in_use(), 0);
        drop(v);
        assert_eq!(mem::in_use(), 0, "an uncounted block subtracts nothing");
        let mut svc = MemoryServices::default();
        svc.save_state(&[7u8; 32 * 1024]);
        svc.save_state(&[8u8; 32 * 1024]);
        assert_eq!(mem::in_use(), 0, "MemoryServices keeps its snapshot uncounted");
        drop(svc);
        assert_eq!(mem::in_use(), 0);
    });
}
