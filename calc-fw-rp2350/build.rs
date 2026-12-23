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
    // The WeAct board of the frankenp'lisp has 16 MB: 8 MB of code, then the store
    // (`lstore::REGION_OFFSET`).
    let mut memory = fs::read_to_string("memory.x").unwrap();
    if env::var_os("CARGO_FEATURE_BOARD_FRANKENPLISP").is_some() {
        assert_eq!(memory.matches("3072K").count(), 2, "memory.x changed");
        memory = memory.replace("3072K", "8192K");
    }
    fs::write(out.join("memory.x"), memory).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(feature = "demo-reel")]
    demo_apps(&out);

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

/// The demo reel's apps (`src/reel.rs`): each source with its macros expanded (CADR-0074) and its
/// comments gone, so the texts fit the flash.
#[cfg(feature = "demo-reel")]
fn demo_apps(out: &Path) {
    const FILES: [&str; 24] = [
        "snake/src/plisp/snake/art.clj",
        "snake/src/plisp/snake/input.clj",
        "snake/src/plisp/snake/rules.clj",
        "snake/src/plisp/snake/view.clj",
        "snake/src/plisp/snake/app.clj",
        "slipstream/src/plisp/slipstream/view3d.clj",
        "slipstream/src/plisp/slipstream/world.clj",
        "slipstream/src/plisp/slipstream/view.clj",
        "slipstream/src/plisp/slipstream.clj",
        "paddle/src/plisp/paddle.clj",
        "snake-mini/src/plisp/snake_mini.clj",
        "flap/src/plisp/flap.clj",
        "runner-mini/src/plisp/runner_mini.clj",
        "flameball/src/plisp/flameball.clj",
        "deepdive/src/plisp/deepdive.clj",
        "rps-mini/src/plisp/rps_mini.clj",
        "tally/src/plisp/tally.clj",
        "timer/src/plisp/timer.clj",
        "converter/src/plisp/converter.clj",
        "bits/src/plisp/bits.clj",
        "resistor/src/plisp/resistor.clj",
        "plot/src/plisp/plot.clj",
        "steps/src/plisp/steps.clj",
        "beam/src/plisp/beam.clj",
    ];
    for f in FILES {
        let src = format!("../apps/{f}");
        println!("cargo:rerun-if-changed={src}");
        let text = fs::read_to_string(&src).expect("a demo app's source");
        let text = calc_core::expand::expand_source(&text).unwrap_or_else(|e| panic!("{src}: {e}"));
        fs::write(out.join(f.replace('/', "_")), text).unwrap();
    }
}
