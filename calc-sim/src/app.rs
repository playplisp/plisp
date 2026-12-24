//! The simulator UI (contract §12.6). Every input goes through `SimDevice`: keys through the fake
//! matrix and scanner (`tap_key`), the thumbwheel through the fake encoder pins (`rotate`,
//! `press_encoder`), the debug "inject text" box through `inject`. Nothing here touches `Editor`.
use crate::audio::{self, AudioBackend};
use crate::embed::{Envelope, Refusal, SimMsg};
use crate::face;
use crate::fb::FrameBuffer;
use crate::panel::{self, PANELS, PanelProfile, Response};
use crate::power::{self, Battery};
use crate::theme::Theme;
use calc_audio::{Output, SystemSound};
use calc_core::app::AppSound;
use calc_core::editor::{Entry, Shown};
use calc_core::keys::{keycap, shift_legend};
use calc_core::mem::{self, Scope};
use calc_core::shell::PREF_KEY_SOUND;
use calc_core::view::{AppView, PREF_SOUND, PREF_VOLUME, ShellView};
use calc_core::wheel::{FRAME_MS, Gesture, Side};
use calc_core::{DeviceInfo, EncoderEvent, Key, MemoryServices, Services};
use calc_device::sim::SimDevice;
use calc_device::{CalcLayout, KEYMAP, calc_layout, render_shell_status_caps};
use eframe::egui::{self, Align2, Color32, Event, FontId, Rect, Sense, Stroke, StrokeKind, Vec2};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// The longest device tick in [`App::sync_clock`]'s catch-up: half a 20 fps frame, so an app's
/// frame is never more than this late (the device's own loop ticks faster still).
const TICK_MS: u64 = FRAME_MS / 2;
/// How much of a long step [`App::sync_clock`] replays tick by tick; older time goes in one step.
const CATCH_UP_MS: u64 = 250;
/// The repaint delay while something animates. The timer starts after this frame's work and the
/// browser then waits for its next refresh, so asking for FRAME_MS gave a frame every 67 ms on a
/// 60 Hz screen. One 60 Hz refresh less lands on the refresh 50 ms after this one.
const REPAINT_MS: u64 = FRAME_MS - 17;

/// Width of the face (screen bezel and keypad), in points. The panel's viewing window fills it
/// less the bezel margins; its height follows from the panel's aspect (`PanelProfile::layout`).
const FACE_W: f32 = 480.0;
/// The case bezel around the panel's viewing window: narrow (the maintainer, 2026-11-22 face v2:
/// "narrow bezel is in vogue"), with rounded corners.
const MARGIN: f32 = 8.0;
/// The LCD glass round the pixel grid, in points (about half a CSS px in the embed): the screen reads
/// edge to edge (the maintainer, 2026-11-22, decision card A).
const GLASS_PAD: f32 = 0.75;
/// The device body (face v2, the maintainer, 2026-11-22): its outline, the bezel, the window, the keys and the wheel
/// axis are the shell's (`crate::face`, from `hw/enclosure/board3d.json`; the maintainer, 2026-11-27). The style stays
/// here: a bottom edge that arcs down a little (as the Game Boy Color's), darker side edges, and the case's drop
/// shadow under it.
const BODY_DROP: f32 = 8.0;
const BODY_SIDE: f32 = 5.0;
/// The room right of the case for the wheel and its arrows, and the same room left of it, so the
/// device sits in the middle of the frame (the maintainer: no empty column on one side only).
const WHEEL_SIDE: f32 = 84.0;
/// The wheel disc's radius (bigger: easier to touch), the gap from it to the arrows' arc, the
/// arrows' line width and head size.
const WHEEL_R: f32 = 66.0;
const ARROW_GAP: f32 = 18.0;
const ARROW_W: f32 = 7.0;
const ARROW_HEAD: f32 = 14.0;
/// Width the face needs: the face with its wheel room both sides, and the central panel's frame
/// and spacing.
const FACE_NEEDS_W: f32 = 2.0 * WHEEL_SIDE + crate::face::BODY_W + 42.0;

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// The face-on wheel (WHL1): the share of its diameter hidden behind the case's right edge, the
/// degrees per detent (the Mitsumi wheel's 15 detents a turn), and the arrows' colours: gray
/// until turning does something. Face v2 (the maintainer, 2026-11-22): the disc is bigger and its
/// centre sits just outside the case (a 0.41 clip puts it 12 pt out), so the press button is
/// whole and clear of the screen. `?wheelclip=` still moves it, up to the centre on the edge (0.5).
pub const WHEEL_CLIP: f32 = 2.0 / 3.0;
/// The largest clip `?wheelclip=` accepts: the centre on the case edge (further in, the button
/// would cover the screen).
const WHEEL_CLIP_MAX: f32 = 2.0 / 3.0;
/// The stock wheel: black (`colors.wheel` of `hw/enclosure/board3d.json`), 18 ridges (CADR-0127).
const WHEEL_BLACK: [u8; 3] = [0x1B, 0x1B, 0x1E];
const WHEEL_RIDGES: usize = 18;
const DEG_PER_DETENT: f32 = 24.0;
/// The wheel's invisible drag strip (the maintainer, 2026-11-22: easy to grab, forgiving): its height,
/// how far it reaches right of the disc, and the vertical move before a drag turns anything.
const WHEEL_GRAB_H: f32 = 3.6 * WHEEL_R;
const WHEEL_GRAB_EXTRA_W: f32 = 14.0;
/// Below this scale (CSS pixels per point: a frame under about 269 px wide or 279 px tall) `auto`
/// shows the screen alone. The site's narrowest device, 288 px on a 320 px phone, is above it.
const CRAMPED_SCALE: f32 = 0.4;
/// A press on the lone screen that moves more than this (CSS pixels) is a swipe; one held still
/// this long is the wheel's switch held down; a shorter one is a click, this long.
const SCREEN_SWIPE_PX: f32 = 10.0;
const SCREEN_HOLD_SECS: f64 = 0.25;
const SCREEN_CLICK_SECS: f64 = 0.06;
/// A swipe of this many CSS pixels turns the wheel one detent.
const SCREEN_PX_PER_DETENT: f32 = 18.0;

/// What the embed draws (`?view=`, design §2 "View").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EmbedView {
    /// The face, or the screen alone in a frame too small for the keys.
    #[default]
    Auto,
    Face,
    Screen,
}

impl EmbedView {
    /// From `?view=`; a missing or unknown value is `Auto`.
    pub fn from_param(v: Option<&str>) -> EmbedView {
        match v {
            Some("face") => EmbedView::Face,
            Some("screen") => EmbedView::Screen,
            _ => EmbedView::Auto,
        }
    }
}

/// The arrows beside the wheel (`?wheelHints=`, `config {wheelHints}`; the maintainer, 2026-11-24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WheelHints {
    Show,
    /// Shown until the person has turned the wheel [`WHEEL_LEARNED_TURNS`] times; then they fade.
    #[default]
    Auto,
    Hide,
}

impl WheelHints {
    pub fn id(self) -> &'static str {
        match self {
            WheelHints::Show => "show",
            WheelHints::Auto => "auto",
            WheelHints::Hide => "hide",
        }
    }

    pub fn by_id(id: &str) -> Option<WheelHints> {
        [WheelHints::Show, WheelHints::Auto, WheelHints::Hide]
            .into_iter()
            .find(|h| h.id() == id)
    }
}

/// The wheel counts as learned after this many turns of a person that do something. Detents less
/// than [`WHEEL_TURN_GAP`] seconds apart are one turn.
const WHEEL_LEARNED_TURNS: u8 = 3;
const WHEEL_TURN_GAP: f64 = 0.4;
/// Seconds for the arrows to fade in or out.
const WHEEL_HINT_FADE: f64 = 1.0;

/// A touch on the lone screen.
#[derive(Debug, Clone, Copy)]
struct ScreenTouch {
    /// The wheel this touch is.
    side: Side,
    /// When the press began, while it lasts.
    since: Option<f64>,
    swiped: bool,
    /// A click's release time.
    click_until: Option<f64>,
}
impl Default for ScreenTouch {
    fn default() -> Self {
        ScreenTouch {
            side: Side::Right, // set by each press before it is read
            since: None,
            swiped: false,
            click_until: None,
        }
    }
}

/// The wheel on the half of `face` that `x` is in.
fn side_of(x: f32, face: Rect) -> Side {
    if x < face.center().x {
        Side::Left
    } else {
        Side::Right
    }
}
const WHEEL_DRAG_DEAD: f32 = 6.0;
/// The rim radius a drag moves: a little inside the disc's edge, where a thumb rests.
const WHEEL_DRAG_R: f32 = 0.8 * WHEEL_R;
/// The smallest press area of the wheel's button on the page, in CSS pixels (a comfortable touch
/// target; the maintainer, 2026-11-22).
pub const MIN_TOUCH_CSS_PX: f32 = 44.0;
/// The desktop's theme option (GRW1-T2): the id after `--theme`, or in `--theme=<id>`.
pub fn theme_arg(args: &[String]) -> Option<&str> {
    args.iter().enumerate().find_map(|(i, a)| {
        a.strip_prefix("--theme=").or_else(|| {
            (a == "--theme")
                .then(|| args.get(i + 1).map(String::as_str))
                .flatten()
        })
    })
}
const FLASH_SECS: f64 = 0.15;
/// Seconds past the auto-off time during which the UI still polls the clock.
const AUTO_OFF_MARGIN_SECS: f64 = 5.0;
/// Wheel notch sizes: one detent per `Line` unit, per 100 pixels of `Point` scroll, per 12 px drag (one ridge).
const SCROLL_POINTS_PER_DETENT: f32 = 100.0;
const DRAG_PX_PER_DETENT: f32 = 12.0;
const SCROLL_IDLE_SECS: f64 = 0.15;
/// Above common OS repeat delays (up to ~1 s on Windows, 1.5 s slow settings elsewhere); every
/// press, repeats included, refreshes an entry.
const DOWN_EXPIRY_SECS: f64 = 2.5;
const TEXT_ONLY_REPEAT_SECS: f64 = 0.4;

/// The debug inject box's widget id.
fn inject_id() -> egui::Id {
    egui::Id::NULL.with("inject_box")
}

/// Keys that turn the wheel; their OS auto-repeat is kept on purpose (holding one keeps turning).
fn is_arrow(k: egui::Key) -> bool {
    use egui::Key as K;
    matches!(k, K::ArrowLeft | K::ArrowRight | K::ArrowUp | K::ArrowDown)
}

/// What a PC key stands for: a keycap, a thumbwheel detent, or the wheel switch going down / up.
/// Everything reaches the shell through the pins and the recognizer (`SimDevice`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcInput {
    Key(Key),
    /// One detent: `Cw` = `Turn(+1)`, toward the top. `Press` is a whole click through the pins
    /// (advances device time; for tests only: the UI uses `WheelDown` / `WheelUp`).
    Encoder(EncoderEvent),
    /// The wheel switch closes (mouse down on the drawn wheel, Tab down).
    WheelDown,
    /// The wheel switch opens.
    WheelUp,
}

/// A typed PC character -> the keycap that carries it. `None` for everything else: the keypad has
/// no letters (R§1), so other printable ASCII is NOT injected. (`=` is accepted as a convenience
/// for the `=` keycap next to Enter.)
pub fn pc_char(c: char) -> Option<Key> {
    match c {
        '=' => Some(Key::Eq),
        'a' | 'A' => Some(Key::Ans),
        _ => pad_char(c),
    }
}

/// The characters whose keycap is a plain text key: digits `. ( ) + - * /` and space. Used by the
/// debug inject box and by paste, where `a` is a letter (not ANS) and `=` must not evaluate.
pub fn pad_char(c: char) -> Option<Key> {
    Some(match c {
        '0'..='9' => Key::Digit(c as u8 - b'0'),
        '.' => Key::Dot,
        ' ' => Key::Spc,
        '(' => Key::Open,
        ')' => Key::Close,
        '+' => Key::Add,
        '-' => Key::Sub,
        '*' => Key::Mul,
        '/' => Key::Div,
        _ => return None,
    })
}

/// Shift/Control/Alt/Super: modifiers, never keypad keys. Their OS auto-repeat must not count.
fn is_modifier(k: egui::Key) -> bool {
    use egui::Key as K;
    matches!(
        k,
        K::ShiftLeft
            | K::ShiftRight
            | K::ControlLeft
            | K::ControlRight
            | K::AltLeft
            | K::AltRight
            | K::SuperLeft
            | K::SuperRight
    )
}

/// A PC key that is one keypad key with no modifier, for holding while an app is in front
/// (CADR-0077): the digits, `-` `.` `/` space, Enter (`=`), Backspace (DEL) and A (ANS).
/// Keys that need Shift (`( ) + *`) stay taps. With the char that key's Text event carries.
pub fn hold_key(key: egui::Key, mods: egui::Modifiers) -> Option<(Key, Option<char>)> {
    use egui::Key as K;
    if mods.shift || mods.ctrl || mods.alt || mods.command {
        return None;
    }
    let digit = |n: u8| (Key::Digit(n), Some((b'0' + n) as char));
    Some(match key {
        K::Num0 => digit(0),
        K::Num1 => digit(1),
        K::Num2 => digit(2),
        K::Num3 => digit(3),
        K::Num4 => digit(4),
        K::Num5 => digit(5),
        K::Num6 => digit(6),
        K::Num7 => digit(7),
        K::Num8 => digit(8),
        K::Num9 => digit(9),
        K::Minus => (Key::Sub, Some('-')),
        K::Period => (Key::Dot, Some('.')),
        K::Slash => (Key::Div, Some('/')),
        K::Space => (Key::Spc, Some(' ')),
        K::A => (Key::Ans, Some('a')),
        K::Enter => (Key::Eq, None),
        K::Backspace => (Key::Del, None),
        _ => return None,
    })
}

/// Non-text PC keys: Enter `=`, Backspace DEL, Esc C (Shift+Esc AC; hold Esc 2 s = OFF, see
/// `handle_events`), F1-F6 the function row in order. Wheel turns: Up / Left =
/// `Turn(+1)` (toward the top), Down / Right = `Turn(-1)`. Tab is the wheel switch: it
/// goes down on the key press and up on the release, so holding it 600 ms is a long press.
pub fn pc_key(key: egui::Key) -> Option<PcInput> {
    use egui::Key as K;
    Some(match key {
        K::Enter => PcInput::Key(Key::Eq),
        K::Backspace => PcInput::Key(Key::Del),
        K::Escape => PcInput::Key(Key::C),
        K::F1 => PcInput::Key(Key::Shift),
        K::F2 => PcInput::Key(Key::C),
        K::F3 => PcInput::Key(Key::Del),
        K::F4 => PcInput::Key(Key::Mr),
        K::F5 => PcInput::Key(Key::MPlus),
        K::F6 => PcInput::Key(Key::Sqrt),
        // Left / Right keep their old meaning in the Calculator (Right = cursor right = newer =
        // `Turn(-1)`); in the menu that makes Left = up, Right = down.
        K::ArrowRight | K::ArrowDown => PcInput::Encoder(EncoderEvent::Ccw),
        K::ArrowLeft | K::ArrowUp => PcInput::Encoder(EncoderEvent::Cw),
        K::Tab => PcInput::WheelDown,
        _ => return None,
    })
}

/// The wheel whose switch a PC key is: Tab the right one (Shift+Tab the left), `[` the left and `]`
/// the right, so a keyboard reaches both, in the embed too (CADR-0106 decision 16).
fn wheel_key(key: egui::Key, shift: bool) -> Option<Side> {
    match key {
        egui::Key::Tab if shift => Some(Side::Left),
        egui::Key::Tab | egui::Key::CloseBracket => Some(Side::Right),
        egui::Key::OpenBracket => Some(Side::Left),
        _ => None,
    }
}

/// PC keys the app owns: consumed before widgets run so egui never uses them for focus or clicks.
const CONSUMED: [egui::Key; 15] = [
    egui::Key::ArrowDown,
    egui::Key::Enter,
    egui::Key::Space,
    egui::Key::Backspace,
    egui::Key::Tab,
    egui::Key::Escape,
    egui::Key::F1,
    egui::Key::F2,
    egui::Key::F3,
    egui::Key::F4,
    egui::Key::F5,
    egui::Key::F6,
    egui::Key::ArrowLeft,
    egui::Key::ArrowRight,
    egui::Key::ArrowUp,
];

/// Accumulate `delta` and return one event per whole `step`: positive is clockwise.
pub fn detents(acc: &mut f32, delta: f32, step: f32) -> Vec<EncoderEvent> {
    *acc += delta;
    // f32 sums such as ten times 0.1 land a hair under 1.0.
    let thresh = step - 1e-3 * step.min(1.0);
    let mut out = Vec::new();
    while *acc >= thresh {
        *acc -= step;
        out.push(EncoderEvent::Cw);
    }
    while *acc <= -thresh {
        *acc += step;
        out.push(EncoderEvent::Ccw);
    }
    out
}

/// A small speaker, `h` points high and wide, for the SHIFT legend of 0 (mute).
fn paint_speaker(painter: &egui::Painter, at: egui::Pos2, h: f32, col: Color32) {
    let p = |x: f32, y: f32| at + Vec2::new(x * h, y * h);
    painter.rect_filled(Rect::from_two_pos(p(-0.5, -0.18), p(-0.25, 0.18)), 0.0, col);
    painter.add(egui::Shape::convex_polygon(
        vec![p(-0.3, -0.18), p(0.0, -0.45), p(0.0, 0.45), p(-0.3, 0.18)],
        col,
        Stroke::NONE,
    ));
    for r in [0.22_f32, 0.44] {
        let arc = (-3..=3).map(|i| {
            let a = i as f32 * 0.3;
            p(0.06 + r * a.cos(), r * a.sin())
        });
        painter.add(egui::Shape::line(arc.collect(), Stroke::new(h * 0.1, col)));
    }
}

/// One key's face. Every legend comes from `calc_core::keys` (`keycap`, `shift_legend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyFace {
    pub pos: (usize, usize),
    pub key: Key,
    pub primary: &'static str,
    pub shifted: Option<&'static str>,
}

/// The faces of all 26 keys, in KEYMAP order (function row first). Spares have no face.
pub fn key_faces() -> Vec<KeyFace> {
    let mut out = Vec::new();
    for (r, row) in KEYMAP.iter().enumerate() {
        for (c, key) in row.iter().enumerate() {
            if let Some(k) = *key {
                out.push(KeyFace {
                    pos: (r, c),
                    key: k,
                    primary: keycap(k),
                    shifted: shift_legend(k),
                });
            }
        }
    }
    out
}

/// What the wasm glue (`embed_web.rs`) hands to a frame, in arrival order. The `message`
/// listener cannot hold `&mut CalcSimApp` while egui runs, so it queues these and `frame_ui`
/// drains them at the start of the frame (embed design §4 "Order", exception 1).
#[derive(Debug, Clone, PartialEq)]
pub enum EmbedIn {
    /// `hostOrigin` was just set: call `embed_attach` (design §6).
    Attach,
    /// Send the unasked `ready` (a load with an allowed `?host=`, design §4).
    TakeReady,
    /// A message that `parse` accepted.
    Msg(Envelope),
    /// A message the mapper or `parse` refused: reply with its `error`.
    Refuse(Refusal),
}

/// The queue between the listener and the frame, bounded at [`EMBED_IN_MAX`]: while frames stop
/// (a hidden tab) a host that keeps posting must not grow it without limit.
#[derive(Debug, Default)]
pub struct InboxQ {
    q: VecDeque<EmbedIn>,
    /// Messages dropped because the queue was full (no reply is sent for them).
    pub dropped: usize,
}

impl InboxQ {
    /// Room for `n` more items? If not, count one dropped message and return false: the caller
    /// maps and queues nothing (no reply, no `Attach`).
    pub fn admit(&mut self, n: usize) -> bool {
        if self.q.len() + n > EMBED_IN_MAX {
            self.dropped += 1;
            return false;
        }
        true
    }
    /// Queue an item (call `admit` first for a host message).
    pub fn push_back(&mut self, item: EmbedIn) {
        self.q.push_back(item);
    }
    pub fn pop_front(&mut self) -> Option<EmbedIn> {
        self.q.pop_front()
    }
    pub fn len(&self) -> usize {
        self.q.len()
    }
    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }
}

pub type EmbedInbox = Rc<RefCell<InboxQ>>;

/// The output queue keeps at most this many messages (design §4 "The output queue is bounded").
pub const EMBED_OUT_MAX: usize = 256;
/// The inbox keeps at most this many messages; past that a message is dropped with no reply.
pub const EMBED_IN_MAX: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Flash {
    Key(Key),
    Wheel(Side),
    /// The push button under the wheel (the rim switch).
    Rim(Side),
}

/// One wheel as the face draws it and the pointer and the keyboard hold it (CADR-0106: two equal
/// wheels, one on each side edge).
#[derive(Debug, Clone, Default)]
struct WheelUi {
    phase: f32,
    /// The pointer drags the disc (WHL1), and the angle turned in this drag (degrees).
    disc_angle: Option<f32>,
    disc_turned: f32,
    /// The drawn angle in degrees: it eases to the detent count and follows a drag.
    disc_shown: f32,
    /// The drag crossed the button's dead zone: take the angle again where it leaves.
    disc_resume: bool,
    rect: Option<Rect>,
    /// The menu button as a circle (centre, radius): the mouse wheel over it turns the wheel too, also
    /// where it sits over the case, outside `rect`.
    button: Option<(egui::Pos2, f32)>,
    /// The wheel's push button (the wheel's click).
    rim_rect: Option<Rect>,
    /// Detents delivered in this drag.
    drag_done: i32,
    /// The switch is held by the mouse / by this key of the PC keyboard.
    mouse_down: bool,
    kb_key: Option<egui::Key>,
}

pub struct CalcSimApp {
    /// `ManuallyDrop` so `Drop for CalcSimApp` can drop it inside a `mem::Scope` (§18.3).
    /// `pub(crate)`: the embed API (`embed.rs`) drives the device through it.
    pub(crate) dev: std::mem::ManuallyDrop<SimDevice>,
    /// The embed API's state: the running script, the funnel, the `screen` baseline (`embed.rs`).
    pub(crate) embed: crate::embed::EmbedState,
    fb: FrameBuffer,
    /// The simulated display panel (CADR-0046): resolution, shape and look. Switchable between
    /// the ordered panels (`panel::PANELS`) in the debug panel.
    panel: PanelProfile,
    /// The panel draws its own logical screen (SCR1-T6's switch, `?screen=panel`), not the frame the
    /// code draws until SCR1-T9.
    logical_screen: bool,
    /// Draw the FSTN's slow response (CADR-0046 rule 5). Off by default.
    fstn_response: bool,
    /// Draw the case-study panel's blur (CADR-0210): on, and only a panel with `blur` has one.
    blur_on: bool,
    response: Response,
    /// Some pixel is still fading (only with `fstn_response`): keep repainting.
    fading: bool,
    show_panel: bool,
    flashes: Vec<(Flash, f64)>,
    /// Indexed by `Side::index`.
    wheels: [WheelUi; 2],
    /// The share of a wheel's diameter hidden behind the face's edge.
    wheel_clip: f32,
    /// The site theme the face is drawn in (GRW1-T2): `?theme=`, the embed's `theme` message,
    /// or `--theme` on the desktop. `reset` keeps it.
    theme: &'static Theme,
    /// The theme whose colours egui's own widgets and the window behind the face last took
    /// (`apply_theme_visuals`); `None` until the first frame.
    visuals_for: Option<&'static str>,
    /// The device body drawn round the calc face (GRW1-T2); `None` without the keys.
    body_rect: Option<Rect>,
    /// The panel's dots as one image (nearest-neighbour), its rect and physical pixels per dot.
    dots_tex: Option<egui::TextureHandle>,
    dots_rect: Option<(Rect, f32)>,
    /// What `dots_tex` holds: its upscale and the panel's pixels.
    dots_shown: (usize, Vec<u8>),
    scroll_acc: f32,
    last_scroll: f64,
    /// The wheel `scroll_acc`'s partial notch belongs to.
    scroll_side: Side,
    down: Vec<(egui::Key, f64)>,
    last_text_only: Option<(char, f64)>,
    inject_text: String,
    typing: bool,
    /// Real time (egui seconds) the device clock was last synced to; `None` before the first frame.
    clock_at: Option<f64>,
    /// Seconds the cold boot still waits, on its first frame, before its clock starts (`pace_boot`).
    boot_wait: f64,
    /// Milliseconds carried over because the device clock moves in whole ms.
    clock_frac_ms: f64,
    /// Real time (egui seconds) of the last frame that carried input events.
    last_activity: f64,
    /// `save_count` last written to the browser store (wasm only; harmless elsewhere).
    persisted_saves: usize,
    /// Length of the snapshot last written to the store (the debug panel shows it; recorded by
    /// `persist` so the panel never clones the snapshot per frame).
    snapshot_len: usize,
    /// The C keycap is held down by the mouse / by Esc: the device sees the press and the release
    /// separately, so a 2 s hold is OFF (rev 6).
    c_mouse_down: bool,
    c_kb_down: bool,
    /// A keypad key the mouse or a finger holds down while an app other than the Calculator is in
    /// front (CADR-0077): the app gets the press now and the release when it is let go.
    held_key: Option<Key>,
    /// Keypad keys the PC keyboard holds down while an app is in front, oldest first, by egui key:
    /// the matrix holds one key, so a release while another is still down presses that one again
    /// (the maintainer, 2026-11-22: Slipstream lost its steering on rapid taps from the keyboard).
    kb_held: Vec<(egui::Key, Key)>,
    /// After focus loss the mouse button is ignored until it is released.
    rim_ignore: bool,
    /// The same for the C keycap held by the mouse.
    c_ignore: bool,
    screen_rect: Option<Rect>,
    /// Preferences last written to the browser store.
    persisted_prefs: std::collections::BTreeMap<String, u32>,
    persisted_store: AppStore,
    /// The last gesture the shell was given that is worth showing, and its device time.
    last_gesture: Option<(String, u64)>,
    /// The simulated battery behind `Services::power()` (§7.5, §16.1).
    battery: Battery,
    /// The battery last written to the browser store.
    persisted_battery: Battery,
    /// Embed mode (`index.html?embed=1`, design §2): the device face only, no debug panel, and no
    /// storage at all (`new` does not load, `frame_ui` does not `persist`).
    embed_mode: bool,
    /// Reader was installed for a book (`load_book`): it is in the menu only once a book is loaded.
    pub(crate) reader_installed: bool,
    /// The title of the book loaded last (`load_book`).
    pub(crate) book_title: Option<String>,
    /// What the last book load said (shown in the header).
    pub(crate) book_note: Option<String>,
    /// Files the browser has read from a drop, waiting for the next frame (the web only).
    book_inbox: Rc<RefCell<Vec<(String, Vec<u8>)>>>,
    /// Whether the keypad and wheel are drawn when the host has not sent `config.keypad`
    /// (`?keys=0` clears it).
    embed_keys: bool,
    /// What the embed draws (`?view=`), and whether the frame is too small for the keys now.
    embed_view: EmbedView,
    wheel_hints: WheelHints,
    /// The person's turns so far (up to [`WHEEL_LEARNED_TURNS`]), and the time of the last detent.
    wheel_turns: u8,
    wheel_turned_at: f64,
    /// How much of the arrows shows (0 to 1), and the time of the last step of the fade.
    wheel_hint_alpha: f32,
    wheel_hint_at: Option<f64>,
    embed_cramped: bool,
    /// The embed's first frames, before its zoom fits the frame: nothing is drawn.
    embed_unfitted: bool,
    embed_fitted: bool,
    /// A touch on the screen while it stands alone (`screen_touch`).
    screen_touch: ScreenTouch,
    /// Messages the wasm glue queued for the next frame.
    embed_inbox: EmbedInbox,
    /// Output since the glue last took it (`take_embed_out`), bounded by `EMBED_OUT_MAX`.
    embed_out: Vec<SimMsg>,
    /// The sound output (SND1-T9): opens its device on the first command.
    audio: crate::audio::Audio,
}

impl Default for CalcSimApp {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CalcSimApp {
    fn drop(&mut self) {
        let _s = Scope::enter();
        // SAFETY: `dev` is dropped exactly once, here, and never used after `drop` returns.
        unsafe { std::mem::ManuallyDrop::drop(&mut self.dev) }
    }
}

/// The longest step of the device clock in one drawn frame while the cold boot plays.
const BOOT_STEP_SECS: f64 = 0.1;
/// How long a host fades the embed in over its loading screen (web cart-embed.js: 300 ms).
const EMBED_FADE_SECS: f64 = 0.3;

/// The raw pick of the boot picture (CADR-0108): the host's clock, because the device's own clock
/// is 0 at every start. Fixed in tests.
fn boot_pick() -> u8 {
    #[cfg(test)]
    let ms: u64 = 0;
    #[cfg(all(not(test), target_arch = "wasm32"))]
    let ms = js_sys::Date::now() as u64;
    #[cfg(all(not(test), not(target_arch = "wasm32")))]
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    (ms % 251) as u8
}

/// The Clojure Calculator (CLC1-T8) with the feature `clojure-calc`; else the Rust one.
fn calculator() -> Option<calc_core::shell::AppFactory> {
    cfg!(feature = "clojure-calc").then_some(calc_device::calc_app::make as _)
}

impl CalcSimApp {
    pub fn new() -> Self {
        Self::build(false, true)
    }

    /// The simulator as the embed (design §2): the device face only, an empty store that is never
    /// read from or written to the browser, and the host's queue. `keys`: draw the keypad and
    /// wheel unless the host says otherwise (`?keys=0` passes false).
    pub fn new_embed(keys: bool) -> Self {
        let mut app = Self::build(true, keys);
        app.embed_sound_defaults();
        app.set_sound(false);
        app.start_wheel_hints(WheelHints::Auto);
        app
    }

    fn build(embed: bool, keys: bool) -> Self {
        let _s = Scope::enter(); // construction of the device, Editor, Env and Shell (§18.3)
        // wasm: start from the snapshot left in `localStorage` (if any); native: empty store. The
        // embed starts from an empty store always (design §2 "Storage").
        let store = if embed {
            MemoryServices::default()
        } else {
            MemoryServices {
                saved: persist::load(),
                prefs: persist::load_prefs(),
                store: persist::load_store(),
                ..MemoryServices::default()
            }
        };
        // A new device starts on the frame the code draws (the screen is per thread, SCR1-T6).
        crate::builtin_apps::set_screen(crate::builtin_apps::SCREEN);
        let mut dev = SimDevice::with_calculator(store, calculator());
        // The baked built-in Clojure apps (CADR-0066 Decision 6), in menu order.
        for (id, make) in crate::builtin_apps::BUILTINS {
            dev.register_app(make)
                .unwrap_or_else(|e| panic!("{id}: a valid, unique id ({e:?})"));
        }
        dev.set_device_info(DeviceInfo {
            model: "Pocket (sim)".into(),
            firmware_version: env!("CARGO_PKG_VERSION").into(),
            build_hash: env!("CALC_SIM_GIT_HASH").into(),
            installed_apps: crate::builtin_apps::BUILTINS.len() as u32,
            flash_used: Some(48 * 1024),
            flash_free: Some(2 * 1024 * 1024 - 48 * 1024),
            power: Some("USB (sim)".into()),
            ..DeviceInfo::default()
        });
        let persisted_saves = dev.save_count();
        let snapshot_len = dev.saved_bytes().map_or(0, |b| b.len());
        let persisted_prefs = dev.prefs();
        let persisted_store = dev.services().0.borrow().store.clone();
        // Battery: the browser's last level / plug state, else unplugged at 80 %. Set before the
        // first tick so the shell's baseline poll sees it (no animation for a state already true).
        // An embed is always full and unplugged (CADR-0104 decision 3): the icon stays hidden.
        let battery = if embed {
            Battery::new(100, false)
        } else {
            power::persist::load().unwrap_or_default()
        };
        dev.set_power(Some(battery.state()));
        // Cold boot: page load / app start (§16.3).
        calc_core::clojure_app::set_sound(true);
        dev.set_mute_hint(!embed);
        dev.set_boot_art(boot_pick());
        dev.cold_boot();
        Self {
            dev: std::mem::ManuallyDrop::new(dev),
            embed: crate::embed::EmbedState::default(),
            embed_mode: embed,
            reader_installed: false,
            book_title: None,
            book_note: None,
            book_inbox: Rc::default(),
            embed_keys: keys,
            embed_view: EmbedView::Auto,
            wheel_hints: WheelHints::Show,
            wheel_turns: 0,
            wheel_turned_at: f64::NEG_INFINITY,
            wheel_hint_alpha: 1.0,
            wheel_hint_at: None,
            embed_cramped: false,
            embed_unfitted: false,
            embed_fitted: false,
            screen_touch: ScreenTouch::default(),
            embed_inbox: Rc::default(),
            embed_out: Vec::new(),
            battery,
            persisted_battery: battery,
            audio: {
                let mut a = crate::audio::Audio::default();
                a.set_muted(embed);
                a
            },
            rim_ignore: false,
            c_ignore: false,
            screen_rect: None,
            persisted_prefs,
            persisted_store,
            last_gesture: None,
            clock_at: None,
            boot_wait: if embed { EMBED_FADE_SECS } else { 0.0 },
            last_activity: 0.0,
            clock_frac_ms: 0.0,
            persisted_saves,
            snapshot_len,
            c_mouse_down: false,
            c_kb_down: false,
            held_key: None,
            kb_held: Vec::new(),
            fb: FrameBuffer::for_panel(&PanelProfile::default()),
            panel: PanelProfile::default(),
            logical_screen: false,
            fstn_response: false,
            blur_on: true,
            response: Response::default(),
            fading: false,
            show_panel: true,
            flashes: Vec::new(),
            wheels: Default::default(),
            wheel_clip: WHEEL_CLIP,
            theme: crate::theme::default_theme(),
            visuals_for: None,
            body_rect: None,
            dots_tex: None,
            dots_rect: None,
            dots_shown: (0, Vec::new()),
            scroll_acc: 0.0,
            last_scroll: f64::NEG_INFINITY,
            scroll_side: Side::Right,
            down: Vec::new(),
            last_text_only: None,
            inject_text: String::new(),
            typing: false,
        }
    }

    /// The device, for reads. Callers that call into it must hold a `calc_core::mem::Scope` (or
    /// use `mem::scoped`) so calc-core's allocations count (§18.3).
    pub fn device(&self) -> &SimDevice {
        &self.dev
    }

    /// The simulated power cycle (R§16): the editor is rebuilt from the saved snapshot.
    pub fn power_cycle(&mut self) {
        // A running script cannot outlive its device: stop it (`error stopped`, `lesson-done`
        // with `stopped: true`) before the editor is rebuilt (embed design §3).
        self.embed_stop_script();
        self.embed_end_demo(true);
        self.embed_live_up();
        self.embed.live_wheel = [None; 2]; // the new device's switches are open
        // A host's text size stays, unless the person has chosen another in Preferences since.
        let size = self.embed.text_size.filter(|s| *s == self.dev.text_size());
        let _s = Scope::enter();
        self.dev.power_cycle();
        // The Power cycle button is a cold power-on: the boot animation plays (§16.3). The
        // battery lives in the app and the store, so level and plug survive.
        self.dev.set_boot_art(boot_pick());
        self.dev.cold_boot();
        self.embed.text_size = size;
        if let Some(size) = size {
            self.dev.set_text_size(size); // after the boot, which loads the saved one
        }
        self.flashes.clear();
        self.down.clear();
        self.c_mouse_down = false;
        self.c_kb_down = false;
        for w in &mut self.wheels {
            w.mouse_down = false;
            w.kb_key = None;
        }
    }

    /// Show the Calculator at a host's text size (`config {textSize}`): live, not stored.
    pub fn set_embed_text_size(&mut self, size: calc_core::view::TextSize) {
        self.embed.text_size = Some(size);
        self.dev.set_text_size(size);
        self.redraw();
    }

    /// True in embed mode (`index.html?embed=1`).
    pub fn embed_mode(&self) -> bool {
        self.embed_mode
    }

    /// The queue the wasm glue puts host messages in; `frame_ui` drains it first in the frame.
    pub fn embed_inbox(&self) -> EmbedInbox {
        self.embed_inbox.clone()
    }

    /// Whether the keypad and wheel are drawn: the host's last `config.keypad`, else the page's
    /// `?keys=` (design §2).
    pub fn embed_keys_visible(&self) -> bool {
        self.embed_keys_wanted() && !self.embed_screen_view()
    }

    /// The host wants the drawn keypad (`?keys=`, `config.keypad`), whatever the frame's size.
    fn embed_keys_wanted(&self) -> bool {
        !self.embed_mode || self.embed_keypad().unwrap_or(self.embed_keys)
    }

    /// The screen stands alone because of the view (`?view=screen`, or a cramped frame), not because
    /// the host draws its own keys: taps and swipes on it are the wheel.
    pub fn embed_screen_view(&self) -> bool {
        self.embed_mode
            && self.embed_keys_wanted()
            && match self.embed_view {
                EmbedView::Face => false,
                EmbedView::Screen => true,
                EmbedView::Auto => self.embed_cramped,
            }
    }

    /// `?view=` (design §2 "View").
    pub fn set_embed_view(&mut self, view: EmbedView) {
        self.embed_view = view;
    }

    pub fn wheel_hints(&self) -> WheelHints {
        self.wheel_hints
    }

    pub fn set_wheel_hints(&mut self, hints: WheelHints) {
        self.wheel_hints = hints;
        self.redraw();
    }

    /// The embed's first frame has no arrows (a host's picture of it has none); they fade in.
    pub fn start_wheel_hints(&mut self, hints: WheelHints) {
        self.wheel_hints = hints;
        self.wheel_hint_alpha = 0.0;
    }

    /// A new person (`reset`): the wheel is not learned.
    pub(crate) fn forget_wheel_turns(&mut self) {
        self.wheel_turns = 0;
        self.wheel_turned_at = f64::NEG_INFINITY;
    }

    /// A person turned the wheel one detent. True when that is the turn that learns it.
    fn note_wheel_turn(&mut self, now: f64) -> bool {
        let same = now - self.wheel_turned_at < WHEEL_TURN_GAP;
        self.wheel_turned_at = now;
        if same || self.wheel_turns >= WHEEL_LEARNED_TURNS || !self.wheel_active() {
            return false;
        }
        self.wheel_turns += 1;
        self.wheel_turns == WHEEL_LEARNED_TURNS && self.wheel_hints == WheelHints::Auto
    }

    /// One step of the arrows' fade; returns how much of them shows now.
    fn step_wheel_hints(&mut self, ctx: &egui::Context, now: f64) -> f32 {
        let target = match self.wheel_hints {
            WheelHints::Show => 1.0,
            WheelHints::Hide => 0.0,
            WheelHints::Auto => f32::from(self.wheel_turns < WHEEL_LEARNED_TURNS),
        };
        let dt = self
            .wheel_hint_at
            .map_or(0.0, |t| (now - t).clamp(0.0, 0.1));
        let left = target - self.wheel_hint_alpha;
        if left == 0.0 {
            self.wheel_hint_at = None;
        } else {
            let step = (dt / WHEEL_HINT_FADE) as f32;
            self.wheel_hint_alpha += left.clamp(-step, step);
            self.wheel_hint_at = Some(now);
            ctx.request_repaint();
        }
        self.wheel_hint_alpha
    }

    /// The face `ready.face` reports: the full device in `auto`, whatever the frame's size now, so
    /// a host that sizes its frame to it never locks a cramped frame in.
    pub(crate) fn embed_face(&self) -> Vec2 {
        face_size(self.embed_keys_wanted() && self.embed_view != EmbedView::Screen)
    }

    /// Whether the frame is too small for the keys, from the points-to-CSS-pixels scale the whole
    /// face would get. Two thresholds, so a frame being resized does not flicker.
    fn note_cramped(&mut self, scale: f32) {
        let limit = if self.embed_cramped {
            CRAMPED_SCALE + 0.03
        } else {
            CRAMPED_SCALE
        };
        self.embed_cramped = scale < limit;
    }

    /// Everything the frames produced since the last call, in order (design §4): the glue posts
    /// each message to `hostOrigin`.
    pub fn take_embed_out(&mut self) -> Vec<SimMsg> {
        std::mem::take(&mut self.embed_out)
    }

    /// Add output to the queue, which keeps at most [`EMBED_OUT_MAX`] messages. Past that a
    /// `frame` that is not the newest goes first, then the oldest `event`s (they are counts), then a `screen` that is not the newest; an
    /// `ack`, an `error`, a `ready` and the newest `screen` are never dropped (design §4).
    pub fn embed_push_out(&mut self, msgs: Vec<SimMsg>) {
        self.embed_out.extend(msgs);
        while self.embed_out.len() > EMBED_OUT_MAX {
            let is_screen = |m: &SimMsg| matches!(m, SimMsg::Screen { .. });
            let is_frame = |m: &SimMsg| matches!(m, SimMsg::Frame { .. });
            let newest_frame = self.embed_out.iter().rposition(is_frame);
            let newest = self.embed_out.iter().rposition(is_screen);
            let victim = self
                .embed_out
                .iter()
                .position(is_frame)
                .filter(|i| Some(*i) != newest_frame)
                .or_else(|| {
                    self.embed_out
                        .iter()
                        .position(|m| matches!(m, SimMsg::Event(_)))
                })
                .or_else(|| {
                    self.embed_out
                        .iter()
                        .position(is_screen)
                        .filter(|i| Some(*i) != newest)
                });
            match victim {
                Some(i) => {
                    self.embed_out.remove(i);
                }
                None => break,
            }
        }
    }

    /// Apply what the glue queued, at the start of a frame: `embed_apply`'s immediate replies go
    /// out first in this frame's output, before the ordered output of `embed_poll` (design §4,
    /// exception 1).
    fn embed_drain_inbox(&mut self, now: f64) {
        loop {
            // The borrow ends before the item is applied: the listener may queue during a frame.
            let item = self.embed_inbox.borrow_mut().pop_front();
            let Some(item) = item else { break };
            let out = match item {
                EmbedIn::Attach => {
                    self.embed_attach();
                    Vec::new()
                }
                EmbedIn::TakeReady => {
                    self.embed_attach();
                    vec![self.embed_take_ready()]
                }
                EmbedIn::Msg(env) => self.embed_apply(env, now),
                EmbedIn::Refuse(r) => vec![SimMsg::from(r)],
            };
            self.embed_push_out(out);
        }
    }

    /// Files dropped on the window or the page: a converted book's `book.idx` and `book.pNNN` open
    /// in Reader (`load_book`). A dropped folder counts on the desktop. Not in the embed.
    fn take_dropped_books(&mut self, ctx: &egui::Context) {
        if self.embed_mode {
            return;
        }
        // Read on the web in the background (a browser reads a file asynchronously); picked up here.
        #[allow(unused_mut)]
        let mut files: Vec<(String, Vec<u8>)> = std::mem::take(&mut *self.book_inbox.borrow_mut());
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        #[cfg(target_arch = "wasm32")]
        if !dropped.is_empty() {
            let inbox = self.book_inbox.clone();
            let ctx = ctx.clone();
            wasm_bindgen_futures::spawn_local(async move {
                // The whole drop reaches the inbox at once, so no frame sees half a book.
                let mut batch = Vec::new();
                for f in dropped {
                    let name = f.path().to_string_lossy().into_owned();
                    let base = name.rsplit(['/', '\\']).next().unwrap_or(&name);
                    // Only a book's own files are read (a stray huge file is never loaded). One the
                    // browser cannot read is left out; the load then names what is missing.
                    if crate::book::book_file(base)
                        && let Ok(b) = f.bytes_async().await
                    {
                        batch.push((name, b));
                    }
                }
                inbox.borrow_mut().extend(batch);
                ctx.request_repaint();
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        for f in dropped {
            let path = f.path().to_path_buf();
            if path.is_dir() {
                if let Some(p) = path.to_str() {
                    files.extend(crate::book::read_dir(p).unwrap_or_default());
                }
            } else if path.file_name().and_then(|n| n.to_str()).is_some_and(crate::book::book_file)
                && std::fs::metadata(&path).is_ok_and(|m| m.len() <= 16 * 1024)
                && let Ok(b) = f.bytes()
            {
                files.push((path.to_string_lossy().into_owned(), b));
            }
        }
        if files.is_empty() {
            return;
        }
        if let Err(why) = self.load_book(files) {
            self.book_note = Some(format!("Not a book: {why}"));
        }
    }

    /// A wheel's switch is held by the mouse or the keyboard (the UI keeps repainting).
    pub fn wheel_held(&self) -> bool {
        Side::ALL.into_iter().any(|side| self.wheel_held_on(side))
    }

    pub(crate) fn wheel_held_on(&self, side: Side) -> bool {
        let w = &self.wheels[side.index()];
        w.mouse_down || w.kb_key.is_some() || self.embed.wheel_held_on(side)
    }

    /// The wheel switch goes down / up (mouse or Tab), through the pins and the recognizer. The
    /// switch is the OR of the two sources (callers update their own flag first): it opens only
    /// when both are up, and closes only on the first source to press.
    pub(crate) fn wheel_edge(&mut self, side: Side, down: bool, now: f64) {
        if down {
            self.flash(Flash::Rim(side), now); // host data: outside the scope
            mem::scoped(|| {
                if !self.dev.encoder_pins_on(side).sw_low() {
                    self.dev.wheel_down_on(side);
                }
            });
        } else if !self.wheel_held_on(side) {
            mem::scoped(|| self.dev.wheel_up_on(side));
        }
    }

    /// A wheel key of the PC keyboard comes up. True when it held a wheel's switch.
    fn wheel_key_up(&mut self, key: egui::Key, now: f64) -> bool {
        let mut held = false;
        for side in Side::ALL {
            if self.wheels[side.index()].kb_key == Some(key) {
                self.wheels[side.index()].kb_key = None;
                self.wheel_edge(side, false, now);
                held = true;
            }
        }
        held
    }

    /// The window lost focus (the sources are cleared): a switch that is still closed opens, unless a
    /// script holds it.
    fn release_wheels(&mut self, now: f64) {
        for side in Side::ALL {
            if mem::scoped(|| self.dev.encoder_pins_on(side).sw_low()) {
                self.wheel_edge(side, false, now);
            }
        }
    }

    /// Release the wheel keys and Esc (C) held from the keyboard when their key goes up or
    /// the window loses focus. Runs even while the debug inject box has the keyboard.
    fn release_held(&mut self, events: &[Event], now: f64) {
        for ev in events {
            let (wheel_up, esc_up, lost) = match ev {
                Event::Key {
                    key,
                    pressed: false,
                    ..
                } if wheel_key(*key, false).is_some() => (Some(*key), false, false),
                Event::Key {
                    key: egui::Key::Escape,
                    pressed: false,
                    ..
                } => (None, true, false),
                Event::WindowFocused(false) => (None, true, true),
                _ => continue,
            };
            if lost {
                for w in &mut self.wheels {
                    w.mouse_down = false;
                    w.kb_key = None;
                }
                self.rim_ignore = true;
                self.release_c_mouse_on_focus_loss();
            }
            if let Some(key) = wheel_up {
                self.wheel_key_up(key, now);
            }
            if lost {
                self.release_wheels(now);
            }
            if esc_up && self.c_kb_down {
                self.c_kb_down = false;
                self.c_up();
            }
            if lost {
                self.down.clear();
            }
        }
    }

    /// Note the gestures the shell was given since the last frame, for the side panel.
    fn note_gestures(&mut self) {
        // The device calls are scoped; the `format!` that keeps the text for the panel is host data.
        let (t, log) = mem::scoped(|| (self.dev.now_ms(), self.dev.take_gesture_log()));
        for g in log {
            if !matches!(
                g,
                Gesture::HoldCharge(_) | Gesture::PressStart | Gesture::PressEnd
            ) {
                self.last_gesture = Some((format!("{g:?}"), t));
            }
        }
    }

    /// The C keycap goes down (mouse or Esc) and stays down until `c_up`: the editor sees the
    /// press now and the release later, so a short press acts at release and a 2 s hold is OFF.
    fn c_down(&mut self, now: f64) {
        self.embed_user_input(); // a person's C hold stops a running script (embed design §3)
        self.flash(Flash::Key(Key::C), now);
        mem::scoped(|| self.dev.key_down(Key::C));
    }

    fn c_up(&mut self) {
        mem::scoped(|| self.dev.key_up());
    }

    /// True while a C press is being held (the UI keeps repainting so the hold can fire).
    pub fn c_held(&self) -> bool {
        self.c_mouse_down || self.c_kb_down || self.held_key.is_some()
    }

    /// Keep the cold boot in front of the person (CADR-0109): while it plays, a slow frame (the page
    /// still loading, a frame out of sight) moves the device clock by at most `BOOT_STEP_SECS`, so
    /// the picture is not skipped; and an embed's boot waits on its first frame until the face is
    /// drawn and the host has faded it in. A script that waits for the clock is never held up.
    fn pace_boot(&mut self, now: f64) {
        let Some(prev) = self.clock_at else {
            return;
        };
        if self.embed_next_due().is_some() || !mem::scoped(|| self.dev.shell().booting()) {
            self.boot_wait = 0.0;
            return;
        }
        let dt = (now - prev).max(0.0);
        if self.boot_wait > 0.0 {
            if !self.embed_unfitted {
                self.boot_wait -= dt.min(BOOT_STEP_SECS);
            }
            self.clock_at = Some(now);
        } else if dt > BOOT_STEP_SECS {
            self.clock_at = Some(now - BOOT_STEP_SECS);
        }
    }

    /// Drive the device clock from real time `now` (egui seconds): advances the simulated clock
    /// by the elapsed time and ticks the editor (auto-off, input cue). The first call only
    /// records the time. Returns the milliseconds advanced.
    pub fn sync_clock(&mut self, now: f64) -> u64 {
        let Some(prev) = self.clock_at.replace(now) else {
            return 0;
        };
        // A clock that steps backwards, or a stall of minutes, must not run the device wild.
        let dt_ms = ((now - prev) * 1000.0).clamp(0.0, 60_000.0) + self.clock_frac_ms;
        let whole = dt_ms.floor();
        self.clock_frac_ms = dt_ms - whole;
        // An embed script's inputs are due at device times. The clock stops at each one and the
        // input is applied there, so a slow frame (a busy page, a stalled tab) never applies a
        // switch release and the next press at the same millisecond, where the debouncer would
        // lose an edge (EMB1 open cases review; `open_about_gives_the_same_messages_at_any_frame_rate`).
        let mut left = whole as u64;
        // A frame shorter than 1 ms still lets the device see it (the recognizer poll, the
        // deferred gestures, the shell tick), as before the clock learned to stop at script steps.
        if left == 0 {
            self.advance_clock(0);
        }
        loop {
            let cur = mem::scoped(|| self.dev.now_ms());
            if self.embed_next_due().is_some_and(|at| at <= cur) {
                self.embed_run_script(now);
            }
            // A step of a lesson's `show` ran: this frame must draw it. The rest of a long frame
            // is dropped, as a stalled tab's is, so the text then stands for its whole time. Else
            // a frame that came seconds late (a busy runner, a stalled tab) ran the whole show
            // inside this loop and drew only the real result (issue 1091).
            if std::mem::take(&mut self.embed.show_changed) {
                self.clock_frac_ms = 0.0;
                break;
            }
            if left == 0 {
                break;
            }
            let chunk = match self.embed_next_due() {
                Some(at) if at > cur => (at - cur).min(left),
                _ => left,
            };
            // The device's own loop ticks far more often than a frame, and an app gets at most
            // one `[:frame]` a tick, so one tick for a whole browser frame made a 20 fps game run
            // at the browser's frame rate: 15 fps (75% speed) when frames came every 67 ms. The
            // last CATCH_UP_MS of the step goes in ticks at most TICK_MS apart, as on the device;
            // anything older (a stalled tab) goes in one step, so a long stall replays nothing.
            let chunk = if left > CATCH_UP_MS {
                chunk.min(left - CATCH_UP_MS)
            } else {
                chunk.min(TICK_MS)
            };
            self.advance_clock(chunk);
            left -= chunk;
        }
        whole as u64
    }

    /// Move the device clock `ms` forward: the battery first, then the device (its recognizer
    /// time-outs, the batched turn, the shell tick).
    fn advance_clock(&mut self, ms: u64) {
        let _s = Scope::enter();
        // The battery moves with the device clock; the shell polls it in `advance_ms`' tick.
        let off = self.dev.view().off;
        if !self.embed_mode {
            self.battery.tick(ms, off);
        }
        self.dev.set_power(Some(self.battery.state()));
        self.dev.advance_ms(ms);
    }

    /// The simulated battery.
    pub fn battery(&self) -> &Battery {
        &self.battery
    }

    /// Plug in / unplug (side panel button, F7).
    pub fn toggle_plugged(&mut self) {
        if self.embed_mode {
            return; // always full and unplugged (CADR-0104)
        }
        self.battery.toggle_plugged();
        mem::scoped(|| self.dev.set_power(Some(self.battery.state())));
    }

    /// Set the battery level, 0..=100 % (side panel slider).
    pub fn set_battery_level(&mut self, level: u8) {
        if self.embed_mode {
            return; // always full and unplugged (CADR-0104)
        }
        self.battery.set_level(level);
        mem::scoped(|| self.dev.set_power(Some(self.battery.state())));
    }

    /// Fast charge on / off (side panel, F8): +1 % / 100 ms while charging instead of / 6 s.
    pub fn set_fast_charge(&mut self, on: bool) {
        self.battery.set_fast(on);
    }

    /// Side-panel battery controls. Own function: the wheel lane edits the face drawing.
    fn draw_power(&mut self, ui: &mut egui::Ui) {
        ui.label("Battery (Services::power, F7 plug, F8 fast charge)");
        ui.horizontal(|ui| {
            let label = if self.battery.plugged() {
                "Unplug"
            } else {
                "Plug in"
            };
            if ui.button(label).clicked() {
                self.toggle_plugged();
            }
            let mut fast = self.battery.fast();
            if ui.checkbox(&mut fast, "Fast charge").changed() {
                self.set_fast_charge(fast);
            }
        });
        let mut level = self.battery.level();
        if ui
            .add(egui::Slider::new(&mut level, 0..=100).suffix(" %"))
            .changed()
        {
            self.set_battery_level(level);
        }
        let s = self.battery.state();
        let mode = if s.is_full() {
            "full"
        } else if s.charging {
            "charging"
        } else if s.plugged {
            "plugged"
        } else {
            "battery"
        };
        ui.monospace(format!("{} %  {mode}", s.level_pct));
    }

    /// Write the snapshot to the browser store when a save happened since the last frame
    /// (wasm only; does nothing elsewhere).
    fn persist(&mut self) {
        // Only `save_count()` is a calc-core read worth a scope. The copies for the browser store
        // (`saved_bytes`, `prefs`, the hex string, the JS string, the battery bytes) are host data
        // for the store: they are made outside any scope and never count (S-106).
        let n = mem::scoped(|| self.dev.save_count());
        if n != self.persisted_saves {
            self.persisted_saves = n;
            if let Some(b) = self.dev.saved_bytes() {
                self.snapshot_len = b.len();
                persist::save(&b);
            }
        }
        let prefs = self.dev.prefs();
        if prefs != self.persisted_prefs {
            persist::save_prefs(&prefs);
            self.persisted_prefs = prefs;
        }
        let svc = self.dev.services();
        let mut store = svc.0.borrow_mut();
        if store.store != self.persisted_store {
            persist::save_store(&store.store);
            self.persisted_store = store.store.clone();
        }
        drop(store);
        // Compare what is stored (level, plug), not the charge accumulator: write only on a real
        // change.
        if self.battery.encode() != self.persisted_battery.encode() {
            power::persist::save(&self.battery);
            self.persisted_battery = self.battery;
        }
    }

    pub fn framebuffer(&self) -> &FrameBuffer {
        &self.fb
    }

    fn flash(&mut self, f: Flash, now: f64) {
        self.flashes
            .retain(|(g, t)| *g != f && now - t < FLASH_SECS);
        self.flashes.push((f, now));
    }

    fn flashing(&self, f: Flash, now: f64) -> bool {
        self.flashes
            .iter()
            .any(|(g, t)| *g == f && now - t < FLASH_SECS)
    }

    /// The single entry for every keypad/wheel action, whether from the mouse or the PC keyboard.
    /// Keys go through the fake matrix and scanner; the wheel through the fake encoder pins.
    /// Returns the keys the scanner reported (empty for wheel events and for keys not on the pad).
    /// A wheel input is the right wheel's: `deliver_on` names one.
    pub fn deliver(&mut self, input: PcInput, now: f64) -> Vec<Key> {
        self.deliver_on(input, Side::Right, now)
    }

    /// `deliver`, with the wheel that `input` is for (keys have none).
    pub fn deliver_on(&mut self, input: PcInput, side: Side, now: f64) -> Vec<Key> {
        // A person's input (the embed's scripts use `deliver_input`): it stops a running script and
        // counts for `first-key` (embed design §3, §5). `WheelUp` is only the release of a press
        // that was counted when it went down.
        if input != PcInput::WheelUp {
            self.embed_user_input();
        }
        if matches!(
            input,
            PcInput::Encoder(EncoderEvent::Cw | EncoderEvent::Ccw)
        ) && self.note_wheel_turn(now)
        {
            self.embed.note_wheel_learned();
        }
        if input == PcInput::Key(Key::Eq) {
            self.embed.note_eq(); // for the embed's `eval` event
        }
        self.deliver_input(input, side, now)
    }

    /// `deliver` without the embed hook: the path the embed's own scripted input takes, so it
    /// is not mistaken for a person's.
    pub(crate) fn deliver_input(&mut self, input: PcInput, side: Side, now: f64) -> Vec<Key> {
        // The flash bookkeeping is host data (outside the scope); each device call is scoped.
        match input {
            PcInput::Key(k) => {
                self.flash(Flash::Key(k), now);
                mem::scoped(|| self.dev.tap_key(k).unwrap_or_default())
            }
            PcInput::Encoder(ev) => {
                self.flash(Flash::Wheel(side), now);
                match ev {
                    // Detents batch until the frame ends (`end_frame` in `frame_ui`).
                    EncoderEvent::Cw => {
                        mem::scoped(|| self.dev.wheel_detent_on(side, EncoderEvent::Cw));
                        self.wheels[side.index()].phase -= 6.0;
                    }
                    EncoderEvent::Ccw => {
                        mem::scoped(|| self.dev.wheel_detent_on(side, EncoderEvent::Ccw));
                        self.wheels[side.index()].phase += 6.0;
                    }
                    EncoderEvent::Press => mem::scoped(|| self.dev.press_encoder()),
                }
                Vec::new()
            }
            PcInput::WheelDown => {
                self.wheel_edge(side, true, now);
                Vec::new()
            }
            PcInput::WheelUp => {
                self.wheel_edge(side, false, now);
                Vec::new()
            }
        }
    }

    /// Mouse-wheel scroll over the screen or the drawn wheel. `dy` is egui's scroll delta
    /// (positive = wheel up); scrolling up is `Turn(+1)`, toward the top. Returns detents
    /// delivered.
    pub fn scroll_wheel(&mut self, unit: egui::MouseWheelUnit, dy: f32, now: f64) -> usize {
        self.scroll_wheel_on(Side::Right, unit, dy, now)
    }

    fn scroll_wheel_on(
        &mut self,
        side: Side,
        unit: egui::MouseWheelUnit,
        dy: f32,
        now: f64,
    ) -> usize {
        // A pause drops any partial notch left over from an earlier scroll; so does the other wheel.
        if now - self.last_scroll > SCROLL_IDLE_SECS || side != self.scroll_side {
            self.scroll_acc = 0.0;
        }
        self.scroll_side = side;
        self.last_scroll = now;
        let evs = match unit {
            egui::MouseWheelUnit::Point => {
                detents(&mut self.scroll_acc, dy, SCROLL_POINTS_PER_DETENT)
            }
            // Browsers disagree on lines per notch (Firefox reports 3): each event adds at most
            // one detent's worth, so 3.0 is one detent and ten times 0.1 line is one too.
            egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                detents(&mut self.scroll_acc, dy.clamp(-1.0, 1.0), 1.0)
            }
        };
        for ev in &evs {
            self.deliver_on(PcInput::Encoder(*ev), side, now);
        }
        evs.len()
    }

    /// Vertical right-button drag on the thumbwheel: `total_px` is the pointer's travel since the
    /// press (positive = down = `Turn(-1)`; dragging up is `Turn(+1)`), so the egui drag
    /// threshold counts. Delivers the detents not yet delivered in this drag.
    pub fn drag_to(&mut self, total_px: f32, now: f64) -> usize {
        self.drag_to_on(Side::Right, total_px, now)
    }

    fn drag_to_on(&mut self, side: Side, total_px: f32, now: f64) -> usize {
        let target = (total_px / DRAG_PX_PER_DETENT).trunc() as i32;
        let diff = target - self.wheels[side.index()].drag_done;
        self.wheels[side.index()].drag_done = target;
        let ev = if diff > 0 {
            EncoderEvent::Ccw
        } else {
            EncoderEvent::Cw
        };
        for _ in 0..diff.unsigned_abs() {
            self.deliver_on(PcInput::Encoder(ev), side, now);
        }
        diff.unsigned_abs() as usize
    }

    /// The drag ended: the next one counts from zero.
    pub fn end_drag(&mut self) {
        for side in Side::ALL {
            self.end_drag_on(side);
        }
    }

    fn end_drag_on(&mut self, side: Side) {
        self.wheels[side.index()].drag_done = 0;
    }

    /// Debug inject box: text characters that are on the keypad (digits `. ( ) + - * /`, space)
    /// go through the matrix (`tap_key`); everything else (letters, `=`, `[`...) uses
    /// `SimDevice::inject`, so `a` stays a letter and `=` never evaluates. Returns (tapped,
    /// injected).
    pub fn inject_str(&mut self, s: &str, now: f64) -> (usize, usize) {
        let (mut tapped, mut injected) = (0, 0);
        for c in s.chars() {
            match pad_char(c) {
                Some(k) => {
                    self.deliver(PcInput::Key(k), now);
                    tapped += 1;
                }
                None => {
                    self.embed_user_input();
                    mem::scoped(|| self.dev.inject(c));
                    injected += 1;
                }
            }
        }
        (tapped, injected)
    }

    /// Turn egui events into key taps / wheel events. Returns how many inputs were delivered.
    pub fn handle_events(&mut self, events: &[Event], now: f64) -> usize {
        let mut n = 0;
        // Hardware has no key auto-repeat (§7.1), so OS repeats must be dropped. egui's own
        // `repeat` flag is NOT trusted (it is derived from a keys-down set that held modifiers
        // and out-of-order releases corrupt, e.g. `+` = Shift+`=`). Instead:
        //  * we track the physical keys down from press/release events (identity = physical key
        //    when egui reports one, else the logical key). Modifiers are not keys here at all.
        //    A press of a key already down is an OS repeat. Entries expire after DOWN_EXPIRY_SECS
        //    and clear on focus loss, so a missed release cannot stick for long.
        //  * a Text is dropped when its frame holds such a repeat press.
        //  * a Text with no key press in its frame (numpad `*` has no egui Key) is dropped when
        //    the same char arrived the same way less than TEXT_ONLY_REPEAT_SECS ago; each drop
        //    refreshes that time so a held key's whole repeat chain is dropped. Cost: a numpad
        //    `*` tapped twice within 0.4 s loses its second tap, and a repeat that starts after
        //    the OS delay (>0.4 s) lets one extra char through.
        // Arrow keys may repeat on purpose: holding one turns the wheel.
        self.down.retain(|(_, t)| now - t < DOWN_EXPIRY_SECS);
        // An app other than the Calculator is in front: keypad keys on the PC keyboard are held
        // as the mouse holds them (CADR-0077). Leaving the app lets go of them.
        let hold_mode = mem::scoped(|| {
            let sh = self.dev.shell();
            sh.current_id() != calc_core::app::AppId::CALCULATOR && !sh.menu_open()
        });
        if !hold_mode && !self.kb_held.is_empty() {
            self.kb_held.clear();
            if self.held_key.is_none() {
                mem::scoped(|| self.dev.key_up());
            }
        }
        // The chars of keys held this frame: their Text events are not taps too.
        let mut held_chars: Vec<char> = Vec::new();
        let mut key_repeat = vec![false; events.len()];
        let (mut any_repeat, mut any_press) = (false, false);
        for (i, ev) in events.iter().enumerate() {
            match ev {
                // Modifier keys (and their auto-repeat) are ignored entirely.
                Event::Key {
                    key, physical_key, ..
                } if is_modifier(*key) || physical_key.is_some_and(is_modifier) => {}
                Event::Key {
                    key,
                    physical_key,
                    pressed,
                    ..
                } => {
                    let id = physical_key.unwrap_or(*key);
                    if *pressed {
                        any_press = true;
                        let rep = self.down.iter().any(|(k, _)| *k == id);
                        self.down.retain(|(k, _)| *k != id);
                        self.down.push((id, now));
                        key_repeat[i] = rep;
                        any_repeat |= rep && !is_arrow(*key);
                    } else {
                        self.down.retain(|(k, _)| *k != id && *k != *key);
                    }
                }
                Event::WindowFocused(false) => {
                    self.down.clear();
                    if self.c_kb_down {
                        self.c_kb_down = false;
                        self.c_up();
                    }
                    // Both rim sources release; the mouse button is ignored until it is up.
                    for w in &mut self.wheels {
                        w.mouse_down = false;
                        w.kb_key = None;
                    }
                    self.rim_ignore = true;
                    // The same for a C keycap held by the mouse.
                    self.release_c_mouse_on_focus_loss();
                    // And keys the keyboard holds: their releases go to the other window.
                    if !self.kb_held.is_empty() {
                        self.kb_held.clear();
                        if self.held_key.is_none() {
                            mem::scoped(|| self.dev.key_up());
                        }
                    }
                    self.release_wheels(now);
                }
                _ => {}
            }
        }
        if any_press {
            // A real key press breaks any text-only repeat chain (`*` `1` `*` is three taps).
            self.last_text_only = None;
        }
        for (i, ev) in events.iter().enumerate() {
            let mut side = Side::Right; // an arrow's wheel
            let inputs: Vec<PcInput> = match ev {
                Event::Text(_) if any_repeat => continue,
                Event::Text(s) => {
                    let mut out = Vec::new();
                    for c in s.chars() {
                        if let Some(j) = held_chars.iter().position(|h| *h == c) {
                            held_chars.remove(j);
                            continue;
                        }
                        if !any_press {
                            let dup = matches!(self.last_text_only,
                                Some((lc, lt)) if lc == c && now - lt < TEXT_ONLY_REPEAT_SECS);
                            self.last_text_only = Some((c, now));
                            if dup {
                                continue;
                            }
                        }
                        out.extend(pc_char(c).map(PcInput::Key));
                    }
                    out
                }
                Event::Paste(s) => s.chars().filter_map(pad_char).map(PcInput::Key).collect(),
                Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } if hold_mode
                    && self.held_key.is_none()
                    && hold_key(*key, *modifiers).is_some() =>
                {
                    if let Some((k, ch)) = hold_key(*key, *modifiers) {
                        held_chars.extend(ch);
                        if !key_repeat[i] {
                            self.kb_press(physical_key.unwrap_or(*key), k, now);
                            n += 1;
                        }
                    }
                    continue;
                }
                Event::Key {
                    key,
                    physical_key,
                    pressed: false,
                    ..
                } if self
                    .kb_held
                    .iter()
                    .any(|(id, _)| *id == physical_key.unwrap_or(*key)) =>
                {
                    self.kb_release(physical_key.unwrap_or(*key));
                    n += 1;
                    continue;
                }
                // Esc = C, Shift+Esc = AC. Esc is held down on the device so that holding it for
                // 2 s turns the calculator off (the release acts if the press was short).
                // Tab is the right wheel's switch and Shift+Tab the left's: down on the press, up on the
                // release. `]` and `[` are the same switches. Not Tab in embed mode: there Tab and
                // Shift+Tab move focus out of the frame (WCAG 2.1.2, no keyboard trap; design §2), so the
                // sim ignores them and `keys.js` lets the browser act.
                Event::Key {
                    key: egui::Key::Tab,
                    ..
                } if self.embed_mode => continue,
                Event::Key {
                    key,
                    pressed: false,
                    ..
                } if wheel_key(*key, false).is_some() => {
                    n += usize::from(self.wheel_key_up(*key, now));
                    continue;
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.command && wheel_key(*key, false).is_some() => {
                    let side = wheel_key(*key, modifiers.shift).unwrap_or(Side::Right);
                    if key_repeat[i]
                        || self.wheels.iter().any(|w| w.kb_key == Some(*key))
                        || self.wheels[side.index()].kb_key.is_some()
                    {
                        continue;
                    }
                    self.wheels[side.index()].kb_key = Some(*key);
                    self.embed_user_input(); // a person's wheel press
                    self.wheel_edge(side, true, now);
                    n += 1;
                    continue;
                }
                Event::Key {
                    key: egui::Key::Escape,
                    pressed: false,
                    ..
                } => {
                    if self.c_kb_down {
                        self.c_kb_down = false;
                        self.c_up();
                    }
                    continue;
                }
                Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.command => {
                    if key_repeat[i] || self.c_kb_down {
                        continue;
                    }
                    if modifiers.shift {
                        vec![PcInput::Key(Key::Shift), PcInput::Key(Key::C)]
                    } else {
                        self.c_kb_down = true;
                        self.c_down(now);
                        n += 1;
                        continue;
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.command => {
                    if key_repeat[i] && !is_arrow(*key) {
                        continue;
                    }
                    // Shift with an arrow is the left wheel.
                    if modifiers.shift && is_arrow(*key) {
                        side = Side::Left;
                    }
                    pc_key(*key).into_iter().collect()
                }
                _ => continue,
            };
            for input in inputs {
                self.deliver_on(input, side, now);
                n += 1;
            }
        }
        n
    }

    /// True while the clock alone can still change the device: it is on, and the auto-off time the
    /// player chose (Preferences, CADR-0066 Decision 3) has not passed since the last input.
    pub fn time_pending(&self, now: f64) -> bool {
        let (off, auto_off_ms) =
            mem::scoped(|| (self.dev.view().off, self.dev.shell().auto_off_ms()));
        !off && now - self.last_activity < auto_off_ms as f64 / 1000.0 + AUTO_OFF_MARGIN_SECS
    }

    /// A keypad key goes down on the PC keyboard while an app is in front: hold it in the matrix.
    /// The matrix holds one key, so a newer key takes over (the app gets the older one's release).
    fn kb_press(&mut self, id: egui::Key, key: Key, now: f64) {
        if self.kb_held.iter().any(|(i, _)| *i == id) {
            return;
        }
        self.kb_held.push((id, key));
        self.embed_user_input(); // a person's press stops a running script (embed design §3)
        self.flash(Flash::Key(key), now);
        mem::scoped(|| self.dev.key_down(key));
    }

    /// A keypad key held by the PC keyboard comes up. If it is the one the matrix holds, let go;
    /// then the newest key still down is pressed again, so holding one key and tapping another
    /// leaves the first one held.
    fn kb_release(&mut self, id: egui::Key) {
        let Some(j) = self.kb_held.iter().position(|(i, _)| *i == id) else {
            return;
        };
        let was_newest = j + 1 == self.kb_held.len();
        self.kb_held.remove(j);
        if was_newest {
            mem::scoped(|| self.dev.key_up());
            if let Some(&(_, k)) = self.kb_held.last() {
                mem::scoped(|| self.dev.key_down(k));
            }
        }
    }

    /// Re-render the device view into the framebuffer.
    pub fn redraw(&mut self) {
        let _s = Scope::enter();
        let status = self.dev.shell().status();
        // The panel's capabilities choose the calculator layout (CADR-0048).
        let caps = self.panel.caps();
        let mut view = self.dev.shell_view();
        // A lesson's `show` step: the Calculator's newest result reads its text, drawn by the
        // device's own renderer. Pixels only; the value and `ans` are the real ones.
        let mut history = Vec::new();
        if let Some(text) = &self.embed.show
            && let ShellView::App {
                view: AppView::Calculator(v),
                ..
            } = &mut view
            && let Shown::Result(_) = v.shown
            && let Some((last, before)) = v.history.split_last()
        {
            history.extend_from_slice(before);
            history.push(Entry {
                input: last.input.clone(),
                output: Ok(text.clone()),
                approx: false,
            });
            v.shown = Shown::Result(&history[history.len() - 1]);
            v.history = &history;
            v.result_text = Some(text);
            v.approx = false;
        }
        let _ = render_shell_status_caps(&view, &status, caps, &mut self.fb);
    }

    /// The simulated panel.
    pub fn panel(&self) -> &PanelProfile {
        &self.panel
    }

    /// Draw the panel's own logical screen (the Sharp's 200 x 120, its window opened to the whole
    /// active area), or the frame the code draws (128 x 64 until SCR1-T9). Apps launched from now on
    /// get that screen; one made for 128 x 64 is boxed in the middle (CADR-0194 decision 6). Set it
    /// before the first app launches (the page's `?screen=panel`): a running app keeps its screen.
    pub fn set_logical_screen(&mut self, on: bool) {
        self.logical_screen = on;
        let panel = self.panel;
        self.panel = PanelProfile {
            res: (0, 0),
            ..panel
        }; // set_panel redraws even when equal
        self.set_panel(
            PANELS
                .into_iter()
                .find(|p| p.id == panel.id)
                .unwrap_or_default(),
        );
    }

    /// True when the panel draws its own logical screen ([`Self::set_logical_screen`]).
    pub fn logical_screen(&self) -> bool {
        self.logical_screen
    }

    /// How far the calc panel's window moved and grew on its logical screen, mm (dx, dy, dw, dh), from
    /// the window the shell cut for the frame; `None` when the shell's window is the one shown.
    fn opened_window_mm(&self) -> Option<(f32, f32, f32, f32)> {
        let shell = PanelProfile::default();
        (self.logical_screen && self.panel.id == shell.id).then(|| {
            let p = &self.panel;
            (
                p.window_pos_mm.0 - shell.window_pos_mm.0,
                p.window_pos_mm.1 - shell.window_pos_mm.1,
                p.window_mm.0 - shell.window_mm.0,
                p.window_mm.1 - shell.window_mm.1,
            )
        })
    }

    /// Switch the simulated panel. The framebuffer takes the panel's resolution and is redrawn.
    pub fn set_panel(&mut self, panel: PanelProfile) {
        let panel = if self.logical_screen {
            panel.at_logical()
        } else {
            panel
        };
        if self.panel == panel {
            return;
        }
        crate::builtin_apps::set_screen((panel.res.0 as i32, panel.res.1 as i32));
        // The case-study unit's FSTN shows its lag by default; every other panel does not (CADR-0210).
        if panel.id != self.panel.id {
            self.fstn_response = panel.case_study;
        }
        self.panel = panel;
        self.fb = FrameBuffer::for_panel(&panel);
        self.response.reset();
        self.fading = false;
        self.redraw();
    }

    /// Turn the FSTN response option on or off (CADR-0046 rule 5). It has effect only on a panel
    /// with a datasheet response time.
    pub fn set_fstn_response(&mut self, on: bool) {
        self.fstn_response = on;
        self.response.reset();
        self.fading = false;
    }

    /// The darkness (0.0 clear … 1.0 dark) the panel shows at pixel (x, y): the framebuffer bit,
    /// or the lagged level while the FSTN response option is on.
    ///
    /// On a panel with a blur (the case-study FSTN, CADR-0210) each dot also takes `blur` of the
    /// difference to its four neighbours' mean, so edges look soft. Only what is shown: the
    /// framebuffer, share pictures and tests of pixels stay 1 bit.
    pub fn shown_darkness(&self, x: u32, y: u32) -> f32 {
        let d = self.lagged_darkness(x, y);
        let b = self.blur();
        if b <= 0.0 {
            return d;
        }
        let (w, h) = self.fb.size_px();
        let at = |x: i64, y: i64| {
            if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
                0.0
            } else {
                self.lagged_darkness(x as u32, y as u32)
            }
        };
        let (xi, yi) = (x as i64, y as i64);
        let mean = (at(xi - 1, yi) + at(xi + 1, yi) + at(xi, yi - 1) + at(xi, yi + 1)) / 4.0;
        (d + (mean - d) * b).clamp(0.0, 1.0)
    }

    /// The blur in force: the panel's, while the blur option is on (CADR-0210).
    pub fn blur(&self) -> f32 {
        if self.blur_on { self.panel.blur } else { 0.0 }
    }

    /// Turn the case-study panel's blur on or off (CADR-0210). On by default.
    pub fn set_blur(&mut self, on: bool) {
        self.blur_on = on;
    }

    /// True while the panel's response lag is drawn.
    pub fn fstn_response(&self) -> bool {
        self.fstn_response
    }

    /// Pick the panel a page or command line names (`?panel=`, `--panel`, CADR-0210). False when
    /// no panel has that id.
    pub fn set_panel_param(&mut self, id: &str) -> bool {
        match crate::panel::by_param(id) {
            Some(p) => {
                self.set_panel(p);
                true
            }
            None => false,
        }
    }

    /// The framebuffer bit, or the lagged level while the FSTN response option is on.
    fn lagged_darkness(&self, x: u32, y: u32) -> f32 {
        let lit = if self.fb.lit(x, y) { 1.0 } else { 0.0 };
        if !self.response_on() {
            return lit;
        }
        let (w, _) = self.fb.size_px();
        self.response.level((y * w + x) as usize).unwrap_or(lit)
    }

    fn response_on(&self) -> bool {
        self.fstn_response && self.response_times().is_some()
    }

    /// The response times of the panel on show.
    pub fn response_times(&self) -> Option<(f32, f32)> {
        self.panel.response_ms
    }

    /// Advance the panel's response to time `now` (seconds) against the current framebuffer.
    pub fn step_response(&mut self, now: f64) {
        let Some(times) = self.response_times().filter(|_| self.fstn_response) else {
            self.fading = false;
            return;
        };
        let (w, h) = self.fb.size_px();
        let fb = &self.fb;
        self.fading = self.response.step(
            (w * h) as usize,
            |i| fb.lit(i as u32 % w, i as u32 / w),
            now,
            times,
        );
    }

    /// The last gesture the shell was given that is worth showing (not the press / charge
    /// signals), and the device time it arrived.
    pub fn last_gesture(&self) -> Option<&(String, u64)> {
        self.last_gesture.as_ref()
    }

    /// Draw the face. `keys`: also the keypad and the wheel (the embed draws the screen alone
    /// when the host draws its own keys).
    fn draw_face(&mut self, ui: &mut egui::Ui, now: f64, keys: bool) {
        let total = face_size(keys);
        let (area, _) = ui.allocate_exact_size(total, Sense::hover());
        let painter = ui.painter().clone();
        let th = self.theme;

        // The device body (face v2, the maintainer, 2026-11-22: an approachable plastic toy): a case
        // in `--device` with rounded top corners and a bottom edge that arcs down a little (the
        // Game Boy Color's), on a drop in `--device-shadow`. No lanyard hole. It sits in the
        // middle of the frame, with the wheel's room on both sides. `body_rect` is the case
        // without its arc. Only with the keys: a host that draws its own keys gets the screen.
        let body = if keys {
            let body = Rect::from_min_size(
                egui::pos2(area.min.x + WHEEL_SIDE, area.min.y),
                face::body_size(),
            );
            let (r_body, arc) = (face::body_r().max(th.r_device), face::body_arc());
            let shape = body_outline(body, r_body, arc);
            let shadow: Vec<egui::Pos2> = shape
                .iter()
                .map(|p| *p + Vec2::new(0.0, BODY_DROP))
                .collect();
            painter.add(egui::Shape::convex_polygon(
                shadow,
                rgb(th.device_shadow),
                Stroke::NONE,
            ));
            // The side edges a shade darker, so they recede and the front reads narrower.
            let edge = mix_rgb(th.device, th.device_shadow, 0.55);
            painter.add(egui::Shape::convex_polygon(shape, rgb(edge), Stroke::NONE));
            let front = body_outline(
                body.shrink2(Vec2::new(BODY_SIDE, 0.0)),
                r_body - BODY_SIDE,
                arc,
            );
            painter.add(egui::Shape::convex_polygon(
                front,
                rgb(th.device),
                Stroke::NONE,
            ));
            self.body_rect = Some(body);
            Some(body)
        } else {
            self.body_rect = None;
            None
        };

        // The panel (CADR-0046): the case bezel (the site's `.bezel`: `--bezel`, the theme's
        // small radius; the panel outline is not drawn), the viewing window in the panel's gray,
        // centred, and the dots at the panel's pitch and dot size, placed where the active area
        // sits in the window. Unlit dots are the background: a reflective FSTN shows no grid and
        // no glow. The panel's own colours stay (CADR-0046); only the frame takes the theme.
        // With the case, the screen is the shell's: its bezel and the calc panel's own viewing
        // window, at the case's scale (the maintainer, 2026-11-27, decision card: the real window size).
        // The lone screen (a host draws the keys) fills its area less the bezel margin.
        // On its own logical screen the calc's panel shows its whole active area (SCR1-T6): the
        // shell's window and bezel grow by what the panel's window grew, as SCR1-T9 grows the shell's.
        let opened = self.opened_window_mm();
        let grow = |r: Rect| match opened {
            Some((dx, dy, dw, dh)) => {
                let s = face::scale();
                Rect::from_min_max(
                    r.min + Vec2::new(dx, dy) * s,
                    r.max + Vec2::new(dx + dw, dy + dh) * s,
                )
            }
            None => r,
        };
        let screen = match body {
            Some(b) => grow(face::bezel(b)),
            None => Rect::from_min_size(area.min, Vec2::new(FACE_W, screen_h())),
        };
        self.screen_rect = Some(screen);
        let ppp = ui.ctx().pixels_per_point();
        let snap = |v: f32| (v * ppp).round() / ppp;
        let window = match body {
            Some(b) => grow(face::window(b)),
            None => screen.shrink(MARGIN),
        };
        let window = Rect::from_min_max(
            egui::pos2(snap(window.min.x), snap(window.min.y)),
            egui::pos2(snap(window.max.x), snap(window.max.y)),
        );
        // The bezel (the site's `.bezel`): a narrow frame round the panel's window (MARGIN, face
        // v2), with soft rounded corners, on the device body. The screen area is sized for the
        // largest panel, so the keys do not move on a panel switch. With no body (a host draws
        // the keys), the whole screen area is the bezel.
        let (bg, ink) = (self.panel.background, self.panel.ink);
        // The glass always takes the same part of the face, at any zoom and on any display, so no
        // picture of the device (the site's stills, loading screen, lockups) can differ from it (the
        // the maintainer, 2026-11-24). It is the largest of the grid's shape that fits the window, with
        // GLASS_PAD of glass round the grid (2026-11-22, decision card A: "screens read edge to
        // edge"). The dots are a whole number of physical pixels, square, when that fills at least
        // WHOLE_FILLS of it, centred; else they fill it, with edges as sharp as one pixel allows.
        let (fw, fh) = self.fb.size_px();
        let fit = (((window.width() - 2.0 * GLASS_PAD) * ppp) / fw as f32)
            .min(((window.height() - 2.0 * GLASS_PAD) * ppp) / fh as f32);
        let grid = Vec2::new(fw as f32, fh as f32);
        let pad = ((GLASS_PAD * ppp).round() / ppp).max(1.0 / ppp);
        let dot_px = dot_px_for(fit);
        let whole = dot_px.fract() == 0.0;
        let dot = dot_px / ppp;
        let at = window.center() - grid * dot / 2.0;
        let (ox, oy) = if whole {
            (snap(at.x), snap(at.y))
        } else {
            (at.x, at.y)
        };
        // (A whole dot can be a hair over the room: the glass covers it too.)
        let glass =
            Rect::from_center_size(window.center(), grid * fit.max(dot_px) / ppp).expand(pad);
        let glass = Rect::from_min_max(
            egui::pos2(snap(glass.min.x), snap(glass.min.y)),
            egui::pos2(snap(glass.max.x), snap(glass.max.y)),
        );
        // The bezel hugs the glass (face v2): the same narrow black all round, whatever the
        // rounding of the dots left over; the device's plastic takes the rest. With no body (a
        // host draws the keys), the whole screen area is the bezel.
        let bezel_r = th.r_sm.max(MARGIN + 2.0);
        let bezel = if keys {
            screen
        } else if self.embed_screen_view() {
            glass.expand(MARGIN)
        } else {
            screen
        };
        // On the case the bezel is the shell's label, with its corner radius, and the whole window
        // shows the panel's glass, as on the device; the dots sit in its middle.
        let (bezel_r, glass) = match body {
            Some(_) => (face::BEZEL_R * face::scale(), glass.union(window)),
            None => (bezel_r, glass),
        };
        painter.rect_filled(bezel, bezel_r, rgb(th.bezel));
        // Soft corners on the glass too: the bezel's rounding, less its width.
        painter.rect_filled(glass, (bezel_r - MARGIN).max(pad), rgb(bg));
        // One image of the whole panel. Whole dots: nearest-neighbour, every dot the same square.
        // Else each dot is drawn as UPSCALE texels and scaled down smoothly: every dot the same
        // size, with an edge of at most one physical pixel. (One rect per lit dot did not show at all
        // in the browser at some zooms.)
        let mut rgba = Vec::with_capacity((fw * fh * 4) as usize);
        for y in 0..fh {
            for x in 0..fw {
                let t = self.shown_darkness(x, y);
                let [r, g, b] = if t > 0.0 { panel::mix(bg, ink, t) } else { bg };
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        let k = if whole {
            1
        } else {
            dot_px.ceil().max(1.0) as usize
        };
        // The same picture is not built and uploaded again (a soft one is k * k times larger).
        if self.dots_tex.is_none() || self.dots_shown.0 != k || self.dots_shown.1 != rgba {
            let size = [fw as usize, fh as usize];
            let img = if k == 1 {
                egui::ColorImage::from_rgba_unmultiplied(size, &rgba)
            } else {
                let mut big = Vec::with_capacity(rgba.len() * k * k);
                for row in rgba.chunks_exact(size[0] * 4) {
                    let at = big.len();
                    for p in row.chunks_exact(4) {
                        for _ in 0..k {
                            big.extend_from_slice(p);
                        }
                    }
                    let end = big.len();
                    for _ in 1..k {
                        big.extend_from_within(at..end);
                    }
                }
                egui::ColorImage::from_rgba_unmultiplied([size[0] * k, size[1] * k], &big)
            };
            let opts = if whole {
                egui::TextureOptions::NEAREST
            } else {
                egui::TextureOptions::LINEAR
            };
            match &mut self.dots_tex {
                Some(t) => t.set(img, opts),
                None => self.dots_tex = Some(ui.ctx().load_texture("panel-dots", img, opts)),
            }
            self.dots_shown = (k, rgba);
        }
        let dots = Rect::from_min_size(
            egui::pos2(ox, oy),
            Vec2::new(dot * fw as f32, dot * fh as f32),
        );
        self.dots_rect = Some((dots, dot_px));
        if let Some(t) = &self.dots_tex {
            painter.image(
                t.id(),
                dots,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        if !keys {
            // No drawn keys: nothing can hold the pointer on one, so let go of what it held.
            let touch = self.embed_screen_view();
            for w in &mut self.wheels {
                w.rect = None;
                w.button = None;
                w.rim_rect = None;
                // A disc drag in progress ends too, so the next drag starts fresh.
                w.disc_angle = None;
                w.disc_turned = 0.0;
                w.disc_resume = false;
            }
            self.release_held_key(ui, false);
            if self.c_mouse_down {
                self.c_mouse_down = false;
                self.c_up();
            }
            if touch {
                self.touch_screen(ui, screen, now);
                return;
            }
            self.end_drag();
            self.screen_touch = ScreenTouch::default();
            for side in Side::ALL {
                if self.wheels[side.index()].mouse_down {
                    self.wheels[side.index()].mouse_down = false;
                    self.wheel_edge(side, false, now);
                }
            }
            return;
        }
        // The keys are drawn: a touch on the lone screen, if one was on, is over.
        self.screen_touch = ScreenTouch::default();
        // Keys: function row (6, smaller), then the 5x4 block, where the shell has them.
        let body = body.expect("the keys are drawn on the case");
        let mut clicked = None;
        // An app other than the Calculator is in front: keys are pressed and held (CADR-0077).
        self.release_held_key(ui, false);
        let hold_mode = mem::scoped(|| {
            let sh = self.dev.shell();
            sh.current_id() != calc_core::app::AppId::CALCULATOR && !sh.menu_open()
        });
        let lit_keys = mem::scoped(|| match self.dev.shell().front_keys() {
            (keys, true) => keys,
            _ => None,
        });
        for face in key_faces() {
            let (r, c) = face.pos;
            // The shell's key cap. The site's key holds its gold shift legend inside, above the
            // label; the hit area is the whole cap.
            let rect = face::key(body, r as usize, c as usize);
            let resp = ui.interact(rect, egui::Id::NULL.with(("key", r, c)), Sense::click());
            let down = self.flashing(Flash::Key(face.key), now)
                || resp.is_pointer_button_down_on()
                || (face.key == Key::C && self.c_mouse_down)
                || self.held_key == Some(face.key);
            // The site's `.key`: a rounded cap in its kind's colour on a 3 pt ledge of
            // `--device-shadow`; pressed, it travels 2 pt down onto a 1 pt ledge of `--shadow` and
            // takes `--key-down` (`=` takes `--link`). The hit area does not move.
            let kind = key_kind(face.key);
            let (fill, ink) = key_colours(th, kind, down);
            let fill = if resp.hovered() && !down {
                mix_rgb(fill, th.text, 0.08)
            } else {
                fill
            };
            // The keys the app in front says it uses are lit, the rest dim; C and SHIFT always work
            // (CADR-0114 decision 4).
            let listed = lit_keys
                .as_ref()
                .map(|d| d.has_key(face.key) || matches!(face.key, Key::C | Key::Shift));
            let dim = |c| match listed {
                Some(false) => mix_rgb(c, th.device, 0.65),
                _ => c,
            };
            // Gold does not read on the bright `=`.
            let gold = if kind == KeyKind::Eq { ink } else { th.gold };
            let (fill, ink, gold) = match listed {
                Some(true) if !down => (mix_rgb(fill, th.text, 0.14), ink, gold),
                _ => (dim(fill), dim(ink), dim(gold)),
            };
            let (cap, ledge, ledge_col) = if down {
                (rect.translate(Vec2::new(0.0, 2.0)), 1.0, th.shadow)
            } else {
                (rect, 3.0, th.device_shadow)
            };
            painter.rect_filled(
                cap.translate(Vec2::new(0.0, ledge)),
                th.r_sm,
                rgb(ledge_col),
            );
            painter.rect_filled(cap, th.r_sm, rgb(fill));
            if kind == KeyKind::Shift && self.shift_on() {
                // `.k-shift[aria-pressed="true"]`: a 2 pt ring in `--gold`.
                painter.rect_stroke(
                    cap,
                    th.r_sm,
                    Stroke::new(2.0, rgb(th.gold)),
                    StrokeKind::Inside,
                );
            }
            // The label, a little below the centre (the legend is above it).
            let size = if r == 0 { 16.0 } else { 20.0 };
            painter.text(
                egui::pos2(cap.center().x, cap.center().y + 4.0),
                Align2::CENTER_CENTER,
                face.primary,
                FontId::proportional(size),
                rgb(ink),
            );
            if face.key == Key::Digit(0) {
                // SHIFT 0 mutes (ASK-0104): a speaker in place of the word.
                let at = egui::pos2(cap.center().x, cap.min.y + 9.5);
                paint_speaker(&painter, at, 10.0, rgb(gold));
            } else if let Some(s) = face.shifted {
                // `.shl`: the gold shift legend inside the key, above the label.
                painter.text(
                    egui::pos2(cap.center().x, cap.min.y + 3.0),
                    Align2::CENTER_TOP,
                    s,
                    FontId::proportional(11.0),
                    rgb(gold),
                );
            }
            if face.key == Key::C {
                // Small hint inside the keycap, at its foot: C held for 2 s is OFF (rev 6).
                painter.text(
                    egui::pos2(cap.center().x, cap.max.y - 2.0),
                    Align2::CENTER_BOTTOM,
                    "hold 2 s: OFF",
                    FontId::proportional(8.0),
                    rgb(th.device_sub),
                );
                // C is pressed and released separately: a short press acts at release, a hold
                // turns the device off.
                self.c_key_mouse(ui, rect, now);
            } else if hold_mode {
                // An app in front gets the press and, later, the release (CADR-0077).
                self.key_mouse_hold(ui, rect, face.key, now);
            } else if resp.clicked() {
                clicked = Some(face.key);
            }
        }
        mem::scoped(|| drop(lit_keys));
        if let Some(k) = clicked {
            self.deliver(PcInput::Key(k), now);
        }

        // The thumbwheels, face-on at the case's two side edges, the same size and at the same height
        // (WHL1; CADR-0106). Their centres are level with the display's centre (the maintainer,
        // 2026-11-22: the wheel scrolls the menu and the history shown there).
        // The plastic between the case edge and the bezel holds the menu button.
        let band = screen.min.x - body.min.x;
        for (side, edge_x) in [(Side::Left, body.min.x), (Side::Right, body.max.x)] {
            self.draw_face_wheel(ui, &painter, side, edge_x, face::wheel_y(body), band, now);
        }
    }

    /// The screen alone takes the wheel's inputs by touch (or mouse): a tap clicks, a swipe turns, a
    /// hold presses (a long press opens the menu). The keyboard works as ever.
    fn touch_screen(&mut self, ui: &egui::Ui, screen: Rect, now: f64) {
        let zoom = ui.ctx().zoom_factor();
        let resp = ui.interact(
            screen,
            egui::Id::NULL.with("screen-touch"),
            Sense::click_and_drag(),
        );
        let (origin, cur, down) = ui.input(|i| {
            (
                i.pointer.press_origin(),
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
            )
        });
        // A press that lost its window (`release_held` let the switch go) counts again only once
        // the button came up, as on the face's button.
        if self.rim_ignore {
            self.screen_touch = ScreenTouch::default();
            self.end_drag();
            if down {
                return;
            }
            self.rim_ignore = false;
        }
        // The half of the screen that is touched picks the wheel (CADR-0106); it keeps it until the
        // press and its click are over.
        if self.screen_touch.since.is_none()
            && (down || resp.clicked()) // `clicked`: a press and its release in one frame
            && let Some(p) = origin.or(cur)
            && screen.contains(p)
        {
            let next = side_of(p.x, screen);
            if next != self.screen_touch.side && self.screen_touch.click_until.take().is_some() {
                self.release_screen(now); // the other half's click ends first
            }
            self.screen_touch.side = next;
        }
        let side = self.screen_touch.side;
        // egui drops a long touch from the widget (it may become a secondary click), so once a press
        // is on the screen it lasts until the button comes up.
        if down && (self.screen_touch.since.is_some() || resp.is_pointer_button_down_on()) {
            let dy = match (origin, cur) {
                (Some(o), Some(p)) => (p.y - o.y) * zoom,
                _ => 0.0,
            };
            // A new press within the last tap's click: that click ends first.
            if self.screen_touch.click_until.take().is_some() {
                self.release_screen(now);
            }
            let since = *self.screen_touch.since.get_or_insert(now);
            if !self.screen_touch.swiped && !self.wheels[side.index()].mouse_down {
                if dy.abs() > SCREEN_SWIPE_PX {
                    self.screen_touch.swiped = true;
                } else if now - since >= SCREEN_HOLD_SECS {
                    self.press_screen(now);
                }
            }
            if self.screen_touch.swiped {
                let past = dy - SCREEN_SWIPE_PX * dy.signum();
                self.drag_to_on(side, past / SCREEN_PX_PER_DETENT * DRAG_PX_PER_DETENT, now);
            }
            // The hold needs a frame at its time.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(FRAME_MS));
            return;
        }
        self.end_drag();
        // `clicked`: a press and its release in one frame, on a slow one.
        let tapped = self.screen_touch.since.take().is_some() || resp.clicked();
        if tapped {
            if !self.screen_touch.swiped && !self.wheels[side.index()].mouse_down {
                self.press_screen(now); // a tap: the switch closes now and opens below
                self.screen_touch.click_until = Some(now + SCREEN_CLICK_SECS);
            }
            self.screen_touch.swiped = false;
        }
        if self.wheels[side.index()].mouse_down
            && self.screen_touch.click_until.is_none_or(|t| now >= t)
        {
            self.screen_touch.click_until = None;
            self.release_screen(now);
        }
    }

    /// The lone screen's press, if one is on, ends.
    fn release_screen(&mut self, now: f64) {
        let side = self.screen_touch.side;
        if self.wheels[side.index()].mouse_down {
            self.wheels[side.index()].mouse_down = false;
            self.wheel_edge(side, false, now);
        }
    }

    /// The lone screen presses the wheel's switch: a person's input (it stops a script).
    fn press_screen(&mut self, now: f64) {
        let side = self.screen_touch.side;
        self.embed_user_input();
        self.wheels[side.index()].mouse_down = true;
        self.wheel_edge(side, true, now);
    }

    /// The thumbwheel seen face-on, as the maintainer asked (WHL1; `docs/ledgers/fleet.md` §3,
    /// 2026-11-21): a disc whose left part hides behind the face's right edge (a clipped circle;
    /// the share hidden is `wheel_clip`), with notches on its rim that turn with it; the wheel's
    /// press button in its centre (the same latch as before: hold = long press); and two curved
    /// arrows on a wider concentric circle that are gray until turning does something
    /// ([`Self::wheel_active`]). Drag around the disc to turn it (one detent per 24°, the real
    /// wheel's 15 detents a turn); the mouse wheel over it turns it too.
    fn draw_face_wheel(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        side: Side,
        edge_x: f32,
        cy: f32,
        band: f32,
        now: f64,
    ) {
        let clip = self.wheel_clip.clamp(0.0, WHEEL_CLIP_MAX);
        let (gap, head) = (ARROW_GAP, ARROW_HEAD);
        let r = WHEEL_R;
        // Outward from the case: the left wheel is the right one's mirror.
        let s = if side == Side::Left { -1.0 } else { 1.0 };
        let c = egui::pos2(edge_x + s * r * (1.0 - 2.0 * clip), cy);
        let ra = r + gap;
        // What shows of the disc: outside the edge only.
        let shown = Rect::from_two_pos(
            egui::pos2(edge_x, c.y - r),
            egui::pos2(c.x + s * r, c.y + r),
        );
        let disc = painter.with_clip_rect(shown.expand2(Vec2::new(0.0, 2.0)));

        // Turning: drag around the centre. The angle is summed frame by frame, so a drag of more
        // than half a turn keeps counting; a press on the centre button is not a turn.
        // The button's radius never reaches past the margin into the keys (above a half clip the
        // centre is inside the case, and the button is drawn partly over the case).
        // The press button (face v2, the maintainer: a third of the wheel shows, a big menu icon, no
        // circle): it sits in the middle of what shows of the disc, level with its centre, so
        // the disc's own centre can stay inside the case. It takes presses in a circle of at
        // least MIN_TOUCH_CSS_PX across on the page, but never left of the case edge.
        // Face v2 (the maintainer, 2026-11-22: the menu button competed with the wheel for touch): the
        // button is a white menu icon on the case, in the plastic right of the screen, level with
        // the wheel's axis; the wheel only turns. It takes presses in a circle of at least
        // MIN_TOUCH_CSS_PX across, between the screen's bezel and the case edge.
        let bc = egui::pos2(edge_x - s * band / 2.0, c.y);
        let btn_d = band * 0.7;
        let hit_r = (btn_d / 2.0).max(MIN_TOUCH_CSS_PX / 2.0 / ui.ctx().zoom_factor());
        let (hit_min_x, hit_max_x) = match side {
            Side::Left => (edge_x, edge_x + band),
            Side::Right => (edge_x - band, edge_x),
        };
        let on_hit =
            move |p: egui::Pos2| p.distance(bc) <= hit_r && p.x >= hit_min_x && p.x <= hit_max_x;
        // The wheel is easy to grab (the maintainer, 2026-11-22: "a tall and slightly wider
        // rectangle so that you can aim above it then swipe down, or below and swipe up"): an
        // invisible strip right of the case edge, a little wider than what shows of the disc and
        // WHEEL_GRAB_H tall, takes drags. Only a drag turns it: a vertical move of more than
        // WHEEL_DRAG_DEAD points, measured from the press, turns the wheel as dragging its rim
        // would (one detent per DEG_PER_DETENT of rim at radius R). A tap does nothing here. The
        // strip never reaches left of the case edge, so the menu button and the keys stay theirs.
        let strip = Rect::from_two_pos(
            egui::pos2(edge_x, cy - WHEEL_GRAB_H / 2.0),
            egui::pos2(c.x + s * (r + WHEEL_GRAB_EXTRA_W), cy + WHEEL_GRAB_H / 2.0),
        );
        self.wheels[side.index()].rect = Some(strip);
        self.wheels[side.index()].button = Some((bc, btn_d / 2.0));
        let id = egui::Id::NULL.with(("wheel", side));
        let resp = ui.interact(strip, id, Sense::drag());
        let (origin, cur) = ui.input(|i| (i.pointer.press_origin(), i.pointer.latest_pos()));
        let on_button = origin.is_some_and(on_hit);
        if (resp.dragged_by(egui::PointerButton::Primary)
            || resp.dragged_by(egui::PointerButton::Secondary))
            && !on_button
        {
            if let (Some(o), Some(p)) = (origin, cur) {
                let dy = p.y - o.y;
                // Past the dead band the turn counts from the press, so nothing jumps at the start.
                let past = if dy.abs() <= WHEEL_DRAG_DEAD {
                    0.0
                } else {
                    dy - WHEEL_DRAG_DEAD * dy.signum()
                };
                self.wheels[side.index()].disc_angle = Some(0.0); // a drag is on: the drawn disc follows it
                self.wheels[side.index()].disc_turned = (past / WHEEL_DRAG_R).to_degrees();
                // Down on the right side is clockwise: Turn(-1), as `drag_to`.
                let px =
                    self.wheels[side.index()].disc_turned * DRAG_PX_PER_DETENT / DEG_PER_DETENT;
                self.drag_to_on(side, px, now);
            }
        } else {
            self.wheels[side.index()].disc_angle = None;
            self.wheels[side.index()].disc_turned = 0.0;
            self.wheels[side.index()].disc_resume = false;
            self.end_drag_on(side);
        }

        // The disc: the stock part's black with 18 ridges (the maintainer, 2026-11-25, WS-CL-16), which
        // clicks 15 times a turn. It follows a drag as it goes, and eases to each detent of the
        // mouse wheel or a key. On a dark page a light edge keeps it visible.
        let th = self.theme;
        let flash = self.flashing(Flash::Wheel(side), now);
        let black = rgb(WHEEL_BLACK);
        let fill = if flash {
            mix_rgb_c(black, rgb(th.key_down), 0.5)
        } else {
            black
        };
        let edge = th.is_dark().then(|| mix_rgb_c(black, rgb(th.text), 0.4));
        let live = if self.wheels[side.index()].disc_angle.is_some() {
            self.wheels[side.index()].disc_turned
                - self.wheels[side.index()].drag_done as f32 * DEG_PER_DETENT
        } else {
            0.0
        };
        let target = self.wheels[side.index()].phase / 6.0 * DEG_PER_DETENT + live;
        let step = target - self.wheels[side.index()].disc_shown;
        if step.abs() > 0.2 {
            self.wheels[side.index()].disc_shown += step * 0.35;
            ui.ctx().request_repaint();
        } else {
            self.wheels[side.index()].disc_shown = target;
        }
        let turn = self.wheels[side.index()].disc_shown.to_radians();
        let ridge_r = r * 0.165;
        let shape = |grow: f32, col: Color32| {
            disc.circle_filled(c, r - ridge_r * 0.55 + grow, col);
            for i in 0..WHEEL_RIDGES {
                let a = turn + i as f32 * std::f32::consts::TAU / WHEEL_RIDGES as f32;
                let d = r - ridge_r;
                let p = egui::pos2(c.x + s * d * a.cos(), c.y + d * a.sin());
                disc.circle_filled(p, ridge_r + grow, col);
            }
        };
        if let Some(edge) = edge {
            shape(0.0, edge);
            shape(-1.5, fill);
        } else {
            shape(0.0, fill);
        }

        // The arrows: two thick arcs on the wider circle, up (top) and down (bottom), a head at
        // the outer end and a round end at the other. Lit in `--gold` (the shift legends'
        // colour), else `--text-faint`.
        let hints = self.step_wheel_hints(ui.ctx(), now);
        let colour = rgb(if self.wheel_active() {
            th.gold
        } else {
            th.text_faint
        })
        .gamma_multiply(hints);
        for (from, to) in [(-18.0f32, -62.0f32), (18.0, 62.0)] {
            let pts: Vec<egui::Pos2> = (0..=16)
                .map(|k| {
                    let a = (from + (to - from) * k as f32 / 16.0).to_radians();
                    egui::pos2(c.x + s * ra * a.cos(), c.y + ra * a.sin())
                })
                .collect();
            painter.circle_filled(pts[0], ARROW_W / 2.0, colour); // the round end
            painter.add(egui::Shape::line(pts, Stroke::new(ARROW_W, colour)));
            // The head at the far end, along the arc's direction.
            let a = to.to_radians();
            let dir = if to < from { -1.0 } else { 1.0 };
            let tip_dir = Vec2::new(-s * a.sin(), a.cos()) * dir;
            let normal = Vec2::new(s * a.cos(), a.sin());
            let end = egui::pos2(c.x + s * ra * a.cos(), c.y + ra * a.sin());
            painter.add(egui::Shape::convex_polygon(
                vec![
                    end + tip_dir * head,
                    end + normal * (head * 0.62),
                    end - normal * (head * 0.62),
                ],
                colour,
                Stroke::NONE,
            ));
        }

        // The press button in the centre, drawn whole on top of the disc: the wheel's click.
        self.rim_button(
            ui,
            painter,
            side,
            bc,
            btn_d,
            (hit_r, hit_min_x, hit_max_x),
            true,
            now,
        );
    }

    /// Whether turning the wheel does something now, so the wheel's arrows show in full colour
    /// (WHL1, the maintainer's rule): in the Calculator, when the menu is open or the history has
    /// an entry to scroll to; in every other app (the cartridges, Preferences, About), always.
    pub fn wheel_active(&self) -> bool {
        mem::scoped(|| {
            let sh = self.dev.shell();
            // The constant, not `.0`: CADR-0066 replaces the field and keeps the constants.
            sh.current_id() != calc_core::app::AppId::CALCULATOR
                || sh.menu_open()
                || !self.dev.view().history.is_empty()
        })
    }

    /// Whether the mouse wheel at `p` turns the thumbwheel: over the screen, over the drawn
    /// wheel, or over the face-on wheel's round centre button.
    fn scroll_turns_at(&self, p: egui::Pos2) -> bool {
        let on_wheel = self.wheels.iter().any(|w| {
            w.button.is_some_and(|(c, rad)| p.distance(c) <= rad)
                || w.rect.is_some_and(|r| r.contains(p))
        });
        on_wheel || self.screen_rect.is_some_and(|r| r.contains(p))
    }

    /// The wheel that the pointer at `p` scrolls: the one on its half of the face (CADR-0106).
    fn scroll_side_at(&self, p: egui::Pos2) -> Side {
        match self.screen_rect {
            Some(s) => side_of(p.x, s),
            _ => Side::Right,
        }
    }

    /// Whether SHIFT is latched (its key shows the site's pressed ring).
    fn shift_on(&self) -> bool {
        mem::scoped(|| self.dev.view().shift)
    }

    /// The site theme the face is drawn in.
    pub fn theme(&self) -> &'static Theme {
        self.theme
    }

    /// Draw the face in this theme from the next frame (GRW1-T2).
    pub fn set_theme(&mut self, theme: &'static Theme) {
        self.theme = theme;
    }

    /// Whether sound is on. The embed starts muted; its host turns it on (`sound`, `?sound=1`).
    pub fn sound_on(&self) -> bool {
        mem::scoped(|| calc_core::prefs::sound_from_pref(self.dev.services().pref_get(PREF_SOUND)))
    }

    /// The embed's sound settings at start and after a reset: key clicks (the maintainer, 2026-11-24:
    /// with the sound on, the calculator's buttons click), and nothing playing.
    pub(crate) fn embed_sound_defaults(&mut self) {
        self.set_key_sound(audio::KEY_SOUND_CLICK);
        self.audio.forget_music();
    }

    /// Set the Key sounds preference (`audio::KEY_SOUND_*`).
    pub(crate) fn set_key_sound(&mut self, k: u32) {
        mem::scoped(|| self.dev.services().pref_set(PREF_KEY_SOUND, k));
    }

    #[cfg(test)]
    pub(crate) fn take_sound_cues_for_test(&mut self) -> Vec<calc_core::shell::SoundCue> {
        mem::scoped(|| self.dev.take_sound_cues())
    }

    #[cfg(test)]
    pub(crate) fn audio_muted_for_test(&self) -> bool {
        self.audio.muted()
    }

    /// Turn the sound on or off: the calculator's own Sound preference, the one SHIFT 0 changes.
    pub fn set_sound(&mut self, on: bool) {
        mem::scoped(|| self.dev.services().pref_set(PREF_SOUND, u32::from(on)));
        self.audio.set_muted(!on);
    }

    /// How much of the wheel's diameter hides behind the face's edge (0.0 to 3/5).
    pub fn set_wheel_clip(&mut self, clip: f32) {
        // `clamp` passes NaN through ("nan" parses as an f32): refuse it.
        if clip.is_nan() {
            return;
        }
        self.wheel_clip = clip.clamp(0.0, WHEEL_CLIP_MAX);
    }

    /// The C keycap under the mouse, at `rect`. Its own latch, as the push button
    /// has: set by a primary press inside the key, cleared only by a primary release anywhere.
    /// egui's `is_pointer_button_down_on` turns false after its 0.8 s click time-out, so with it
    /// a mouse hold let go of C at 0.8 s and never reached the 2 s OFF.
    fn c_key_mouse(&mut self, ui: &egui::Ui, rect: Rect, now: f64) {
        let (down, pressed_now, pos) = ui.input(|i| {
            (
                i.pointer.button_down(egui::PointerButton::Primary),
                i.pointer.button_pressed(egui::PointerButton::Primary),
                i.pointer.latest_pos(),
            )
        });
        // After focus loss the mouse button is ignored until it is up (egui does not release a
        // button the window never saw go up), as for the push button.
        if !down {
            self.c_ignore = false;
        }
        // A press counts only on the face's own layer: a click on a popup over C is not C.
        let on_face = |p: egui::Pos2| {
            rect.contains(p) && ui.ctx().layer_id_at(p).is_none_or(|l| l == ui.layer_id())
        };
        let held = down
            && !self.c_ignore
            && (self.c_mouse_down || (pressed_now && pos.is_some_and(on_face)));
        if held && !self.c_mouse_down {
            self.c_mouse_down = true;
            self.c_down(now);
        } else if !held && self.c_mouse_down {
            self.c_mouse_down = false;
            self.c_up();
        }
    }

    /// Press and hold for keypad keys while an app other than the Calculator is in front
    /// (CADR-0077): a press on `key`'s cap holds it down in the key matrix, and the button going
    /// up releases it, so the app gets `[:key k]` then `[:key/up k]`. One key at a time, as the
    /// matrix holds one. In the Calculator keys stay taps (a click acts once).
    fn key_mouse_hold(&mut self, ui: &egui::Ui, rect: Rect, key: Key, now: f64) {
        let (down, pressed_now, pos) = ui.input(|i| {
            (
                i.pointer.button_down(egui::PointerButton::Primary),
                i.pointer.button_pressed(egui::PointerButton::Primary),
                i.pointer.latest_pos(),
            )
        });
        let on_face = |p: egui::Pos2| {
            rect.contains(p) && ui.ctx().layer_id_at(p).is_none_or(|l| l == ui.layer_id())
        };
        // While the keyboard holds keys the matrix is theirs (it holds one key).
        if self.held_key.is_some()
            || !self.kb_held.is_empty()
            || !pressed_now
            || !pos.is_some_and(on_face)
        {
            return;
        }
        if down {
            self.held_key = Some(key);
            self.embed_user_input(); // a person's press stops a running script (embed design §3)
            self.flash(Flash::Key(key), now);
            mem::scoped(|| self.dev.key_down(key));
        } else {
            // Pressed and let go inside one frame (a quick tap, a slow frame): a tap.
            self.deliver(PcInput::Key(key), now);
        }
    }

    /// Let go of a key `key_mouse_hold` holds once the button is up (checked every frame, whatever
    /// is in front now); `force` lets go at once.
    fn release_held_key(&mut self, ui: &egui::Ui, force: bool) {
        if self.held_key.is_none() {
            return;
        }
        let down = ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary));
        if force || !down {
            self.held_key = None;
            mem::scoped(|| self.dev.key_up());
        }
    }

    /// The window lost focus: a C keycap (or any key `key_mouse_hold` holds) held by the mouse lets
    /// go now, and the mouse button is ignored for C until it is up.
    fn release_c_mouse_on_focus_loss(&mut self) {
        if self.held_key.take().is_some() {
            mem::scoped(|| self.dev.key_up());
        }
        if self.c_mouse_down {
            self.c_mouse_down = false;
            self.c_up();
        }
        self.c_ignore = true;
    }

    /// The wheel's push button (the rim switch), a circle of diameter `rim_d` at `center`: down on
    /// the mouse press, up on the release, so holding it is a real long press. Both faces use it.
    fn rim_button(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        side: Side,
        center: egui::Pos2,
        rim_d: f32,
        // The press area: its radius (at least the drawn one) and the leftmost x it reaches.
        (hit_r, hit_min_x, hit_max_x): (f32, f32, f32),
        // Face v2: the menu icon alone on the wheel's plastic, no button circle.
        plain: bool,
        now: f64,
    ) {
        let rim = Rect::from_center_size(center, Vec2::splat(rim_d));
        self.wheels[side.index()].rim_rect = Some(rim);
        let rim_resp = ui.interact(rim, egui::Id::NULL.with(("rim", side)), Sense::hover());
        // Own latch (egui's click state times out after 0.8 s or 6 px): set by a primary press
        // inside the circle, cleared only by a primary release anywhere or by focus loss (the
        // button is then ignored until it is released).
        let (down, pressed_now, pos) = ui.input(|i| {
            (
                i.pointer.button_down(egui::PointerButton::Primary),
                i.pointer.button_pressed(egui::PointerButton::Primary),
                i.pointer.latest_pos(),
            )
        });
        if !down {
            self.rim_ignore = false;
        }
        let in_circle = pos.is_some_and(|p| {
            p.distance(rim.center()) <= hit_r.max(rim_d / 2.0)
                && p.x >= hit_min_x
                && p.x <= hit_max_x
        });
        let left_down = if !down || self.rim_ignore {
            false
        } else {
            self.wheels[side.index()].mouse_down || (pressed_now && in_circle)
        };
        if left_down && !self.wheels[side.index()].mouse_down {
            self.wheels[side.index()].mouse_down = true;
            self.embed_user_input(); // a person's wheel press
            self.wheel_edge(side, true, now);
        } else if !left_down && self.wheels[side.index()].mouse_down {
            self.wheels[side.index()].mouse_down = false;
            self.wheel_edge(side, false, now);
        }
        // The theme's key colours (GRW1-T2): `--key-op` up, `--key-down` pressed.
        let th = self.theme;
        let pressed = self.wheel_held_on(side) || self.flashing(Flash::Rim(side), now);
        let (icon, w, t) = if plain {
            // Face v2: no circle; a white menu icon on the case (the maintainer), dimmer on hover,
            // in the theme's pressed colour while pressed.
            let ink = if pressed {
                rgb(th.key_down)
            } else if rim_resp.hovered() {
                Color32::from_rgb(215, 215, 225)
            } else {
                Color32::from_rgb(245, 245, 250)
            };
            (ink, rim_d * 0.72, (rim_d * 0.13).max(2.5))
        } else {
            painter.circle_filled(
                rim.center(),
                rim_d / 2.0,
                rgb(if pressed {
                    th.key_down
                } else if rim_resp.hovered() {
                    mix_rgb(th.key_op, th.text, 0.08)
                } else {
                    th.key_op
                }),
            );
            (rgb(th.text), rim_d * 0.42, (rim_d * 0.07).max(2.0))
        };
        // A menu icon, as the wheel's press opens the menu: three bars with round ends.
        for dy in [-1.0f32, 0.0, 1.0] {
            let y = rim.center().y + dy * (w * 0.33);
            let (l, r) = (
                egui::pos2(rim.center().x - w / 2.0, y),
                egui::pos2(rim.center().x + w / 2.0, y),
            );
            painter.line_segment([l, r], Stroke::new(t, icon));
            painter.circle_filled(l, t / 2.0, icon);
            painter.circle_filled(r, t / 2.0, icon);
        }
    }

    /// Panel switcher and the FSTN response option (CADR-0046).
    fn draw_panel_controls(&mut self, ui: &mut egui::Ui) {
        let mut chosen = self.panel;
        egui::ComboBox::from_label("Panel")
            .selected_text(chosen.name)
            .show_ui(ui, |ui| {
                for p in PANELS {
                    ui.selectable_value(&mut chosen, p, p.name);
                }
            });
        if chosen.id != self.panel.id {
            self.set_panel(chosen);
        }
        // SCR1-T6: the panel's own logical screen (a running app keeps its screen until relaunched).
        let mut on = self.logical_screen;
        let (lw, lh) = self.panel.logical;
        if ui
            .checkbox(&mut on, format!("Panel's own screen ({lw}x{lh})"))
            .changed()
        {
            self.set_logical_screen(on);
        }
        let (w, h) = self.panel.active_mm();
        ui.monospace(format!(
            "{}x{}  active {w:.2}x{h:.2} mm  pitch {:.2} mm",
            self.panel.res.0, self.panel.res.1, self.panel.pitch_mm.0
        ));
        // The same inputs the renderer uses: the framebuffer's height and the panel's caps.
        let layout = match calc_layout(self.fb.size_px().1, self.panel.caps()) {
            CalcLayout::Short => "128x32 (short)",
            CalcLayout::HistoryAbove => "history above",
            CalcLayout::DoubleHeight => "fine pitch",
        };
        let size = self.dev.text_size();
        ui.monospace(format!(
            "calculator layout: {layout}, {size:?} (CADR-0048, 0103)"
        ));
        let mut on = self.fstn_response;
        let kind = "FSTN";
        match self.response_times() {
            Some((rise, fall)) => {
                let label = format!("{kind} response (rise {rise:.0} ms, fall {fall:.0} ms)");
                if ui
                    .checkbox(&mut on, label)
                    .on_hover_text("Datasheet response time: on by default only on the case-study FSTN (CADR-0210), else off until a real panel is measured (CADR-0046 rule 5)")
                    .changed()
                {
                    self.set_fstn_response(on);
                }
            }
            None => {
                ui.add_enabled(
                    false,
                    egui::Checkbox::new(&mut on, "FSTN response (no datasheet)"),
                );
            }
        }
        if self.panel.blur > 0.0 {
            let mut b = self.blur_on;
            if ui
                .checkbox(&mut b, format!("FSTN blur ({:.0} %)", self.panel.blur * 100.0))
                .on_hover_text("The case-study panel's soft edges, drawn only (CADR-0210)")
                .changed()
            {
                self.set_blur(b);
            }
        }
    }

    fn draw_side(&mut self, ui: &mut egui::Ui) {
        ui.heading("Debug");
        ui.separator();
        if ui
            .button("Power cycle")
            .on_hover_text("Rebuild the editor from the saved snapshot (R§16)")
            .clicked()
        {
            self.power_cycle();
        }
        ui.separator();
        self.draw_power(ui);
        ui.separator();
        self.draw_panel_controls(ui);
        ui.separator();
        self.draw_sound(ui);
        ui.separator();
        // Every read of the device is a calc-core call: it runs inside a scope (§18.3); the egui
        // calls around it do not.
        let (saves, snap, clock, menu_open, app_id, now_ms, dbl) = mem::scoped(|| {
            (
                self.dev.save_count(),
                self.snapshot_len,
                self.dev.now_ms(),
                self.dev.shell().menu_open(),
                // The `AppId` itself (it is `Copy`): `as_str()` borrows from it (WS-CL-7 item 1).
                self.dev.shell().current_id(),
                self.dev.now_ms(),
                self.dev.shell().uses_double_click(),
            )
        });
        ui.monospace(format!(
            "saves {saves}   snapshot {snap} B   clock {clock} ms"
        ));
        ui.separator();
        let menu = if menu_open { "  (menu open)" } else { "" };
        ui.monospace(format!("app {}{menu}", app_id.as_str()));
        let g = self
            .last_gesture
            .as_ref()
            .map_or("-".to_string(), |(g, t)| {
                format!("{g} ({} ms ago)", now_ms.saturating_sub(*t))
            });
        ui.monospace(format!("last gesture {g}"));
        ui.monospace(format!(
            "rim {}   double-click mode {dbl}",
            if self.wheel_held() { "DOWN" } else { "up" },
        ));
        ui.label(
            "Wheel: mouse wheel over the screen or the wheel, or drag the drawn wheel (left or \
             right button) = turn (up = Turn+1). The push button under the wheel is its click: \
             click = click, hold 600 ms = long press (menu). Keys: Tab = push button (hold for \
             long press), Up/Left = Turn+1, Down/Right = Turn-1, Esc = C, \
             Shift+Esc = AC, Enter = =.",
        );
        ui.separator();
        ui.label("Inject text (debug, SimDevice::inject; the pad has no letters)");
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.inject_text)
                .id(inject_id())
                .desired_width(f32::INFINITY),
        );
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let button = ui.button("Inject").clicked();
        if enter || button {
            let (text, now) = (std::mem::take(&mut self.inject_text), ui.input(|i| i.time));
            self.inject_str(&text, now);
            if enter {
                resp.request_focus();
            }
        }
        ui.separator();
        let v = mem::scoped(|| self.dev.view());
        let marked: String = v
            .buffer
            .chars()
            .take(v.cursor)
            .chain(std::iter::once('|'))
            .chain(v.buffer.chars().skip(v.cursor))
            .collect();
        ui.label("buffer (| = cursor)");
        ui.monospace(marked);
        ui.monospace(format!(
            "cursor {}   depth {}   match_pos {:?}",
            v.cursor, v.depth, v.match_pos
        ));
        ui.monospace(format!("hint {:?}", v.hint));
        ui.monospace(format!("shift {}   off {}", v.shift, v.off));
        ui.monospace(format!("shown {:?}", v.shown));
        ui.monospace(format!(
            "view_mode {:?}   result_scroll {}",
            v.view_mode, v.result_scroll
        ));
        ui.monospace(format!("history_pos {:?}   ans {:?}", v.history_pos, v.ans));
        ui.monospace(format!(
            "memory_nonzero {:?}   approx {}",
            v.memory_nonzero, v.approx
        ));
        ui.separator();
        ui.label(format!("history, newest first ({})", v.history.len()));
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, e) in v.history.iter().enumerate().rev() {
                let mark = if v.history_pos == Some(i) { ">" } else { " " };
                ui.monospace(format!("{mark}{}", e.input));
                ui.monospace(format!("   {}", e.output_line()));
            }
        });
    }
}

impl eframe::App for CalcSimApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame_ui(ui);
    }

    /// The embed on a web page clears to transparent, so the host page shows round the device.
    /// A native window has no host page: it clears to the theme's page colour.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.page_shows_through() {
            [0.0; 4]
        } else {
            visuals.panel_fill.to_normalized_gamma_f32()
        }
    }
}

/// Sound (SND1-T9, CONTRACTS §19.12): the shell's key-sound cues to the audio backend, and the
/// sound section of the debug panel.
impl CalcSimApp {
    /// The audio follows the Sound preference, and the host hears of a change made on the device.
    pub(crate) fn follow_sound_pref(&mut self) {
        let on = self.sound_on();
        if self.audio.muted() != on {
            return;
        }
        self.audio.set_muted(!on);
        if on {
            // A key in the frame turned it on: the second `enable` starts the audio at once.
            self.audio.set_muted(false);
        }
        self.embed.note_sound(on);
    }

    fn drain_sound_cues(&mut self) {
        let (cues, pref, on, volume) = mem::scoped(|| {
            let cues = self.dev.take_sound_cues();
            let mut svc = self.dev.services();
            (
                cues,
                svc.pref_get(PREF_KEY_SOUND).unwrap_or(0),
                calc_core::prefs::sound_from_pref(svc.pref_get(PREF_SOUND)),
                calc_core::prefs::volume_from_pref(svc.pref_get(PREF_VOLUME)),
            )
        });
        // The calculator's own Preferences: Sound and Volume.
        self.audio.set_prefs(on, volume);
        self.follow_sound_pref();
        for cue in cues {
            if let Some(t) = audio::cue_command(pref, cue) {
                self.audio.send(t);
            }
        }
        // The front app's own sound (`[:sfx id]`, `[:chip/song song]`).
        // The front app keeps at most a song and an effect, so this ends.
        while let Some(s) = mem::scoped(|| self.dev.take_app_sound()) {
            match s {
                AppSound::Stop => self.audio.stop_song(),
                AppSound::Sfx(id) => {
                    if let Some(song) = calc_audio::sfx::song(&id) {
                        self.audio.play_sfx(song.bytes());
                    }
                }
                AppSound::Song(bytes) => self.audio.play_song(&bytes),
            }
        }
        self.audio.frame();
    }

    fn draw_sound(&mut self, ui: &mut egui::Ui) {
        ui.label("Sound (calc-audio; the demo buttons play through the sim's output)");
        let mut permille = self.audio.master_permille();
        let slider = egui::Slider::new(&mut permille, 0..=1000)
            .custom_formatter(|v, _| {
                if v < 0.5 {
                    "mute".to_string()
                } else {
                    format!("{:.0} %", v / 10.0)
                }
            })
            .text("Master volume");
        if ui.add(slider).changed() {
            self.audio.set_master(permille);
        }
        let mut out = self.audio.output();
        egui::ComboBox::from_label("Output")
            .selected_text(match out {
                Output::Speaker => "Speaker (mono, high-pass)",
                Output::Headphones => "Headphones (stereo)",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut out, Output::Speaker, "Speaker (mono, high-pass)");
                ui.selectable_value(&mut out, Output::Headphones, "Headphones (stereo)");
            });
        if out != self.audio.output() {
            self.audio.set_output(out);
        }
        let mut pref = mem::scoped(|| self.dev.services().pref_get(PREF_KEY_SOUND))
            .unwrap_or(audio::KEY_SOUND_OFF);
        let before = pref;
        egui::ComboBox::from_label("Key sounds")
            .selected_text(match pref {
                audio::KEY_SOUND_CLICK => "Click",
                audio::KEY_SOUND_TONE => "Tone",
                _ => "Off",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut pref, audio::KEY_SOUND_OFF, "Off");
                ui.selectable_value(&mut pref, audio::KEY_SOUND_CLICK, "Click");
                ui.selectable_value(&mut pref, audio::KEY_SOUND_TONE, "Tone");
            });
        if pref != before {
            // The same saved preference the Preferences app edits; the shell reads it per press.
            mem::scoped(|| self.dev.services().pref_set(PREF_KEY_SOUND, pref));
        }
        ui.horizontal_wrapped(|ui| {
            for (name, v) in [("Pulse 1", 0u8), ("Pulse 2", 1), ("Wave", 2), ("Noise", 3)] {
                if ui.button(name).clicked() {
                    self.audio.send_all(&audio::demo_voice(v));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("PCM blip").clicked() {
                self.audio.send_all(&audio::demo_pcm());
            }
            if ui.button("Song").clicked() {
                self.audio.send_all(&audio::demo_song());
            }
            if ui.button("Click").clicked() {
                self.audio.send_all(&audio::demo_system(SystemSound::Click));
            }
            if ui.button("Tone").clicked() {
                self.audio
                    .send_all(&audio::demo_system(SystemSound::Tone(0)));
            }
        });
        if !self.audio.has_device() && self.audio.dropped() > 0 {
            ui.weak("no audio device: running silent");
        }
    }
}

impl CalcSimApp {
    /// One frame. Input is handled and consumed BEFORE any widget runs, and no widget keeps
    /// keyboard focus (except the debug inject box), so Enter/Space never also "click" a button.
    pub fn frame_ui(&mut self, ui: &mut egui::Ui) {
        self.apply_theme_visuals(ui.ctx());
        let (events, now, hover) = ui.input(|i| (i.events.clone(), i.time, i.pointer.hover_pos()));
        // Clock first, so a key that wakes or arrives after a long idle sees the elapsed time
        // (auto-off, the idle save) before it is handled.
        self.pace_boot(now);
        self.sync_clock(now);
        // The embed's messages (queued by the wasm glue) are applied after the clock moved and
        // before any input of this frame: their immediate replies lead the frame's output.
        if self.embed_mode {
            self.embed_drain_inbox(now);
            self.embed_fit_zoom(ui);
        }

        self.take_dropped_books(ui.ctx());

        // F7 = plug / unplug, F8 = fast charge (not keypad keys; F1-F6 are). Not while typing.
        // The embed has no battery controls.
        if !self.embed_mode && !ui.memory(|m| m.has_focus(inject_id())) {
            for ev in &events {
                if let Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    ..
                } = ev
                {
                    match key {
                        egui::Key::F7 => self.toggle_plugged(),
                        egui::Key::F8 => self.set_fast_charge(!self.battery.fast()),
                        _ => {}
                    }
                }
            }
        }
        if !events.is_empty() {
            self.last_activity = now;
        }
        // The face needs FACE_NEEDS_W (922 pt, face v2); the panel takes what is left and hides when under
        // 180 pt.
        let room = ui.available_width() - FACE_NEEDS_W;
        let panel_visible = !self.embed_mode && self.show_panel && room >= 180.0;
        // `typing` is read from egui's focus every frame, never sticky: a box that is not drawn
        // (panel collapsed) cannot hold the keyboard.
        let focused = ui.memory(|m| m.has_focus(inject_id()));
        if focused && !panel_visible {
            ui.memory_mut(|m| m.surrender_focus(inject_id()));
        }
        self.typing = focused && panel_visible;
        if self.typing {
            // Held keys are still released while the inject box has the keyboard (no stuck rim).
            self.release_held(&events, now);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.typing = false;
                ui.memory_mut(|m| m.surrender_focus(inject_id()));
            }
        } else {
            ui.input_mut(|i| {
                for key in CONSUMED {
                    while i.consume_key(egui::Modifiers::NONE, key) {}
                }
            });
            ui.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            self.handle_events(&events, now);
        }
        // Mouse wheel over the screen or the drawn wheel turns the thumbwheel.
        if let Some(p) = hover
            && self.scroll_turns_at(p)
        {
            for ev in &events {
                if let Event::MouseWheel { unit, delta, .. } = ev {
                    self.scroll_wheel_on(self.scroll_side_at(p), *unit, delta.y, now);
                }
            }
        }
        // The frame ends: the detents of this frame reach the shell as one batched turn.
        mem::scoped(|| self.dev.end_frame());
        self.drain_sound_cues();
        self.note_gestures();
        // The embed writes nothing to the browser (design §2): a `reset` must not leave the
        // cleared store in `localStorage`.
        if !self.embed_mode {
            self.persist();
        }
        self.redraw();
        self.step_response(now);

        if panel_visible {
            egui::Panel::right("side")
                .default_size(room.min(320.0))
                .max_size(room)
                .show(ui, |ui| self.draw_side(ui));
        }
        if self.embed_mode && self.embed_unfitted {
            // A new zoom shows from the next frame. Drawn now, the face would be too large and cut
            // off: a second, wrong device for a moment (the maintainer, 2026-11-24: "it's just showing
            // both"). So the first picture is the face in its place, or the screen alone.
            ui.ctx().request_repaint();
        } else if self.embed_mode {
            // The face only, centred across and at the top of the frame (the maintainer,
            // 2026-11-22: top-aligned, not centred up and down), no header (design §2).
            let keys = self.embed_keys_visible();
            // No fill on a web page: the host page shows round the device (the maintainer,
            // 2026-11-22: the embed should feel local to the page; `clear_color` and embed.css
            // are transparent too). A native window (the `plisp` command's) is its own page: the
            // theme's `--bg`, as round the device on playplisp.com (the maintainer, 2026-12-01).
            let fill = if self.page_shows_through() {
                Color32::TRANSPARENT
            } else {
                rgb(self.theme.bg)
            };
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(fill).inner_margin(self.window_pad()))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                        self.draw_face(ui, now, keys);
                    });
                });
        } else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("calc-sim");
                    ui.toggle_value(&mut self.show_panel, "Debug panel");
                    // A book: drop a converted book's files here (or open with `--book` / `?book=sample`).
                    match &self.book_note {
                        Some(note) => ui.label(note.as_str()),
                        None => ui.weak("Drop a book (book.idx and book.p000...) to read it"),
                    };
                });
                ui.add_space(4.0);
                self.draw_face(ui, now, true);
            });
        }
        // Repaint only while something can still change with time: a key flash fading, or (after
        // the last input) the cue, the idle save and the auto-off deadline pending. Once the
        // device is off, or the auto-off time has passed with no input, input alone wakes the UI.
        let dev_animating = mem::scoped(|| self.dev.animating());
        let pending = self.time_pending(now);
        let flashing = self.flashes.iter().any(|(_, t)| now - t < FLASH_SECS);
        // 20 fps (FRAME_MS) while anything animates (menu motion, needle, transition, hold
        // charge, press sink) or the rim is held / just moved; idle otherwise.
        let animating = dev_animating || self.wheel_held() || self.fading;
        if flashing || self.c_held() || self.embed_live_held() || animating {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(REPAINT_MS));
        } else if self.battery.charging() {
            // The battery moves with the clock: wake in time to see the next percent / Full.
            let ms = if self.battery.fast() { FRAME_MS } else { 500 };
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(ms));
        } else if pending {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        } else if !self.battery.plugged() && !mem::scoped(|| self.dev.view().off) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
        // The embed's turn, at the very end of the frame: after the device's end-of-frame turn
        // (`end_frame`), `redraw` and `step_response`, so the `screen` it reports is the frame's
        // final one and no `ack` can come before it (design §4 "embed_poll runs at the end of the
        // frame"). Its output joins the queue behind the immediate replies. A script that is
        // still playing, or that just sent something, needs the next frame (the pixels show the
        // input it applied after this frame's `redraw`).
        if self.embed_mode {
            let out = self.embed_poll(now);
            let more = !out.is_empty() || self.embed_script_running();
            self.embed_push_out(out);
            if more {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(REPAINT_MS));
            }
        }
    }

    /// The embed inside a web page draws nothing round the device: the host page shows through.
    fn page_shows_through(&self) -> bool {
        self.embed_mode && cfg!(target_arch = "wasm32")
    }

    /// The room round the face in a native window, in points, as the site leaves round its
    /// device; none on a web page, where the host page places the frame.
    fn window_pad(&self) -> f32 {
        if self.page_shows_through() {
            0.0
        } else {
            NATIVE_PAD
        }
    }

    /// egui's own colours from the site theme (the maintainer, 2026-12-01: the native window should
    /// look like the web one). Everything round the face (the window, the header, the debug
    /// panel) takes the page's colours, and in dark mode whatever the system's mode is: macOS in
    /// light mode would otherwise put the purple device on a light gray window. Once per theme.
    fn apply_theme_visuals(&mut self, ctx: &egui::Context) {
        if self.page_shows_through() || self.visuals_for == Some(self.theme.id) {
            return;
        }
        self.visuals_for = Some(self.theme.id);
        let v = theme_visuals(self.theme);
        ctx.set_theme(egui::ThemePreference::Dark);
        ctx.set_visuals_of(egui::Theme::Dark, v.clone());
        ctx.set_visuals_of(egui::Theme::Light, v);
        // This frame's root `Ui` already took the old style: draw once more in the new one.
        ctx.request_repaint();
    }

    /// Embed: scale the whole egui UI so the face fills the frame and keeps its aspect (design
    /// §2 "Size"). The face is laid out in points; the zoom factor maps points to the frame's
    /// pixels. Does nothing where the platform reports no native scale (tests).
    fn embed_fit_zoom(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let Some(native) = ctx.native_pixels_per_point() else {
            return;
        };
        let px = ui.available_size() * ctx.pixels_per_point();
        if px.x < 1.0 || px.y < 1.0 {
            return;
        }
        let whole = face_size(true);
        self.note_cramped((px.x / whole.x).min(px.y / whole.y) / native);
        let total = face_size(self.embed_keys_visible()) + Vec2::splat(2.0 * self.window_pad());
        let want = (px.x / total.x).min(px.y / total.y);
        let zoom = (want / native).clamp(0.2, 8.0);
        let off = (zoom - ctx.zoom_factor()).abs() > 0.002;
        // Until the first fit, and never again: a resize must not blink.
        self.embed_unfitted = off && !self.embed_fitted;
        self.embed_fitted |= !off;
        if off {
            ctx.set_zoom_factor(zoom);
            ctx.request_repaint();
        }
    }
}

/// The room round the face in a native window (`window_pad`), in points.
const NATIVE_PAD: f32 = 16.0;

/// A whole number of pixels per dot is used when it fills at least this much of the glass.
const WHOLE_FILLS: f32 = 0.94;

/// Physical pixels per dot, from the most that fit (`fit`): whole, so every dot is the same crisp
/// square (the maintainer, 2026-11-22), when that leaves at most 6% of the glass empty; else all of it
/// (2026-11-24: the screen is the same part of the face everywhere). A fit within a hundredth under a
/// whole number counts as it: the window's edges snap to pixels.
pub(crate) fn dot_px_for(fit: f32) -> f32 {
    let whole = (fit + 0.01).floor();
    if whole >= 1.0 && whole >= WHOLE_FILLS * fit {
        whole
    } else {
        fit
    }
}

/// The lone screen's height in points (a host draws the keys): the framebuffer's shape (128 x 64:
/// 2 to 1) at the face's width less the bezel, plus the bezel.
pub(crate) fn screen_h() -> f32 {
    (FACE_W - 2.0 * MARGIN) / 2.0 + 2.0 * MARGIN
}

/// The face's size in points: the screen bezel and, with `keys`, the keypad and the wheel column.
pub(crate) fn face_size(keys: bool) -> Vec2 {
    if !keys {
        return Vec2::new(FACE_W, screen_h());
    }
    let body = face::body_size();
    Vec2::new(
        2.0 * WHEEL_SIDE + body.x,
        body.y + face::body_arc() + BODY_DROP,
    )
}

/// A key's colour class on the site's device (`.k-num`, `.k-op`, … in `web/public/css/site.css`;
/// the same split as `web/public/hardware.html`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyKind {
    Num,
    Op,
    Paren,
    Fn,
    Clear,
    Shift,
    Eq,
}

fn key_kind(k: Key) -> KeyKind {
    match k {
        Key::Shift => KeyKind::Shift,
        Key::C | Key::Del => KeyKind::Clear,
        Key::Mr | Key::MPlus | Key::Sqrt | Key::Spc | Key::Ans => KeyKind::Fn,
        Key::Digit(_) | Key::Dot => KeyKind::Num,
        Key::Open | Key::Close => KeyKind::Paren,
        Key::Mul | Key::Div | Key::Add | Key::Sub => KeyKind::Op,
        Key::Eq => KeyKind::Eq,
    }
}

/// egui's visuals in a site theme: the page in `--bg`, text in `--text`, widgets in the key
/// colours, selection and links in `--accent` (`web/public/themes.css`). Flat: no shadows.
pub(crate) fn theme_visuals(th: &Theme) -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    let (bg, text, muted) = (rgb(th.bg), rgb(th.text), rgb(th.text_muted));
    v.panel_fill = bg;
    v.window_fill = rgb(th.shadow);
    v.extreme_bg_color = rgb(th.shadow);
    v.faint_bg_color = rgb(mix_rgb(th.bg, th.key_fn, 0.5));
    v.code_bg_color = rgb(th.key_fn);
    v.override_text_color = None;
    v.hyperlink_color = rgb(th.link);
    v.window_stroke = Stroke::new(1.0, rgb(th.key_num));
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    v.selection.bg_fill = rgb(mix_rgb(th.bg, th.accent, 0.45));
    v.selection.stroke = Stroke::new(1.0, rgb(th.accent));
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = bg;
    w.noninteractive.weak_bg_fill = bg;
    w.noninteractive.bg_stroke = Stroke::new(1.0, rgb(th.key_num));
    w.noninteractive.fg_stroke = Stroke::new(1.0, muted);
    for (s, fill) in [
        (&mut w.inactive, th.key_num),
        (&mut w.hovered, th.key_op),
        (&mut w.active, th.key_down),
        (&mut w.open, th.key_op),
    ] {
        s.bg_fill = rgb(fill);
        s.weak_bg_fill = rgb(fill);
        s.fg_stroke = Stroke::new(1.0, text);
    }
    w.inactive.bg_stroke = Stroke::NONE;
    w.hovered.bg_stroke = Stroke::new(1.0, rgb(th.accent));
    w.active.bg_stroke = Stroke::new(1.0, rgb(th.accent));
    v
}

/// A key's (cap, legend) colours in a theme, up or pressed (`.key.is-down`, `.k-eq.is-down`).
fn key_colours(th: &Theme, kind: KeyKind, down: bool) -> (crate::theme::Rgb, crate::theme::Rgb) {
    let ink = match kind {
        KeyKind::Shift => th.gold,
        KeyKind::Eq => th.accent_ink,
        _ => th.text,
    };
    let cap = match (kind, down) {
        (KeyKind::Eq, true) => th.link,
        (_, true) => th.key_down,
        (KeyKind::Num, _) => th.key_num,
        (KeyKind::Op, _) => th.key_op,
        (KeyKind::Paren, _) => th.key_paren,
        (KeyKind::Fn, _) => th.key_fn,
        (KeyKind::Clear, _) => th.key_clear,
        (KeyKind::Shift, _) => th.key_shift,
        (KeyKind::Eq, _) => th.accent,
    };
    (cap, ink)
}

/// `a` moved toward `b` by `t` (0..1), per channel.
/// `a` towards `b` by `t`, for drawn colours.
fn mix_rgb_c(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// The device case's outline (face v2): `body` with its top corners rounded by `r`, and a bottom
/// edge that arcs `arc` below `body.max.y` in the middle (as a Game Boy Color's), its bottom
/// corners rounded too. Convex, clockwise from the top left.
fn body_outline(body: Rect, r: f32, arc: f32) -> Vec<egui::Pos2> {
    let r = r.min(body.width() / 2.0).min(body.height() / 2.0).max(0.0);
    let mut pts = Vec::new();
    let corner = |pts: &mut Vec<egui::Pos2>, c: egui::Pos2, from: f32, to: f32| {
        for k in 0..=8 {
            let a = (from + (to - from) * k as f32 / 8.0).to_radians();
            pts.push(egui::pos2(c.x + r * a.cos(), c.y + r * a.sin()));
        }
    };
    // The bottom corners stop where their tangent meets the arc's slope at its ends, so every
    // turn goes the same way (strictly convex, no kink where corner and arc meet).
    let span = (body.width() - 2.0 * r).max(1.0);
    let tilt = (4.0 * arc / span).atan().to_degrees();
    corner(
        &mut pts,
        egui::pos2(body.min.x + r, body.min.y + r),
        180.0,
        270.0,
    );
    corner(
        &mut pts,
        egui::pos2(body.max.x - r, body.min.y + r),
        270.0,
        360.0,
    );
    corner(
        &mut pts,
        egui::pos2(body.max.x - r, body.max.y - r),
        0.0,
        90.0 - tilt,
    );
    // The arc, a parabola from the bottom right corner's end to the bottom left corner's start.
    let (p0, p1) = (*pts.last().unwrap(), {
        let a = (90.0 + tilt).to_radians();
        egui::pos2(body.min.x + r + r * a.cos(), body.max.y - r + r * a.sin())
    });
    for k in 1..24 {
        let t = k as f32 / 24.0;
        let x = p0.x + (p1.x - p0.x) * t;
        let y = p0.y + (p1.y - p0.y) * t + (arc + body.max.y - p0.y) * 4.0 * t * (1.0 - t);
        pts.push(egui::pos2(x, y));
    }
    corner(
        &mut pts,
        egui::pos2(body.min.x + r, body.max.y - r),
        90.0 + tilt,
        180.0,
    );
    pts
}

fn mix_rgb(a: crate::theme::Rgb, b: crate::theme::Rgb, t: f32) -> crate::theme::Rgb {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

/// What apps saved (`MemoryServices::store`): the value by app and key.
type AppStore = std::collections::BTreeMap<(String, String), Vec<u8>>;

/// Browser persistence: the snapshot lives in `localStorage` under one key, hex-encoded.
/// Native builds keep the state in memory only (these are no-ops).
#[cfg(target_arch = "wasm32")]
mod persist {
    use std::collections::BTreeMap;
    const KEY: &str = "calc-sim.state";

    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    pub fn load() -> Option<Vec<u8>> {
        let s = storage()?.get_item(KEY).ok()??;
        if s.len() % 2 != 0 || !s.is_ascii() {
            return None;
        }
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok())
            .collect()
    }

    pub fn save(bytes: &[u8]) {
        if let Some(st) = storage() {
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            let _ = st.set_item(KEY, &hex);
        }
    }

    const PREFS_KEY: &str = "calc-sim.prefs";

    /// Preferences as `key=value` lines under their own key.
    pub fn load_prefs() -> BTreeMap<String, u32> {
        let Some(s) = storage().and_then(|st| st.get_item(PREFS_KEY).ok().flatten()) else {
            return BTreeMap::new();
        };
        super::parse_prefs(&s)
    }

    pub fn save_prefs(prefs: &BTreeMap<String, u32>) {
        if let Some(st) = storage() {
            let _ = st.set_item(PREFS_KEY, &super::format_prefs(prefs));
        }
    }

    const STORE_KEY: &str = "calc-sim.store";

    pub fn load_store() -> super::AppStore {
        let s = storage().and_then(|st| st.get_item(STORE_KEY).ok().flatten());
        super::parse_store(&s.unwrap_or_default())
    }

    pub fn save_store(store: &super::AppStore) {
        if let Some(st) = storage() {
            let _ = st.set_item(STORE_KEY, &super::format_store(store));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod persist {
    use std::collections::BTreeMap;
    pub fn load() -> Option<Vec<u8>> {
        None
    }
    // Test hook: how many times this thread asked to write the store.
    #[cfg(test)]
    thread_local! {
        pub static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub fn save(_bytes: &[u8]) {
        #[cfg(test)]
        WRITES.with(|w| w.set(w.get() + 1));
    }
    pub fn load_prefs() -> BTreeMap<String, u32> {
        BTreeMap::new()
    }
    pub fn save_prefs(_prefs: &BTreeMap<String, u32>) {
        #[cfg(test)]
        WRITES.with(|w| w.set(w.get() + 1));
    }
    pub fn load_store() -> super::AppStore {
        BTreeMap::new()
    }
    pub fn save_store(_store: &super::AppStore) {
        #[cfg(test)]
        WRITES.with(|w| w.set(w.get() + 1));
    }
}

/// Preferences as text: one `key=value` per line.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn format_prefs(prefs: &std::collections::BTreeMap<String, u32>) -> String {
    prefs.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn parse_prefs(s: &str) -> std::collections::BTreeMap<String, u32> {
    s.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.to_string(), v.parse().ok()?))
        })
        .collect()
}

/// The app store as text: one `app key value` per line, the value in hex.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn format_store(store: &AppStore) -> String {
    let hex = |v: &[u8]| v.iter().map(|b| format!("{b:02x}")).collect::<String>();
    store
        .iter()
        .map(|((app, key), v)| format!("{app}\t{key}\t{}\n", hex(v)))
        .collect()
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn parse_store(s: &str) -> AppStore {
    s.lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let (app, key, hex) = (parts.next()?, parts.next()?, parts.next()?);
            if hex.len() % 2 != 0 || !hex.is_ascii() {
                return None;
            }
            let v = (0..hex.len() / 2)
                .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
                .collect::<Option<Vec<u8>>>()?;
            Some(((app.to_string(), key.to_string()), v))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_store_is_kept_as_text() {
        let mut s = AppStore::new();
        s.insert(
            ("plisp/rps".into(), "rps/save".into()),
            b"{:v 1}\xff".to_vec(),
        );
        s.insert(("user/x".into(), "x/y".into()), Vec::new());
        assert_eq!(parse_store(&format_store(&s)), s);
        assert_eq!(parse_store("bad\nuser/x\tx/y\tzz\n").len(), 0);
    }

    const RIGHT: usize = Side::Right.index();
    use calc_core::keys::{ALL_KEYS, SHIFT_PAIRS};
    use eframe::egui::Modifiers;

    fn key_ev(key: egui::Key, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: Modifiers::NONE,
        }
    }

    /// WS-CL-7: with a 15-minute choice the sim polled by the 2-minute constant, so it stopped
    /// before the deadline, stayed on, and the first key after it was swallowed as a wake.
    #[test]
    fn the_sim_polls_until_the_chosen_auto_off_time() {
        for (minutes, chosen_ms) in [(2.0, None), (15.0, Some(900_000))] {
            let mut app = CalcSimApp::new();
            if let Some(ms) = chosen_ms {
                app.dev.set_auto_off_ms(ms);
            }
            app.sync_clock(0.0);
            app.last_activity = 0.0;
            let deadline = minutes * 60.0;
            assert!(
                app.time_pending(deadline - 1.0),
                "{minutes} min: still polling before"
            );
            // One call advances the device a minute at most.
            let run_to = |app: &mut CalcSimApp, from: f64, to: f64| {
                let mut t = from;
                while t < to {
                    t = (t + 30.0).min(to);
                    app.sync_clock(t);
                }
            };
            run_to(&mut app, 0.0, deadline - 1.0);
            assert!(!app.dev.view().off, "{minutes} min: on before the deadline");
            assert!(
                app.time_pending(deadline + 1.0),
                "{minutes} min: polls past the deadline"
            );
            run_to(&mut app, deadline - 1.0, deadline + 1.0);
            assert!(app.dev.view().off, "{minutes} min: off after the deadline");
            assert!(
                !app.time_pending(deadline + 1.0),
                "{minutes} min: off, nothing is pending"
            );
        }
    }

    #[test]
    fn pc_key_table() {
        use egui::Key as K;
        let table = [
            (K::Enter, PcInput::Key(Key::Eq)),
            (K::Backspace, PcInput::Key(Key::Del)),
            (K::Escape, PcInput::Key(Key::C)),
            (K::F1, PcInput::Key(Key::Shift)),
            (K::F2, PcInput::Key(Key::C)),
            (K::F3, PcInput::Key(Key::Del)),
            (K::F4, PcInput::Key(Key::Mr)),
            (K::F5, PcInput::Key(Key::MPlus)),
            (K::F6, PcInput::Key(Key::Sqrt)),
            (K::ArrowRight, PcInput::Encoder(EncoderEvent::Ccw)),
            (K::ArrowLeft, PcInput::Encoder(EncoderEvent::Cw)),
            (K::ArrowUp, PcInput::Encoder(EncoderEvent::Cw)),
            (K::ArrowDown, PcInput::Encoder(EncoderEvent::Ccw)),
            (K::Tab, PcInput::WheelDown),
        ];
        for (k, want) in table {
            assert_eq!(pc_key(k), Some(want), "{k:?}");
        }
        assert_eq!(pc_key(egui::Key::A), None);
        assert_eq!(pc_key(egui::Key::F7), None);
    }

    #[test]
    fn pc_char_table() {
        let table = [
            ('0', "0"),
            ('1', "1"),
            ('2', "2"),
            ('3', "3"),
            ('4', "4"),
            ('5', "5"),
            ('6', "6"),
            ('7', "7"),
            ('8', "8"),
            ('9', "9"),
            ('.', "."),
            (' ', "SPC"),
            ('(', "("),
            (')', ")"),
            ('+', "+"),
            ('-', "\u{2212}"),
            ('*', "\u{D7}"),
            ('/', "\u{F7}"),
            ('=', "="),
            ('a', "ANS"),
            ('A', "ANS"),
        ];
        for (c, cap) in table {
            assert_eq!(pc_char(c).map(keycap), Some(cap), "{c:?}");
        }
        // No letters, brackets or punctuation the pad cannot type.
        for c in [
            'b', 'z', '[', ']', '?', '\'', '!', '%', '\n', '\t', '\u{e9}',
        ] {
            assert_eq!(pc_char(c), None, "{c:?}");
        }
    }

    #[test]
    fn every_pc_key_goes_through_the_matrix() {
        // `deliver` on a key must make the scanner report exactly that key, for all 26 keycaps.
        for k in ALL_KEYS {
            let mut app = CalcSimApp::new();
            assert_eq!(app.deliver(PcInput::Key(k), 0.0), vec![k], "{k:?}");
        }
        // And the editor really saw it, via the matrix: a digit inserts.
        let mut app = CalcSimApp::new();
        app.handle_events(&[Event::Text("7".into())], 0.0);
        assert_eq!(app.device().view().buffer, "7");
    }

    fn esc(pressed: bool, shift: bool) -> Event {
        Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: if shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            },
        }
    }

    #[test]
    fn esc_is_c_shift_esc_is_ac_and_holding_esc_is_off() {
        // Esc tapped: C removes the last token (acts at release).
        let mut app = CalcSimApp::new();
        app.handle_events(&[Event::Text("(+ 1 2".into())], 0.0);
        app.handle_events(&[esc(true, false)], 0.0);
        assert_eq!(app.device().view().buffer, "(+ 1 2", "C acts at release");
        app.handle_events(&[esc(false, false)], 0.0);
        assert_eq!(app.device().view().buffer, "(+ 1 ");
        // Shift+Esc: AC.
        app.handle_events(&[esc(true, true), esc(false, true)], 0.1);
        assert_eq!(app.device().view().buffer, "");
        // Hold Esc for 2 s of device time: OFF, nothing deleted, any key wakes it.
        app.handle_events(&[Event::Text("12".into())], 0.2);
        app.sync_clock(1.0);
        app.handle_events(&[esc(true, false)], 1.0);
        app.sync_clock(2.9);
        assert!(!app.device().view().off, "1.9 s is not enough");
        app.sync_clock(3.1);
        assert!(app.device().view().off);
        app.handle_events(&[esc(false, false)], 3.1);
        assert!(app.device().view().off, "the release does not wake it");
        assert_eq!(app.device().view().buffer, "12");
        app.handle_events(&[Event::Text("9".into())], 3.2);
        assert!(!app.device().view().off);
        assert_eq!(app.device().view().buffer, "12");
    }

    #[test]
    fn the_c_keycap_has_ac_as_its_shifted_legend_and_no_off_legend() {
        let c = key_faces().into_iter().find(|f| f.key == Key::C).unwrap();
        assert_eq!((c.primary, c.shifted), ("C", Some("AC")));
        assert!(key_faces().iter().all(|f| f.shifted != Some("OFF")));
    }

    #[test]
    fn typing_evaluates_via_pc_keys() {
        let mut app = CalcSimApp::new();
        app.redraw();
        let blank = app.framebuffer().clone();
        let evs = [
            Event::Text("(+ 1 1)".into()),
            key_ev(egui::Key::Enter, false),
        ];
        assert_eq!(app.handle_events(&evs, 0.0), 8);
        app.redraw();
        assert_eq!(
            app.device().view().history.last().unwrap().output_line(),
            "=> 2"
        );
        assert!(
            blank != *app.framebuffer(),
            "screen must differ from a fresh device"
        );
    }

    #[test]
    fn letters_and_brackets_are_not_injected() {
        let mut app = CalcSimApp::new();
        let evs = [Event::Text("bz[]?'".into()), Event::Paste("x\n(1)".into())];
        assert_eq!(app.handle_events(&evs, 0.0), 3);
        assert_eq!(app.device().view().buffer, "(1)");
    }

    #[test]
    fn ans_key_inserts_ans_and_backspace_deletes() {
        let mut app = CalcSimApp::new();
        app.handle_events(
            &[
                Event::Text("12".into()),
                key_ev(egui::Key::Backspace, false),
            ],
            0.0,
        );
        assert_eq!(app.device().view().buffer, "1");
        app.handle_events(&[Event::Text("a".into())], 0.1);
        assert_eq!(app.device().view().buffer, "1ans");
    }

    #[test]
    fn key_repeat_does_not_retap() {
        let mut app = CalcSimApp::new();
        app.handle_events(
            &[Event::Text("1".into()), key_ev(egui::Key::Num1, false)],
            0.0,
        );
        let rep = [key_ev(egui::Key::Num1, true), Event::Text("1".into())];
        assert_eq!(app.handle_events(&rep, 0.1), 0);
        assert_eq!(app.handle_events(&rep, 0.13), 0);
        assert_eq!(app.device().view().buffer, "1");
        // Enter held: pressed once, then OS repeats (even if egui says repeat:false).
        assert_eq!(
            app.handle_events(&[key_ev(egui::Key::Enter, false)], 0.2),
            1
        );
        assert_eq!(app.handle_events(&[key_ev(egui::Key::Enter, true)], 0.7), 0);
        assert_eq!(
            app.handle_events(&[key_ev(egui::Key::Enter, false)], 0.73),
            0
        );
        assert_eq!(app.device().view().history.len(), 1);
    }

    fn phys(
        key: egui::Key,
        physical: egui::Key,
        pressed: bool,
        repeat: bool,
        shift: bool,
    ) -> Event {
        Event::Key {
            key,
            physical_key: Some(physical),
            pressed,
            repeat,
            modifiers: if shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            },
        }
    }

    fn frame_at(ctx: &egui::Context, app: &mut CalcSimApp, t: f64, events: Vec<Event>) {
        let raw = egui::RawInput {
            events,
            time: Some(t),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.frame_ui(ui));
        out.textures_delta.clear();
    }

    #[test]
    fn press_flagged_repeat_after_release_is_not_a_repeat() {
        // `9` typed twice: egui flags the second press repeat:true although the first was
        // released. Both `(` must arrive.
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        let k9 = egui::Key::Num9;
        frame_at(
            &ctx,
            &mut app,
            1.0,
            vec![phys(k9, k9, true, false, true), Event::Text("(".into())],
        );
        frame_at(&ctx, &mut app, 1.05, vec![phys(k9, k9, false, false, true)]);
        frame_at(
            &ctx,
            &mut app,
            1.1,
            vec![phys(k9, k9, true, true, true), Event::Text("(".into())],
        );
        frame_at(
            &ctx,
            &mut app,
            1.15,
            vec![phys(k9, k9, false, false, false)],
        );
        assert_eq!(app.device().view().buffer, "((");
    }

    #[test]
    fn plus_released_in_other_order_is_not_stuck() {
        // `+` = Shift+`=`: pressed as logical Plus, released as logical Equals (shift let go
        // first). The physical key is the same, so the next `+` is a fresh press, not a repeat.
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        let (plus, eq) = (egui::Key::Plus, egui::Key::Equals);
        let mut t = 1.0;
        for d in ["1", "+", "2", "+", "3"] {
            if d == "+" {
                frame_at(
                    &ctx,
                    &mut app,
                    t,
                    vec![phys(plus, eq, true, false, true), Event::Text("+".into())],
                );
                frame_at(
                    &ctx,
                    &mut app,
                    t + 0.05,
                    vec![phys(eq, eq, false, false, false)],
                );
            } else {
                let k = if d == "1" {
                    egui::Key::Num1
                } else if d == "2" {
                    egui::Key::Num2
                } else {
                    egui::Key::Num3
                };
                frame_at(
                    &ctx,
                    &mut app,
                    t,
                    vec![phys(k, k, true, false, false), Event::Text(d.into())],
                );
                frame_at(
                    &ctx,
                    &mut app,
                    t + 0.05,
                    vec![phys(k, k, false, false, false)],
                );
            }
            t += 0.12;
        }
        assert_eq!(app.device().view().buffer, "1+ 2+ 3");
    }

    #[test]
    fn stuck_key_without_physical_id_expires() {
        let mut app = CalcSimApp::new();
        let plus = Event::Key {
            key: egui::Key::Plus,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        };
        let eq_up = Event::Key {
            key: egui::Key::Equals,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        app.handle_events(&[plus.clone(), Event::Text("+".into())], 0.0);
        app.handle_events(&[eq_up], 0.05);
        // 2 s later the stale entry is gone: a fresh press taps.
        app.handle_events(&[plus, Event::Text("+".into())], 3.0);
        assert_eq!(app.device().view().buffer, "+ + ");
    }

    fn frame_sized(ctx: &egui::Context, app: &mut CalcSimApp, t: f64, w: f32, events: Vec<Event>) {
        let raw = egui::RawInput {
            events,
            time: Some(t),
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, 700.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.frame_ui(ui));
        out.textures_delta.clear();
    }

    /// SCR1-T6: on the panel's own screen the flat sim shows the whole 200 x 120 in the window opened to
    /// the active area, inside the bezel, above the keys, at the panel's 5:3.
    #[test]
    fn the_flat_sim_shows_the_panels_whole_screen() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        app.set_logical_screen(true);
        for i in 0..3 {
            let raw = egui::RawInput {
                time: Some(i as f64 * 0.1),
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(1400.0, 900.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| app.frame_ui(ui));
            out.textures_delta.clear();
        }
        let (lw, lh) = crate::panel::LOGICAL;
        assert_eq!(app.framebuffer().size_px(), (lw, lh));
        let (r, _) = app.dots_rect.expect("the panel image");
        let (bezel, body) = (app.screen_rect.unwrap(), app.body_rect.unwrap());
        assert!(bezel.contains_rect(r), "{r:?} in {bezel:?}");
        assert!(bezel.max.y < face::key(body, 0, 0).min.y, "above the keys");
        assert!(
            ((r.width() / r.height()) - lw as f32 / lh as f32).abs() < 0.02,
            "{r:?}"
        );
    }

    /// the maintainer, 2026-11-22: the dots were "weird shapes and sizes". Every lit dot is a square of
    /// the same size at any zoom, and (2026-11-24) the grid fills the same glass.
    #[test]
    fn the_dots_are_equal_squares_that_fill_the_glass_at_any_zoom() {
        for (p, ppp) in crate::panel::PANELS.iter().flat_map(|p| {
            [0.53f32, 0.75, 0.85, 1.0, 1.054, 1.1, 1.5, 2.0, 2.75].map(move |z| (p, z))
        }) {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            let mut app = CalcSimApp::new();
            app.set_panel(*p);
            let mut meshes = 0;
            for i in 0..3 {
                let raw = egui::RawInput {
                    time: Some(i as f64 * 0.1),
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(1400.0, 900.0),
                    )),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| app.frame_ui(ui));
                out.textures_delta.clear();
                let tex = app.dots_tex.as_ref().expect("the panel image").id();
                meshes = out
                    .shapes
                    .iter()
                    .filter(|c| matches!(&c.shape, egui::Shape::Mesh(m) if m.texture_id == tex))
                    .count();
            }
            assert_eq!(meshes, 1, "ppp {ppp}: the panel is drawn as one image");
            let (r, dot_px) = app.dots_rect.unwrap();
            let (fw, fh) = app.framebuffer().size_px();
            // The image is fw × fh dots of dot_px physical pixels each; whole dots sit on whole pixels.
            assert!(
                (r.width() * ppp - fw as f32 * dot_px).abs() < 0.02,
                "ppp {ppp}: {r:?}"
            );
            assert!(
                (r.height() * ppp - fh as f32 * dot_px).abs() < 0.02,
                "ppp {ppp}: {r:?}"
            );
            if dot_px.fract() == 0.0 {
                assert!(((r.min.x * ppp) - (r.min.x * ppp).round()).abs() < 0.01);
                assert!(((r.min.y * ppp) - (r.min.y * ppp).round()).abs() < 0.01);
            }
            // It fills the window less GLASS_PAD, to 6% (whole dots) and the window's snapped edges.
            let (ww, wh) = (
                face::WINDOW.w * face::scale() - 2.0 * GLASS_PAD,
                face::WINDOW.h * face::scale() - 2.0 * GLASS_PAD,
            );
            let slack = 1.5 / ppp + 0.01;
            assert!(
                r.width() <= ww + slack && r.height() <= wh + slack,
                "ppp {ppp}: fits"
            );
            let fill = ((r.width() + slack) / ww).max((r.height() + slack) / wh);
            assert!(fill >= 0.94, "{} ppp {ppp}: fill {fill}", p.id);
        }
    }

    #[test]
    fn dots_are_whole_when_that_fills_the_glass_else_they_fill_it() {
        assert_eq!(dot_px_for(4.2), 4.0);
        assert_eq!(dot_px_for(3.0), 3.0);
        assert_eq!(dot_px_for(1.995), 2.0);
        assert_eq!(dot_px_for(2.0), 2.0);
        assert_eq!(dot_px_for(5.03), 5.0);
        for soft in [0.6, 1.95, 2.4, 2.64, 3.4, 3.9] {
            assert_eq!(dot_px_for(soft), soft);
        }
        // On the case the window is the panel's own (the maintainer, 2026-11-27, decision card: the real
        // window size), so its dots are whole where that size allows and soft elsewhere.
    }

    #[test]
    fn the_framebuffer_takes_the_panel_resolution() {
        let mut app = CalcSimApp::new();
        assert_eq!(app.framebuffer().size_px(), (200, 120), "CADR-0197: the Sharp at 200x120");
        assert_eq!(app.framebuffer().size_px(), app.panel().res);
        for p in crate::panel::PANELS {
            app.set_panel(p);
            assert_eq!(app.framebuffer().size_px(), p.res, "{}", p.id);
        }
    }

    #[test]
    fn switching_the_panel_switches_the_calculator_layout() {
        // CADR-0048: the Newhaven (360 µm) gets double height, the 2.7" (480 µm) history above.
        // The Newhaven's double height is the Large text size (CADR-0103), so the test sets it.
        // Rows from the layout tables in `calc-device/src/screen.rs` (module comment): history
        // above draws up to three earlier entries in rows 10-19, 21-30, 32-41 (oldest at the
        // top); double height leaves rows 9-21 empty and lights 22-41 itself. So the check that
        // tells them apart is rows 10-19, which needs three earlier entries: four forms (first
        // mate's review of PNL1-T3: rows 10-41 also passed in double height).
        let lit_in = |app: &CalcSimApp, rows: core::ops::RangeInclusive<u32>| {
            let (w, _) = app.framebuffer().size_px();
            rows.flat_map(|y| (0..w).map(move |x| (x, y)))
                .any(|(x, y)| app.framebuffer().lit(x, y))
        };
        let mut app = CalcSimApp::new();
        app.set_panel(crate::panel::NHD_C12864FA); // the Newhaven first: the calc's own Sharp is 200 x 120
        // The same path as `tests/budget.rs`: inject the form, then `=` through the matrix.
        let forms = [
            (1.0, "(+ 1 1)"),
            (4.0, "(+ 2 2)"),
            (7.0, "(+ 3 3)"),
            (10.0, "(+ 4 4)"),
        ];
        for (t, form) in forms {
            app.sync_clock(t);
            app.inject_str(form, t);
            app.deliver(PcInput::Key(Key::Eq), t);
        }
        app.set_embed_text_size(calc_core::view::TextSize::Large);
        app.redraw();
        let hist: Vec<String> = app
            .device()
            .view()
            .history
            .iter()
            .map(|e| e.input.clone())
            .collect();
        assert_eq!(hist.len(), 4, "four entries in the history: {hist:?}");
        let newhaven = app.framebuffer().clone();
        assert!(newhaven.lit_count() > 0);
        assert!(!lit_in(&app, 9..=21), "double height: rows 9-21 empty");
        app.set_embed_text_size(calc_core::view::TextSize::Default);
        app.set_panel(crate::panel::ERC12864FSF_6);
        assert!(
            lit_in(&app, 10..=19),
            "history above: the oldest of three earlier entries in rows 10-19"
        );
        assert!(*app.framebuffer() != newhaven);
        app.set_panel(crate::panel::NHD_C12864FA);
        app.set_embed_text_size(calc_core::view::TextSize::Large);
        assert!(*app.framebuffer() == newhaven, "back to the same picture");
    }

    #[test]
    fn off_shows_a_blank_panel() {
        // Deep sleep blanks the panel (CADR-0042): on a reflective FSTN that is the bare gray.
        let mut app = CalcSimApp::new();
        app.handle_events(&[Event::Text("12".into())], 0.0);
        app.sync_clock(1.0);
        app.handle_events(&[esc(true, false)], 1.0);
        app.sync_clock(3.1);
        assert!(app.device().view().off);
        app.redraw();
        assert_eq!(app.framebuffer().lit_count(), 0);
    }

    #[test]
    fn fstn_response_is_off_by_default_and_lags_when_on() {
        // The same calls `frame_ui` makes after input: redraw, then step the response.
        fn frame(app: &mut CalcSimApp, t: f64, text: &str) {
            app.sync_clock(t);
            if !text.is_empty() {
                app.handle_events(&[Event::Text(text.into())], t);
            }
            app.redraw();
            app.step_response(t);
        }
        let mut app = CalcSimApp::new();
        // An FSTN (170 / 280 ms), slow enough to catch mid-fade; the Sharp default settles in 20 ms.
        app.set_panel(crate::panel::NHD_C12864FA);
        frame(&mut app, 0.0, "");
        frame(&mut app, 0.05, "8");
        let dark = |app: &CalcSimApp| {
            let (w, h) = app.framebuffer().size_px();
            (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .find(|&(x, y)| app.framebuffer().lit(x, y))
                .unwrap()
        };
        // Off: the panel shows the framebuffer bit at once.
        let (x, y) = dark(&app);
        assert_eq!(app.shown_darkness(x, y), 1.0);
        assert!(!app.fading);
        // On: new ink arrives over the rise time, not in one frame.
        app.set_fstn_response(true);
        frame(&mut app, 0.10, "");
        let before = app.framebuffer().clone();
        // A different key: a second `8` this soon is dropped as an OS repeat.
        frame(&mut app, 0.15, "9");
        assert!(
            *app.framebuffer() != before,
            "the 9 changed the framebuffer"
        );
        frame(&mut app, 0.20, "");
        assert!(app.fading, "the 9 is still fading in");
        let (w, h) = app.framebuffer().size_px();
        let newest = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .filter(|&(x, y)| app.framebuffer().lit(x, y) && !before.lit(x, y))
            .map(|(x, y)| app.shown_darkness(x, y))
            .fold(1.0f32, f32::min);
        assert!(newest > 0.0 && newest < 1.0, "a part-dark pixel: {newest}");
        frame(&mut app, 2.0, "");
        assert!(!app.fading, "settled two seconds later");
        // Another panel starts with the option off again (only the case study's is on, CADR-0210).
        app.set_panel(crate::panel::LS027B7DH01A);
        frame(&mut app, 2.1, "");
        assert!(!app.fstn_response() && !app.fading);
        let (x, y) = dark(&app);
        assert_eq!(app.shown_darkness(x, y), 1.0);
    }

    /// CADR-0210: the case-study unit's FSTN is picked by `?panel=fstn`, draws 128 x 64, lags by
    /// default, and blurs only what is shown: the framebuffer stays 1 bit.
    #[test]
    fn the_case_study_fstn_lags_and_blurs_by_default() {
        let mut app = CalcSimApp::new();
        assert!(!app.set_panel_param("no-such-panel"));
        assert!(app.set_panel_param("fstn"));
        assert!(app.panel().case_study, "{}", app.panel().id);
        assert_eq!(app.panel().id, crate::panel::ERC12864FSF_6.id);
        assert_eq!(app.framebuffer().size_px(), (128, 64));
        assert!(app.fstn_response(), "the lag is on by default");
        assert!(app.response_times().is_some());
        app.sync_clock(0.0);
        app.redraw();
        app.step_response(0.0);
        let (w, h) = app.framebuffer().size_px();
        let lit = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .find(|&(x, y)| {
                app.framebuffer().lit(x, y) && x > 0 && !app.framebuffer().lit(x - 1, y)
            })
            .expect("an ink pixel with paper on its left");
        let (x, y) = lit;
        // Ink is a little lighter at an edge, and the paper beside it a little darker.
        let ink = app.shown_darkness(x, y);
        let paper = app.shown_darkness(x - 1, y);
        assert!(ink < 1.0 && ink > 0.75, "{ink}");
        assert!(paper > 0.0 && paper < 0.25, "{paper}");
        assert!(app.framebuffer().lit(x, y) && !app.framebuffer().lit(x - 1, y), "1 bit underneath");
        // Both can be turned off, to check an app's pixels.
        app.set_blur(false);
        app.set_fstn_response(false);
        assert_eq!((app.shown_darkness(x, y), app.shown_darkness(x - 1, y)), (1.0, 0.0));
        // The Sharp has no blur.
        app.set_blur(true);
        assert!(app.set_panel_param("ls027b7dh01a"));
        assert_eq!(app.blur(), 0.0);
    }

    #[test]
    fn collapsing_the_panel_releases_the_keyboard() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        frame_sized(&ctx, &mut app, 0.0, 1400.0, vec![]);
        ctx.memory_mut(|m| m.request_focus(inject_id()));
        frame_sized(&ctx, &mut app, 0.1, 1400.0, vec![]);
        assert!(
            app.typing,
            "inject box has the keyboard while the panel shows"
        );
        // Window shrinks: the panel collapses, the box must let go.
        frame_sized(&ctx, &mut app, 0.2, 860.0, vec![]);
        assert!(!app.typing);
        let eight_nine = vec![Event::Text("8".into()), Event::Text("9".into())];
        frame_sized(&ctx, &mut app, 0.3, 860.0, eight_nine);
        assert_eq!(app.device().view().buffer, "89");
    }

    fn held_shift_stream(physical: bool) -> String {
        // The probe: Shift down at 0.1 s, `(` at 0.2 s, Shift auto-repeats at 0.7 s, then
        // [Shift repeat, Text "(", Num9 press] at 0.73 s.
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        let (sh, k9) = (egui::Key::ShiftLeft, egui::Key::Num9);
        let ev = |key: egui::Key, pressed, repeat| {
            if physical {
                phys(key, key, pressed, repeat, true)
            } else {
                Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat,
                    modifiers: Modifiers::SHIFT,
                }
            }
        };
        frame_at(&ctx, &mut app, 0.1, vec![ev(sh, true, false)]);
        frame_at(
            &ctx,
            &mut app,
            0.2,
            vec![ev(k9, true, false), Event::Text("(".into())],
        );
        frame_at(&ctx, &mut app, 0.25, vec![ev(k9, false, false)]);
        frame_at(&ctx, &mut app, 0.7, vec![ev(sh, true, true)]);
        frame_at(
            &ctx,
            &mut app,
            0.73,
            vec![
                ev(sh, true, true),
                Event::Text("(".into()),
                ev(k9, true, false),
            ],
        );
        app.device().view().buffer.to_string()
    }

    #[test]
    fn held_shift_does_not_eat_repeated_parens() {
        assert_eq!(held_shift_stream(true), "((");
        assert_eq!(held_shift_stream(false), "((");
    }

    #[test]
    fn modifier_keys_are_never_tracked() {
        let mut app = CalcSimApp::new();
        let sh = |repeat| Event::Key {
            key: egui::Key::ControlLeft,
            physical_key: Some(egui::Key::ControlLeft),
            pressed: true,
            repeat,
            modifiers: Modifiers::SHIFT,
        };
        app.handle_events(&[sh(false)], 0.0);
        assert_eq!(
            app.handle_events(&[sh(true), Event::Text("7".into())], 0.5),
            1
        );
        assert!(app.down.is_empty());
    }

    #[test]
    fn held_key_with_long_first_repeat_inserts_once() {
        let mut app = CalcSimApp::new();
        let five = |repeat| phys(egui::Key::Num5, egui::Key::Num5, true, repeat, false);
        app.handle_events(&[five(false), Event::Text("5".into())], 0.0);
        // First repeat after a 1.4 s OS delay, then the 30 ms chain.
        app.handle_events(&[five(true), Event::Text("5".into())], 1.4);
        app.handle_events(&[five(true), Event::Text("5".into())], 1.43);
        assert_eq!(app.device().view().buffer, "5");
    }

    #[test]
    fn key_press_breaks_the_text_only_chain() {
        // Numpad `*` (text only), `1` (key + text), `*` again within 0.4 s: three taps.
        let mut app = CalcSimApp::new();
        app.handle_events(&[Event::Text("*".into())], 0.0);
        app.handle_events(
            &[
                phys(egui::Key::Num1, egui::Key::Num1, true, false, false),
                Event::Text("1".into()),
            ],
            0.1,
        );
        app.handle_events(&[Event::Text("*".into())], 0.2);
        assert_eq!(app.device().view().buffer, "* 1* ");
    }

    #[test]
    fn text_only_repeats_are_dropped() {
        // Numpad `*` has no egui Key: bare Text events. A repeat chain is one tap.
        let mut app = CalcSimApp::new();
        let star = || [Event::Text("*".into())];
        assert_eq!(app.handle_events(&star(), 0.0), 1);
        assert_eq!(app.handle_events(&star(), 0.3), 0);
        assert_eq!(app.handle_events(&star(), 0.33), 0);
        assert_eq!(app.handle_events(&star(), 0.36), 0);
        // A tap after the chain has ended (>0.4 s quiet) is a new one.
        assert_eq!(app.handle_events(&star(), 1.0), 1);
        // A different char is never a repeat of it.
        assert_eq!(app.handle_events(&[Event::Text("/".into())], 1.05), 1);
    }

    #[test]
    fn inject_box_taps_keypad_chars_and_injects_the_rest() {
        let mut app = CalcSimApp::new();
        // `(`, `1`, `)` are on the pad; `b`, `[`, `?` are not.
        assert_eq!(app.inject_str("(1)b[?", 0.0), (3, 3));
        assert_eq!(app.device().view().buffer, "(1)b[?");
        // Letters stay letters (`a` is not ANS) and `=` is text, not EVAL.
        let mut app = CalcSimApp::new();
        app.inject_str("(defn area [r] (= r))", 0.0);
        assert_eq!(app.device().view().buffer, "(defn area [r] (= r))");
        assert!(app.device().view().history.is_empty());
        let mut app = CalcSimApp::new();
        assert_eq!(app.inject_str("a=A", 0.0), (0, 3));
        assert_eq!(app.device().view().buffer, "a=A");
    }

    #[test]
    fn line_deltas_clamp_per_event() {
        let mut app = CalcSimApp::new();
        let line = egui::MouseWheelUnit::Line;
        assert_eq!(app.scroll_wheel(line, -3.0, 0.0), 1); // Firefox notch
        let mut n = 0;
        for i in 0..10 {
            n += app.scroll_wheel(line, -0.1, 1.0 + i as f64 * 0.01);
        }
        assert_eq!(n, 1);
    }

    #[test]
    fn clicked_nine_then_typed_form_reproduces_screenshot_two() {
        // Screenshot 2 clicked `9` (not `(`) then typed `+ 1 2)`: the `9+ 1 2)` is correct.
        let mut app = CalcSimApp::new();
        app.deliver(PcInput::Key(Key::Digit(9)), 0.0);
        app.handle_events(&[Event::Text("+ 1 2)".into())], 0.5);
        assert_eq!(app.device().view().buffer, "9+ 1 2)");
    }

    #[test]
    fn arrows_and_tab_drive_the_wheel_and_may_repeat() {
        let mut app = CalcSimApp::new();
        let evs = [
            key_ev(egui::Key::ArrowRight, true),
            key_ev(egui::Key::ArrowLeft, false),
            key_ev(egui::Key::Tab, false),
        ];
        assert_eq!(app.handle_events(&evs, 0.0), 3);
        assert_eq!(app.device().view().buffer, "");
    }

    #[test]
    fn tab_is_not_the_wheel_in_embed_mode() {
        // EMB1-T2b (WCAG 2.1.2): in embed mode Tab and Shift+Tab move focus out of the frame, so
        // the sim ignores them; the desktop and plain web sim keep Tab as the wheel press.
        let mut embed = CalcSimApp::new_embed(true);
        let tab_down = key_ev(egui::Key::Tab, false);
        // A real Shift+Tab press (not a repeat: `key_ev`'s second argument is `repeat`).
        let shift_tab_down = Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        };
        let tab_up = Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(
            embed.handle_events(std::slice::from_ref(&tab_down), 0.0),
            0,
            "Tab is not handled"
        );
        assert_eq!(
            embed.handle_events(&[shift_tab_down], 0.1),
            0,
            "Shift+Tab is not handled"
        );
        assert_eq!(
            embed.handle_events(&[tab_up], 0.2),
            0,
            "a Tab release is not handled"
        );
        assert!(!embed.wheel_held(), "the wheel switch stays up");
        let mut plain = CalcSimApp::new();
        assert_eq!(
            plain.handle_events(&[tab_down], 0.0),
            1,
            "Tab presses the wheel"
        );
        assert!(plain.wheel_held());
    }

    #[test]
    fn detent_accumulation() {
        let mut acc = 0.0;
        assert!(detents(&mut acc, 10.0, 14.0).is_empty());
        assert_eq!(detents(&mut acc, 10.0, 14.0), vec![EncoderEvent::Cw]);
        assert_eq!(detents(&mut acc, -45.0, 14.0), vec![EncoderEvent::Ccw; 2]);
        let mut app = CalcSimApp::new();
        // Firefox: 3 lines per notch is still one detent.
        assert_eq!(app.scroll_wheel(egui::MouseWheelUnit::Line, -3.0, 0.0), 1);
        assert_eq!(app.scroll_wheel(egui::MouseWheelUnit::Page, 1.0, 0.0), 1);
        assert_eq!(app.scroll_wheel(egui::MouseWheelUnit::Point, 100.0, 1.0), 1);
        // A half notch is forgotten after a pause, so the next half does not complete it.
        assert_eq!(app.scroll_wheel(egui::MouseWheelUnit::Point, -60.0, 2.0), 0);
        assert_eq!(app.scroll_wheel(egui::MouseWheelUnit::Point, -60.0, 3.0), 0);
        assert_eq!(
            app.scroll_wheel(egui::MouseWheelUnit::Point, -60.0, 3.05),
            1
        );
        // Drag counts from the press (threshold included) and never re-delivers.
        assert_eq!(app.drag_to(30.0, 4.0), 2);
        assert_eq!(app.drag_to(31.0, 4.0), 0);
        assert_eq!(app.drag_to(15.0, 4.0), 1);
        app.end_drag();
        assert_eq!(app.drag_to(-14.0, 5.0), 1);
    }

    #[test]
    fn legends_come_from_keys_rs() {
        let faces = key_faces();
        assert_eq!(faces.len(), 26);
        for k in ALL_KEYS {
            let f = faces
                .iter()
                .find(|f| f.key == k)
                .expect("face for every keycap");
            assert_eq!(f.primary, keycap(k));
            assert_eq!(f.shifted, shift_legend(k));
        }
        assert_eq!(
            faces.iter().filter(|f| f.shifted.is_some()).count(),
            SHIFT_PAIRS.len()
        );
        // Function row first, in R§4 order.
        let row0: Vec<Key> = faces
            .iter()
            .filter(|f| f.pos.0 == 0)
            .map(|f| f.key)
            .collect();
        assert_eq!(row0, ALL_KEYS[..6]);
    }

    #[test]
    fn battery_status_reaches_the_renderer() {
        let mut r = Rig::new();
        r.frames(30, vec![]); // boot ends; no battery strip during boot
        r.app.redraw();
        let plain = r.app.framebuffer().clone();
        let shown = |r: &mut Rig, level: u8| {
            r.app.set_battery_level(level);
            r.frames(4, vec![]);
            r.app.redraw();
            r.app.framebuffer() != &plain
        };
        // CADR-0104: hidden above 15 %, shown at 15 % or less.
        assert!(!shown(&mut r, 16), "16 %: hidden");
        assert!(shown(&mut r, 15), "15 %: the icon is in the strip");
        // Plug in and let the shell poll it (debounce 500 ms, then the animation): the strip is
        // plain again once the animation is over, also while it charges.
        r.app.toggle_plugged();
        r.frames(60, vec![]);
        r.app.redraw();
        assert!(r.app.battery().plugged());
        assert!(r.app.framebuffer() == &plain, "plugged in: hidden");
    }

    /// CADR-0104 decision 3: an embed's battery is full and unplugged, whatever happens to it, so
    /// its icon never shows. (It drained 1 % a 30 s from 80 %: the icon came after 33 minutes.)
    #[test]
    fn an_embed_is_always_full_and_unplugged() {
        for (mut app, embed) in [
            (CalcSimApp::new_embed(true), true),
            (CalcSimApp::new(), false),
        ] {
            let mut t = 0.0;
            app.sync_clock(t);
            app.set_battery_level(2);
            app.toggle_plugged();
            app.toggle_plugged();
            for _ in 0..3 {
                t += 60.0;
                app.sync_clock(t);
            }
            let full = app.battery().level() == 100 && !app.battery().plugged();
            assert_eq!(full, embed, "embed {embed}: {:?}", app.battery().state());
        }
    }

    #[test]
    fn clock_follows_real_time_and_carries_fractions() {
        let mut app = CalcSimApp::new();
        assert_eq!(app.sync_clock(10.0), 0, "first call only records the time");
        assert_eq!(app.sync_clock(10.0005), 0);
        assert_eq!(app.sync_clock(10.0015), 1);
        assert_eq!(app.sync_clock(11.0015), 1000);
        assert_eq!(app.device().now_ms(), 1001);
        // Backwards time and huge stalls are bounded.
        assert_eq!(app.sync_clock(5.0), 0);
        assert_eq!(app.sync_clock(1e6), 60_000);
    }

    #[test]
    fn frames_drive_the_clock() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        frame_at(&ctx, &mut app, 1.0, vec![]);
        frame_at(&ctx, &mut app, 1.1, vec![]);
        assert_eq!(app.device().now_ms(), 100);
        // While the boot plays a slow frame is cut to 100 ms; after it, real time.
        frame_at(&ctx, &mut app, 4.1, vec![]);
        assert_eq!(app.device().now_ms(), 200);
        let mut t = 4.1;
        while app.device().shell().booting() {
            t += 0.05;
            frame_at(&ctx, &mut app, t, vec![]);
        }
        let ms = app.device().now_ms();
        frame_at(&ctx, &mut app, t + 0.5, vec![]);
        assert_eq!(app.device().now_ms(), ms + 500);
    }

    /// Slow first frames (the page loads) must not eat the boot: the picture is drawn in at least
    /// 13 frames, and an embed's clock waits for the host's fade.
    #[test]
    fn a_slow_load_does_not_eat_the_boot() {
        let ctx = egui::Context::default();
        for embed in [false, true] {
            let mut app = if embed {
                CalcSimApp::new_embed(true)
            } else {
                CalcSimApp::new()
            };
            let mut t = 1.0;
            let mut drawn = 0;
            while app.device().shell().booting() {
                frame_at(&ctx, &mut app, t, vec![]);
                t += 0.8;
                drawn += 1;
                assert!(drawn < 60, "the boot ends");
            }
            assert!(drawn >= 13, "embed {embed}: {drawn} frames");
        }
        let mut app = CalcSimApp::new_embed(true);
        for i in 0..4 {
            frame_at(&ctx, &mut app, 1.0 + f64::from(i) * 0.05, vec![]);
        }
        assert_eq!(app.device().now_ms(), 0, "the boot waits for the fade");
        // A key is still delivered at once and ends it.
        app.deliver(PcInput::Key(Key::Digit(7)), 1.2);
        assert!(!app.device().shell().booting());
    }

    #[test]
    fn power_cycle_keeps_the_store_and_clock() {
        let mut app = CalcSimApp::new();
        app.sync_clock(0.0);
        app.sync_clock(2.0);
        app.deliver(PcInput::Key(Key::Digit(7)), 2.0);
        app.power_cycle();
        assert_eq!(app.device().now_ms(), 2000);
        assert_eq!(
            app.deliver(PcInput::Key(Key::Digit(8)), 2.1),
            vec![Key::Digit(8)]
        );
    }

    #[test]
    fn the_sim_starts_unplugged_at_eighty_and_reports_it_through_services() {
        let app = CalcSimApp::new();
        assert_eq!(
            app.device().power(),
            Some(calc_core::services::PowerState {
                level_pct: 80,
                plugged: false,
                charging: false
            })
        );
        assert_eq!(app.device().boot_count(), 1, "cold boot at app start");
    }

    #[test]
    fn plug_fast_charge_full_and_unplug_follow_the_controls() {
        let mut app = CalcSimApp::new();
        app.sync_clock(0.0);
        app.set_battery_level(95);
        app.toggle_plugged();
        let p = app.device().power().unwrap();
        assert!(p.plugged && p.charging && !p.is_full());
        app.set_fast_charge(true);
        for i in 1..=10 {
            app.sync_clock(f64::from(i) * 0.1);
        }
        assert!(
            app.device().power().unwrap().is_full(),
            "5 % at 100 ms each"
        );
        app.toggle_plugged();
        let p = app.device().power().unwrap();
        assert!(!p.plugged && !p.charging && p.level_pct == 100);
    }

    #[test]
    fn slow_charge_is_one_percent_per_six_seconds() {
        let mut app = CalcSimApp::new();
        app.sync_clock(0.0);
        app.toggle_plugged();
        app.sync_clock(12.0);
        assert_eq!(app.device().power().unwrap().level_pct, 82);
    }

    #[test]
    fn f7_toggles_the_plug_and_f8_the_fast_charge() {
        let mut r = Rig::new();
        let f = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        r.frames(1, vec![f(egui::Key::F7), f(egui::Key::F8)]);
        assert!(r.app.battery().plugged() && r.app.battery().fast());
    }

    #[test]
    fn battery_level_and_plug_survive_a_power_cycle_and_boot_replays() {
        let mut app = CalcSimApp::new();
        app.set_battery_level(37);
        app.toggle_plugged();
        app.power_cycle();
        let p = app.device().power().unwrap();
        assert_eq!((p.level_pct, p.plugged), (37, true));
        assert_eq!(app.device().boot_count(), 2, "start + Power cycle");
    }

    #[test]
    fn plug_unplug_full_and_boot_show_in_the_shell_status() {
        use calc_core::view::{PowerAnimKind, ShellView};
        let mut r = Rig::new();
        let booting = |r: &Rig| matches!(r.app.device().shell_view(), ShellView::Boot { .. });
        let kind = |r: &Rig| r.app.device().shell().status().power_anim.map(|a| a.kind);
        // Run 50 ms frames until `f` holds (at most `max`); the frames used.
        fn until(r: &mut Rig, max: usize, f: impl Fn(&Rig) -> bool) -> usize {
            for n in 0..max {
                if f(r) {
                    return n;
                }
                r.frames(1, vec![]);
            }
            panic!("not reached in {max} frames");
        }
        // Boot plays at start and ends within BOOT_FRAMES frames.
        assert!(booting(&r));
        let n = until(&mut r, 30, |r| !booting(r));
        assert!(
            // + 2: the first frame only records the time; Rig::new ran one frame already.
            n <= calc_core::motion::BOOT_FRAMES as usize + 2,
            "boot took {n} frames"
        );
        // Plug in: the shell debounces a power change for 500 ms, then the animation runs.
        r.app.toggle_plugged();
        until(&mut r, 30, |r| kind(r) == Some(PowerAnimKind::PlugIn));
        until(&mut r, 30, |r| kind(r).is_none());
        // Fast charge to full: the Full animation plays once.
        r.app.set_battery_level(98);
        r.app.set_fast_charge(true);
        until(&mut r, 60, |r| kind(r) == Some(PowerAnimKind::Full));
        until(&mut r, 30, |r| kind(r).is_none());
        r.app.toggle_plugged();
        until(&mut r, 30, |r| kind(r) == Some(PowerAnimKind::Unplug));
        // Power cycle plays boot again.
        r.app.power_cycle();
        r.frames(1, vec![]);
        assert!(booting(&r));
    }

    fn frame(ctx: &egui::Context, app: &mut CalcSimApp, events: Vec<Event>) {
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.frame_ui(ui));
        out.textures_delta.clear();
    }

    /// A UI driven frame by frame on a fake clock (50 ms frames), input only through events.
    struct Rig {
        ctx: egui::Context,
        app: CalcSimApp,
        t: f64,
        /// The wheel the pointer uses.
        side: usize,
    }

    impl Rig {
        fn new() -> Rig {
            let mut r = Rig {
                ctx: egui::Context::default(),
                app: CalcSimApp::new(),
                t: 1.0,
                side: RIGHT,
            };
            r.frames(1, vec![]);
            r
        }
        /// `n` frames of 50 ms; `events` arrive in the first.
        fn frames(&mut self, n: usize, events: Vec<Event>) {
            let mut events = Some(events);
            for _ in 0..n {
                frame_at(
                    &self.ctx,
                    &mut self.app,
                    self.t,
                    events.take().unwrap_or_default(),
                );
                self.t += 0.05;
            }
        }
        fn tab(&self, pressed: bool) -> Event {
            Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }
        }
        /// The wheel switch held `frames` frames, then released and settled.
        fn hold(&mut self, frames: usize) {
            self.frames(1, vec![self.tab(true)]);
            self.frames(frames, vec![]);
            self.frames(1, vec![self.tab(false)]);
            self.frames(8, vec![]);
        }
        /// One click (down 2 frames), then past the double-click window.
        fn click(&mut self) {
            self.hold(2);
        }
        fn menu(&self) -> bool {
            self.app.device().shell().menu_open()
        }
        fn app_id(&self) -> String {
            self.app.device().shell().current_id().as_str().to_string()
        }
    }

    #[test]
    fn holding_the_wheel_opens_the_menu_through_the_recognizer() {
        let mut r = Rig::new();
        r.frames(1, vec![r.tab(true)]);
        r.frames(6, vec![]); // 300 ms: not yet
        assert!(!r.menu());
        r.frames(8, vec![]); // past 600 ms
        assert!(r.menu());
        assert_eq!(
            r.app.last_gesture().map(|g| g.0.as_str()),
            Some("LongPress")
        );
        r.frames(1, vec![r.tab(false)]);
        r.frames(4, vec![]);
        assert!(r.menu(), "the release keeps the menu open");
    }

    impl Rig {
        fn ptr(&mut self, pos: egui::Pos2, button: Option<bool>) {
            let mut evs = vec![Event::PointerMoved(pos)];
            if let Some(pressed) = button {
                evs.push(Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
            self.frames(1, evs);
        }
        fn rim_c(&self) -> egui::Pos2 {
            self.app.wheels[self.side].rim_rect.unwrap().center()
        }
        /// Left-drag around the face-on wheel (WHL1) by the angle that `dy` px meant on the old
        /// strip (negative = up = Turn(+1); one detent per `DRAG_PX_PER_DETENT` px, now one per
        /// `DEG_PER_DETENT`°), on a circle at 0.8 of the disc's radius, right of its centre; holds
        /// `hold` frames at the end. Independent of `WHEEL_CLIP`.
        /// The disc's centre (face v2: inside the case; the menu button sits apart from it).
        fn disc_c(&self) -> egui::Pos2 {
            let strip = self.app.wheels[RIGHT].rect.unwrap();
            egui::pos2(strip.max.x - WHEEL_GRAB_EXTRA_W - WHEEL_R, strip.center().y)
        }
        /// A vertical drag in the wheel's strip worth `deg` degrees of rim (face v2: the strip),
        /// starting `from` points off the wheel's axis.
        fn drag_wheel_deg(&mut self, deg: f32, from: f32, hold: usize) {
            let strip = self.app.wheels[self.side].rect.unwrap();
            let x = strip.center().x;
            let y0 = strip.center().y + from;
            let dy = deg.to_radians() * WHEEL_DRAG_R + WHEEL_DRAG_DEAD * deg.signum();
            self.ptr(egui::pos2(x, y0), None);
            self.ptr(egui::pos2(x, y0), Some(true));
            for i in 1..=4 {
                self.ptr(egui::pos2(x, y0 + dy * i as f32 / 4.0), None);
            }
            self.frames(hold, vec![]);
            self.ptr(egui::pos2(x, y0 + dy), Some(false));
            self.frames(8, vec![]);
        }
        /// The old strip's px (negative = up = Turn(+1)), as degrees of rim.
        fn drag_wheel(&mut self, dy: f32, hold: usize) {
            let deg = dy / DRAG_PX_PER_DETENT * DEG_PER_DETENT;
            // Up starts below the axis, down starts above it: a swipe through the wheel.
            self.drag_wheel_deg(deg, if deg < 0.0 { 50.0 } else { -50.0 }, hold);
        }
        fn push(&mut self, frames: usize) {
            let c = self.rim_c();
            self.ptr(c, None);
            self.ptr(c, Some(true));
            self.frames(frames, vec![]);
            self.ptr(c, Some(false));
            self.frames(8, vec![]);
        }
    }

    /// The layout of the open menu: the wheel that opened it.
    fn menu_side(app: &CalcSimApp) -> Option<Side> {
        mem::scoped(|| match app.device().shell().view() {
            calc_core::view::ShellView::Menu(m) => Some(m.side),
            _ => None,
        })
    }

    /// CADR-0106 decision 16: the two wheels are drawn as mirrors, at equal size, and each takes the
    /// pointer.
    #[test]
    fn the_left_wheel_is_the_right_ones_mirror_and_works_the_same() {
        let mut r = Rig::new();
        let body = r.app.body_rect.unwrap();
        let mirror = |x: f32| 2.0 * body.center().x - x;
        let [left, right] = r.app.wheels.each_ref().map(|w| w.rect.unwrap());
        assert!((mirror(left.min.x) - right.max.x).abs() < 0.5);
        assert!((mirror(left.max.x) - right.min.x).abs() < 0.5);
        assert_eq!((left.min.y, left.max.y), (right.min.y, right.max.y));
        let [lb, rb] = r.app.wheels.each_ref().map(|w| w.rim_rect.unwrap());
        assert!((mirror(lb.center().x) - rb.center().x).abs() < 0.5);
        assert!(lb.min.x >= body.min.x);

        r.side = Side::Left.index();
        for d in [1, 2, 3] {
            r.app.deliver(PcInput::Key(Key::Digit(d)), r.t);
        }
        r.frames(2, vec![]);
        let before = r.app.device().view().cursor;
        r.drag_wheel_deg(-90.0 + 1.0, 70.0, 0);
        assert_eq!(
            before - r.app.device().view().cursor,
            3,
            "up is up on the left too"
        );
        assert!(r.app.wheels[0].phase < 0.0 && r.app.wheels[RIGHT].phase == 0.0);
        r.push(14); // the left menu button, held
        assert_eq!(menu_side(&r.app), Some(Side::Left));
        r.push(14); // held again: closed
        r.side = RIGHT;
        r.push(14);
        assert_eq!(menu_side(&r.app), Some(Side::Right));
        assert!(!r.app.wheel_held());
    }

    #[test]
    fn the_pointers_half_picks_the_wheel_that_scrolls() {
        let mut r = Rig::new();
        let screen = r.app.screen_rect.unwrap();
        for (x, side) in [(screen.min.x + 5.0, 0), (screen.max.x - 5.0, 1)] {
            let at = egui::pos2(x, screen.center().y);
            r.ptr(at, None);
            let was = r.app.wheels.each_ref().map(|w| w.phase);
            r.frames(
                1,
                vec![Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: Vec2::new(0.0, 1.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: Modifiers::NONE,
                }],
            );
            assert!(r.app.wheels[side].phase < was[side], "{side}");
            assert_eq!(r.app.wheels[1 - side].phase, was[1 - side], "{side}");
        }
    }

    #[test]
    fn the_keyboard_reaches_both_wheels() {
        for embed in [false, true] {
            let mut r = Rig::new();
            if embed {
                r.app = CalcSimApp::new_embed(true);
                r.frames(60, vec![]);
            }
            let key = |key, pressed, modifiers| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            let mut ways = vec![
                (egui::Key::OpenBracket, Modifiers::NONE, Side::Left),
                (egui::Key::CloseBracket, Modifiers::NONE, Side::Right),
            ];
            if !embed {
                ways.push((egui::Key::Tab, Modifiers::SHIFT, Side::Left));
                ways.push((egui::Key::Tab, Modifiers::NONE, Side::Right));
            }
            for (k, m, side) in ways {
                r.frames(1, vec![key(k, true, m)]);
                r.frames(16, vec![]);
                // Shift may come up first: the key's own release counts.
                r.frames(1, vec![key(k, false, Modifiers::NONE)]);
                r.frames(8, vec![]);
                assert_eq!(menu_side(&r.app), Some(side), "{k:?} {m:?}");
                assert!(!r.app.wheel_held());
                r.frames(1, vec![key(k, true, m)]); // held again: the menu closes
                r.frames(16, vec![]);
                r.frames(9, vec![key(k, false, m)]);
                assert!(!r.menu());
            }
            for (m, side) in [(Modifiers::SHIFT, 0), (Modifiers::NONE, 1)] {
                let was = r.app.wheels[side].phase;
                r.frames(1, vec![key(egui::Key::ArrowUp, true, m)]);
                r.frames(1, vec![key(egui::Key::ArrowUp, false, m)]);
                assert!(r.app.wheels[side].phase < was);
            }
        }
    }

    #[test]
    fn left_drag_on_the_wheel_turns_and_never_presses_the_rim() {
        let mut r = Rig::new();
        r.app.deliver(PcInput::Key(Key::Digit(1)), r.t);
        r.app.deliver(PcInput::Key(Key::Digit(2)), r.t);
        r.frames(2, vec![]);
        let before = r.app.device().view().cursor;
        // Up = Turn(+1) = cursor left in the Calculator: 3 detents (74° round the disc), held 1 s.
        r.drag_wheel(-37.0, 20);
        let after = r.app.device().view().cursor;
        assert!(after < before, "up moves the cursor left");
        assert!(!r.menu(), "a long drag never opens the menu");
        assert!(!r.app.wheel_held());
        let log = format!("{:?}", r.app.last_gesture());
        assert!(
            !log.contains("LongPress") && !log.contains("Click"),
            "{log}"
        );
        // Down = Turn(-1): the cursor moves back right.
        r.drag_wheel(25.0, 1);
        assert!(r.app.device().view().cursor > after);
    }

    #[test]
    fn push_button_stays_down_through_a_long_hold_and_wobble() {
        let mut r = Rig::new();
        let c = r.rim_c();
        r.ptr(c, None);
        r.ptr(c, Some(true));
        r.frames(30, vec![]); // 1.5 s, past egui's 0.8 s click timeout
        assert!(r.app.wheel_held());
        assert!(r.menu());
        r.ptr(c + Vec2::new(8.0, 3.0), None); // wobble past egui's 6 px click slop
        r.frames(2, vec![]);
        assert!(r.app.wheel_held());
        r.ptr(c + Vec2::new(40.0, 40.0), Some(false)); // released outside the button
        assert!(!r.app.wheel_held());
    }

    #[test]
    fn push_button_focus_loss_releases_until_mouse_up() {
        let mut r = Rig::new();
        let c = r.rim_c();
        r.ptr(c, None);
        r.ptr(c, Some(true));
        r.frames(2, vec![]);
        assert!(r.app.wheel_held());
        r.frames(1, vec![Event::WindowFocused(false)]);
        r.frames(3, vec![]);
        assert!(!r.app.wheel_held(), "released and not pressed again");
        r.ptr(c, Some(false));
        r.ptr(c, Some(true));
        assert!(r.app.wheel_held(), "a new press works");
    }

    #[test]
    fn push_button_corner_outside_the_circle_does_nothing() {
        let mut r = Rig::new();
        let corner = r.rim_c() + Vec2::splat(23.0);
        r.ptr(corner, None);
        r.ptr(corner, Some(true));
        r.frames(14, vec![]);
        assert!(!r.app.wheel_held());
        assert!(!r.menu());
        r.ptr(corner, Some(false));
    }

    #[test]
    fn tab_held_with_a_wheel_drag_keeps_the_rim_down() {
        let mut r = Rig::new();
        r.frames(1, vec![r.tab(true)]);
        r.drag_wheel(-25.0, 1);
        assert!(r.app.wheel_held());
        r.frames(1, vec![r.tab(false)]);
        r.frames(8, vec![]);
        assert!(!r.app.wheel_held());
    }

    /// How many rows below the Calculator Preferences sits in the menu (the baked apps come
    /// first, so the count changes when one is added).
    fn prefs_row(app: &CalcSimApp) -> usize {
        mem::scoped(|| {
            app.device()
                .shell()
                .app_ids()
                .iter()
                .position(|a| *a == calc_core::app::AppId::PREFERENCES)
                .expect("Preferences is in the menu")
        })
    }

    #[test]
    fn push_button_clicks_and_holds_through_the_recognizer() {
        let mut r = Rig::new();
        r.push(14); // hold > 600 ms: menu
        assert!(r.menu());
        // Drag down one detent per row (past the baked apps): focus moves to Preferences; a click
        // on the push button launches it.
        for _ in 0..prefs_row(&r.app) {
            r.drag_wheel(13.0, 1);
        }
        r.push(2);
        assert!(!r.menu());
        assert_eq!(r.app_id(), "system/preferences");
        // Back to the menu; dragging up (Turn(+1)) moves the focus up, so the click launches the
        // Calculator again.
        r.push(14);
        assert!(r.menu());
        r.drag_wheel(-13.0, 1);
        r.push(2);
        assert!(!r.menu());
        assert_ne!(r.app_id(), "system/preferences");
    }

    #[test]
    fn turn_and_click_launch_about_and_preferences() {
        let up = |k| Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut r = Rig::new();
        r.hold(14); // long press: menu, focus on Calculator
        assert!(r.menu());
        // Down arrow = Turn(-1): focus moves down one row each, past the baked apps to
        // Preferences.
        for _ in 0..prefs_row(&r.app) {
            r.frames(1, vec![up(egui::Key::ArrowDown)]);
        }
        r.click();
        assert!(!r.menu());
        assert_eq!(r.app_id(), "system/preferences");
        // Back to the menu, two rows down from Calculator is About; Preferences is focused.
        r.hold(14);
        assert!(r.menu());
        r.frames(1, vec![up(egui::Key::ArrowDown)]);
        r.click();
        assert_eq!(r.app_id(), "system/about");
        // Mouse-wheel scroll over the screen turns too (up = Turn(+1)): menu, focus up to Prefs.
        r.hold(14);
        // (`frame_ui` routes MouseWheel events here when the pointer is over the screen.)
        let now = r.t;
        assert_eq!(r.app.scroll_wheel(egui::MouseWheelUnit::Line, 1.0, now), 1);
        r.frames(2, vec![]);
        r.click();
        assert_eq!(r.app_id(), "system/preferences");
    }

    #[test]
    fn preferences_line_style_survives_a_power_cycle() {
        use calc_core::view::PREF_MENU_LINE_STYLE;
        let key = |k| Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut r = Rig::new();
        r.hold(14);
        for _ in 0..prefs_row(&r.app) {
            r.frames(1, vec![key(egui::Key::ArrowDown)]);
        }
        r.click(); // Preferences
        r.click(); // the Menu Line Style row: its options
        r.frames(1, vec![key(egui::Key::ArrowDown)]); // next style
        r.click(); // keep it
        let saved = r.app.device().prefs().get(PREF_MENU_LINE_STYLE).copied();
        assert!(saved.is_some_and(|s| s != 0), "{saved:?}");
        r.app.power_cycle();
        assert_eq!(
            r.app.device().prefs().get(PREF_MENU_LINE_STYLE).copied(),
            saved
        );
        // The menu opens in the saved style.
        r.app.dev.gesture(Gesture::LongPress);
        match r.app.device().shell_view() {
            calc_core::view::ShellView::Transition { to, .. } => {
                let calc_core::view::ShellView::Menu(m) = *to else {
                    panic!("menu expected")
                };
                assert_eq!(Some(m.line_style.index()), saved);
            }
            calc_core::view::ShellView::Menu(m) => assert_eq!(Some(m.line_style.index()), saved),
            _ => panic!("the menu is opening"),
        }
    }

    #[test]
    fn double_click_cycles_the_result_view_in_the_calculator() {
        let mut r = Rig::new();
        let enter = Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        r.frames(1, vec![Event::Text("(/ 1 3)".into()), enter]);
        r.frames(2, vec![]);
        let before = r.app.device().view().view_mode;
        // Two quick clicks inside the 300 ms window.
        r.frames(1, vec![r.tab(true)]);
        r.frames(1, vec![r.tab(false)]);
        r.frames(1, vec![r.tab(true)]);
        r.frames(1, vec![r.tab(false)]);
        r.frames(10, vec![]);
        assert_eq!(
            r.app.last_gesture().map(|g| g.0.as_str()),
            Some("DoubleClick")
        );
        assert_ne!(r.app.device().view().view_mode, before);
        assert!(!r.menu());
    }

    #[test]
    fn arrows_move_the_cursor_and_recall_history_as_before() {
        let key = |k| Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut r = Rig::new();
        r.frames(1, vec![Event::Text("123".into())]);
        r.frames(1, vec![key(egui::Key::ArrowLeft)]);
        r.frames(1, vec![key(egui::Key::ArrowRight)]);
        r.frames(1, vec![Event::Text("9".into())]);
        assert_eq!(r.app.device().view().buffer, "1239", "Right undid Left");
        r.frames(1, vec![key(egui::Key::ArrowLeft)]);
        r.frames(1, vec![Event::Text("7".into())]);
        assert_eq!(r.app.device().view().buffer, "12379", "Left = cursor left");
        // Up = Turn(+1) = older history.
        let mut r = Rig::new();
        r.frames(
            1,
            vec![Event::Text("(+ 1 1)".into()), key(egui::Key::Enter)],
        );
        // Enter was released (a second press is not an OS repeat).
        let enter_up = Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        r.frames(1, vec![enter_up]);
        r.frames(
            1,
            vec![Event::Text("(* 2 3)".into()), key(egui::Key::Enter)],
        );
        let t = r.t;
        r.app.deliver(PcInput::Key(Key::Shift), t);
        r.app.deliver(PcInput::Key(Key::C), t); // AC: an empty entry
        r.frames(1, vec![key(egui::Key::ArrowUp)]);
        let recalled = |r: &Rig| {
            let v = r.app.device().view();
            v.history_pos.map(|p| v.history[p].input.to_string())
        };
        assert_eq!(recalled(&r).as_deref(), Some("(* 2 3)"), "first Up: newest");
        r.frames(1, vec![key(egui::Key::ArrowUp)]);
        assert_eq!(recalled(&r).as_deref(), Some("(+ 1 1)"), "second Up: older");
    }

    #[test]
    fn the_sim_reports_its_own_device_info() {
        use calc_core::Services;
        let mut svc = r_services();
        let i = svc.device_info();
        assert_eq!(i.model, "Pocket (sim)");
        assert_eq!(i.firmware_version, env!("CARGO_PKG_VERSION"));
        assert!(!i.build_hash.is_empty());
        assert_eq!(i.installed_apps, 6, "the cartridge apps (CADR-0092), Plot, Steps and Beam (WS-CL-22, WS-CL-23, WS-CL-26)");
    }

    fn r_services() -> calc_device::sim::SharedServices {
        // The sim's device facts live in the shared handle: read them the way About does.
        let app = CalcSimApp::new();
        app.device().services()
    }

    #[test]
    fn prefs_text_round_trips() {
        let mut p = std::collections::BTreeMap::new();
        p.insert("menu_line_style".to_string(), 3);
        assert_eq!(parse_prefs(&format_prefs(&p)), p);
        assert!(parse_prefs("junk\nx=notanumber\n").is_empty());
    }

    #[test]
    fn animating_frames_repaint_and_idle_does_not() {
        let mut r = Rig::new();
        r.frames(40, vec![]);
        assert!(!r.app.device().animating(), "idle calculator");
        r.frames(1, vec![r.tab(true)]);
        assert!(r.app.device().animating(), "rim held");
    }

    #[test]
    fn frames_run_and_enter_does_not_double_tap() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key_ev(egui::Key::Tab, false)]);
        frame(&ctx, &mut app, vec![Event::Text("1".into())]);
        frame(&ctx, &mut app, vec![key_ev(egui::Key::Enter, false)]);
        assert_eq!(app.device().view().history.len(), 1);
        assert_eq!(app.device().view().history[0].output_line(), "=> 1");
    }

    // ---- embed mode (EMB1-T2) ------------------------------------------------------------------

    /// The `type` (and event `name` / error `code`) of each message, to compare orders.
    fn kinds(msgs: &[SimMsg]) -> Vec<String> {
        msgs.iter()
            .map(|m| {
                let v = m.to_val();
                let ty = v.get("type").and_then(|x| x.as_str()).unwrap().to_string();
                match v.get("name").or(v.get("code")).and_then(|x| x.as_str()) {
                    Some(n) => format!("{ty}:{n}"),
                    None => ty,
                }
            })
            .collect()
    }

    fn hello_body(json: &str) -> Envelope {
        let v = crate::embed::Val::parse_json(json).expect("test JSON");
        crate::embed::parse(&v).unwrap().unwrap()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn run_secs(ctx: &egui::Context, app: &mut CalcSimApp, t: &mut f64, secs: f64) {
        let end = *t + secs;
        while *t < end {
            frame_sized(ctx, app, *t, 1400.0, vec![]);
            *t += 0.05;
        }
    }

    /// An embed-mode app that has run 3 s of frames (the boot animation) with its host attached.
    fn embed_rig() -> (egui::Context, CalcSimApp, f64) {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new_embed(true);
        app.embed_inbox().borrow_mut().push_back(EmbedIn::Attach);
        let mut t = 0.0;
        while t < 3.0 {
            frame_sized(&ctx, &mut app, t, 1400.0, vec![]);
            t += 0.05;
        }
        app.take_embed_out();
        (ctx, app, t)
    }

    #[test]
    fn embed_frame_puts_immediate_replies_first_then_the_polls_output() {
        let (ctx, mut app, t) = embed_rig();
        // Two messages that arrived between frames: a refusal at arrival (the glue queues it),
        // an immediate refusal from `embed_apply`, and a press that plays in this frame's poll.
        {
            let inbox = app.embed_inbox();
            let mut q = inbox.borrow_mut();
            q.push_back(EmbedIn::Refuse(Refusal {
                id: Some(7.0),
                code: crate::embed::ErrorCode::BadMessage,
                message: "x".into(),
            }));
            q.push_back(EmbedIn::Msg(hello_body(
                r#"{"plisp":"embed","v":1,"type":"config","id":1,"panel":"crt"}"#,
            )));
            q.push_back(EmbedIn::Msg(hello_body(
                r#"{"plisp":"embed","v":1,"type":"press","id":2,"gap_ms":0,"keys":["Digit1"]}"#,
            )));
        }
        frame_sized(&ctx, &mut app, t, 1400.0, vec![]);
        let out = app.take_embed_out();
        // The immediate replies, in arrival order, then the frame's ordered output: events, one
        // screen (the key's effect), then the ack (design §4 "Order").
        assert_eq!(
            kinds(&out),
            [
                "error:bad-message",
                "error:unknown-panel",
                "event:first-key",
                "screen",
                "ack"
            ],
            "{out:?}"
        );
        assert!(app.take_embed_out().is_empty(), "taken once");
        // The screen the poll reported is the one the key made (the buffer shows the `1`).
        let screen = out
            .iter()
            .find(|m| matches!(m, SimMsg::Screen { .. }))
            .unwrap();
        let SimMsg::Screen { line1, line2, .. } = screen else {
            unreachable!()
        };
        assert!(
            line1.contains('1') || line2.contains('1'),
            "{line1:?} {line2:?}"
        );
    }

    #[test]
    fn embed_poll_runs_after_the_frames_device_turn() {
        // A wheel turn is batched until `end_frame`; the script's own turn calls `end_frame`
        // too. The `screen` of the frame in which a script's key is applied already shows it, and
        // the `ack` never comes before that `screen`.
        let (ctx, mut app, t) = embed_rig();
        app.embed_inbox().borrow_mut().push_back(EmbedIn::Msg(hello_body(
            r#"{"plisp":"embed","v":1,"type":"press","id":3,"gap_ms":0,"keys":["Digit2","Digit3"]}"#,
        )));
        frame_sized(&ctx, &mut app, t, 1400.0, vec![]);
        let k = kinds(&app.take_embed_out());
        let (s, a) = (
            k.iter().position(|x| x == "screen").unwrap(),
            k.iter().position(|x| x == "ack").unwrap(),
        );
        assert!(s < a, "{k:?}");
    }

    #[test]
    fn embed_output_queue_keeps_acks_and_the_newest_screen() {
        let mut app = CalcSimApp::new_embed(true);
        let ev = |i: usize| {
            SimMsg::Event(crate::embed::Event::LessonStart {
                lesson: format!("L{i}"),
            })
        };
        let screen = |s: &str| SimMsg::Screen {
            line1: s.into(),
            line2: String::new(),
            off: false,
        };
        let mut msgs = vec![SimMsg::Ack { id: 1.0 }, screen("old")];
        msgs.extend((0..300).map(ev));
        msgs.push(SimMsg::Ack { id: 2.0 });
        msgs.push(screen("new"));
        app.embed_push_out(msgs);
        let out = app.take_embed_out();
        assert!(out.len() <= EMBED_OUT_MAX, "{}", out.len());
        let acks: Vec<f64> = out
            .iter()
            .filter_map(|m| match m {
                SimMsg::Ack { id } => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(acks, [1.0, 2.0], "acks are never dropped");
        assert!(out.contains(&screen("new")), "the newest screen stays");
        // The oldest events went first: the newest event is kept, the oldest is not.
        assert!(out.contains(&ev(299)));
        assert!(!out.contains(&ev(0)));
        // Nothing but acks to drop: they all stay, past the cap.
        let mut app = CalcSimApp::new_embed(true);
        app.embed_push_out((0..300).map(|i| SimMsg::Ack { id: i as f64 }).collect());
        assert_eq!(app.take_embed_out().len(), 300);
    }

    // The native store hook counts writes; the wasm one writes `localStorage`.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn embed_mode_writes_no_store_after_a_reset() {
        let run = |embed: bool| {
            persist::WRITES.with(|w| w.set(0));
            power::persist::WRITES.with(|w| w.set(0));
            let ctx = egui::Context::default();
            let mut app = if embed {
                CalcSimApp::new_embed(true)
            } else {
                CalcSimApp::new()
            };
            app.embed_inbox().borrow_mut().push_back(EmbedIn::Attach);
            let mut t = 0.0;
            // A form evaluates and the idle save follows; then the host resets (empty store, cold
            // boot); then more frames.
            run_secs(&ctx, &mut app, &mut t, 3.0);
            app.inject_str("(+ 1 1)", t);
            app.deliver(PcInput::Key(Key::Eq), t);
            run_secs(&ctx, &mut app, &mut t, 8.0);
            app.embed_inbox()
                .borrow_mut()
                .push_back(EmbedIn::Msg(hello_body(
                    r#"{"plisp":"embed","v":1,"type":"reset"}"#,
                )));
            // A battery change (plug in), which only `persist()` would write.
            app.toggle_plugged();
            run_secs(&ctx, &mut app, &mut t, 8.0);
            (
                persist::WRITES.with(|w| w.get()),
                power::persist::WRITES.with(|w| w.get()),
            )
        };
        let (store, battery) = run(false);
        assert!(
            store > 0,
            "control: the plain sim writes its store in this scenario"
        );
        assert!(battery > 0, "control: and its battery");
        assert_eq!(run(true), (0, 0), "the embed writes nothing");
    }

    #[test]
    fn the_inbox_keeps_at_most_256_messages_and_counts_the_drops() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new_embed(true);
        let inbox = app.embed_inbox();
        // The listener's way in: `admit`, then push. 300 hellos while no frame runs.
        for _ in 0..300 {
            let mut q = inbox.borrow_mut();
            if q.admit(1) {
                q.push_back(EmbedIn::Msg(hello_body(
                    r#"{"plisp":"embed","v":1,"type":"hello"}"#,
                )));
            }
        }
        assert_eq!(inbox.borrow().len(), EMBED_IN_MAX);
        assert_eq!(inbox.borrow().dropped, 300 - EMBED_IN_MAX);
        // A first message needs room for its `Attach` too: with 255 queued, it is dropped whole.
        inbox.borrow_mut().pop_front();
        assert!(!inbox.borrow_mut().admit(2));
        assert_eq!(inbox.borrow().dropped, 300 - EMBED_IN_MAX + 1);
        // Only the kept ones are applied: one `ready` each, none for the dropped.
        frame_sized(&ctx, &mut app, 0.0, 1400.0, vec![]);
        assert!(inbox.borrow().is_empty());
        let readies = app
            .take_embed_out()
            .iter()
            .filter(|m| matches!(m, SimMsg::Ready { .. }))
            .count();
        assert_eq!(readies, EMBED_IN_MAX - 1);
    }

    #[test]
    fn the_embed_face_has_no_debug_panel_and_can_hide_its_keys() {
        let mut app = CalcSimApp::new_embed(false);
        assert!(app.embed_mode());
        assert!(!app.embed_keys_visible(), "?keys=0");
        // The host can ask for the keypad back, and away again (`config.keypad`).
        app.embed_inbox()
            .borrow_mut()
            .push_back(EmbedIn::Msg(hello_body(
                r#"{"plisp":"embed","v":1,"type":"config","keypad":true}"#,
            )));
        let ctx = egui::Context::default();
        frame_sized(&ctx, &mut app, 0.0, 1400.0, vec![]);
        assert!(app.embed_keys_visible());
        // The plain sim is not the embed.
        assert!(!CalcSimApp::new().embed_mode());
        // With the keys hidden the face is the screen alone.
        assert!(face_size(false).y < face_size(true).y);
        let mut hidden = CalcSimApp::new_embed(false);
        frame_sized(&ctx, &mut hidden, 0.0, 1400.0, vec![]);
        assert!(hidden.wheels[RIGHT].rect.is_none() && hidden.wheels[RIGHT].rim_rect.is_none());
    }

    #[test]
    fn a_cramped_frame_shows_the_screen_alone_and_the_view_overrides_it() {
        let mut app = CalcSimApp::new_embed(true);
        // The site's boxes have the face's shape (web face-size.mjs): h is given at the old
        // 672 x 698 face and follows the face's height (the shell's, rev 2 taller).
        let cramped = |app: &mut CalcSimApp, w: f32, h: f32| {
            let f = face_size(true);
            let h = if h > w * 0.75 { h * (f.y / f.x) / (698.0 / 672.0) } else { h };
            app.note_cramped((w / f.x).min(h / f.y));
            app.embed_screen_view()
        };
        assert!(!cramped(&mut app, 420.0, 436.0), "the home page");
        assert!(
            !cramped(&mut app, 288.0, 299.0),
            "a 320 px phone keeps its keys"
        );
        assert!(cramped(&mut app, 400.0, 225.0), "a wide, short chat embed");
        assert!(cramped(&mut app, 280.0, 285.0), "no flicker at the edge");
        assert!(!cramped(&mut app, 300.0, 312.0));
        cramped(&mut app, 200.0, 100.0);
        assert_eq!(
            app.embed_face(),
            face_size(true),
            "ready.face stays the device's"
        );
        app.set_embed_view(EmbedView::Face);
        assert!(!app.embed_screen_view() && app.embed_keys_visible());
        app.set_embed_view(EmbedView::Screen);
        assert!(app.embed_screen_view() && !app.embed_keys_visible());
        assert_eq!(app.embed_face(), face_size(false));
        // A host that draws its own keys is not the screen view: taps on the screen do nothing.
        let mut own = CalcSimApp::new_embed(false);
        own.set_embed_view(EmbedView::Screen);
        assert!(!own.embed_screen_view());
        // The plain sim never is.
        let mut plain = CalcSimApp::new();
        plain.set_embed_view(EmbedView::Screen);
        assert!(!plain.embed_screen_view() && plain.embed_keys_visible());
        assert_eq!(EmbedView::from_param(Some("screen")), EmbedView::Screen);
        assert_eq!(EmbedView::from_param(Some("face")), EmbedView::Face);
        assert_eq!(EmbedView::from_param(Some("nope")), EmbedView::Auto);
        assert_eq!(EmbedView::from_param(None), EmbedView::Auto);
    }

    /// The lone screen: a tap is a wheel click, a swipe turns, a hold opens the menu.
    #[test]
    fn the_lone_screen_takes_taps_swipes_and_holds() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new_embed(true);
        app.set_embed_view(EmbedView::Screen);
        let mut t = 0.0;
        let mut step = |app: &mut CalcSimApp, n: usize, ev: Vec<Event>| {
            let mut ev = Some(ev);
            for _ in 0..n {
                frame_sized(&ctx, app, t, 600.0, ev.take().unwrap_or_default());
                t += 0.05;
            }
        };
        step(&mut app, 60, vec![]);
        let at = app.screen_rect.expect("a screen").center();
        let press = |pos: egui::Pos2, pressed: bool| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        let menu = |app: &CalcSimApp| mem::scoped(|| app.device().shell().menu_open());
        // The half that is touched is the wheel (CADR-0106): the left half opens the left menu.
        for (side, dx) in [(Side::Left, -40.0), (Side::Right, 40.0)] {
            let at = at + Vec2::new(dx, 0.0);
            for open in [true, false] {
                step(&mut app, 1, vec![Event::PointerMoved(at)]);
                step(&mut app, 1, press(at, true));
                step(&mut app, 30, vec![]);
                step(&mut app, 1, press(at, false));
                step(&mut app, 10, vec![]);
                assert_eq!(menu_side(&app), open.then_some(side));
            }
        }
        // A hold opens the menu, and letting go leaves it open.
        step(&mut app, 1, vec![Event::PointerMoved(at)]);
        step(&mut app, 1, press(at, true));
        step(&mut app, 30, vec![]);
        assert!(menu(&app), "a long press opens the menu");
        step(&mut app, 1, press(at, false));
        step(&mut app, 10, vec![]);
        assert!(menu(&app) && !app.wheel_held());
        // A swipe down does not click: the menu is still open, on another row.
        step(&mut app, 1, press(at, true));
        for i in 1..=4 {
            let p = at + Vec2::new(0.0, 15.0 * i as f32);
            step(&mut app, 1, vec![Event::PointerMoved(p)]);
        }
        step(&mut app, 1, press(at + Vec2::new(0.0, 60.0), false));
        step(&mut app, 8, vec![]);
        assert!(menu(&app) && !app.wheel_held(), "a swipe is not a click");
        // A tap clicks: the focused app launches, so the menu closes.
        step(&mut app, 1, press(at, true));
        step(&mut app, 1, press(at, false));
        step(&mut app, 12, vec![]);
        assert!(!menu(&app), "a tap launched the focused row");
        assert!(!app.wheel_held());
        assert_ne!(
            mem::scoped(|| app.device().shell().current_id()),
            calc_core::app::AppId::CALCULATOR,
            "the swipe moved the focus off the Calculator"
        );
    }

    /// A press on the lone screen that the view (or the window's focus) ends leaves no click behind.
    #[test]
    fn a_touch_that_the_view_or_focus_ends_leaves_no_click() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new_embed(true);
        app.set_embed_view(EmbedView::Screen);
        let mut t = 0.0;
        let mut step = |app: &mut CalcSimApp, n: usize, ev: Vec<Event>| {
            let mut ev = Some(ev);
            for _ in 0..n {
                frame_sized(&ctx, app, t, 600.0, ev.take().unwrap_or_default());
                t += 0.05;
            }
        };
        step(&mut app, 60, vec![]);
        let at = app.screen_rect.expect("a screen").center();
        let press = |pressed: bool| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let menu = |app: &CalcSimApp| mem::scoped(|| app.device().shell().menu_open());
        step(&mut app, 2, vec![Event::PointerMoved(at), press(true)]);
        app.set_embed_view(EmbedView::Face);
        step(&mut app, 2, vec![]);
        step(&mut app, 2, vec![press(false)]);
        app.set_embed_view(EmbedView::Screen);
        step(&mut app, 3, vec![]);
        assert!(!app.wheel_held(), "no phantom click");
        // A hold, then the window loses focus: the switch opens and stays open while the button
        // is still down.
        step(&mut app, 8, vec![press(true)]);
        assert!(app.wheel_held(), "held");
        step(&mut app, 1, vec![Event::WindowFocused(false)]);
        step(&mut app, 20, vec![]);
        assert!(!app.wheel_held(), "the lost press does not come back");
        assert!(!menu(&app));
        step(&mut app, 2, vec![press(false)]);
        // A press and its release in one frame is still a tap.
        step(
            &mut app,
            1,
            vec![Event::WindowFocused(true), Event::PointerMoved(at)],
        );
        step(&mut app, 1, vec![press(true), press(false)]);
        assert!(app.wheel_held(), "a one-frame tap clicks");
        step(&mut app, 4, vec![]);
        assert!(!app.wheel_held());
    }

    /// A finger, as eframe's web backend reports it: the touch, the move and the press in one frame.
    #[test]
    fn a_finger_held_on_the_lone_screen_opens_the_menu() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new_embed(true);
        app.set_embed_view(EmbedView::Screen);
        let mut t = 0.0;
        let mut step = |app: &mut CalcSimApp, n: usize, ev: Vec<Event>| {
            let mut ev = Some(ev);
            for _ in 0..n {
                frame_sized(&ctx, app, t, 600.0, ev.take().unwrap_or_default());
                t += 0.016;
            }
        };
        step(&mut app, 200, vec![]);
        let pos = app.screen_rect.expect("a screen").center();
        let finger = |phase| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(1),
            phase,
            pos,
            force: None,
        };
        let press = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        step(
            &mut app,
            1,
            vec![
                finger(egui::TouchPhase::Start),
                Event::PointerMoved(pos),
                press(true),
            ],
        );
        step(&mut app, 90, vec![]);
        assert!(mem::scoped(|| app.device().shell().menu_open()));
        step(
            &mut app,
            1,
            vec![
                finger(egui::TouchPhase::End),
                press(false),
                Event::PointerGone,
            ],
        );
        step(&mut app, 10, vec![]);
        assert!(!app.wheel_held());
        assert!(mem::scoped(|| app.device().shell().menu_open()));
    }

    // ---- WHL1: the face-on wheel ----------------------------------------------------------

    #[test]
    fn the_wheel_arrows_fade_once_the_wheel_is_learned() {
        let mut r = Rig::new();
        r.app.start_wheel_hints(WheelHints::Auto);
        r.frames(2, vec![]);
        assert!(r.app.wheel_hint_alpha < 0.5, "none in the first frame");
        r.frames(100, vec![]);
        assert_eq!(r.app.wheel_hint_alpha, 1.0, "faded in");
        let turn = |r: &mut Rig| {
            r.app.deliver(PcInput::Encoder(EncoderEvent::Cw), r.t);
            r.app.deliver(PcInput::Encoder(EncoderEvent::Cw), r.t); // the same turn
            r.frames(40, vec![]);
        };
        for _ in 0..4 {
            turn(&mut r);
        }
        assert_eq!(
            r.app.wheel_turns, 0,
            "a turn that does nothing teaches nothing"
        );
        r.app.deliver(PcInput::Key(Key::Digit(7)), r.t);
        r.app.deliver(PcInput::Key(Key::Eq), r.t);
        r.frames(2, vec![]);
        turn(&mut r);
        turn(&mut r);
        assert_eq!((r.app.wheel_turns, r.app.wheel_hint_alpha), (2, 1.0));
        turn(&mut r);
        r.frames(100, vec![]);
        assert_eq!((r.app.wheel_turns, r.app.wheel_hint_alpha), (3, 0.0));
        r.app.set_wheel_hints(WheelHints::Show);
        r.frames(100, vec![]);
        assert_eq!(r.app.wheel_hint_alpha, 1.0);
    }

    #[test]
    fn the_wheel_arrows_light_when_turning_does_something() {
        // the maintainer's rule: in the Calculator, when the menu is open or there is history to
        // scroll; in every other app, always.
        let mut r = Rig::new();
        assert!(!r.app.wheel_active(), "a fresh Calculator: gray");
        r.app.deliver(PcInput::Key(Key::Digit(7)), r.t);
        r.frames(2, vec![]);
        assert!(!r.app.wheel_active(), "typing alone does not light it");
        r.app.deliver(PcInput::Key(Key::Eq), r.t);
        r.frames(2, vec![]);
        assert!(r.app.wheel_active(), "a history entry to scroll to");

        let mut m = Rig::new();
        m.push(14); // hold the centre button: the menu
        assert!(m.menu());
        assert!(m.app.wheel_active(), "the menu is open");
        // Preferences (another app, past the baked apps): always on, with no history.
        for _ in 0..prefs_row(&m.app) {
            m.drag_wheel(13.0, 1);
        }
        m.push(2);
        assert_eq!(m.app_id(), "system/preferences");
        assert!(m.app.wheel_active(), "another app: always on");
    }

    #[test]
    fn dragging_around_the_disc_turns_one_detent_per_24_degrees() {
        let mut r = Rig::new();
        r.app.deliver(PcInput::Key(Key::Digit(1)), r.t);
        r.app.deliver(PcInput::Key(Key::Digit(2)), r.t);
        r.app.deliver(PcInput::Key(Key::Digit(3)), r.t);
        r.frames(2, vec![]);
        let before = r.app.device().view().cursor;
        // The disc's centre is the press button's centre. Go round the right side, from 20°
        // below the horizontal to 70° above it (90° up, on screen anticlockwise): Turn(+1) x3,
        // the cursor moves left.
        // Face v2: a swipe up the wheel's strip worth 90 degrees of rim, from below the wheel.
        r.drag_wheel_deg(-90.0 + 1.0, 70.0, 0);
        r.frames(8, vec![]);
        let after = r.app.device().view().cursor;
        assert_eq!(
            before - after,
            3,
            "90° is 3 detents up: cursor {before} -> {after}"
        );
        assert!(
            !r.menu() && !r.app.wheel_held(),
            "a turn never presses the wheel"
        );
    }

    #[test]
    fn the_wheel_strip_is_forgiving_a_tap_does_nothing_and_a_swipe_from_above_turns() {
        // the maintainer, 2026-11-22: aim above the wheel and swipe down (or below and swipe up).
        let mut r = Rig::new();
        r.frames(2, vec![]);
        let strip = r.app.wheels[RIGHT].rect.unwrap();
        let p = egui::pos2(strip.min.x + 20.0, strip.center().y - WHEEL_R * 1.5); // above the disc
        r.ptr(p, None);
        r.ptr(p, Some(true));
        r.ptr(p, Some(false));
        r.frames(4, vec![]);
        assert_eq!(
            r.app.wheels[RIGHT].phase, 0.0,
            "a tap in the strip turns nothing"
        );
        assert!(!r.menu());
        // A swipe down from above the disc turns it (clockwise: wheel_phase goes up).
        r.drag_wheel_deg(60.0, -WHEEL_R * 1.5, 0);
        assert!(
            r.app.wheels[RIGHT].phase > 0.0,
            "a swipe from above turns the wheel"
        );
    }

    #[test]
    fn a_press_on_the_centre_button_is_a_press_not_a_turn() {
        // A turn moves `wheel_phase` (one step per detent); a click does not. (The click itself
        // acts in the Calculator: it jumps the cursor, so the cursor is no measure here.)
        let mut r = Rig::new();
        let c = r.rim_c();
        r.ptr(c, None);
        r.ptr(c, Some(true));
        // A small slip while pressing must not turn the wheel.
        r.ptr(c + Vec2::new(3.0, 6.0), None);
        assert!(r.app.wheel_held(), "the centre button presses the wheel");
        r.ptr(c + Vec2::new(3.0, 6.0), Some(false));
        r.frames(8, vec![]);
        assert_eq!(r.app.wheels[RIGHT].phase, 0.0, "no detent from the button");
        let g = r
            .app
            .last_gesture()
            .map(|(g, _)| g.clone())
            .unwrap_or_default();
        assert_eq!(g, "Click", "the press is the wheel's click");
    }

    #[test]
    fn a_drag_straight_across_the_centre_turns_nothing() {
        // WHL1 review, MINOR 2: through the centre the angle swings by 180° (about 7 detents).
        // The button's dead zone forgets the angle and takes it again where the pointer leaves.
        let mut r = Rig::new();
        let c = r.rim_c();
        let rad = r.app.wheels[RIGHT].rect.unwrap().max.x - c.x;
        let at = |x: f32| c + Vec2::new(x * rad, 0.0);
        r.ptr(at(0.8), None);
        r.ptr(at(0.8), Some(true));
        for x in [0.6, 0.4, 0.1, -0.1, -0.3] {
            r.ptr(at(x), None);
        }
        r.ptr(at(-0.3), Some(false));
        r.frames(8, vec![]);
        assert_eq!(
            r.app.wheels[RIGHT].phase, 0.0,
            "no detent from crossing the centre"
        );
        assert!(!r.app.wheel_held(), "and no press");
    }

    #[test]
    fn a_nan_wheel_clip_is_refused() {
        let mut app = CalcSimApp::new();
        app.set_wheel_clip(f32::NAN);
        assert_eq!(
            app.wheel_clip, WHEEL_CLIP,
            "?wheelclip=nan keeps the default"
        );
        app.set_wheel_clip(-1.0);
        assert_eq!(app.wheel_clip, 0.0);
    }

    #[test]
    fn a_native_window_is_painted_in_the_theme_like_the_site() {
        // the maintainer, 2026-12-01: the native window should look like the web one. Natively the
        // embed (the `plisp` window) has no host page: it clears to the theme's `--bg` and leaves
        // room round the face; egui's widgets take the theme in dark mode.
        let mut app = CalcSimApp::new_embed(true);
        let coal = crate::theme::by_id("coal").unwrap();
        app.set_theme(coal);
        assert!(!app.page_shows_through());
        assert_eq!(app.window_pad(), NATIVE_PAD);
        let v = theme_visuals(coal);
        assert_eq!(
            eframe::App::clear_color(&app, &v),
            rgb(coal.bg).to_normalized_gamma_f32()
        );
        assert!(v.dark_mode);
        assert_eq!(v.panel_fill, rgb(coal.bg));
        assert_eq!(v.widgets.inactive.bg_fill, rgb(coal.key_num));
        assert_eq!(v.selection.stroke.color, rgb(coal.accent));
        let ctx = egui::Context::default();
        ctx.set_theme(egui::ThemePreference::Light);
        app.apply_theme_visuals(&ctx);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        assert_eq!(
            ctx.style_of(egui::Theme::Dark).visuals.panel_fill,
            rgb(coal.bg)
        );
    }

    #[test]
    fn the_theme_comes_from_the_flag_and_colours_the_keys_by_kind() {
        let args = |s: &[&str]| s.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(theme_arg(&args(&["--theme", "coal"])), Some("coal"));
        assert_eq!(
            theme_arg(&args(&["--other", "x", "--theme=ocean"])),
            Some("ocean")
        );
        assert_eq!(theme_arg(&args(&["--theme"])), None);
        assert_eq!(theme_arg(&args(&[])), None);
        // Every app starts in the site's default, Neon Arcade.
        assert_eq!(CalcSimApp::new().theme().id, "vapor-arcade");
        assert_eq!(CalcSimApp::new_embed(true).theme().id, "vapor-arcade");
        // The site's classes: `=` is the accent with accent ink, SHIFT has a gold legend, and a
        // pressed key is `--key-down` (`=` pressed is `--link`).
        let th = crate::theme::default_theme();
        assert_eq!(
            key_colours(th, key_kind(Key::Eq), false),
            (th.accent, th.accent_ink)
        );
        assert_eq!(key_colours(th, key_kind(Key::Eq), true).0, th.link);
        assert_eq!(
            key_colours(th, key_kind(Key::Shift), false),
            (th.key_shift, th.gold)
        );
        assert_eq!(
            key_colours(th, key_kind(Key::Digit(7)), false).0,
            th.key_num
        );
        assert_eq!(
            key_colours(th, key_kind(Key::Digit(7)), true).0,
            th.key_down
        );
        assert_eq!(key_colours(th, key_kind(Key::Open), false).0, th.key_paren);
        assert_eq!(key_colours(th, key_kind(Key::Div), false).0, th.key_op);
        assert_eq!(key_colours(th, key_kind(Key::Del), false).0, th.key_clear);
        assert_eq!(key_colours(th, key_kind(Key::Ans), false).0, th.key_fn);
    }

    #[test]
    fn the_body_holds_the_screen_and_keys_and_the_wheel_sticks_out() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        frame_sized(&ctx, &mut app, 0.0, 1400.0, vec![]);
        let screen = app.screen_rect.unwrap();
        let body = app.body_rect.expect("the calc face draws its body");
        // The screen is the shell's bezel, centred, inside the case (face v2: a thin rim).
        assert_eq!(screen, face::bezel(body));
        assert!(body.contains_rect(screen));
        assert!((screen.center().x - body.center().x).abs() < 0.5);
        // The body's right edge is the case edge the wheel comes out of, and the wheel's shown
        // part is right of it.
        let edge = body.max.x;
        assert!(app.wheels[RIGHT].rect.unwrap().min.x >= edge - 0.5);
        // The body is the shell's outline at the case's scale; the arc and the drop shadow fit in
        // the face's allocation.
        assert!((body.width() - face::BODY_W).abs() < 0.01);
        assert!((body.height() / body.width() - face::SHELL.h / face::SHELL.w).abs() < 1e-4);
        assert!(face::key(body, 4, 0).max.y < body.max.y);
        let total = face_size(true);
        assert!((body.min.y + total.y - (body.max.y + face::body_arc() + BODY_DROP)).abs() < 0.5);
        // Taller than wide, as a handheld (face v2: tighter keys), counting the case alone.
        assert!(
            body.height() + face::body_arc() > body.width(),
            "case {} x {}",
            body.width(),
            body.height()
        );
        // The case sits in the middle of the face's allocation: the wheel's room both sides.
        let area_l = body.min.x - WHEEL_SIDE;
        assert!(
            (area_l + total.x - WHEEL_SIDE - body.max.x).abs() < 0.5,
            "centred"
        );
        // The desktop window holds the face below the header (main.rs: 900 pt).
        assert!(total.y + 40.0 <= 900.0, "face {} pt tall", total.y);
        // The screen only (a host draws the keys): no body.
        assert!(face_size(false).x == FACE_W);
        let mut bare = CalcSimApp::new_embed(false);
        frame_sized(&ctx, &mut bare, 0.0, 1400.0, vec![]);
        assert!(bare.body_rect.is_none());
    }

    #[test]
    fn the_sites_face_size_is_the_sims() {
        // The site computes the face from the same shell (web/public/js/face.js, stamped into the
        // embed's double by web/scripts/face-size.mjs): the boxes it draws must fit this face.
        let src = include_str!("../../web/test/fake-embed/fake-embed.mjs");
        let at = src.find("export const FACE = [").expect("the double's FACE") + 21;
        let nums: Vec<f32> = src[at..at + src[at..].find(']').unwrap()]
            .split(',')
            .map(|n| n.trim().parse().unwrap())
            .collect();
        let f = face_size(true);
        assert!((nums[0] - f.x).abs() < 0.01 && (nums[1] - f.y).abs() < 0.01, "site {nums:?} vs sim {f:?}");
    }

    #[test]
    fn the_shells_keys_are_the_keymaps_keys_in_order() {
        // face::key(r, c) takes the shell's cap at r, c: the shell's list must be in KEYMAP's order.
        for f in key_faces() {
            let (r, c) = (f.pos.0 as usize, f.pos.1 as usize);
            let cap = face::KEY_CAPS[if r == 0 { c } else { 6 + (r - 1) * 5 + c }];
            assert_eq!(cap, f.primary, "key {r},{c}");
        }
        assert_eq!(key_faces().len(), face::KEYS.len());
    }

    #[test]
    fn the_number_keys_stay_comfortable_touch_targets_on_a_phone() {
        // the maintainer, 2026-11-22: narrow keys, but still good touch targets. On the home page a
        // phone gives the embed about 358 CSS px of width; a number key must stay 44 px wide.
        let zoom = 358.0 / face_size(true).x;
        let body = Rect::from_min_size(egui::Pos2::ZERO, face::body_size());
        let key = face::key(body, 1, 0);
        let key_w = key.width();
        assert!(
            key_w * zoom >= 44.0,
            "a number key is {} CSS px wide",
            key_w * zoom
        );
        assert!(
            key.height() * zoom >= 38.0,
            "and {} tall",
            key.height() * zoom
        );
    }

    #[test]
    fn the_case_outline_is_convex_with_its_arc_below_the_body() {
        for (w, h) in [(648.0f32, 700.0f32), (120.0, 90.0), (40.0, 40.0)] {
            let body = Rect::from_min_size(egui::pos2(10.0, 20.0), Vec2::new(w, h));
            let pts = body_outline(body, 18.0, face::body_arc());
            let n = pts.len();
            for i in 0..n {
                let (a, b, c) = (pts[i], pts[(i + 1) % n], pts[(i + 2) % n]);
                let cross = (b - a).x * (c - b).y - (b - a).y * (c - b).x;
                assert!(
                    cross >= -1e-3,
                    "{w}x{h}: a turn the wrong way at {i}: {cross}"
                );
            }
            let lowest = pts.iter().map(|p| p.y).fold(f32::MIN, f32::max);
            assert!(
                (lowest - (body.max.y + face::body_arc())).abs() < 1.0,
                "{w}x{h}: the arc's depth {lowest}"
            );
        }
    }

    #[test]
    fn the_wheel_and_its_arrows_fit_right_of_the_case_and_the_button_is_clear_of_the_screen() {
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        assert_eq!(app.wheel_clip, WHEEL_CLIP);
        frame_sized(&ctx, &mut app, 0.0, 1400.0, vec![]);
        let screen = app.screen_rect.unwrap();
        let body = app.body_rect.unwrap();
        let edge = body.max.x;
        // A third of the disc shows right of the case (the maintainer, 2026-11-22).
        let strip = app.wheels[RIGHT].rect.unwrap();
        let shown = Rect::from_min_max(
            strip.min,
            egui::pos2(strip.max.x - WHEEL_GRAB_EXTRA_W, strip.max.y),
        );
        assert!(
            (shown.width() - 2.0 * WHEEL_R / 3.0).abs() < 0.5,
            "shown {}",
            shown.width()
        );
        // The drag strip is tall (above and below the wheel) and never left of the case edge.
        assert!(strip.height() >= 3.0 * WHEEL_R && strip.min.x >= edge - 0.5);
        // The menu button is on the case, not the wheel (the maintainer): in the plastic between the
        // screen's glass and the case edge, level with the wheel's axis.
        let b = app.wheels[RIGHT].rim_rect.unwrap();
        let (dots, _) = app.dots_rect.unwrap();
        assert!(
            b.max.x < edge && b.min.x > dots.max.x + MARGIN,
            "button {b:?} between the screen and the case edge {edge}"
        );
        assert!(
            (b.center().y - shown.center().y).abs() < 0.5,
            "level with the wheel's axis"
        );
        let _ = screen;
        // The disc, the arrows' arc and their heads stay inside the wheel's room.
        let c = egui::pos2(shown.max.x - WHEEL_R, shown.center().y);
        let reach = c.x + WHEEL_R + ARROW_GAP + ARROW_W / 2.0 + ARROW_HEAD;
        assert!(
            reach <= edge + WHEEL_SIDE,
            "the arrows reach {reach} past {}",
            edge + WHEEL_SIDE
        );
        // The mouse wheel turns over the disc and the button, not over the bare case above it.
        assert!(app.scroll_turns_at(b.center()));
        assert!(app.scroll_turns_at(egui::pos2(shown.max.x - 4.0, shown.center().y)));
        assert!(!app.scroll_turns_at(egui::pos2(edge - 4.0, shown.min.y - 10.0)));
        // The clip still moves the wheel: at a half, half the disc shows.
        let mut half = CalcSimApp::new();
        half.set_wheel_clip(0.5);
        frame_sized(&ctx, &mut half, 0.0, 1400.0, vec![]);
        assert!(
            (half.wheels[RIGHT].rect.unwrap().width() - WHEEL_GRAB_EXTRA_W - WHEEL_R).abs() < 0.5,
            "half shows R"
        );
        half.set_wheel_clip(2.0);
        assert_eq!(half.wheel_clip, WHEEL_CLIP_MAX);
    }

    // ---- a mouse on the C key ---------------------------------------------------------------

    #[test]
    fn a_mouse_holds_the_c_key_past_the_click_time_out() {
        // egui's own click state ends after 0.8 s; C's latch does not.
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        let mut t = 0.0;
        for _ in 0..80 {
            t += 0.05;
            frame_sized(&ctx, &mut app, t, 1400.0, vec![]);
        }
        app.handle_events(&[Event::Text("1".into())], t);
        // The C keycap: row 0, column 1 of the function row, under the screen.
        let c = face::key(app.body_rect.unwrap(), 0, 1).center();
        let button = |pressed| Event::PointerButton {
            pos: c,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        t += 0.05;
        frame_sized(&ctx, &mut app, t, 1400.0, vec![Event::PointerMoved(c)]);
        t += 0.05;
        frame_sized(&ctx, &mut app, t, 1400.0, vec![button(true)]);
        assert!(app.c_held(), "the press holds C");
        for _ in 0..50 {
            t += 0.05;
            frame_sized(&ctx, &mut app, t, 1400.0, vec![]);
        }
        assert!(app.c_held(), "C is still held after 2.5 s");
        assert!(
            mem::scoped(|| app.device().view().off),
            "a 2 s hold turns it off"
        );
        t += 0.05;
        frame_sized(&ctx, &mut app, t, 1400.0, vec![button(false)]);
        assert!(!app.c_held(), "the release lets go: no stuck C");
    }

    #[test]
    fn a_focus_loss_lets_go_of_a_mouse_held_c() {
        // egui does not release a button the window never saw go up, so
        // a focus loss must let go of C, and ignore the mouse for C until the button is up (as
        // `push_button_focus_loss_releases_until_mouse_up` for the push button).
        let ctx = egui::Context::default();
        let mut app = CalcSimApp::new();
        let mut t = 0.0;
        for _ in 0..80 {
            t += 0.05;
            frame_sized(&ctx, &mut app, t, 1400.0, vec![]);
        }
        app.handle_events(&[Event::Text("1".into())], t);
        // The C keycap: row 0, column 1 of the function row, under the screen.
        let c = face::key(app.body_rect.unwrap(), 0, 1).center();
        let button = |pressed| Event::PointerButton {
            pos: c,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        t += 0.05;
        frame_sized(&ctx, &mut app, t, 1400.0, vec![Event::PointerMoved(c)]);
        t += 0.05;
        frame_sized(&ctx, &mut app, t, 1400.0, vec![button(true)]);
        assert!(app.c_held());
        t += 0.05;
        frame_sized(&ctx, &mut app, t, 1400.0, vec![Event::WindowFocused(false)]);
        for _ in 0..50 {
            t += 0.05;
            frame_sized(&ctx, &mut app, t, 1400.0, vec![]);
        }
        assert!(!app.c_held(), "let go at the focus loss, not pressed again");
        assert!(
            !mem::scoped(|| app.device().view().off),
            "no OFF from a hold the window lost"
        );
        // Once the button is up, a new press works.
        t += 0.05;
        frame_sized(&ctx, &mut app, t, 1400.0, vec![button(false)]);
        t += 0.05;
        frame_sized(&ctx, &mut app, t, 1400.0, vec![button(true)]);
        assert!(app.c_held(), "a new press works");
    }
}
