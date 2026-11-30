//! Where the station keeps its files (WS-RT-20 part 1): the rig's disk, or memory (the browser's
//! rig simulator and tests). One small set of calls, so `services.rs` and `hosted.rs` do the same
//! thing on both: whole-file writes are atomic, a save folder is swapped in by renames, and an
//! append writes whole lines. On disk every write is synced, as before.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The files, by path with `/` between parts, and the folders that exist.
#[derive(Debug, Default)]
pub struct MemFs {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
}

#[derive(Debug, Clone, Default)]
pub enum Vfs {
    /// `std::fs`, synced (the rig).
    #[default]
    Disk,
    /// In memory, shared by every clone (the station's services and its host see one store).
    Mem(Rc<RefCell<MemFs>>),
}

fn key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.trim_end_matches('/').to_string()
}

fn missing() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "no such file")
}

fn parents(k: &str) -> impl Iterator<Item = &str> {
    k.match_indices('/')
        .map(move |(i, _)| &k[..i])
        .filter(|p| !p.is_empty())
}

impl MemFs {
    fn under(k: &str, dir: &str) -> bool {
        k.len() > dir.len() && k.starts_with(dir) && k.as_bytes()[dir.len()] == b'/'
    }

    fn mkdirs(&mut self, k: &str) {
        for p in parents(k) {
            self.dirs.insert(p.to_string());
        }
        self.dirs.insert(k.to_string());
    }

    fn parent_ok(&self, k: &str) -> bool {
        match k.rfind('/') {
            Some(i) if i > 0 => self.dirs.contains(&k[..i]),
            _ => true,
        }
    }
}

impl Vfs {
    pub fn memory() -> Vfs {
        Vfs::Mem(Rc::default())
    }

    pub fn read(&self, p: &Path) -> io::Result<Vec<u8>> {
        match self {
            Vfs::Disk => std::fs::read(p),
            Vfs::Mem(m) => m.borrow().files.get(&key(p)).cloned().ok_or_else(missing),
        }
    }

    pub fn read_to_string(&self, p: &Path) -> io::Result<String> {
        String::from_utf8(self.read(p)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// The length of the file at `p`.
    pub fn len(&self, p: &Path) -> io::Result<u64> {
        match self {
            Vfs::Disk => std::fs::metadata(p).map(|m| m.len()),
            Vfs::Mem(m) => m
                .borrow()
                .files
                .get(&key(p))
                .map(|f| f.len() as u64)
                .ok_or_else(missing),
        }
    }

    pub fn exists(&self, p: &Path) -> bool {
        match self {
            Vfs::Disk => p.exists(),
            Vfs::Mem(m) => {
                let k = key(p);
                let m = m.borrow();
                m.files.contains_key(&k) || m.dirs.contains(&k)
            }
        }
    }

    pub fn create_dir_all(&self, p: &Path) -> io::Result<()> {
        match self {
            Vfs::Disk => std::fs::create_dir_all(p),
            Vfs::Mem(m) => {
                m.borrow_mut().mkdirs(&key(p));
                Ok(())
            }
        }
    }

    /// Write a whole file (its folder must exist), synced on disk.
    pub fn write_synced(&self, p: &Path, bytes: &[u8]) -> io::Result<()> {
        match self {
            Vfs::Disk => {
                let mut f = std::fs::File::create(p)?;
                f.write_all(bytes)?;
                f.sync_all()
            }
            Vfs::Mem(m) => {
                let k = key(p);
                let mut m = m.borrow_mut();
                if !m.parent_ok(&k) {
                    return Err(missing());
                }
                m.files.insert(k, bytes.to_vec());
                Ok(())
            }
        }
    }

    /// Write `bytes` to `path` so a crash leaves the old file or the new one.
    pub fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        match self {
            Vfs::Disk => {
                let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
                let r = self
                    .write_synced(&tmp, bytes)
                    .and_then(|()| std::fs::rename(&tmp, path));
                if r.is_err() {
                    std::fs::remove_file(&tmp).ok();
                }
                r
            }
            // One insert: nothing can stop half way.
            Vfs::Mem(_) => self.write_synced(path, bytes),
        }
    }

    /// Add `bytes` at the end of the file, made if missing (its folder must exist); synced on disk.
    pub fn append(&self, p: &Path, bytes: &[u8]) -> io::Result<()> {
        match self {
            Vfs::Disk => {
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(p)?;
                f.write_all(bytes)?;
                f.sync_all()
            }
            Vfs::Mem(m) => {
                let k = key(p);
                let mut m = m.borrow_mut();
                if !m.parent_ok(&k) {
                    return Err(missing());
                }
                m.files.entry(k).or_default().extend_from_slice(bytes);
                Ok(())
            }
        }
    }

    pub fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
        match self {
            Vfs::Disk => {
                std::fs::copy(from, to)?;
                // Opened for writing: Windows refuses to flush a file opened only to read.
                std::fs::OpenOptions::new().write(true).open(to)?.sync_all()
            }
            Vfs::Mem(_) => {
                let b = self.read(from)?;
                self.write_synced(to, &b)
            }
        }
    }

    /// Rename a file or a folder (with everything in it).
    pub fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        match self {
            Vfs::Disk => std::fs::rename(from, to),
            Vfs::Mem(m) => {
                let (f, t) = (key(from), key(to));
                let mut m = m.borrow_mut();
                if let Some(b) = m.files.remove(&f) {
                    m.files.insert(t, b);
                    return Ok(());
                }
                if !m.dirs.contains(&f) {
                    return Err(missing());
                }
                let moved = |k: &String| format!("{t}{}", &k[f.len()..]);
                let files: Vec<String> = m
                    .files
                    .keys()
                    .filter(|k| MemFs::under(k, &f))
                    .cloned()
                    .collect();
                for k in files {
                    let b = m.files.remove(&k).expect("listed");
                    m.files.insert(moved(&k), b);
                }
                let dirs: Vec<String> = m
                    .dirs
                    .iter()
                    .filter(|k| **k == f || MemFs::under(k, &f))
                    .cloned()
                    .collect();
                for k in dirs {
                    m.dirs.remove(&k);
                    m.dirs.insert(moved(&k));
                }
                Ok(())
            }
        }
    }

    pub fn remove_file(&self, p: &Path) -> io::Result<()> {
        match self {
            Vfs::Disk => std::fs::remove_file(p),
            Vfs::Mem(m) => m
                .borrow_mut()
                .files
                .remove(&key(p))
                .map(drop)
                .ok_or_else(missing),
        }
    }

    pub fn remove_dir_all(&self, p: &Path) -> io::Result<()> {
        match self {
            Vfs::Disk => std::fs::remove_dir_all(p),
            Vfs::Mem(m) => {
                let d = key(p);
                let mut m = m.borrow_mut();
                if !m.dirs.remove(&d) {
                    return Err(missing());
                }
                m.files.retain(|k, _| !MemFs::under(k, &d));
                m.dirs.retain(|k| !MemFs::under(k, &d));
                Ok(())
            }
        }
    }

    /// The names of the files right inside `dir` (not its folders' contents).
    pub fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
        match self {
            Vfs::Disk => Ok(std::fs::read_dir(dir)?
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()),
            Vfs::Mem(m) => {
                let d = key(dir);
                let m = m.borrow();
                if !m.dirs.contains(&d) {
                    return Err(missing());
                }
                Ok(m.files
                    .keys()
                    .filter(|k| MemFs::under(k, &d) && !k[d.len() + 1..].contains('/'))
                    .map(|k| k[d.len() + 1..].to_string())
                    .collect())
            }
        }
    }

    /// Sync a folder's entries (disk only; memory has nothing to sync).
    pub fn sync_dir(&self, dir: &Path) {
        if let Vfs::Disk = self {
            if let Ok(d) = std::fs::File::open(dir) {
                d.sync_all().ok();
            }
        }
    }

    /// A folder to hold the station's files: a real one on disk, a name in memory.
    pub fn root(&self, disk: PathBuf) -> PathBuf {
        match self {
            Vfs::Disk => disk,
            Vfs::Mem(_) => PathBuf::from("/rig"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_keeps_files_folders_and_renames() {
        let v = Vfs::memory();
        let p = |s: &str| PathBuf::from(s);
        assert!(v.write_synced(&p("/r/a"), b"x").is_err(), "no folder yet");
        v.create_dir_all(&p("/r/s/app")).unwrap();
        v.write_synced(&p("/r/s/app/k"), b"1").unwrap();
        v.append(&p("/r/s/app/log"), b"a\n").unwrap();
        v.append(&p("/r/s/app/log"), b"b\n").unwrap();
        assert_eq!(v.read(&p("/r/s/app/log")).unwrap(), b"a\nb\n");
        assert_eq!(v.len(&p("/r/s/app/k")).unwrap(), 1);
        let mut names = v.list(&p("/r/s/app")).unwrap();
        names.sort();
        assert_eq!(names, ["k", "log"]);
        v.rename(&p("/r/s/app"), &p("/r/s/app.old")).unwrap();
        assert!(!v.exists(&p("/r/s/app")) && v.exists(&p("/r/s/app.old/k")));
        v.remove_dir_all(&p("/r/s/app.old")).unwrap();
        assert!(!v.exists(&p("/r/s/app.old/k")));
        assert!(v.read(&p("/r/s/app.old/k")).is_err());
        // Clones share one store.
        let w = v.clone();
        w.create_dir_all(&p("/q")).unwrap();
        w.write_atomic(&p("/q/z"), b"zz").unwrap();
        assert_eq!(v.read_to_string(&p("/q/z")).unwrap(), "zz");
        // A folder's name that is a prefix of another is not its parent.
        v.create_dir_all(&p("/q2")).unwrap();
        v.write_synced(&p("/q2/y"), b"y").unwrap();
        v.remove_dir_all(&p("/q")).unwrap();
        assert!(v.exists(&p("/q2/y")));
    }
}
