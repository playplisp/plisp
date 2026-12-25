//! `plisp upgrade` against a fake release server (PLI-114). Every key here is a throwaway made in the
//! test; the real release key is not used. Debug builds only: release builds ignore the test hooks.
#![cfg(all(unix, debug_assertions))]

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, RwLock};

const ASSET: &str = if cfg!(target_arch = "aarch64") && cfg!(target_os = "macos") {
    "plisp-macos-arm64"
} else if cfg!(target_arch = "x86_64") && cfg!(target_os = "macos") {
    "plisp-macos-x64"
} else if cfg!(target_arch = "aarch64") {
    "plisp-linux-arm64"
} else if cfg!(target_arch = "arm") {
    "plisp-linux-armhf"
} else {
    "plisp-linux-x64"
};
const OLD: &str = env!("CARGO_PKG_VERSION");

struct Key(SigningKey, [u8; 8]);

fn key(seed: u8) -> Key {
    Key(SigningKey::from_bytes(&[seed; 32]), [seed; 8])
}

impl Key {
    fn public(&self) -> String {
        let mut raw = b"Ed".to_vec();
        raw.extend_from_slice(&self.1);
        raw.extend_from_slice(self.0.verifying_key().as_bytes());
        format!("untrusted comment: test key\n{}\n", B64.encode(raw))
    }
    /// A minisign legacy (`Ed`) signature file, as `minisign -l -S` writes it.
    fn sign(&self, msg: &[u8], tc: &str) -> String {
        let sig = self.0.sign(msg).to_bytes();
        let mut raw = b"Ed".to_vec();
        raw.extend_from_slice(&self.1);
        raw.extend_from_slice(&sig);
        let mut g = sig.to_vec();
        g.extend_from_slice(tc.as_bytes());
        let global = self.0.sign(&g).to_bytes();
        format!(
            "untrusted comment: signature\n{}\ntrusted comment: {tc}\n{}\n",
            B64.encode(raw),
            B64.encode(global)
        )
    }
}

fn tgz(plisp: &[u8]) -> Vec<u8> {
    let mut t = tar::Builder::new(Vec::new());
    for (p, d) in [
        (format!("{ASSET}/README.md"), b"readme".as_slice()),
        (format!("{ASSET}/plisp"), plisp),
    ] {
        let mut h = tar::Header::new_gnu();
        h.set_size(d.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        t.append_data(&mut h, p, d).unwrap();
    }
    let raw = t.into_inner().unwrap();
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(&raw).unwrap();
    e.finish().unwrap()
}

/// A shell script that stands in for the new plisp.
fn stub(version: &str) -> Vec<u8> {
    format!("#!/bin/sh\necho \"p'lisp {version}\"\n").into_bytes()
}

fn sha(b: &[u8]) -> String {
    let h: String = Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect();
    format!("{h}  {ASSET}.tar.gz\n")
}

type Routes = Arc<Mutex<HashMap<String, (u16, Vec<u8>)>>>;

/// Serves a map of path to (status, body) on 127.0.0.1 until the test ends. Records the paths asked for.
struct Server {
    url: String,
    routes: Routes,
    seen: Arc<Mutex<Vec<String>>>,
}

fn serve() -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let routes: Routes = Arc::default();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (r, s) = (routes.clone(), seen.clone());
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
            s.lock().unwrap().push(path.clone());
            let (code, body) = r
                .lock()
                .unwrap()
                .get(&path)
                .cloned()
                .unwrap_or((404, vec![]));
            let head = format!(
                "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = c.write_all(head.as_bytes());
            let _ = c.write_all(&body);
        }
    });
    Server { url, routes, seen }
}

impl Server {
    fn put(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.into(), (200, body.into()));
    }
    fn latest(&self, tag: &str) {
        self.put(
            "/repos/playplisp/plisp/releases/latest",
            format!("{{\"tag_name\":\"{tag}\"}}"),
        );
    }
    /// A complete release for `tag`: archive, checksum and signature by `k`, holding `plisp`.
    fn release(&self, tag: &str, k: &Key, plisp: &[u8]) -> Vec<u8> {
        let a = tgz(plisp);
        let base = format!("/playplisp/plisp/releases/download/{tag}/{ASSET}.tar.gz");
        self.latest(tag);
        self.put(&base, a.clone());
        self.put(&format!("{base}.sha256"), sha(&a));
        self.put(
            &format!("{base}.minisig"),
            k.sign(&a, &format!("plisp {tag} {ASSET}.tar.gz")),
        );
        a
    }
}

/// A folder holding a copy of the real plisp, so the test can replace it.
fn install(name: &str, sub: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("upgrade-{name}"))
        .join(sub);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let exe = d.join("plisp");
    copy_exe(Path::new(env!("CARGO_BIN_EXE_plisp")), &exe, None);
    exe
}

struct Run {
    out: String,
    err: String,
    code: i32,
}

fn upgrade(exe: &Path, srv: Option<&Server>, key: &Key, args: &[&str]) -> Run {
    let mut c = Command::new(exe);
    c.arg("upgrade")
        .args(args)
        .env("PLISP_UPGRADE_PUBKEY", key.public());
    // Short, so the hang test is quick; long enough that a loaded machine does not trip the others.
    c.env("PLISP_UPGRADE_TIMEOUT_SECS", "5");
    c.env(
        "PLISP_UPGRADE_HOST",
        srv.map_or("http://127.0.0.1:9", |s| s.url.as_str()),
    );
    let o = run_output(&mut c);
    Run {
        out: String::from_utf8_lossy(&o.stdout).into(),
        err: String::from_utf8_lossy(&o.stderr).into(),
        code: o.status.code().unwrap(),
    }
}

/// Why "text file busy" happens, and why a retry is not the fix. Linux refuses to run a file while any process holds it
/// open for writing. A fork copies every open file (the copy closes at exec). So when one test thread is copying the
/// binary and another thread forks a child, the child briefly holds the half-written file; on a loaded machine that child
/// can wait for the CPU for seconds before it execs, and the first thread's run of its copy fails for that long.
/// The fix is to never fork while a copy is open: copies take this lock for writing, and every spawn takes it for reading
/// only while the child is being started (`spawn` returns after the child has exec'd). Waiting and reading output happen
/// outside the lock, so tests still run in parallel.
static FORK_VS_WRITE: RwLock<()> = RwLock::new(());

/// Copy `src` to `dst` as an executable, with no fork possible while `dst` is open for writing.
/// `slow` makes the copy last (20 chunks, a pause after each) and says "open" on the channel once `dst` is open for
/// writing: the regression test forks then. The pause count does not depend on the size of the binary.
fn copy_exe(
    src: &Path,
    dst: &Path,
    slow: Option<(std::time::Duration, std::sync::mpsc::Sender<()>)>,
) {
    let _w = FORK_VS_WRITE.write().unwrap_or_else(|e| e.into_inner());
    match slow {
        None => {
            std::fs::copy(src, dst).unwrap();
        }
        Some((pause, open)) => {
            let data = std::fs::read(src).unwrap();
            let mut f = std::fs::File::create(dst).unwrap();
            open.send(()).unwrap();
            for chunk in data.chunks(data.len() / 20 + 1) {
                f.write_all(chunk).unwrap();
                std::thread::sleep(pause);
            }
            drop(f);
            std::fs::set_permissions(dst, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
    }
}

/// Run a command to the end and collect its output. The child is started under the read lock (see FORK_VS_WRITE).
fn run_output(c: &mut Command) -> std::process::Output {
    c.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = {
        let _r = FORK_VS_WRITE.read().unwrap_or_else(|e| e.into_inner());
        c.spawn().unwrap()
    };
    child.wait_with_output().unwrap()
}

fn version_of(exe: &Path) -> String {
    let o = run_output(Command::new(exe).arg("--version"));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn leftovers(exe: &Path) -> Vec<String> {
    std::fs::read_dir(exe.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "plisp")
        .collect()
}

#[test]
fn check_says_a_newer_release_exists_and_changes_nothing() {
    let (s, k, exe) = (serve(), key(1), install("check-new", "bin"));
    s.release("v9.9.9", &k, &stub("9.9.9"));
    let r = upgrade(&exe, Some(&s), &k, &["--check"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.out.contains("9.9.9 is available") && r.out.contains(OLD),
        "{}",
        r.out
    );
    assert_eq!(version_of(&exe), format!("p'lisp {OLD}"));
    // --check downloads no archive.
    assert!(
        s.seen
            .lock()
            .unwrap()
            .iter()
            .all(|p| !p.ends_with(".tar.gz"))
    );
}

#[test]
fn check_says_up_to_date() {
    let (s, k, exe) = (serve(), key(1), install("check-same", "bin"));
    s.latest(&format!("v{OLD}"));
    let r = upgrade(&exe, Some(&s), &k, &["--check"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("is the latest"), "{}", r.out);
}

#[test]
fn a_downgrade_is_refused() {
    let (s, k, exe) = (serve(), key(1), install("downgrade", "bin"));
    s.release("v0.0.1", &k, &stub("0.0.1"));
    for args in [&["--check"][..], &[][..]] {
        let r = upgrade(&exe, Some(&s), &k, args);
        assert_eq!(r.code, 1);
        assert!(r.err.contains("Not downgrading"), "{}", r.err);
    }
    assert_eq!(version_of(&exe), format!("p'lisp {OLD}"));
    assert!(
        s.seen
            .lock()
            .unwrap()
            .iter()
            .all(|p| !p.ends_with(".tar.gz"))
    );
}

#[test]
fn a_good_release_replaces_the_binary() {
    let (s, k, exe) = (serve(), key(1), install("good", "bin"));
    s.release("v9.9.9", &k, &stub("9.9.9"));
    let r = upgrade(&exe, Some(&s), &k, &[]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(version_of(&exe), "p'lisp 9.9.9");
    assert!(leftovers(&exe).is_empty(), "{:?}", leftovers(&exe));
}

/// Every way a release can be bad must leave the old binary working and no temporary file behind.
fn stays_old(name: &str, prep: impl FnOnce(&Server, &Key), want_err: &str) {
    let (s, k, exe) = (serve(), key(1), install(name, "bin"));
    prep(&s, &k);
    let before = std::fs::read(&exe).unwrap();
    let r = upgrade(&exe, Some(&s), &k, &[]);
    assert_eq!(r.code, 1, "{name}: {}", r.out);
    assert!(r.err.contains(want_err), "{name}: {}", r.err);
    assert!(r.err.contains("unchanged"), "{name}: {}", r.err);
    assert_eq!(std::fs::read(&exe).unwrap(), before, "{name}");
    assert_eq!(version_of(&exe), format!("p'lisp {OLD}"), "{name}");
    assert!(leftovers(&exe).is_empty(), "{name}: {:?}", leftovers(&exe));
}

const BASE: &str = "/playplisp/plisp/releases/download/v9.9.9/";

#[test]
fn a_signature_from_another_key_is_refused() {
    stays_old(
        "wrong-key",
        |s, _| {
            s.release("v9.9.9", &key(2), &stub("9.9.9"));
        },
        "signature",
    );
}

#[test]
fn a_signature_for_another_version_is_refused() {
    stays_old(
        "other-version",
        |s, k| {
            let a = s.release("v9.9.9", k, &stub("9.9.9"));
            let p = format!("{BASE}{ASSET}.tar.gz.minisig");
            s.put(&p, k.sign(&a, &format!("plisp v9.9.8 {ASSET}.tar.gz")));
        },
        "signature is for",
    );
}

#[test]
fn an_archive_changed_after_signing_is_refused() {
    stays_old(
        "tampered",
        |s, k| {
            s.release("v9.9.9", k, &stub("9.9.9"));
            // The attacker swaps the archive and its checksum; the signature is the old one.
            let evil = tgz(&stub("9.9.9 evil"));
            let p = format!("{BASE}{ASSET}.tar.gz");
            s.put(&p, evil.clone());
            s.put(&format!("{p}.sha256"), sha(&evil));
        },
        "signature",
    );
}

#[test]
fn a_checksum_mismatch_is_refused() {
    stays_old(
        "checksum",
        |s, k| {
            s.release("v9.9.9", k, &stub("9.9.9"));
            s.put(
                &format!("{BASE}{ASSET}.tar.gz.sha256"),
                sha(b"something else"),
            );
        },
        "checksum mismatch",
    );
}

#[test]
fn a_missing_signature_is_refused() {
    stays_old(
        "no-sig",
        |s, k| {
            s.release("v9.9.9", k, &stub("9.9.9"));
            s.routes
                .lock()
                .unwrap()
                .remove(&format!("{BASE}{ASSET}.tar.gz.minisig"));
        },
        "has no signature file",
    );
}

#[test]
fn a_signed_old_release_replayed_as_new_is_refused() {
    // Genuinely signed, but it is 0.1.0: served under the tag v9.9.9 to roll the user back.
    stays_old(
        "replay",
        |s, k| {
            s.release("v9.9.9", k, &stub("0.1.0"));
        },
        "not \"p'lisp 9.9.9\"",
    );
}

#[test]
fn a_new_binary_that_does_not_run_is_refused() {
    stays_old(
        "broken",
        |s, k| {
            s.release("v9.9.9", k, b"\x7fELF-not-really");
        },
        "does not run",
    );
}

#[test]
fn a_dead_server_changes_nothing() {
    let (k, exe) = (key(1), install("dead", "bin"));
    let before = std::fs::read(&exe).unwrap();
    let r = upgrade(&exe, None, &k, &[]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("cannot check"), "{}", r.err);
    assert_eq!(std::fs::read(&exe).unwrap(), before);
}

#[test]
fn a_bad_tag_from_the_server_is_refused() {
    let (s, k, exe) = (serve(), key(1), install("badtag", "bin"));
    s.latest("v9.9.9/../../evil");
    let r = upgrade(&exe, Some(&s), &k, &[]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("not vMAJOR.MINOR.PATCH"), "{}", r.err);
}

#[test]
fn a_read_only_folder_leaves_the_old_binary() {
    use std::os::unix::fs::PermissionsExt;
    let (s, k, exe) = (serve(), key(1), install("readonly", "bin"));
    s.release("v9.9.9", &k, &stub("9.9.9"));
    let dir = exe.parent().unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let r = upgrade(&exe, Some(&s), &k, &[]);
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    // root ignores the mode; then the upgrade is allowed to work.
    if r.code == 1 {
        assert!(r.err.contains("cannot write"), "{}", r.err);
        assert_eq!(version_of(&exe), format!("p'lisp {OLD}"));
    }
}

#[test]
fn a_package_manager_copy_is_told_the_right_command() {
    let (s, k) = (serve(), key(1));
    s.release("v9.9.9", &k, &stub("9.9.9"));
    let exe = install("brew", "opt/homebrew/Cellar/plisp/0.1.2/bin");
    let before = std::fs::read(&exe).unwrap();
    let r = upgrade(&exe, Some(&s), &k, &[]);
    assert_eq!(r.code, 1);
    assert!(
        r.out.contains("Homebrew") && r.out.contains("brew upgrade plisp"),
        "{}",
        r.out
    );
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    // The upgrade did not even download.
    assert!(s.seen.lock().unwrap().is_empty());
    // --check still reports the new version, and names the command instead of "plisp upgrade".
    let r = upgrade(&exe, Some(&s), &k, &["--check"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.out.contains("9.9.9 is available") && r.out.contains("brew upgrade plisp"),
        "{}",
        r.out
    );
}

#[test]
fn upgrade_takes_only_check() {
    let exe = install("args", "bin");
    let o = run_output(Command::new(&exe).args(["upgrade", "--force"]));
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn check_says_plainly_when_a_release_has_no_signature() {
    let (s, k, exe) = (serve(), key(1), install("check-unsigned", "bin"));
    s.release("v9.9.9", &k, &stub("9.9.9"));
    s.routes
        .lock()
        .unwrap()
        .remove(&format!("{BASE}{ASSET}.tar.gz.minisig"));
    let r = upgrade(&exe, Some(&s), &k, &["--check"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("9.9.9 is available"), "{}", r.out);
    assert!(
        r.out.contains("cannot install it") && r.out.contains("not confirm"),
        "{}",
        r.out
    );
    assert!(!r.out.contains("Run plisp upgrade"), "{}", r.out);
    // And the upgrade itself never downloads the archive.
    let r = upgrade(&exe, Some(&s), &k, &[]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("Nothing was changed"), "{}", r.err);
    assert!(
        s.seen
            .lock()
            .unwrap()
            .iter()
            .all(|p| !p.ends_with(".tar.gz"))
    );
}

#[test]
fn a_new_binary_that_hangs_is_killed_and_the_old_one_stays() {
    stays_old(
        "hang",
        |s, k| {
            s.release("v9.9.9", k, b"#!/bin/sh\nexec sleep 30\n");
        },
        "did not answer",
    );
}

#[test]
fn the_old_file_mode_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let (s, k, exe) = (serve(), key(1), install("mode", "bin"));
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
    s.release("v9.9.9", &k, &stub("9.9.9"));
    let r = upgrade(&exe, Some(&s), &k, &[]);
    assert_eq!(r.code, 0, "{}", r.err);
    let mode = std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn a_build_with_no_release_key_installs_nothing() {
    // An empty key list (the built-in one is empty until the command's key exists).
    let (s, k, exe) = (serve(), key(1), install("nokey", "bin"));
    s.release("v9.9.9", &k, &stub("9.9.9"));
    let before = std::fs::read(&exe).unwrap();
    for args in [&["--check"][..], &[][..]] {
        let mut c = Command::new(&exe);
        c.arg("upgrade")
            .args(args)
            .env("PLISP_UPGRADE_PUBKEY", "none")
            .env("PLISP_UPGRADE_HOST", &s.url);
        let o = run_output(&mut c);
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(all.contains("no release signing key"), "{all}");
        assert!(!all.contains("Run plisp upgrade"), "{all}");
        assert_eq!(
            o.status.code(),
            Some(if args.is_empty() { 1 } else { 0 }),
            "{all}"
        );
    }
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    assert!(
        s.seen
            .lock()
            .unwrap()
            .iter()
            .all(|p| !p.ends_with(".tar.gz"))
    );
}

/// The race behind the old "text file busy" failures, made certain instead of rare. One thread copies the binary slowly;
/// another thread starts a child that stays between fork and exec for 2 seconds (a stand-in for a child waiting for a
/// busy CPU). Without the fork/copy lock the child holds the half-written file, and running the finished copy fails for
/// those 2 seconds. With it, the child cannot be forked while the copy is open.
#[test]
fn a_child_forked_during_a_copy_cannot_make_the_copy_busy() {
    use std::os::unix::process::CommandExt;
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("upgrade-race");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let dst = d.join("plisp");
    let (open_tx, open_rx) = std::sync::mpsc::channel();
    let slow = std::thread::spawn({
        let dst = dst.clone();
        move || {
            copy_exe(
                Path::new(env!("CARGO_BIN_EXE_plisp")),
                &dst,
                Some((std::time::Duration::from_millis(40), open_tx)),
            )
        }
    });
    // The copy says when the file is open: fork the slow child then (it is under way for about 800 ms).
    open_rx.recv().unwrap();
    let forker = std::thread::spawn(|| {
        let mut c = Command::new("true");
        // Runs in the child after fork and before exec.
        unsafe {
            c.pre_exec(|| {
                std::thread::sleep(std::time::Duration::from_secs(2));
                Ok(())
            })
        };
        run_output(&mut c)
    });
    slow.join().unwrap();
    // One try, right after the copy is closed. A spawn that finds the file busy panics here (no retry).
    let o = run_output(Command::new(&dst).arg("--version"));
    forker.join().unwrap();
    assert!(o.status.success());
}
