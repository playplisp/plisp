//! 5x6 matrix scan + debounce as a pure state machine. Contract: docs/CONTRACTS.md §7.1, §12.4.
use calc_core::{Input, Key};
use embedded_hal::digital::{InputPin, OutputPin};

pub const ROWS: usize = 5;
pub const COLS: usize = 6;
/// `scan()` is meant to be called once per this many ms.
pub const SCAN_PERIOD_MS: u32 = 5;
/// A key must read the same for this many consecutive scans to change state (20 ms).
pub const DEBOUNCE_SCANS: u8 = 4;

/// `KEYMAP[row][col]`. Rows = GP6..GP10, cols = GP11..GP16 (`pins.rs`). `None` = spare.
pub const KEYMAP: [[Option<Key>; COLS]; ROWS] = [
    [
        Some(Key::Shift),
        Some(Key::C),
        Some(Key::Del),
        Some(Key::Mr),
        Some(Key::MPlus),
        Some(Key::Sqrt),
    ],
    [
        Some(Key::Digit(7)),
        Some(Key::Digit(8)),
        Some(Key::Digit(9)),
        Some(Key::Open),
        Some(Key::Close),
        None,
    ],
    [
        Some(Key::Digit(4)),
        Some(Key::Digit(5)),
        Some(Key::Digit(6)),
        Some(Key::Mul),
        Some(Key::Div),
        None,
    ],
    [
        Some(Key::Digit(1)),
        Some(Key::Digit(2)),
        Some(Key::Digit(3)),
        Some(Key::Add),
        Some(Key::Sub),
        None,
    ],
    [
        Some(Key::Digit(0)),
        Some(Key::Dot),
        Some(Key::Spc),
        Some(Key::Ans),
        Some(Key::Eq),
        None,
    ],
];

/// The editor input for a debounced key press. C goes in as `KeyDown` (rev 6: a short C acts at
/// release, a 2 s hold is OFF); every other key is an ordinary `Key` press.
pub fn press_input(key: Key) -> Input {
    if key == Key::C {
        Input::KeyDown(key)
    } else {
        Input::Key(key)
    }
}

/// The input for a debounced key release (`Keypad::take_release`). Every key has one
/// (CADR-0077): the Calculator's editor acts only on C's, and an app in front gets the others as
/// `[:key/up k]`, so a held key can move a game piece until it is let go.
pub fn release_input(key: Key) -> Option<Input> {
    Some(Input::KeyUp(key))
}

/// Rows are outputs driven LOW one at a time (idle HIGH). Cols are inputs with pull-ups:
/// a pressed key at (r, c) reads LOW on col c while row r is driven LOW.
pub struct Keypad<R, C> {
    rows: [R; ROWS],
    cols: [C; COLS],
    /// Per-key debounced state.
    pressed: [[bool; COLS]; ROWS],
    /// Per-key count of consecutive raw readings that disagree with `pressed`.
    count: [[u8; COLS]; ROWS],
    /// Debounced releases not yet taken, one bit per key (`r * COLS + c`).
    released: u32,
}

impl<R: OutputPin, C: InputPin> Keypad<R, C> {
    pub fn new(rows: [R; ROWS], cols: [C; COLS]) -> Self {
        Keypad {
            rows,
            cols,
            pressed: [[false; COLS]; ROWS],
            count: [[0; COLS]; ROWS],
            released: 0,
        }
    }

    /// The next debounced release since the last call (lowest matrix position first), or `None`.
    /// Pair with `scan`: a press edge comes from `scan`, its release from here.
    pub fn take_release(&mut self) -> Option<Key> {
        while self.released != 0 {
            let bit = self.released.trailing_zeros() as usize;
            self.released &= self.released - 1;
            if let Some(k) = KEYMAP[bit / COLS][bit % COLS] {
                return Some(k);
            }
        }
        None
    }

    /// One full scan of the matrix. Returns `Some(key)` exactly once per debounced press
    /// (the release→press edge); never on release, no auto-repeat. Pin errors read as "not pressed".
    /// If several keys reach the threshold on the same scan, the first in row-major order is
    /// returned and the others emit on the following scans.
    pub fn scan(&mut self) -> Option<Key> {
        let mut out = None;
        for r in 0..ROWS {
            self.rows[r].set_low().ok();
            for c in 0..COLS {
                let raw = self.cols[c].is_low().unwrap_or(false);
                if raw == self.pressed[r][c] {
                    self.count[r][c] = 0;
                } else {
                    self.count[r][c] += 1;
                    if self.count[r][c] >= DEBOUNCE_SCANS {
                        if raw && out.is_some() {
                            // Another press already emitted this scan: stay one short of the
                            // threshold so this edge emits on the next scan instead of being lost.
                            self.count[r][c] = DEBOUNCE_SCANS - 1;
                            continue;
                        }
                        self.count[r][c] = 0;
                        self.pressed[r][c] = raw;
                        if raw && out.is_none() {
                            out = KEYMAP[r][c];
                        }
                        if !raw {
                            self.released |= 1 << (r * COLS + c);
                        }
                    }
                }
            }
            self.rows[r].set_high().ok();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use core::convert::Infallible;
    use embedded_hal::digital::{Error, ErrorKind, ErrorType};
    use std::cell::Cell;
    use std::rc::Rc;
    use std::vec::Vec;

    #[derive(Default)]
    struct Matrix {
        row_low: [Cell<bool>; ROWS],
        held: Cell<Option<(usize, usize)>>,
        held2: Cell<Option<(usize, usize)>>,
        fail: Cell<bool>,
    }

    struct FakeRow(Rc<Matrix>, usize);
    struct FakeCol(Rc<Matrix>, usize);

    impl ErrorType for FakeRow {
        type Error = Infallible;
    }
    impl OutputPin for FakeRow {
        fn set_low(&mut self) -> Result<(), Infallible> {
            self.0.row_low[self.1].set(true);
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Infallible> {
            self.0.row_low[self.1].set(false);
            Ok(())
        }
    }

    #[derive(Debug)]
    struct PinErr;
    impl Error for PinErr {
        fn kind(&self) -> ErrorKind {
            ErrorKind::Other
        }
    }
    impl ErrorType for FakeCol {
        type Error = PinErr;
    }
    impl InputPin for FakeCol {
        fn is_high(&mut self) -> Result<bool, PinErr> {
            self.is_low().map(|l| !l)
        }
        fn is_low(&mut self) -> Result<bool, PinErr> {
            if self.0.fail.get() {
                return Err(PinErr);
            }
            let down = |h: Option<(usize, usize)>| matches!(h, Some((r, c)) if c == self.1 && self.0.row_low[r].get());
            Ok(down(self.0.held.get()) || down(self.0.held2.get()))
        }
    }

    fn rig() -> (Rc<Matrix>, Keypad<FakeRow, FakeCol>) {
        let m = Rc::new(Matrix::default());
        let rows = core::array::from_fn(|i| FakeRow(m.clone(), i));
        let cols = core::array::from_fn(|i| FakeCol(m.clone(), i));
        (m.clone(), Keypad::new(rows, cols))
    }

    fn run(
        kp: &mut Keypad<FakeRow, FakeCol>,
        m: &Matrix,
        held: Option<(usize, usize)>,
        n: usize,
    ) -> Vec<Key> {
        m.held.set(held);
        (0..n).filter_map(|_| kp.scan()).collect()
    }

    const N: usize = DEBOUNCE_SCANS as usize;

    #[test]
    fn press_emits_once_release_emits_nothing() {
        let (m, mut kp) = rig();
        let got = run(&mut kp, &m, Some((1, 0)), N + 10);
        assert_eq!(got, [Key::Digit(7)]);
        assert!(run(&mut kp, &m, None, N + 10).is_empty());
    }

    #[test]
    fn release_is_reported_once_after_its_own_debounce() {
        let (m, mut kp) = rig();
        assert!(run(&mut kp, &m, Some((0, 1)), N + 2).contains(&Key::C));
        assert_eq!(kp.take_release(), None, "still down");
        run(&mut kp, &m, None, N - 1);
        assert_eq!(
            kp.take_release(),
            None,
            "released for less than the debounce window"
        );
        run(&mut kp, &m, None, 2);
        assert_eq!(kp.take_release(), Some(Key::C));
        assert_eq!(kp.take_release(), None, "once");
    }

    #[test]
    fn two_releases_in_one_scan_are_both_kept() {
        let (m, mut kp) = rig();
        m.held.set(Some((0, 1)));
        m.held2.set(Some((1, 0)));
        for _ in 0..N + 3 {
            kp.scan();
        }
        m.held.set(None);
        m.held2.set(None);
        for _ in 0..N + 2 {
            kp.scan();
        }
        let mut got = Vec::new();
        while let Some(k) = kp.take_release() {
            got.push(k);
        }
        assert_eq!(got.len(), 2);
        assert!(got.contains(&Key::C) && got.contains(&Key::Digit(7)));
    }

    #[test]
    fn every_key_has_a_release_input() {
        use calc_core::Input;
        assert_eq!(press_input(Key::C), Input::KeyDown(Key::C));
        assert_eq!(release_input(Key::C), Some(Input::KeyUp(Key::C)));
        assert_eq!(press_input(Key::Eq), Input::Key(Key::Eq));
        assert_eq!(release_input(Key::Eq), Some(Input::KeyUp(Key::Eq)));
    }

    #[test]
    fn short_press_is_ignored() {
        let (m, mut kp) = rig();
        assert!(run(&mut kp, &m, Some((1, 3)), N - 1).is_empty());
        assert!(run(&mut kp, &m, None, N + 2).is_empty());
    }

    #[test]
    fn bounce_does_not_double_press() {
        let (m, mut kp) = rig();
        let mut got = Vec::new();
        got.extend(run(&mut kp, &m, Some((2, 2)), N));
        // chatter shorter than the debounce window in both directions
        for _ in 0..5 {
            got.extend(run(&mut kp, &m, None, N - 1));
            got.extend(run(&mut kp, &m, Some((2, 2)), N - 1));
        }
        got.extend(run(&mut kp, &m, Some((2, 2)), 10));
        assert_eq!(got, [Key::Digit(6)]);
    }

    #[test]
    fn key_sequence_in_order() {
        let (m, mut kp) = rig();
        let mut got = Vec::new();
        for pos in [(1, 3), (3, 3), (4, 4), (0, 2)] {
            got.extend(run(&mut kp, &m, Some(pos), N + 1));
            got.extend(run(&mut kp, &m, None, N + 1));
        }
        assert_eq!(got, [Key::Open, Key::Add, Key::Eq, Key::Del]);
    }

    #[test]
    fn same_key_twice_repeats_after_release() {
        let (m, mut kp) = rig();
        let mut got = Vec::new();
        for _ in 0..2 {
            got.extend(run(&mut kp, &m, Some((4, 0)), N + 1));
            got.extend(run(&mut kp, &m, None, N + 1));
        }
        assert_eq!(got, [Key::Digit(0), Key::Digit(0)]);
    }

    #[test]
    fn two_keys_pressed_together_both_emit_on_consecutive_scans() {
        let (m, mut kp) = rig();
        m.held.set(Some((1, 0)));
        m.held2.set(Some((1, 1)));
        let got: Vec<Option<Key>> = (0..N + 3).map(|_| kp.scan()).collect();
        assert_eq!(got[N - 1], Some(Key::Digit(7)));
        assert_eq!(got[N], Some(Key::Digit(8)));
        assert_eq!(got.iter().flatten().count(), 2);
    }

    #[test]
    fn keymap_has_each_of_the_26_keys_once_and_four_spares() {
        let all: Vec<Key> = KEYMAP.iter().flatten().flatten().copied().collect();
        assert_eq!(all.len(), 26);
        for k in calc_core::keys::ALL_KEYS {
            assert_eq!(all.iter().filter(|x| **x == k).count(), 1, "{k:?}");
        }
        assert_eq!(KEYMAP.iter().flatten().filter(|k| k.is_none()).count(), 4);
        assert!((1..ROWS).all(|r| KEYMAP[r][COLS - 1].is_none()));
    }

    #[test]
    fn keymap_matches_the_spec_layout() {
        use Key::*;
        let rows: [[Key; 6]; 1] = [[Shift, C, Del, Mr, MPlus, Sqrt]];
        assert_eq!(KEYMAP[0].map(|k| k.unwrap()), rows[0]);
        let block = [
            [Digit(7), Digit(8), Digit(9), Open, Close],
            [Digit(4), Digit(5), Digit(6), Mul, Div],
            [Digit(1), Digit(2), Digit(3), Add, Sub],
            [Digit(0), Dot, Spc, Ans, Eq],
        ];
        for (r, row) in block.iter().enumerate() {
            for (c, k) in row.iter().enumerate() {
                assert_eq!(KEYMAP[r + 1][c], Some(*k));
            }
        }
    }

    #[test]
    fn every_key_scans_to_itself() {
        for r in 0..ROWS {
            for c in 0..COLS {
                let (m, mut kp) = rig();
                let got = run(&mut kp, &m, Some((r, c)), N + 2);
                assert_eq!(
                    got,
                    KEYMAP[r][c].into_iter().collect::<Vec<_>>(),
                    "({r},{c})"
                );
            }
        }
    }

    #[test]
    fn two_keys_in_different_rows_and_cols_both_emit() {
        let (m, mut kp) = rig();
        m.held.set(Some((0, 0)));
        m.held2.set(Some((4, 4)));
        let got: Vec<Key> = (0..N + 3).filter_map(|_| kp.scan()).collect();
        assert_eq!(got, [Key::Shift, Key::Eq]);
    }

    #[test]
    fn spares_never_emit() {
        let (m, mut kp) = rig();
        for r in 1..ROWS {
            assert!(run(&mut kp, &m, Some((r, 5)), N + 5).is_empty());
        }
    }

    #[test]
    fn pin_errors_read_as_up() {
        let (m, mut kp) = rig();
        m.fail.set(true);
        assert!(run(&mut kp, &m, Some((1, 0)), N + 5).is_empty());
    }

    #[test]
    fn rows_idle_high_after_scan() {
        let (m, mut kp) = rig();
        kp.scan();
        assert!(m.row_low.iter().all(|r| !r.get()));
    }
}
