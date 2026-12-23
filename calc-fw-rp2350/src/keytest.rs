//! The key test picture (feature `demo-reel`): the key deck as it lies on the board, each key filled in while it is
//! closed and with a thick frame once it has closed. For a keypad that is being wired: touch or press a key and look.
//! The bottom lines name the last key with its wires, and what is wrong: a key that stays closed, wires that touch.
extern crate alloc;

use crate::deck::{C, CONTACTS, Closed, DOWN, ENTER, SHIFT_2, Touch, UP, key, pin};
use calc_core::Key;
use calc_device::keypad::{COLS, ROWS};
use core::fmt::Write;
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::{FONT_5X8, FONT_6X10};
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Line, PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Baseline, Text};

/// Keys on the deck: 26 in the matrix, C and the three buttons.
pub const KEYS: u32 = 30;
/// A key closed for longer than this is called stuck.
pub const STUCK_MS: u64 = 8_000;

/// The place of `contact` on the deck, `(row, column)`: C is left of the matrix. `None`: a crossing with no key.
fn place(contact: u32) -> Option<(usize, usize)> {
    match contact {
        C => Some((0, 0)),
        UP => Some((1, 6)),
        ENTER => Some((2, 6)),
        DOWN => Some((3, 6)),
        n => key(n).map(|_| (n as usize / COLS, n as usize % COLS + 1)),
    }
}

fn legend(contact: u32) -> &'static str {
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    match contact {
        UP => return "UP",
        ENTER => return "ENTER",
        DOWN => return "DOWN",
        _ => {}
    }
    match key(contact) {
        Some(Key::C) => "C",
        Some(Key::Shift) => "SHIFT",
        Some(Key::Del) => "DEL",
        Some(Key::Mr) => "MR",
        Some(Key::MPlus) => "M+",
        Some(Key::Sqrt) => "SQRT",
        Some(Key::Open) => "(",
        Some(Key::Close) => ")",
        Some(Key::Mul) => "*",
        Some(Key::Div) => "/",
        Some(Key::Add) => "+",
        Some(Key::Sub) => "-",
        Some(Key::Dot) => ".",
        Some(Key::Spc) => "SPACE",
        Some(Key::Ans) => "ANS",
        Some(Key::Eq) => "=",
        Some(Key::Digit(d)) => DIGITS.get(d as usize).copied().unwrap_or("?"),
        None => "?",
    }
}

/// The key and its wires, for the screen and the log: `8: row GP1, column GP6`.
pub fn describe(contact: u32, out: &mut impl Write) -> core::fmt::Result {
    if contact >= C {
        return write!(out, "{}: GP{} to ground", legend(contact), pin((contact - C) as usize + ROWS + COLS));
    }
    let n = contact as usize;
    let name = match contact {
        0 => "SHIFT (left)",
        SHIFT_2 => "SHIFT (right)",
        _ if place(contact).is_some() => legend(contact),
        _ => "NO KEY HERE",
    };
    write!(out, "{name}: row GP{}, column GP{}", pin(n / COLS), pin(ROWS + n % COLS))
}

/// Most touching wires that are kept: more of them is one big knot.
const TOUCHES: usize = 6;

/// What has closed so far, and what is wrong.
#[derive(Clone, Copy, Debug)]
pub struct KeyTest {
    now: Closed,
    seen: Closed,
    last: Option<u32>,
    since: [u64; CONTACTS as usize],
    /// Closed for [`STUCK_MS`], or closed where there is no key.
    stuck: Closed,
    /// The touches of the last wire test, and those that it and the one before both saw.
    raw: [Option<Touch>; TOUCHES],
    touches: [Option<Touch>; TOUCHES],
    now_ms: u64,
}

impl Default for KeyTest {
    fn default() -> Self {
        KeyTest {
            now: 0,
            seen: 0,
            last: None,
            since: [0; CONTACTS as usize],
            stuck: 0,
            raw: [None; TOUCHES],
            touches: [None; TOUCHES],
            now_ms: 0,
        }
    }
}

impl KeyTest {
    /// Takes the contacts closed now, and all that closed since the last call. Returns the contacts that are new:
    /// closed in this call and not held since the one before.
    pub fn update(&mut self, now_ms: u64, now: Closed, closed: Closed) -> Closed {
        let new = (closed | now) & !self.now;
        self.now = now;
        self.now_ms = now_ms;
        self.seen |= new;
        if new != 0 {
            self.last = Some(new.trailing_zeros());
        }
        self.stuck &= now;
        for n in 0..CONTACTS {
            let since = &mut self.since[n as usize];
            if new >> n & 1 != 0 {
                *since = now_ms;
            }
            if now >> n & 1 != 0 && (n < C && place(n).is_none() || now_ms - *since >= STUCK_MS) {
                self.stuck |= 1 << n;
            }
        }
        new
    }

    /// Takes a wire test. True when a touch is new; one counts when two tests in a row see it.
    pub fn wires(&mut self, found: impl Iterator<Item = Touch>) -> bool {
        let mut raw = [None; TOUCHES];
        for (slot, touch) in raw.iter_mut().zip(found) {
            *slot = Some(touch);
        }
        let mut touches = [None; TOUCHES];
        for (slot, touch) in touches.iter_mut().zip(raw.iter().filter(|t| t.is_some() && self.raw.contains(t))) {
            *slot = *touch;
        }
        let new = touches.iter().any(|t| t.is_some() && !self.touches.contains(t));
        (self.raw, self.touches) = (raw, touches);
        new
    }

    /// Keys of the deck that have closed.
    pub fn count(&self) -> u32 {
        (0..CONTACTS).filter(|&n| self.seen >> n & 1 != 0 && place(n).is_some()).count() as u32
    }

    /// Every key has closed, and nothing is wrong.
    pub fn passed(&self) -> bool {
        self.count() == KEYS && self.problems() == 0
    }

    pub fn problems(&self) -> usize {
        self.stuck.count_ones() as usize + self.touches.iter().flatten().count()
    }

    /// Problem `n`, of [`Self::problems`]: `STUCK 8: row GP1, column GP6`, `GP5 AND GP6 TOUCH`.
    pub fn problem(&self, n: usize, out: &mut impl Write) -> core::fmt::Result {
        let touches = self.touches.iter().flatten().count();
        if n < touches {
            return match self.touches.iter().flatten().nth(n) {
                Some(Touch::Wires(a, b)) => write!(out, "GP{a} AND GP{b} TOUCH"),
                Some(Touch::Ground(a)) => write!(out, "GP{a} TOUCHES GROUND"),
                None => Ok(()),
            };
        }
        match (0..CONTACTS).filter(|c| self.stuck >> c & 1 != 0).nth(n - touches) {
            // 40 letters fit; the wires say which SHIFT it is.
            Some(c) if c < C => {
                let (r, col) = (c as usize / COLS, c as usize % COLS);
                let name = if place(c).is_some() { legend(c) } else { "NO KEY" };
                write!(out, "STUCK {name}: GP{} AND GP{col}", pin(r), col = pin(ROWS + col))
            }
            Some(c) => {
                out.write_str("STUCK ")?;
                describe(c, out)
            }
            None => Ok(()),
        }
    }

    /// Draws the deck on the 200 x 120 screen.
    pub fn draw<D: DrawTarget<Color = BinaryColor>>(&self, d: &mut D) -> Result<(), D::Error> {
        let (on, off) = (BinaryColor::On, BinaryColor::Off);
        d.clear(off)?;
        let small = |d: &mut D, s: &str, x: i32, y: i32, c| {
            Text::with_baseline(s, Point::new(x, y), MonoTextStyle::new(&FONT_5X8, c), Baseline::Top).draw(d).map(|_| ())
        };
        let mut line = alloc::string::String::new();
        let n = self.count();
        let _ = if n == KEYS { write!(line, "KEY TEST  all {KEYS} work") } else { write!(line, "KEY TEST  {n} of {KEYS}") };
        Text::with_baseline(&line, Point::new(2, 0), MonoTextStyle::new(&FONT_6X10, on), Baseline::Top).draw(d)?;
        for contact in 0..CONTACTS {
            let Some((r, c)) = place(contact) else { continue };
            let bit = |set: Closed| set >> contact & 1 != 0;
            let (x, y) = (2 + 28 * c as i32, 11 + 17 * r as i32);
            let cell = Rectangle::new(Point::new(x, y), Size::new(27, 16));
            let stuck = bit(self.stuck);
            let down = bit(self.now) && !stuck;
            if down {
                cell.into_styled(PrimitiveStyle::with_fill(on)).draw(d)?;
            } else {
                cell.into_styled(PrimitiveStyle::with_stroke(on, if bit(self.seen) { 2 } else { 1 })).draw(d)?;
            }
            let name = legend(contact);
            // The width without the space after the last letter.
            small(d, name, x + (28 - 5 * name.len() as i32) / 2, y + 4, if down { off } else { on })?;
            if stuck {
                let (a, b) = (Point::new(x, y), Point::new(x + 26, y + 15));
                for l in [Line::new(a, b), Line::new(Point::new(a.x, b.y), Point::new(b.x, a.y))] {
                    l.into_styled(PrimitiveStyle::with_stroke(on, 1)).draw(d)?;
                }
            }
        }
        line.clear();
        if let Some(last) = self.last {
            let _ = describe(last, &mut line);
            small(d, &line, 2, 99, on)?;
            line.clear();
        }
        match self.problems() {
            0 => small(d, "Hold ENTER for the apps", 2, 110, on),
            // One at a time, two seconds each, white on black.
            n => {
                let _ = self.problem((self.now_ms / 2_000) as usize % n, &mut line);
                Rectangle::new(Point::new(0, 108), Size::new(200, 12)).into_styled(PrimitiveStyle::with_fill(on)).draw(d)?;
                small(d, &line, 2, 110, off)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ls027::FrameBuf200x120;
    use std::string::String;
    use std::vec::Vec;

    #[test]
    fn every_key_of_the_deck_has_one_place() {
        let mut seen = [[false; COLS + 1]; ROWS];
        for (r, c) in (0..CONTACTS).filter_map(place) {
            assert!(!core::mem::replace(&mut seen[r][c], true), "{r} {c}");
        }
        assert_eq!(seen.iter().flatten().filter(|s| **s).count() as u32, KEYS);
        // The bottom right pocket has no wires.
        assert!(!seen[4][6]);
    }

    #[test]
    fn a_line_names_the_wires() {
        let of = |n| {
            let mut s = String::new();
            describe(n, &mut s).unwrap();
            s
        };
        assert_eq!(of(7), "8: row GP1, column GP6");
        assert_eq!(of(0), "SHIFT (left): row GP0, column GP5");
        assert_eq!(of(1), "SHIFT (right): row GP0, column GP6");
        assert_eq!(of(C), "C: GP16 to ground");
        assert_eq!([of(UP), of(ENTER), of(DOWN)], ["UP: GP17 to ground", "ENTER: GP18 to ground", "DOWN: GP19 to ground"]);
        assert_eq!(of(29), "NO KEY HERE: row GP4, column GP15");
        assert!((0..CONTACTS).all(|n| of(n).len() <= 39));
    }

    #[test]
    fn a_short_tap_counts_and_a_held_key_counts_once() {
        let mut t = KeyTest::default();
        // Closed and open again between two calls.
        assert_eq!(t.update(0, 0, 1 << 7), 1 << 7);
        assert_eq!(t.count(), 1);
        assert_eq!(t.update(50, 1 << C, 1 << C), 1 << C);
        assert_eq!(t.update(100, 1 << C, 0), 0);
        assert_eq!(t.count(), 2);
        // A crossing with no key is no key.
        assert_eq!(t.update(150, 1 << 29, 1 << 29), 1 << 29);
        assert_eq!(t.count(), 2);
    }

    fn problems(t: &KeyTest) -> Vec<String> {
        (0..t.problems())
            .map(|n| {
                let mut s = String::new();
                t.problem(n, &mut s).unwrap();
                assert!(s.len() <= 39, "{s}");
                s
            })
            .collect()
    }

    #[test]
    fn a_key_that_stays_closed_is_stuck_until_it_opens() {
        let mut t = KeyTest::default();
        t.update(1_000, 1 << 7 | 1 << ENTER, 0);
        t.update(1_000 + STUCK_MS - 1, 1 << 7 | 1 << ENTER, 0);
        assert_eq!(t.problems(), 0);
        t.update(1_000 + STUCK_MS, 1 << 7 | 1 << ENTER, 0);
        assert_eq!(problems(&t), ["STUCK 8: GP1 AND GP6", "STUCK ENTER: GP18 to ground"]);
        t.update(20_000, 0, 0);
        assert_eq!(t.problems(), 0);
        // Closed where there is no key: wrong at once.
        t.update(20_050, 1 << 29, 0);
        assert_eq!(problems(&t), ["STUCK NO KEY: GP4 AND GP15"]);
    }

    #[test]
    fn a_touch_counts_when_two_tests_see_it() {
        let mut t = KeyTest::default();
        let (a, b) = (Touch::Wires(5, 6), Touch::Ground(3));
        assert!(!t.wires([a].into_iter()));
        assert!(t.wires([a, b].into_iter()));
        assert_eq!(problems(&t), ["GP5 AND GP6 TOUCH"]);
        assert!(t.wires([a, b].into_iter()));
        assert!(!t.wires([a, b].into_iter()));
        assert_eq!(problems(&t), ["GP5 AND GP6 TOUCH", "GP3 TOUCHES GROUND"]);
        assert!(!t.wires([].into_iter()));
        assert_eq!(t.problems(), 0);
    }

    #[test]
    fn it_passes_when_every_key_has_closed_and_nothing_is_wrong() {
        let mut t = KeyTest::default();
        for n in (0..CONTACTS).filter(|n| place(*n).is_some()) {
            assert!(!t.passed());
            t.update(u64::from(n) * 100, 0, 1 << n);
        }
        assert!(t.passed());
        t.wires([Touch::Wires(5, 6)].into_iter());
        t.wires([Touch::Wires(5, 6)].into_iter());
        assert!(!t.passed());
    }

    fn shot(name: &str, t: &KeyTest) -> FrameBuf200x120 {
        let mut f = FrameBuf200x120::default();
        t.draw(&mut f).unwrap();
        if let Ok(dir) = std::env::var("REEL_SHOTS") {
            let mut s = String::from("P1\n200 120\n");
            for y in 0..120 {
                s.extend((0..200).map(|x| if f.get(x, y) { '1' } else { '0' }));
                s.push('\n');
            }
            std::fs::write(std::format!("{dir}/{name}.pbm"), s).unwrap();
        }
        f
    }

    #[test]
    fn a_closed_key_is_filled() {
        let mut t = KeyTest::default();
        for n in [6, 8, 12, 13] {
            t.update(0, 0, 1 << n);
        }
        t.update(0, 1 << 7, 1 << 7);
        let f = shot("keytest", &t);
        // One dot inside the corner of the 8 key and of the 9 key.
        assert!(f.get(2 + 28 * 2 + 3, 11 + 17 + 3));
        assert!(!f.get(2 + 28 * 3 + 3, 11 + 17 + 3));
        t.update(STUCK_MS, 1 << 7, 0);
        shot("keytest-stuck", &t);
        t.wires([Touch::Wires(5, 6)].into_iter());
        t.wires([Touch::Wires(5, 6)].into_iter());
        shot("keytest-touch", &t);
    }
}
