//! View-model types for the shell and the apps. Contract: docs/CONTRACTS.md §15.4.
//!
//! calc-core never draws (§13): the shell and every app expose these plain data types and
//! calc-device renders them. Lead-owned, frozen: lanes M2 (shell), M3 (motion, About, Preferences)
//! and M4 (renderer) build against this file and do not edit it. Lengths are fixed-point `Fx`
//! (1/16 px) so every target computes the same frames.
use crate::editor::View;
use crate::motion;
use crate::wheel::Side;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// Fixed-point pixels: 1/16 px per unit. Positive x = right, positive y = down.
pub type Fx = i16;
/// One pixel in `Fx`.
pub const FX_ONE: Fx = 16;

/// The four bumper / menu line styles (Preferences, Menu Line Style). Default `WideDash`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineStyle {
    /// 6 on, 2 off, 1 px tall.
    #[default]
    WideDash,
    /// Unbroken, 1 px tall.
    Solid,
    /// 4 on, 4 off, 1 px tall.
    MediumDash,
    /// 2 px tall: the lit pixels alternate between the two rows.
    Wavy,
}

/// A line style as pixel data, shared by the renderer and Preferences. Column `x` (from the line's
/// left end) is lit when `x % (on + off) < on`; for `alternate` styles the row is `0` on even
/// columns and `1` on odd ones, and every column is lit (`on = 1, off = 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinePattern {
    pub on: u8,
    pub off: u8,
    pub height: u8,
    pub alternate: bool,
}

impl BatteryStep {
    /// Step for a level in percent (clamped to 100): `<= 3` Empty, `<= 15` Low, `<= 70` Mid,
    /// else Full.
    pub const fn from_pct(pct: u8) -> BatteryStep {
        match pct {
            0..=motion::NEARLY_DEAD_PCT => BatteryStep::Empty,
            ..=motion::LOW_BATTERY_PCT => BatteryStep::Low,
            ..=70 => BatteryStep::Mid,
            _ => BatteryStep::Full,
        }
    }
}

/// The Preferences key (via `Services::pref_get`) holding the chosen `LineStyle` index.
pub const PREF_MENU_LINE_STYLE: &str = "menu_line_style";

/// The Preferences key holding the chosen `TextSize` index.
pub const PREF_TEXT_SIZE: &str = "text_size";

/// The Calculator's text size on a tall display (the maintainer, 2026-11-23). A display under 64 rows
/// has one layout and ignores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextSize {
    /// 6x13, with earlier entries above (a coarse-pitch panel keeps its 6x10 history layout).
    #[default]
    Default,
    /// 6x10 at double height: two lines only.
    Large,
    /// 4x6: the whole expression, wrapped, with earlier entries above.
    Small,
    /// `Small` for the expression and the earlier entries, `Default` for the answer.
    Mixed,
}

impl TextSize {
    pub const ALL: [TextSize; 4] = [
        TextSize::Default,
        TextSize::Large,
        TextSize::Small,
        TextSize::Mixed,
    ];

    /// Index in `ALL` (the stored preference value).
    pub const fn index(self) -> u32 {
        self as u32
    }

    /// Inverse of `index`; anything out of range is the default.
    pub fn from_index(i: u32) -> TextSize {
        TextSize::ALL.get(i as usize).copied().unwrap_or_default()
    }
}

/// The Preferences key of the theme: 0 light (default), 1 dark.
pub const PREF_THEME: &str = "theme";
/// The Preferences key of the sound switch: 1 on (default), 0 off.
pub const PREF_SOUND: &str = "sound";
/// The Preferences key of the volume, 1 to 10 (default 7).
pub const PREF_VOLUME: &str = "volume";
/// The Preferences key that says the "SHIFT 0 mutes" note was shown: 1.
pub const PREF_MUTE_HINT: &str = "mute_hint";

/// The Preferences key holding the auto-off time in ms (CADR-0066 Decision 3).
pub const PREF_AUTO_OFF_MS: &str = "auto_off_ms";

impl LineStyle {
    /// Preferences order (option 1..4).
    pub const ALL: [LineStyle; 4] = [
        LineStyle::WideDash,
        LineStyle::Solid,
        LineStyle::MediumDash,
        LineStyle::Wavy,
    ];

    pub const fn pattern(self) -> LinePattern {
        match self {
            LineStyle::WideDash => LinePattern {
                on: 6,
                off: 2,
                height: 1,
                alternate: false,
            },
            LineStyle::Solid => LinePattern {
                on: 1,
                off: 0,
                height: 1,
                alternate: false,
            },
            LineStyle::MediumDash => LinePattern {
                on: 4,
                off: 4,
                height: 1,
                alternate: false,
            },
            LineStyle::Wavy => LinePattern {
                on: 1,
                off: 0,
                height: 2,
                alternate: true,
            },
        }
    }

    /// Index in `ALL` (the stored preference value).
    pub const fn index(self) -> u32 {
        match self {
            LineStyle::WideDash => 0,
            LineStyle::Solid => 1,
            LineStyle::MediumDash => 2,
            LineStyle::Wavy => 3,
        }
    }

    /// Inverse of `index`; anything out of range is the default.
    pub fn from_index(i: u32) -> LineStyle {
        LineStyle::ALL.get(i as usize).copied().unwrap_or_default()
    }
}

/// Which end of a wheel list a bumper sits at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Top,
    Bottom,
}

/// The animated numbers of a wheel list, shared by the menu and Preferences. The renderer places
/// row `i` at `Δy = (i - focus) * ROW + list_dy`, with `x = x0 + arc_inset(Δy)` (`motion`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ListMotion {
    /// Vertical offset of the whole list from rest, added to every row's Δy (focus glide, and the
    /// overscroll of a pulled bumper: bumper and list move together as one body, so a pulled Top
    /// bumper gives `list_dy = +pull` (list pushed down) and a Bottom bumper `list_dy = -pull`
    /// (list pushed up), added to the glide; §15.9 rule 13).
    pub list_dy: Fx,
    /// The bumper being pulled, if any, and the pull (>= 0). The renderer draws the bumper at
    /// its slot plus `list_dy` (it moves with the list toward the center line); `pull` is its
    /// magnitude.
    pub bumper: Option<(End, Fx)>,
    /// The `>` cursor's extra x offset (needle drop): 0 at rest, positive = toward the name.
    pub needle_x: Fx,
    /// The focused row's downward sink while the rim is in (press), 0 or 1 px in `Fx`.
    pub press_sink: Fx,
}

/// The app menu wheel list.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuView<'a> {
    /// App names in menu order (Calculator first, About last).
    pub items: Vec<&'a str>,
    /// Focused item, `0..items.len()`.
    pub focus: usize,
    pub motion: ListMotion,
    /// Hold-charge frame `0..HOLD_CHARGE_FRAMES` while the rim is held (parens sliding in).
    pub hold_charge: Option<u8>,
    /// Style of the bumper lines (from Preferences).
    pub line_style: LineStyle,
    /// The wheel that opened the menu: it owns the layout until it closes (CADR-0106).
    pub side: Side,
}

/// What the shell shows. `Transition` is the simple dither of ruling A10.
#[derive(Debug, Clone, PartialEq)]
pub enum ShellView<'a> {
    App {
        view: AppView<'a>,
        /// Hold-charge frame while the rim is held in an app (before the menu opens).
        hold_charge: Option<u8>,
        /// Press sink of the focused thing, in `Fx` (0 at rest).
        press_sink: Fx,
    },
    Menu(MenuView<'a>),
    /// A launch / return / open dither between two views: `frame` of `frames`, 4x4 Bayer.
    Transition {
        kind: TransitionKind,
        frame: u8,
        frames: u8,
        from: Box<ShellView<'a>>,
        to: Box<ShellView<'a>>,
    },
    /// The cold-boot animation (§16): `frame` of `frames`. `to` is the view that dithers in
    /// last (the Calculator); the renderer draws picture `art` on a 128x64 screen, or the parens and
    /// `name` on any other size, then `to` by `frame`.
    Boot {
        frame: u8,
        frames: u8,
        /// The model name shown between the parens ("Pocket", "Scientific", ...).
        name: String,
        /// Which boot picture, `0..motion::BOOT_ART_COUNT` (CADR-0108).
        art: u8,
        to: Box<ShellView<'a>>,
    },
}

/// The battery glyph's fill, 4 levels (§16): `Empty` 0..=3 % (nearly dead), `Low` 4..=15, `Mid`
/// 16..=70, `Full` 71..=100. (`Mid` and `Full` are drawn only during a power animation.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStep {
    Empty,
    Low,
    Mid,
    Full,
}

/// The battery's data for the status strip (§16). The glyph is drawn only while `low` or while a
/// power animation runs; `None` in `StatusView` means the target has no power information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryView {
    pub step: BatteryStep,
    /// Show the charging mark (plugged and charging, or plugged and full).
    pub charging: bool,
    /// Low-battery warning active (level <= 15 % and not plugged).
    pub low: bool,
    /// Blink phase at 1 Hz of the nearly-dead warning (<= 3 %): `true` = glyph drawn this frame,
    /// `false` = hidden. Always `true` above 3 % and when `low` is false.
    pub blink_on: bool,
}

/// Which power animation (§16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAnimKind {
    PlugIn,
    Full,
    Unplug,
}

/// A power animation overlay on the status strip: `frame` of `frames` (`0..frames`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerAnim {
    pub kind: PowerAnimKind,
    pub frame: u8,
    pub frames: u8,
}

/// Status-strip data the renderer reads for EVERY `ShellView` (§16): the battery glyph and the
/// running power animation. Pulled from `Shell::status()`. The default (no glyph, no animation)
/// is what a target without power information shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StatusView {
    pub text_size: TextSize,
    /// The dark theme: the Calculator, the menu, Preferences and About are drawn inverted; an app's own
    /// screen never is (the maintainer, 2026-11-25).
    pub dark: bool,
    pub battery: Option<BatteryView>,
    pub power_anim: Option<PowerAnim>,
    /// The sound was just turned on or off with SHIFT+0: drawn over everything.
    pub sound_toast: Option<SoundToast>,
    /// A save was refused (CADR-0058): drawn over everything.
    pub save_notice: Option<NoticeText>,
}

/// One short line, kept in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoticeText {
    text: [char; NoticeText::MAX],
    len: u8,
}

impl NoticeText {
    /// The columns of the system face on a 128 px screen.
    pub const MAX: usize = 20;

    /// The first `MAX` chars of `s`.
    pub fn new(s: &str) -> NoticeText {
        let mut n = NoticeText {
            text: [' '; NoticeText::MAX],
            len: 0,
        };
        for (slot, c) in n.text.iter_mut().zip(s.chars()) {
            *slot = c;
            n.len += 1;
        }
        n
    }

    pub fn chars(&self) -> &[char] {
        &self.text[..self.len as usize]
    }
}

/// The short note about the sound (ASK-0104).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundToast {
    Muted,
    On,
    /// "SHIFT 0 mutes", once in the life of a device.
    Hint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    Open,
    Launch,
    Return,
}

/// An app's screen.
#[derive(Debug, Clone, PartialEq)]
pub enum AppView<'a> {
    Calculator(View<'a>),
    About(AboutView),
    Prefs(PrefsView),
    /// A draw-list app (a Clojure app; CADR-0066 Decision 4): a flat list of commands the
    /// renderer draws in order. calc-core never draws (CONTRACTS §13). Its `screen` text is none:
    /// the pixels are the truth (ASK-0069).
    Draw(&'a [DrawCmd]),
}

/// How a draw command sets the pixels it covers (`docs/design/clojure-apps.md` §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    /// Lit (dark) pixels: the default.
    Black,
    /// Unlit pixels: erases.
    White,
    /// Flips each pixel.
    Xor,
    /// A colour of the 16-colour palette, by index 0..=15 (`crate::palette16`, WS-PL-27). On a
    /// 1-bit host it draws as its `lit` bit; on a `:display/depth 4` host as its colour. Index 0
    /// is the same as `Black`, index 1 as `White`.
    Color(u8),
}

/// A text face. The renderer owns the glyphs (CONTRACTS §15.9 rule 14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Font {
    /// 3×4 digits and a few capitals, for a score line (`:tiny`).
    Tiny,
    /// 5×7 (`:lcd5x7`).
    Small,
    /// The system face, 6×10 (the default).
    Normal,
}

/// Where `x` sits in a text: its left edge, its centre or its right edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// One flat draw command (CADR-0066 Decision 4). Integer pixels, origin top left; anything
/// outside the panel or the current `Clip` is clipped, not an error. Groups and offsets are
/// resolved by the host before the renderer sees the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrawCmd {
    /// Every pixel unlit.
    Clear,
    /// A rectangle's 1 px outline.
    Rect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        ink: Ink,
    },
    /// A solid rectangle.
    Fill {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        ink: Ink,
    },
    /// A 1 px line from (x0, y0) to (x1, y1), both ends included.
    Line {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        ink: Ink,
    },
    /// Text whose top is `y`, placed by `align` at `x`.
    Text {
        x: i32,
        y: i32,
        text: String,
        font: Font,
        align: Align,
        ink: Ink,
    },
    /// Flips every pixel of the rectangle.
    Invert { x: i32, y: i32, w: i32, h: i32 },
    /// Lights an ordered 4×4 pattern over the rectangle: `level` 0 (none) to 16 (all).
    Dither {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        level: u8,
    },
    /// Later commands draw only inside this rectangle (already intersected by the host).
    Clip { x: i32, y: i32, w: i32, h: i32 },
    /// A 1-bit sprite with its top left at (x, y) (CADR-0075): `h` rows of `(w + 7) / 8` bytes,
    /// most significant bit first. A set bit draws `ink`; a clear bit leaves the pixel. The host
    /// has already chosen the frame and applied any flip.
    Sprite {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        bits: Vec<u8>,
        ink: Ink,
    },
}

/// About: a title and two text lines per page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AboutView {
    /// Always `"(about)"`.
    pub title: &'static str,
    /// Current page, `0..pages`.
    pub page: u8,
    pub pages: u8,
    /// The two lines of this page (<= display width; the renderer clips).
    pub lines: [String; 2],
}

/// Which list Preferences is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefsLevel {
    /// The settings list (names): "Menu Line Style", "Auto Off".
    Settings,
    /// The options of one setting. For Menu Line Style each row is drawn as the line itself
    /// (`LineStyle::ALL`), not named.
    Options,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrefsView {
    pub level: PrefsLevel,
    /// Row labels at `Settings` level; empty at `Options` level.
    pub labels: Vec<&'static str>,
    /// Number of rows at this level.
    pub count: usize,
    pub focus: usize,
    /// The style of the focused option while at `Options` level (live preview: the list's bumpers
    /// are drawn in it); otherwise the saved style.
    pub focused_style: LineStyle,
    /// The style already saved (the option marked as current).
    pub saved_style: LineStyle,
    pub motion: ListMotion,
    /// At `Options` level, the option names of a text setting (e.g. "Auto Off": 2 min /
    /// 3 min ...). Empty = the rows are `LineStyle::ALL`, drawn as lines (CONTRACTS §19.12, S-212).
    pub option_labels: Vec<&'static str>,
    /// At `Options` level, the index of the saved option (the row marked as current).
    pub saved_option: usize,
    /// The layout of the menu that launched Preferences. The shell sets it; the app's own value
    /// is not read (CADR-0106).
    pub side: Side,
}
