//! The Preferences app (`system/preferences`). Ruling A6/A10; contract CONTRACTS.md §15.4.
//!
//! Two levels. The settings list ("Menu Line Style", "Auto Off") and the option list of one
//! setting: the four `LineStyle`s, each drawn as itself by the renderer (its bumpers use the focused
//! style), or the auto-off times as text. Both use the menu's wheel-list motion (`FocusGlide`, `Spring`).
//!
//! Keys: positive `Turn` = toward the top of the device = focus moves up. Click at the settings
//! list opens the options with focus on the saved one; click at the options keeps the focused one
//! (`Services::pref_set`: `PREF_MENU_LINE_STYLE` = index, `PREF_AUTO_OFF_MS` = ms, which the shell
//! applies to the editor) and returns to the settings list, on the same setting. `C`
//! at the options returns to the settings list unchanged. `C` at the settings list is ignored by the
//! app (it has no way to switch apps); `App::at_root()` is true there, so the shell turns a short `C`
//! into "back to the Calculator" and does not deliver it (§15.9 rule 12); in the options `at_root()`
//! is false and `C` is delivered. A long press is the system's.
use crate::app::{App, AppId};
use crate::editor::AUTO_OFF_MS;
use crate::keys::{Input, Key};
use crate::motion::{FocusGlide, ROW_PITCH_PX, Spring};
use crate::services::Services;
use crate::shell::PREF_KEY_SOUND;
use crate::view::{
    AppView, FX_ONE, LineStyle, ListMotion, PREF_AUTO_OFF_MS, PREF_MENU_LINE_STYLE, PREF_SOUND,
    PREF_TEXT_SIZE, PREF_THEME, PREF_VOLUME, PrefsLevel, PrefsView, TextSize,
};
use crate::wheel::{FRAME_MS, Side, Wheel, WheelUse};
use alloc::vec;

const SETTINGS: [&str; 7] = [
    "Menu Line Style",
    "Auto Off",
    "Sound (SHIFT 0)",
    "Volume",
    "Key sounds",
    "Text Size",
    "Theme",
];
/// Index of "Text Size" in `SETTINGS`.
pub(crate) const TEXT_SIZE: usize = 5;
/// Index of "Theme" in `SETTINGS`.
pub(crate) const THEME: usize = 6;

/// A setting whose options are words: every row of `SETTINGS` after the first, in order.
struct TextSetting {
    pref: &'static str,
    labels: &'static [&'static str],
    /// The stored value of each label.
    values: &'static [u32],
    /// The option of a missing or unknown stored value.
    default: usize,
}

/// The auto-off times on offer are the maintainer's list (ASK-0072; no "never").
static TEXT: [TextSetting; 6] = [
    TextSetting {
        pref: PREF_AUTO_OFF_MS,
        labels: &["2 min", "3 min", "5 min", "10 min", "15 min"],
        values: &[120_000, 180_000, 300_000, 600_000, 900_000],
        default: 0,
    },
    TextSetting {
        pref: PREF_SOUND,
        labels: &["On", "Off"],
        values: &[1, 0],
        default: 0,
    },
    // Loudest at the top: turning the wheel up turns the volume up.
    TextSetting {
        pref: PREF_VOLUME,
        labels: &["10", "9", "8", "7", "6", "5", "4", "3", "2", "1"],
        values: &[10, 9, 8, 7, 6, 5, 4, 3, 2, 1],
        default: 3,
    },
    TextSetting {
        pref: PREF_KEY_SOUND,
        labels: &["Off", "Click", "Tone"],
        values: &[0, 1, 2],
        default: 0,
    },
    // In the order of `TextSize::ALL` (CADR-0103).
    TextSetting {
        pref: PREF_TEXT_SIZE,
        labels: &["Default", "Large", "Small", "Mixed"],
        values: &[
            TextSize::Default.index(),
            TextSize::Large.index(),
            TextSize::Small.index(),
            TextSize::Mixed.index(),
        ],
        default: 0,
    },
    TextSetting {
        pref: PREF_THEME,
        labels: &["Light", "Dark"],
        values: &[0, 1],
        default: 0,
    },
];
const _: () = assert!(TEXT[0].values[TEXT[0].default] as u64 == AUTO_OFF_MS);

impl TextSetting {
    /// The option of a stored value; missing or unknown is the default.
    fn option(&self, stored: Option<u32>) -> usize {
        stored
            .and_then(|v| self.values.iter().position(|x| *x == v))
            .unwrap_or(self.default)
    }
    fn value(&self, stored: Option<u32>) -> u32 {
        self.values[self.option(stored)]
    }
}

/// The auto-off time in ms for a stored `PREF_AUTO_OFF_MS`. Only an offered time counts, so a bad
/// value (0 would mean "never") reads as the default, `AUTO_OFF_MS`.
pub fn auto_off_from_pref(stored: Option<u32>) -> u64 {
    u64::from(TEXT[0].value(stored))
}

/// Whether the theme is dark, for a stored `PREF_THEME` (default light).
pub fn dark_from_pref(stored: Option<u32>) -> bool {
    TEXT[THEME - 1].value(stored) == 1
}

/// Whether sound is on, for a stored `PREF_SOUND` (default on).
pub fn sound_from_pref(stored: Option<u32>) -> bool {
    TEXT[1].value(stored) == 1
}

/// The volume, 1 to 10, for a stored `PREF_VOLUME` (default 7).
pub fn volume_from_pref(stored: Option<u32>) -> u32 {
    TEXT[2].value(stored)
}

const ROW_GAP: i16 = ROW_PITCH_PX * FX_ONE;
/// At most this many animation frames are caught up in one `tick`.
const MAX_CATCH_UP: u64 = 8;

pub struct Prefs {
    level: PrefsLevel,
    /// The setting whose options are open (index in `SETTINGS`); meaningful at `Options` level.
    setting: usize,
    focus: usize,
    /// The saved option of each `TEXT` setting.
    saved_text: [usize; TEXT.len()],
    saved: LineStyle,
    loaded: bool,
    glide: FocusGlide,
    spring: Spring,
    last_ms: Option<u64>,
}

impl Prefs {
    pub fn new() -> Prefs {
        Prefs {
            level: PrefsLevel::Settings,
            setting: 0,
            focus: 0,
            saved_text: core::array::from_fn(|i| TEXT[i].default),
            saved: LineStyle::default(),
            loaded: false,
            glide: FocusGlide::default(),
            spring: Spring::new(),
            last_ms: None,
        }
    }

    fn count(&self) -> usize {
        match self.level {
            PrefsLevel::Settings => SETTINGS.len(),
            PrefsLevel::Options => self.text().map_or(LineStyle::ALL.len(), |t| t.labels.len()),
        }
    }

    fn focused_style(&self) -> LineStyle {
        match self.level {
            PrefsLevel::Settings => self.saved,
            PrefsLevel::Options if self.text().is_some() => self.saved,
            PrefsLevel::Options => LineStyle::ALL[self.focus.min(LineStyle::ALL.len() - 1)],
        }
    }

    fn load(&mut self, svc: &mut dyn Services) {
        self.saved = svc
            .pref_get(PREF_MENU_LINE_STYLE)
            .map(LineStyle::from_index)
            .unwrap_or_default();
        self.saved_text = core::array::from_fn(|i| TEXT[i].option(svc.pref_get(TEXT[i].pref)));
        self.loaded = true;
    }

    /// The open setting when its options are words; `None` for the line style.
    fn text(&self) -> Option<&'static TextSetting> {
        TEXT.get(self.setting.checked_sub(1)?)
    }

    /// Index of the saved option of the open setting.
    fn saved_option(&self) -> usize {
        match self.setting.checked_sub(1) {
            Some(i) => self.saved_text[i],
            None => self.saved.index() as usize,
        }
    }

    fn enter(&mut self, level: PrefsLevel, focus: usize) {
        self.level = level;
        self.focus = focus;
        self.glide = FocusGlide::default();
        self.spring = Spring::new();
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs::new()
    }
}

impl App for Prefs {
    fn id(&self) -> AppId {
        AppId::PREFERENCES
    }
    fn name(&self) -> &str {
        "Preferences"
    }
    fn wheel_use(&self) -> WheelUse {
        WheelUse {
            turn: true,
            click: true,
            double_click: false,
        }
    }

    fn on_wheel(&mut self, ev: Wheel, _side: Side, svc: &mut dyn Services) {
        if !self.loaded {
            self.load(svc);
        }
        match ev {
            Wheel::Turn(n) => {
                let last = self.count() as i32 - 1;
                let want = self.focus as i32 - i32::from(n);
                let to = want.clamp(0, last);
                let moved = to - self.focus as i32;
                if moved != 0 {
                    let dir = moved.signum() as i8;
                    self.focus = to as usize;
                    self.glide
                        .start(dir, ROW_GAP.saturating_mul(moved.abs() as i16));
                }
                let over = want - to;
                if over != 0 {
                    // over < 0: turned up past the top; over > 0: down past the bottom.
                    let dir = over.signum() as i8;
                    for _ in 0..over.abs().min(4) {
                        self.spring.detent(dir);
                    }
                }
            }
            Wheel::Click => match self.level {
                PrefsLevel::Settings => {
                    self.setting = self.focus;
                    self.enter(PrefsLevel::Options, self.saved_option());
                }
                PrefsLevel::Options => {
                    if let Some(t) = self.text() {
                        svc.pref_set(t.pref, t.values[self.focus]);
                        self.saved_text[self.setting - 1] = self.focus;
                    } else {
                        let style = self.focused_style();
                        svc.pref_set(PREF_MENU_LINE_STYLE, style.index());
                        self.saved = style;
                    }
                    self.enter(PrefsLevel::Settings, self.setting);
                }
            },
            Wheel::DoubleClick => {}
        }
    }

    fn on_key(&mut self, input: Input, _svc: &mut dyn Services) {
        if matches!(input, Input::Key(Key::C)) && self.level == PrefsLevel::Options {
            self.enter(PrefsLevel::Settings, self.setting);
        }
    }

    fn tick(&mut self, svc: &mut dyn Services) {
        if !self.loaded {
            self.load(svc);
        }
        let now = svc.now_ms();
        let last = *self.last_ms.get_or_insert(now);
        let frames = ((now.saturating_sub(last)) / FRAME_MS).min(MAX_CATCH_UP);
        if now.saturating_sub(last) / FRAME_MS > 0 {
            self.last_ms = Some(last + (now.saturating_sub(last) / FRAME_MS) * FRAME_MS);
        }
        for _ in 0..frames {
            self.glide.step_frame();
            self.spring.step_frame();
        }
    }

    /// False while in the option list (C backs out one level, §15.9 rule 12); true at the
    /// settings list, where the shell turns C into "back to the Calculator".
    fn at_root(&self) -> bool {
        self.level == PrefsLevel::Settings
    }

    fn on_suspend(&mut self, _svc: &mut dyn Services) {
        self.enter(PrefsLevel::Settings, 0);
        self.last_ms = None;
    }

    fn on_mute(&mut self, svc: &mut dyn Services) {
        self.load(svc);
    }
    fn on_resume(&mut self, svc: &mut dyn Services) {
        self.load(svc);
        self.last_ms = None;
    }

    fn view(&self) -> AppView<'_> {
        // Bumper and list move together (overscroll, §15.9 rule 13): past the top the list is
        // pushed down (`list_dy = +pull`), past the bottom up (`-pull`). `signed_offset` is
        // continuous across a direction flip.
        let push = self.spring.signed_offset();
        let motion = ListMotion {
            list_dy: self.glide.offset() + push,
            bumper: self.spring.end().map(|e| (e, self.spring.offset())),
            needle_x: 0,
            press_sink: 0,
        };
        let labels = match self.level {
            PrefsLevel::Settings => SETTINGS.to_vec(),
            PrefsLevel::Options => vec![],
        };
        let option_labels = match self.level {
            PrefsLevel::Options => self.text().map_or(vec![], |t| t.labels.to_vec()),
            PrefsLevel::Settings => vec![],
        };
        AppView::Prefs(PrefsView {
            level: self.level,
            labels,
            count: self.count(),
            focus: self.focus,
            focused_style: self.focused_style(),
            saved_style: self.saved,
            motion,
            option_labels,
            saved_option: self.saved_option(),
            side: Side::Right, // the shell sets it
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::MemoryServices;
    use crate::view::End;

    fn pv(p: &Prefs) -> PrefsView {
        match p.view() {
            AppView::Prefs(v) => v,
            _ => panic!("not prefs"),
        }
    }

    fn open_options(p: &mut Prefs, s: &mut MemoryServices) {
        p.on_wheel(Wheel::Click, Side::Right, s);
    }

    #[test]
    fn identity_and_default_style() {
        let p = Prefs::new();
        assert_eq!(p.id(), AppId::PREFERENCES);
        assert_eq!(p.name(), "Preferences");
        assert_eq!(
            p.wheel_use(),
            WheelUse {
                turn: true,
                click: true,
                double_click: false
            }
        );
        let v = pv(&p);
        assert_eq!(v.level, PrefsLevel::Settings);
        assert_eq!(v.labels, SETTINGS);
        assert_eq!((v.count, v.focus), (SETTINGS.len(), 0));
        assert_eq!(v.saved_style, LineStyle::WideDash);
        assert!(p.at_root());
    }

    #[test]
    fn click_opens_options_on_saved_style_and_keeps_choice() {
        let mut s = MemoryServices::default();
        s.prefs
            .insert(PREF_MENU_LINE_STYLE.into(), LineStyle::MediumDash.index());
        let mut p = Prefs::new();
        p.on_resume(&mut s);
        open_options(&mut p, &mut s);
        let v = pv(&p);
        assert_eq!(v.level, PrefsLevel::Options);
        assert!(v.labels.is_empty());
        assert_eq!((v.count, v.focus), (4, 2));
        assert_eq!(v.focused_style, LineStyle::MediumDash);
        // turn down (negative) to Wavy: live preview changes, nothing saved yet.
        p.on_wheel(Wheel::Turn(-1), Side::Right, &mut s);
        let v = pv(&p);
        assert_eq!(
            (v.focus, v.focused_style, v.saved_style),
            (3, LineStyle::Wavy, LineStyle::MediumDash)
        );
        assert_eq!(s.prefs[PREF_MENU_LINE_STYLE], LineStyle::MediumDash.index());
        p.on_wheel(Wheel::Click, Side::Right, &mut s);
        assert_eq!(s.prefs[PREF_MENU_LINE_STYLE], LineStyle::Wavy.index());
        let v = pv(&p);
        assert_eq!(
            (v.level, v.saved_style),
            (PrefsLevel::Settings, LineStyle::Wavy)
        );
    }

    #[test]
    fn c_backs_out_without_saving() {
        let mut s = MemoryServices::default();
        let mut p = Prefs::new();
        open_options(&mut p, &mut s);
        p.on_wheel(Wheel::Turn(-1), Side::Right, &mut s);
        assert!(!p.at_root());
        p.on_key(Input::Key(Key::C), &mut s);
        assert_eq!(pv(&p).level, PrefsLevel::Settings);
        assert!(s.prefs.is_empty());
        assert_eq!(pv(&p).saved_style, LineStyle::WideDash);
        // C at the root does nothing here.
        p.on_key(Input::Key(Key::C), &mut s);
        assert!(p.at_root());
    }

    #[test]
    fn focus_moves_with_glide_and_clamps() {
        let mut s = MemoryServices::default();
        let mut p = Prefs::new();
        open_options(&mut p, &mut s);
        p.on_wheel(Wheel::Turn(-1), Side::Right, &mut s); // down one
        assert_eq!(pv(&p).focus, 1);
        assert_eq!(pv(&p).motion.list_dy, 256);
        p.on_wheel(Wheel::Turn(1), Side::Right, &mut s); // up one
        assert_eq!(pv(&p).focus, 0);
        p.on_wheel(Wheel::Turn(5), Side::Right, &mut s); // past top
        assert_eq!(pv(&p).focus, 0);
        p.on_wheel(Wheel::Turn(-9), Side::Right, &mut s);
        assert_eq!(pv(&p).focus, 3);
    }

    #[test]
    fn bumpers_on_ends_and_in_focused_style() {
        let mut s = MemoryServices::default();
        let mut p = Prefs::new();
        open_options(&mut p, &mut s);
        p.on_wheel(Wheel::Turn(1), Side::Right, &mut s); // up past the top (focus 0)
        let v = pv(&p);
        assert_eq!(v.focus, 0);
        assert_eq!(v.motion.bumper, Some((End::Top, 0)));
        assert_eq!(v.focused_style, LineStyle::WideDash);
        // animate 1 frame: pull 3/4 of 96 = 72, list pushed up (the other way) by the same.
        s.tick(FRAME_MS);
        p.tick(&mut s); // first tick sets the clock origin
        s.tick(FRAME_MS);
        p.tick(&mut s);
        let v = pv(&p);
        assert_eq!(v.motion.bumper, Some((End::Top, 72)));
        assert_eq!(v.motion.list_dy, 72);
        // bottom end of a 4-row list.
        p.on_wheel(Wheel::Turn(-9), Side::Right, &mut s);
        p.on_wheel(Wheel::Turn(-1), Side::Right, &mut s);
        for _ in 0..2 {
            s.tick(FRAME_MS);
            p.tick(&mut s); // the flip passes through 0 before the Bottom bumper shows
        }
        let v = pv(&p);
        assert_eq!((v.focus, v.focused_style), (3, LineStyle::Wavy));
        assert_eq!(v.motion.bumper.map(|b| b.0), Some(End::Bottom));
    }

    #[test]
    fn settings_list_turn_past_the_end_is_bumper() {
        let mut s = MemoryServices::default();
        let mut p = Prefs::new();
        p.on_wheel(Wheel::Turn(-(SETTINGS.len() as i16)), Side::Right, &mut s);
        assert_eq!(pv(&p).motion.bumper.map(|b| b.0), Some(End::Bottom));
        assert_eq!(pv(&p).focus, SETTINGS.len() - 1);
    }

    #[test]
    fn auto_off_offers_the_maintainers_times_and_saves_ms() {
        let mut s = MemoryServices::default();
        let mut p = Prefs::new();
        p.on_wheel(Wheel::Turn(-1), Side::Right, &mut s);
        open_options(&mut p, &mut s);
        let v = pv(&p);
        assert_eq!(
            v.option_labels,
            ["2 min", "3 min", "5 min", "10 min", "15 min"]
        );
        assert_eq!((v.count, v.focus, v.saved_option), (5, 0, 0));
        // The line style is not previewed here.
        assert_eq!(v.focused_style, LineStyle::WideDash);
        p.on_wheel(Wheel::Turn(-9), Side::Right, &mut s); // clamps on 15 min
        assert!(s.prefs.is_empty());
        p.on_wheel(Wheel::Click, Side::Right, &mut s);
        assert_eq!(s.prefs[PREF_AUTO_OFF_MS], 900_000);
        assert!(!s.prefs.contains_key(PREF_MENU_LINE_STYLE));
        // Back on the same row; reopening focuses the saved time, and C changes nothing.
        assert_eq!((pv(&p).level, pv(&p).focus), (PrefsLevel::Settings, 1));
        open_options(&mut p, &mut s);
        assert_eq!((pv(&p).focus, pv(&p).saved_option), (4, 4));
        p.on_wheel(Wheel::Turn(1), Side::Right, &mut s);
        p.on_key(Input::Key(Key::C), &mut s);
        assert_eq!((pv(&p).level, pv(&p).focus), (PrefsLevel::Settings, 1));
        assert_eq!(s.prefs[PREF_AUTO_OFF_MS], 900_000);
    }

    #[test]
    fn text_size_offers_four_and_saves_the_index() {
        let mut s = MemoryServices::default();
        let mut p = Prefs::new();
        p.on_wheel(Wheel::Turn(-(TEXT_SIZE as i16)), Side::Right, &mut s);
        open_options(&mut p, &mut s);
        assert_eq!(pv(&p).option_labels, ["Default", "Large", "Small", "Mixed"]);
        assert_eq!((pv(&p).count, pv(&p).focus), (4, 0));
        p.on_wheel(Wheel::Turn(-3), Side::Right, &mut s);
        p.on_wheel(Wheel::Click, Side::Right, &mut s);
        assert_eq!(s.prefs[PREF_TEXT_SIZE], TextSize::Mixed.index());
        assert_eq!(
            (pv(&p).level, pv(&p).focus),
            (PrefsLevel::Settings, TEXT_SIZE)
        );
        assert_eq!(SETTINGS[TEXT_SIZE], "Text Size");
        assert_eq!(TextSize::from_index(9), TextSize::Default);
        for t in TextSize::ALL {
            assert_eq!(TextSize::from_index(t.index()), t);
        }
    }

    #[test]
    fn unknown_stored_values_read_as_the_defaults() {
        for bad in [None, Some(11), Some(119_999), Some(u32::MAX)] {
            assert_eq!(auto_off_from_pref(bad), 120_000, "{bad:?}");
            assert!(sound_from_pref(bad));
            assert_eq!(volume_from_pref(bad), 7);
            assert_eq!(TEXT[3].value(bad), 0, "key sounds off, as in the shell");
        }
        assert_eq!(auto_off_from_pref(Some(0)), 120_000, "never is not offered");
        for t in &TEXT {
            assert_eq!(t.labels.len(), t.values.len());
        }
    }

    #[test]
    fn sound_volume_and_key_sounds_save_their_values() {
        let mut s = MemoryServices::default();
        let mut p = Prefs::new();
        p.on_resume(&mut s);
        for (row, turn, pref, value) in [
            (2, -1, PREF_SOUND, 0),
            (3, 2, PREF_VOLUME, 9),
            (4, -2, PREF_KEY_SOUND, 2),
        ] {
            p.on_wheel(Wheel::Turn(9), Side::Right, &mut s);
            p.on_wheel(Wheel::Turn(-row), Side::Right, &mut s);
            p.on_wheel(Wheel::Click, Side::Right, &mut s);
            p.on_wheel(Wheel::Turn(turn), Side::Right, &mut s);
            p.on_wheel(Wheel::Click, Side::Right, &mut s);
            assert_eq!(s.prefs[pref], value, "{pref}");
            assert_eq!(pv(&p).focus, row as usize);
        }
        assert!(!s.prefs.contains_key(PREF_AUTO_OFF_MS));
        assert!(!sound_from_pref(s.prefs.get(PREF_SOUND).copied()));
    }

    #[test]
    fn suspend_returns_to_settings() {
        let mut s = MemoryServices::default();
        let mut p = Prefs::new();
        open_options(&mut p, &mut s);
        p.on_suspend(&mut s);
        assert!(p.at_root());
    }
}
