//! Apps: the simulator window, or no window (docs/design/plisp-command.md §3).
use crate::source;
use std::path::{Path, PathBuf};

/// A program that defines an app, with the neighbour files it requires, in load order.
#[cfg_attr(not(feature = "sim"), allow(dead_code))]
pub struct App {
    pub name: String,
    pub main: String,
    pub files: Vec<String>,
    pub paths: Vec<PathBuf>,
}

/// None: the file does not define an app.
pub fn collect(path: &Path) -> Result<Option<App>, String> {
    let text = source::read_file(path)?;
    let Some((var, name)) = source::defapp(&text) else {
        return Ok(None);
    };
    let Some(ns) = source::ns_name(&text) else {
        return Err(format!(
            "{}: an app needs an ns form at the top, for example\n  (ns my.game (:require [plisp.app :refer [defapp]]))",
            path.display()
        ));
    };
    let roots = source::roots(path, &text);
    let (mut files, mut paths) = (Vec::new(), Vec::new());
    add(path, text, &roots, &mut files, &mut paths, &mut vec![])?;
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Some(App {
        name: name.unwrap_or(stem).chars().take(21).collect(),
        main: format!("{ns}/{var}"),
        files,
        paths,
    }))
}

fn add(
    path: &Path,
    text: String,
    roots: &[PathBuf],
    files: &mut Vec<String>,
    paths: &mut Vec<PathBuf>,
    open: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if paths.contains(&key) || open.contains(&key) {
        return Ok(());
    }
    open.push(key.clone());
    for part in calc_core::clojure_app::top_level_forms(&text) {
        let Ok(f) = calc_core::read(part) else {
            continue;
        };
        for ns in source::requires(&f) {
            if let Some(p) = source::find_ns_file(roots, &ns) {
                let t = source::read_file(&p)?;
                add(&p, t, roots, files, paths, open)?;
            }
        }
    }
    open.pop();
    files.push(text);
    paths.push(key);
    Ok(())
}

#[cfg(not(feature = "sim"))]
pub fn open(_file: Option<&Path>, _headless: bool) -> i32 {
    crate::errln!(
        "plisp: this build has no simulator. Build it with --features sim, or install a release."
    );
    1
}

#[cfg(feature = "sim")]
pub use window::open;

#[cfg(feature = "sim")]
mod window {
    use super::{App, collect};
    use calc_core::wheel::Side;
    use calc_sim::CalcSimApp;
    use calc_sim::app::EmbedIn;
    use calc_sim::embed::{Envelope, HostMsg, SimMsg};
    use eframe::egui;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime};

    fn install(sim: &CalcSimApp, app: &App) {
        let msg = HostMsg::Install {
            app: "user/program".into(),
            name: app.name.clone(),
            files: app.files.clone(),
            main: app.main.clone(),
            open: true,
            solo: false,
            instant: true,
            autoplay: false,
            side: Side::Right,
            paths: Vec::new(),
            data: Vec::new(),
        };
        sim.embed_inbox()
            .borrow_mut()
            .push_back(EmbedIn::Msg(Envelope { id: Some(1.0), msg }));
    }

    fn errors(sim: &mut CalcSimApp) -> Vec<String> {
        sim.take_embed_out()
            .into_iter()
            .filter_map(|m| match m {
                SimMsg::Error { message, .. } => Some(message),
                _ => None,
            })
            .collect()
    }

    struct Window {
        sim: CalcSimApp,
        file: Option<PathBuf>,
        watched: Vec<(PathBuf, Option<SystemTime>)>,
        looked: Instant,
    }

    fn stamp(p: &Path) -> Option<SystemTime> {
        std::fs::metadata(p).and_then(|m| m.modified()).ok()
    }

    impl Window {
        /// Load `file` into the simulator; a program with an error leaves the open one running.
        fn load(&mut self) {
            let Some(file) = self.file.clone() else {
                return;
            };
            match collect(&file) {
                Ok(Some(app)) => {
                    self.watched = app.paths.iter().map(|p| (p.clone(), stamp(p))).collect();
                    install(&self.sim, &app);
                    return;
                }
                Ok(None) => crate::errln!(
                    "plisp: {} does not define an app (no defapp).",
                    file.display()
                ),
                Err(e) => crate::errln!("plisp: {e}"),
            }
            self.watched = vec![(file.clone(), stamp(&file))];
        }
    }

    impl eframe::App for Window {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            let dropped = ui
                .ctx()
                .input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
            if let Some(p) = dropped {
                self.file = Some(p);
                self.load();
            }
            if self.looked.elapsed() > Duration::from_millis(400) {
                self.looked = Instant::now();
                if self.watched.iter().any(|(p, t)| stamp(p) != *t) {
                    self.load();
                }
            }
            ui.ctx().request_repaint_after(Duration::from_millis(400));
            self.sim.frame_ui(ui);
            for e in errors(&mut self.sim) {
                crate::errln!("Error: {e}");
            }
        }

        /// The theme's page colour, as the simulator's own window clears to.
        fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
            eframe::App::clear_color(&self.sim, visuals)
        }
    }

    fn sim() -> CalcSimApp {
        let sim = CalcSimApp::new_embed(true);
        sim.embed_inbox().borrow_mut().push_back(EmbedIn::Attach);
        sim
    }

    pub fn open(file: Option<&Path>, headless: bool) -> i32 {
        if let Some(f) = file {
            match collect(f) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    crate::errln!(
                        "plisp: {0} does not define an app (no defapp). Run it with plisp {0}.",
                        f.display()
                    );
                    return 1;
                }
                Err(e) => {
                    crate::errln!("plisp: {e}");
                    return 2;
                }
            }
        }
        if headless {
            return run_headless(file);
        }
        let mut w = Window {
            sim: sim(),
            file: file.map(Path::to_path_buf),
            watched: vec![],
            looked: Instant::now(),
        };
        w.load();
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_title("p'lisp")
                .with_inner_size([560.0, 590.0]),
            ..Default::default()
        };
        match eframe::run_native("plisp", options, Box::new(move |_| Ok(Box::new(w)))) {
            Ok(()) => 0,
            Err(e) => {
                crate::errln!(
                    "plisp: can't open a window: {e}. With --headless, plisp needs no window."
                );
                1
            }
        }
    }

    /// A few seconds of frames with no window, then the screen as text.
    fn run_headless(file: Option<&Path>) -> i32 {
        let mut s = sim();
        let ctx = egui::Context::default();
        let mut failed = false;
        for n in 0..120 {
            // The app is sent once the start animation is over.
            if n == 60
                && let Some(Ok(Some(app))) = file.map(collect)
            {
                install(&s, &app);
            }
            let size = egui::vec2(560.0, 820.0);
            let raw = egui::RawInput {
                time: Some(f64::from(n) * 0.05),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| s.frame_ui(ui));
            out.textures_delta.clear();
            for e in errors(&mut s) {
                crate::errln!("Error: {e}");
                failed = true;
            }
        }
        if failed {
            return 1;
        }
        let fb = s.framebuffer();
        let (w, h) = fb.size_px();
        for y in (0..h).step_by(2) {
            let line: String = (0..w)
                .map(|x| match (fb.lit(x, y), y + 1 < h && fb.lit(x, y + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    _ => ' ',
                })
                .collect();
            crate::out(&format!("{}\n", line.trim_end()));
        }
        0
    }
}
