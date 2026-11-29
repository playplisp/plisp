//! The lock-free single-producer, single-consumer ring between a producer thread or core and the
//! engine's owner (firmware core 0 → core 1, the desktop UI → the cpal callback). Contract:
//! docs/CONTRACTS.md §19.3. Owner: T6 (lane A4).
//!
//! **Exactly one producer and one consumer.** The type does not enforce it: only one thread may
//! call `push`, and only one (other) thread may call `pop`.

#![allow(unsafe_code)] // §19.2 rule 4: the atomics live here.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};

/// A lock-free ring of `N` slots (a power of two).
///
/// **Exactly one producer and one consumer.** The type does not enforce it: only one thread may
/// call `push`, and only one (other) thread may call `pop`. Two producers or two consumers are a
/// data race.
pub struct Spsc<T: Copy, const N: usize> {
    slots: UnsafeCell<[MaybeUninit<T>; N]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: with one producer and one consumer (the module doc's rule), each slot has one owner at a
// time. The producer owns slots that is, every slot outside `[head, tail)`; the consumer
// owns the slots inside it. Ownership moves only through the Release store / Acquire load pairs on
// `tail` (producer to consumer) and `head` (consumer to producer), so no slot is ever read and
// written at once. `T: Send` because values cross threads.
unsafe impl<T: Copy + Send, const N: usize> Sync for Spsc<T, N> {}

impl<T: Copy, const N: usize> Default for Spsc<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> Spsc<T, N> {
    /// Evaluated when `new` is instantiated, so a bad `N` (0, 3, 6, ...) fails to compile.
    const CHECK_N: () = assert!(
        N.is_power_of_two(),
        "Spsc capacity N must be a power of two (and not 0)"
    );

    /// Usable in a `static`. `N` must be a power of two (not 0); anything else does not compile.
    pub const fn new() -> Self {
        let () = Self::CHECK_N;
        Spsc {
            slots: UnsafeCell::new([const { MaybeUninit::uninit() }; N]),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// Producer side only. `Err(v)` = full.
    pub fn push(&self, v: T) -> Result<(), T> {
        // Only the producer writes `tail`, so a relaxed read of our own index is exact.
        let tail = self.tail.load(Ordering::Relaxed);
        // Acquire pairs with the consumer's Release in `pop`: the slot it freed is free to reuse.
        let head = self.head.load(Ordering::Acquire);
        if tail.wrapping_sub(head) >= N {
            return Err(v);
        }
        // SAFETY: `tail - head < N`, so slot `tail % N` is not readable by the consumer (it holds
        // no live value) and only this producer writes it. The pointer stays inside the array.
        unsafe {
            let base = self.slots.get().cast::<MaybeUninit<T>>();
            base.add(tail & (N - 1)).write(MaybeUninit::new(v));
        }
        // Release publishes the slot write to the consumer's Acquire in `pop`.
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    /// Consumer side only.
    pub fn pop(&self) -> Option<T> {
        // Only the consumer writes `head`.
        let head = self.head.load(Ordering::Relaxed);
        // Acquire pairs with the producer's Release in `push`: the slot write is visible.
        let tail = self.tail.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        // SAFETY: `head != tail`, so slot `head % N` was written by the producer and published by
        // its Release store; the producer will not touch it again until we advance `head`.
        let v = unsafe {
            let base = self.slots.get().cast::<MaybeUninit<T>>();
            base.add(head & (N - 1)).read().assume_init()
        };
        // Release hands the slot back to the producer's Acquire in `push`.
        self.head.store(head.wrapping_add(1), Ordering::Release);
        Some(v)
    }

    /// The number of values queued. Exact from either side's own thread; from the other side it is
    /// a snapshot that may already be stale (never above `N`).
    pub fn len(&self) -> usize {
        // Head first: a later tail can only make the difference larger, never negative.
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Acquire);
        tail.wrapping_sub(head).min(N)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static RING: Spsc<u32, 4> = Spsc::new();

    #[test]
    fn usable_in_a_static() {
        assert!(RING.is_empty());
    }

    #[test]
    fn the_smallest_and_the_host_sizes_work() {
        let one: Spsc<u8, 1> = Spsc::new();
        assert_eq!(one.push(7), Ok(()));
        assert_eq!(one.push(8), Err(8));
        assert_eq!(one.pop(), Some(7));
        assert_eq!(one.push(9), Ok(()));
        let big: Spsc<u8, 64> = Spsc::new();
        for i in 0..64 {
            assert_eq!(big.push(i), Ok(()));
        }
        assert_eq!(big.push(0), Err(0));
        assert_eq!(big.len(), 64);
    }

    #[test]
    fn push_then_pop_in_order() {
        let q: Spsc<u32, 4> = Spsc::new();
        assert_eq!(q.push(1), Ok(()));
        assert_eq!(q.push(2), Ok(()));
        assert_eq!(q.len(), 2);
        assert_eq!(q.pop(), Some(1));
        assert_eq!(q.pop(), Some(2));
        assert_eq!(q.pop(), None);
    }

    #[test]
    fn a_full_ring_refuses_and_gives_the_value_back() {
        let q: Spsc<u32, 4> = Spsc::new();
        for i in 0..4 {
            assert_eq!(q.push(i), Ok(()));
        }
        assert_eq!(q.len(), 4);
        assert_eq!(q.push(99), Err(99));
        assert_eq!(q.pop(), Some(0));
        assert_eq!(q.push(99), Ok(()), "a popped slot is reusable");
        assert_eq!(
            [q.pop(), q.pop(), q.pop(), q.pop(), q.pop()],
            [Some(1), Some(2), Some(3), Some(99), None]
        );
    }

    #[test]
    fn indices_wrap_around_the_ring_many_times() {
        let q: Spsc<u64, 4> = Spsc::new();
        for i in 0..1_000u64 {
            assert_eq!(q.push(i), Ok(()));
            assert_eq!(q.push(i + 10_000), Ok(()));
            assert_eq!(q.pop(), Some(i));
            assert_eq!(q.pop(), Some(i + 10_000));
        }
        assert!(q.is_empty());
    }

    #[test]
    fn works_with_the_timed_command_the_hosts_use() {
        use crate::cmd::{Command, Timed};
        let q: Spsc<Timed, 64> = Spsc::new();
        let t = Timed::at(
            3,
            Command::Reg {
                addr: 0x12,
                value: 0xF0,
            },
        );
        assert_eq!(q.push(t), Ok(()));
        assert_eq!(q.pop(), Some(t));
    }

    #[test]
    fn one_producer_thread_and_one_consumer_thread_keep_order() {
        const COUNT: u32 = 200_000;
        let q: Spsc<u32, 8> = Spsc::new();
        std::thread::scope(|s| {
            s.spawn(|| {
                for i in 0..COUNT {
                    let mut v = i;
                    while let Err(back) = q.push(v) {
                        v = back;
                        std::thread::yield_now();
                    }
                }
            });
            let mut next = 0;
            while next < COUNT {
                match q.pop() {
                    Some(v) => {
                        assert_eq!(v, next);
                        next += 1;
                    }
                    None => std::thread::yield_now(),
                }
            }
        });
        assert!(q.is_empty());
    }
}
