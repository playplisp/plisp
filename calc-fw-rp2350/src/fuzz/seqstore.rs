//! STORE-1: sequential-storage 8.0.2 (`MapStorage`, `QueueStorage`) through the power-cut
//! harness (CADR-0040 decisions 3 and 5), over `TearFlash` by the async NOR adapter (`nor.rs`:
//! async `READ_SIZE` 4, `WRITE_SIZE` 1, `ERASE_SIZE` 4096, so the library's word is 4 bytes).
//!
//! # The subjects
//!
//! - **Flash: the map has 2 pages (8 KB), the queue 3 pages (12 KB)**, not the journal's 72 KB
//!   (18 pages). The records are small (decision 3): 40 steps write about 10 KB. In 18 pages the
//!   library would never close and reuse a page: no erase, no item migration, and no cut could
//!   land in them (`Risk2`'s half-erased units come only from cut erases). 2 pages is the map's
//!   minimum (one page in use, one empty buffer page): each time a page fills, the map migrates
//!   the live values to the buffer page and erases the full page. The queue needs no buffer page,
//!   but with 2 pages a push often finds the next page still holding a live record
//!   (`FullStorage`, 5 `Stuck` in `Clean`); with 3 it never did in the corpus.
//! - **Steps: `SEQ_STEPS` = 4 × `STEPS` = 160 per seed, over `SEEDS`.** At 40 steps the map
//!   erased in only 67 cuts (33 half erased) and the queue wrapped round its pages in few runs; 160
//!   steps give the map 400 cuts in an erase in `Clean` and more than 100 half-erased pages in
//!   `Risk2`. The six runs take about 2 minutes in a debug build (`-j 3`, three in parallel).
//! - **Where the queue erases.** The queue's `push` erases a page only when it needs a used page
//!   again. But `iter` (and so `peek`, `pop` and our `observe`) erases a page as soon as it has
//!   walked past a page whose records were all popped ("open the previous page"). In these runs
//!   that nearly always happens first, in an `observe`, and the runner never cuts during
//!   `observe`. So a cut in a queue erase is rare (2 in the `Risk2` corpus after STR1-T7, 0 in
//!   the others; pinned): the queue results below barely cover a cut erase or a half-erased page.
//!   Why those 2 appeared is not traced: the queue had no refusal, so not the runner's extra
//!   power cycles; most likely the per-byte weak reads changed which records `iter` saw, and so
//!   when a push needed a used page. In firmware a read can erase, so a cut during
//!   a read can leave a half-erased page; this harness does not measure that.
//! - **No cache** (`Cache::new_uncached()`). Every call reads the page states and items from
//!   flash again; the only RAM state is the cache's dirty flag. A cache (page states, page or key
//!   pointers) keeps flash state in RAM between calls, so it can go out of step with the flash
//!   when weak bits read differently later; it would change the counts. The README says a store
//!   must work with no cache, and that is the worst-case read path.
//! - **One storage per mount.** `mount` makes a `MapStorage`/`QueueStorage` on the flash and the
//!   subject keeps it until `unmount` (`destroy`), as firmware would. No `erase_all` anywhere:
//!   the runner's fresh `TearFlash` is all 0xFF, which the library reads as all pages open (an
//!   empty map or queue), so no first-use format is needed. The library's own repair
//!   (`try_repair`) erases only a page whose markers read as an interrupted erase, or redoes a
//!   cut migration; it never erases the whole region.
//! - **Errors.** A `Cut` is `Error::Storage { value: NorError::Cut }`. `apply` returns false on
//!   any error (the runner counts `Stuck` when the power is on). `observe` sets `observe_failed`
//!   on any error (the runner counts `Corrupt`). Errors with the power on are also counted in
//!   `POWER_ON_ERRORS`, by call and error variant, and printed; the runner's twin replays count
//!   too, so these are diagnostics, not pinned. The futures run to the end with
//!   `embassy_futures::block_on` (the flash is never pending), so no future is cancelled.
//! - **Determinism.** The subjects hold only the storage (flash + uncached cache) and a buffer,
//!   so they are a function of their flash and their calls (runner.rs, "The twin").
//!
//! ## `SeqMapSubject`
//!
//! - Keys `u8` 0..4. **Op** = store key `k` with a value of 4 to 512 bytes, `&[u8]`, that starts
//!   with the step number (values are distinct). **State** = the value of each key (`None` if
//!   never stored). `observe` fetches every key. The data buffer is 1024 bytes (the key byte +
//!   512, word-rounded, fits).
//!
//! ## `SeqQueueSubject`
//!
//! - **Op** = `Push(record)` (4 to 512 bytes, step-tagged, `allow_overwrite_old_data` false) or
//!   `Pop` (half each). `Pop` needs `MultiwriteNorFlash` (it programs the item's CRC to 0 over
//!   the written CRC); `nor.rs` implements it for `TearFlash`, whose program is old AND data.
//! - **State** = the records from oldest to newest (`iter` over all). `Pop` of an empty queue is
//!   `Ok(None)`: the state does not change.
//! - **Old or new after a cut.** A cut `Push(r)` may leave the queue as it was, or with `r` at the
//!   end; a cut `Pop` may leave it as it was, or without its first record. Any other result (a
//!   record lost from the middle, a popped record back, a record twice, a record changed) is a
//!   failure, classified on the whole queue (next section).
//!
//! ## How the runner classifies these failures (read before comparing counts)
//!
//! The runner compares the **whole state** with the history (runner.rs, `classify`): a state
//! that is in the history but not allowed now is `Rollback`; any state that is not in the history
//! is `Corrupt`. These states hold several keys or records, so:
//!
//! - **Map.** One key back at an older value is `Rollback` only if the whole map equals an
//!   earlier map state, that is, no other key changed after that store. If another key changed
//!   later, the whole map was never in the history, and the runner counts `Corrupt`. A key that
//!   reads as never stored after it had a value is `Corrupt` in the same way (unless the whole
//!   map equals the initial state or another earlier state).
//! - **Queue.** A popped record that comes back is `Rollback` only if the whole queue equals an
//!   earlier queue. If records were pushed after it, the queue was never in the history, and the
//!   runner counts `Corrupt`. A lost record from the middle is `Corrupt` in the same way.
//!
//! So the map and queue `Corrupt` counts include lost and old data, not only "data that no save
//! wrote", which is what `Corrupt` means for the journal and `Store` (one payload each). Do not
//! compare these `Corrupt` counts with theirs.
//! - **Not overwriting.** With `allow_overwrite_old_data` false, `push` refuses
//!   (`FullStorage`, counted `Stuck`) only when the next page still holds a live record. Pushes
//!   and pops are equally likely, so the queue stays short; with 3 pages no push was refused.
//!   Overwriting would drop a whole page of old records at a point the model cannot predict
//!   without reading the layout.
//! - `Pop` does not check the bytes it returns; `observe` checks the whole queue after it.

use super::flash::{Profile, TearFlash};
use super::rng::Rng;
use super::runner::{run, Kind, Report, Subject};
use super::{show, SEEDS, STEPS};
use embassy_futures::block_on;
use sequential_storage::cache::{Cache, Uncached};
use sequential_storage::map::{MapConfig, MapStorage};
use sequential_storage::queue::{QueueConfig, QueueStorage};
use sequential_storage::Error;
use std::cell::RefCell;
use std::collections::BTreeMap;

const PAGE: usize = 4096;
const MAP_PAGES: usize = 2;
const QUEUE_PAGES: usize = 3;
const KEYS: u8 = 4;
const MIN_LEN: usize = 4;
const MAX_LEN: usize = 512;
const BUF: usize = 1024;
/// Steps per seed: four times `STEPS` (module comment, "Steps").
const SEQ_STEPS: usize = 4 * STEPS;

type MapCache = Cache<Uncached, Uncached, Uncached, u8>;
type QueueCache = Cache<Uncached, Uncached, Uncached>;

thread_local! {
    /// sequential-storage errors with the power on, by subject, call and variant, on this
    /// test's thread. Twin replays count too.
    static POWER_ON_ERRORS: RefCell<BTreeMap<(&'static str, &'static str, String), u64>> =
        const { RefCell::new(BTreeMap::new()) };
}

/// The error variant, without its fields.
fn variant<E: core::fmt::Debug>(e: &Error<E>) -> String {
    let s = format!("{e:?}");
    let end = s.find([' ', '(', '{']).unwrap_or(s.len());
    match e {
        Error::Storage { value, .. } => format!("Storage({value:?})"),
        _ => s[..end].to_string(),
    }
}

fn note<T, E: core::fmt::Debug>(
    flash_dead: bool,
    who: &'static str,
    call: &'static str,
    r: &Result<T, Error<E>>,
) {
    if let Err(e) = r {
        if !flash_dead {
            POWER_ON_ERRORS.with(|m| {
                *m.borrow_mut().entry((who, call, variant(e))).or_insert(0) += 1;
            });
        }
    }
}

fn errors() -> BTreeMap<(&'static str, &'static str, String), u64> {
    POWER_ON_ERRORS.with(|m| m.borrow().clone())
}

fn reset_counters() {
    POWER_ON_ERRORS.with(|m| m.borrow_mut().clear());
}

/// `len` bytes (clamped to `MIN_LEN..=MAX_LEN`) that start with the step number.
fn record(rng: &mut Rng, step: usize) -> Vec<u8> {
    let len = rng.range(MIN_LEN, MAX_LEN);
    let mut p = Vec::with_capacity(len);
    p.extend_from_slice(&(step as u32).to_le_bytes());
    let fill = rng.byte();
    p.extend((4..len).map(|i| fill.wrapping_add(i as u8)));
    p
}

// ---------------------------------------------------------------------------------------------
// Map

pub struct SeqMapSubject {
    st: MapStorage<u8, TearFlash, MapCache>,
    buf: Vec<u8>,
    failed: bool,
}

#[derive(Debug, Clone)]
pub struct MapOp {
    key: u8,
    value: Vec<u8>,
}

impl Subject for SeqMapSubject {
    type Op = MapOp;
    type State = Vec<Option<Vec<u8>>>;
    const NAME: &'static str = "seq-storage map";
    const FLASH_BYTES: usize = MAP_PAGES * PAGE;
    const ERASE_BYTES: usize = PAGE;

    fn initial() -> Self::State {
        vec![None; KEYS as usize]
    }
    fn gen_op(rng: &mut Rng, step: usize) -> MapOp {
        let key = rng.below(KEYS as u64) as u8;
        MapOp {
            key,
            value: record(rng, step),
        }
    }
    fn next_state(prev: &Self::State, op: &MapOp) -> Self::State {
        let mut s = prev.clone();
        s[op.key as usize] = Some(op.value.clone());
        s
    }
    fn mount(flash: TearFlash) -> Self {
        let config = MapConfig::<TearFlash>::new(0..(MAP_PAGES * PAGE) as u32);
        SeqMapSubject {
            st: MapStorage::new(flash, config, Cache::new_uncached()),
            buf: vec![0; BUF],
            failed: false,
        }
    }
    fn apply(&mut self, op: &MapOp) -> bool {
        let r = block_on(
            self.st
                .store_item(&mut self.buf, &op.key, &op.value.as_slice()),
        );
        note(self.st.flash().is_dead(), Self::NAME, "store", &r);
        r.is_ok()
    }
    fn observe(&mut self) -> Self::State {
        self.failed = false;
        let mut s = Self::initial();
        for k in 0..KEYS {
            let r = block_on(self.st.fetch_item::<&[u8]>(&mut self.buf, &k)).map(|v| v.map(<[u8]>::to_vec));
            note(self.st.flash().is_dead(), Self::NAME, "fetch", &r);
            match r {
                Ok(v) => s[k as usize] = v,
                Err(_) => {
                    self.failed = true;
                    return Self::initial();
                }
            }
        }
        s
    }
    fn observe_failed(&mut self) -> bool {
        self.failed
    }
    fn flash(&mut self) -> &mut TearFlash {
        self.st.flash()
    }
    fn unmount(self) -> TearFlash {
        self.st.destroy().0
    }
}

// ---------------------------------------------------------------------------------------------
// Queue

pub struct SeqQueueSubject {
    st: QueueStorage<TearFlash, QueueCache>,
    buf: Vec<u8>,
    failed: bool,
}

#[derive(Debug, Clone)]
pub enum QueueOp {
    Push(Vec<u8>),
    Pop,
}

impl Subject for SeqQueueSubject {
    type Op = QueueOp;
    type State = Vec<Vec<u8>>;
    const NAME: &'static str = "seq-storage queue";
    const FLASH_BYTES: usize = QUEUE_PAGES * PAGE;
    const ERASE_BYTES: usize = PAGE;

    fn initial() -> Self::State {
        Vec::new()
    }
    fn gen_op(rng: &mut Rng, step: usize) -> QueueOp {
        if rng.below(2) == 0 {
            QueueOp::Push(record(rng, step))
        } else {
            QueueOp::Pop
        }
    }
    fn next_state(prev: &Self::State, op: &QueueOp) -> Self::State {
        let mut s = prev.clone();
        match op {
            QueueOp::Push(r) => s.push(r.clone()),
            QueueOp::Pop => {
                if !s.is_empty() {
                    s.remove(0);
                }
            }
        }
        s
    }
    fn mount(flash: TearFlash) -> Self {
        let config = QueueConfig::<TearFlash>::new(0..(QUEUE_PAGES * PAGE) as u32);
        SeqQueueSubject {
            st: QueueStorage::new(flash, config, Cache::new_uncached()),
            buf: vec![0; BUF],
            failed: false,
        }
    }
    fn apply(&mut self, op: &QueueOp) -> bool {
        let r = match op {
            QueueOp::Push(rec) => block_on(self.st.push(rec, false)),
            QueueOp::Pop => block_on(self.st.pop(&mut self.buf)).map(|_| ()),
        };
        let call = match op {
            QueueOp::Push(_) => "push",
            QueueOp::Pop => "pop",
        };
        note(self.st.flash().is_dead(), Self::NAME, call, &r);
        r.is_ok()
    }
    fn observe(&mut self) -> Self::State {
        self.failed = false;
        let buf = &mut self.buf;
        let r = block_on(async {
            let mut out = Vec::new();
            let mut it = self.st.iter().await?;
            while let Some(e) = it.next(buf).await? {
                out.push(e.to_vec());
            }
            Ok::<_, Error<_>>(out)
        });
        note(self.st.flash().is_dead(), Self::NAME, "iter", &r);
        match r {
            Ok(v) => v,
            Err(_) => {
                self.failed = true;
                Self::initial()
            }
        }
    }
    fn observe_failed(&mut self) -> bool {
        self.failed
    }
    fn flash(&mut self) -> &mut TearFlash {
        self.st.flash()
    }
    fn unmount(self) -> TearFlash {
        self.st.destroy().0
    }
}

// ---------------------------------------------------------------------------------------------
// Tests

/// A measured result, pinned: survival may only go up, and each count must stay as measured
/// (a change in either direction is news: update the pin and the STORE-1 memo).
struct Pin {
    min_survival: f64,
    corrupt: u64,
    rollback: u64,
    flip: u64,
    stuck: u64,
    /// `Report::stuck_lost`; CADR-0054 decision 2 needs 0.
    stuck_lost: u64,
}

fn check(r: &Report, p: Pin) {
    show(r);
    println!(
        "STORE-1 {} {:?}: sequential-storage errors with the power on, twin replays included: {:?}",
        r.name,
        r.profile,
        errors()
    );
    assert_eq!(r.twin_misses, 0, "{r}");
    assert!(r.cuts > 500, "{r}");
    assert!(r.survival() >= p.min_survival, "{r}");
    assert_eq!(r.count(Kind::Corrupt), p.corrupt, "{r}");
    assert_eq!(r.count(Kind::Rollback), p.rollback, "{r}");
    assert_eq!(r.count(Kind::Flip), p.flip, "{r}");
    assert_eq!(r.count(Kind::Stuck), p.stuck, "{r}");
    // CADR-0054 decision 2: a refusal keeps the old state (runner.rs, "A refused save").
    assert_eq!(r.stuck_lost, p.stuck_lost, "{r}");
}

fn remount<S: Subject>(s: S) -> S {
    let mut f = s.unmount();
    f.power_cycle();
    S::mount(f)
}

#[test]
fn seq_map_smoke_store_remount_fetch() {
    reset_counters();
    let flash = TearFlash::new(SeqMapSubject::FLASH_BYTES, PAGE, Profile::Clean, 1);
    let mut s = SeqMapSubject::mount(flash);
    assert_eq!(s.observe(), SeqMapSubject::initial());
    assert!(!s.observe_failed());
    let mut want = SeqMapSubject::initial();
    let mut rng = Rng::new(7);
    // Enough stores to close, reuse and erase every page several times.
    for step in 0..200 {
        let op = SeqMapSubject::gen_op(&mut rng, step);
        assert!(s.apply(&op), "step {step}: {:?}", errors());
        want = SeqMapSubject::next_state(&want, &op);
        if step % 7 == 0 {
            s = remount(s);
        }
        assert_eq!(s.observe(), want, "step {step}");
        assert!(!s.observe_failed());
    }
    let largest = MapOp {
        key: 0,
        value: vec![0xA5; MAX_LEN],
    };
    assert!(s.apply(&largest));
    s = remount(s);
    assert_eq!(s.observe()[0], Some(largest.value));
    assert!(errors().is_empty(), "{:?}", errors());
}

#[test]
fn seq_queue_smoke_push_remount_iter() {
    reset_counters();
    let flash = TearFlash::new(SeqQueueSubject::FLASH_BYTES, PAGE, Profile::Clean, 1);
    let mut s = SeqQueueSubject::mount(flash);
    assert_eq!(s.observe(), Vec::<Vec<u8>>::new());
    let mut want = SeqQueueSubject::initial();
    let mut rng = Rng::new(7);
    for step in 0..300 {
        let op = SeqQueueSubject::gen_op(&mut rng, step);
        assert!(s.apply(&op), "step {step}: {:?}", errors());
        want = SeqQueueSubject::next_state(&want, &op);
        if step % 7 == 0 {
            s = remount(s);
        }
        assert_eq!(s.observe(), want, "step {step}");
        assert!(!s.observe_failed());
    }
    assert!(errors().is_empty(), "{:?}", errors());
}

/// Measured 2026-11-20: 3880 cuts (400 inside an erase), 100 % survival, 0 failures, no
/// sequential-storage errors with the power on.
#[test]
fn seq_map_survives_every_clean_cut() {
    reset_counters();
    let r = run::<SeqMapSubject>(Profile::Clean, SEEDS, SEQ_STEPS);
    assert!(r.events.torn_erases > 100, "cuts must land in erases: {r}");
    check(
        &r,
        Pin {
            min_survival: 100.0,
            corrupt: 0,
            rollback: 0,
            flip: 0,
            stuck: 0,
            stuck_lost: 0,
        },
    );
    assert!(errors().is_empty(), "{:?}", errors());
}

/// Measured 2026-11-20 after STR1-T7 (per-byte weak reads, refusal counted once): 3880 cuts, 94.72 % survival;
/// Corrupt 91, Rollback 228, Flip 26, Stuck 0. Most of these come from
/// half-erased pages: the map reads 0xFF after a cut erase, takes the page as open and
/// programs into it (190 889 bytes over the corpus, after STR1-T7), and the bits decay at the next power
/// cycle. Then a saved value is lost: a key shows an older value, or reads as never stored.
/// The runner counts that `Rollback` only when the whole map equals an earlier map state; when
/// another key changed later, the whole map was never in the history, so it counts `Corrupt`
/// (module comment, "How the runner classifies these failures").
#[test]
fn seq_map_risk2_without_late_cuts() {
    reset_counters();
    let r = run::<SeqMapSubject>(Profile::Risk2NoLate, SEEDS, SEQ_STEPS);
    assert_eq!(r.events.late_cuts, 0, "{r}");
    assert!(r.events.half_erases > 100 && r.events.half_programs > 0, "{r}");
    check(
        &r,
        Pin {
            min_survival: 94.7,
            corrupt: 91,
            rollback: 228,
            flip: 26,
            stuck: 0,
            stuck_lost: 0,
        },
    );
}

/// Measured 2026-11-20 after STR1-T7 (per-byte weak reads, refusal counted once): 3880 cuts, 83.14 % survival;
/// Corrupt 227, Rollback 251, Flip 496, Stuck 14, StuckLost 12. With the power on (twin replays
/// included, before STR1-T7) the map returned `Corrupted` from `fetch` and `store`, and
/// `BufferTooSmall` from `fetch` (an item length that passed its CRC-16 but is longer than any
/// value stored).
///
/// STORE-1 finding (STR1-T7): sequential-storage Map loses its old state after a refused save
/// in 12 of 14 cases under Risk2; it fails CADR-0054 decision 2. Not traced: the damage may
/// predate the refusal. No panic. `Corrupt` includes lost and old values (module
/// comment, "How the runner classifies these failures").
#[test]
fn seq_map_risk2_baseline() {
    reset_counters();
    let r = run::<SeqMapSubject>(Profile::Risk2, SEEDS, SEQ_STEPS);
    assert!(r.events.half_erases > 100 && r.events.late_cuts > 100, "{r}");
    check(
        &r,
        Pin {
            min_survival: 83.13,
            corrupt: 227,
            rollback: 251,
            flip: 496,
            stuck: 14,
            stuck_lost: 12,
        },
    );
}

/// Measured 2026-11-20: 2741 cuts, 100 % survival, 0 failures, no errors with the power on.
/// No cut lands in an erase (module comment, "Where the queue erases").
#[test]
fn seq_queue_survives_every_clean_cut() {
    reset_counters();
    let r = run::<SeqQueueSubject>(Profile::Clean, SEEDS, SEQ_STEPS);
    assert_eq!(r.events.torn_erases, 0, "{r}");
    check(
        &r,
        Pin {
            min_survival: 100.0,
            corrupt: 0,
            rollback: 0,
            flip: 0,
            stuck: 0,
            stuck_lost: 0,
        },
    );
    assert!(errors().is_empty(), "{:?}", errors());
}

/// Measured 2026-11-20 after STR1-T7 (per-byte weak reads, refusal counted once): 2738 cuts, 99.23 % survival;
/// Corrupt 10, Rollback 9, Flip 31. No cut erase, so these come from weak bits at the cut byte
/// of a torn push or pop.
#[test]
fn seq_queue_risk2_without_late_cuts() {
    reset_counters();
    let r = run::<SeqQueueSubject>(Profile::Risk2NoLate, SEEDS, SEQ_STEPS);
    assert_eq!(r.events.late_cuts, 0, "{r}");
    assert_eq!(r.events.torn_erases, 0, "{r}");
    check(
        &r,
        Pin {
            min_survival: 99.21,
            corrupt: 10,
            rollback: 9,
            flip: 31,
            stuck: 0,
            stuck_lost: 0,
        },
    );
}

/// Measured 2026-11-20 after STR1-T7 (per-byte weak reads, refusal counted once): 2779 cuts, 86.90 % survival;
/// Corrupt 124, Rollback 71, Flip 453; 2 cut erases (module comment, "Where the queue erases").
/// No errors with the power on: the queue skips an item whose CRC fails, so a weak record shows
/// as a record that comes and goes (Flip), not as a failed read.
#[test]
fn seq_queue_risk2_baseline() {
    reset_counters();
    let r = run::<SeqQueueSubject>(Profile::Risk2, SEEDS, SEQ_STEPS);
    assert!(r.events.late_cuts > 100, "{r}");
    assert_eq!(r.events.torn_erases, 2, "{r}");
    check(
        &r,
        Pin {
            min_survival: 86.88,
            corrupt: 124,
            rollback: 71,
            flip: 453,
            stuck: 0,
            stuck_lost: 0,
        },
    );
}
