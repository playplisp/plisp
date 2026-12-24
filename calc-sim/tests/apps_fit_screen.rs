//! Every built-in app fits the panel's screen (the maintainer, 2026-12-23: the screen is 200 x 120, 5:3, and apps laid
//! out for 128 x 64 look cramped, with text on the edge). Each app is launched at the panel's own size
//! (`panel_data::FRAME`). Its instructions screen, its first screen, and the screen after a fixed key script, must have no ink in the outer
//! `MARGIN` dots. `FULL_BLEED` lists the apps whose field or border is meant to touch the edge, each with its
//! reason. A listed app that passes fails the test too ("remove it from the list"), so the list only shrinks.
use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use std::borrow::Cow;
use std::rc::Rc;
use calc_core::keys::{Input, Key};
use calc_core::palette16::PAPER;
use calc_core::view::AppView;
use calc_core::wheel::{Side, Wheel};
use calc_device::screen::render_draw16;

/// Dots at each edge that stay paper.
const MARGIN: u32 = 2;

/// Apps that draw to the edge on purpose. The list only shrinks.
const FULL_BLEED: &[(&str, &str)] = &[
    ("plisp/beam", "its plot fills the screen; its help and key map keep the margin, and the file is 32,736 of 32,768 bytes (WS-AP trims it)"),
    ("site/classic", "the calculator's entry line and tape start at the left edge; its help and key map keep the margin (a main-screen pass is open)"),
    ("site/rpn", "the stack lines start at the left edge; its help and key map keep the margin (a main-screen pass is open)"),
    ("plisp/snake", "the playfield border is the screen edge; it is a game board, not a layout"),
    ("plisp/snake-mini", "the playfield border is the screen edge; it is a game board, not a layout"),
    ("plisp/paddle", "dark court over the whole screen; the court is the screen"),
    ("plisp/flap", "pipes and ground run off the screen edge by design"),
    ("plisp/runner", "the ground line and the score row run to the edge in the side-scroll"),
    ("plisp/flameball", "the ground line runs to the edge in the side-scroll"),
    ("plisp/deepdive", "dark water and the dither field cover the whole screen"),
    ("plisp/slipstream", "dark road view covers the whole screen"),
];

/// Apps with no key map: SHIFT held shows the game.
const GAMES: &[&str] = &[
    "plisp/snake", "plisp/snake-mini", "plisp/paddle", "plisp/flap", "plisp/runner", "plisp/flameball", "plisp/deepdive", "plisp/slipstream",
];

type Factory = fn() -> Box<dyn App>;

fn apps() -> Vec<(&'static str, Factory)> {
    use calc_sim::builtin_apps::*;
    vec![
        ("plisp/snake", make_snake as Factory),
        ("plisp/paddle", make_paddle),
        ("plisp/snake-mini", make_mini_snake),
        ("plisp/flap", make_flap),
        ("plisp/runner", make_runner),
        ("plisp/flameball", make_flameball),
        ("plisp/deepdive", make_deepdive),
        ("plisp/slipstream", make_slipstream),
        ("plisp/rps", make_rps),
        ("plisp/tally", make_tally),
        ("plisp/timer", make_timer),
        ("plisp/converter", make_converter),
        ("plisp/bits", make_bits),
        ("plisp/resistor", make_resistor),
        ("plisp/plot", make_plot),
        ("plisp/steps", make_steps),
        ("plisp/beam", make_beam),
        ("site/classic", make_classic),
        ("site/rpn", make_rpn),
    ]
}

/// An app of the site's own folder (`web/public/apps`), installed as a user would.
fn site_app(id: &'static str, main: &'static str) -> Box<dyn App> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public/apps");
    let text = std::fs::read_to_string(dir.join(format!("{id}.clj"))).unwrap();
    let text = if calc_core::expand::mentions_macros(&text) { calc_core::expand::expand_source(&text).unwrap() } else { text };
    let src = AppSource {
        id: AppId::from_static("user/pending"),
        name: Cow::Borrowed(id),
        files: vec![Cow::Owned(text)].into(),
        app_var: Cow::Borrowed(main),
        screen: calc_sim::builtin_apps::SCREEN,
        check_manifest: false,
    };
    Box::new(ClojureApp::installed(Rc::new(src)))
}
fn make_classic() -> Box<dyn App> {
    site_app("classic", "plisp.classic/classic")
}
fn make_rpn() -> Box<dyn App> {
    site_app("rpn", "plisp.rpn/rpn")
}

/// The first margin pixel that is not the screen's background, as `(x, y)`. The background is paper, or ink when the
/// app paints the whole screen dark (more than 80 of 100 dots are not paper).
fn margin_ink(app: &mut dyn App) -> Option<(u32, u32)> {
    let (w, h) = calc_sim::panel::FRAME;
    let AppView::Draw(cmds) = app.view() else { panic!("not a draw list") };
    let f = render_draw16(&cmds, w, h);
    let not_paper = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| f.get(x as i32, y as i32).is_some_and(|p| p != PAPER)).count();
    let dark = not_paper * 100 > (w * h) as usize * 80;
    let background = if dark { f.get(0, 0) } else { Some(PAPER) };
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .filter(|&(x, y)| x < MARGIN || y < MARGIN || x >= w - MARGIN || y >= h - MARGIN)
        .find(|&(x, y)| f.get(x as i32, y as i32) != background)
}

#[test]
fn every_builtin_app_keeps_its_margin_at_the_panel_size() {
    calc_sim::builtin_apps::set_screen((calc_sim::panel::FRAME.0 as i32, calc_sim::panel::FRAME.1 as i32));
    let mut failed = Vec::new();
    for (id, make) in apps() {
        let mut svc = MemoryServices::default();
        let mut app = make();
        app.on_resume(&mut svc);
        // The instructions screen opens at launch (the host draws it): every app keeps it clear, full-bleed games too.
        let help = margin_ink(&mut *app);
        if let Some((x, y)) = help {
            failed.push(format!("{id}: ink in the margin at ({x}, {y}), instructions screen"));
        }
        app.on_key(Input::Key(Key::Eq), &mut svc);
        for _ in 0..2 {
            svc.tick(50);
            app.tick(&mut svc);
        }
        let mut hit = margin_ink(&mut *app).map(|p| ("first screen", p));
        // The fixed script: a digit, the wheel turned and clicked each side, a few frames, then Eq.
        let keys = [Input::Key(Key::Digit(5)), Input::Key(Key::Digit(2))];
        for k in keys {
            app.on_key(k, &mut svc);
        }
        for side in [Side::Left, Side::Right] {
            app.on_wheel(Wheel::Turn(1), side, &mut svc);
            app.on_wheel(Wheel::Click, side, &mut svc);
        }
        app.on_key(Input::Key(Key::Eq), &mut svc);
        for _ in 0..10 {
            svc.tick(50);
            app.tick(&mut svc);
        }
        if hit.is_none() {
            hit = margin_ink(&mut *app).map(|p| ("after the key script", p));
        }
        // SHIFT held a second: the apps with a key map show it.
        app.on_key(Input::KeyDown(Key::Shift), &mut svc);
        for _ in 0..24 {
            svc.tick(50);
            app.tick(&mut svc);
        }
        // The key map is never exempt: only the games, which have none, may draw to the edge under SHIFT.
        if !GAMES.contains(&id) {
            if let Some((x, y)) = margin_ink(&mut *app) {
                failed.push(format!("{id}: ink in the margin at ({x}, {y}), key map (SHIFT held)"));
            }
        }
        let listed = FULL_BLEED.iter().any(|(n, _)| *n == id);
        match (hit, listed) {
            (Some((when, (x, y))), false) => failed.push(format!("{id}: ink in the margin at ({x}, {y}), {when}")),
            (None, true) if help.is_none() => failed.push(format!("{id} fits now: remove it from FULL_BLEED")),
            _ => {}
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
