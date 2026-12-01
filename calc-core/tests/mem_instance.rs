//! LIB1-T2 (CADR-0225 §3): a heap cap per instance. Each instance is charged for what it allocates while it is
//! current, a free credits the instance that allocated the block whichever is current then, the cap stops an
//! evaluation with `OutOfMemory` and the instance stays usable, and with no instance current the meter works as
//! before.
//!
//! The test binary installs `Metered<System>`, as a std host does. Every test holds `LOCK`: the process meter's
//! ceiling is shared, and tests that evaluate at the same time could cross it together.
use calc_core::mem::{self, Instance, MAX_INSTANCES, Metered};
use calc_core::{Env, Error, rep};
use std::alloc::System;
use std::sync::Mutex;

#[global_allocator]
static GLOBAL: Metered<System> = Metered::new(System);

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A counted allocation of about `n` bytes, kept until the returned vector drops.
fn hold(n: usize) -> Vec<u8> {
    let mut v = Vec::new();
    mem::reserve_exact(&mut v, n).expect("reserve");
    v.resize(n, 1);
    v
}

#[test]
fn the_meter_says_it_is_installed() {
    let _g = lock();
    let _ = hold(8);
    assert!(mem::installed());
}

#[test]
fn two_instances_on_one_thread_are_charged_separately() {
    let _g = lock();
    let a = Instance::new(usize::MAX).unwrap();
    let b = Instance::new(usize::MAX).unwrap();
    let va = {
        let _e = a.enter();
        hold(10_000)
    };
    let vb = {
        let _e = b.enter();
        hold(3_000)
    };
    assert!((10_000..10_100).contains(&a.in_use()), "{}", a.in_use());
    assert!((3_000..3_100).contains(&b.in_use()), "{}", b.in_use());
    drop(va);
    drop(vb);
    assert_eq!((a.in_use(), b.in_use()), (0, 0));
    assert!(a.peak() >= 10_000);
}

#[test]
fn a_free_credits_the_instance_that_allocated_the_block() {
    let _g = lock();
    let a = Instance::new(usize::MAX).unwrap();
    let b = Instance::new(usize::MAX).unwrap();
    let v = {
        let _e = a.enter();
        hold(5_000)
    };
    let held_by_b = {
        let _e = b.enter();
        let mine = hold(700);
        drop(v); // A's block, freed while B is current
        mine
    };
    assert_eq!(a.in_use(), 0);
    assert!((700..800).contains(&b.in_use()), "{}", b.in_use());
    drop(held_by_b); // freed with no instance current
    assert_eq!(b.in_use(), 0);
}

#[test]
fn guards_nest_and_restore_the_instance_before() {
    let _g = lock();
    let a = Instance::new(usize::MAX).unwrap();
    let b = Instance::new(usize::MAX).unwrap();
    let _ea = a.enter();
    let inner = {
        let _eb = b.enter();
        hold(1_000)
    };
    let outer = hold(2_000); // A is current again
    assert!((1_000..1_100).contains(&b.in_use()));
    assert!((2_000..2_100).contains(&a.in_use()));
    drop((inner, outer));
}

#[test]
fn the_cap_stops_an_evaluation_and_the_instance_stays_usable() {
    let _g = lock();
    let inst = Instance::new(64 * 1024).unwrap();
    let env = {
        let _e = inst.enter();
        Env::with_prelude()
    };
    let at_rest = inst.in_use();
    assert!(at_rest < 64 * 1024, "an instance at rest: {at_rest} bytes");
    {
        let _e = inst.enter();
        assert_eq!(rep("(+ 1 2)", &env).as_deref(), Ok("3"));
        // About 400 KB of vector: far past the 64 KB cap, so the cap stops it before the process meter would.
        let err = rep("(count (vec (range 50000)))", &env).unwrap_err();
        assert_eq!(err, Error::OutOfMemory);
        // Usable afterwards: the stopped form's values are gone.
        assert_eq!(rep("(reduce + (range 100))", &env).as_deref(), Ok("4950"));
    }
    assert!(
        inst.in_use() <= at_rest + 4 * 1024,
        "{} vs {at_rest}",
        inst.in_use()
    );
    assert!(inst.peak() > at_rest);
}

#[test]
fn check_and_reserve_refuse_past_the_cap() {
    let _g = lock();
    let inst = Instance::new(4_096).unwrap();
    let _e = inst.enter();
    assert!(mem::check(1_000).is_ok());
    assert_eq!(mem::check(5_000), Err(Error::OutOfMemory));
    let mut v: Vec<u8> = Vec::new();
    assert_eq!(mem::reserve_exact(&mut v, 8_000), Err(Error::OutOfMemory));
    assert!(mem::reserve_exact(&mut v, 2_000).is_ok());
    assert!(!mem::low());
    inst.set_cap(1_000); // now over its cap
    assert!(mem::low());
    assert_eq!(mem::check(8), Err(Error::OutOfMemory));
    drop(v);
    assert!(!mem::low());
    assert_eq!(inst.cap(), 1_000);
}

#[test]
fn with_no_instance_current_nothing_is_charged_to_an_instance() {
    let _g = lock();
    let a = Instance::new(16).unwrap(); // a tiny cap that must not matter
    let v = {
        let _s = mem::Scope::enter();
        hold(50_000)
    };
    assert_eq!(a.in_use(), 0);
    assert!(mem::check(1_000).is_ok());
    assert!(!mem::low());
    drop(v);
}

#[test]
fn a_dropped_instance_frees_its_slot_and_its_old_blocks_credit_nobody() {
    let _g = lock();
    let a = Instance::new(usize::MAX).unwrap();
    let v = {
        let _e = a.enter();
        hold(3_000)
    };
    drop(a);
    // A new instance may take the same slot; the old block's free must not touch it.
    let b = Instance::new(usize::MAX).unwrap();
    let w = {
        let _e = b.enter();
        hold(100)
    };
    drop(v);
    assert!((100..200).contains(&b.in_use()), "{}", b.in_use());
    drop(w);
    assert_eq!(b.in_use(), 0);
}

#[test]
fn there_is_a_limit_on_instances() {
    let _g = lock();
    let mut all = Vec::new();
    loop {
        match Instance::new(usize::MAX) {
            Ok(i) => all.push(i),
            Err(e) => {
                assert_eq!(e, Error::OutOfMemory);
                break;
            }
        }
    }
    assert!(all.len() <= MAX_INSTANCES && !all.is_empty());
    all.pop();
    assert!(
        Instance::new(usize::MAX).is_ok(),
        "a freed slot is free again"
    );
}

#[test]
fn an_instance_guard_is_not_send() {
    // A compile-time property: `Entered` holds a `Scope`, which is not `Send`. This test only names the type.
    fn _not_send<'a>(e: mem::Entered<'a>) -> mem::Entered<'a> {
        e
    }
}
