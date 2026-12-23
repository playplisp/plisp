//! The store of record behind `Services` (CADR-0040): littlefs2, in the last `REGION` bytes of
//! flash. The envelope (preferences + editor snapshot) is `store.rs`.
//!
//! - **One mount, kept across calls** (as firmware runs). Any littlefs error drops it; the next
//!   call mounts again, so a failed call never leaves RAM state that disagrees with the flash.
//! - **Two copies, `/a/state` and `/b/state`.** A save writes `state.tmp` in the directory that
//!   does not hold the newest copy, closes it (which syncs), then renames it over `state` there.
//!   The newest good copy is the one with the later sequence. Each directory has its own littlefs
//!   metadata pair. With one copy, a weak bit in an older metadata commit let a rename compact
//!   from a short view and lose the only state, and a cut before the next try made it permanent.
//!   The root's own pair is not duplicated; only the first save to each directory writes it.
//! - **The file checks itself** (STORE-1 memo §9 condition 1; littlefs does not CRC file data):
//!   `MAGIC`, payload length, sequence, CRC-32 over all but the magic, then the envelope. A file that
//!   fails it is a failed read, never data for the editor.
//! - **A save reads back**, on a fresh mount: the temporary file before the rename, `state` after
//!   it. If either differs, the save is written again (`SAVE_TRIES`). The other copy is not touched,
//!   so a refused save keeps the old state.
//! - **An unreadable state is never replaced by "no state".** A preference flush is refused, and
//!   the preferences are asked for again before the next save. A state save goes on even if they
//!   still cannot be read (the preferences are then lost), or a part with one permanently bad
//!   file could never save again.
//! - **A refused save** was read back last, and did not show the new state.
//! - **A failed read is tried again** on a fresh mount, `READ_TRIES` times in all, before the
//!   record counts as not there. It writes nothing.
//! - **Read-twice** (CADR-0059 decision 2, `READ_TWICE`): both copies are read twice, each time
//!   on a fresh mount, so neither comes from littlefs's caches. If the two reads of the newest
//!   copy differ, it is saved again, into the other directory.
//! - **Format rule.** Format only when `READ_TRIES` mounts failed and neither block 0 nor 1 holds
//!   a superblock with anything after it (`FORMAT_EXTENT`): a blank or foreign part, or a first
//!   format that was cut. Any save leaves more than that, so a part that held data is not wiped.
extern crate alloc;

use crate::store::{crc32, crc_update, decode, CRC_START, encode, Prefs, StoreError, MAX_KEY_LEN, MAX_PREFS};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::NonNull;
use littlefs2::driver::Storage;
use littlefs2::fs::{Allocation, File, Filesystem};
use littlefs2::io::{Error, Write as _};
use littlefs2::path;
use littlefs2::path::Path;

/// The apps' saves (Services v4).
pub mod apps;

/// littlefs block = the RP2350's erase sector.
pub const BLOCK: usize = 4096;
/// 1 MB (CADR-0118): the record below (two copies and a temporary file of 9 blocks each, and three
/// metadata pairs: 33) and the apps' saves (`apps`).
pub const BLOCKS: usize = 256;
pub const REGION: usize = BLOCK * BLOCKS;
/// Where the region starts in the 4 MB flash (memory.x `STORE`, checked at boot).
#[cfg(not(feature = "board-frankenplisp"))]
pub const REGION_OFFSET: u32 = (4 * 1024 * 1024 - REGION) as u32;
/// The WeAct board has 16 MB: the store comes after 8 MB of code (`build.rs` moves `memory.x`).
#[cfg(feature = "board-frankenplisp")]
pub const REGION_OFFSET: u32 = 8 * 1024 * 1024;

pub const MAX_PAYLOAD: usize = 33 * 1024;
pub const HEAD: usize = 16;
const MAGIC: u32 = 0x3153_4C50; // "PLS1"
/// A late cut leaves 1 to 3 weak bits (CADR-0059), so a read passes about 1 time in 8 at worst.
/// Only a failing read costs more than one.
pub const READ_TRIES: usize = 16;

/// The most bytes a fresh format programs in block 0 or 1 (tested); a block with a file has more.
pub const FORMAT_EXTENT: usize = 96;
/// The sequence a store goes on from when no copy could be read: past any count that a part can
/// reach before it wears out, so a copy that reads again later does not win over a new save.
const UNREAD_SEQ: u32 = 1 << 24;
/// How often a save that does not read back is written again before it is refused.
pub const SAVE_TRIES: usize = 8;

/// A file's first bytes.
fn header(seq: u32, payload: &[u8]) -> [u8; HEAD] {
    let mut h = [0; HEAD];
    h[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    h[4..8].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    h[8..12].copy_from_slice(&seq.to_le_bytes());
    let crc = crc32(&[&h[4..12], payload]);
    h[12..16].copy_from_slice(&crc.to_le_bytes());
    h
}

/// The two copies, in two directories (module comment).
const DIR: [&Path; 2] = [path!("/a"), path!("/b")];
const TMP: [&Path; 2] = [path!("/a/state.tmp"), path!("/b/state.tmp")];
const STATE: [&Path; 2] = [path!("/a/state"), path!("/b/state")];

/// One read of one file, checked as it streams past (no copy of it in RAM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    Absent,
    Failed,
    Good { seq: u32, crc: u32, len: usize },
}

impl Read {
    /// A good read is newer than any other kind; of two good reads, the later sequence is newer.
    fn newer_than(&self, o: &Read) -> bool {
        match (self, o) {
            (Read::Good { seq: a, .. }, Read::Good { seq: b, .. }) => (a.wrapping_sub(*b) as i32) > 0,
            (Read::Good { .. }, _) => true,
            (Read::Failed, Read::Absent) => true,
            _ => false,
        }
    }
}

/// The store's record: the newest good copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// No save has been made.
    Absent,
    /// The payload (the envelope), checked.
    Good(Vec<u8>),
    /// littlefs returned an error, or the file fails its own check.
    Failed,
}

/// Read a file through a small buffer. `each` gets (offset, bytes) in order. The result is the
/// file's length and, if the file passes its own check, its sequence and CRC.
fn stream<F: Storage>(
    fs: &Filesystem<'_, F>,
    at: &Path,
    each: &mut dyn FnMut(usize, &[u8]),
) -> Result<(usize, Option<(u32, u32)>), Error> {
    File::open_and_then(fs, at, |f| {
        let len = f.len()?;
        if len > HEAD + MAX_PAYLOAD {
            return Err(Error::CORRUPTION);
        }
        let mut head = [0u8; HEAD];
        let mut crc = CRC_START;
        let mut buf = [0u8; 256];
        let mut at = 0;
        while at < len {
            let n = f.read(&mut buf)?;
            if n == 0 {
                return Err(Error::CORRUPTION);
            }
            for (i, &b) in buf[..n].iter().enumerate().take(HEAD.saturating_sub(at)) {
                head[at + i] = b;
            }
            // The CRC covers the length, the sequence and the payload.
            let part = |lo: usize, hi: usize| {
                let (lo, hi) = (lo.clamp(at, at + n), hi.clamp(at, at + n));
                &buf[lo - at..hi - at]
            };
            crc = crc_update(crc, part(4, 12));
            crc = crc_update(crc, part(HEAD, usize::MAX));
            each(at, &buf[..n]);
            at += n;
        }
        let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        let ok = len >= HEAD
            && word(0) == MAGIC
            && word(4) as usize == len - HEAD
            && word(12) == !crc;
        Ok((len, ok.then(|| (word(8), word(12)))))
    })
}

/// A kept mount: the flash and littlefs's RAM live in boxes, and `fs` borrows both.
struct Mounted<F: Storage + 'static> {
    fs: Option<Filesystem<'static, F>>,
    alloc: NonNull<Allocation<F>>,
    flash: NonNull<F>,
}

impl<F: Storage + 'static> Mounted<F> {
    fn new(flash: F) -> Self {
        Mounted {
            fs: None,
            alloc: NonNull::from(Box::leak(Box::new(Filesystem::allocate()))),
            flash: NonNull::from(Box::leak(Box::new(flash))),
        }
    }

    fn into_flash(mut self) -> F {
        self.fs = None;
        let me = core::mem::ManuallyDrop::new(self);
        // SAFETY: as in `Drop`, which does not run for `me`.
        unsafe {
            drop(Box::from_raw(me.alloc.as_ptr()));
            *Box::from_raw(me.flash.as_ptr())
        }
    }

    /// The flash, unmounting first: `fs` is the only other borrow of it.
    fn raw(&mut self) -> &mut F {
        self.fs = None;
        // SAFETY: the box lives until `Drop`, and no `Filesystem` borrows it now.
        unsafe { self.flash.as_mut() }
    }

    fn mount(&mut self) -> Result<&Filesystem<'static, F>, Error> {
        if self.fs.is_none() {
            // SAFETY: both boxes live until `Drop`, which drops `fs` first, and `fs` is `None`,
            // so nothing else borrows them. `fs` is never moved out of `self`.
            let (alloc, flash) = unsafe { (self.alloc.as_mut(), self.flash.as_mut()) };
            *alloc = Filesystem::allocate();
            self.fs = Some(Filesystem::mount(alloc, flash)?);
        }
        Ok(self.fs.as_ref().unwrap())
    }
}

impl<F: Storage + 'static> Drop for Mounted<F> {
    fn drop(&mut self) {
        self.fs = None;
        // SAFETY: made by `Box::leak` in `new`, freed once, not borrowed any more.
        unsafe {
            drop(Box::from_raw(self.alloc.as_ptr()));
            drop(Box::from_raw(self.flash.as_ptr()));
        }
    }
}

/// The firmware's store.
pub type Store<F> = LfsStore<F, { crate::store::RELEASE_READ_TWICE }>;

/// Saved state and preferences over littlefs2. `READ_TWICE`: `store::RELEASE_READ_TWICE`.
pub struct LfsStore<F: Storage + 'static, const READ_TWICE: bool> {
    m: Mounted<F>,
    prefs: Prefs,
    drop_old_state: bool,
    prefs_dirty: bool,
    /// `prefs` holds what is on flash (`load_prefs`).
    prefs_loaded: bool,
    /// The sequence of the newest record read or saved, and which copy it is.
    seq: u32,
    newest: Option<usize>,
    /// The sequence in the file that the last `load_record` took its payload from.
    read_seq: u32,
    /// Bytes of the newest record's file, when one is known.
    len: Option<usize>,
    /// Read-twice repairs since `open` (each is one save).
    pub repairs: u32,
}

impl<F: Storage + 'static, const READ_TWICE: bool> LfsStore<F, READ_TWICE> {
    pub fn open(flash: F, skip_state: bool) -> Self {
        let mut s = LfsStore {
            m: Mounted::new(flash),
            prefs: Prefs::new(),
            drop_old_state: skip_state,
            prefs_dirty: false,
            prefs_loaded: false,
            seq: 0,
            read_seq: 0,
            newest: None,
            len: None,
            repairs: 0,
        };
        s.format_if_empty();
        s.load_prefs();
        s
    }

    /// Take the preferences on flash, unless they are in RAM already. A failed read leaves them
    /// unknown, and the next save asks again: it must not write "no preferences" over them. A
    /// preference staged meanwhile wins.
    fn load_prefs(&mut self) {
        if self.prefs_loaded {
            return;
        }
        match self.load_record() {
            Record::Good(p) => {
                let staged = core::mem::take(&mut self.prefs);
                self.prefs = decode(&p).map(|(prefs, _)| prefs).unwrap_or_default();
                for (k, v) in staged {
                    if self.prefs.contains_key(&k) || self.prefs.len() < MAX_PREFS {
                        self.prefs.insert(k, v);
                    }
                }
                self.prefs_loaded = true;
            }
            Record::Absent => self.prefs_loaded = true,
            Record::Failed => {}
        }
    }

    fn format_if_empty(&mut self) {
        if (0..READ_TRIES).any(|_| self.m.mount().is_ok()) {
            return;
        }
        let flash = self.m.raw();
        for _ in 0..3 {
            for block in 0..2 {
                let mut page = [0u8; 256];
                if flash.read(block * F::BLOCK_SIZE, &mut page).is_err() {
                    return;
                }
                let used = page.iter().rposition(|&b| b != 0xFF).map_or(0, |i| i + 1);
                if &page[8..16] == b"littlefs" && used > FORMAT_EXTENT {
                    return;
                }
            }
        }
        let _ = Filesystem::format(flash);
    }

    /// One read of a file, with its sequence.
    /// One read of a file. `each` gets its bytes; they are good only if the result is.
    fn read_file(&mut self, at: &Path, each: &mut dyn FnMut(usize, &[u8])) -> Read {
        match self.m.mount().and_then(|fs| stream(fs, at, each)) {
            Ok((len, Some((seq, crc)))) => Read::Good { seq, crc, len },
            Err(Error::NO_SUCH_ENTRY) => Read::Absent,
            _ => {
                self.m.fs = None;
                Read::Failed
            }
        }
    }

    fn read_retry(&mut self, at: &Path) -> Read {
        (0..READ_TRIES)
            .map(|_| self.read_file(at, &mut |_, _| {}))
            .find(|r| *r != Read::Failed)
            .unwrap_or(Read::Failed)
    }

    /// Both copies, read once each on a fresh mount.
    fn read_both(&mut self) -> [Read; 2] {
        self.m.fs = None;
        [0, 1].map(|i| self.read_file(STATE[i], &mut |_, _| {}))
    }

    /// The payload of a file, if it reads as `want` within `READ_TRIES`.
    fn fetch(&mut self, at: &Path, want: Read) -> Option<Vec<u8>> {
        let Read::Good { len, .. } = want else {
            return None;
        };
        let mut out = Vec::new();
        out.try_reserve_exact(len - HEAD).ok()?;
        for _ in 0..READ_TRIES {
            out.clear();
            let got = self.read_file(at, &mut |at, b| {
                let b = &b[HEAD.saturating_sub(at).min(b.len())..];
                // A read of another length must not grow the buffer; it fails the check below.
                if out.len() + b.len() <= out.capacity() {
                    out.extend_from_slice(b);
                }
            });
            if got == want {
                return Some(out);
            }
        }
        None
    }

    /// The saved record, as this store reads it.
    pub fn load_record(&mut self) -> Record {
        let mut reads = self.read_both();
        let mut unsteady = [false; 2];
        let again = if READ_TWICE { Some(self.read_both()) } else { None };
        for i in 0..2 {
            let mut more = again.map(|a| a[i]);
            if reads[i] == Read::Failed && more.is_none_or(|m| m == Read::Failed) {
                more = Some(self.read_retry(STATE[i]));
            }
            if let Some(m) = more {
                unsteady[i] = m != reads[i];
                if m.newer_than(&reads[i]) {
                    reads[i] = m;
                }
            }
        }
        let best = if reads[1].newer_than(&reads[0]) { 1 } else { 0 };
        let top_seq = match reads[best] {
            Read::Good { seq, .. } => Some(seq),
            _ => None,
        };
        for i in [best, 1 - best] {
            let Read::Good { seq, len, .. } = reads[i] else {
                continue;
            };
            let Some(p) = self.fetch(STATE[i], reads[i]) else {
                reads[i] = Read::Failed;
                continue;
            };
            self.newest = Some(i);
            self.read_seq = seq;
            // Past the other copy too, if that one read good and then could not be fetched.
            self.seq = if i == best { seq } else { top_seq.unwrap_or(seq) };
            self.len = Some(len);
            if READ_TWICE && unsteady[i] {
                // Written to the other directory: the weak copy stays as it is.
                self.repairs += 1;
                let _ = self.save(&p);
            }
            return Record::Good(p);
        }
        if !reads.contains(&Read::Failed) {
            return Record::Absent;
        }
        // A copy that cannot be read now may read later: the next save must beat it.
        if self.newest.is_none() {
            self.seq = UNREAD_SEQ;
        }
        Record::Failed
    }

    /// RAM: none beyond `payload` and small buffers (docs/CONTRACTS.md §18, the save headroom rule).
    fn save(&mut self, payload: &[u8]) -> Result<(), StoreError> {
        if payload.len() > MAX_PAYLOAD {
            return Err(StoreError::TooLarge);
        }
        let to = self.newest.map_or(0, |n| 1 - n);
        let seq = self.seq.wrapping_add(1);
        let head = header(seq, payload);
        let mut done = false;
        for _ in 0..SAVE_TRIES {
            let r = self.m.mount().and_then(|fs| {
                match fs.create_dir(DIR[to]) {
                    Ok(()) | Err(Error::ENTRY_ALREADY_EXISTED) => {}
                    Err(e) => return Err(e),
                }
                File::create_and_then(fs, TMP[to], |f| {
                    f.write_all(&head)?;
                    f.write_all(payload)
                })
            });
            if r.is_ok() && self.reads_back(TMP[to], &head, payload) {
                let r = self.m.mount().and_then(|fs| fs.rename(TMP[to], STATE[to]));
                if r.is_ok() && self.reads_back(STATE[to], &head, payload) {
                    done = true;
                    break;
                }
            }
            self.m.fs = None;
            if matches!(r, Err(Error::NO_SPACE)) {
                self.collect();
            }
        }
        // A rename may have taken effect while its read-back failed: a save that shows is a save.
        if done || (0..READ_TRIES).any(|_| self.reads_back(STATE[to], &head, payload)) {
            self.newest = Some(to);
            self.len = Some(HEAD + payload.len());
            self.seq = seq;
            return Ok(());
        }
        Err(StoreError::Flash)
    }

    /// The file holds `head` and `payload`, read on a fresh mount (so not from littlefs's caches).
    fn reads_back(&mut self, at: &Path, head: &[u8; HEAD], payload: &[u8]) -> bool {
        self.m.fs = None;
        let mut same = true;
        let got = self.read_file(at, &mut |at, b| {
            let h = HEAD.saturating_sub(at).min(b.len());
            same &= h == 0 || head.get(at..at + h) == Some(&b[..h]);
            let from = (at + h).saturating_sub(HEAD);
            same &= payload.get(from..from + b.len() - h) == Some(&b[h..]);
        });
        same && matches!(got, Read::Good { len, .. } if len == HEAD + payload.len())
    }

    pub fn load_state(&mut self) -> Option<Vec<u8>> {
        self.current_state().filter(|s| !s.is_empty())
    }

    /// The state on flash (empty: none saved, or skipped); `None` when it cannot be read.
    fn current_state(&mut self) -> Option<Vec<u8>> {
        if self.drop_old_state {
            return Some(Vec::new());
        }
        match self.load_record() {
            Record::Good(mut p) => {
                // In place: no second copy of the state.
                let state = decode(&p).map(|(_, s)| s.len())?;
                p.drain(..p.len() - state);
                Some(p)
            }
            Record::Absent => Some(Vec::new()),
            Record::Failed => None,
        }
    }

    pub fn save_state(&mut self, bytes: &[u8]) -> Result<(), StoreError> {
        self.load_prefs();
        let r = self.save(&encode(&self.prefs, bytes));
        if r.is_ok() {
            self.drop_old_state = false;
            self.prefs_dirty = false;
            self.prefs_loaded = true;
        }
        r
    }

    pub fn pref_get(&self, key: &str) -> Option<u32> {
        self.prefs.get(key).copied()
    }

    pub fn pref_stage(&mut self, key: &str, value: u32) -> Result<(), StoreError> {
        if key.len() > MAX_KEY_LEN {
            return Err(StoreError::KeyTooLong);
        }
        if !self.prefs.contains_key(key) && self.prefs.len() >= MAX_PREFS {
            return Err(StoreError::TooManyPrefs);
        }
        if self.prefs.get(key) != Some(&value) {
            self.prefs.insert(String::from(key), value);
            self.prefs_dirty = true;
        }
        Ok(())
    }

    pub fn prefs_dirty(&self) -> bool {
        self.prefs_dirty
    }

    pub fn flush_prefs(&mut self) -> Result<(), StoreError> {
        if !core::mem::take(&mut self.prefs_dirty) {
            return Ok(());
        }
        self.load_prefs();
        // An unreadable state is refused, not replaced by "no state": a later read may pass.
        let state = self.current_state().ok_or(StoreError::Flash)?;
        self.save(&encode(&self.prefs, &state))
    }

    pub fn pref_set(&mut self, key: &str, value: u32) -> Result<(), StoreError> {
        self.pref_stage(key, value)?;
        self.flush_prefs()
    }
}

impl<F: Storage + 'static, const READ_TWICE: bool> LfsStore<F, READ_TWICE> {
    pub fn into_flash(self) -> F {
        self.m.into_flash()
    }

    /// Bytes the newest record's file holds, and what is left of the region.
    pub fn storage(&self) -> Option<(u32, u32)> {
        let used = self.len?;
        Some((used as u32, (REGION - used) as u32))
    }
}

/// The `fw1-savestorm` weak-bit check (PPL1-T2, CADR-0059 decision 4).
#[cfg(any(test, feature = "fw1-savestorm"))]
impl<F: Storage + 'static, const READ_TWICE: bool> LfsStore<F, READ_TWICE> {
    /// `load_state`, plus the bytes of the file it came from (header, envelope, state).
    pub fn load_state_accepted(&mut self) -> Option<(Vec<u8>, Vec<u8>)> {
        if self.drop_old_state {
            return None;
        }
        let Record::Good(p) = self.load_record() else {
            return None;
        };
        let state = decode(&p).map(|(_, s)| s.to_vec()).unwrap_or_default();
        (!state.is_empty()).then(|| (state, [&header(self.read_seq, &p)[..], &p].concat()))
    }

    /// The newest copy's file again, as it reads on a fresh mount, unchecked. Empty if littlefs
    /// cannot read it.
    pub fn reread(&mut self) -> Vec<u8> {
        self.m.fs = None;
        let at = STATE[self.newest.unwrap_or(0)];
        let mut out = Vec::new();
        let r = self
            .m
            .mount()
            .and_then(|fs| stream(fs, at, &mut |_, b| out.extend_from_slice(b)));
        if r.is_err() {
            self.m.fs = None;
            out.clear();
        }
        out
    }
}

#[cfg(all(test, not(target_os = "none")))]
mod tests {
    use super::*;
    use crate::savestorm as ss;
    use apps::{CALCULATOR, app_blocks, apps_limit, store_fits};
    use calc_core::services::{STORE_KEY_MAX, STORE_VALUE_MAX, SaveError, StoreWrite};
    use alloc::format;
    use alloc::vec;
    use littlefs2::consts::{U4, U256};

    /// Flash in RAM: programs clear bits, erases set them. `erases` counts.
    #[derive(Clone)]
    struct Ram {
        mem: Vec<u8>,
        erases: usize,
        programs: usize,
    }

    impl Ram {
        fn new() -> Self {
            Ram { mem: vec![0xFF; REGION], erases: 0, programs: 0 }
        }
    }

    impl Storage for Ram {
        const READ_SIZE: usize = 16;
        const WRITE_SIZE: usize = 16;
        const BLOCK_SIZE: usize = BLOCK;
        const BLOCK_COUNT: usize = BLOCKS;
        const BLOCK_CYCLES: isize = 500;
        type CACHE_SIZE = U256;
        type LOOKAHEAD_SIZE = U4;
        fn read(&mut self, off: usize, buf: &mut [u8]) -> Result<usize, Error> {
            buf.copy_from_slice(&self.mem[off..off + buf.len()]);
            Ok(buf.len())
        }
        fn write(&mut self, off: usize, data: &[u8]) -> Result<usize, Error> {
            self.programs += 1;
            for (m, d) in self.mem[off..].iter_mut().zip(data) {
                *m &= d;
            }
            Ok(data.len())
        }
        fn erase(&mut self, off: usize, len: usize) -> Result<usize, Error> {
            self.erases += 1;
            self.mem[off..off + len].fill(0xFF);
            Ok(len)
        }
    }

    type S = LfsStore<Ram, false>;

    fn reopen(s: S, skip: bool) -> S {
        S::open(s.into_flash(), skip)
    }

    /// A file with any byte changed, cut short or one byte longer is a failed read.
    #[test]
    fn a_file_that_fails_its_own_check_is_not_data() {
        let good = [&header(5, b"payload")[..], b"payload"].concat();
        let mut files = vec![[&good[..], &[0]].concat()];
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 1;
            files.push(bad);
            files.push(good[..i].to_vec());
        }
        let mut s = S::open(Ram::new(), false);
        let mut read = |f: &[u8]| {
            let fs = s.m.mount().unwrap();
            let _ = fs.create_dir(DIR[0]);
            fs.write(STATE[0], f).unwrap();
            s.load_record()
        };
        assert_eq!(read(&good), Record::Good(b"payload".to_vec()));
        for (i, f) in files.iter().enumerate() {
            assert_eq!(read(f), Record::Failed, "file {i}");
        }
    }

    /// The streamed check across the 256-byte buffer, for every length around it.
    #[test]
    fn every_length_round_trips() {
        let mut s = S::open(Ram::new(), false);
        for n in (1..20).chain(230..270).chain(490..530).chain([4095, 4096, 4097]) {
            let state: Vec<u8> = (0..n).map(|i| (i * 7 + n) as u8).collect();
            s.save_state(&state).unwrap();
            assert_eq!(s.load_state().as_ref(), Some(&state), "length {n}");
        }
    }

    #[test]
    fn prefs_and_state_survive_a_reboot_and_do_not_disturb_each_other() {
        let mut s = S::open(Ram::new(), false);
        assert_eq!(s.load_state(), None);
        s.pref_set("menu_line_style", 2).unwrap();
        assert_eq!(s.load_state(), None, "a pref alone is no state");
        assert_eq!(s.load_state_accepted(), None);
        s.save_state(b"snapshot one").unwrap();
        s.pref_set("menu_line_style", 1).unwrap();
        s.pref_set("other", 7).unwrap();
        s.save_state(b"snapshot two").unwrap();
        let mut s = reopen(s, false);
        assert_eq!(s.load_state().as_deref(), Some(&b"snapshot two"[..]));
        assert_eq!(s.pref_get("menu_line_style"), Some(1));
        assert_eq!(s.pref_get("other"), Some(7));
        assert_eq!(s.pref_get("missing"), None);
    }

    #[test]
    fn staged_prefs_write_once_on_flush_or_ride_along_with_a_state_save() {
        let mut s = S::open(Ram::new(), false);
        s.save_state(b"state").unwrap();
        let seq = s.seq;
        for v in 0..10 {
            s.pref_stage("k", v).unwrap();
        }
        assert_eq!((s.pref_get("k"), s.prefs_dirty(), s.seq), (Some(9), true, seq));
        s.flush_prefs().unwrap();
        assert_eq!((s.prefs_dirty(), s.seq), (false, seq + 1), "one write for ten changes");
        s.flush_prefs().unwrap();
        s.pref_set("k", 9).unwrap();
        assert_eq!(s.seq, seq + 1, "clean, or the same value: no write");
        s.pref_stage("k", 3).unwrap();
        s.save_state(b"state 2").unwrap();
        assert!(!s.prefs_dirty());
        let mut s = reopen(s, false);
        assert_eq!(s.pref_get("k"), Some(3));
        assert_eq!(s.load_state().as_deref(), Some(&b"state 2"[..]));
        // Power lost before the flush: the staged value is simply not there.
        s.pref_stage("k", 4).unwrap();
        assert_eq!(reopen(s, false).pref_get("k"), Some(3));
    }

    #[test]
    fn limits_are_enforced() {
        let mut s = S::open(Ram::new(), false);
        assert_eq!(s.pref_set(&"k".repeat(MAX_KEY_LEN + 1), 1), Err(StoreError::KeyTooLong));
        for i in 0..MAX_PREFS {
            s.pref_set(&format!("k{i}"), 1).unwrap();
        }
        assert_eq!(s.pref_set("one more", 1), Err(StoreError::TooManyPrefs));
        s.pref_set("k0", 5).unwrap(); // an existing key still changes
        assert_eq!(s.pref_get("k0"), Some(5));
    }

    /// The largest record fits over and over: two copies, a temporary file, full preferences.
    #[test]
    fn a_max_size_snapshot_always_fits() {
        let mut s = S::open(Ram::new(), false);
        for i in 0..MAX_PREFS {
            s.pref_set(&format!("{:0>w$}", i, w = MAX_KEY_LEN), 1).unwrap();
        }
        for n in 0..20u8 {
            let big = vec![n; 32 * 1024];
            s.save_state(&big).unwrap();
            assert_eq!(s.load_state(), Some(big));
        }
        assert_eq!(s.save_state(&vec![7; MAX_PAYLOAD]), Err(StoreError::TooLarge));
        assert_eq!(reopen(s, false).load_state(), Some(vec![19; 32 * 1024]));
    }

    #[test]
    fn skipping_the_state_keeps_the_prefs_and_never_resurrects_it() {
        let mut s = S::open(Ram::new(), false);
        s.pref_set("k", 4).unwrap();
        s.save_state(b"poison").unwrap();
        let mut s = reopen(s, true);
        assert_eq!(s.load_state(), None);
        assert_eq!(s.load_state_accepted(), None, "skipped for the save storm too");
        assert_eq!(s.pref_get("k"), Some(4));
        s.pref_set("k", 5).unwrap();
        assert_eq!(s.load_state(), None, "a pref change must not carry the old state");
        let mut s = reopen(s, false);
        assert_eq!(s.load_state(), None, "and the newest record is without it");
        assert_eq!(s.pref_get("k"), Some(5));
    }

    #[test]
    fn storage_reports_the_newest_record() {
        let mut s = S::open(Ram::new(), false);
        assert_eq!(s.storage(), None);
        s.save_state(&[1; 300]).unwrap();
        let used = (HEAD + 2 + 300) as u32;
        assert_eq!(s.storage(), Some((used, REGION as u32 - used)));
        assert_eq!(reopen(s, false).storage(), Some((used, REGION as u32 - used)));
    }

    /// Booting writes nothing on a part that has a store (read once and read twice).
    #[test]
    fn opening_a_store_never_writes() {
        let mut s = S::open(Ram::new(), false);
        s.save_state(&[5; 3000]).unwrap();
        s.save_state(&[6; 3000]).unwrap();
        let f = s.into_flash();
        let before = (f.erases, f.programs);
        let mut t = LfsStore::<_, true>::open(f, false);
        assert_eq!(t.load_state(), Some(vec![6; 3000]));
        let f = t.into_flash();
        assert_eq!((f.erases, f.programs), before);
        let f = S::open(f, false).into_flash();
        assert_eq!((f.erases, f.programs), before);
    }

    /// A part with other data in the region (an old journal, another program) starts clean.
    #[test]
    fn a_foreign_part_is_formatted() {
        let mut f = Ram::new();
        f.mem.iter_mut().enumerate().for_each(|(i, b)| *b = (i * 31) as u8);
        let mut s = S::open(f, false);
        assert_eq!(s.load_state(), None);
        s.save_state(b"hello").unwrap();
        assert_eq!(reopen(s, false).load_state().as_deref(), Some(&b"hello"[..]));
    }

    /// The save-storm loop's data path: save through the real store, reboot, load, read again.
    #[test]
    fn storm_through_the_real_store_and_the_weak_check() {
        let mut s = S::open(Ram::new(), false);
        assert!(s.load_state_accepted().is_none(), "LOAD none on empty flash");
        for n in 1..=20 {
            s.save_state(&ss::state(n)).unwrap();
        }
        let mut s = reopen(s, false);
        let (st, acc) = s.load_state_accepted().unwrap();
        assert_eq!(Some(st.clone()), s.load_state());
        assert_eq!(ss::counter(&st), Some(20));
        assert!(ss::is_storm_state(&st));
        // The accepted bytes: header plus the envelope (tag, 0 prefs) plus the state.
        assert_eq!(acc.len(), HEAD + 2 + st.len());
        assert_eq!(&acc[HEAD + 2..], &st[..]);
        let reads: Vec<Vec<u8>> = (0..ss::WEAK_READS).map(|_| s.reread()).collect();
        assert_eq!(ss::weak_count(&acc, &reads), 0);
        // A bit that reads differently in the file (as a weak bit would) is counted.
        let mut f = s.into_flash();
        let at = f.mem.windows(64).position(|w| w == &acc[..64]).expect("on flash");
        f.mem[at + 100] ^= 0x04;
        let mut s2 = S::open(f, false);
        s2.newest = Some(if s2.newest == Some(0) { 1 } else { 0 });
        assert_eq!(ss::weak_count(&acc, [s2.reread()]), 1);
        // And the load no longer accepts that copy: it falls back to the one before.
        let (st2, _) = s2.load_state_accepted().unwrap();
        assert_eq!(ss::counter(&st2), Some(19));
    }

    // ---- the apps' saves (Services v4) ----

    fn put(key: &str, v: &[u8]) -> Result<StoreWrite, SaveError> {
        Ok(StoreWrite { key: String::from(key), value: Some(v.to_vec()) })
    }

    fn del(key: &str) -> Result<StoreWrite, SaveError> {
        Ok(StoreWrite { key: String::from(key), value: None })
    }

    fn commit(s: &mut S, app: &str, w: Vec<Result<StoreWrite, SaveError>>) -> Result<(), SaveError> {
        s.app_commit(app, &mut w.into_iter())
    }

    const SNAKE: &str = "plisp/snake";

    #[test]
    fn app_values_survive_a_reboot_and_apps_do_not_see_each_other() {
        for (app, other) in [(SNAKE, CALCULATOR), (CALCULATOR, SNAKE)] {
            let mut s = S::open(Ram::new(), false);
            assert_eq!(s.app_get(app, "k"), None);
            commit(&mut s, app, vec![put("k", b"1"), put("j", &[7; 5000]), put("k", b"2")]).unwrap();
            commit(&mut s, other, vec![put("k", b"3")]).unwrap();
            s.save_state(b"the calculator's record").unwrap();
            let mut s = reopen(s, false);
            assert_eq!(s.app_get(app, "k").as_deref(), Some(&b"2"[..]), "the last one wins");
            assert_eq!(s.app_get(app, "j"), Some(vec![7; 5000]));
            assert_eq!(s.app_get(other, "k").as_deref(), Some(&b"3"[..]));
            assert_eq!(s.app_get(other, "j"), None);
            commit(&mut s, app, vec![del("j"), put("e", b"")]).unwrap();
            let mut s = reopen(s, false);
            assert_eq!(s.app_get(app, "j"), None);
            assert_eq!(s.app_get(app, "e").as_deref(), Some(&b""[..]));
            assert_eq!(s.app_get(app, "k").as_deref(), Some(&b"2"[..]), "kept");
            assert_eq!(s.load_state().as_deref(), Some(&b"the calculator's record"[..]));
        }
    }

    #[test]
    fn a_refused_commit_changes_nothing() {
        for app in [SNAKE, CALCULATOR] {
            let mut s = S::open(Ram::new(), false);
            commit(&mut s, app, vec![put("k", b"old"), put("j", &[1; 3000])]).unwrap();
            let long = "n".repeat(STORE_KEY_MAX + 1);
            for (w, why) in [
                (vec![put("k", b"9"), Err(SaveError::NoMemory)], SaveError::NoMemory),
                (vec![Err(SaveError::NoMemory)], SaveError::NoMemory),
                (vec![put("k", b"9"), put("j", &[0; STORE_VALUE_MAX + 1])], SaveError::TooBig),
                (vec![del("j"), put(&long, b"")], SaveError::TooBig),
            ] {
                assert_eq!(commit(&mut s, app, w), Err(why));
                assert_eq!(s.app_get(app, "k").as_deref(), Some(&b"old"[..]));
                assert_eq!(s.app_get(app, "j"), Some(vec![1; 3000]));
                s = reopen(s, false);
                assert_eq!(s.app_get(app, "j"), Some(vec![1; 3000]));
            }
            let f = s.into_flash();
            let before = f.programs;
            let mut s = S::open(f, false);
            assert_eq!(commit(&mut s, app, vec![]), Ok(()));
            assert_eq!(s.into_flash().programs, before, "no writes: nothing written");
        }
    }

    #[test]
    fn odd_app_ids_are_names_of_their_own() {
        let ids = ["a", "A", "a/b", "a%2Fb", ".", "..", "a.b", "é", &"z/".repeat(32)];
        let mut s = S::open(Ram::new(), false);
        for (i, id) in ids.iter().enumerate() {
            commit(&mut s, id, vec![put("k", &[i as u8])]).unwrap();
        }
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(s.app_get(id, "k"), Some(vec![i as u8]), "{id}");
        }
        assert_eq!(commit(&mut s, "", vec![put("k", b"")]), Err(SaveError::TooBig));
        assert_eq!(commit(&mut s, &"z".repeat(65), vec![put("k", b"")]), Err(SaveError::TooBig));
    }

    /// The Calculator's largest commit, over and over, and its old record beside it.
    #[test]
    fn the_calculator_always_has_room_when_the_apps_are_full() {
        let mut s = S::open(Ram::new(), false);
        let mut apps = 0;
        let full = loop {
            let app = format!("game/{apps}");
            match commit(&mut s, &app, vec![put("a", &[1; STORE_VALUE_MAX]), put("b", &[2; 9000])]) {
                Ok(()) => apps += 1,
                Err(e) => break e,
            }
        };
        assert_eq!(full, SaveError::NoSpace);
        let each = app_blocks([STORE_VALUE_MAX, 9000].into_iter());
        assert!(apps >= apps_limit(BLOCKS) / each, "the installer's number holds");
        for n in 0..12u8 {
            let w = vec![put("calc/save", &[n; 24 * 1024]), put("session", &[n; 20 * 1024])];
            commit(&mut s, CALCULATOR, w).unwrap();
            s.save_state(&vec![n; 32 * 1024]).unwrap();
            // A full store still takes a new value of an app's own, in place of the old one.
            commit(&mut s, "game/0", vec![put("a", &[n; STORE_VALUE_MAX])]).unwrap();
        }
        let mut s = reopen(s, false);
        assert_eq!(s.app_get(CALCULATOR, "calc/save"), Some(vec![11; 24 * 1024]));
        assert_eq!(s.app_get(CALCULATOR, "session"), Some(vec![11; 20 * 1024]));
        assert_eq!(s.app_get("game/0", "a"), Some(vec![11; STORE_VALUE_MAX]));
        assert_eq!(s.app_get("game/0", "b"), Some(vec![2; 9000]));
        assert_eq!(s.load_state(), Some(vec![11; 32 * 1024]));
    }

    /// WS-FW-12: the installer's check with `calc_core::install::refusal`, on this device's numbers.
    #[test]
    fn the_install_check_refuses_an_app_that_does_not_fit() {
        use calc_core::install::{refusal, Device, Needs, APP_HEAP_KB};
        let caps = |n: usize| (0..n).map(|i| (format!("k{i}"), STORE_VALUE_MAX)).collect::<Vec<_>>();
        let full = caps(8); // 256 KB, the most one app may declare
        let each = app_blocks(full.iter().map(|c| c.1));
        let room = apps_limit(BLOCKS);
        assert!(store_fits(&full, 0) && store_fits(&full, room - each));
        assert!(!store_fits(&full, room - each + 1));
        assert!(store_fits(&[(String::from("score"), 16)], room - 2), "a high score: 2 blocks");
        let others = room - each + 1;
        let fits = move |c: &[(String, usize)]| Some(store_fits(c, others));
        let names: Vec<String> = Vec::new();
        let d = Device { names: &names, app_heap_kb: APP_HEAP_KB, store_fits: &fits };
        let n = Needs { store: full, ..Needs::default() };
        assert!(refusal(&n, &d).is_some());
        let n = Needs { store: caps(1), ..Needs::default() };
        assert_eq!(refusal(&n, &d), None);
    }

    /// `app_blocks` is never less than what the app takes.
    #[test]
    fn the_installers_number_covers_what_littlefs_takes() {
        for sizes in [
            vec![16],
            vec![0; 20],
            vec![200; 30],
            vec![16; 100],
            vec![241, 240, 4096, 4084, 4083],
            vec![STORE_VALUE_MAX; 4],
            vec![2000; 25],
        ] {
            let mut s = S::open(Ram::new(), false);
            commit(&mut s, "warm/up", vec![put("k", b"1")]).unwrap();
            let used = |s: &mut S| BLOCKS - s.m.mount().unwrap().available_blocks().unwrap();
            let before = used(&mut s);
            let keys: Vec<_> = sizes.iter().enumerate().map(|(i, n)| put(&format!("app/key-{i}"), &vec![1; *n])).collect();
            commit(&mut s, "x/y", keys).unwrap();
            let took = used(&mut s) - before;
            let said = app_blocks(sizes.iter().copied());
            assert!(took <= said, "{sizes:?}: {took} blocks, said {said}");
        }
        assert_eq!(app_blocks([16].into_iter()), 2);
    }

    #[test]
    fn what_a_cut_commit_left_behind_is_removed() {
        let mut s = S::open(Ram::new(), false);
        commit(&mut s, SNAKE, vec![put("k", &[1; 6000])]).unwrap();
        let free = |s: &mut S| s.m.mount().unwrap().available_blocks().unwrap();
        let clean = free(&mut s);
        let fs = s.m.mount().unwrap();
        fs.write(path!("/p/plisp%2Fsnake/v1"), &[0; 20_000]).unwrap();
        fs.write(path!("/p/plisp%2Fsnake/n"), &[0; 20_000]).unwrap();
        assert!(free(&mut s) < clean - 8);
        s.collect();
        assert_eq!(free(&mut s), clean);
        assert_eq!(s.app_get(SNAKE, "k"), Some(vec![1; 6000]));
    }

    /// One damaged byte: another app's value reads as missing, the Calculator's older copy stands, whole.
    #[test]
    fn a_damaged_value_is_missing_or_the_older_copy() {
        let mut s = S::open(Ram::new(), false);
        commit(&mut s, SNAKE, vec![put("k", &[0xA5; 3000]), put("j", b"fine")]).unwrap();
        let mut f = s.into_flash();
        let at = f.mem.windows(64).position(|w| w == [0xA5; 64]).unwrap();
        f.mem[at + 30] = 0;
        let mut s = S::open(f, false);
        assert_eq!(s.app_get(SNAKE, "k"), None);
        assert_eq!(s.app_get(SNAKE, "j").as_deref(), Some(&b"fine"[..]));

        let mut s = S::open(Ram::new(), false);
        for n in [0x11u8, 0x22] {
            commit(&mut s, CALCULATOR, vec![put("calc/save", &[n; 3000]), put("session", &[n; 2000])]).unwrap();
        }
        let mut f = s.into_flash();
        let at = f.mem.windows(1500).position(|w| w == [0x22; 1500]).unwrap();
        f.mem[at + 30] = 0;
        let mut s = S::open(f, false);
        assert_eq!(s.app_get(CALCULATOR, "calc/save"), Some(vec![0x11; 3000]));
        assert_eq!(s.app_get(CALCULATOR, "session"), Some(vec![0x11; 2000]), "both of one commit");
        commit(&mut s, CALCULATOR, vec![put("session", b"new")]).unwrap();
        let mut s = reopen(s, false);
        assert_eq!(s.app_get(CALCULATOR, "calc/save"), Some(vec![0x11; 3000]));
        assert_eq!(s.app_get(CALCULATOR, "session").as_deref(), Some(&b"new"[..]));
    }
}
