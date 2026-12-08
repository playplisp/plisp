//! plisp-embed (like calc-core) must build on chips without atomic read-modify-write (ESP32-C3, RP2040, SAMD21):
//! CADR-0323, WS-RT-24. `core::sync::atomic` and `alloc::sync` do not build there, so every atomic
//! comes from `portable_atomic` (and `Arc` from `portable_atomic_util`). The gate does not cross-compile,
//! so this test keeps the rule.

fn scan(dir: &std::path::Path, bad: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            scan(&p, bad);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let s = std::fs::read_to_string(&p).unwrap();
            for (i, l) in s.lines().enumerate() {
                let code = l.split("//").next().unwrap_or("");
                // Paths and grouped imports: `core::sync::{atomic::..}`, `alloc::{sync::Arc}`, `std::sync::atomic`.
                if ["core::sync", "alloc::sync", "sync::Arc", "sync::atomic", "sync::{"].iter().any(|b| code.contains(b)) {
                    bad.push(format!("{}:{}: {}", p.display(), i + 1, l.trim()));
                }
            }
        }
    }
}

#[test]
fn atomics_come_from_portable_atomic() {
    let mut bad = Vec::new();
    scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad);
    assert!(bad.is_empty(), "use portable_atomic, not native atomics (CADR-0323):\n{}", bad.join("\n"));
}
