//! LIB1-C1: `plisp.h` from a real C program. Compiles `tests/c/smoke.c` with the system C compiler against
//! this crate's static library and runs it.
use std::path::PathBuf;
use std::process::Command;

/// `target/<profile>/deps`: where `cargo test` builds this crate's static library (the copy one level up
/// is refreshed only by `cargo build`).
fn target_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("test exe");
    exe.parent().expect("deps dir").to_path_buf()
}

#[test]
fn plisp_h_smoke_from_c() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = target_dir();
    let lib = dir.join("libplisp_capi.a");
    assert!(lib.exists(), "{} is missing: build plisp-capi first", lib.display());
    let exe = dir.join("plisp_smoke_c");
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
