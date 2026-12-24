//! SCR1-T3 (docs/plans/screen-160x120.md §4, CADR-0197): the utility apps say `:screen :stretch`
//! and lay out with `plisp.view`, so the host gives them the whole screen, not a 128 x 64 box in
//! the middle. The bb transcripts and unit tests prove each layout fits; this proves the stretch
//! on the real host (the bb runner never boxes). The Calculator's view map is laid out by the
//! renderer and always stretches (SCR1-T2).
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::view::{Align, AppView, DrawCmd};
use calc_core::{Input, Key, MemoryServices};
use std::borrow::Cow;
use std::rc::Rc;

fn source(
    id: &'static str,
    name: &'static str,
    var: &'static str,
    file: &'static str,
    screen: (i32, i32),
) -> Rc<AppSource> {
    let file = if calc_core::expand::mentions_macros(file) {
        Cow::Owned(calc_core::expand::expand_source(file).expect(id))
    } else {
        Cow::Borrowed(file)
    };
    Rc::new(AppSource {
        id: AppId::from_static(id),
        name: Cow::Borrowed(name),
        files: vec![file].into(),
        app_var: Cow::Borrowed(var),
        screen,
        check_manifest: true,
    })
}

const UTILITIES: &[(&str, &str, &str, &str)] = &[
    (
        "plisp/tally",
        "Tally",
        "plisp.tally/tally",
        include_str!("../../apps/tally/src/plisp/tally.clj"),
    ),
    (
        "plisp/timer",
        "Timer",
        "plisp.timer/timer",
        include_str!("../../apps/timer/src/plisp/timer.clj"),
    ),
    (
        "plisp/converter",
        "Converter",
        "plisp.converter/converter",
        include_str!("../../apps/converter/src/plisp/converter.clj"),
    ),
    (
        "plisp/bits",
        "Bits",
        "plisp.bits/bits",
        include_str!("../../apps/bits/src/plisp/bits.clj"),
    ),
    (
        "plisp/resistor",
        "Resistor",
        "plisp.resistor/resistor",
        include_str!("../../apps/resistor/src/plisp/resistor.clj"),
    ),
    (
        "plisp/plot",
        "Plot",
        "plisp.plot/plot",
        include_str!("../../apps/plot/src/plisp/plot.clj"),
    ),
    (
        "plisp/steps",
        "Steps",
        "plisp.steps/steps",
        include_str!("../../apps/steps/src/plisp/steps.clj"),
    ),
];

/// The right end (one past the last pixel) of what a command covers, where it is known without
/// font widths.
fn right_end(c: &DrawCmd) -> Option<i32> {
    match c {
        DrawCmd::Rect { x, w, .. }
        | DrawCmd::Fill { x, w, .. }
        | DrawCmd::Invert { x, w, .. }
        | DrawCmd::Dither { x, w, .. }
        | DrawCmd::Sprite { x, w, .. } => Some(x + w),
        DrawCmd::Line { x0, x1, .. } => Some(*x0.max(x1) + 1),
        DrawCmd::Text {
            x,
            align: Align::Right,
            ..
        } => Some(x + 1),
        _ => None,
    }
}

#[test]
fn the_utility_apps_stretch_to_the_whole_screen_at_200x120_and_160x120() {
    for &(id, name, var, file) in UTILITIES {
        for (w, h) in [(200, 120), (160, 120)] {
            let mut svc = MemoryServices::default();
            let mut app = ClojureApp::installed(source(id, name, var, file, (w, h)));
            app.on_resume(&mut svc);
            if app.help_open() {
                app.on_key(Input::Key(Key::C), &mut svc);
            }
            assert!(!app.failed(), "{name} at {w}x{h}: {}", app.error_text());
            let cmds = match app.view() {
                AppView::Draw(c) => c.to_vec(),
                _ => panic!("{name}: not a draw view"),
            };
            assert!(
                !cmds
                    .iter()
                    .any(|c| matches!(c, DrawCmd::Clip { w: 128, h: 64, .. })),
                "{name} is not boxed at {w}x{h}: {cmds:?}"
            );
            let right = cmds.iter().filter_map(right_end).max().unwrap_or(0);
            // The apps stretch to the screen but keep the outer 2 dots clear (test apps_fit_screen):
            // they end within 4 dots of the right edge (3 dots of margin).
            assert!(
                right >= w - 4 && right <= w,
                "{name} reaches the right edge of {w}x{h} (ends at {right}): {cmds:?}"
            );
        }
    }
}
