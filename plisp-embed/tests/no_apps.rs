//! LIB1-T1 (TB-16-F1): calc-core built without its `apps` feature links no baked app image, and the
//! language still works.
//!
//! Run it alone: `cargo test -p plisp-embed --test no_apps`. Cargo unifies features across one build,
//! so in `cargo test` over every default member another crate turns calc-core's default `apps` feature
//! back on. Then the strict check cannot hold, and the test says so and checks only what holds in both
//! builds (`rt-host-contract.md` §2.3, build notes).
use calc_core::image;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard};

/// `image::APPS_OFF` is one global, and cargo runs these tests on parallel threads. Every test that reads
/// or sets it holds this lock, so no test sees another one's switch.
static APPS_SWITCH: Mutex<()> = Mutex::new(());

fn hold_switch() -> MutexGuard<'static, ()> {
    APPS_SWITCH.lock().unwrap_or_else(|e| e.into_inner())
}

/// The 31 baked app images on `main` when this test was written (TB-16-F1).
const BAKED_APPS: usize = 31;

fn unified_build() -> bool {
    image::app_count() != 0
}

#[test]
fn no_app_image_is_looked_in() {
    let _switch = hold_switch();
    if unified_build() {
        eprintln!(
            "no_apps: calc-core was built WITH the apps feature (feature unification); \
             the strict check needs `cargo test -p plisp-embed --test no_apps` alone"
        );
        assert!(image::app_count() >= BAKED_APPS);
        return;
    }
    assert_eq!(image::app_count(), 0);
    // A baked app's text finds no image: every app loads from its source, as an installed app does.
    assert!(image::app("(defapp plisp.app.none)").is_none());
}

#[test]
fn apps_off_still_switches_the_app_images_off() {
    // The run-time switch has users (calc-bench). Without the feature it is a no-op.
    let _switch = hold_switch();
    let before = image::app_count();
    image::APPS_OFF.store(true, Relaxed);
    assert_eq!(image::app_count(), 0);
    image::APPS_OFF.store(false, Relaxed);
    assert_eq!(image::app_count(), before);
}

#[test]
fn the_language_and_its_libraries_still_run() {
    let _switch = hold_switch();
    let env = calc_core::Env::with_prelude();
    let run = |src: &str| calc_core::rep(src, &env).unwrap_or_else(|e| panic!("{src}: {e}"));
    assert_eq!(run("(+ 1 2)"), "3");
    assert_eq!(run("(reduce + (range 100))"), "4950");
    assert_eq!(run("(defn sq [x] (* x x))"), "#'user/sq");
    assert_eq!(run("(map sq [1 2 3])"), "(1 4 9)");
    // The library images are still there: the prelude is image code, not source read at start.
    assert_eq!(image::libs().len(), 5);
    assert!(!image::libs()[0].forms.is_empty());
}
