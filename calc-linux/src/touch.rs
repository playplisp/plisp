//! Touch to keys for the bench rig (the 7-inch DSI screen, WS-RT, `docs/workstreams/WS-FK/
//! pi4-rig-recipe.md`). The kernel gives the touch panel as an evdev device (`/dev/input/eventN`);
//! this reads its `input_event` records (24 bytes on a 64-bit kernel), keeps the finger's place, and
//! answers the station's button lines from the zone the finger is in. A line with no zone under the
//! finger reads as released. Every other line goes to the real GPIO.
//!
//! **Unverified until a real Pi runs it:** the panel's range (800 x 480 here, from memory of the
//! official display's driver), the axis codes the driver sends (ABS_X/Y or the multitouch pair, both
//! handled), and the layout of the zones (the right-hand 80 px column is a guess at the app's
//! buttons). The records are the kernel's documented `struct input_event`.
use crate::pins::{Line, Lines, RigPins};
use calc_core::keys::Key;
use calc_core::services::{IoError, PinMode};
use std::io::Read;

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_TOUCH: u16 = 0x14a;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_MT_X: u16 = 0x35;
const ABS_MT_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const EVENT_LEN: usize = 24;

/// A touch zone in panel pixels, and the line it presses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub line: Line,
}

/// The default bench layout: the 80 px column at the right of the panel, in four parts from the
/// top: START (`:k/eq`), Retry (`:k/del`), language (`:k/mr`), STOP (the stop line).
pub fn bench_zones(pins: &RigPins, panel_w: i32, panel_h: i32) -> Vec<Zone> {
    let line_of = |k: Key| pins.buttons.iter().find(|b| b.1 == k).map(|b| b.0);
    let order = [
        line_of(Key::Eq),
        line_of(Key::Del),
        line_of(Key::Mr),
        Some(pins.stop),
    ];
    let (w, h) = (80, panel_h / 4);
    order
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            l.map(|line| Zone {
                x: panel_w - w,
                y: h * i as i32,
                w,
                h,
                line,
            })
        })
        .collect()
}

/// The finger: raw axis values and whether it is down.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Finger {
    pub x: i32,
    pub y: i32,
    pub down: bool,
}

impl Finger {
    /// Apply one `input_event` record (`type`, `code`, `value`).
    pub fn event(&mut self, typ: u16, code: u16, value: i32) {
        match (typ, code) {
            (EV_ABS, ABS_X | ABS_MT_X) => self.x = value,
            (EV_ABS, ABS_Y | ABS_MT_Y) => self.y = value,
            (EV_ABS, ABS_MT_TRACKING_ID) => self.down = value >= 0,
            (EV_KEY, BTN_TOUCH) => self.down = value != 0,
            _ => {}
        }
    }
}

/// Cut records out of `buf` (kernel `struct input_event`: 16 bytes of time, u16 type, u16 code,
/// i32 value) into `finger`; a partial record stays in `buf` for the next read.
pub fn feed(buf: &mut Vec<u8>, finger: &mut Finger) {
    let whole = buf.len() / EVENT_LEN * EVENT_LEN;
    for r in buf[..whole].chunks_exact(EVENT_LEN) {
        let typ = u16::from_le_bytes([r[16], r[17]]);
        let code = u16::from_le_bytes([r[18], r[19]]);
        let value = i32::from_le_bytes([r[20], r[21], r[22], r[23]]);
        finger.event(typ, code, value);
    }
    buf.drain(..whole);
}

/// Lines with the touch panel laid over them. `raw` is the panel's range (800 x 480 on the official
/// display); the zones are in `panel` pixels.
pub struct TouchLines<L: Lines, R: Read> {
    pub inner: L,
    dev: R,
    zones: Vec<Zone>,
    raw: (i32, i32),
    panel: (i32, i32),
    finger: Finger,
    buf: Vec<u8>,
}

impl<L: Lines, R: Read> TouchLines<L, R> {
    /// `dev` must be non-blocking (a read with nothing waiting returns `WouldBlock`).
    pub fn new(inner: L, dev: R, zones: Vec<Zone>, raw: (i32, i32), panel: (i32, i32)) -> Self {
        TouchLines {
            inner,
            dev,
            zones,
            raw,
            panel,
            finger: Finger::default(),
            buf: Vec::new(),
        }
    }

    fn drain(&mut self) {
        let mut chunk = [0u8; 240];
        while let Ok(n) = self.dev.read(&mut chunk) {
            if n == 0 {
                break;
            }
            self.buf.extend_from_slice(&chunk[..n]);
            feed(&mut self.buf, &mut self.finger);
        }
    }

    fn pressed(&self, line: Line) -> bool {
        let f = &self.finger;
        if !f.down || self.raw.0 <= 0 || self.raw.1 <= 0 {
            return false;
        }
        let px = f.x * self.panel.0 / self.raw.0;
        let py = f.y * self.panel.1 / self.raw.1;
        self.zones
            .iter()
            .any(|z| z.line == line && px >= z.x && px < z.x + z.w && py >= z.y && py < z.y + z.h)
    }
}

impl<L: Lines, R: Read> Lines for TouchLines<L, R> {
    fn setup(&mut self, line: Line, mode: PinMode) -> Result<(), IoError> {
        // A touch zone's line is not a pin on the bench: nothing is wired to it.
        if self.zones.iter().any(|z| z.line == line) {
            return Ok(());
        }
        self.inner.setup(line, mode)
    }
    fn write(&mut self, line: Line, high: bool) -> Result<(), IoError> {
        self.inner.write(line, high)
    }
    fn read(&mut self, line: Line) -> Result<bool, IoError> {
        if self.zones.iter().any(|z| z.line == line) {
            self.drain();
            return Ok(self.pressed(line));
        }
        self.inner.read(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pins::FakeLines;

    fn rec(typ: u16, code: u16, value: i32) -> Vec<u8> {
        let mut r = vec![0u8; 16];
        r.extend(typ.to_le_bytes());
        r.extend(code.to_le_bytes());
        r.extend(value.to_le_bytes());
        r
    }

    fn touch(events: &[(u16, u16, i32)]) -> TouchLines<FakeLines, std::io::Cursor<Vec<u8>>> {
        let bytes: Vec<u8> = events.iter().flat_map(|e| rec(e.0, e.1, e.2)).collect();
        let zones = bench_zones(&RigPins::default(), 800, 480);
        TouchLines::new(
            FakeLines::default(),
            std::io::Cursor::new(bytes),
            zones,
            (800, 480),
            (800, 480),
        )
    }

    #[test]
    fn a_finger_in_a_zone_presses_that_zones_key_and_nothing_else() {
        let pins = RigPins::default();
        let start = pins.buttons.iter().find(|b| b.1 == Key::Eq).unwrap().0;
        let retry = pins.buttons.iter().find(|b| b.1 == Key::Del).unwrap().0;
        let mut t = touch(&[
            (EV_ABS, ABS_MT_X, 760),
            (EV_ABS, ABS_MT_Y, 30),
            (EV_ABS, ABS_MT_TRACKING_ID, 7),
        ]);
        assert!(t.read(start).unwrap());
        assert!(!t.read(retry).unwrap());
        assert!(!t.read(pins.stop).unwrap());
    }

    #[test]
    fn lifting_the_finger_releases_and_bare_axes_are_not_a_touch() {
        let pins = RigPins::default();
        let mut t = touch(&[
            (EV_ABS, ABS_X, 760),
            (EV_ABS, ABS_Y, 450),
            (EV_KEY, BTN_TOUCH, 1),
            (EV_KEY, BTN_TOUCH, 0),
        ]);
        assert!(
            !t.read(pins.stop).unwrap(),
            "lifted by the end of the batch"
        );
        let mut t = touch(&[(EV_ABS, ABS_X, 760), (EV_ABS, ABS_Y, 450)]);
        assert!(!t.read(pins.stop).unwrap());
        let mut t = touch(&[
            (EV_ABS, ABS_X, 760),
            (EV_ABS, ABS_Y, 450),
            (EV_KEY, BTN_TOUCH, 1),
        ]);
        assert!(
            t.read(pins.stop).unwrap(),
            "the bottom of the column is STOP"
        );
    }

    #[test]
    fn other_lines_go_to_the_gpio_and_a_split_record_waits() {
        let pins = RigPins::default();
        let mut t = touch(&[]);
        t.inner.set(pins.seated, true);
        assert!(t.read(pins.seated).unwrap());
        let mut buf = rec(EV_KEY, BTN_TOUCH, 1);
        let rest = buf.split_off(10);
        let mut f = Finger::default();
        feed(&mut buf, &mut f);
        assert!(!f.down && buf.len() == 10, "half a record is kept");
        buf.extend(rest);
        feed(&mut buf, &mut f);
        assert!(f.down && buf.is_empty());
    }
}
