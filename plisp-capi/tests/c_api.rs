//! LIB1-C1: `plisp.h` from a real C program. Compiles `tests/c/smoke.c` with the system C compiler against
//! this crate's static library and runs it.
use std::path::PathBuf;
use std::process::Command;

/// Finds this crate's static library, or builds it. `cargo test` usually leaves a fresh copy next to the test
/// exe (`target/<profile>/deps`); the copy one level up is refreshed only by `cargo build`. Other target
/// layouts put the test exe elsewhere, so when no copy sits next to the exe, run `cargo build` for the
/// library (debug profile) into this target directory and use the copy it writes.
fn static_lib() -> PathBuf {
    let exe = std::env::current_exe().expect("test exe");
    let next_to_exe = exe.parent().expect("exe dir").join("libplisp_capi.a");
    if next_to_exe.exists() {
        return next_to_exe;
    }
    // CARGO_TARGET_TMPDIR is `<target>/tmp`, so its parent is the target directory of this run.
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).parent().expect("target dir").to_path_buf();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(&cargo)
        .args(["build", "-p", "plisp-capi", "--lib", "--target-dir"])
        .arg(&target)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run cargo build");
    assert!(out.status.success(), "cargo build -p plisp-capi failed:\n{}", String::from_utf8_lossy(&out.stderr));
    // `debug/`, or `<triple>/debug/` when a build target is set: take the newest copy cargo just wrote.
    let candidates = [Some(target.join("debug")), std::env::var("CARGO_BUILD_TARGET").ok().map(|t| target.join(t).join("debug"))];
    candidates
        .into_iter()
        .flatten()
        .map(|d| d.join("libplisp_capi.a"))
        .filter(|p| p.exists())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
        .expect("libplisp_capi.a is missing after cargo build")
}

#[test]
fn plisp_h_smoke_from_c() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let lib = static_lib();
    let exe = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("plisp_smoke_c_{}", std::process::id()));
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let out = Command::new(&cc)
        .args(["-std=c99", "-Wall", "-Werror", "-o"])
        .arg(&exe)
        .arg(root.join("tests/c/smoke.c"))
        .arg("-I")
        .arg(root.join("../plisp-embed/include"))
        .arg(&lib)
        .args(["-lpthread", "-ldl", "-lm"])
        .output()
        .expect("run the C compiler");
    assert!(out.status.success(), "cc failed:\n{}", String::from_utf8_lossy(&out.stderr));
    let run = Command::new(&exe).output().expect("run the C program");
    let (so, se) = (String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success(), "C smoke failed:\n{se}{so}");
    assert!(so.contains("plisp.h smoke: ok"), "{so}");
}
