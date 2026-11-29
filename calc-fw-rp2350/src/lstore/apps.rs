//! The apps' saves: `store_get` and `store_commit` of Services v4 (CADR-0118, WS-FW-7), in the same
//! littlefs as the Calculator's record.
//!
//! - **Files.** An app's folder is `/p/<app>` (its id escaped). A value is a file `v<slot>`, in a slot that
//!   the list of the app does not name; the list `m` has the app's keys, each with its slot, length and CRC.
//!   Every file has `lstore`'s header, so it checks itself.
//! - **A commit is one rename.** It writes the new values beside the old ones, reads each back, writes
//!   the new list as `n`, reads it back, renames it over `m` and reads that back. A cut before the
//!   rename leaves the old list and its values; after it, the new ones. Slots that no list names are
//!   removed after the commit and before the next one. `/r` names the app of the last commit, so a cut
//!   commit's files are removed before another app commits, and when the store is full (`collect`).
//! - **No directory is ever listed.** littlefs2 panics on an entry whose type reads wrong (a weak bit after
//!   a late cut), so names are known, not read.
//! - **The Calculator has two copies** (WS-FW-7 item 4): `/p/…` and `/q/…`, each whole, in metadata pairs
//!   of their own. A commit goes to the older one, and copies the values it does not change. The reader
//!   takes the newer copy whose values all check, so the keys of one commit stay together.
//! - **Another app has one copy**, with the checks. A value that does not check after `READ_TRIES` reads
//!   as missing.
//! - **Space.** An app's commit leaves free what the Calculator does not use yet of its `CALC_BLOCKS`, at
//!   every moment, and `STAGING_BLOCKS` more when it is done; else it is `NoSpace`.
//! - **RAM:** the one value that the caller hands over, or that is read; the lists; small buffers.
use super::*;
use alloc::format;
use calc_core::services::{STORE_KEY_MAX, STORE_VALUE_MAX, SaveError, StoreWrite};
use littlefs2::path::PathBuf;

/// The app whose keys have two copies.
pub const CALCULATOR: &str = "system/calculator";
/// Blocks kept for the Calculator: its old record (two copies and a temporary file, 33), its two keys
/// in two copies (15 each), the roots (4), and some for wear.
pub const CALC_BLOCKS: usize = 76;
/// The part of `CALC_BLOCKS` that is always in use: `/`, `/a`, `/b`, `/p`, `/q`.
const ROOT_BLOCKS: usize = 10;
/// Blocks kept free to stage a commit beside what it replaces: three values of
/// 32 KB. A commit larger than the free space is `NoSpace`, whatever `apps_limit` says.
pub const STAGING_BLOCKS: usize = 34;
/// What littlefs keeps in a folder's own block and not in blocks of the file (its cache size).
const INLINE_MAX: usize = 256;

/// The blocks of a value's file: at most 12 bytes of each are pointers.
fn file_blocks(len: usize) -> usize {
    match len + HEAD {
        n if n <= INLINE_MAX => 0,
        n => n.div_ceil(BLOCK - 12),
    }
}

/// The blocks that an app with values of these sizes takes: the installer's number (WS-FW-7 item 3). A
/// 16-byte high score takes 2: its folder.
pub fn app_blocks(values: impl Iterator<Item = usize>) -> usize {
    let (mut blocks, mut inline, mut keys) = (0, 0, 0);
    for len in values {
        keys += 1;
        let n = file_blocks(len);
        if n == 0 {
            inline += len + HEAD + 32; // its name and tags
        } else {
            blocks += n;
            inline += 64;
        }
    }
    // The list, with keys of the longest name.
    let list = HEAD + keys * (15 + STORE_KEY_MAX);
    if list > INLINE_MAX {
        blocks += list.div_ceil(BLOCK - 12);
    }
    // A folder is a pair of blocks, and splits when it is about half full. The list is in it twice.
    blocks + 2 * (1 + inline / (BLOCK / 4))
}

/// The most blocks that all apps but the Calculator may take together, on a part of `total` blocks.
pub fn apps_limit(total: usize) -> usize {
    total.saturating_sub(CALC_BLOCKS + STAGING_BLOCKS)
}

/// `store_fits` of `calc_core::install::Device` (WS-FW-12): whether an app with these caps fits
/// beside `others`, the `app_blocks` of every other app the device keeps (the installer counts
/// them: the store does not list its folders). The Calculator's own keys are not an app here.
pub fn store_fits(caps: &[(String, usize)], others: usize) -> bool {
    others.saturating_add(app_blocks(caps.iter().map(|(_, cap)| *cap))) <= apps_limit(BLOCKS)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    key: String,
    /// The commit that wrote it.
    seq: u32,
    slot: u16,
    len: u32,
    crc: u32,
}

#[derive(Debug, Clone, Default)]
struct List {
    /// Goes up by one each commit; 0 = no list.
    generation: u32,
    entries: Vec<Entry>,
}

impl List {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for e in &self.entries {
            out.push(e.key.len() as u8);
            out.extend_from_slice(e.key.as_bytes());
            out.extend_from_slice(&e.seq.to_le_bytes());
            out.extend_from_slice(&e.slot.to_le_bytes());
            out.extend_from_slice(&e.len.to_le_bytes());
            out.extend_from_slice(&e.crc.to_le_bytes());
        }
        out
    }

    fn decode(generation: u32, mut b: &[u8]) -> Option<List> {
        let mut entries = Vec::new();
        while let Some((&n, rest)) = b.split_first() {
            let (key, rest) = rest.split_at_checked(n as usize)?;
            let (f, rest) = rest.split_at_checked(14)?;
            let word = |i: usize| u32::from_le_bytes([f[i], f[i + 1], f[i + 2], f[i + 3]]);
            entries.push(Entry {
                key: String::from(core::str::from_utf8(key).ok()?),
                seq: word(0),
                slot: u16::from_le_bytes([f[4], f[5]]),
                len: word(6),
                crc: word(10),
            });
            b = rest;
        }
        Some(List { generation, entries })
    }
}

/// The app's id as a file name: what is not a lower-case letter, a digit, `.`, `-` or `_` is `%XX`.
fn escape(app: &str) -> Option<String> {
    if app.is_empty() || app.len() > 64 {
        return None;
    }
    let mut out = String::new();
    for b in app.bytes() {
        match b {
            b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    // `.` and `..` are littlefs's own.
    if out.bytes().all(|b| b == b'.') {
        out = out.replace('.', "%2E");
    }
    Some(out)
}

fn pb(s: &str) -> Result<PathBuf, SaveError> {
    PathBuf::try_from(s).map_err(|_| SaveError::TooBig)
}

fn value_path(dir: &str, slot: u16) -> String {
    format!("{dir}/v{slot}")
}

const ROOT: [&str; 2] = ["/p", "/q"];
const LIST: &str = "m";
const LIST_TMP: &str = "n";
/// The name of the app of the last commit (not the Calculator).
const LAST: &str = "/r";
/// A clean goes this many slots past the last one it found.
const SLOT_GAP: u16 = 16;

/// The contract's limits on one write.
fn fits(w: &StoreWrite) -> Result<(), SaveError> {
    let len = w.value.as_ref().map_or(0, |v| v.len());
    if w.key.len() > STORE_KEY_MAX || len > STORE_VALUE_MAX {
        return Err(SaveError::TooBig);
    }
    Ok(())
}

/// How a write failed.
fn reason(e: Error) -> SaveError {
    match e {
        Error::NO_SPACE => SaveError::NoSpace,
        _ => SaveError::Failed,
    }
}

impl<F: Storage + 'static, const READ_TWICE: bool> LfsStore<F, READ_TWICE> {
    /// The value of `key` of `app`, or `None`: there is none, or it does not check.
    pub fn app_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        let name = escape(app)?;
        let (side, list) = self.current(app, &name)?;
        let e = list.entries.iter().find(|e| e.key == key)?;
        self.value(&format!("{}/{name}", ROOT[side]), e)
    }

    /// Commit all `writes` of `app`, or none.
    pub fn app_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<Item = Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        let name = escape(app).ok_or(SaveError::TooBig)?;
        let two = app == CALCULATOR;
        let cur = self.current(app, &name);
        let to = match &cur {
            Some((side, _)) if two => 1 - side,
            _ => 0,
        };
        let from = cur.as_ref().map(|(side, _)| format!("{}/{name}", ROOT[*side]));
        let dir = format!("{}/{name}", ROOT[to]);
        let mut list = cur.map(|(_, l)| l).unwrap_or_default();
        let old = list.entries.clone();
        // Past the other copy's too, if that one could not be used.
        let seen = (0..1 + two as usize)
            .filter_map(|i| self.list(&format!("{}/{name}", ROOT[i])))
            .map(|l| l.generation)
            .max();
        list.generation = seen.unwrap_or(0).max(list.generation) + 1;
        let generation = list.generation;

        let keep: &[Entry] = if two { &[] } else { &old };
        // A slot that is free here: not one of the old list's.
        let mut slot = 0;
        let mut first = true;
        for w in writes {
            let r = w.and_then(|w| {
                fits(&w)?;
                if first {
                    if !two {
                        self.running(&name)?;
                    }
                    self.make_dir(&dir)?;
                    // What a cut commit left, and for two copies the old copy here.
                    self.clean(&dir, keep, !two);
                    first = false;
                }
                self.stage(&dir, &mut list, keep, &mut slot, two, w)
            });
            if let Err(e) = r {
                if !first {
                    self.clean(&dir, keep, !two);
                }
                return Err(e);
            }
        }
        if first {
            return Ok(()); // no writes
        }
        let from = from.as_deref().filter(|_| two);
        // Once a rename was tried, the new list may be the one on flash: nothing it names may go.
        let mut renamed = false;
        let r = self.finish(&dir, from, &mut list, keep, &mut slot, two, &mut renamed);
        if r.is_err() && !renamed {
            self.clean(&dir, keep, !two);
        }
        r?;
        self.clean(&dir, &list.entries, true);
        debug_assert!(list.entries.iter().all(|e| !two || e.seq == generation));
        Ok(())
    }

    /// One write of a commit: the value's file and its entry.
    fn stage(
        &mut self,
        dir: &str,
        list: &mut List,
        keep: &[Entry],
        slot: &mut u16,
        two: bool,
        w: StoreWrite,
    ) -> Result<(), SaveError> {
        let len = w.value.as_ref().map_or(0, |v| v.len());
        list.entries.retain(|e| e.key != w.key);
        let Some(v) = w.value else { return Ok(()) };
        if !two && self.free()? < self.calc_spare() + file_blocks(len) + 6 {
            return Err(SaveError::NoSpace);
        }
        let (at, crc) = self.write_value(dir, list.generation, keep, slot, &v)?;
        list.entries.push(Entry { key: w.key, seq: list.generation, slot: at, len: len as u32, crc });
        Ok(())
    }

    /// Write a value in the next free slot. Gives the slot and the CRC.
    fn write_value(
        &mut self,
        dir: &str,
        seq: u32,
        keep: &[Entry],
        slot: &mut u16,
        v: &[u8],
    ) -> Result<(u16, u32), SaveError> {
        while keep.iter().any(|e| e.slot == *slot) {
            *slot += 1;
        }
        let at = *slot;
        *slot = at.checked_add(1).ok_or(SaveError::TooBig)?;
        Ok((at, self.write_file(&value_path(dir, at), seq, v)?))
    }

    /// The rest of a commit: the copied values, the space check, the list.
    #[allow(clippy::too_many_arguments)]
    fn finish(
        &mut self,
        dir: &str,
        copy_from: Option<&str>,
        list: &mut List,
        keep: &[Entry],
        slot: &mut u16,
        two: bool,
        renamed: &mut bool,
    ) -> Result<(), SaveError> {
        if let Some(from) = copy_from {
            for i in 0..list.entries.len() {
                let e = list.entries[i].clone();
                if e.seq == list.generation {
                    continue;
                }
                // A value that no longer checks reads as missing, so it is not carried.
                let value = self.value(from, &e);
                list.entries[i].len = u32::MAX;
                if let Some(v) = value {
                    let (slot, crc) = self.write_value(dir, list.generation, keep, slot, &v)?;
                    list.entries[i] = Entry { seq: list.generation, slot, crc, ..e };
                }
            }
            list.entries.retain(|e| e.len != u32::MAX);
        }
        if !two {
            let sum = |these: &[Entry], not: &[Entry]| -> usize {
                let only = these.iter().filter(|e| !not.contains(e));
                only.map(|e| file_blocks(e.len as usize)).sum()
            };
            let (gone, new) = (sum(keep, &list.entries), sum(&list.entries, keep));
            // One that does not grow the app is always let through.
            let grows = new > gone || list.entries.len() > keep.len();
            if grows && self.free()? + gone < self.calc_spare() + STAGING_BLOCKS {
                return Err(SaveError::NoSpace);
            }
        }
        let bytes = list.encode();
        if bytes.len() > STORE_VALUE_MAX {
            return Err(SaveError::TooBig);
        }
        let (tmp, at) = (format!("{dir}/{LIST_TMP}"), format!("{dir}/{LIST}"));
        let head = header(list.generation, &bytes);
        for _ in 0..SAVE_TRIES {
            if let Err(e) = self.write_file(&tmp, list.generation, &bytes) {
                if !*renamed {
                    return Err(e);
                }
                break;
            }
            *renamed = true;
            let (from, to) = (pb(&tmp)?, pb(&at)?);
            let r = self.m.mount().and_then(|fs| fs.rename(&from, &to));
            if r.is_ok() && self.reads_back(&to, &head, &bytes) {
                return Ok(());
            }
            self.m.fs = None;
        }
        // The rename may have taken effect while its read-back failed.
        let to = pb(&at)?;
        if (0..READ_TRIES).any(|_| self.reads_back(&to, &head, &bytes)) {
            return Ok(());
        }
        Err(SaveError::Failed)
    }

    /// The copy of the app's saves to read: its side and list.
    fn current(&mut self, app: &str, name: &str) -> Option<(usize, List)> {
        if app != CALCULATOR {
            return self.list(&format!("{}/{name}", ROOT[0])).map(|l| (0, l));
        }
        let mut lists: Vec<(usize, List)> = (0..2)
            .filter_map(|i| self.list(&format!("{}/{name}", ROOT[i])).map(|l| (i, l)))
            .collect();
        lists.sort_by_key(|(_, l)| core::cmp::Reverse(l.generation));
        for (i, (side, l)) in lists.iter().enumerate() {
            let dir = format!("{}/{name}", ROOT[*side]);
            if l.entries.iter().all(|e| self.checks(&dir, e)) {
                return Some(lists.swap_remove(i));
            }
        }
        // Neither is whole: the newer one, with what it has.
        lists.into_iter().next()
    }

    /// The value's file reads as the entry says, within `READ_TRIES`.
    fn checks(&mut self, dir: &str, e: &Entry) -> bool {
        let Ok(at) = pb(&value_path(dir, e.slot)) else {
            return false;
        };
        (0..READ_TRIES).any(|_| {
            let got = self.read_file(&at, &mut |_, _| {});
            matches!(got, Read::Good { crc, len, .. } if crc == e.crc && len == HEAD + e.len as usize)
        })
    }

    fn value(&mut self, dir: &str, e: &Entry) -> Option<Vec<u8>> {
        let at = pb(&value_path(dir, e.slot)).ok()?;
        let want = Read::Good { seq: e.seq, crc: e.crc, len: HEAD + e.len as usize };
        self.fetch(&at, want)
    }

    /// The list in a folder, or `None`: there is none, or it does not check within `READ_TRIES`.
    fn list(&mut self, dir: &str) -> Option<List> {
        let at = pb(&format!("{dir}/{LIST}")).ok()?;
        let want = self.read_retry(&at);
        let Read::Good { seq, .. } = want else { return None };
        List::decode(seq, &self.fetch(&at, want)?)
    }

    /// Write a file and read it back on a fresh mount, up to `SAVE_TRIES` times. Gives its CRC.
    fn write_file(&mut self, at: &str, seq: u32, payload: &[u8]) -> Result<u32, SaveError> {
        let at = pb(at)?;
        let head = header(seq, payload);
        let mut why = SaveError::Failed;
        for _ in 0..SAVE_TRIES {
            let r = self.m.mount().and_then(|fs| {
                File::create_and_then(fs, &at, |f| {
                    f.write_all(&head)?;
                    f.write_all(payload)
                })
            });
            if r.is_ok() && self.reads_back(&at, &head, payload) {
                return Ok(u32::from_le_bytes([head[12], head[13], head[14], head[15]]));
            }
            self.m.fs = None;
            if let Err(e) = r {
                why = reason(e);
                if why == SaveError::NoSpace {
                    break;
                }
            }
        }
        Err(why)
    }

    fn make_dir(&mut self, dir: &str) -> Result<(), SaveError> {
        for d in [ROOT[0], ROOT[1], dir] {
            let p = pb(d)?;
            let mut r = Err(SaveError::Failed);
            for _ in 0..SAVE_TRIES {
                r = match self.m.mount().and_then(|fs| fs.create_dir(&p)) {
                    Ok(()) | Err(Error::ENTRY_ALREADY_EXISTED) => Ok(()),
                    Err(e) => Err(reason(e)),
                };
                if r.is_ok() {
                    break;
                }
                self.m.fs = None;
                if r == Err(SaveError::NoSpace) {
                    break;
                }
            }
            r?;
        }
        Ok(())
    }

    /// Remove a file. True: it was there.
    fn remove(&mut self, at: &str) -> bool {
        let Ok(p) = pb(at) else { return false };
        for _ in 0..SAVE_TRIES {
            match self.m.mount().and_then(|fs| fs.remove(&p)) {
                Ok(()) => return true,
                Err(Error::NO_SUCH_ENTRY) => return false,
                Err(_) => self.m.fs = None,
            }
        }
        false
    }

    /// Remove the values of a folder that are not in `keep`, and the list, if not `keep_list`. The list
    /// goes first, so that a cut never leaves one whose values are gone.
    fn clean(&mut self, dir: &str, keep: &[Entry], keep_list: bool) {
        if !keep_list {
            self.remove(&format!("{dir}/{LIST}"));
        }
        self.remove(&format!("{dir}/{LIST_TMP}"));
        let top = keep.iter().map(|e| e.slot + 1).max().unwrap_or(0);
        let (mut slot, mut end) = (0u16, top.saturating_add(SLOT_GAP));
        while slot < end {
            if !keep.iter().any(|e| e.slot == slot) && self.remove(&value_path(dir, slot)) {
                end = end.max(slot.saturating_add(1 + SLOT_GAP));
            }
            slot += 1;
        }
    }

    /// Remove what a cut commit of the last app left. The Calculator's own is in its reserve.
    pub(super) fn collect(&mut self) {
        let Some(name) = self.last() else { return };
        let dir = format!("{}/{name}", ROOT[0]);
        let Ok(m) = pb(&format!("{dir}/{LIST}")) else { return };
        let keep = match self.read_retry(&m) {
            Read::Absent => Some(List::default()),
            Read::Failed => None,
            Read::Good { .. } => self.list(&dir),
        };
        if let Some(l) = keep {
            self.clean(&dir, &l.entries, true);
        }
    }

    fn last(&mut self) -> Option<String> {
        let at = pb(LAST).ok()?;
        let want = self.read_retry(&at);
        String::from_utf8(self.fetch(&at, want)?).ok()
    }

    /// `name` is about to commit. The app before it is cleaned first, so that only one app at a time can
    /// have files that no list names.
    fn running(&mut self, name: &str) -> Result<(), SaveError> {
        if self.last().as_deref() != Some(name) {
            self.collect();
            self.write_file(LAST, 0, name.as_bytes())?;
        }
        Ok(())
    }

    fn free(&mut self) -> Result<usize, SaveError> {
        for _ in 0..SAVE_TRIES {
            match self.m.mount().and_then(|fs| fs.available_blocks()) {
                Ok(n) => return Ok(n),
                Err(_) => self.m.fs = None,
            }
        }
        Err(SaveError::Failed)
    }

    /// Blocks to keep free for the Calculator: what it does not use yet of `CALC_BLOCKS`.
    fn calc_spare(&mut self) -> usize {
        let mut used = ROOT_BLOCKS;
        for at in STATE {
            if let Read::Good { len, .. } = self.read_retry(at) {
                used += len.div_ceil(BLOCK);
            }
        }
        if let Some(name) = escape(CALCULATOR) {
            for root in ROOT {
                if let Some(l) = self.list(&format!("{root}/{name}")) {
                    used += l.entries.iter().map(|e| file_blocks(e.len as usize)).sum::<usize>() + 2;
                }
            }
        }
        CALC_BLOCKS.saturating_sub(used)
    }
}
