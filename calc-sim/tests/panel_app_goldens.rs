//! 200 x 120 reference pictures of every built-in app's first screen (QA-1, PLI-27).
//!
//! Each app is launched at the panel's own size (`panel::FRAME`), then pressed Eq and ticked twice, the same
//! first screen that `apps_fit_screen.rs` checks for margins. The picture is the calc's 1-bit view: lit = white,
//! on black, like every other golden in `tests/goldens`. Names: `panel-app-<id>-first-200x120`.
//! `REGEN_APPS_GOLDENS=1` writes the files; without it the test compares. It draws what the apps draw: no art
//! changes. The old-size goldens stay as they are.
use calc_core::MemoryServices;
use calc_core::app::App;
use calc_core::keys::{Input, Key};
use calc_core::palette16::PALETTE16;
use calc_core::view::AppView;
use calc_device::screen::render_draw16;

type Factory = fn() -> Box<dyn App>;

fn apps() -> Vec<(&'static str, Factory)> {
    use calc_sim::builtin_apps::*;
    vec![
        ("snake", make_snake as Factory),
        ("paddle", make_paddle),
        ("snake-mini", make_mini_snake),
        ("flap", make_flap),
        ("runner", make_runner),
        ("flameball", make_flameball),
        ("deepdive", make_deepdive),
        ("slipstream", make_slipstream),
        ("rps", make_rps),
        ("tally", make_tally),
        ("timer", make_timer),
        ("converter", make_converter),
        ("bits", make_bits),
        ("resistor", make_resistor),
        ("plot", make_plot),
        ("steps", make_steps),
        ("beam", make_beam),
    ]
}

fn golden_path(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("tests").join("goldens").join(format!("{name}.png"))
}

/// The first screen of `app` as the calc's 1-bit view, lit = white (the golden format).
fn first_screen(app: &mut dyn App, id: &str) -> image::RgbImage {
    let (w, h) = calc_sim::panel::FRAME;
    let mut svc = MemoryServices::default();
    app.on_resume(&mut svc);
    app.on_key(Input::Key(Key::Eq), &mut svc);
    for _ in 0..2 {
        svc.tick(50);
        app.tick(&mut svc);
    }
    let AppView::Draw(cmds) = app.view() else { panic!("{id}: not a draw list") };
    let f = render_draw16(&cmds, w, h);
    let mut img = image::RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let lit = PALETTE16[(f.get(x as i32, y as i32).unwrap() & 15) as usize].lit;
            let v = if lit { 255 } else { 0 };
            img.put_pixel(x, y, image::Rgb([v, v, v]));
        }
    }
    img
}

/// Write (with `REGEN_APPS_GOLDENS=1`) or compare one golden; a problem goes into `failed`.
fn check(name: String, img: image::RgbImage, failed: &mut Vec<String>) {
    let path = golden_path(&name);
    if std::env::var_os("REGEN_APPS_GOLDENS").is_some() {
        img.save(&path).unwrap();
    }
    match image::open(&path) {
        Ok(want) if want.to_rgb8() == img => {}
        Ok(_) => failed.push(format!("{name}: differs (REGEN_APPS_GOLDENS=1 to rewrite)")),
        Err(e) => failed.push(format!("{name}: {e} (REGEN_APPS_GOLDENS=1)")),
    }
}

#[test]
fn every_builtin_app_first_screen_matches_its_200x120_golden() {
    let (w, h) = calc_sim::panel::FRAME;
    assert_eq!((w, h), (200, 120), "the panel's frame");
    calc_sim::builtin_apps::set_screen((w as i32, h as i32));
    let mut failed = Vec::new();
    for (id, make) in apps() {
        let img = first_screen(&mut *make(), id);
        check(format!("panel-app-{id}-first-200x120"), img, &mut failed);
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The apps that are not in the simulator's menu: installed from their source, as the site does.
/// Not here: `pet` and `runner-game`. Their `defsprite` forms need the build's expansion first (`build.rs`), and from raw
/// source they draw "APP ERROR sprite: needs a sprit". A golden of that error would bless a bug.
#[test]
fn the_installed_only_apps_first_screen_match_their_200x120_golden() {
    use calc_core::app::AppId;
    use calc_core::clojure_app::{AppSource, ClojureApp};
    use std::borrow::Cow;
    use std::rc::Rc;
    let (w, h) = calc_sim::panel::FRAME;
    let one = |s: &'static str| vec![Cow::Borrowed(s)];
    let installed: Vec<(&str, &str, Vec<Cow<'static, str>>, &str)> = vec![
        ("classic", "Calc Classic", one(include_str!("../../apps/classic/src/plisp/classic.clj")), "plisp.classic/classic"),
        ("rpn", "Calc RPN", one(include_str!("../../apps/rpn/src/plisp/rpn.clj")), "plisp.rpn/rpn"),
        ("runner-mini", "Runner Mini", one(include_str!("../../apps/runner-mini/src/plisp/runner_mini.clj")), "plisp.runner-mini/runner-app"),
        ("rps-mini", "RPS Mini", one(include_str!("../../apps/rps-mini/src/plisp/rps_mini.clj")), "plisp.rps-mini/rps"),
    ];
    let mut failed = Vec::new();
    for (id, name, files, var) in installed {
        let src = AppSource {
            id: AppId::from_static(Box::leak(format!("user/{id}").into_boxed_str())),
            name: Cow::Owned(name.to_string()),
            files: Cow::Owned(files),
            app_var: Cow::Owned(var.to_string()),
            screen: (w as i32, h as i32),
            check_manifest: false,
        };
        let mut app = ClojureApp::installed(Rc::new(src));
        check(format!("panel-app-{id}-first-200x120"), first_screen(&mut app, id), &mut failed);
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
