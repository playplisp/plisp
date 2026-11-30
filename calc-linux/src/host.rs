//! The station: one p'lisp app on `LinuxServices` (with its Services v6 host, CADR-0215), the
//! rig's buttons turned into keys, and its view drawn into a frame. `plisp-rig` runs `step` every
//! 20 ms; the harness runs it with fakes and a fake clock.
use crate::frame::{self, Frame16};
use crate::pins::{Line, Lines};
use crate::services::LinuxServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::view::AppView;
use calc_core::{Input, Key};
use std::borrow::Cow;
use std::rc::Rc;

pub const TICK_MS: u64 = 20;

/// The app from its source files (`app_var` is `ns/name`), on the rig's logical screen.
pub fn source(id: &'static str, name: &str, files: Vec<String>, app_var: &str) -> Rc<AppSource> {
    Rc::new(AppSource {
        id: AppId::from_static(id),
        name: Cow::Owned(name.to_string()),
        files: files.into_iter().map(Cow::Owned).collect::<Vec<_>>().into(),
        app_var: Cow::Owned(app_var.to_string()),
        screen: (frame::W, frame::H),
        check_manifest: false,
    })
}

pub struct Station<L: Lines> {
    pub app: ClojureApp,
    pub svc: LinuxServices<L>,
    /// The buttons' last levels, for edges.
    down: Vec<(Line, bool)>,
    stop_down: bool,
}

impl<L: Lines> Station<L> {
    /// Start the app (its `:init`).
    pub fn start(src: Rc<AppSource>, mut svc: LinuxServices<L>) -> Self {
        let pins = svc.pins().clone();
        for (l, _) in &pins.buttons {
            svc.lines.setup(*l, calc_core::services::PinMode::Down).ok();
        }
        for l in [pins.seated, pins.arm]
            .into_iter()
            .chain(pins.pogo.iter().copied())
            .chain(pins.otp_hold)
            .chain([pins.stop])
        {
            svc.lines.setup(l, calc_core::services::PinMode::Down).ok();
        }
        for l in [pins.power, pins.release] {
            svc.lines.setup(l, calc_core::services::PinMode::Out).ok();
            svc.lines.write(l, false).ok();
        }
        let mut app = ClojureApp::installed(src);
        app.on_resume(&mut svc);
        let down = pins.buttons.iter().map(|(l, _)| (*l, false)).collect();
        Station {
            app,
            svc,
            down,
            stop_down: false,
        }
    }

    /// One tick: ports and tools, buttons, then the app's timers and host events.
    pub fn step(&mut self) {
        // STOP first, before any port or tool moves on: the peer acts, then the app hears :k/c.
        let stop = self.svc.pins().stop;
        let now = self.svc.lines.read(stop).unwrap_or(false);
        if now && !self.stop_down {
            self.svc.stop();
            self.app.on_key(Input::Key(Key::C), &mut self.svc);
        }
        self.stop_down = now;
        self.svc.pump();
        let buttons = self.svc.pins().buttons.clone();
        for (i, (l, key)) in buttons.iter().enumerate() {
            let now = self.svc.lines.read(*l).unwrap_or(false);
            if now && !self.down[i].1 {
                self.app.on_key(Input::Key(*key), &mut self.svc);
            } else if !now && self.down[i].1 {
                self.app.on_key(Input::KeyUp(*key), &mut self.svc);
            }
            self.down[i].1 = now;
        }
        self.app.tick(&mut self.svc);
    }

    /// The app's screen now.
    pub fn frame(&self) -> Frame16 {
        match self.app.view() {
            AppView::Draw(cmds) => frame::render(cmds, frame::W, frame::H),
            _ => Frame16::new(frame::W, frame::H),
        }
    }

    /// The screen with a strip at its right showing the lamps as they are lit (pictures and the
    /// simulator; the real rig has the lamps themselves).
    pub fn picture(&mut self) -> Frame16 {
        let f = self.frame();
        let mut p = Frame16::new(f.w + 24, f.h);
        for y in 0..f.h {
            for x in 0..f.w {
                p.px[(y * p.w + x) as usize] = f.get(x, y);
            }
        }
        p.fill_index(f.w, 0, 24, f.h, frame::INK);
        let lamps = self.svc.pins().lamps.clone();
        for (i, (name, colour)) in [
            ("red", frame::RED),
            ("amber", frame::AMBER),
            ("green", frame::GREEN),
        ]
        .iter()
        .enumerate()
        {
            let lit = lamps
                .get(*name)
                .is_some_and(|l| self.svc.lines.read(*l).unwrap_or(false));
            p.fill_index(
                f.w + 4,
                8 + i as i32 * 24,
                16,
                18,
                if lit { *colour } else { frame::DIM },
            );
        }
        p
    }

    pub fn error(&self) -> &str {
        self.app.error_text()
    }
}
