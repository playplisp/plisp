//! Sets `has_bud_fixtures` when the signed firmware fixtures exist (web/test/fixtures/firmware).
//!
//! The public export does not ship those fixtures (they hold the test key and test images), so the
//! tests that read them are compiled out there, with a build warning. In our own repo a missing
//! fixture directory is a build error: the tests must never be skipped unnoticed.
use std::path::Path;

fn main() {
    // Read at run time: a copied target/ may re-run a build script compiled in another tree.
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let root = Path::new(&manifest);
    let fixtures = root.join("../web/test/fixtures/firmware");
    println!("cargo::rustc-check-cfg=cfg(has_bud_fixtures)");
    println!("cargo::rerun-if-changed=build.rs");
    // Only paths that exist: cargo re-runs a script whose watched path is missing on every build.
    for watched in [
        "../web/test/fixtures/firmware",
        "../tools/public-export/config.edn",
    ] {
        if root.join(watched).exists() {
            println!("cargo::rerun-if-changed={watched}");
        }
    }
    if fixtures.join("index.json").is_file() {
        println!("cargo::rustc-cfg=has_bud_fixtures");
    } else if root.join("../tools/public-export/config.edn").is_file() {
        panic!(
            "the firmware fixtures are missing at {}: in this repo the bud tests must not be skipped",
            fixtures.display()
        );
    } else {
        println!(
            "cargo::warning=firmware fixtures not present: the signed-manifest bud tests are skipped"
        );
    }
}
