//! STORE-1: the littlefs2-backed `Store` (`lstore.rs`) through the harness: one kept mount, the
//! content check, the `Store` ops. This is the CADR-0054 judgement that CADR-0040 decision 4
//! waits for. Built only with `--features store1-littlefs`.

use super::flash::{Profile, TearFlash};
use super::rng::Rng;
use super::runner::{run, verdict_rates, Subject, Verdict};
use super::subjects::{store_next, store_op, StoreOp, StoreState};
use super::{show, SEEDS, STEPS};
use crate::lstore::{LfsStore, Record, BLOCK, FORMAT_EXTENT};
use crate::store::decode;
use littlefs2::consts::{U4, U256};
use littlefs2::driver::Storage;
use littlefs2::fs::Filesystem;
use littlefs2::io::{Error, Result};

/// Not the device's 256: the harness copies the part at each step. The store's rules do not depend on
/// it, and the rates of `BASELINE`'s verdicts were measured on it.
const BLOCKS: usize = 48;

/// The journal `Store` that CADR-0054 compares with, measured before it was deleted (2026-11-24,
/// `Risk2`, `STEPS` steps, the runner and flash model of `ab760650`): Flip, Rollback, Corrupt and the total, per 100 cuts. A change to
/// the flash model or the runner makes them stale: measure the journal again at that commit.
pub const BASELINE: [(std::ops::Range<u64>, [f64; 4]); 7] = [
    (0..48, [24.68, 9.35, 1.00, 35.02]),
    (48..96, [20.65, 6.95, 1.12, 28.73]),
    (96..144, [26.11, 8.63, 0.97, 35.71]),
    (144..192, [23.23, 6.44, 0.84, 30.52]),
    (192..288, [22.13, 4.94, 0.78, 27.84]),
    (288..384, [19.56, 5.65, 0.56, 25.77]),
    (384..480, [20.95, 6.28, 1.16, 28.39]),
];

/// The store's flash handle. The store keeps it mounted, and the runner needs the same flash to
/// arm cuts between calls, so it is a pointer to a box that `LfsStoreSubject` owns. Neither side
/// holds a reference across a call of the other.
pub struct SharedFlash<const N: usize>(*mut TearFlash);

impl<const N: usize> SharedFlash<N> {
    pub fn new(flash: *mut TearFlash) -> Self {
        SharedFlash(flash)
    }
}

impl<const N: usize> Storage for SharedFlash<N> {
    const READ_SIZE: usize = 16;
    const WRITE_SIZE: usize = 16;
    const BLOCK_SIZE: usize = BLOCK;
    const BLOCK_COUNT: usize = N;
    const BLOCK_CYCLES: isize = 500;
    type CACHE_SIZE = U256;
    type LOOKAHEAD_SIZE = U4;

    fn read(&mut self, off: usize, buf: &mut [u8]) -> Result<usize> {
        // SAFETY: the subject's box outlives the store; one thread, no overlapping borrow.
        let f = unsafe { &mut *self.0 };
        f.read(off, buf).map_err(|_| Error::IO)?;
        Ok(buf.len())
    }
    fn write(&mut self, off: usize, data: &[u8]) -> Result<usize> {
        // SAFETY: as in `read`.
        let f = unsafe { &mut *self.0 };
        f.program(off, data).map_err(|_| Error::IO)?;
        Ok(data.len())
    }
    fn erase(&mut self, off: usize, len: usize) -> Result<usize> {
        // SAFETY: as in `read`.
        let f = unsafe { &mut *self.0 };
        f.erase(off, off + len).map_err(|_| Error::IO)?;
        Ok(len)
    }
}

pub struct LfsStoreSubject<const RT: bool> {
    store: Option<LfsStore<SharedFlash<BLOCKS>, RT>>,
    flash: *mut TearFlash,
    failed: bool,
}

impl<const RT: bool> Drop for LfsStoreSubject<RT> {
    fn drop(&mut self) {
        self.store = None;
        if !self.flash.is_null() {
            // SAFETY: from `Box::into_raw` in `mount`; the store that used it is gone.
            drop(unsafe { Box::from_raw(self.flash) });
        }
    }
}

impl<const RT: bool> Subject for LfsStoreSubject<RT> {
    type Op = StoreOp;
    type State = StoreState;
    const NAME: &'static str = if RT { "littlefs2 Store + read-twice" } else { "littlefs2 Store" };
    const FLASH_BYTES: usize = BLOCKS * BLOCK;
    const ERASE_BYTES: usize = BLOCK;

    fn initial() -> Self::State {
        (None, Vec::new())
    }
    fn gen_op(rng: &mut Rng, step: usize) -> StoreOp {
        store_op(rng, step)
    }
    fn next_state(prev: &Self::State, op: &StoreOp) -> Self::State {
        store_next(prev, op)
    }
    fn mount(mut flash: TearFlash) -> Self {
        flash.events.mounts += 1;
        let flash = Box::into_raw(Box::new(flash));
        let store: LfsStore<SharedFlash<BLOCKS>, RT> = LfsStore::open(SharedFlash(flash), false);
        // SAFETY: the box is ours, and `open` has returned.
        unsafe { &mut *flash }.events.repairs += store.repairs as u64;
        LfsStoreSubject { store: Some(store), flash, failed: false }
    }
    fn apply(&mut self, op: &StoreOp) -> bool {
        let s = self.store.as_mut().unwrap();
        let before = s.repairs;
        let ok = match op {
            StoreOp::State(b) => s.save_state(b).is_ok(),
            StoreOp::Pref(n) => s.pref_set("k", *n).is_ok(),
        };
        let repairs = (s.repairs - before) as u64;
        self.flash().events.repairs += repairs;
        ok
    }
    fn observe(&mut self) -> Self::State {
        let s = self.store.as_mut().unwrap();
        let before = s.repairs;
        let rec = s.load_record();
        let repairs = (s.repairs - before) as u64;
        self.flash().events.repairs += repairs;
        let st = match &rec {
            Record::Absent => Some((None, Vec::new())),
            Record::Good(p) => decode(p).map(|(p, s)| (p.get("k").copied(), s.to_vec())),
            Record::Failed => None,
        };
        self.failed = st.is_none();
        st.unwrap_or_default()
    }
    fn observe_failed(&mut self) -> bool {
        self.failed
    }
    fn flash(&mut self) -> &mut TearFlash {
        // SAFETY: the box is ours, and the store uses it only inside its own calls.
        unsafe { &mut *self.flash }
    }
    fn unmount(mut self) -> TearFlash {
        self.store = None;
        let f = std::mem::replace(&mut self.flash, std::ptr::null_mut());
        // SAFETY: as in `Drop`, which now sees null.
        *unsafe { Box::from_raw(f) }
    }
}

/// `Clean` and `Risk2NoLate` must give no failure, and `Clean` no repair.
fn check_quiet<const RT: bool>() {
    for p in [Profile::Clean, Profile::Risk2NoLate] {
        let r = run::<LfsStoreSubject<RT>>(p, SEEDS, STEPS);
        show(&r);
        assert!(r.cuts > 500, "{r}");
        assert_eq!((r.total_failures(), r.twin_misses), (0, 0), "{r}");
        if p == Profile::Clean {
            assert_eq!(r.events.repairs, 0, "{r}");
        }
    }
}

/// The CADR-0054 verdict against the journal `Store`, on `seeds`.
fn judge<const RT: bool>(seeds: std::ops::Range<u64>) -> Verdict {
    let rates = BASELINE.iter().find(|b| b.0 == seeds).expect("a measured seed set").1;
    let r = run::<LfsStoreSubject<RT>>(Profile::Risk2, seeds.clone(), STEPS);
    show(&r);
    assert_eq!(r.twin_misses, 0, "{r}");
    assert_eq!(r.events.half_programs, 0, "{r}");
    let v = verdict_rates(&r, "journal Store", rates);
    println!("STORE-1 seeds {seeds:?} repairs {}: {v}", r.events.repairs);
    v
}

#[test]
fn lfs_store_survives_every_cut_that_is_not_late() {
    check_quiet::<false>();
}

#[test]
fn lfs_store_read_twice_survives_every_cut_that_is_not_late() {
    check_quiet::<true>();
}

/// CADR-0054 passes with and without read-twice. Measured 2026-11-24; the figures of every seed
/// set are in `store-1-memo.md` §14.
fn check_pass<const RT: bool>(seeds: std::ops::Range<u64>, max_total: f64) {
    let v = judge::<RT>(seeds);
    assert!(v.pass && v.stuck_count == 0, "{v}");
    assert!(v.total.candidate < max_total, "{v}");
}

#[test]
fn lfs_store_passes_cadr0054() {
    check_pass::<false>(SEEDS, 6.0);
}

#[test]
fn lfs_store_read_twice_passes_cadr0054() {
    check_pass::<true>(SEEDS, 2.5);
}

/// One seed set is not enough: a one-copy version of this store passed on `SEEDS` and, on seeds
/// 288..384, reached a part that refused every later save (`store-1-memo.md` §14).
#[test]
#[ignore = "about 20 min in debug; run with --ignored after any change to lstore.rs"]
fn lfs_store_passes_cadr0054_on_many_seeds() {
    for seeds in [48..96, 96..144, 144..192, 192..288, 288..384, 384..480u64] {
        check_pass::<false>(seeds.clone(), 6.0);
        check_pass::<true>(seeds, 2.5);
    }
}

/// A first format that was cut leaves a part that cannot mount; the next boot formats it again
/// (the format rule in `lstore.rs`). Every cut point of the first mount, then a save.
#[test]
fn a_cut_first_format_never_bricks_the_store() {
    let mut at = 0;
    loop {
        let mut f = TearFlash::new(BLOCKS * BLOCK, BLOCK, Profile::Risk2, at);
        f.arm(at);
        let mut f = LfsStoreSubject::<true>::mount(f).unmount();
        let cut = f.is_dead();
        f.power_cycle();
        let mut s = LfsStoreSubject::<true>::mount(f);
        assert!(s.apply(&StoreOp::Pref(7)), "cut at {at}");
        assert_eq!(s.observe(), (Some(7), Vec::new()), "cut at {at}");
        if !cut {
            break;
        }
        at += 61;
    }
    assert!(at > 8192, "the format was cut in both blocks: {at}");
}

/// Bytes programmed at the start of block `b` (up to 256).
fn extent(f: &TearFlash, b: usize) -> usize {
    let mut page = [0u8; 256];
    f.clone().read(b * BLOCK, &mut page).unwrap();
    page.iter().rposition(|&x| x != 0xFF).map_or(0, |i| i + 1)
}

fn image(f: &TearFlash) -> Vec<u8> {
    let mut m = vec![0u8; BLOCKS * BLOCK];
    f.clone().read(0, &mut m).unwrap();
    m
}

/// The format rule's threshold: a fresh format stays within it, the smallest save does not.
#[test]
fn the_format_rule_tells_a_fresh_format_from_a_saved_part() {
    let mut f = TearFlash::new(BLOCKS * BLOCK, BLOCK, Profile::Clean, 1);
    Filesystem::format(&mut SharedFlash::<BLOCKS>(&mut f)).unwrap();
    let fresh = [extent(&f, 0), extent(&f, 1)];
    println!("fresh format extents {fresh:?}");
    assert!(fresh.iter().all(|&e| e <= FORMAT_EXTENT), "{fresh:?}");
    let mut s = LfsStoreSubject::<true>::mount(f);
    for n in 0..300 {
        assert!(s.apply(&StoreOp::Pref(n)));
        let e = [extent(s.flash(), 0), extent(s.flash(), 1)];
        assert!(e.iter().any(|&e| e > FORMAT_EXTENT), "save {n}: {e:?}");
    }
}

/// A small state on a part that can no longer mount is never formatted away.
#[test]
fn a_part_with_a_small_state_is_never_formatted() {
    let f = TearFlash::new(BLOCKS * BLOCK, BLOCK, Profile::Clean, 1);
    let mut s = LfsStoreSubject::<true>::mount(f);
    assert!(s.apply(&StoreOp::Pref(7)));
    let mut f = s.unmount();
    // Break the superblock commit of both blocks (bits 1 to 0), not the magic.
    for b in 0..2 {
        f.program(b * BLOCK + 20, &[0; 4]).unwrap();
    }
    let before = image(&f);
    let mut s = LfsStoreSubject::<true>::mount(f);
    assert!(!s.apply(&StoreOp::Pref(8)), "the mount must fail, or this shows nothing");
    assert_eq!(image(s.flash()), before);
}

/// A cut at any point of a read-twice repair leaves the state readable.
#[test]
fn a_cut_repair_never_loses_the_state() {
    let state: Vec<u8> = (0..3000).map(|i| (i * 7) as u8).collect();
    let f = TearFlash::new(BLOCKS * BLOCK, BLOCK, Profile::Risk2NoLate, 1);
    let mut s = LfsStoreSubject::<true>::mount(f);
    assert!(s.apply(&StoreOp::State(state.clone())));
    let mut f = s.unmount();
    let at = image(&f).windows(64).position(|w| w == &state[1000..1064]).expect("on flash");
    // One bit of the file reads 0 or 1 at random (a late cut's damage).
    f.make_weak(at, 1);
    let (mut cuts, mut repairs) = (0, 0);
    for i in 0..1000u64 {
        let k = i * 11;
        let mut g = f.clone();
        g.set_read_seed(i);
        g.arm(k);
        let before = g.events.repairs;
        let g = LfsStoreSubject::<true>::mount(g);
        let mut g = g.unmount();
        let repaired = g.events.repairs > before;
        repairs += repaired as u32;
        cuts += (repaired && g.is_dead()) as u32;
        g.power_cycle();
        let mut s = LfsStoreSubject::<true>::mount(g);
        assert_eq!(s.observe(), (None, state.clone()), "cut at {k}");
        assert!(!s.observe_failed());
    }
    println!("repair cuts {cuts} of {repairs} repairs");
    assert!(cuts > 100, "{cuts} of {repairs}");
}

/// A save made while no copy can be read wins over a copy that reads again later.
#[test]
fn a_save_over_an_unreadable_copy_is_not_rolled_back() {
    let f = TearFlash::new(BLOCKS * BLOCK, BLOCK, Profile::Clean, 1);
    let mut s = LfsStoreSubject::<true>::mount(f);
    let old = vec![3u8; 3000];
    for _ in 0..4 {
        assert!(s.apply(&StoreOp::State(old.clone())));
    }
    let mut f = s.unmount();
    // Break one bit in the data of both copies, remembering the bytes.
    let m = image(&f);
    let spots: Vec<usize> = m
        .windows(1000)
        .enumerate()
        .filter(|(i, w)| i % BLOCK == 1500 && w.iter().all(|&b| b == 3))
        .map(|(i, _)| i)
        .collect();
    assert!(!spots.is_empty());
    for &i in &spots {
        f.program(i, &[2]).unwrap();
    }
    let mut s = LfsStoreSubject::<true>::mount(f);
    s.observe();
    assert!(s.observe_failed(), "both copies must be unreadable");
    let new = vec![9u8; 3000];
    assert!(s.apply(&StoreOp::State(new.clone())));
    let mut f = s.unmount();
    // The bits come back where the old data is still on flash.
    for &i in &spots {
        f.poke(i, 2, 3);
    }
    let mut s = LfsStoreSubject::<true>::mount(f);
    assert_eq!(s.observe(), (None, new));
}
