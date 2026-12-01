//! The factory rig in the browser (CADR-0206 decision 5, WS-CL-27): calc-linux's station (the same
//! p'lisp station app the rig runs, on calc-linux's fakes for the unit, the pins and the flash tool)
//! behind a plain C-ABI wasm module with no wasm-bindgen, as calc-wasm is. `rig.js` beside this
//! crate wraps it for a page.
//!
//! The calls: `rig_new`, `rig_step(ms)`, `rig_press(button)`, `rig_plant_fault(code)`, and
//! `rig_frame()` (RGBA pixels of the screen with the lamp strip, `rig_frame_w` × `rig_frame_h`).
//! `rig_alloc(len)` and `rig_new_app(len)` start the rig with another station's app instead of the
//! built-in S3 double (WS-CL-30): the page writes `station\napp-var\nsource` (UTF-8) into the buffer.
//!
//! **Public build:** the S3 app draws the line's private cheers (加油! and the others) under each PASS.
//! They are the line's, not the site's (2026-11-29). The host serves the app's read-only file `host` with
//! `:public true` (WS-RT-20 part 2), and the app then shows plain PASS.
//!
//! **Storage:** the station's files live in memory (`calc_linux::vfs::Vfs::Mem`, WS-RT-20), on
//! every target: a page reload starts a new day of the line.
use calc_core::app::App;
use calc_core::view::AppView;
use calc_linux::fake::{FakeUnit, Unit};
use calc_linux::frame::{self, Frame16};
use calc_linux::host::{Station, TICK_MS, source};
use calc_linux::hosted::Host;
use calc_linux::pins::{FakeLines, RigPins};
use calc_linux::services::LinuxServices;
use calc_linux::vfs::Vfs;
use std::cell::RefCell;
use std::rc::Rc;

/// The station app the simulator runs: today the S3 double (WS-RT's fixture), until WS-FK's own S3 app lands.
const APP: &str = include_str!("../../calc-linux/tests/fixtures/s3_double.clj");
const APP_VAR: &str = "rig.s3-double/app";
/// 2026-11-29 10:00 in China: the clock the log and the yield sheet see.
const START_UNIX_MS: i64 = 1_795_917_600_000;

/// The line's cheers, never shown on the public site (see the module note).
#[cfg(test)]
const CHEERS: [&str; 6] = ["加油!", "搞掂!", "好嘢!", "漂亮!", "稳!", "顺利!"];

/// What `rig_press` takes: the rig's four buttons in `RigPins::buttons` order, then both side buttons
/// held (a press toggles the hold, as two hands do).
pub const BUTTON_HANDS: u32 = 4;

/// What `rig_plant_fault` takes: 0 clears every fault.
pub mod fault {
    /// The unit reports no chip id.
    pub const NO_CHIP: u32 = 1;
    /// The flash tool cannot load the image.
    pub const FLASH: u32 = 2;
    /// The unit answers its serial test wrongly (its p'lisp gives 3 for `(+ 1 1)`).
    pub const WRONG_ANSWER: u32 = 3;
    /// One pogo pin does not touch its pad.
    pub const POGO: u32 = 4;
    /// The unit is not fully seated.
    pub const UNSEATED: u32 = 5;
}

pub struct Rig {
    st: Station<FakeLines>,
    unit: Unit,
    hands: bool,
    pixels: Vec<u8>,
    w: i32,
    h: i32,
}

impl Rig {
    /// A rig with a good unit seated, the arm down and every pogo pin touching; its files in memory.
    pub fn new() -> std::io::Result<Rig> {
        Rig::with_app("S3", APP_VAR, APP)
    }

    /// The same rig running `app` (its `app_var` names the app map) as station `S1`, `S2` or `S3`,
    /// with that station's codes and the public `host` file. Any other station is an error.
    pub fn with_app(station: &str, app_var: &str, app: &str) -> std::io::Result<Rig> {
        let id = match station {
            "S1" => "rig/s1",
            "S2" => "rig/s2",
            "S3" => "rig/s3",
            _ => return Err(std::io::Error::other(format!("no station {station}"))),
        };
        let pins = RigPins::default();
        let mut lines = FakeLines::default();
        for l in [pins.seated, pins.arm].iter().chain(&pins.pogo) {
            lines.set(*l, true);
        }
        let fs = Vfs::memory();
        let mut svc = LinuxServices::in_memory(fs.clone(), lines, pins)?;
        svc.fake_now = Some(0);
        svc.fake_unix_ms = Some(START_UNIX_MS);
        let unit = Unit(Rc::new(RefCell::new(FakeUnit::default())));
        // A fixed key: the simulator signs nothing anyone trusts.
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let root = fs.root(std::path::PathBuf::from("/rig"));
        let mut host = Host::on(fs, Box::new(unit.clone()), Box::new(unit.clone()), root, key);
        host.serve_codes(calc_linux::codes::BUILT_IN, station)
            .map_err(std::io::Error::other)?;
        host.serve_host(station, true); // a public build: no cheers
        svc.host = Some(host);
        let st = Station::start(source(id, station, vec![app.to_string()], app_var), svc);
        let mut rig = Rig { st, unit, hands: false, pixels: Vec::new(), w: 0, h: 0 };
        rig.step(3 * TICK_MS);
        Ok(rig)
    }

    /// Run `ms` of station time, a tick at a time.
    pub fn step(&mut self, ms: u64) {
        for _ in 0..ms.div_ceil(TICK_MS).max(1) {
            let t = self.st.svc.fake_now.unwrap_or(0) + TICK_MS;
            self.st.svc.fake_now = Some(t);
            self.st.svc.fake_unix_ms = Some(START_UNIX_MS + t as i64);
            self.st.step();
        }
    }

    /// Press and let go of one of the rig's buttons (or toggle both hands, `BUTTON_HANDS`).
    pub fn press(&mut self, button: u32) {
        let pins = self.st.svc.pins().clone();
        if button == BUTTON_HANDS {
            self.hands = !self.hands;
            for l in pins.otp_hold {
                self.st.svc.lines.set(l, self.hands);
            }
            self.step(2 * TICK_MS);
            return;
        }
        let Some((line, _)) = pins.buttons.get(button as usize) else {
            return;
        };
        self.st.svc.lines.set(*line, true);
        self.step(2 * TICK_MS);
        self.st.svc.lines.set(*line, false);
        self.step(2 * TICK_MS);
    }

    /// Plant one fault in the unit or the fixture (`fault::*`); 0 makes everything good again.
    pub fn plant_fault(&mut self, code: u32) {
        let pins = self.st.svc.pins().clone();
        {
            let mut u = self.unit.0.borrow_mut();
            let good = FakeUnit::default();
            u.chip = good.chip;
            u.fail_flash = false;
            u.answer = good.answer;
            match code {
                fault::NO_CHIP => u.chip = None,
                fault::FLASH => u.fail_flash = true,
                fault::WRONG_ANSWER => u.answer = |_| Some("3".to_string()),
                _ => {}
            }
        }
        self.st.svc.lines.set(pins.seated, code != fault::UNSEATED);
        for (i, l) in pins.pogo.iter().enumerate() {
            self.st.svc.lines.set(*l, !(code == fault::POGO && i == 0));
        }
    }

    /// The screen and the lamp strip, as RGBA; the line's cheers left out (public build).
    pub fn frame(&mut self) -> (&[u8], i32, i32) {
        let screen = match self.st.app.view() {
            AppView::Draw(cmds) => frame::render(cmds, frame::W, frame::H),
            _ => Frame16::new(frame::W, frame::H),
        };
        let p = self.with_lamps(&screen);
        self.w = p.w;
        self.h = p.h;
        self.pixels.clear();
        for y in 0..p.h {
            for x in 0..p.w {
                let c = frame::PALETTE[p.get(x, y) as usize & 15];
                self.pixels.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
            }
        }
        (&self.pixels, self.w, self.h)
    }

    /// The app's error text, empty while it runs.
    pub fn error(&self) -> &str {
        self.st.error()
    }

    fn with_lamps(&self, f: &Frame16) -> Frame16 {
        let mut p = Frame16::new(f.w + 24, f.h);
        for y in 0..f.h {
            for x in 0..f.w {
                p.px[(y * p.w + x) as usize] = f.get(x, y);
            }
        }
        p.fill_index(f.w, 0, 24, f.h, frame::INK);
        let lamps = &self.st.svc.pins().lamps;
        for (i, (name, colour)) in [("red", frame::RED), ("amber", frame::AMBER), ("green", frame::GREEN)].iter().enumerate() {
            let lit = lamps.get(*name).is_some_and(|l| self.st.svc.lines.level(*l));
            p.fill_index(f.w + 4, 8 + i as i32 * 24, 16, 18, if lit { *colour } else { frame::DIM });
        }
        p
    }
}

/// A cheer of the line: one of `CHEERS`, or the every-100th thank-you (`第N台 · 辛苦了!`).
#[cfg(test)]
fn is_cheer(text: &str) -> bool {
    CHEERS.contains(&text) || text.contains("辛苦了")
}

// ---- the C ABI -------------------------------------------------------------------------------------

thread_local! {
    static RIG: RefCell<Option<Rig>> = const { RefCell::new(None) };
}

/// Start (or restart) the rig. 0: running; 1: its store could not be made; 2: the station app did not start.
#[unsafe(no_mangle)]
pub extern "C" fn rig_new() -> u32 {
    match Rig::new() {
        Ok(r) if r.error().is_empty() => {
            RIG.with(|g| *g.borrow_mut() = Some(r));
            0
        }
        Ok(_) => 2,
        Err(_) => 1,
    }
}

thread_local! {
    static BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// A buffer of `len` bytes for `rig_new_app`'s text; the pointer is valid until the next call.
#[unsafe(no_mangle)]
pub extern "C" fn rig_alloc(len: u32) -> *mut u8 {
    BUF.with(|b| {
        let mut b = b.borrow_mut();
        b.clear();
        b.resize(len as usize, 0);
        b.as_mut_ptr()
    })
}

/// Start (or restart) the rig with the app in `rig_alloc`'s buffer: the first `len` bytes are
/// `station\napp-var\nsource`. As `rig_new`, and 3: not that shape, or a station other than S1, S2, S3.
#[unsafe(no_mangle)]
pub extern "C" fn rig_new_app(len: u32) -> u32 {
    let text = BUF.with(|b| {
        let b = b.borrow();
        std::str::from_utf8(&b[..(len as usize).min(b.len())]).map(str::to_string)
    });
    let Ok(text) = text else { return 3 };
    let mut parts = text.splitn(3, '\n');
    let (Some(station), Some(var), Some(src)) = (parts.next(), parts.next(), parts.next()) else {
        return 3;
    };
    let (station, var) = (station.trim(), var.trim());
    if !matches!(station, "S1" | "S2" | "S3") || var.is_empty() {
        return 3;
    }
    match Rig::with_app(station, var, src) {
        Ok(r) if r.error().is_empty() => {
            RIG.with(|g| *g.borrow_mut() = Some(r));
            0
        }
        Ok(_) => 2,
        Err(_) => 1,
    }
}

fn with<T>(f: impl FnOnce(&mut Rig) -> T, none: T) -> T {
    RIG.with(|g| g.borrow_mut().as_mut().map(f).unwrap_or(none))
}

#[unsafe(no_mangle)]
pub extern "C" fn rig_step(ms: u32) {
    with(|r| r.step(ms as u64), ());
}

#[unsafe(no_mangle)]
pub extern "C" fn rig_press(button: u32) {
    with(|r| r.press(button), ());
}

#[unsafe(no_mangle)]
pub extern "C" fn rig_plant_fault(code: u32) {
    with(|r| r.plant_fault(code), ());
}

/// Draw the frame; returns a pointer to its RGBA bytes (valid until the next call), or 0.
#[unsafe(no_mangle)]
pub extern "C" fn rig_frame() -> *const u8 {
    with(|r| r.frame().0.as_ptr(), core::ptr::null())
}

#[unsafe(no_mangle)]
pub extern "C" fn rig_frame_w() -> u32 {
    with(|r| r.w as u32, 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn rig_frame_h() -> u32 {
    with(|r| r.h as u32, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc_core::view::DrawCmd;

    fn rig(_tag: &str) -> Rig {
        let r = Rig::new().unwrap();
        assert_eq!(r.error(), "");
        r
    }

    fn lamp(r: &Rig, name: &str) -> bool {
        r.st.svc.lines.level(r.st.svc.pins().lamps[name])
    }

    fn texts(r: &Rig) -> Vec<String> {
        match r.st.app.view() {
            AppView::Draw(cmds) => cmds
                .iter()
                .filter_map(|c| match c {
                    DrawCmd::Text { text, .. } => Some(text.to_string()),
                    _ => None,
                })
                .collect(),
            _ => vec![],
        }
    }

    #[test]
    fn a_good_unit_passes_and_the_frame_has_no_cheer() {
        let mut r = rig("pass");
        assert!(lamp(&r, "green") && !lamp(&r, "amber"), "ready: green, slow blink");
        r.press(0); // START
        r.step(2_000);
        assert!(lamp(&r, "green") && !lamp(&r, "red"), "PASS: {:?}", texts(&r));
        assert!(!texts(&r).iter().any(|t| is_cheer(t)), "a public build draws no cheer: {:?}", texts(&r));
        let (px, w, h) = r.frame();
        assert_eq!((w, h), (frame::W + 24, frame::H));
        assert_eq!(px.len(), (w * h * 4) as usize);
    }

    #[test]
    fn each_planted_fault_fails_the_unit() {
        for code in [fault::NO_CHIP, fault::FLASH, fault::WRONG_ANSWER, fault::POGO] {
            let mut r = rig(&format!("f{code}"));
            r.plant_fault(code);
            r.press(0);
            r.step(3_000);
            assert!(lamp(&r, "red") && !lamp(&r, "green"), "fault {code}: {:?}", texts(&r));
            r.plant_fault(0);
        }
    }

    #[test]
    fn the_c_abi_runs() {
        assert_eq!(rig_new(), 0);
        rig_step(100);
        rig_press(0);
        rig_step(2_000);
        assert!(!rig_frame().is_null());
        assert_eq!((rig_frame_w(), rig_frame_h()), ((frame::W + 24) as u32, frame::H as u32));
    }

    fn new_app(text: &str) -> u32 {
        let b = text.as_bytes();
        let p = rig_alloc(b.len() as u32);
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len()) };
        rig_new_app(b.len() as u32)
    }

    #[test]
    fn another_stations_app_runs_with_that_stations_codes() {
        // The S3 double as "S1": it starts, gets S1's codes (no U3- codes), and stays public.
        assert_eq!(new_app(&format!("S1\n{APP_VAR}\n{APP}")), 0);
        RIG.with(|g| {
            let g = g.borrow();
            let r = g.as_ref().unwrap();
            assert_eq!(r.error(), "");
            let codes = r.st.svc.host.as_ref().unwrap().data["codes"].clone();
            let codes = String::from_utf8(codes).unwrap();
            assert!(codes.contains("X0-02") && !codes.contains("U3-03"), "S1's codes: {codes}");
        });
        assert_eq!(new_app(&format!("parts\n{APP_VAR}\n{APP}")), 3);
        assert_eq!(new_app(&format!("S9\n{APP_VAR}\n{APP}")), 3);
        assert_eq!(new_app("S1\nno-source"), 3);
        assert_eq!(new_app(&format!("S2\n{APP_VAR}\n(ns broken")), 2);
        assert_eq!(rig_new(), 0, "rig_new still starts the S3 double");
    }
}
