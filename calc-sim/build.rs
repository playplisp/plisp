//! Captures the git short hash for About (`CALC_SIM_GIT_HASH`); "-" when git is unavailable
//! (CI without a checkout, a source tarball).
use std::process::Command;

#[path = "build_face.rs"]
mod build_face;

fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).output().ok()?;
    if !o.status.success() {
        return None;
    }
    let s = String::from_utf8(o.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// The baked Clojure apps whose source uses the game macros: the package build expands them on
/// the host (CADR-0074), and `builtin_apps.rs` includes the expanded text from OUT_DIR.
const EXPAND: [(&str, &str); 10] = [
    ("../apps/paddle/src/plisp/paddle.clj", "paddle.clj"),
    (
        "../apps/snake-mini/src/plisp/snake_mini.clj",
        "snake_mini.clj",
    ),
    ("../apps/flap/src/plisp/flap.clj", "flap.clj"),
    ("../apps/tally/src/plisp/tally.clj", "tally.clj"),
    ("../apps/timer/src/plisp/timer.clj", "timer.clj"),
    ("../apps/resistor/src/plisp/resistor.clj", "resistor.clj"),
    ("../apps/plot/src/plisp/plot.clj", "plot.clj"),
    ("../apps/rps-mini/src/plisp/rps_mini.clj", "rps_mini.clj"),
    ("../apps/steps/src/plisp/steps.clj", "steps.clj"),
    ("../apps/beam/src/plisp/beam.clj", "beam.clj"),
];

fn main() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    for (src, name) in EXPAND {
        println!("cargo:rerun-if-changed={src}");
        let text = std::fs::read_to_string(src).expect("a baked app's source");
        let expanded =
            calc_core::expand::expand_source(&text).unwrap_or_else(|e| panic!("{src}: {e}"));
        std::fs::write(out.join(name), expanded).expect("write the expanded source");
    }
    build_face::write(&out);
    let hash = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "-".to_string());
    println!("cargo:rustc-env=CALC_SIM_GIT_HASH={hash}");
    println!("cargo:rerun-if-changed=build.rs");
    // Rebuild when the checked-out commit changes: HEAD (the right path in a worktree too), the
    // ref it points to, and packed-refs.
    let mut paths = vec![git(&["rev-parse", "--git-path", "HEAD"])];
    if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
        paths.push(git(&["rev-parse", "--git-path", &r]));
    }
    paths.push(git(&["rev-parse", "--git-path", "packed-refs"]));
    // A missing path would make cargo rebuild every time, so only paths that exist are watched.
    for p in paths.into_iter().flatten() {
        if std::path::Path::new(&p).exists() {
            println!("cargo:rerun-if-changed={p}");
        }
    }
}
