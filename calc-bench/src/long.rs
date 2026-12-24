//! The long-game memory measurement (PLI-18, PLI-25, TB-05; `docs/design/gc-memo.md` §4 R1 to R5).
//!
//! Build: `cargo build -p calc-bench --release --target wasm32-unknown-unknown --features shadow`
//! (driven by `tools/bench/long-game.mjs`). wasm32 gives 32-bit pointers, as on the RP2350.
//!
//! **Why a shadow.** On a std host the meter puts a 16-byte header in front of every block, so the
//! real allocator cannot be read from the host heap. `Probe` is the inner allocator under the
//! meter: it gives the program real memory from `System`, and mirrors every *counted* block (the
//! blocks the device would hold on its heap) into four header-free allocators, by the exact calls
//! the firmware's `Metered` makes (`alloc`, `dealloc`, and `realloc` as alloc + free). Their free
//! bytes, largest free block and failures are then the device allocators' own numbers:
//!
//! | shadow | what it is |
//! |---|---|
//! | `llff256` | `LlffHeap`, a 256 KB pool: the shipping firmware (`HEAP_SIZE = HEAP_BUDGET`) |
//! | `tlsf296` | `TlsfHeap`, `HEAP_BUDGET + 40 KB`: the `demo-reel` build |
//! | `llff1m`, `tlsf1m` | the same allocators with a 1 MB pool, so a run never fails and `pool - min free` is what the run needs |
//!
//! Single-threaded (wasm). Nothing here allocates while it measures: tables and pools are statics.
use crate::{GAMES, app_error, source};
use calc_core::MemoryServices;
use calc_core::app::App;
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::mem;
use embedded_alloc::{LlffHeap, TlsfHeap};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{RefCell, UnsafeCell};
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, Ordering};

/// Off: `Probe` only forwards to `System`, so frame instruction counts carry no shadow-heap work.
/// Set before `long_start` (`long_shadow`); memory runs leave it on, timing runs turn it off.
static SHADOW: AtomicBool = AtomicBool::new(true);

/// Turn the shadow heaps on (1) or off (0). Call before `long_start`.
#[unsafe(no_mangle)]
pub extern "C" fn long_shadow(on: u32) {
    SHADOW.store(on != 0, Ordering::Relaxed);
}

const NS: usize = 4;
const NAMES: [&str; NS] = ["llff256", "tlsf296", "llff1m", "tlsf1m"];
const POOLS: [usize; NS] = [mem::HEAP_BUDGET, mem::HEAP_BUDGET + 40 * 1024, 1 << 20, 1 << 20];
const TABLE: usize = 1 << 16;
const HDR_MIN: usize = 16;

enum H {
    L(LlffHeap),
    T(TlsfHeap),
}

impl H {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe {
            match self {
                H::L(h) => h.alloc(l),
                H::T(h) => h.alloc(l),
            }
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe {
            match self {
                H::L(h) => h.dealloc(p, l),
                H::T(h) => h.dealloc(p, l),
            }
        }
    }
    fn free(&self) -> usize {
        match self {
            H::L(h) => h.free(),
            H::T(h) => h.free(),
        }
    }
    unsafe fn init(&self, at: usize, n: usize) {
        unsafe {
            match self {
                H::L(h) => h.init(at, n),
                H::T(h) => h.init(at, n),
            }
        }
    }
}

#[repr(C, align(32))]
struct Pool(UnsafeCell<[u8; 1 << 20]>);
// SAFETY: wasm is single-threaded; the pools are only handed to the shadow heaps.
unsafe impl Sync for Pool {}
static POOL: [Pool; NS] = [
    Pool(UnsafeCell::new([0; 1 << 20])),
    Pool(UnsafeCell::new([0; 1 << 20])),
    Pool(UnsafeCell::new([0; 1 << 20])),
    Pool(UnsafeCell::new([0; 1 << 20])),
];

#[derive(Clone, Copy)]
struct Entry {
    key: usize,
    sh: [usize; NS],
    /// The size each shadow block was allocated with (a failed realloc keeps the old block).
    sz: [usize; NS],
}
const EMPTY: usize = 0;
const GONE: usize = usize::MAX;

struct State {
    ready: bool,
    heaps: [H; NS],
    table: [Entry; TABLE],
    fails: [usize; NS],
    min_free: [usize; NS],
    hw: usize,
    /// Live shadowed blocks, and the most there were at once.
    live: usize,
    live_max: usize,
    allocs: u64,
}

struct Cell(UnsafeCell<State>);
// SAFETY: single-threaded.
unsafe impl Sync for Cell {}

static ST: Cell = Cell(UnsafeCell::new(State {
    ready: false,
    heaps: [H::L(LlffHeap::empty()), H::T(TlsfHeap::empty()), H::L(LlffHeap::empty()), H::T(TlsfHeap::empty())],
    table: [Entry { key: EMPTY, sh: [0; NS], sz: [0; NS] }; TABLE],
    fails: [0; NS],
    min_free: [usize::MAX; NS],
    hw: 0,
    live: 0,
    live_max: 0,
    allocs: 0,
}));

#[allow(clippy::mut_from_ref)]
fn st() -> &'static mut State {
    // SAFETY: single-threaded; no reference outlives one allocator call.
    unsafe { &mut *ST.0.get() }
}

fn hash(k: usize) -> usize {
    (k >> 3).wrapping_mul(0x9E37_79B1) & (TABLE - 1)
}

impl State {
    fn init(&mut self) {
        for i in 0..NS {
            // SAFETY: each pool is aligned, lives forever and is used by one heap only.
            unsafe { self.heaps[i].init(POOL[i].0.get() as usize, POOLS[i]) };
            self.min_free[i] = self.heaps[i].free();
        }
        self.ready = true;
    }
    fn find(&self, k: usize) -> Option<usize> {
        let mut i = hash(k);
        loop {
            match self.table[i].key {
                EMPTY => return None,
                x if x == k => return Some(i),
                _ => i = (i + 1) & (TABLE - 1),
            }
        }
    }
    fn put(&mut self, e: Entry) {
        let mut i = hash(e.key);
        loop {
            let k = self.table[i].key;
            if k == EMPTY || k == GONE {
                self.table[i] = e;
                return;
            }
            i = (i + 1) & (TABLE - 1);
        }
    }
    fn sample_free(&mut self) {
        for i in 0..NS {
            let f = self.heaps[i].free();
            if f < self.min_free[i] {
                self.min_free[i] = f;
            }
        }
    }
    /// After an allocation: when the meter's live bytes reach a new high-water mark, read every
    /// shadow's free bytes, so the peak between two frame samples is not missed.
    fn watch(&mut self) {
        let u = mem::in_use();
        if u > self.hw + 256 {
            self.hw = u;
            self.sample_free();
        }
    }
    fn shadow_alloc(&mut self, size: usize, align: usize) -> Option<Entry> {
        let l = Layout::from_size_align(size.max(1), align).ok()?;
        let mut e = Entry { key: 0, sh: [0; NS], sz: [0; NS] };
        for i in 0..NS {
            // SAFETY: `l` is valid; the heap was initialised.
            let p = unsafe { self.heaps[i].alloc(l) };
            if p.is_null() {
                self.fails[i] += 1;
            } else {
                e.sh[i] = p as usize;
                e.sz[i] = l.size();
            }
        }
        Some(e)
    }
}

/// The inner allocator under `Metered` (see the module doc).
pub struct Probe;

impl Probe {
    pub const fn new() -> Probe {
        Probe
    }
}

fn hdr(align: usize) -> usize {
    align.max(HDR_MIN)
}

unsafe impl GlobalAlloc for Probe {
    unsafe fn alloc(&self, outer: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(outer) };
        if p.is_null() || !SHADOW.load(Ordering::Relaxed) || !mem::counted() {
            return p;
        }
        let s = st();
        if !s.ready {
            s.init();
        }
        let h = hdr(outer.align());
        if let Some(mut e) = s.shadow_alloc(outer.size() - h, outer.align()) {
            e.key = p as usize;
            s.put(e);
            s.live += 1;
            s.live_max = s.live_max.max(s.live);
            s.allocs += 1;
            s.watch();
        }
        p
    }

    unsafe fn alloc_zeroed(&self, outer: Layout) -> *mut u8 {
        let p = unsafe { self.alloc(outer) };
        if !p.is_null() {
            unsafe { core::ptr::write_bytes(p, 0, outer.size()) };
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, outer: Layout) {
        let s = st();
        if s.ready
            && let Some(i) = s.find(p as usize)
        {
            let e = s.table[i];
            s.table[i].key = GONE;
            s.live -= 1;
            for k in 0..NS {
                if e.sh[k] != 0 {
                    let l = Layout::from_size_align(e.sz[k], outer.align()).unwrap();
                    // SAFETY: allocated by this heap with this layout (a realloc re-records it).
                    unsafe { s.heaps[k].dealloc(e.sh[k] as *mut u8, l) };
                }
            }
        }
        unsafe { System.dealloc(p, outer) }
    }

    unsafe fn realloc(&self, p: *mut u8, outer: Layout, new_size: usize) -> *mut u8 {
        let nb = unsafe { System.realloc(p, outer, new_size) };
        if nb.is_null() {
            return nb;
        }
        let s = st();
        let old = if s.ready { s.find(p as usize) } else { None };
        let Some(i) = old else {
            // Not shadowed (made outside a scope). A block that becomes counted is not followed.
            return nb;
        };
        let e = s.table[i];
        s.table[i].key = GONE;
        s.live -= 1;
        let h = hdr(outer.align());
        // The firmware's `Metered` has no `realloc`: the default is alloc new, copy, free old.
        let new_l = Layout::from_size_align(new_size.saturating_sub(h).max(1), outer.align()).unwrap();
        let mut ne = Entry { key: nb as usize, sh: [0; NS], sz: [0; NS] };
        for k in 0..NS {
            let q = unsafe { s.heaps[k].alloc(new_l) };
            if q.is_null() {
                // The device's realloc would return null and keep the old block. Count it, and keep
                // the old block as this entry's shadow (its size is then a little off).
                s.fails[k] += 1;
                ne.sh[k] = e.sh[k];
                ne.sz[k] = e.sz[k];
            } else {
                // Old and new blocks coexist here on the device: read the free bytes before the free.
                let f = s.heaps[k].free();
                if f < s.min_free[k] {
                    s.min_free[k] = f;
                }
                if e.sh[k] != 0 {
                    let old_l = Layout::from_size_align(e.sz[k], outer.align()).unwrap();
                    unsafe { s.heaps[k].dealloc(e.sh[k] as *mut u8, old_l) };
                }
                ne.sh[k] = q as usize;
                ne.sz[k] = new_l.size();
            }
        }
        s.put(ne);
        s.live += 1;
        s.watch();
        nb
    }
}

// ---- the driver ------------------------------------------------------------------------------

struct Buf {
    b: [u8; 2048],
    n: usize,
}
impl Write for Buf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let by = s.as_bytes();
        if self.n + by.len() > self.b.len() {
            return Err(std::fmt::Error);
        }
        self.b[self.n..self.n + by.len()].copy_from_slice(by);
        self.n += by.len();
        Ok(())
    }
}
struct OutCell(UnsafeCell<Buf>);
// SAFETY: single-threaded.
unsafe impl Sync for OutCell {}
static OUT: OutCell = OutCell(UnsafeCell::new(Buf { b: [0; 2048], n: 0 }));

thread_local! {
    static RUN: RefCell<Option<(ClojureApp, MemoryServices)>> = const { RefCell::new(None) };
}

/// Where `long_sample` wrote its JSON.
#[unsafe(no_mangle)]
pub extern "C" fn long_out() -> *const u8 {
    // SAFETY: single-threaded.
    unsafe { (*OUT.0.get()).b.as_ptr() }
}

/// Load game `i` on a `w` x `h` screen and turn its demo on. 0 = playing, 1 = failed or no demo.
#[unsafe(no_mangle)]
pub extern "C" fn long_start(i: u32, w: u32, h: u32) -> u32 {
    let Some(g) = GAMES.get(i as usize) else {
        return 1;
    };
    let base = source(g);
    let src: &'static AppSource = Box::leak(Box::new(AppSource { screen: (w as i32, h as i32), ..base.clone() }));
    let mut svc = MemoryServices::default();
    let app = mem::scoped(|| {
        mem::reset_peak();
        let mut app = ClojureApp::new(src);
        app.on_resume(&mut svc);
        app
    });
    let mut app = app;
    if app_error(&app).is_some() {
        return 1;
    }
    let on = mem::scoped(|| app.set_demo(true, &mut svc));
    RUN.with(|r| *r.borrow_mut() = Some((app, svc)));
    u32::from(!on)
}

struct InCell(UnsafeCell<[u8; 4096]>);
// SAFETY: single-threaded.
unsafe impl Sync for InCell {}
static INBUF: InCell = InCell(UnsafeCell::new([0; 4096]));

/// A 4 KB buffer the host writes source text into, for `long_eval`.
#[unsafe(no_mangle)]
pub extern "C" fn long_inbuf() -> *mut u8 {
    INBUF.0.get() as *mut u8
}

/// Evaluate the `len` bytes of text in `long_inbuf` inside the running app (a live edit). 0 = ok.
/// For the full-board Snake run: it redefines `new-game` so every game starts with a long snake.
#[unsafe(no_mangle)]
pub extern "C" fn long_eval(len: u32) -> u32 {
    // SAFETY: single-threaded; the host wrote `len` bytes.
    let text = unsafe {
        let b = core::slice::from_raw_parts(INBUF.0.get() as *const u8, (len as usize).min(4096));
        std::str::from_utf8(b).unwrap_or("").to_string()
    };
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let Some((app, svc)) = r.as_mut() else {
            return 1;
        };
        match mem::scoped(|| app.live_eval(&text, svc)) {
            Ok(()) => 0,
            Err(_) => 2,
        }
    })
}

/// One 50 ms frame of the demo. Returns the meter's live bytes after it.
#[unsafe(no_mangle)]
pub extern "C" fn long_frame() -> u32 {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let Some((app, svc)) = r.as_mut() else {
            return 0;
        };
        mem::scoped(|| {
            svc.tick(50);
            app.tick(svc);
        });
        mem::in_use() as u32
    })
}

/// The game's phase, for tagging frames: 0 ready, 1 playing, 2 dead, 3 anything else (paused, error).
/// Allocates a little outside any scope; call it after the frame, not inside a timed window.
#[unsafe(no_mangle)]
pub extern "C" fn long_phase() -> u32 {
    RUN.with(|r| {
        let r = r.borrow();
        let state = r
            .as_ref()
            .and_then(|(a, _)| a.model())
            .and_then(|m| ClojureApp::get(m, "state"))
            .map(|v| format!("{v:?}"))
            .unwrap_or_default();
        match state.as_str() {
            s if s.contains("ready") => 0,
            s if s.contains("playing") => 1,
            s if s.contains("dead") => 2,
            _ => 3,
        }
    })
}

/// Read the shadows and the game; write one JSON object at `long_out`; return its length.
#[unsafe(no_mangle)]
pub extern "C" fn long_sample() -> u32 {
    let s = st();
    if !s.ready {
        s.init();
    }
    s.sample_free();
    // SAFETY: single-threaded; no other reference to OUT.
    let o = unsafe { &mut *OUT.0.get() };
    o.n = 0;
    let (state, score, err) = RUN.with(|r| {
        let r = r.borrow();
        let err = r.as_ref().and_then(|(a, _)| app_error(a)).unwrap_or_default();
        let m = r.as_ref().and_then(|(a, _)| a.model());
        let state = m
            .and_then(|m| ClojureApp::get(m, "state"))
            .map(|v| format!("{v:?}"))
            .unwrap_or_default();
        let score = m
            .and_then(|m| ClojureApp::get(m, "score"))
            .map(|v| format!("{v:?}"))
            .unwrap_or_default();
        (state, score, err)
    });
    let _ = write!(
        o,
        "{{\"in_use\":{},\"peak\":{},\"state\":\"{}\",\"score\":\"{}\",\"error\":\"{}\",\"live_blocks\":{},\"live_blocks_max\":{},\"allocs\":{},\"shadows\":[",
        mem::in_use(),
        mem::peak(),
        state.replace('"', "'"),
        score.replace('"', "'"),
        err.replace('"', "'").replace(char::is_control, " "),
        s.live,
        s.live_max,
        s.allocs
    );
    for i in 0..NS {
        let free = s.heaps[i].free();
        let largest = largest_free(&s.heaps[i], free);
        let _ = write!(
            o,
            "{}{{\"name\":\"{}\",\"pool\":{},\"free\":{},\"largest\":{},\"min_free\":{},\"fails\":{}}}",
            if i == 0 { "" } else { "," },
            NAMES[i],
            POOLS[i],
            free,
            largest,
            s.min_free[i],
            s.fails[i]
        );
    }
    let _ = write!(o, "]}}");
    o.n as u32
}

/// The largest block the heap can give now, to 4 bytes (the `frag_probe` of calc-qemu, CONTRACTS
/// §18.7): a binary search of allocations that are freed again at once.
fn largest_free(h: &H, free: usize) -> usize {
    let try_fit = |n: usize| {
        let Ok(l) = Layout::from_size_align(n.max(4), 4) else {
            return false;
        };
        // SAFETY: freed at once with the same layout.
        let p = unsafe { h.alloc(l) };
        if !p.is_null() {
            unsafe { h.dealloc(p, l) };
        }
        !p.is_null()
    };
    let top = free & !3;
    if try_fit(top) {
        return top;
    }
    let (mut lo, mut hi) = (0usize, top);
    while hi - lo > 4 {
        let mid = (lo + (hi - lo) / 2) & !3;
        if mid == lo {
            break;
        }
        if try_fit(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}
