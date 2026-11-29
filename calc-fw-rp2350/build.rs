use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Rebuild when this git file changes. Only for files that exist: cargo treats a missing
/// `rerun-if-changed` path as always changed, which would rebuild on every build.
fn watch_git_path(what: &str) {
    if let Some(p) = git(&["rev-parse", "--path-format=absolute", "--git-path", what])
        && Path::new(&p).exists()
    {
        println!("cargo:rerun-if-changed={p}");
    }
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-changed=build.rs");

    // The short git hash About shows; "-" when there is no git or no checkout (a source tarball).
    let hash = git(&["rev-parse", "--short=8", "HEAD"]).unwrap_or_else(|| "-".to_string());
    println!("cargo:rustc-env=CALC_BUILD_HASH={hash}");
    // A commit moves the branch ref, not HEAD (HEAD only names the branch), so watch all three:
    // HEAD (a checkout or a detached commit; a worktree has its own), the ref HEAD points at
    // (`refs/heads/<branch>`, shared by all worktrees), and `packed-refs` (where that ref lives
    // after `git gc` / `git pack-refs`).
    watch_git_path("HEAD");
    if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watch_git_path(&r);
    }
    watch_git_path("packed-refs");
}
