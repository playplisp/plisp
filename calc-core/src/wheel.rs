//! The side wheel as the rest of the system sees it. Contract: docs/CONTRACTS.md §15.1.
//!
//! The recognizer (`calc_device::WheelRecognizer`) turns raw pins into `Gesture`s; the shell
//! (`shell::Shell`) routes them: long press and the animation signals stay in the system, and
//! `Turn` / `Click` / `DoubleClick` reach the running app as `Wheel`. Lead-owned, frozen: lanes
//! M1..M4 build against this file and do not edit it.

/// Debounce for the wheel switch (SIQ-02FVS3 chatters up to 3 ms).
pub const DEBOUNCE_MS: u64 = 5;
/// The second press of a double click must start within this long of the first release. An app
/// that uses double click receives its `Click` only after this window has passed.
pub const DOUBLE_CLICK_MS: u64 = 300;
/// A press still held after this long is a long press (system only), fired while held.
pub const LONG_PRESS_MS: u64 = 600;
/// The hold-charge animation starts here, so ordinary clicks never show it.
pub const HOLD_CHARGE_START_MS: u64 = 150;
/// Idle time after which an open menu returns to the app it came from.
pub const MENU_IDLE_MS: u64 = 15_000;
/// One display frame (20 fps). The frame clock for batching turns and for every animation.
pub const FRAME_MS: u64 = 50;
/// Hold-charge frames: `(LONG_PRESS_MS - HOLD_CHARGE_START_MS) / FRAME_MS`.
pub const HOLD_CHARGE_FRAMES: u8 = 9;

/// Which wheel moved: the side of the case as you look at the screen (CADR-0106). There is no
/// default hand, so no `Default`; input that names no side (the legacy encoder inputs, bare
/// transcript tokens) is the right wheel, for what is already recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    /// Left first: the order turns of one frame are sent in.
    pub const ALL: [Side; 2] = [Side::Left, Side::Right];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

/// What an app receives from a wheel. An app never sees a long press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wheel {
    /// Signed detents since the last frame, never 0. Positive = toward the top of the device, on
    /// either wheel: the raw rotations are opposite and are corrected at the pins (CADR-0106).
    Turn(i16),
    /// Press and release. Arrives on release, or after `DOUBLE_CLICK_MS` if the app uses double click.
    Click,
    /// Two clicks; the second press began within `DOUBLE_CLICK_MS` of the first release. No `Click`
    /// is delivered for either press.
    DoubleClick,
}

/// Which wheel gestures an app handles. The shell reads it to tell the recognizer whether clicks
/// may fire at once (`double_click == false`) or must wait out the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct WheelUse {
    pub turn: bool,
    pub click: bool,
    pub double_click: bool,
}

/// Everything the recognizer emits to the system, in order. Pure data: no clocks inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gesture {
    /// Detents batched per frame (`WheelRecognizer::end_frame`), signed, never 0. Forwarded to the
    /// app as `Wheel::Turn`, or moves the menu focus. After a `LongPress` turns are still emitted
    /// (the menu moves live while the rim is held).
    Turn(i16),
    /// Forwarded as `Wheel::Click`.
    Click,
    /// Forwarded as `Wheel::DoubleClick`.
    DoubleClick,
    /// The rim has been held `LONG_PRESS_MS`: opens the menu (or, in the menu, closes it). Fired
    /// while still held. The app gets nothing, and no click or double click follows.
    LongPress,
    /// Animation signal: the debounced press edge. The shell plays the press sink at once, before
    /// the gesture is known. Never forwarded to an app.
    PressStart,
    /// Animation signal: the press will not become a click (a turn arrived while held, before
    /// `LONG_PRESS_MS`). Ends the press sink. Neither a click nor the turn is delivered.
    PressCancel,
    /// Animation signal: the debounced release edge of every press (click, double click,
    /// cancelled or long press). Ends the press sink and the hold charge. Emitted before any
    /// `Click` or `LongPressRelease` that the same release produces. Never forwarded to an app.
    PressEnd,
    /// Animation signal: hold charge frame `0..HOLD_CHARGE_FRAMES`, emitted once as each 50 ms
    /// frame starts, frame 0 at `HOLD_CHARGE_START_MS` of holding.
    HoldCharge(u8),
    /// Release after a `LongPress`. `turned` is the net signed detents turned while held since
    /// the `LongPress` (the fast path). `turned != 0`: launch the focused app. `0`: the menu
    /// stays open for browsing.
    LongPressRelease { turned: i16 },
}

impl Gesture {
    /// The app-facing event for this gesture, or `None` for system-only gestures and signals.
    pub fn to_wheel(self) -> Option<Wheel> {
        match self {
            Gesture::Turn(n) => Some(Wheel::Turn(n)),
            Gesture::Click => Some(Wheel::Click),
            Gesture::DoubleClick => Some(Wheel::DoubleClick),
            _ => None,
        }
    }
}
