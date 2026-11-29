//! CADR-0153 decision 1: every app in `apps/` gets a needs list, the same list on each run, and
//! every name in it is a name in this build's registry (so a device with this firmware never
//! refuses an app built from this tree).
use calc_core::needs::{core_needs, missing, registry_names};
use std::path::{Path, PathBuf};

fn clj_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            clj_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "clj") {
            out.push(p);
        }
    }
}

#[test]
fn every_app_has_a_deterministic_needs_list_inside_the_registry() {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps");
    let have = registry_names();
    let mut dirs: Vec<_> = std::fs::read_dir(&apps)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    let mut checked = 0;
    for d in dirs {
        // `apps/runner` is the bb app runner (JVM Clojure), not an app.
        if d.file_name().is_some_and(|n| n == "runner") {
            continue;
        }
        let mut files = Vec::new();
        clj_files(&d.join("src"), &mut files);
        if files.is_empty() {
            continue;
        }
        let texts: Vec<String> = files
            .iter()
            .map(|f| std::fs::read_to_string(f).unwrap())
            .collect();
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let a = core_needs(&refs).unwrap_or_else(|e| panic!("{}: {e}", d.display()));
        let b = core_needs(&refs).unwrap();
        assert_eq!(a, b, "{}", d.display());
        assert!(
            a.windows(2).all(|w| w[0] < w[1]),
            "{} not sorted",
            d.display()
        );
        assert!(
            missing(&a, &have).is_empty(),
            "{}: {:?}",
            d.display(),
            missing(&a, &have)
        );
        assert!(!a.is_empty(), "{}", d.display());
        checked += 1;
    }
    assert!(checked >= 10, "only {checked} apps found");
}
