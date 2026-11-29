//! STORE-1: littlefs2, the store of record (CADR-0040 decision 1), through the power-cut harness
//! (decision 5). Built only with `--features store1-littlefs` (littlefs2-sys needs libclang).
//!
//! # The subject
//!
//! - **Flash: 128 KB, 32 blocks of 4096 bytes** (the `TearFlash` erase unit). Not the journal's
//!   72 KB: a save keeps the old `/state` until the rename commits, so two copies of the largest
//!   payload (33 KB = 9 data blocks each, with littlefs's CTZ pointers) plus the superblock pair
//!   need 20 blocks at the least, and 72 KB has 18. 32 blocks leave the block allocator room, as
//!   a real partition would.
//! - **Geometry:** `READ_SIZE` 16, `WRITE_SIZE` 16 (any size works on NOR; 16 keeps littlefs's
//!   commits small without a byte-level prog), `CACHE_SIZE` 256 (one NOR program page),
//!   `LOOKAHEAD_SIZE` 2 × 8 bytes = 128 blocks of lookahead (covers all 32), `BLOCK_CYCLES` 500
//!   (wear levelling on, as firmware would run it; 40 steps never reach it).
//! - **A `Cut` is `Error::IO`** to littlefs. The C assertions are off (`ll-assertions` is not
//!   enabled), as in a release build.
//! - **Format rule.** `mount` formats only a part that reads 0xFF in every byte, which is a part
//!   that was never formatted: that is the runner's first mount of each seed, with no cut armed.
//!   After that, littlefs always keeps one valid block of the superblock pair (it erases one
//!   block of a metadata pair at a time), so the rule can never format again, and a mount that
//!   fails after a cut stays a failure (it is never "fixed" by a format that wipes saved data).
//! - **One mount per call.** `apply` and `observe` each mount, do their work and drop the
//!   filesystem (`Filesystem::mount_and_then`). The subject keeps no littlefs state between
//!   calls; the runner already mounts again after each power cycle. This is not the same as
//!   firmware, and not the same as `JournalSubject`, which keeps one `Journal` (its records in
//!   RAM) across calls until the next power cycle. A mounted littlefs keeps directory, cache
//!   and lookahead state in RAM between calls, and that state can go out of step with the flash
//!   when weak bits read differently later; it also repairs (deorphans) only on the first write
//!   after a mount. Mounting fresh on each call reads the flash again every time, so it can
//!   change the failure counts in either direction. The STORE-1 memo compares the two.
//! - **Op** = a payload with the journal's size distribution (`snapshot_len` and `payload` are
//!   copied from `subjects.rs`, where they are private). **apply** = write `/state.tmp`, close
//!   (which syncs), rename to `/state` (CADR-0040 decision 1). **State** = the contents of
//!   `/state`, `None` if absent. Any littlefs error makes `apply` return false (the runner counts
//!   `Stuck` when the power is on). In `observe`, only "no such entry" for `/state` is the
//!   legitimate `None` state; any other error (a failed mount included) returns `None` and sets
//!   `observe_failed`, so the runner counts `Corrupt`. Errors with the power on are also counted
//!   in `POWER_ON_ERRORS` and printed by the tests. Those counts include the runner's twin
//!   replays (runner.rs, "The twin"): the subject cannot tell the twin from the live subject, so
//!   one live error can count several times. They are diagnostics, not pinned.

use super::flash::{Profile, TearFlash};
use super::rng::Rng;
use super::lfs_store::BASELINE;
use super::runner::{run, verdict_rates, Kind, Report, Subject};
use super::{show, Baseline, SEEDS, STEPS};
use littlefs2::consts::{U2, U256};
use littlefs2::driver::Storage;
use littlefs2::fs::{File, Filesystem};
use littlefs2::io::{Error, Result};
use littlefs2::path;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

const BLOCK: usize = 4096;
const BLOCKS: usize = 32;
const MAX_PAYLOAD: usize = 33 * 1024;

thread_local! {
    /// littlefs errors with the power on, by call and error code, on this test's thread. The
    /// runner's twin replays count too, so one live error can count more than once.
    static POWER_ON_ERRORS: RefCell<BTreeMap<(&'static str, i32), u64>> =
        const { RefCell::new(BTreeMap::new()) };
    /// Formats done by `mount`, on this test's thread (the format-rule check).
    static FORMATS: Cell<u64> = const { Cell::new(0) };
}

/// `TearFlash` as a littlefs2 block device.
pub struct LfsFlash(TearFlash);

impl Storage for LfsFlash {
    const READ_SIZE: usize = 16;
    const WRITE_SIZE: usize = 16;
    const BLOCK_SIZE: usize = BLOCK;
    const BLOCK_COUNT: usize = BLOCKS;
    const BLOCK_CYCLES: isize = 500;
    type CACHE_SIZE = U256;
    type LOOKAHEAD_SIZE = U2;

    fn read(&mut self, off: usize, buf: &mut [u8]) -> Result<usize> {
        self.0.read(off, buf).map_err(|_| Error::IO)?;
        Ok(buf.len())
    }
    fn write(&mut self, off: usize, data: &[u8]) -> Result<usize> {
        self.0.program(off, data).map_err(|_| Error::IO)?;
        Ok(data.len())
    }
    fn erase(&mut self, off: usize, len: usize) -> Result<usize> {
        self.0.erase(off, off + len).map_err(|_| Error::IO)?;
        Ok(len)
    }
}

/// The flash, and whether the last `observe` failed with a littlefs error (`observe_failed`).
pub struct LfsSubject(LfsFlash, bool);

impl LfsSubject {
    /// Count an error that littlefs returned while the power was on.
    fn note<T>(&self, call: &'static str, r: &Result<T>) {
        if let Err(e) = r {
            if !self.0 .0.is_dead() {
                POWER_ON_ERRORS.with(|m| *m.borrow_mut().entry((call, e.code())).or_insert(0) += 1);
            }
        }
    }

    fn blank(&mut self) -> bool {
        let mut buf = vec![0u8; BLOCK];
        (0..BLOCKS)
            .all(|b| self.0 .0.read(b * BLOCK, &mut buf).is_ok() && buf.iter().all(|&x| x == 0xFF))
    }
}

/// Copied from `subjects.rs` (private there): the journal's payload sizes.
fn snapshot_len(rng: &mut Rng, max: usize) -> usize {
    match rng.below(100) {
        0..=39 => rng.range(4, 300),
        40..=64 => rng.range(300, 2000),
        65..=84 => rng.range(3000, 4300),
        85..=94 => rng.range(8000, 12_000),
        _ => rng.range(max - 2000, max),
    }
}

/// Copied from `subjects.rs`: `len` bytes that start with the step number.
fn payload(rng: &mut Rng, step: usize, len: usize) -> Vec<u8> {
    let len = len.max(4);
    let mut p = Vec::with_capacity(len);
    p.extend_from_slice(&(step as u32).to_le_bytes());
    let fill = rng.byte();
    p.extend((4..len).map(|i| fill.wrapping_add(i as u8)));
    p
}

impl Subject for LfsSubject {
    type Op = Vec<u8>;
    type State = Option<Vec<u8>>;
    const NAME: &'static str = "littlefs2";
    const FLASH_BYTES: usize = BLOCKS * BLOCK;
    const ERASE_BYTES: usize = BLOCK;

    fn initial() -> Self::State {
        None
    }
    fn gen_op(rng: &mut Rng, step: usize) -> Vec<u8> {
        let len = snapshot_len(rng, MAX_PAYLOAD);
        payload(rng, step, len)
    }
    fn next_state(_: &Self::State, op: &Vec<u8>) -> Self::State {
        Some(op.clone())
    }
    fn mount(flash: TearFlash) -> Self {
        let mut s = LfsSubject(LfsFlash(flash), false);
        if s.blank() {
            FORMATS.with(|c| c.set(c.get() + 1));
            let r = Filesystem::format(&mut s.0);
            s.note("format", &r);
        }
        s
    }
    fn apply(&mut self, op: &Vec<u8>) -> bool {
        let r = Filesystem::mount_and_then(&mut self.0, |fs| {
            fs.write(path!("/state.tmp"), op)?;
            fs.rename(path!("/state.tmp"), path!("/state"))
        });
        self.note("save", &r);
        r.is_ok()
    }
    fn observe(&mut self) -> Self::State {
        self.1 = false;
        let r = Filesystem::mount_and_then(&mut self.0, |fs| {
            File::open_and_then(fs, path!("/state"), |f| {
                let mut buf = vec![0u8; f.len()?];
                let mut at = 0;
                while at < buf.len() {
                    let n = f.read(&mut buf[at..])?;
                    if n == 0 {
                        return Err(Error::CORRUPTION);
                    }
                    at += n;
                }
                Ok(buf)
            })
        });
        match r {
            Ok(b) => Some(b),
            Err(Error::NO_SUCH_ENTRY) => None,
            Err(_) => {
                self.1 = true;
                self.note("load", &r);
                None
            }
        }
    }
    fn observe_failed(&mut self) -> bool {
        self.1
    }
    fn flash(&mut self) -> &mut TearFlash {
        &mut self.0 .0
    }
    fn unmount(self) -> TearFlash {
        self.0 .0
    }
}

/// The littlefs errors with the power on so far on this thread, by call and error code.
fn errors() -> BTreeMap<(&'static str, i32), u64> {
    POWER_ON_ERRORS.with(|m| m.borrow().clone())
}

/// Clear this thread's counters, so a test sees only its own formats and errors.
fn reset_counters() {
    FORMATS.with(|c| c.set(0));
    POWER_ON_ERRORS.with(|m| m.borrow_mut().clear());
}

/// The format rule: each run formats once (the runner's first mount of the seed), never after
/// a cut and never in a dry run.
fn check_formats(r: &Report) {
    let f = FORMATS.with(|c| c.get());
    println!(
        "STORE-1 {} {:?}: {f} formats in {} runs",
        r.name, r.profile, r.runs
    );
    assert_eq!(f, r.runs, "each run formats exactly once: {r}");
    // The twin measures the live subject's work (runner.rs, "The twin").
    assert_eq!(r.twin_misses, 0, "{r}");
}

fn show_errors(r: &Report) {
    println!(
        "STORE-1 {} {:?}: littlefs errors with the power on, twin replays included (call, code): {:?}",
        r.name,
        r.profile,
        errors()
    );
}

#[test]
fn littlefs_smoke_save_remount_load() {
    reset_counters();
    let flash = TearFlash::new(LfsSubject::FLASH_BYTES, BLOCK, Profile::Clean, 1);
    let mut s = LfsSubject::mount(flash);
    assert!(!s.blank(), "the first mount formats a blank part");
    assert_eq!(s.observe(), None);
    let big: Vec<u8> = (0..MAX_PAYLOAD).map(|i| (i * 7) as u8).collect();
    for p in [b"hello".to_vec(), big.clone(), vec![1, 2, 3, 4]] {
        assert!(s.apply(&p));
        let mut f = s.unmount();
        f.power_cycle();
        s = LfsSubject::mount(f);
        assert_eq!(s.observe(), Some(p));
    }
    assert!(s.apply(&big), "a second copy of the largest payload fits");
    assert_eq!(FORMATS.with(|c| c.get()), 1, "only the first mount formats");
    assert!(errors().is_empty(), "{:?}", errors());
}

/// Measured 2026-11-20: 959 cuts, 100 % survival, 0 failures, no littlefs errors.
#[test]
fn littlefs_survives_every_clean_cut() {
    reset_counters();
    let r = run::<LfsSubject>(Profile::Clean, SEEDS, STEPS);
    check_formats(&r);
    show(&r);
    show_errors(&r);
    assert!(r.cuts > 500, "{r}");
    assert_eq!(r.total_failures(), 0, "{r}");
    assert!(errors().is_empty(), "{:?}", errors());
}

/// Measured 2026-11-20 after STR1-T7 (per-byte weak reads, refusal counted once): 959 cuts, 100 % survival, 1
/// failure: Corrupt 1 (seed 23 step 36, after a read with no cut), no littlefs errors with the
/// power on. That one corrupt read appeared after the per-byte weak-read change; it is not
/// traced. As for the journal and `Store`, nearly all the `Risk2` failures below come from late
/// cuts.
#[test]
fn littlefs_risk2_without_late_cuts() {
    reset_counters();
    let r = run::<LfsSubject>(Profile::Risk2NoLate, SEEDS, STEPS);
    check_formats(&r);
    show(&r);
    show_errors(&r);
    assert!(r.cuts > 500 && r.events.half_erases > 100, "{r}");
    assert_eq!(r.events.late_cuts, 0, "{r}");
    assert_eq!(r.events.half_programs, 0, "{r}");
    assert!(r.survival() >= 100.0, "{r}");
    assert_eq!(r.count(Kind::Corrupt), 1, "{r}");
    assert_eq!(r.total_failures(), 1, "{r}");
}

/// `check_risk2` (mod.rs) with a limit on `Stuck`: littlefs can refuse a save with the power on
/// after a late cut (it does not on any other profile), and `check_risk2` requires 0.
fn check_risk2_lfs(r: &Report, b: Baseline, max_stuck: u64) {
    show(r);
    assert!(r.cuts > 500, "{r}");
    assert!(
        r.events.half_erases > 100 && r.events.weak_cuts > 100 && r.events.late_cuts > 100,
        "the corpus must exercise every risk 2 failure: {r}"
    );
    // littlefs erases a block before it programs it, so it never programs a half-erased unit.
    assert_eq!(r.events.half_programs, 0, "{r}");
    assert!(r.count(Kind::Stuck) <= max_stuck, "{r}");
    // CADR-0054 decision 2: a refusal keeps the old state (runner.rs, "A refused save").
    assert_eq!(r.stuck_lost, 0, "{r}");
    assert!(r.survival() >= b.min_survival, "{r}");
    assert!(r.count(Kind::Corrupt) <= b.max_corrupt, "{r}");
    assert!(r.count(Kind::Rollback) <= b.max_rollback, "{r}");
    assert!(r.count(Kind::Flip) <= b.max_flip, "{r}");
}

/// Measured 2026-11-20 after STR1-T7 (per-byte weak reads, refusal counted once): 959 cuts, 93.64 % survival;
/// Corrupt 5, Rollback 15, Flip 55, Stuck 2 (StuckLost 0). With the power on (twin replays
/// included): save -2 4 times, save -22 2 times, load -22 2 times.
///
/// Before STR1-T7 (with the twin and `observe_failed`): 958 cuts, 93.11 % survival;
/// Corrupt 2, Rollback 15, Flip 65, Stuck 3. The first Corrupt then (seed 1 step 37) was `/state`
/// read back, stable over four reads and two mounts, as an existing file of 0 bytes: a state
/// that no save wrote (every payload has 4 bytes or more). Cause traced in the STORE-1 memo
/// §7.3 (a late-cut commit that fails its CRC at the rename's fetch; the rename compacts from
/// that short view). A load that fails with a littlefs error (-22 here) now counts as Corrupt
/// too. With the power on (twin replays included, re-measured in STR1-T6) littlefs returned:
/// save -2 (no such entry) 5 times, save -22 (invalid) 3 times, load -22 4 times.
#[test]
fn littlefs_risk2_baseline() {
    reset_counters();
    let r = run::<LfsSubject>(Profile::Risk2, SEEDS, STEPS);
    check_formats(&r);
    show_errors(&r);
    check_risk2_lfs(
        &r,
        Baseline {
            min_survival: 93.6,
            max_corrupt: 5,
            max_rollback: 15,
            max_flip: 55,
        },
        2,
    );
}

/// CADR-0054 decision 1: littlefs2 (candidate) against today's `Store` (baseline), per failure
/// kind per 100 cuts, on the same corpus and `Risk2`. Caveat: `LfsSubject` mounts per call
/// (module comment, "One mount per call") and saves raw payloads, so this is not yet the
/// CADR-0054 judgement of a littlefs2-backed `Store`; that needs one mount kept across calls
/// and the `Store` envelope (STORE-1 memo §9). Pinned as measured, pass or fail. Measured
/// 2026-11-20 (STR1-T7): PASS; per 100 cuts littlefs2 / `Store`: Flip 5.74 / 24.68, Rollback
/// 1.56 / 9.35, Corrupt 0.52 / 1.00, Total 8.03 / 35.02; Stuck 0.21 (2, none lost the old state).
#[test]
fn littlefs_vs_store_cadr0054_verdict() {
    reset_counters();
    let cand = run::<LfsSubject>(Profile::Risk2, SEEDS, STEPS);
    show(&cand);
    let v = verdict_rates(&cand, "journal Store", BASELINE[0].1);
    println!("STORE-1 {v}");
    assert_eq!(cand.twin_misses, 0);
    assert!(v.flip.pass && v.rollback.pass && v.corrupt.pass && v.total.pass, "{v}");
    assert!(v.stuck_pass && v.pass, "{v}");
}

// ---------------------------------------------------------------------------------------------
// Trace of the first `Risk2` Corrupt (STORE-1 memo §7.3). Ignored: it is a record, not a gate.
// Run: `... --features store1-littlefs fuzz::lfs::trace -- --ignored --nocapture`.

/// One flash call seen by `TraceFlash`, or a marker between littlefs calls.
enum Ev {
    Mark(&'static str),
    Read(usize, Vec<u8>),
    Prog(usize, usize, bool),
    Erase(usize, bool),
}

thread_local! {
    static TRACE: RefCell<Option<Vec<Ev>>> = const { RefCell::new(None) };
}

fn trace_push(e: Ev) {
    TRACE.with(|t| {
        if let Some(v) = t.borrow_mut().as_mut() {
            v.push(e);
        }
    });
}

/// `LfsFlash` that records every call. The same geometry and the same calls, so a replay on a
/// clone of the flash does what the live subject did. Markers make no flash call.
struct TraceFlash(TearFlash);

impl Storage for TraceFlash {
    const READ_SIZE: usize = 16;
    const WRITE_SIZE: usize = 16;
    const BLOCK_SIZE: usize = BLOCK;
    const BLOCK_COUNT: usize = BLOCKS;
    const BLOCK_CYCLES: isize = 500;
    type CACHE_SIZE = U256;
    type LOOKAHEAD_SIZE = U2;

    fn read(&mut self, off: usize, buf: &mut [u8]) -> Result<usize> {
        self.0.read(off, buf).map_err(|_| Error::IO)?;
        trace_push(Ev::Read(off, buf.to_vec()));
        Ok(buf.len())
    }
    fn write(&mut self, off: usize, data: &[u8]) -> Result<usize> {
        let r = self.0.program(off, data);
        trace_push(Ev::Prog(off, data.len(), r.is_err()));
        r.map_err(|_| Error::IO)?;
        Ok(data.len())
    }
    fn erase(&mut self, off: usize, len: usize) -> Result<usize> {
        let r = self.0.erase(off, off + len);
        trace_push(Ev::Erase(off, r.is_err()));
        r.map_err(|_| Error::IO)?;
        Ok(len)
    }
}

/// littlefs's CRC-32 (`lfs_crc`: reflected, polynomial 0xEDB88320, no final XOR).
fn lfs_crc(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    crc
}

/// One commit of a metadata block: its byte range, whether its CRC matches, and its tags as
/// (type3, id, size).
struct Commit {
    start: usize,
    end: usize,
    ok: bool,
    tags: Vec<(u32, u32, u32)>,
}

/// Walk a metadata block's commit log as `lfs_dir_fetchmatch` does (littlefs v2.9), but go on
/// after a bad CRC, so the commits behind it show too. littlefs itself stops at the first bad one.
fn commits(b: &[u8]) -> Vec<Commit> {
    let mut out = Vec::new();
    let mut crc = lfs_crc(0xFFFF_FFFF, &b[0..4]);
    let mut ptag: u32 = 0xFFFF_FFFF;
    let (mut off, mut start) = (4usize, 4usize);
    let mut tags = Vec::new();
    while off + 4 <= b.len() {
        let raw = &b[off..off + 4];
        let tag = u32::from_be_bytes(raw.try_into().unwrap()) ^ ptag;
        if tag & 0x8000_0000 != 0 {
            break; // not programmed yet: the end of the log
        }
        let size = tag & 0x3FF;
        let dsize = 4 + if size == 0x3FF { 0 } else { size as usize };
        if off + dsize > b.len() {
            break;
        }
        crc = lfs_crc(crc, raw);
        ptag = tag;
        tags.push(((tag >> 20) & 0x7FF, (tag >> 10) & 0x3FF, size));
        if (tag >> 20) & 0x780 == 0x500 {
            // CCRC: the stored CRC follows the tag.
            let d = u32::from_le_bytes(b[off + 4..off + 8].try_into().unwrap());
            out.push(Commit { start, end: off + dsize, ok: crc == d, tags: std::mem::take(&mut tags) });
            ptag ^= ((tag >> 20) & 1) << 31;
            crc = 0xFFFF_FFFF;
            off += dsize;
            start = off;
            continue;
        }
        crc = lfs_crc(crc, &b[off + 4..off + dsize]);
        off += dsize;
    }
    out
}

fn tag_name(t: u32) -> String {
    match t {
        0x001 => "REG".into(),
        0x0FF => "SUPERBLOCK".into(),
        0x201 => "INLINESTRUCT".into(),
        0x202 => "CTZSTRUCT".into(),
        0x401 => "CREATE".into(),
        0x4FF => "DELETE".into(),
        0x5FF => "FCRC".into(),
        0x500 | 0x501 => "CCRC".into(),
        0x600 | 0x601 => "TAIL".into(),
        0x7FF => "MOVESTATE".into(),
        _ => format!("{t:#05x}"),
    }
}

fn show_commits(label: &str, b: &[u8]) {
    for c in commits(b) {
        let tags: Vec<String> = c
            .tags
            .iter()
            .map(|&(t, id, s)| format!("{}(id {id}, {s})", tag_name(t)))
            .collect();
        println!(
            "  {label} commit {}..{} crc {}: {}",
            c.start,
            c.end,
            if c.ok { "ok" } else { "BAD" },
            tags.join(" ")
        );
    }
}

/// Replay `LfsSubject::apply(op)` on a clone of `flash` with every call recorded. For each read
/// of a metadata block (0 or 1) that holds a whole commit, the CRC result of that commit with
/// the bytes littlefs read. Returns the events and, per commit start, the CRC results seen
/// before and after the `rename` marker.
fn replay_apply(flash: &TearFlash, op: &[u8]) -> (Vec<Ev>, BTreeMap<(usize, usize), (Vec<bool>, Vec<bool>)>) {
    // The bytes of blocks 0 and 1 as littlefs last read them; a reference read on another
    // clone fills what littlefs does not read.
    let mut shadow = vec![0u8; 2 * BLOCK];
    let _ = flash.clone().read(0, &mut shadow);
    TRACE.with(|t| *t.borrow_mut() = Some(Vec::new()));
    let mut tf = TraceFlash(flash.clone());
    let r = Filesystem::mount_and_then(&mut tf, |fs| {
        trace_push(Ev::Mark("write /state.tmp"));
        fs.write(path!("/state.tmp"), op)?;
        trace_push(Ev::Mark("rename"));
        fs.rename(path!("/state.tmp"), path!("/state"))
    });
    let evs = TRACE.with(|t| t.borrow_mut().take().unwrap());
    println!("  replay result {r:?}");
    let mut seen: BTreeMap<(usize, usize), (Vec<bool>, Vec<bool>)> = BTreeMap::new();
    let mut after_rename = false;
    let mut call = "mount";
    for e in &evs {
        match e {
            Ev::Mark(m) => {
                call = m;
                after_rename |= *m == "rename";
                println!("  -- {m}");
            }
            Ev::Read(off, data) if *off < 2 * BLOCK => {
                shadow[*off..*off + data.len()].copy_from_slice(data);
                let blk = off / BLOCK;
                let (lo, hi) = (off % BLOCK, off % BLOCK + data.len());
                for c in commits(&shadow[blk * BLOCK..(blk + 1) * BLOCK]) {
                    if c.start >= lo && c.end <= hi && c.start > 4 {
                        println!(
                            "  {call}: read blk {blk} {lo}..{hi}: commit {}..{} crc {}",
                            c.start,
                            c.end,
                            if c.ok { "ok" } else { "BAD" }
                        );
                        let s = seen.entry((blk, c.start)).or_default();
                        if after_rename { s.1.push(c.ok) } else { s.0.push(c.ok) }
                    }
                }
            }
            Ev::Read(..) => {}
            Ev::Prog(off, len, cut) => println!(
                "  {call}: prog blk {} {}..{}{}",
                off / BLOCK,
                off % BLOCK,
                off % BLOCK + len,
                if *cut { " CUT" } else { "" }
            ),
            Ev::Erase(off, cut) => {
                println!("  {call}: erase blk {}{}", off / BLOCK, if *cut { " CUT" } else { "" })
            }
        }
    }
    (evs, seen)
}

/// Seed 1 of `littlefs_risk2_baseline`, step by step as `runner.rs` `run_one` does it (copied:
/// the same random draws, the twin, the cut, the reboots), with steps 36 and 37 replayed on a
/// clone with every flash call recorded. Asserts the cause given in the STORE-1 memo §7.3.
#[test]
#[ignore = "a trace for the STORE-1 memo §7.3; run with --ignored --nocapture"]
fn trace_risk2_seed1_step37_zero_byte_state() {
    let seed = 1u64;
    let mut rng = Rng::new(seed);
    let flash = TearFlash::new(LfsSubject::FLASH_BYTES, BLOCK, Profile::Risk2, seed ^ 0xF1A5_F1A5_F1A5_F1A5);
    let mut sub = LfsSubject::mount(flash);
    let mut mounted = sub.flash().clone();
    // The calls since the mount, for the twin: Some(op) = apply, None = observe.
    let mut calls: Vec<Option<Vec<u8>>> = Vec::new();
    let mut step37 = None;
    for step in 0..38 {
        let op = LfsSubject::gen_op(&mut rng, step);
        let kind = rng.below(10);
        let w = {
            let mut t = LfsSubject::mount(mounted.clone());
            for c in &calls {
                match c {
                    Some(o) => {
                        t.apply(o);
                    }
                    None => {
                        t.observe();
                    }
                }
            }
            t.flash().reset_counters();
            t.apply(&op);
            t.flash().work
        };
        if kind <= 4 {
            sub.flash().arm(rng.below(w + 1));
        }
        sub.flash().reset_counters();
        let before = sub.flash().clone();
        let late = sub.flash().events.late_cuts;
        calls.push(Some(op.clone()));
        let ok = sub.apply(&op);
        let cut = sub.flash().is_dead();
        if step >= 36 {
            println!(
                "step {step}: {} B, cut {cut}, ok {ok}, late cuts +{}",
                op.len(),
                sub.flash().events.late_cuts - late
            );
            let mut b = vec![0u8; 2 * BLOCK];
            let _ = before.clone().read(0, &mut b);
            show_commits("before: blk 1", &b[BLOCK..]);
            let (evs, seen) = replay_apply(&before, &op);
            if step == 36 {
                assert!(cut, "step 36 must be a cut step: the seed drifted");
            }
            if step == 37 {
                step37 = Some((evs, seen));
            }
        }
        if step == 37 {
            assert!(kind > 5 && !cut, "step 37 must be a plain step: the seed drifted");
        }
        if kind > 5 && !cut {
            calls.push(None);
            let st = sub.observe();
            assert!(!sub.observe_failed());
            println!("step {step}: plain read {:?} bytes", st.as_ref().map(Vec::len));
            if step == 37 {
                assert_eq!(st, Some(Vec::new()), "the 0-byte state reproduces");
            }
            continue;
        }
        let mut f = sub.unmount();
        f.power_cycle();
        let mut s = LfsSubject::mount(f);
        s.observe();
        s.observe();
        let mut f = s.unmount();
        f.power_cycle();
        mounted = f.clone();
        calls.clear();
        sub = LfsSubject::mount(f);
        calls.push(None);
        sub.observe();
        calls.push(None);
        sub.observe();
    }
    let mut b = vec![0u8; 2 * BLOCK];
    let _ = sub.flash().clone().read(0, &mut b);
    show_commits("after step 37: blk 0", &b[..BLOCK]);
    let (evs, seen) = step37.expect("step 37 ran");
    // A commit passed its CRC before the rename and failed it in the rename's fetch.
    let flipped: Vec<_> = seen
        .iter()
        .filter(|(_, (pre, post))| pre.contains(&true) && post.contains(&false))
        .map(|(k, _)| *k)
        .collect();
    println!("commits ok before the rename and BAD in it: {flipped:?}");
    assert_eq!(flipped, vec![(1, 528)], "the step-36 data commit, block 1 at 528");
    // OK in the mount's and the open's fetch; BAD in both of the rename's fetches.
    assert_eq!(seen[&(1, 528)], (vec![true, true], vec![false, false]));
    // The rename compacted: it erased block 0 and programmed it.
    let at = evs.iter().position(|e| matches!(e, Ev::Mark("rename"))).unwrap();
    assert!(evs[at..].iter().any(|e| matches!(e, Ev::Erase(0, false))));
    assert!(evs[at..].iter().any(|e| matches!(e, Ev::Prog(o, _, false) if *o < BLOCK)));
}
