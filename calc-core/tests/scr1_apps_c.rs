//! SCR1-T5 (docs/plans/screen-160x120.md): the baked apps of lane APPS-C stretch to the screen they are
//! given (CADR-0197, `:screen :stretch` and `plisp.view`). The bb transcripts prove the layout at each
//! size, but the bb runner never boxes; this proves the device host does not box them either.
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::view::{AppView, DrawCmd};
use calc_core::{Input, Key, MemoryServices};
use std::borrow::Cow;
use std::rc::Rc;

fn deepdive(screen: (i32, i32)) -> Rc<AppSource> {
    Rc::new(AppSource {
        id: AppId::from_static("plisp/deepdive"),
        name: Cow::Borrowed("Deep dive"),
        files: vec![Cow::Borrowed(include_str!("../../apps/deepdive/src/plisp/deepdive.clj"))].into(),
        app_var: Cow::Borrowed("plisp.deepdive/deepdive"),
        screen,
        check_manifest: true,
    })
}

fn cmds(app: &ClojureApp) -> Vec<DrawCmd> {
    match app.view() {
        AppView::Draw(c) => c.to_vec(),
        _ => panic!("not a draw view"),
    }
}

#[test]
fn deepdive_stretches_to_the_whole_screen_at_200x120_and_160x120() {
    for (w, h) in [(200, 120), (160, 120)] {
        let mut svc = MemoryServices::default();
        svc.tick(1000);
        let mut app = ClojureApp::installed(deepdive((w, h)));
        app.on_resume(&mut svc);
        if app.help_open() {
            app.on_key(Input::Key(Key::C), &mut svc);
        }
        assert!(!app.failed(), "{}", app.error_text());
        let c = cmds(&app);
        assert!(!c.iter().any(|d| matches!(d, DrawCmd::Clip { .. })), "not boxed at {w}x{h}: {c:?}");
        // The air strip runs the whole width, the treasure sits at its right edge, and the frame's
        // last command turns the whole screen light on dark.
        assert!(
            c.iter().any(|d| matches!(d, DrawCmd::Fill { x: 0, y: 0, w: fw, h: 7, .. } if *fw == w)),
            "the air strip is {w} wide: {c:?}"
        );
        assert!(
            c.iter().any(|d| matches!(d, DrawCmd::Text { x, y: 1, .. } if *x == w - 1)),
            "the treasure at the right edge of {w}x{h}: {c:?}"
        );
        assert!(
            matches!(c.last(), Some(DrawCmd::Invert { x: 0, y: 0, w: iw, h: ih }) if *iw == w && *ih == h),
            "the whole {w}x{h} screen is inverted: {:?}",
            c.last()
        );
    }
}
