//! Which p'lisp function runs now, for a sampling profiler (feature `profile`). A firmware reads
//! [`current`] from a timer interrupt; [`names`] turns the numbers into names afterwards. Never in
//! a release: each call of a p'lisp function pays for the lookup.
//!
//! A function is known by where its parsed arities live, so every closure made from one `fn` form
//! counts as one. An unnamed `fn` is named after the function that first called it: `draw/fn`.
use crate::value::Closure;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use portable_atomic::{AtomicU8, AtomicU16, AtomicUsize, Ordering::Relaxed};

const SLOTS: usize = 512;
const NAMES: usize = 6000;
static KEYS: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];
static IDS: [AtomicU8; SLOTS] = [const { AtomicU8::new(0) }; SLOTS];
/// The names, each ended by a newline; the first is number 1.
static TEXT: [AtomicU8; NAMES] = [const { AtomicU8::new(0) }; NAMES];
static TEXT_LEN: AtomicU16 = AtomicU16::new(0);
static COUNT: AtomicU8 = AtomicU8::new(0);
static CURRENT: AtomicU8 = AtomicU8::new(0);
/// The number of a function when the table is full.
pub const FULL: u8 = 255;

/// The number of the p'lisp function that runs, 0 for none.
#[inline(always)]
pub fn current() -> u8 {
    CURRENT.load(Relaxed)
}

/// Forgets every function. Call it with no p'lisp function running.
pub fn clear() {
    KEYS.iter().for_each(|k| k.store(0, Relaxed));
    TEXT_LEN.store(0, Relaxed);
    COUNT.store(0, Relaxed);
    CURRENT.store(0, Relaxed);
}

/// The names of the functions seen since [`clear`], number 1 first.
pub fn names() -> Vec<String> {
    let bytes: Vec<u8> = TEXT[..usize::from(TEXT_LEN.load(Relaxed))].iter().map(|b| b.load(Relaxed)).collect();
    String::from_utf8_lossy(&bytes).lines().map(ToString::to_string).collect()
}

/// Until it drops, the closure is the current function.
pub(crate) struct Running(u8);

impl Drop for Running {
    #[inline(always)]
    fn drop(&mut self) {
        CURRENT.store(self.0, Relaxed);
    }
}

#[inline(always)]
pub(crate) fn enter(c: &Closure) -> Running {
    let was = CURRENT.load(Relaxed);
    let key = c.arities.as_ptr() as usize;
    let mut at = (key >> 3) % SLOTS;
    let id = loop {
        match KEYS[at].load(Relaxed) {
            k if k == key => break IDS[at].load(Relaxed),
            0 => break add(c, at, key, was),
            _ => at = (at + 1) % SLOTS,
        }
    };
    CURRENT.store(id, Relaxed);
    Running(was)
}

#[cold]
#[inline(never)]
fn add(c: &Closure, at: usize, key: usize, caller: u8) -> u8 {
    let n = COUNT.load(Relaxed);
    let name = match (&c.label, &c.name) {
        (Some(l), _) | (None, Some(l)) => l.to_string(),
        _ => {
            let by = names().into_iter().nth(usize::from(caller).wrapping_sub(1));
            format!("{}/fn", by.as_deref().unwrap_or("?"))
        }
    };
    let from = usize::from(TEXT_LEN.load(Relaxed));
    if n >= FULL - 1 || from + name.len() + 1 > NAMES {
        return FULL;
    }
    for (slot, b) in TEXT[from..].iter().zip(name.bytes().chain([b'\n'])) {
        slot.store(b, Relaxed);
    }
    TEXT_LEN.store((from + name.len() + 1) as u16, Relaxed);
    COUNT.store(n + 1, Relaxed);
    KEYS[at].store(key, Relaxed);
    IDS[at].store(n + 1, Relaxed);
    n + 1
}
