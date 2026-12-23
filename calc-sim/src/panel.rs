//! The simulated display panel (CADR-0046): resolution, shape, look and response of the panel the
//! shipped device uses, as data.
//!
//! **This is a mirror, not the source.** Board profiles are WS-FW's surface (CADR-0010,
//! `workstreams.md` §2 "Shared surfaces": "WS-CL mirrors profiles in the sim"). No board-profile
//! type with display fields exists yet; contract request WS-FW-1 asks for one. Until it lands, the
//! numbers below come from WS-HW's parts list, `docs/workstreams/WS-HW/parts/perfboard-calc.md` §7
//! (on `main`). When the board profile exists, these fields map to the capability names of
//! `docs/design/capabilities.md` §4.3 (`:display/w`, `:display/h`, `:display/pitch-um`,
//! `:display/active-w-um`, `:display/active-h-um`, `:display/emissive`; CADR-0049) and to the
//! names WS-FW-1 proposes for the rest (window, active position, dot size, `:display/tech`,
//! rise and fall); the colours stay calc-sim's choice. When the final part changes (CADR-0043 quotes), only
//! this data changes (CADR-0046 rule 3); the drawing code reads nothing else.
//!
//! All lengths are in mm, origin at the top-left of the panel outline, seen from the front.
//!
//! The profile also gives the renderer its display capabilities ([`PanelProfile::caps`]), so the
//! calculator's 128×64 layout follows the panel (CADR-0048): history above on the 2.7" panel,
//! 1.5x text on the Newhaven (its double height is the Large text size, CADR-0103).
use calc_device::{CalcLayout, DisplayCaps, calc_layout};

/// One display panel, as the simulator draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelProfile {
    /// Stable short id (for the debug panel and tests).
    pub id: &'static str,
    /// What the debug panel shows.
    pub name: &'static str,
    /// Pixels across and down: the frame the sim draws (the code's `FRAME` until SCR1-T9).
    pub res: (u32, u32),
    /// The panel's own logical screen (panel.json `logical`): what [`PanelProfile::at_logical`]
    /// draws, the screen apps lay out for on this panel (CADR-0197).
    pub logical: (u32, u32),
    /// The active area's size (where the dots are), W × H.
    pub active_size_mm: (f32, f32),
    /// The viewing area (the window the user sees through), W × H.
    pub window_mm: (f32, f32),
    /// The window's top-left corner in the outline.
    pub window_pos_mm: (f32, f32),
    /// The top-left corner of pixel (0, 0) in the outline.
    pub active_pos_mm: (f32, f32),
    /// Distance from one dot to the next, X and Y.
    pub pitch_mm: (f32, f32),
    /// The size of one dot, X and Y (pitch minus the gap).
    pub dot_mm: (f32, f32),
    /// Background (an unlit pixel and the window) and ink (a lit pixel), sRGB. A reflective FSTN
    /// with no backlight: dark ink on gray, no glow, no colour (CADR-0046 rule 2).
    pub background: [u8; 3],
    pub ink: [u8; 3],
    /// The glass round the pixels, where the panel shows it (the Sharp's is a shade darker than
    /// its pixels; the FSTNs give none, so it is their background).
    pub edge: [u8; 3],
    /// Typical response at 25 °C, 10–90 %: (rise to dark, fall to clear) in ms. `None` when no
    /// datasheet gives it.
    pub response_ms: Option<(f32, f32)>,
    /// True when the numbers are estimates, not read from a datasheet.
    pub estimated: bool,
    /// The case-study unit's panel (CADR-0210): picking it turns its response lag on.
    pub case_study: bool,
    /// The share of a dot's darkness spread into its four neighbours when the blur is on (CADR-0210).
    pub blur: f32,
}

/// The panels' numbers, written by `hw/screen/panel.py` from `hw/screen/panel.json`, the one panel file
/// (WS-CL-24; the maintainer, 2026-11-27: "start a panel file that feeds all the other things that reference
/// it"). A screen swap is an edit there and a run of `panel.py`; nothing here changes.
#[allow(dead_code)]
#[path = "panel_data.rs"]
mod panel_data;
use panel_data::{erc12864fsf_6 as erc, ls027b7dh01a as sharp, nhd_c12864fa as nhd};

/// The frame the code draws until SCR1-T9 (panel.json `frame`), and the calc panel's own logical
/// screen (CADR-0197), for the rest of the sim.
pub const FRAME: (u32, u32) = panel_data::FRAME;
pub const LOGICAL: (u32, u32) = panel_data::LOGICAL;

/// The calc panel's tones as literals, a bridge for `web/test/page/screen-colours.test.mjs`, which reads
/// them from this file's text until it reads `hw/screen/panel.json` (WS-WEB-22). `tones_are_the_panel_files`
/// keeps them equal to the panel file; remove both with that change.
#[allow(dead_code)]
const CALC_GLASS: [u8; 3] = [215, 217, 214];
#[allow(dead_code)]
const CALC_INK: [u8; 3] = [25, 27, 29];

const fn mm(um: u32) -> f32 {
    um as f32 / 1000.0
}

const fn mm2(um: (u32, u32)) -> (f32, f32) {
    (mm(um.0), mm(um.1))
}

const fn ms(r: Option<(u16, u16)>) -> Option<(f32, f32)> {
    match r {
        Some((a, b)) => Some((a as f32, b as f32)),
        None => None,
    }
}

/// The calc's panel (CADR-0197): the Sharp LS027B7DH01A memory LCD, reflective, with no backlight.
/// The sim draws the frame the code draws (`FRAME`, 128 × 64 until SCR1-T9) in its window; one
/// frame pixel is the panel's logical pixel, `SCALE` dots of the glass, with no gap between them.
pub const LS027B7DH01A: PanelProfile = PanelProfile {
    id: sharp::ID,
    name: "Sharp LS027B7DH01A memory LCD",
    res: panel_data::FRAME,
    logical: sharp::LOGICAL,
    active_size_mm: mm2(sharp::ACTIVE_UM),
    window_mm: mm2(sharp::WINDOW_UM),
    window_pos_mm: mm2(sharp::WINDOW_POS_UM),
    active_pos_mm: mm2(sharp::ACTIVE_POS_UM),
    pitch_mm: (
        mm(sharp::PITCH_UM.0) * sharp::SCALE,
        mm(sharp::PITCH_UM.1) * sharp::SCALE,
    ),
    dot_mm: (
        mm(sharp::PITCH_UM.0) * sharp::SCALE,
        mm(sharp::PITCH_UM.1) * sharp::SCALE,
    ),
    background: sharp::BACKGROUND,
    ink: sharp::INK,
    edge: sharp::EDGE,
    response_ms: ms(sharp::RESPONSE_MS),
    estimated: sharp::ESTIMATED,
    case_study: sharp::CASE_STUDY,
    blur: sharp::BLUR,
};

/// PB1-02, Newhaven NHD-C12864FA-RN-FTW-3V (ST7565R): the perfboard unit's panel and the sim's
/// default. From its datasheet (mechanical drawing rev 1A).
pub const NHD_C12864FA: PanelProfile = PanelProfile {
    id: nhd::ID,
    name: "Newhaven NHD-C12864FA (perfboard)",
    res: nhd::PIXELS,
    logical: nhd::LOGICAL,
    active_size_mm: mm2(nhd::ACTIVE_UM),
    window_mm: mm2(nhd::WINDOW_UM),
    window_pos_mm: mm2(nhd::WINDOW_POS_UM),
    active_pos_mm: mm2(nhd::ACTIVE_POS_UM),
    pitch_mm: mm2(nhd::PITCH_UM),
    dot_mm: mm2(nhd::DOT_UM),
    background: nhd::BACKGROUND,
    ink: nhd::INK,
    edge: nhd::EDGE,
    response_ms: ms(nhd::RESPONSE_MS),
    estimated: nhd::ESTIMATED,
    case_study: nhd::CASE_STUDY,
    blur: nhd::BLUR,
};

/// PB1-15, BuyDisplay ERC12864FSF-6 (2.7", ST7567): the bench sample and production candidate, with
/// the shell's estimated numbers until its datasheet is read (`hw/screen/panel.json` names them).
pub const ERC12864FSF_6: PanelProfile = PanelProfile {
    id: erc::ID,
    name: "FSTN 128x64, rev 1 (case study): BuyDisplay ERC12864FSF-6 2.7\" (estimated)",
    res: erc::PIXELS,
    logical: erc::LOGICAL,
    active_size_mm: mm2(erc::ACTIVE_UM),
    window_mm: mm2(erc::WINDOW_UM),
    window_pos_mm: mm2(erc::WINDOW_POS_UM),
    active_pos_mm: mm2(erc::ACTIVE_POS_UM),
    pitch_mm: mm2(erc::PITCH_UM),
    dot_mm: mm2(erc::DOT_UM),
    background: erc::BACKGROUND,
    ink: erc::INK,
    edge: erc::EDGE,
    response_ms: ms(erc::RESPONSE_MS),
    estimated: erc::ESTIMATED,
    case_study: erc::CASE_STUDY,
    blur: erc::BLUR,
};

/// The calc's panel first (the default), then the FSTN panels the maintainer ordered (ASK-0018 option A),
/// kept for the perfboard unit and rev 1.
pub const PANELS: [PanelProfile; 3] = [LS027B7DH01A, NHD_C12864FA, ERC12864FSF_6];

/// The case-study unit's panel (CADR-0210): the FSTN of rev 1, at 128 x 64.
pub fn case_study() -> PanelProfile {
    PANELS.into_iter().find(|p| p.case_study).unwrap_or_default()
}

/// The panel a page or command line names (`?panel=`, `--panel`): an id from panel.json, or
/// `fstn` for the case-study unit's panel (CADR-0210).
pub fn by_param(id: &str) -> Option<PanelProfile> {
    if id == "fstn" {
        return Some(case_study());
    }
    PANELS.into_iter().find(|p| p.id == id)
}

impl Default for PanelProfile {
    fn default() -> Self {
        PANELS[0]
    }
}

/// Where the panel's parts land on screen, in UI points, relative to the window's top-left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelLayout {
    /// Points per mm.
    pub scale: f32,
    /// The viewing window, W × H.
    pub window: (f32, f32),
    /// The top-left of pixel (0, 0), inside the window.
    pub origin: (f32, f32),
    /// Dot to dot, X and Y.
    pub pitch: (f32, f32),
    /// One dot, X and Y.
    pub dot: (f32, f32),
}

impl PanelProfile {
    /// The pixel pitch in whole micrometres, as the capability `:display/pitch-um` gives it
    /// (`docs/design/capabilities.md` §4.3). The **Y** pitch: it sets how tall text is, which is
    /// what the CADR-0048 layout rule is about. Both panels have square pixels today.
    pub fn pitch_um(&self) -> u32 {
        (self.pitch_mm.1 * 1000.0).round() as u32
    }

    /// The display capabilities the renderer chooses the calculator layout from (CADR-0048).
    pub fn caps(&self) -> DisplayCaps {
        DisplayCaps::with_pitch_um(self.pitch_um())
    }

    /// The calculator layout this panel gets (CADR-0048), from the profile's own height. The
    /// renderer reads the height from the framebuffer; `FrameBuffer::for_panel` makes the two
    /// equal, and the app's debug label uses the framebuffer's height to match the renderer.
    pub fn calc_layout(&self) -> CalcLayout {
        calc_layout(self.res.1, self.caps())
    }

    /// This panel drawing its own logical screen (SCR1-T6, the sims' switch until SCR1-T9): the frame is
    /// `logical`, and the window opens to the whole active area, as SCR1-T9 opens the shell's (the
    /// Sharp: 200 × 120 at 2x in 58.8 × 35.28 mm).
    pub fn at_logical(self) -> PanelProfile {
        PanelProfile {
            res: self.logical,
            window_mm: self.active_size_mm,
            window_pos_mm: self.active_pos_mm,
            ..self
        }
    }

    /// The image the sim shows in the window, W × H: the frame at the panel's pitch, made smaller
    /// to fit the window when it is bigger than it (the flat sim's `fit`), never larger.
    pub fn shown_mm(&self) -> (f32, f32) {
        let (w, h) = self.active_mm();
        let k = (self.window_mm.0 / w).min(self.window_mm.1 / h).min(1.0);
        (w * k, h * k)
    }

    /// The active area, W × H: `res × pitch − gap`.
    pub fn active_mm(&self) -> (f32, f32) {
        (
            self.res.0 as f32 * self.pitch_mm.0 - (self.pitch_mm.0 - self.dot_mm.0),
            self.res.1 as f32 * self.pitch_mm.1 - (self.pitch_mm.1 - self.dot_mm.1),
        )
    }

    /// The layout at `s` points per mm. The scale is the same on both axes, so the window keeps
    /// the panel's aspect and the dots keep their pitch and gap. Use one `s` for every panel
    /// (`fit_scale`), so two panels keep their real size relative to each other.
    pub fn layout(&self, s: f32) -> PanelLayout {
        PanelLayout {
            scale: s,
            window: (self.window_mm.0 * s, self.window_mm.1 * s),
            origin: (
                (self.active_pos_mm.0 - self.window_pos_mm.0) * s,
                (self.active_pos_mm.1 - self.window_pos_mm.1) * s,
            ),
            pitch: (self.pitch_mm.0 * s, self.pitch_mm.1 * s),
            dot: (self.dot_mm.0 * s, self.dot_mm.1 * s),
        }
    }
}

/// The largest viewing window of `panels`, W × H in mm.
pub fn largest_window_mm(panels: &[PanelProfile]) -> (f32, f32) {
    panels.iter().fold((0.0f32, 0.0f32), |(w, h), p| {
        (w.max(p.window_mm.0), h.max(p.window_mm.1))
    })
}

/// Points per mm so that the largest window of `panels` is `width` points wide.
pub fn fit_scale(panels: &[PanelProfile], width: f32) -> f32 {
    width / largest_window_mm(panels).0.max(1.0)
}

/// `a` to `b` by `t` in 0..=1, per channel.
pub fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let ch = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8;
    [ch(0), ch(1), ch(2)]
}

/// The FSTN's slow response (CADR-0046 rule 5): an **option, off by default**, until a real panel
/// measures it. Each pixel's darkness moves toward its target with a first-order lag whose 10–90 %
/// time is the datasheet's rise (to dark) or fall (to clear) time.
#[derive(Debug, Clone, Default)]
pub struct Response {
    /// Darkness per pixel, 0.0 clear … 1.0 dark, row-major; empty until the first step.
    level: Vec<f32>,
    /// The targets (0.0 or 1.0) in force since the last step: the time between two steps is
    /// spent moving toward these, not toward targets that changed at the second step.
    goal: Vec<f32>,
    /// The time (seconds) of the last step.
    at: Option<f64>,
    /// Every pixel was on its target after the last step. The UI may then sleep for seconds, so
    /// the next step must not credit that idle time to a target that changed just now.
    settled: bool,
}

/// Darkness within this of its target counts as settled.
const SETTLED: f32 = 0.01;
/// ln 9: a first-order lag goes from 10 % to 90 % in `τ · ln 9`.
const LN_9: f32 = 2.197_224_6;

impl Response {
    /// Forget every level: the next step starts settled on its target.
    pub fn reset(&mut self) {
        self.level.clear();
        self.goal.clear();
        self.at = None;
    }

    /// Darkness of pixel `i` (row-major), or `None` before the first step.
    pub fn level(&self, i: usize) -> Option<f32> {
        self.level.get(i).copied()
    }

    /// Advance to `now`, then take `target(i)` (true = dark) as the new targets. The time since
    /// the last step is spent moving toward the targets **of the last step**: a target that
    /// changes at this step changed now, so its fade starts here, at 0 % (the maintainer's review of
    /// PNL1, 2026-11-20). After a settled step no time is spent at all (the UI does not repaint
    /// while idle, so that time is idle time). The first step after `reset` (or a size change)
    /// snaps to the targets. Returns true while any pixel is off its new target, so the caller
    /// keeps repainting.
    pub fn step(
        &mut self,
        n: usize,
        target: impl Fn(usize) -> bool,
        now: f64,
        (rise_ms, fall_ms): (f32, f32),
    ) -> bool {
        let goal = |i: usize| if target(i) { 1.0f32 } else { 0.0 };
        if self.level.len() != n || self.goal.len() != n || self.at.is_none() {
            self.level = (0..n).map(goal).collect();
            self.goal = self.level.clone();
            self.at = Some(now);
            self.settled = true;
            return false;
        }
        let dt_ms = if self.settled {
            0.0
        } else {
            ((now - self.at.unwrap_or(now)).max(0.0) * 1000.0) as f32
        };
        self.at = Some(now);
        let k_rise = 1.0 - (-dt_ms * LN_9 / rise_ms.max(1.0)).exp();
        let k_fall = 1.0 - (-dt_ms * LN_9 / fall_ms.max(1.0)).exp();
        let mut moving = false;
        for (i, (l, g)) in self.level.iter_mut().zip(self.goal.iter_mut()).enumerate() {
            // The elapsed time, toward the old target.
            let k = if *g > *l { k_rise } else { k_fall };
            *l += (*g - *l) * k;
            if (*g - *l).abs() <= SETTLED {
                *l = *g;
            }
            // Then the new target.
            *g = goal(i);
            if (*g - *l).abs() > SETTLED {
                moving = true;
            }
        }
        self.settled = !moving;
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.005
    }

    #[test]
    fn every_panel_draws_its_own_logical_screen() {
        // SCR1-T9: the frame the sim draws is the panel's logical screen, from panel.json, on every panel.
        for p in PANELS {
            assert_eq!(p.res, p.logical, "{}", p.id);
        }
        assert_eq!(LS027B7DH01A.res, (200, 120), "the calc: 200 x 120 at 2x (CADR-0197)");
    }

    #[test]
    fn newhaven_active_area_matches_the_drawing() {
        let (w, h) = NHD_C12864FA.active_mm();
        assert!(close(w, 46.05), "active width {w}");
        assert!(close(h, 23.01), "active height {h}");
        // Right margin 4.98 in a 56 mm outline: the active area is inside the window.
        assert!(close(56.0 - NHD_C12864FA.active_pos_mm.0 - w, 4.98));
    }

    #[test]
    fn tones_are_the_panel_files() {
        assert_eq!(panel_data::CALC, LS027B7DH01A.id);
        let p = PanelProfile::default();
        assert_eq!((p.id, p.background, p.ink), (panel_data::CALC, CALC_GLASS, CALC_INK));
    }

    #[test]
    fn the_active_area_fits_inside_the_window() {
        // The image the sim shows, centred in the window, for every panel (estimated ones too), at
        // the frame the code draws now and at the panel's own logical screen (SCR1-T6).
        for p in PANELS.iter().flat_map(|p| [*p, p.at_logical()]) {
            let (w, h) = p.shown_mm();
            assert!(w > 0.0 && h > 0.0, "{}", p.id);
            assert!(w <= p.window_mm.0 + 1e-3, "{} width {w}", p.id);
            assert!(h <= p.window_mm.1 + 1e-3, "{} height {h}", p.id);
            // Read from a datasheet, the whole active area shows at the panel's own pitch.
            if !p.estimated {
                let (aw, ah) = p.active_mm();
                assert!(close(w, aw) && close(h, ah), "{} at full pitch", p.id);
            }
        }
        // At its logical screen the calc's panel fills its window edge to edge at full pitch: the
        // Sharp's 200 x 120 at 2x is its whole active area, 58.8 x 35.28 mm.
        let p = PanelProfile::default().at_logical();
        assert_eq!(p.res, panel_data::LOGICAL);
        let (w, h) = p.shown_mm();
        assert!(
            close(w, p.active_size_mm.0) && close(h, p.active_size_mm.1),
            "{w} x {h}"
        );
    }

    #[test]
    fn the_layout_keeps_the_aspect_and_the_pitch() {
        let l = NHD_C12864FA.layout(12.0);
        assert!(close(l.window.0, 600.0));
        assert!(close(l.window.0 / l.window.1, 50.0 / 25.0));
        assert!(close(l.pitch.0, l.pitch.1));
        assert!(close(l.dot.0 / l.pitch.0, 0.33 / 0.36));
        // The last dot ends inside the window on both axes.
        assert!(l.origin.0 + 127.0 * l.pitch.0 + l.dot.0 <= l.window.0);
        assert!(l.origin.1 + 63.0 * l.pitch.1 + l.dot.1 <= l.window.1);
    }

    #[test]
    fn one_scale_keeps_the_real_size_ratio_between_panels() {
        let s = fit_scale(&PANELS, 596.0);
        let (a, b) = (NHD_C12864FA.layout(s), ERC12864FSF_6.layout(s));
        assert!(
            close(b.window.0, 596.0),
            "the largest window fills the width"
        );
        let ratio = |x: f32, y: f32| close(x, y);
        assert!(ratio(b.window.0 / a.window.0, ERC12864FSF_6.window_mm.0 / NHD_C12864FA.window_mm.0));
        assert!(ratio(b.pitch.0 / a.pitch.0, 0.48 / 0.36));
    }

    #[test]
    fn the_look_is_dark_ink_on_neutral_gray() {
        for p in PANELS {
            let [r, g, b] = p.background;
            assert!(
                r.abs_diff(g) <= 4 && g.abs_diff(b) <= 4,
                "background has no colour"
            );
            assert!(r > 140, "background is light gray");
            assert!(p.ink.iter().all(|c| *c < 50), "ink is near black");
        }
    }

    #[test]
    fn each_panel_gets_its_cadr_0048_layout() {
        assert_eq!(NHD_C12864FA.pitch_um(), 360);
        assert_eq!(ERC12864FSF_6.pitch_um(), 480);
        assert_eq!(NHD_C12864FA.calc_layout(), CalcLayout::DoubleHeight);
        assert_eq!(ERC12864FSF_6.calc_layout(), CalcLayout::HistoryAbove);
    }

    #[test]
    fn only_the_estimated_panel_lacks_a_response_time() {
        assert!(!NHD_C12864FA.estimated && NHD_C12864FA.response_ms.is_some());
        assert!(ERC12864FSF_6.estimated && ERC12864FSF_6.response_ms.is_some());
    }

    #[test]
    fn the_response_first_step_snaps_then_lags() {
        let mut r = Response::default();
        assert!(
            !r.step(2, |i| i == 0, 0.0, (170.0, 280.0)),
            "the first step is settled"
        );
        assert_eq!(r.level(0), Some(1.0));
        assert_eq!(r.level(1), Some(0.0));
        // Swap the targets at 1 s: the change starts then, not at the last step.
        assert!(r.step(2, |i| i == 1, 1.0, (170.0, 280.0)), "moving");
        assert_eq!(r.level(0), Some(1.0), "no idle time credited");
        // 85 ms later (half the rise time) neither has arrived.
        assert!(r.step(2, |i| i == 1, 1.085, (170.0, 280.0)));
        let (a, b) = (r.level(0).unwrap(), r.level(1).unwrap());
        assert!(a > 0.2 && a < 0.9, "clearing pixel at {a}");
        assert!(b > 0.1 && b < 0.8, "darkening pixel at {b}");
        assert!(b > 1.0 - a, "rise (170 ms) is faster than fall (280 ms)");
        // A second later both have settled exactly.
        assert!(!r.step(2, |i| i == 1, 2.085, (170.0, 280.0)));
        assert_eq!((r.level(0), r.level(1)), (Some(0.0), Some(1.0)));
    }

    #[test]
    fn a_change_during_a_fade_starts_at_zero() {
        // the maintainer's review of PNL1 (2026-11-20): while pixel 0 fades in at 20 fps, pixel 1
        // turns on. Pixel 1 must start at 0 % in the frame that shows it, not at the ~25 % that
        // the time since the last frame would give under its new target.
        let t = (170.0, 280.0);
        let mut r = Response::default();
        r.step(2, |_| false, 0.0, t);
        assert!(r.step(2, |i| i == 0, 1.0, t), "pixel 0 starts");
        assert!(r.step(2, |i| i == 0, 1.05, t));
        let p0 = r.level(0).unwrap();
        assert!(p0 > 0.3, "pixel 0 is fading in: {p0}");
        assert!(r.step(2, |_| true, 1.10, t), "pixel 1 turns on now");
        assert_eq!(r.level(1), Some(0.0), "pixel 1 starts at zero");
        assert!(r.level(0).unwrap() > p0, "pixel 0 kept its own fade");
        r.step(2, |_| true, 1.15, t);
        let p1 = r.level(1).unwrap();
        assert!(
            p1 > 0.3 && p1 < 0.6,
            "one frame later pixel 1 is part-dark: {p1}"
        );
    }

    #[test]
    fn a_change_after_a_long_idle_still_lags() {
        // Review finding (PNL1 batch review, MAJOR): the UI sleeps while idle, so the first step
        // after a key press can come seconds after the last one. That gap is not response time.
        let mut r = Response::default();
        r.step(1, |_| false, 0.0, (170.0, 280.0));
        assert!(!r.step(1, |_| false, 0.05, (170.0, 280.0)), "settled");
        // 5 s idle, then the pixel turns on.
        assert!(r.step(1, |_| true, 5.05, (170.0, 280.0)));
        assert_eq!(r.level(0), Some(0.0), "not dark at the key press");
        // One 20 fps frame later: part-dark, not done.
        assert!(r.step(1, |_| true, 5.10, (170.0, 280.0)));
        let l = r.level(0).unwrap();
        assert!(l > 0.2 && l < 0.6, "part-dark after 50 ms: {l}");
    }

    #[test]
    fn the_rise_time_is_ten_to_ninety_percent() {
        // From 10 % dark, one step of exactly the rise time reaches 90 %.
        let mut r = Response::default();
        r.step(1, |_| false, 0.0, (170.0, 280.0));
        r.level[0] = 0.1;
        r.goal[0] = 1.0; // as if it were mid-fade toward dark
        r.settled = false;
        r.step(1, |_| true, 0.170, (170.0, 280.0));
        assert!(close(r.level(0).unwrap(), 0.9), "{:?}", r.level(0));
    }

    #[test]
    fn mix_ends_at_both_colours() {
        assert_eq!(mix(nhd::BACKGROUND, nhd::INK, 0.0), nhd::BACKGROUND);
        assert_eq!(mix(nhd::BACKGROUND, nhd::INK, 1.0), nhd::INK);
    }
}
