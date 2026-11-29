//! Liveness costs no heap that is not given back (bytecode-vm-memo.md §8.5). One test per binary:
//! the meter is process-wide.
use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::mem::{self, Metered};
use calc_core::wheel::Wheel;
use std::borrow::Cow;

#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

#[test]
fn a_thousand_edits_and_new_names_keep_the_heap() {
    let text = calc_core::expand::expand_source(include_str!("../../apps/flap/src/plisp/flap.clj")).unwrap();
    let src: &'static AppSource = Box::leak(Box::new(AppSource {
        id: AppId::from_static("plisp/flap"),
        name: Cow::Borrowed("Flap"),
        files: Cow::Owned(vec![Cow::Owned(text)]),
        app_var: Cow::Borrowed("plisp.flap/flap-app"),
        screen: (128, 64),
        check_manifest: false,
    }));
    mem::scoped(|| {
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::new(src);
        app.on_resume(&mut svc);
        app.on_wheel(Wheel::Click, calc_core::wheel::Side::Right, &mut svc);
        let mut step = |app: &mut ClojureApp, i: usize| {
            app.live_eval(&format!("(defn edited [x] (str (+ x {i}) \"a text of edit {i}\")) (edited 1)"), &mut svc).unwrap();
            svc.tick(50);
            app.tick(&mut svc);
            assert!(!app.failed(), "{}", app.error_text());
        };
        (0..50).for_each(|i| step(&mut app, i));
        // the game's own state may move a little; the edits must not add up
        let before = mem::in_use();
        (50..1050).for_each(|i| step(&mut app, i));
        let after = mem::in_use();
        assert!(after < before + 4096, "{before} -> {after}");

        // a new name makes every function compile again: each goes back to its flash words
        let mut svc = MemoryServices::default();
        let mut one = |app: &mut ClojureApp, i: usize| {
            app.live_eval(&format!("(def new-name-{i} {i})"), &mut svc).unwrap();
            svc.tick(50);
            app.tick(&mut svc);
        };
        (0..5).for_each(|i| one(&mut app, i));
        let before = mem::in_use();
        (5..25).for_each(|i| one(&mut app, i));
        let per_name = mem::in_use().saturating_sub(before) / 20;
        assert!(per_name < 1024, "{per_name} bytes for each new name");
    });
}
