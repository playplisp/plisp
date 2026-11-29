//! SCR1-T4 (docs/plans/screen-160x120.md §4): the action games stretch to the whole screen.
//!
//! Each game says `:screen :stretch` (CADR-0197 decision 3), so at 200 x 120 and 160 x 120 it is
//! not boxed in a 128 x 64 window: nothing is clipped, something reaches the right edge, and the
//! text and the static layout stay on the screen. The game then plays for a while and its texts
//! and its screen-wide lines still fit. (The bb transcripts cannot prove the stretch: the bb
//! runner never boxes. The bb-only Runner in apps/runner-game draws sprites by name, so its
//! proof is its transcripts at 160 x 120 and 200 x 120.)
use calc_core::app::App;
use calc_core::view::AppView;
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::view::DrawCmd;
use calc_core::{Input, Key, MemoryServices};
use std::borrow::Cow;
use std::rc::Rc;

/// A game's source as the package build makes it (macros expanded on the host, CADR-0074), on a
/// screen of `w` x `h`.
macro_rules! game {
    ($f:ident, $id:literal, $name:literal, $var:literal, $($file:literal),+) => {
        fn $f(screen: (i32, i32)) -> Rc<AppSource> {
            let files = [$(include_str!(concat!("../../apps/", $file))),+];
            let files: Vec<Cow<'static, str>> = files
                .into_iter()
                .map(|t| {
                    if calc_core::expand::mentions_macros(t) {
                        Cow::Owned(calc_core::expand::expand_source(t).expect($id))
                    } else {
                        Cow::Borrowed(t)
                    }
                })
                .collect();
            Rc::new(AppSource {
                id: calc_core::app::AppId::from_static($id),
                name: Cow::Borrowed($name),
                files: files.into(),
                app_var: Cow::Borrowed($var),
                screen,
                check_manifest: true,
            })
        }
    };
}
game!(paddle, "plisp/paddle", "Paddle", "plisp.paddle/paddle", "paddle/src/plisp/paddle.clj");
game!(flap, "plisp/flap", "Flap", "plisp.flap/flap-app", "flap/src/plisp/flap.clj");
game!(flameball, "plisp/flameball", "Flameball", "plisp.flameball/flameball", "flameball/src/plisp/flameball.clj");
game!(runner_mini, "plisp/runner", "Runner", "plisp.runner-mini/runner-app", "runner-mini/src/plisp/runner_mini.clj");
game!(mini_snake, "plisp/snake-mini", "Mini Snake", "plisp.snake-mini/snake", "snake-mini/src/plisp/snake_mini.clj");
game!(
    slipstream, "plisp/slipstream", "Slipstream", "plisp.slipstream/slipstream",
    "slipstream/src/plisp/slipstream/view3d.clj", "slipstream/src/plisp/slipstream/world.clj",
    "slipstream/src/plisp/slipstream/view.clj", "slipstream/src/plisp/slipstream.clj"
);

const SCREENS: [(i32, i32); 2] = [(200, 120), (160, 120)];

fn cmds(app: &ClojureApp) -> Vec<DrawCmd> {
    match app.view() {
        AppView::Draw(c) => c.to_vec(),
        other => panic!("not a draw view: {other:?}"),
    }
}

/// The right-most pixel column a command covers, for the ones that span a box or a line.
fn right_edge(c: &DrawCmd) -> Option<i32> {
    match c {
        DrawCmd::Fill { x, w, .. } | DrawCmd::Rect { x, w, .. } | DrawCmd::Invert { x, w, .. } => Some(x + w - 1),
        DrawCmd::Dither { x, w, .. } => Some(x + w - 1),
        DrawCmd::Line { x0, x1, .. } => Some(*x0.max(x1)),
        DrawCmd::Text { x, align: calc_core::view::Align::Right, .. } => Some(*x),
        _ => None,
    }
}

/// Commands that must stay on the screen in any frame: text anchors, and the level lines and
/// boxes that start at the left edge (the ground, the HUD rule, the inverted screen); a banked
/// horizon may run off the bottom, as on 128 x 64. Moving things
/// (pipes, cacti, blocks) may enter from the right and leave on the left.
fn off_screen(c: &DrawCmd, w: i32, h: i32) -> bool {
    let inside = |x: i32, y: i32| (0..w).contains(&x) && (0..h).contains(&y);
    match c {
        DrawCmd::Text { x, y, .. } => !inside(*x, *y),
        DrawCmd::Line { x0: 0, y0, x1, y1, .. } if y0 == y1 => !inside(0, *y0) || !inside(*x1, *y1),
        DrawCmd::Fill { x: 0, y, w: bw, h: bh, .. }
        | DrawCmd::Invert { x: 0, y, w: bw, h: bh }
        | DrawCmd::Dither { x: 0, y, w: bw, h: bh, .. } => !inside(0, *y) || !inside(bw - 1, y + bh - 1),
        _ => false,
    }
}

fn check(name: &str, w: i32, h: i32, c: &[DrawCmd]) {
    let bad: Vec<_> = c.iter().filter(|d| off_screen(d, w, h)).collect();
    assert!(bad.is_empty(), "{name} at {w}x{h}: off the screen: {bad:?}");
}

/// The game launched at `w` x `h`: not boxed, reaching the right edge, all on the screen; then
/// started (5 and the wheel's click) and played for `frames` ticks, still on the screen.
fn stretches(name: &str, src: fn((i32, i32)) -> Rc<AppSource>, start: Input) {
    for (w, h) in SCREENS {
        let mut svc = MemoryServices::default();
        svc.tick(1000);
        let mut app = ClojureApp::installed(src((w, h)));
        app.on_resume(&mut svc);
        if app.help_open() {
            app.on_key(Input::Key(Key::C), &mut svc);
        }
        assert!(!app.failed(), "{name}: {}", app.error_text());
        let c = cmds(&app);
        assert!(!c.iter().any(|d| matches!(d, DrawCmd::Clip { .. })), "{name} not boxed at {w}x{h}: {c:?}");
        assert!(
            c.iter().any(|d| right_edge(d) == Some(w - 1)),
            "{name}: something at the right edge of {w}x{h}: {c:?}"
        );
        check(name, w, h, &c);
        // Before the game starts nothing moves yet: every sprite is wholly on the screen too.
        let out: Vec<_> = c
            .iter()
            .filter(|d| matches!(d, DrawCmd::Sprite { x, y, w: sw, h: sh, .. }
                if *x < 0 || *y < 0 || x + sw > w || y + sh > h))
            .collect();
        assert!(out.is_empty(), "{name} at {w}x{h}: a sprite off the screen: {out:?}");
        app.on_key(start.clone(), &mut svc);
        for i in 0..60 {
            svc.tick(50);
            app.tick(&mut svc);
            if i % 3 == 0 {
                app.on_key(Input::Key(Key::Digit(5)), &mut svc);
            }
            assert!(!app.failed(), "{name}: {}", app.error_text());
            check(name, w, h, &cmds(&app));
        }
    }
}

#[test]
fn paddle_stretches_to_the_whole_screen() {
    stretches("Paddle", paddle, Input::Key(Key::Eq));
}

#[test]
fn flap_stretches_to_the_whole_screen() {
    stretches("Flap", flap, Input::Key(Key::Eq));
}

#[test]
fn flameball_stretches_to_the_whole_screen() {
    stretches("Flameball", flameball, Input::Key(Key::Eq));
}

#[test]
fn runner_stretches_to_the_whole_screen() {
    stretches("Runner", runner_mini, Input::Key(Key::Eq));
}

#[test]
fn mini_snake_stretches_to_the_whole_screen() {
    stretches("Mini Snake", mini_snake, Input::Key(Key::Eq));
}

#[test]
fn slipstream_stretches_to_the_whole_screen() {
    stretches("Slipstream", slipstream, Input::Key(Key::Digit(5)));
}

/// Flap on a wide screen: every new pipe comes in past the right edge, never in the middle (the
/// pipes once covered only about 156 px, whatever the width).
#[test]
fn flap_pipes_come_in_past_the_right_edge_of_any_screen() {
    // 100 ticks a call, so each call stays inside the evaluator's step budget.
    const FIRST_SEEN: &str = "(ns plisp.flap)
(defn at [s i] (nth s i))
(defn start [w h] [(new-game {:screen {:w w :h h} :seed 7 :best 0}) 100000 0])
(defn run [[m low added]]
  (loop [m m k 0 low low added added]
    (if (= k 100)
      [m low added]
      (let [was (:x (last (:pipes m)))
            m (tick m)
            now (:x (last (:pipes m)))
            new? (> now was)]
        (recur m (inc k) (if new? (min low (quot now sub)) low) (if new? (inc added) added))))))";
    use calc_core::value::Value;
    for (w, h) in [(128, 64), (160, 120), (200, 120)] {
        let base = flap((w, h));
        let mut files = base.files.to_vec();
        files.push(Cow::Borrowed(FIRST_SEEN));
        let src = Rc::new(AppSource { files: files.into(), ..(*base).clone() });
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        app.on_resume(&mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        let mut s = app.call_var("plisp.flap/start", vec![Value::Int(w as i64), Value::Int(h as i64)]).expect("start");
        for _ in 0..6 {
            s = app.call_var("plisp.flap/run", vec![s]).expect("run");
        }
        let n = |i: i64| match app.call_var("plisp.flap/at", vec![s.clone(), Value::Int(i)]) {
            Ok(Value::Int(x)) => x,
            other => panic!("{other:?}"),
        };
        assert!(n(2) >= 2, "pipes came in on {w}x{h}: {}", n(2));
        assert!(n(1) >= w as i64, "a new pipe at x {} on {w}x{h}", n(1));
    }
}
