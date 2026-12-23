//! The frankenp'lisp's keys (feature `board-frankenplisp`): the whole deck every 5 ms, on its own interrupt, so that a
//! tap during a long picture or a long evaluation is not lost. `calc_fw_rp2350::deck` makes key events and gestures of
//! it; they go to the main loop through `KEYS` and `GQ`, as on the other boards.
//!
//! In the demo image it also tests the wires for touches, and the host may close contacts (`usb.rs`).
use crate::{GQ, KEYS, USES_DCLICK};
use crate::fwsvc::{BUSY, CANCEL, LONG_PENDING};
use calc_core::Key;
use calc_core::wheel::{Gesture, Side};
use calc_fw_rp2350::deck::{self, C, Closed, DOWN, Deck, ENTER, SCAN_MS, UP};
use calc_fw_rp2350::rowpin::{self, RowDrive, sample_row};
use calc_fw_rp2350::tca8418::KeyEvent;
use core::sync::atomic::Ordering;
use embassy_executor::InterruptExecutor;
use embassy_rp::gpio::{Flex, Pin as _, Pull};
use embassy_rp::interrupt;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::peripherals::*;
use embassy_rp::Peri;
use embassy_time::{Duration, Instant, Ticker};

static EXECUTOR: InterruptExecutor = InterruptExecutor::new();

#[interrupt]
unsafe fn SWI_IRQ_2() {
    unsafe { EXECUTOR.on_interrupt() }
}

#[cfg(feature = "demo-reel")]
pub mod test {
    //! What the key test reads (`calc_fw_rp2350::front`).
    use super::Closed;
    use calc_fw_rp2350::deck::WIRES;
    use core::cell::Cell;
    use core::sync::atomic::{AtomicBool, Ordering};
    use embassy_sync::blocking_mutex::CriticalSectionMutex;

    pub type Wires = (u16, [u16; WIRES]);
    /// Closed now, and all that closed since the last [`take`].
    pub(super) static STATE: CriticalSectionMutex<Cell<(Closed, Closed)>> = CriticalSectionMutex::new(Cell::new((0, 0)));
    /// The last wire test: the wires low with none driven, and those low with each one driven.
    pub(super) static WIRE_TEST: CriticalSectionMutex<Cell<Option<Wires>>> = CriticalSectionMutex::new(Cell::new(None));
    /// Contacts that the host holds closed.
    pub(super) static HOST: CriticalSectionMutex<Cell<Closed>> = CriticalSectionMutex::new(Cell::new(0));

    /// The contacts closed now, and all that closed since the last call.
    pub fn take() -> (Closed, Closed) {
        STATE.lock(|s| {
            let v = s.get();
            s.set((v.0, 0));
            v
        })
    }

    /// The wire test since the last call.
    pub fn wires() -> Option<Wires> {
        WIRE_TEST.lock(Cell::take)
    }

    /// The host has closed a contact since the start: what passes the key test then is not the deck.
    pub static BY_HOST: AtomicBool = AtomicBool::new(false);

    /// The host closes a contact, or opens it when it held it closed.
    pub fn host_toggle(contact: u8) {
        BY_HOST.store(true, Ordering::Relaxed);
        HOST.lock(|h| h.set(h.get() ^ 1 << (contact & 63)));
    }

    pub fn host_release() {
        HOST.lock(|h| h.set(0));
    }
}

/// The pins, as in `calc_board::FRANKENPLISP`.
pub struct Pins {
    pub rows: (Peri<'static, PIN_0>, Peri<'static, PIN_1>, Peri<'static, PIN_2>, Peri<'static, PIN_3>, Peri<'static, PIN_4>),
    pub cols: (
        Peri<'static, PIN_5>,
        Peri<'static, PIN_6>,
        Peri<'static, PIN_7>,
        Peri<'static, PIN_8>,
        Peri<'static, PIN_10>,
        Peri<'static, PIN_15>,
    ),
    pub c: Peri<'static, PIN_16>,
    pub up: Peri<'static, PIN_17>,
    pub enter: Peri<'static, PIN_18>,
    pub down: Peri<'static, PIN_19>,
}

const ROWS: usize = 5;
const COLS: usize = 6;
const WIRES: usize = calc_fw_rp2350::deck::WIRES;

pub fn start(p: Pins) {
    let pins = [
        p.rows.0.pin(),
        p.rows.1.pin(),
        p.rows.2.pin(),
        p.rows.3.pin(),
        p.rows.4.pin(),
        p.cols.0.pin(),
        p.cols.1.pin(),
        p.cols.2.pin(),
        p.cols.3.pin(),
        p.cols.4.pin(),
        p.cols.5.pin(),
        p.c.pin(),
        p.up.pin(),
        p.enter.pin(),
        p.down.pin(),
    ];
    assert!(pins.iter().enumerate().all(|(w, n)| *n == deck::pin(w)));
    // Every wire is an input with a pull-up; a row is driven only while it is read (`rowpin`).
    let wire = |mut f: Flex<'static>| {
        f.set_pull(Pull::Up);
        f.release();
        f
    };
    let wires = [
        Flex::new(p.rows.0),
        Flex::new(p.rows.1),
        Flex::new(p.rows.2),
        Flex::new(p.rows.3),
        Flex::new(p.rows.4),
        Flex::new(p.cols.0),
        Flex::new(p.cols.1),
        Flex::new(p.cols.2),
        Flex::new(p.cols.3),
        Flex::new(p.cols.4),
        Flex::new(p.cols.5),
        Flex::new(p.c),
        Flex::new(p.up),
        Flex::new(p.enter),
        Flex::new(p.down),
    ]
    .map(wire);
    interrupt::SWI_IRQ_2.set_priority(Priority::P3);
    EXECUTOR.start(interrupt::SWI_IRQ_2).spawn(run(wires).unwrap());
}

/// Hand wiring is slower than a board.
fn wait_us(us: u32) {
    cortex_m::asm::delay(us * (rowpin::SYS_CLK_HZ / 1_000_000));
}

fn read(wires: &mut [Flex<'static>; WIRES]) -> Closed {
    let (rows, rest) = wires.split_at_mut(ROWS);
    let (cols, own) = rest.split_at(COLS);
    let mut raw: Closed = 0;
    for (r, row) in rows.iter_mut().enumerate() {
        let low = sample_row(row, || {
            wait_us(3);
            cols.iter().enumerate().fold(0, |a, (c, pin)| a | Closed::from(pin.is_low()) << c)
        });
        raw |= low << (r * COLS);
    }
    for (bit, pin) in [C, UP, ENTER, DOWN].into_iter().zip(own) {
        raw |= Closed::from(pin.is_low()) << bit;
    }
    raw
}

/// Drives each wire low by itself and notes which others follow. About 0.4 ms.
#[cfg(feature = "demo-reel")]
fn wire_test(wires: &mut [Flex<'static>; WIRES]) -> test::Wires {
    let low = |wires: &[Flex<'static>; WIRES]| {
        wires.iter().enumerate().fold(0, |a, (n, pin)| a | u16::from(pin.is_low()) << n)
    };
    let idle = low(wires);
    let mut all = [0; WIRES];
    for (w, all) in all.iter_mut().enumerate() {
        wires[w].drive_low();
        wait_us(3);
        *all = low(wires);
        // No pulse high: the wire may be on ground through a key. The pull-up takes about 5 us per 100 pF.
        wires[w].release();
        wait_us(25);
    }
    (idle, all)
}

#[embassy_executor::task]
async fn run(mut wires: [Flex<'static>; WIRES]) {
    let mut deck = Deck::new();
    let mut dclick = true;
    let mut ticker = Ticker::every(Duration::from_millis(SCAN_MS));
    #[cfg(feature = "demo-reel")]
    let (mut was, mut turn) = (0, 0u32);
    loop {
        ticker.next().await;
        let raw = read(&mut wires);
        #[cfg(feature = "demo-reel")]
        let raw = raw | test::HOST.lock(|h| h.get());
        let want = USES_DCLICK.load(Ordering::Acquire);
        if want != dclick {
            deck.set_uses_double_click(want);
            dclick = want;
        }
        let on_key = |e| {
            // C stops an evaluation that runs.
            if e == KeyEvent::Down(Key::C) && BUSY.load(Ordering::Acquire) {
                CANCEL.store(true, Ordering::Release);
            }
            KEYS.lock(|q| q.borrow_mut().push(e));
        };
        let on_wheel = |g| {
            GQ.lock(|q| {
                if g == Gesture::LongPress {
                    LONG_PENDING.store(true, Ordering::Release);
                }
                q.borrow_mut().push(Side::Right, g);
            });
        };
        deck.step(Instant::now().as_millis(), raw, on_key, on_wheel);
        #[cfg(feature = "demo-reel")]
        {
            let now = deck.closed();
            test::STATE.lock(|s| s.set((now, s.get().1 | now & !was)));
            was = now;
            turn += 1;
            if turn.is_multiple_of(100) {
                let found = wire_test(&mut wires);
                test::WIRE_TEST.lock(|t| t.set(Some(found)));
            }
        }
    }
}
