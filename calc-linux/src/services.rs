//! `Services` on Linux (WS-RT-19), v6: the rig's capabilities go to `hosted::Host` (CADR-0215).
//!
//! - Time: the monotonic clock. State and prefs: files, written to a temp file and renamed.
//! - The app store: one folder per app; a save writes a whole new folder and swaps it in, so a
//!   power cut leaves the old save or the new one (§20.1).
//! - `io`: the app drives the lamps and the buzzer and reads the cradle and pogo lines
//!   (`pins.rs`); anything else is `:bad-pin`.
use crate::pins::{Line, Lines, RigPins};
use crate::vfs::Vfs;
use calc_core::services::{
    Date, DeviceInfo, HostDone, HostError, HostEvent, HostOp, IoError, IoOp, PinMode, SaveError,
    Services, StoreWrite,
};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct LinuxServices<L: Lines> {
    dir: PathBuf,
    /// The disk, or memory (the browser's rig simulator, WS-RT-20).
    pub fs: Vfs,
    /// `None` where there is no monotonic clock (wasm): then time is only `fake_now`.
    start: Option<Instant>,
    /// Set by a test, so time is the test's.
    pub fake_now: Option<u64>,
    /// Set by a test: the wall clock, in Unix ms, for `today`.
    pub fake_unix_ms: Option<i64>,
    /// The station's offset from UTC for `today`, in minutes (China, UTC+8: 480).
    pub offset_min: i32,
    pub lines: L,
    pins: RigPins,
    /// Lamps the app set up as outputs.
    driven: Vec<Line>,
    /// The rig's Services v6 side (CADR-0215); `None`: `Unsupported`, as on every other target.
    pub host: Option<crate::hosted::Host>,
    /// The arm release after STOP: `(pulse start ms, pulses so far)`, `None` when it is done.
    release: Option<(u64, u8)>,
}

/// The release drives a latch solenoid: a pulse, never held (holding only heats the coil).
pub const RELEASE_PULSE_MS: u64 = 200;
/// If the arm still reads closed this long after a pulse, one more pulse; after the second, the
/// station has a fault (the app logs it, `X0-11` in the S3 double).
pub const RELEASE_RETRY_MS: u64 = 1000;

/// Write `bytes` to `path` so a crash leaves the old file or the new one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    Vfs::Disk.write_atomic(path, bytes)
}

/// A name safe as one path part, one to one: letters, digits and `-` stay, every other byte is
/// `_` and two hex digits (`plisp/s3` → `plisp_2fs3`), so two keys never share a file.
fn part(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' {
            out.push(b as char);
        } else {
            out.push_str(&format!("_{b:02x}"));
        }
    }
    out
}

/// Marks a `.new` save folder as whole: written and synced before the swap.
const DONE: &str = "_done";

impl<L: Lines> LinuxServices<L> {
    /// Services keeping their files in `dir` (made if missing).
    pub fn new(dir: &Path, lines: L, pins: RigPins) -> std::io::Result<Self> {
        Self::on(Vfs::Disk, dir, lines, pins)
    }

    /// Services keeping their files in memory (WS-RT-20): the browser's rig simulator. Share `fs`
    /// with the station's `Host` (`Host::on`) so both see one store. Time is `fake_now` only.
    pub fn in_memory(fs: Vfs, lines: L, pins: RigPins) -> std::io::Result<Self> {
        let dir = fs.root(PathBuf::from("/rig"));
        Self::on(fs, &dir, lines, pins)
    }

    fn on(fs: Vfs, dir: &Path, lines: L, pins: RigPins) -> std::io::Result<Self> {
        fs.create_dir_all(&dir.join("store"))?;
        let start = matches!(fs, Vfs::Disk).then(Instant::now);
        Ok(LinuxServices {
            dir: dir.into(),
            fs,
            start,
            fake_now: None,
            release: None,
            fake_unix_ms: None,
            offset_min: 480,
            lines,
            pins,
            driven: Vec::new(),
            host: None,
        })
    }

    /// Let ports and tools move on (once a tick, before the app's).
    pub fn pump(&mut self) {
        let seated = self.lines.read(self.pins.seated).unwrap_or(false);
        if let Some(h) = self.host.as_mut() {
            h.pump(seated);
        }
        self.drive_unit();
    }

    /// The unit's power and the arm release, from the cradle and STOP. Power only while seated, the
    /// arm closed and no STOP since the unit went in. The release: a 200 ms pulse at STOP, and one
    /// more 1 s later if the arm still reads closed; never held high.
    fn drive_unit(&mut self) {
        let high = |s: &mut Self, l| s.lines.read(l).unwrap_or(false);
        let seated = high(self, self.pins.seated);
        let arm = high(self, self.pins.arm);
        let stopped = self.host.as_ref().is_some_and(|h| h.stopped());
        let (power, release) = (self.pins.power, self.pins.release);
        self.lines.write(power, seated && arm && !stopped).ok();
        let now = self.now_ms();
        let on = match self.release {
            Some((t, _)) if now.saturating_sub(t) < RELEASE_PULSE_MS => true,
            Some((t, 1)) if arm && now.saturating_sub(t) >= RELEASE_PULSE_MS + RELEASE_RETRY_MS => {
                self.release = Some((now, 2));
                true
            }
            Some((_, _)) if !arm || !stopped => {
                self.release = None;
                false
            }
            _ => false,
        };
        self.lines.write(release, on).ok();
    }

    /// STOP: the unit's power off and the arm release pulsed at once, then every running tool
    /// killed.
    pub fn stop(&mut self) {
        let (power, release) = (self.pins.power, self.pins.release);
        self.lines.write(power, false).ok();
        if let Some(h) = self.host.as_mut() {
            h.stop();
            self.lines.write(release, true).ok();
            self.release = Some((self.now_ms(), 1));
        }
    }

    pub fn pins(&self) -> &RigPins {
        &self.pins
    }

    fn app_dir(&self, app: &str) -> PathBuf {
        self.dir.join("store").join(part(app))
    }

    /// The app's save folder, finishing a swap a power cut stopped half way.
    fn current(&self, app: &str) -> PathBuf {
        let cur = self.app_dir(app);
        let new = cur.with_extension("new");
        let old = cur.with_extension("old");
        let fs = &self.fs;
        if !fs.exists(&cur) {
            // Cut between the two renames: the new folder is used only if it was finished.
            if fs.exists(&new.join(DONE)) {
                fs.rename(&new, &cur).ok();
            } else if fs.exists(&old) {
                fs.rename(&old, &cur).ok();
            }
        }
        fs.remove_dir_all(&new).ok();
        fs.remove_dir_all(&old).ok();
        cur
    }
}

impl<L: Lines> Services for LinuxServices<L> {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.fs.read(&self.dir.join("state")).ok()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        self.fs.write_atomic(&self.dir.join("state"), bytes).ok();
    }
    fn now_ms(&mut self) -> u64 {
        self.fake_now
            .unwrap_or_else(|| self.start.map_or(0, |s| s.elapsed().as_millis() as u64))
    }
    /// The station's date (v7), from the system clock in its own offset. A clock before 2026 (not set
    /// yet, no network) gives none rather than a wrong day.
    fn today(&mut self) -> Option<Date> {
        let ms = self.fake_unix_ms.or_else(|| {
            let d = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            i64::try_from(d.as_millis()).ok()
        })?;
        let day = crate::log::day_of(ms, self.offset_min);
        let mut it = day.split('-').map(|p| p.parse::<u32>().ok());
        let (y, m, d) = (it.next()??, it.next()??, it.next()??);
        (y >= 2026).then_some(Date {
            year: u16::try_from(y).ok()?,
            month: m as u8,
            day: d as u8,
        })
    }
    fn device_info(&mut self) -> DeviceInfo {
        DeviceInfo {
            model: "p'lisp rig".into(),
            ..DeviceInfo::default()
        }
    }
    fn pref_get(&mut self, key: &str) -> Option<u32> {
        self.fs
            .read_to_string(&self.dir.join(format!("pref-{}", part(key))))
            .ok()?
            .trim()
            .parse()
            .ok()
    }
    fn pref_set(&mut self, key: &str, value: u32) {
        self.fs
            .write_atomic(
                &self.dir.join(format!("pref-{}", part(key))),
                value.to_string().as_bytes(),
            )
            .ok();
    }
    fn store_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        let cur = self.current(app);
        self.fs.read(&cur.join(part(key))).ok()
    }
    fn store_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<Item = Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        // Read and check every write before anything changes, as the device does: a refusal or a key or
        // value over the limits leaves the save as it was; nothing to write changes nothing.
        let writes: Vec<StoreWrite> = writes.collect::<Result<_, _>>()?;
        if writes.iter().any(|w| {
            w.key.len() > calc_core::services::STORE_KEY_MAX
                || w.value
                    .as_ref()
                    .is_some_and(|v| v.len() > calc_core::services::STORE_VALUE_MAX)
        }) {
            return Err(SaveError::TooBig);
        }
        if writes.is_empty() {
            return Ok(());
        }
        let cur = self.current(app);
        let new = cur.with_extension("new");
        let old = cur.with_extension("old");
        let fail = |_| SaveError::Failed;
        let fs = &self.fs;
        fs.create_dir_all(&new).map_err(fail)?;
        let result = (|| {
            if let Ok(names) = fs.list(&cur) {
                for name in names {
                    fs.copy(&cur.join(&name), &new.join(&name)).map_err(fail)?;
                }
            }
            for w in writes {
                let p = new.join(part(&w.key));
                match w.value {
                    Some(v) => fs.write_synced(&p, &v).map_err(fail)?,
                    None => {
                        fs.remove_file(&p).ok();
                    }
                }
            }
            fs.write_synced(&new.join(DONE), &[]).map_err(fail)?;
            fs.sync_dir(&new);
            if fs.exists(&cur) {
                fs.rename(&cur, &old).map_err(fail)?;
            }
            fs.rename(&new, &cur).map_err(fail)?;
            if let Some(parent) = cur.parent() {
                fs.sync_dir(parent);
            }
            fs.remove_dir_all(&old).ok();
            Ok(())
        })();
        if result.is_err() {
            fs.remove_dir_all(&new).ok();
        }
        result
    }
    fn host(&mut self, op: HostOp<'_>) -> Result<HostDone, HostError> {
        match self.host.as_mut() {
            Some(h) => h.call(op, &mut self.lines, &self.pins),
            None => Err(HostError::Unsupported),
        }
    }
    fn host_poll(&mut self, app: &str) -> Option<HostEvent> {
        self.host.as_mut()?.poll(app)
    }
    fn io(&mut self, op: IoOp<'_>, out: &mut [u8]) -> Result<usize, IoError> {
        match op {
            IoOp::Pin { pin, mode } => {
                let line = Line::from(pin);
                if !self.pins.app_may_drive(line) || mode != PinMode::Out {
                    return Err(IoError::BadPin);
                }
                self.lines.setup(line, PinMode::Out)?;
                if !self.driven.contains(&line) {
                    self.driven.push(line);
                }
                Ok(0)
            }
            IoOp::Write { pin, high } => {
                let line = Line::from(pin);
                if !self.driven.contains(&line) {
                    return Err(IoError::BadPin);
                }
                self.lines.write(line, high).map(|_| 0)
            }
            IoOp::Reset => {
                for l in std::mem::take(&mut self.driven) {
                    self.lines.write(l, false).ok();
                }
                Ok(0)
            }
            // The cradle and pogo lines may be read; buttons are keys, the hold buttons the guard's.
            IoOp::Read { pin } => {
                let line = Line::from(pin);
                if !self.pins.app_may_read(line) || out.len() < 2 {
                    return Err(IoError::BadPin);
                }
                let high = self.lines.read(line)?;
                out[..2].copy_from_slice(&u16::from(high).to_le_bytes());
                Ok(2)
            }
            _ => {
                let _ = out;
                Err(IoError::Unsupported)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pins::FakeLines;
    use std::fs;

    fn svc(tag: &str) -> LinuxServices<FakeLines> {
        let d = std::env::temp_dir().join(format!("calc-linux-svc-{tag}-{}", std::process::id()));
        fs::remove_dir_all(&d).ok();
        LinuxServices::new(&d, FakeLines::default(), RigPins::default()).unwrap()
    }

    #[test]
    fn the_app_drives_lamps_only() {
        let mut s = svc("io");
        let mut b = [0u8; 4];
        assert_eq!(
            s.io(
                IoOp::Pin {
                    pin: 17,
                    mode: PinMode::Out
                },
                &mut b
            ),
            Ok(0)
        );
        assert_eq!(
            s.io(
                IoOp::Write {
                    pin: 17,
                    high: true
                },
                &mut b
            ),
            Ok(0)
        );
        assert!(s.lines.level(17));
        // the pogo arm, a button, an unset lamp
        assert_eq!(
            s.io(
                IoOp::Pin {
                    pin: 16,
                    mode: PinMode::Out
                },
                &mut b
            ),
            Err(IoError::BadPin)
        );
        assert_eq!(s.io(IoOp::Read { pin: 5 }, &mut b), Err(IoError::BadPin)); // a button
        assert_eq!(s.io(IoOp::Read { pin: 23 }, &mut b), Err(IoError::BadPin)); // a hold button
        s.lines.set(20, true);
        assert_eq!(s.io(IoOp::Read { pin: 20 }, &mut b), Ok(2));
        assert_eq!(b[..2], [1, 0]);
        assert_eq!(
            s.io(
                IoOp::Write {
                    pin: 22,
                    high: true
                },
                &mut b
            ),
            Err(IoError::BadPin)
        );
        s.io(IoOp::Reset, &mut b).unwrap();
        assert!(!s.lines.level(17));
    }

    /// WS-RT-20: the same all-or-nothing save in memory (the browser's rig simulator).
    #[test]
    fn in_memory_a_save_is_all_or_nothing_and_needs_no_folder() {
        let fs = crate::vfs::Vfs::memory();
        let mut s =
            LinuxServices::in_memory(fs.clone(), FakeLines::default(), RigPins::default()).unwrap();
        s.fake_now = Some(0);
        let w = |k: &str, v: &str| {
            Ok(StoreWrite {
                key: k.into(),
                value: Some(v.as_bytes().to_vec()),
            })
        };
        s.store_commit("plisp/s3", &mut [w("a", "1"), w("b", "2")].into_iter())
            .unwrap();
        let bad: Vec<Result<StoreWrite, SaveError>> = vec![w("a", "9"), Err(SaveError::NoMemory)];
        assert_eq!(
            s.store_commit("plisp/s3", &mut bad.into_iter()),
            Err(SaveError::NoMemory)
        );
        assert_eq!(s.store_get("plisp/s3", "a").as_deref(), Some(&b"1"[..]));
        assert_eq!(s.store_get("plisp/s3", "b").as_deref(), Some(&b"2"[..]));
        let big = vec![0u8; calc_core::services::STORE_VALUE_MAX + 1];
        let over = vec![Ok(StoreWrite {
            key: "a".into(),
            value: Some(big),
        })];
        assert_eq!(
            s.store_commit("plisp/s3", &mut over.into_iter()),
            Err(SaveError::TooBig)
        );
        assert_eq!(
            s.store_get("plisp/s3", "a").as_deref(),
            Some(&b"1"[..]),
            "a refused save changes nothing"
        );
        assert_eq!(s.store_commit("plisp/s3", &mut std::iter::empty()), Ok(()));
        s.pref_set("lang", 1);
        assert_eq!(s.pref_get("lang"), Some(1));
        s.save_state(b"st");
        assert_eq!(s.load_state().as_deref(), Some(&b"st"[..]));
        assert!(
            !std::path::Path::new("/rig").exists()
                || std::path::Path::new("/rig/store").exists() == false,
            "nothing on disk"
        );
        assert!(fs.exists(std::path::Path::new("/rig/store")));
    }

    #[test]
    fn a_save_is_all_or_nothing_and_survives_a_cut_between_renames() {
        let mut s = svc("store");
        let w = |k: &str, v: &str| {
            Ok(StoreWrite {
                key: k.into(),
                value: Some(v.as_bytes().to_vec()),
            })
        };
        s.store_commit("plisp/s3", &mut [w("a", "1"), w("b", "2")].into_iter())
            .unwrap();
        let bad: Vec<Result<StoreWrite, SaveError>> = vec![w("a", "9"), Err(SaveError::NoMemory)];
        assert_eq!(
            s.store_commit("plisp/s3", &mut bad.into_iter()),
            Err(SaveError::NoMemory)
        );
        assert_eq!(s.store_get("plisp/s3", "a").as_deref(), Some(&b"1"[..]));
        // A cut after the first rename: only a finished `.new` is there.
        let cur = s.app_dir("plisp/s3");
        fs::rename(&cur, cur.with_extension("new")).unwrap();
        assert_eq!(s.store_get("plisp/s3", "b").as_deref(), Some(&b"2"[..]));
        // A cut during a first save: an unfinished `.new` is never taken.
        let other = s.app_dir("plisp/t");
        fs::create_dir_all(other.with_extension("new")).unwrap();
        fs::write(other.with_extension("new").join("a"), "half").unwrap();
        assert_eq!(s.store_get("plisp/t", "a"), None);
        // Keys that differ only in their punctuation keep their own files.
        s.store_commit("plisp/s3", &mut [w("a.b", "x"), w("a_b", "y")].into_iter())
            .unwrap();
        assert_eq!(s.store_get("plisp/s3", "a.b").as_deref(), Some(&b"x"[..]));
        s.pref_set("lang", 1);
        assert_eq!(s.pref_get("lang"), Some(1));
    }
}
