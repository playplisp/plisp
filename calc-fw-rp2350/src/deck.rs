//! The frankenp'lisp's hand-wired key deck: from closed contacts to key events and wheel gestures, and from a test of
//! the wires to the ones that touch (feature `board-frankenplisp`; built without it too, so the host tests run it).
//!
//! Pure: `keys.rs` reads the pins. A [`Closed`] has one bit per matrix crossing (`row * 6 + column`), then C and the
//! three buttons, which have pins of their own. Two places differ from `calc_device::keypad::KEYMAP`: C is not in the
//! matrix, and the crossing it has there is a second SHIFT key.
use crate::tca8418::KeyEvent;
use calc_board::{FRANKENPLISP, Keys};
use calc_core::Key;
use calc_core::wheel::Gesture;
use calc_device::WheelRecognizer;
use calc_device::keypad::{COLS, KEYMAP, ROWS};

/// The contacts that are closed.
pub type Closed = u64;
/// The second SHIFT key: row 0, column 1.
pub const SHIFT_2: u32 = 1;
pub const C: u32 = (ROWS * COLS) as u32;
pub const UP: u32 = C + 1;
pub const ENTER: u32 = C + 2;
pub const DOWN: u32 = C + 3;
/// Contacts there are: 30 crossings, C and three buttons.
pub const CONTACTS: u32 = C + 4;
/// Time between two readings.
pub const SCAN_MS: u64 = 5;

/// The key at `contact`; `None` for a button of the wheel and for a crossing with no key.
pub fn key(contact: u32) -> Option<Key> {
    match contact {
        SHIFT_2 => Some(Key::Shift),
        C => Some(Key::C),
        UP..=DOWN => None,
        n => *KEYMAP.get(n as usize / COLS)?.get(n as usize % COLS)?,
    }
}

/// Contacts that read the same four times in a row change state: 20 ms at one reading every [`SCAN_MS`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Debounce {
    raw: [Closed; 4],
    at: usize,
    down: Closed,
}

impl Debounce {
    pub const fn new() -> Self {
        Debounce { raw: [0; 4], at: 0, down: 0 }
    }

    /// One reading. Returns the contacts that are closed now.
    pub fn step(&mut self, raw: Closed) -> Closed {
        self.raw[self.at] = raw;
        self.at = (self.at + 1) % 4;
        let all = self.raw.iter().fold(!0, |a, b| a & b);
        let any = self.raw.iter().fold(0, |a, b| a | b);
        self.down = (self.down | all) & any;
        self.down
    }
}

/// UP or DOWN held repeats after this many readings (400 ms), then every [`REPEAT_EVERY`] (100 ms).
const REPEAT_FIRST: u16 = (400 / SCAN_MS) as u16;
const REPEAT_EVERY: u16 = (100 / SCAN_MS) as u16;
/// Contacts closed by this reading were closed when the board started: a short, not a finger.
const SETTLE: u8 = 10;

/// The levels of A and B through one detent of the wheel, clockwise (`calc_device::encoder`).
const DETENT: [(bool, bool); 4] = [(false, true), (false, false), (true, false), (true, true)];

/// The deck as the calculator's keypad and right wheel.
pub struct Deck {
    debounce: Debounce,
    settle: u8,
    now: Closed,
    /// Closed since the start. They do nothing until they open.
    ignored: Closed,
    down: Closed,
    /// How long UP and DOWN have been closed, in readings.
    held: [u16; 2],
    wheel: WheelRecognizer,
}

impl Default for Deck {
    fn default() -> Self {
        Self::new()
    }
}

impl Deck {
    pub fn new() -> Self {
        Deck {
            debounce: Debounce::new(),
            settle: 0,
            now: 0,
            ignored: 0,
            down: 0,
            held: [0; 2],
            wheel: WheelRecognizer::new(true),
        }
    }

    /// The contacts that are closed, the ignored ones too.
    pub fn closed(&self) -> Closed {
        self.now
    }

    pub fn set_uses_double_click(&mut self, yes: bool) {
        self.wheel.set_uses_double_click(yes);
    }

    /// One reading, every [`SCAN_MS`]. Both SHIFT keys together are one SHIFT.
    pub fn step(
        &mut self,
        now_ms: u64,
        raw: Closed,
        mut on_key: impl FnMut(KeyEvent),
        mut on_wheel: impl FnMut(Gesture),
    ) {
        self.now = self.debounce.step(raw);
        if self.settle < SETTLE {
            self.settle += 1;
            self.ignored = self.now;
        }
        self.ignored &= self.now;
        let was = self.down;
        self.down = self.now & !self.ignored;

        const SHIFTS: Closed = 1 | 1 << SHIFT_2;
        let one_shift = |set: Closed| if set & SHIFTS != 0 { set & !SHIFTS | 1 } else { set };
        let (is, was) = (one_shift(self.down), one_shift(was));
        // Releases first: a finger that slides to the next key lets go of the one before.
        for contact in (0..CONTACTS).filter(|n| (was & !is) >> n & 1 != 0) {
            if let Some(k) = key(contact) {
                on_key(KeyEvent::Up(k));
            }
        }
        for contact in (0..CONTACTS).filter(|n| (is & !was) >> n & 1 != 0) {
            if let Some(k) = key(contact) {
                on_key(KeyEvent::Down(k));
            }
        }

        // The buttons turn the wheel one detent at a time, so that the recognizer sees what it knows.
        let push = is >> ENTER & 1 != 0;
        for (held, button) in self.held.iter_mut().zip([UP, DOWN]) {
            if is >> button & 1 == 0 {
                *held = 0;
                continue;
            }
            let turn = *held == 0 || *held >= REPEAT_FIRST && (*held - REPEAT_FIRST).is_multiple_of(REPEAT_EVERY);
            *held = if *held == REPEAT_FIRST + REPEAT_EVERY - 1 { REPEAT_FIRST } else { *held + 1 };
            if turn {
                for (a, b) in DETENT {
                    let (a, b) = if button == UP { (a, b) } else { (b, a) };
                    self.wheel.step(now_ms, a, b, push).into_iter().for_each(&mut on_wheel);
                }
            }
        }
        self.wheel.step(now_ms, true, true, push).into_iter().for_each(&mut on_wheel);
        if let Some(turn) = self.wheel.end_frame() {
            on_wheel(turn);
        }
    }
}

/// Wires from the deck to the board: five rows, six columns, C and the three buttons.
pub const WIRES: usize = ROWS + COLS + 4;
const OWN: usize = ROWS + COLS;

/// The pin of `wire`.
pub fn pin(wire: usize) -> u8 {
    let b = FRANKENPLISP;
    let Keys::Matrix { rows, cols } = b.keys else { return 0 };
    match wire {
        w if w < ROWS => rows[w],
        w if w < OWN => cols[w - ROWS],
        w => [b.key_c.unwrap_or(0), b.right.a, b.right.sw, b.right.b][w - OWN],
    }
}

/// Two wires that touch, or one that touches ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    Wires(u8, u8),
    Ground(u8),
}

/// What is wrong with the wires while no key is closed. `idle`: the wires that are low with none driven. `low[w]`: the
/// wires that are low while `w` is driven low.
///
/// A row that touches a column looks like a key held down, so it is not here: `keytest` calls it stuck. The same goes
/// for the wire of C or a button that touches ground.
pub fn touching(idle: u16, low: &[u16; WIRES], mut each: impl FnMut(Touch)) {
    for w in 0..OWN {
        if idle >> w & 1 != 0 {
            each(Touch::Ground(pin(w)));
        }
    }
    // A closed crossing joins its row and its column, and two of them join two rows: say nothing then.
    let crossing = (0..ROWS).any(|r| (ROWS..OWN).any(|c| low[r] >> c & 1 != 0));
    for a in 0..WIRES {
        for b in a + 1..WIRES {
            let row_and_column = a < ROWS && (ROWS..OWN).contains(&b);
            if row_and_column || (idle >> a | idle >> b) & 1 != 0 || crossing && b < OWN {
                continue;
            }
            // Seen from both ends: a finger that lands during the test is seen from one.
            if low[a] >> b & 1 != 0 && low[b] >> a & 1 != 0 {
                each(Touch::Wires(pin(a), pin(b)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[derive(Default)]
    struct Hand {
        t: u64,
        keys: Vec<KeyEvent>,
        wheel: Vec<Gesture>,
    }

    impl Hand {
        fn hold(&mut self, d: &mut Deck, raw: Closed, ms: u64) {
            for _ in 0..ms / SCAN_MS {
                self.t += SCAN_MS;
                d.step(self.t, raw, |k| self.keys.push(k), |g| self.wheel.push(g));
            }
        }
        fn turns(&self) -> Vec<i16> {
            self.wheel.iter().filter_map(|g| if let Gesture::Turn(n) = g { Some(*n) } else { None }).collect()
        }
    }

    fn deck() -> (Deck, Hand) {
        let (mut d, mut h) = (Deck::new(), Hand::default());
        h.hold(&mut d, 0, 100);
        assert!(h.keys.is_empty() && h.wheel.is_empty());
        (d, h)
    }

    #[test]
    fn a_contact_must_read_the_same_four_times() {
        let mut d = Debounce::new();
        assert_eq!([1, 1, 1, 0, 1, 1, 1, 1].map(|r| d.step(r)), [0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!([0, 0, 0, 1, 0, 0, 0, 0].map(|r| d.step(r)), [1, 1, 1, 1, 1, 1, 1, 0]);
    }

    #[test]
    fn every_contact_gives_its_key_once() {
        let (mut d, mut h) = deck();
        for n in 0..CONTACTS {
            h.keys.clear();
            h.hold(&mut d, 1 << n, 100);
            h.hold(&mut d, 0, 100);
            let want: Vec<_> = key(n).into_iter().flat_map(|k| [KeyEvent::Down(k), KeyEvent::Up(k)]).collect();
            assert_eq!(h.keys, want, "{n}");
        }
        assert_eq!([key(0), key(SHIFT_2), key(C)], [Some(Key::Shift), Some(Key::Shift), Some(Key::C)]);
        assert_eq!((0..CONTACTS).filter_map(key).filter(|k| *k == Key::C).count(), 1);
        assert_eq!((0..CONTACTS).filter_map(key).count(), 27);
    }

    #[test]
    fn two_shift_keys_are_one_shift() {
        let (mut d, mut h) = deck();
        h.hold(&mut d, 0b01, 100);
        h.hold(&mut d, 0b11, 100);
        h.hold(&mut d, 0b10, 100);
        h.hold(&mut d, 0, 100);
        assert_eq!(h.keys, [KeyEvent::Down(Key::Shift), KeyEvent::Up(Key::Shift)]);
    }

    #[test]
    fn up_is_plus_one_down_is_minus_one_and_a_hold_repeats() {
        let (mut d, mut h) = deck();
        h.hold(&mut d, 1 << UP, 100);
        h.hold(&mut d, 0, 100);
        h.hold(&mut d, 1 << DOWN, 100);
        h.hold(&mut d, 0, 100);
        assert_eq!(h.turns(), [1, -1]);
        h.wheel.clear();
        // At once, at 400 ms, and at every 100 ms after: 400, 500, ... 900.
        h.hold(&mut d, 1 << UP, 1_000);
        h.hold(&mut d, 0, 500);
        assert_eq!(h.turns(), [1; 7]);
        assert!(h.keys.is_empty());
    }

    #[test]
    fn enter_clicks_and_a_hold_is_a_long_press() {
        let (mut d, mut h) = deck();
        d.set_uses_double_click(false);
        h.hold(&mut d, 1 << ENTER, 100);
        h.hold(&mut d, 0, 100);
        assert_eq!(h.wheel, [Gesture::PressStart, Gesture::PressEnd, Gesture::Click]);
        h.wheel.clear();
        h.hold(&mut d, 1 << ENTER, 800);
        h.hold(&mut d, 0, 100);
        assert_eq!(h.wheel.iter().filter(|g| **g == Gesture::LongPress).count(), 1);
        assert_eq!(h.wheel.last(), Some(&Gesture::LongPressRelease { turned: 0 }));
        assert!(!h.wheel.contains(&Gesture::Click));
    }

    #[test]
    fn a_contact_closed_at_the_start_does_nothing_until_it_opens() {
        let (mut d, mut h) = (Deck::new(), Hand::default());
        h.hold(&mut d, 1 << 7 | 1 << ENTER | 1 << UP, 2_000);
        assert!(h.keys.is_empty() && h.wheel.is_empty(), "{:?} {:?}", h.keys, h.wheel);
        assert_eq!(d.closed(), 1 << 7 | 1 << ENTER | 1 << UP);
        // The other keys work meanwhile.
        h.hold(&mut d, 1 << 7 | 1 << 8, 100);
        assert_eq!(h.keys, [KeyEvent::Down(Key::Digit(9))]);
        h.hold(&mut d, 0, 100);
        h.hold(&mut d, 1 << 7, 100);
        assert_eq!(h.keys.last(), Some(&KeyEvent::Down(Key::Digit(8))));
    }

    /// The wires as they read when each pair in `joined` is connected; a pair `(w, w)` is `w` on ground.
    fn read(joined: &[(usize, usize)]) -> (u16, [u16; WIRES]) {
        let spread = |mut set: u16| {
            for _ in 0..WIRES {
                for &(a, b) in joined {
                    if set & (1 << a | 1 << b) != 0 {
                        set |= 1 << a | 1 << b;
                    }
                }
            }
            set
        };
        let ground = joined.iter().filter(|j| j.0 == j.1).fold(0, |s, j| s | 1 << j.0);
        let idle = if ground == 0 { 0 } else { spread(ground) };
        (idle, core::array::from_fn(|w| spread(idle | 1 << w)))
    }

    fn found(joined: &[(usize, usize)]) -> Vec<Touch> {
        let (idle, low) = read(joined);
        let mut v = Vec::new();
        touching(idle, &low, |t| v.push(t));
        v
    }

    #[test]
    fn wires_that_touch_are_named_by_pin() {
        assert_eq!(found(&[]), []);
        assert_eq!(found(&[(0, 1)]), [Touch::Wires(0, 1)]); // rows
        assert_eq!(found(&[(8, 9)]), [Touch::Wires(8, 10)]); // columns
        assert_eq!(found(&[(4, 11)]), [Touch::Wires(4, 16)]); // a row and C
        assert_eq!(found(&[(12, 13)]), [Touch::Wires(17, 18)]); // UP and ENTER
        assert_eq!(found(&[(7, 7)]), [Touch::Ground(7)]);
    }

    #[test]
    fn keys_that_are_held_are_not_wires_that_touch() {
        assert_eq!(found(&[(1, 6)]), []); // the 8 key
        assert_eq!(found(&[(1, 6), (2, 6)]), []); // 8 and 5: they join two rows
        assert_eq!(found(&[(11, 11)]), []); // C
        assert_eq!(found(&[(12, 12), (1, 6)]), []); // UP and 8
        // A touch at a wire of its own shows all the same.
        assert_eq!(found(&[(1, 6), (10, 14)]), [Touch::Wires(15, 19)]);
    }
}
