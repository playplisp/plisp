//! TI TCA8418 key-scan chip over I2C (WS-FW-6 item 5; the board design notes (private for now) §8.1). It scans
//! the 5 × 6 matrix of `calc_device::KEYMAP` and queues presses and releases. Used by the feature `board-pb1-two-wheels`.
//!
//! - **Wiring:** KEYMAP rows on ROW0..ROW4, columns on COL0..COL5, one diode per key (the chip
//!   reports ghosts). Event code = 10 × row + column + 1; bit 7 is 1 for a press.
//! - **INT** is low while an event waits. Call `poll` when it is low; `poll` clears the
//!   status and then drains the queue, so an event that arrives meanwhile pulls INT low again.
//! - **The debounce is the chip's** (25 to 40 ms as described, 60 ms at most); WS-FW accepted it
//!   (WS-FW-5 (d)).
//! - **Lost events.** The queue holds 10, and the chip drops the newest when it is full. So a full
//!   queue, or an error, can hide a release. Then every key that is down is let go: a lost release
//!   of C must not become a 2 s hold, which turns the device off. (A queue of exactly 10 with nothing
//!   lost looks the same: a key still held then reads as up until it is pressed again.)
//! - **After a reset of the chip** it does not scan until `init`.
//!
//! Register numbers: datasheet SCPS215G, from memory except where §8.1 cites them; check on the
//! bench (`init` reads back what it wrote).
use calc_core::Key;
use calc_device::KEYMAP;
use calc_device::keypad::{COLS, ROWS};
use embedded_hal::i2c::I2c;

pub const ADDRESS: u8 = 0x34;
/// The chip's queue.
pub const FIFO: u8 = 10;
/// Times `poll` goes round when events keep coming, so a chip that answers nonsense cannot hold
/// the caller.
const MAX_ROUNDS: usize = 3;

pub mod reg {
    /// Configuration: bit 0 = key event interrupt on.
    pub const CFG: u8 = 0x01;
    /// Interrupt status, write 1 to clear.
    pub const INT_STAT: u8 = 0x02;
    /// Bits 3..0: events waiting.
    pub const KEY_LCK_EC: u8 = 0x03;
    /// The oldest event; a read removes it. 0 = none.
    pub const KEY_EVENT_A: u8 = 0x04;
    /// ROW0..7 to the key matrix.
    pub const KP_GPIO1: u8 = 0x1D;
    /// COL0..7 to the key matrix.
    pub const KP_GPIO2: u8 = 0x1E;
    /// COL8..9 to the key matrix.
    pub const KP_GPIO3: u8 = 0x1F;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    Down(Key),
    Up(Key),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    Bus(E),
    /// `init` read back something else than it wrote: not this chip, or a bad bus.
    Readback,
}

/// Key events from the 1 ms task to the main loop (a long evaluation lets them pile up). When it is
/// full the newest press is dropped, never a release: a key that is down must be let go.
/// A release whose press was dropped reaches the shell with no press pending, which does nothing.
pub struct KeyQueue {
    buf: [KeyEvent; KEY_QUEUE],
    len: usize,
}

/// Three full chip queues.
pub const KEY_QUEUE: usize = 32;

impl KeyQueue {
    pub const fn new() -> Self {
        KeyQueue { buf: [KeyEvent::Up(Key::C); KEY_QUEUE], len: 0 }
    }

    pub fn push(&mut self, e: KeyEvent) {
        if self.len == KEY_QUEUE {
            // Make room for a release by dropping the newest press; a press finds no room.
            let KeyEvent::Up(_) = e else { return };
            match self.buf.iter().rposition(|e| matches!(e, KeyEvent::Down(_))) {
                Some(i) => self.remove(i),
                // All releases: one more is already as good as there, for a key let go before.
                None => return,
            }
        }
        self.buf[self.len] = e;
        self.len += 1;
    }

    fn remove(&mut self, i: usize) {
        self.buf.copy_within(i + 1..self.len, i);
        self.len -= 1;
    }

    pub fn pop(&mut self) -> Option<KeyEvent> {
        if self.len == 0 {
            return None;
        }
        let e = self.buf[0];
        self.remove(0);
        Some(e)
    }
}

impl Default for KeyQueue {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Tca8418<I> {
    i2c: I,
    /// Keys the caller was told are down, one bit per `row * COLS + col`.
    down: u32,
}

impl<I: I2c> Tca8418<I> {
    pub fn new(i2c: I) -> Self {
        Tca8418 { i2c, down: 0 }
    }

    fn write(&mut self, r: u8, v: u8) -> Result<(), Error<I::Error>> {
        self.i2c.write(ADDRESS, &[r, v]).map_err(Error::Bus)
    }

    fn read(&mut self, r: u8) -> Result<u8, Error<I::Error>> {
        let mut b = [0];
        self.i2c.write_read(ADDRESS, &[r], &mut b).map_err(Error::Bus)?;
        Ok(b[0])
    }

    /// Configure the chip after its reset. The caller was told every key is up, or is told now.
    pub fn init(&mut self, each: &mut dyn FnMut(KeyEvent)) -> Result<(), Error<I::Error>> {
        self.release_all(each);
        for (r, v) in [
            (reg::KP_GPIO1, (1u8 << ROWS) - 1),
            (reg::KP_GPIO2, (1u8 << COLS) - 1),
            (reg::KP_GPIO3, 0),
            (reg::CFG, 1),
        ] {
            self.write(r, v)?;
            if self.read(r)? != v {
                return Err(Error::Readback);
            }
        }
        // Anything queued before the matrix was set up is not ours.
        for _ in 0..FIFO {
            if self.read(reg::KEY_EVENT_A)? == 0 {
                break;
            }
        }
        self.write(reg::INT_STAT, 0x1F)
    }

    /// Take the queued events, oldest first. On an error the caller resets the chip (its RESET pin)
    /// and calls `init`; the keys that were down are let go here.
    pub fn poll(&mut self, each: &mut dyn FnMut(KeyEvent)) -> Result<(), Error<I::Error>> {
        let r = self.drain(each);
        if r.is_err() {
            self.release_all(each);
        }
        r
    }

    fn drain(&mut self, each: &mut dyn FnMut(KeyEvent)) -> Result<(), Error<I::Error>> {
        for _ in 0..MAX_ROUNDS {
            // Clear, then look: an event that comes after the clear sets the status again. All
            // bits: CAD is set falsely by real keys of this matrix (the chip's errata).
            self.write(reg::INT_STAT, 0x1F)?;
            let waiting = self.read(reg::KEY_LCK_EC)? & 0x0F;
            if waiting == 0 {
                break;
            }
            for _ in 0..waiting.min(FIFO) {
                let e = self.read(reg::KEY_EVENT_A)?;
                self.event(e, each);
            }
            if waiting >= FIFO {
                // Full: an event may have been dropped, and it may be a release.
                self.release_all(each);
            }
        }
        Ok(())
    }

    fn event(&mut self, e: u8, each: &mut dyn FnMut(KeyEvent)) {
        let Some(n) = (e & 0x7F).checked_sub(1) else {
            return;
        };
        let (row, col) = ((n / 10) as usize, (n % 10) as usize);
        let Some(key) = KEYMAP.get(row).and_then(|r| r.get(col)).copied().flatten() else {
            return;
        };
        let bit = 1 << (row * COLS + col);
        let press = e & 0x80 != 0;
        // A second press, or a release of a key already let go, says nothing new.
        if press != (self.down & bit != 0) {
            self.down ^= bit;
            each(if press { KeyEvent::Down(key) } else { KeyEvent::Up(key) });
        }
    }

    fn release_all(&mut self, each: &mut dyn FnMut(KeyEvent)) {
        for (i, key) in KEYMAP.iter().flatten().enumerate() {
            if self.down & 1 << i != 0 {
                each(KeyEvent::Up(key.expect("only real keys go down")));
            }
        }
        self.down = 0;
    }

    /// A key is down, as far as the events say.
    pub fn any_down(&self) -> bool {
        self.down != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::VecDeque;
    use alloc::vec::Vec;
    use embedded_hal::i2c::{ErrorKind, ErrorType, Operation};
    extern crate alloc;

    /// The chip: registers, the queue, and a bus that can fail after `fail_after` transfers.
    #[derive(Default)]
    struct Chip {
        regs: [u8; 32],
        fifo: VecDeque<u8>,
        cleared: u32,
        fail_after: Option<u32>,
        /// An event that arrives just after a count read that said 0.
        late: Option<u8>,
        /// The key status bit: INT is low.
        int: bool,
    }

    impl ErrorType for &mut Chip {
        type Error = ErrorKind;
    }

    impl I2c for &mut Chip {
        fn transaction(&mut self, a: u8, ops: &mut [Operation<'_>]) -> Result<(), ErrorKind> {
            assert_eq!(a, ADDRESS);
            match &mut self.fail_after {
                Some(0) => return Err(ErrorKind::Other),
                Some(n) => *n -= 1,
                None => {}
            }
            let mut at = 0;
            for op in ops {
                match op {
                    Operation::Write([r, v]) if *r == reg::INT_STAT => {
                        assert_eq!(*v, 0x1F);
                        self.cleared += 1;
                        self.int = false;
                    }
                    Operation::Write([r, v]) => self.regs[*r as usize] = *v,
                    Operation::Write(b) => at = b[0],
                    Operation::Read(b) => {
                        b[0] = match at {
                            reg::KEY_LCK_EC => {
                                let n = self.fifo.len() as u8;
                                if n == 0 && let Some(e) = self.late.take() {
                                    self.fifo.push_back(e);
                                    self.int = true;
                                }
                                n | 0x70
                            }
                            reg::KEY_EVENT_A => self.fifo.pop_front().unwrap_or(0),
                            r => self.regs[r as usize],
                        }
                    }
                }
            }
            Ok(())
        }
    }

    fn code(row: u8, col: u8, press: bool) -> u8 {
        (press as u8) << 7 | (10 * row + col + 1)
    }

    /// `poll` on this chip with these keys down before; the events and what is down after.
    fn poll(chip: &mut Chip, down: u32) -> (Result<(), Error<ErrorKind>>, Vec<KeyEvent>, u32) {
        let mut t = Tca8418 { i2c: chip, down };
        let mut got = Vec::new();
        let r = t.poll(&mut |e| got.push(e));
        (r, got, t.down)
    }

    use KeyEvent::{Down, Up};

    #[test]
    fn init_sets_up_exactly_the_matrix_and_drops_old_events() {
        let mut c = Chip::default();
        c.fifo.extend([code(0, 1, true), code(0, 1, false)]);
        let mut t = Tca8418::new(&mut c);
        t.init(&mut |e| panic!("{e:?}")).unwrap();
        assert_eq!(c.regs[0x1D..=0x1F], [0b1_1111, 0b11_1111, 0]);
        assert_eq!((c.regs[reg::CFG as usize], c.fifo.len(), c.cleared), (1, 0, 1));
    }

    #[test]
    fn init_fails_when_nothing_answers_as_the_chip() {
        struct Zero;
        impl ErrorType for Zero {
            type Error = ErrorKind;
        }
        impl I2c for Zero {
            fn transaction(&mut self, _: u8, _: &mut [Operation<'_>]) -> Result<(), ErrorKind> {
                Ok(())
            }
        }
        assert_eq!(Tca8418::new(Zero).init(&mut |_| {}), Err(Error::Readback));
        let mut c = Chip { fail_after: Some(0), ..Default::default() };
        assert_eq!(Tca8418::new(&mut c).init(&mut |_| {}), Err(Error::Bus(ErrorKind::Other)));
    }

    /// A release that arrives as `poll` ends leaves INT low, so the next `poll` gets it.
    #[test]
    fn an_event_that_arrives_at_the_end_keeps_int_low() {
        let mut c = Chip { late: Some(code(0, 1, false)), int: true, ..Default::default() };
        assert_eq!(poll(&mut c, 0b10), (Ok(()), Vec::new(), 0b10));
        assert!(c.int, "INT still low");
        assert_eq!(poll(&mut c, 0b10), (Ok(()), alloc::vec![Up(Key::C)], 0));
        assert!(!c.int);
    }

    #[test]
    fn every_key_of_the_keymap_goes_down_and_up() {
        for (r, row) in KEYMAP.iter().enumerate() {
            for (k, key) in row.iter().enumerate() {
                let mut c = Chip::default();
                c.fifo.extend([code(r as u8, k as u8, true), code(r as u8, k as u8, false)]);
                let want: Vec<_> = key.iter().flat_map(|&k| [Down(k), Up(k)]).collect();
                assert_eq!(poll(&mut c, 0), (Ok(()), want, 0), "({r}, {k})");
            }
        }
    }

    #[test]
    fn events_keep_their_order_and_a_held_key_stays_down() {
        let mut c = Chip::default();
        c.fifo.extend([code(0, 0, true), code(1, 0, true), code(1, 0, false)]);
        let (r, got, down) = poll(&mut c, 0);
        r.unwrap();
        assert_eq!(got, [Down(Key::Shift), Down(Key::Digit(7)), Up(Key::Digit(7))]);
        assert_eq!(down, 1);
    }

    #[test]
    fn codes_outside_the_matrix_and_repeats_say_nothing() {
        let mut c = Chip::default();
        c.fifo.extend([0, 0x80, code(7, 9, true), code(0, 9, true), code(5, 0, true), 0x7F, 0xFF]);
        c.fifo.extend([code(0, 0, true), code(1, 1, false)]);
        assert_eq!(poll(&mut c, 1), (Ok(()), Vec::new(), 1));
    }

    #[test]
    fn a_full_queue_lets_every_key_go() {
        let mut c = Chip::default();
        c.fifo.push_back(code(0, 1, true)); // C, whose release is the event that was dropped
        for _ in 0..4 {
            c.fifo.extend([code(1, 0, true), code(1, 0, false)]);
        }
        c.fifo.push_back(code(1, 0, true));
        let (r, got, down) = poll(&mut c, 0);
        r.unwrap();
        assert_eq!(got[0], Down(Key::C));
        assert_eq!(got[got.len() - 2..], [Up(Key::C), Up(Key::Digit(7))]);
        assert_eq!(down, 0);
    }

    #[test]
    fn a_bus_error_at_any_transfer_lets_every_key_go() {
        for n in 0..4 {
            let mut c = Chip { fail_after: Some(n), ..Default::default() };
            c.fifo.extend([code(1, 0, true)]);
            let (r, got, down) = poll(&mut c, 0b10);
            if r.is_ok() {
                assert_eq!((got, down), (alloc::vec![Down(Key::Digit(7))], 0b10 | 1 << COLS));
                continue;
            }
            assert!(got.contains(&Up(Key::C)), "{n}: {got:?}");
            let net: i32 = got.iter().map(|e| if matches!(e, Down(_)) { 1 } else { -1 }).sum();
            assert_eq!((net, down), (-1, 0), "{n}");
        }
    }

    #[test]
    fn a_full_key_queue_never_drops_a_release() {
        let mut q = KeyQueue::new();
        for _ in 0..KEY_QUEUE / 2 {
            q.push(Down(Key::Digit(7)));
            q.push(Up(Key::Digit(7)));
        }
        q.push(Down(Key::C));
        q.push(Up(Key::Shift));
        let all: Vec<_> = core::iter::from_fn(|| q.pop()).collect();
        assert_eq!(all.len(), KEY_QUEUE);
        assert_eq!(all[..2], [Down(Key::Digit(7)), Up(Key::Digit(7))]);
        assert_eq!(all.last(), Some(&Up(Key::Shift)));
        assert!(!all.contains(&Down(Key::C)));
        assert_eq!(q.pop(), None);
    }

    /// A chip that always says events wait cannot hold the caller.
    #[test]
    fn poll_ends_on_a_chip_that_answers_nonsense() {
        struct Ones(u32);
        impl ErrorType for &mut Ones {
            type Error = ErrorKind;
        }
        impl I2c for &mut Ones {
            fn transaction(&mut self, _: u8, ops: &mut [Operation<'_>]) -> Result<(), ErrorKind> {
                self.0 += 1;
                for op in ops {
                    if let Operation::Read(b) = op {
                        b.fill(0xFF);
                    }
                }
                Ok(())
            }
        }
        let mut o = Ones(0);
        Tca8418::new(&mut o).poll(&mut |_| {}).unwrap();
        assert!(o.0 <= MAX_ROUNDS as u32 * (FIFO as u32 + 2), "{}", o.0);
    }
}
