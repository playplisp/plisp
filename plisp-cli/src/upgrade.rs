//! `plisp upgrade [--check]` (PLI-114): replace this binary with the newest signed release.
//!
//! The rules, in the order they run:
//! 1. A copy installed by a package manager (Homebrew, apt, dnf, Nix, npm, Scoop, Chocolatey) is never
//!    overwritten. The command prints the package manager's own upgrade command.
//! 2. The latest release is found on GitHub. A release older than this binary is refused (no downgrade).
//! 3. The archive must match its `.sha256` file and carry a minisign signature from a trusted release key
//!    (`CLI_KEYS` below, not the firmware key). A failure on either stops the upgrade before anything is written.
//! 4. Only the `plisp` file is read out of the archive (nothing else is unpacked). It is written next to the
//!    running binary, run once with `--version` to prove it reports the version that was signed for, and
//!    then renamed over the old binary. Rename is atomic, so any failure leaves the old binary in place.
//!
//! Debug builds (and so `cargo test`) honour three test hooks; release builds ignore them:
//! `PLISP_UPGRADE_HOST` (a base URL, plain http allowed), `PLISP_UPGRADE_PUBKEY` (a minisign public key, or `none` for an empty key list)
//! and `PLISP_UPGRADE_TIMEOUT_SECS` (the `--version` wait).

use plisp_bud::minisign::{PublicKey, parse_public_key, verify_signed};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const API: &str = "https://api.github.com/repos/playplisp/plisp/releases/latest";
const DOWNLOADS: &str = "https://github.com/playplisp/plisp/releases/download";
const RELEASES_PAGE: &str = "https://github.com/playplisp/plisp/releases";
/// The keys that may sign a plisp command release (minisign public keys, the base64 line). Separate from the
/// firmware key on purpose (his choice, 12-24): a leak of one must not let someone sign the other.
/// Empty until the command's key is made: until then `plisp upgrade` installs nothing.
pub const CLI_KEYS: &[&str] = &[];
const MAX_JSON: u64 = 1 << 20;
const MAX_SMALL: u64 = 16 << 10;
const MAX_ARCHIVE: u64 = 200 << 20;

/// A release number. Only `major.minor.patch` is accepted; anything else is not a release we installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64, u64, u64);

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let mut it = s.split('.');
        let mut n = || -> Option<u64> {
            let p = it.next()?;
            if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let v = Version(n()?, n()?, n()?);
        it.next().is_none().then_some(v)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// What the newest release is, next to what runs now.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    UpToDate,
    Newer,
    /// The latest release is older than this binary: refuse.
    Older,
}

pub fn compare(current: Version, latest: Version) -> Verdict {
    match latest.cmp(&current) {
        std::cmp::Ordering::Equal => Verdict::UpToDate,
        std::cmp::Ordering::Greater => Verdict::Newer,
        std::cmp::Ordering::Less => Verdict::Older,
    }
}

/// The release archive for this machine (`plisp-<os>-<arch>`), when we publish one we can unpack.
pub fn asset_name(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("linux", "x86_64") => "plisp-linux-x64",
        ("linux", "aarch64") => "plisp-linux-arm64",
        ("linux", "arm") => "plisp-linux-armhf",
        ("macos", "aarch64") => "plisp-macos-arm64",
        ("macos", "x86_64") => "plisp-macos-x64",
        _ => return None,
    })
}

/// Which package manager owns this binary, and the command that upgrades it.
#[derive(Debug, PartialEq, Eq)]
pub struct Managed {
    pub by: &'static str,
    pub command: &'static str,
}

/// `exe` is the resolved path of the running binary. `rpm_distro`: this Linux uses dnf, not apt.
pub fn managed_by(exe: &Path, rpm_distro: bool, debian_distro: bool) -> Option<Managed> {
    let p = exe.to_string_lossy().replace('\\', "/");
    let has = |s: &str| p.contains(s);
    let m = |by, command| Some(Managed { by, command });
    if has("/Cellar/") || has("/Homebrew/") || has("/linuxbrew/") {
        return m("Homebrew", "brew upgrade plisp");
    }
    if p.starts_with("/nix/store/") {
        return m("Nix", "nix profile upgrade plisp");
    }
    if has("/node_modules/") {
        return m("npm", "npm update -g @playplisp/plisp");
    }
    if has("/scoop/apps/") || has("/scoop/shims/") {
        return m("Scoop", "scoop update plisp");
    }
    if has("/chocolatey/") {
        return m("Chocolatey", "choco upgrade plisp");
    }
    let cargo_root = exe.parent().and_then(Path::parent).is_some_and(|r| {
        ["/.crates.toml", "/.crates2.json"].iter().any(|f| {
            std::fs::read_to_string(format!("{}{f}", r.display()))
                .is_ok_and(|s| s.contains("plisp-cli"))
        })
    });
    if has("/.cargo/bin/") || cargo_root {
        return m(
            "cargo",
            "cargo install --force (the same command you used to install it)",
        );
    }
    if p.starts_with("/usr/bin/") || p.starts_with("/bin/") || p.starts_with("/usr/sbin/") {
        return if rpm_distro {
            m("dnf", "sudo dnf upgrade plisp")
        } else if debian_distro {
            m(
                "apt",
                "sudo apt update && sudo apt install --only-upgrade plisp",
            )
        } else {
            m(
                "your system package manager",
                "use its upgrade command for plisp",
            )
        };
    }
    None
}

fn rpm_distro() -> bool {
    Path::new("/etc/fedora-release").exists() || Path::new("/etc/redhat-release").exists()
}

fn debian_distro() -> bool {
    Path::new("/etc/debian_version").exists()
}

struct Cfg {
    api: String,
    downloads: String,
    keys: Vec<PublicKey>,
    allow_http: bool,
}

fn cli_keys() -> Result<Vec<PublicKey>, String> {
    CLI_KEYS
        .iter()
        .map(|k| parse_public_key(k).map_err(|e| format!("built-in release key: {e:?}")))
        .collect()
}

/// Said when this build has no key to check a download against.
fn no_key_message(tag: &str) -> String {
    format!(
        "this build of plisp has no release signing key yet, so it cannot check a download. Nothing was changed. \
To update by hand, download {tag} from {RELEASES_PAGE}"
    )
}

impl Cfg {
    fn load() -> Result<Cfg, String> {
        let mut c = Cfg {
            api: API.into(),
            downloads: DOWNLOADS.into(),
            keys: cli_keys()?,
            allow_http: false,
        };
        if cfg!(debug_assertions) {
            if let Ok(h) = std::env::var("PLISP_UPGRADE_HOST") {
                let h = h.trim_end_matches('/');
                c.api = format!("{h}/repos/playplisp/plisp/releases/latest");
                c.downloads = format!("{h}/playplisp/plisp/releases/download");
                c.allow_http = true;
            }
            match std::env::var("PLISP_UPGRADE_PUBKEY").as_deref() {
                Ok("none") => c.keys = Vec::new(),
                Ok(k) => {
                    c.keys = vec![parse_public_key(k).map_err(|e| format!("test key: {e:?}"))?]
                }
                Err(_) => {}
            }
        }
        Ok(c)
    }
}

/// Why a download failed. A 404 is told apart because a release can lack a file.
enum Get {
    NotFound,
    Failed(String),
}

impl From<Get> for String {
    fn from(g: Get) -> String {
        match g {
            Get::NotFound => "the server has no such file".into(),
            Get::Failed(s) => s,
        }
    }
}

fn get(cfg: &Cfg, url: &str, max: u64) -> Result<Vec<u8>, Get> {
    let ok = |u: &str| u.starts_with("https://") || (cfg.allow_http && u.starts_with("http://"));
    if !ok(url) {
        return Err(Get::Failed(format!(
            "refusing to download from {url}: it is not https"
        )));
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(180))
        .redirects(4)
        .https_only(!cfg.allow_http)
        .user_agent(concat!("plisp-upgrade/", env!("CARGO_PKG_VERSION")))
        .build();
    let r = match agent.get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => return Err(Get::NotFound),
        Err(ureq::Error::Status(c, _)) => {
            return Err(Get::Failed(format!("{url}: the server said {c}")));
        }
        Err(e) => return Err(Get::Failed(format!("{url}: {e}"))),
    };
    if !ok(r.get_url()) {
        return Err(Get::Failed(format!(
            "{url} sent us to {}, which is not https",
            r.get_url()
        )));
    }
    let mut v = Vec::new();
    r.into_reader()
        .take(max + 1)
        .read_to_end(&mut v)
        .map_err(|e| Get::Failed(format!("{url}: {e}")))?;
    if v.len() as u64 > max {
        return Err(Get::Failed(format!(
            "{url} is bigger than the {max} bytes allowed"
        )));
    }
    Ok(v)
}

/// The version in a release's tag (`v0.1.3`), and the tag itself, checked so it is safe in a URL.
fn latest(cfg: &Cfg) -> Result<(Version, String), String> {
    let body = get(cfg, &cfg.api, MAX_JSON)?;
    let j: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("the release list is not JSON: {e}"))?;
    let tag = j["tag_name"]
        .as_str()
        .ok_or("the release list has no tag_name")?;
    let v = tag
        .strip_prefix('v')
        .and_then(Version::parse)
        .ok_or_else(|| format!("the latest release tag {tag:?} is not vMAJOR.MINOR.PATCH"))?;
    Ok((v, format!("v{v}")))
}

/// `shasum -a 256` output: the hash, then the file name. Only the hash is used.
fn check_sha256(archive: &[u8], sha_file: &[u8]) -> Result<(), String> {
    let text = std::str::from_utf8(sha_file).map_err(|_| "the .sha256 file is not text")?;
    let want = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("the .sha256 file does not hold a SHA-256 hash".into());
    }
    let got: String = Sha256::digest(archive)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got != want {
        return Err(format!(
            "checksum mismatch: the archive hashes to {got}, the release says {want}"
        ));
    }
    Ok(())
}

/// Read the one file `<dir>/plisp` out of a `.tar.gz`. Nothing else is unpacked or written to disk.
fn extract_plisp(archive: &[u8]) -> Result<Vec<u8>, String> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(archive).take(MAX_ARCHIVE * 2));
    let entries = ar.entries().map_err(|e| format!("bad archive: {e}"))?;
    for e in entries {
        let e = e.map_err(|e| format!("bad archive: {e}"))?;
        if !e.header().entry_type().is_file() {
            continue;
        }
        let path = e
            .path()
            .map_err(|e| format!("bad archive: {e}"))?
            .into_owned();
        let parts: Vec<_> = path.components().collect();
        let plain = parts
            .iter()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
        if plain && parts.len() == 2 && parts[1].as_os_str() == "plisp" {
            let mut v = Vec::new();
            e.take(MAX_ARCHIVE + 1)
                .read_to_end(&mut v)
                .map_err(|e| format!("bad archive: {e}"))?;
            if v.len() as u64 > MAX_ARCHIVE {
                return Err("the plisp file in the archive is too big".into());
            }
            return Ok(v);
        }
    }
    Err("the archive has no plisp file".into())
}

/// Removes the temporary file unless the rename took it.
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Run `PATH --version`; give up and kill it after a few seconds. Returns (success, stdout).
fn run_version(path: &Path) -> Result<(bool, String), String> {
    let secs = if cfg!(debug_assertions) {
        std::env::var("PLISP_UPGRADE_TIMEOUT_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
    } else {
        None
    };
    let limit = Duration::from_secs(secs.unwrap_or(10));
    let mut child = None;
    for _ in 0..50 {
        match std::process::Command::new(path)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => return Err(format!("the new plisp does not run: {e}.")),
            Ok(c) => {
                child = Some(c);
                break;
            }
        }
    }
    let mut child = child.ok_or("the new plisp does not run: file busy.")?;
    // Read the output in a thread: a child that left a process holding the pipe must not stall us.
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut s) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut out = String::new();
            let _ = (&mut s).take(4096).read_to_string(&mut out);
            let _ = tx.send(out);
        });
    }
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "the new plisp did not answer --version in {} seconds.",
                    limit.as_secs()
                ));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("the new plisp does not run: {e}."));
            }
        }
    };
    let out = rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    Ok((status.success(), out))
}

/// Write `bin` beside `exe`, prove it runs and reports `want`, then rename it over `exe`.
fn install(exe: &Path, bin: &[u8], want: Version) -> Result<(), String> {
    let dir = exe.parent().ok_or("the plisp binary has no folder")?;
    let tmp = Temp(dir.join(format!(".plisp-upgrade-{}", std::process::id())));
    let cannot = |e: std::io::Error| {
        format!(
            "cannot write in {}: {e}. Nothing was changed. Run the upgrade as a user who can write there.",
            dir.display()
        )
    };
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o700);
        let mut f = o.open(&tmp.0).map_err(cannot)?;
        f.write_all(bin).map_err(cannot)?;
        f.sync_all().map_err(cannot)?;
    }
    // Keep the old file's owner and permissions (a 0700 binary stays 0700 and stays its owner's). If the
    // owner cannot be kept (a plain user cannot chown), use 0755 so the old owner can still run it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let old = std::fs::metadata(exe).ok();
        let kept = old
            .as_ref()
            .is_none_or(|m| std::os::unix::fs::chown(&tmp.0, Some(m.uid()), Some(m.gid())).is_ok());
        let mode = match &old {
            Some(m) if kept => (m.permissions().mode() & 0o777) | 0o500,
            _ => 0o755,
        };
        std::fs::set_permissions(&tmp.0, std::fs::Permissions::from_mode(mode)).map_err(cannot)?;
    }
    let (ok, said) =
        run_version(&tmp.0).map_err(|e| format!("{e} Your old plisp is unchanged."))?;
    let first = said.lines().next().unwrap_or("").trim();
    if !ok || first != format!("p'lisp {want}") {
        return Err(format!(
            "the new plisp says {first:?}, not \"p'lisp {want}\". Your old plisp is unchanged."
        ));
    }
    std::fs::rename(&tmp.0, exe).map_err(|e| {
        format!(
            "cannot replace {}: {e}. Your old plisp is unchanged.",
            exe.display()
        )
    })?;
    // The rename moved the file, so there is nothing left for Temp to delete.
    std::mem::forget(tmp);
    Ok(())
}

/// The trusted comment the release signature must carry: `minisign -l -t "plisp v0.1.3 plisp-linux-x64.tar.gz"`.
pub fn signed_comment(tag: &str, asset: &str) -> String {
    format!("plisp {tag} {asset}.tar.gz")
}

/// What to say when a release has no signature file. Said by `--check` and by `upgrade`.
fn unsigned_message(tag: &str) -> String {
    format!(
        "{tag} has no signature file, so plisp upgrade cannot install it. Nothing was changed. \
We cannot confirm that this release is genuine. If you trust it, download {tag} from {RELEASES_PAGE}"
    )
}

fn fetch_sig(cfg: &Cfg, tag: &str, asset: &str) -> Result<String, String> {
    let url = format!("{}/{tag}/{asset}.tar.gz.minisig", cfg.downloads);
    match get(cfg, &url, MAX_SMALL) {
        Ok(b) => String::from_utf8(b).map_err(|_| "the .minisig file is not text".to_string()),
        Err(Get::NotFound) => Err(unsigned_message(tag)),
        Err(e) => Err(e.into()),
    }
}

/// Fetch, verify and unpack the release `tag`. Returns the plisp binary; writes nothing to disk.
fn fetch_verified(cfg: &Cfg, tag: &str, asset: &str) -> Result<Vec<u8>, String> {
    let base = format!("{}/{tag}/{asset}.tar.gz", cfg.downloads);
    if cfg.keys.is_empty() {
        return Err(no_key_message(tag));
    }
    // The small signature file first: a release without one is refused before the big download.
    let sig = fetch_sig(cfg, tag, asset)?;
    let archive = get(cfg, &base, MAX_ARCHIVE)?;
    let sha = get(cfg, &format!("{base}.sha256"), MAX_SMALL)?;
    check_sha256(&archive, &sha)?;
    let comment = verify_signed(&archive, &sig, &cfg.keys)
        .map_err(|e| format!("the signature does not match a p'lisp release key ({e:?})"))?;
    // The signature must also name this release and this archive, so one signed file cannot stand in for another.
    let want = signed_comment(tag, asset);
    if comment != want {
        return Err(format!("the signature is for {comment:?}, not {want:?}"));
    }
    extract_plisp(&archive)
}

fn say(s: &str) {
    crate::out(&format!("{s}\n"));
}

/// Exit code: 0 done or nothing to do; 1 refused or failed.
pub fn run(check: bool) -> i32 {
    let current = Version::parse(env!("CARGO_PKG_VERSION")).expect("package version is x.y.z");
    let exe = match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(p) => p,
        Err(e) => {
            crate::errln!("plisp: cannot find where plisp is installed: {e}");
            return 1;
        }
    };
    let managed = managed_by(&exe, rpm_distro(), debian_distro());
    if let (Some(m), false) = (&managed, check) {
        say(&format!(
            "This plisp was installed by {}, so it is not replaced here.\nUpgrade it with: {}",
            m.by, m.command
        ));
        return 1;
    }
    let cfg = match Cfg::load() {
        Ok(c) => c,
        Err(e) => {
            crate::errln!("plisp: {e}");
            return 1;
        }
    };
    let (latest_v, tag) = match latest(&cfg) {
        Ok(x) => x,
        Err(e) => {
            crate::errln!("plisp: cannot check for a new version: {e}");
            return 1;
        }
    };
    match compare(current, latest_v) {
        Verdict::UpToDate => {
            say(&format!("p'lisp {current} is the latest version."));
            return 0;
        }
        Verdict::Older => {
            crate::errln!(
                "plisp: the latest release is {latest_v}, older than the {current} you run. Not downgrading."
            );
            return 1;
        }
        Verdict::Newer => {}
    }
    if check {
        say(&format!(
            "p'lisp {latest_v} is available (you have {current})."
        ));
        match &managed {
            Some(m) => say(&format!("Upgrade it with: {}", m.command)),
            None => match asset_name(std::env::consts::OS, std::env::consts::ARCH) {
                None => say(&format!(
                    "plisp upgrade does not support this system. Download it from {RELEASES_PAGE}"
                )),
                Some(_) if cfg.keys.is_empty() => say(&format!("But {}", no_key_message(&tag))),
                Some(asset) => match fetch_sig(&cfg, &tag, asset) {
                    Ok(_) => say("Run plisp upgrade to install it."),
                    Err(e) => say(&format!("But {e}")),
                },
            },
        }
        return 0;
    }
    let Some(asset) = asset_name(std::env::consts::OS, std::env::consts::ARCH) else {
        crate::errln!(
            "plisp: no automatic upgrade for {} {}. Download {latest_v} from {RELEASES_PAGE}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        return 1;
    };
    say(&format!("Downloading p'lisp {latest_v}..."));
    let bin = match fetch_verified(&cfg, &tag, asset) {
        Ok(b) => b,
        Err(e) => {
            crate::errln!("plisp: not upgraded: {e}. Your plisp {current} is unchanged.");
            return 1;
        }
    };
    match install(&exe, &bin, latest_v) {
        Ok(()) => {
            say(&format!("Upgraded p'lisp {current} to {latest_v}."));
            0
        }
        Err(e) => {
            crate::errln!("plisp: not upgraded: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_compare_by_number_not_text() {
        assert_eq!(compare(v("0.1.2"), v("0.1.10")), Verdict::Newer);
        assert_eq!(compare(v("0.1.2"), v("0.1.2")), Verdict::UpToDate);
        assert_eq!(compare(v("0.2.0"), v("0.1.9")), Verdict::Older);
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.3-rc1",
            "01a.2.3",
            "1..3",
            "+1.2.3",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn package_managers_are_named() {
        let m = |p: &str, rpm| managed_by(Path::new(p), rpm, true).map(|m| m.command);
        assert_eq!(
            m("/opt/homebrew/Cellar/plisp/0.1.2/bin/plisp", false),
            Some("brew upgrade plisp")
        );
        assert_eq!(
            m("/opt/linuxbrew/Cellar/plisp/0.1.2/bin/plisp", false),
            Some("brew upgrade plisp")
        );
        assert_eq!(
            m("/usr/bin/plisp", false),
            Some("sudo apt update && sudo apt install --only-upgrade plisp")
        );
        assert_eq!(m("/usr/bin/plisp", true), Some("sudo dnf upgrade plisp"));
        assert_eq!(
            managed_by(Path::new("/usr/bin/plisp"), false, false)
                .unwrap()
                .by,
            "your system package manager"
        );
        assert_eq!(
            signed_comment("v0.1.3", "plisp-linux-x64"),
            "plisp v0.1.3 plisp-linux-x64.tar.gz"
        );
        assert_eq!(
            m("/nix/store/abc-plisp/bin/plisp", false),
            Some("nix profile upgrade plisp")
        );
        assert_eq!(
            m("/usr/lib/node_modules/@playplisp/plisp/bin/plisp", false),
            Some("npm update -g @playplisp/plisp")
        );
        assert_eq!(
            m(r"D:\scoop\apps\plisp\0.1.2\plisp.exe", false),
            Some("scoop update plisp")
        );
        assert_eq!(
            m(r"C:\ProgramData\chocolatey\lib\plisp\plisp.exe", false),
            Some("choco upgrade plisp")
        );
        assert!(
            m("/opt/dev/.cargo/bin/plisp", false)
                .unwrap()
                .starts_with("cargo install")
        );
        // Installed by hand: ours to replace.
        assert_eq!(m("/usr/local/bin/plisp", false), None);
        assert_eq!(m("/opt/dev/bin/plisp", false), None);
    }

    #[test]
    fn assets_follow_the_release_names() {
        assert_eq!(asset_name("linux", "arm"), Some("plisp-linux-armhf"));
        assert_eq!(asset_name("macos", "aarch64"), Some("plisp-macos-arm64"));
        assert_eq!(asset_name("windows", "x86_64"), None);
    }

    #[test]
    fn checksum_must_match() {
        let h: String = Sha256::digest(b"abc")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(check_sha256(b"abc", format!("{h}  plisp.tar.gz\n").as_bytes()).is_ok());
        assert!(check_sha256(b"abd", format!("{h}  plisp.tar.gz\n").as_bytes()).is_err());
        assert!(check_sha256(b"abc", b"nothex").is_err());
        assert!(check_sha256(b"abc", b"").is_err());
    }

    fn tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut t = tar::Builder::new(Vec::new());
        for (p, d) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(d.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            t.append_data(&mut h, p, *d).unwrap();
        }
        let raw = t.into_inner().unwrap();
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut e, &raw).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn only_the_plisp_file_is_taken() {
        let a = tgz(&[
            ("plisp-linux-x64/README.md", b"r"),
            ("plisp-linux-x64/plisp", b"BIN"),
        ]);
        assert_eq!(extract_plisp(&a).unwrap(), b"BIN");
        // A plisp file in the wrong place does not count.
        assert!(extract_plisp(&tgz(&[("plisp", b"x")])).is_err());
        assert!(extract_plisp(&tgz(&[("a/b/plisp", b"x")])).is_err());
        assert!(extract_plisp(&tgz(&[("d/other", b"x")])).is_err());
        assert!(extract_plisp(b"not gzip").is_err());
    }
}
