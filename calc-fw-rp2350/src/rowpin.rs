//! Key matrix row pins: no row is driven HIGH while another row is driven LOW (contract request
//! WS-FW-4; the CONTRACTS §7.1 text is WS-PL-8).
//!
//! The perfboard matrix has no diodes. When two keys in one column are down, the row under scan
//! (LOW) and the other row are joined through the two switches. If the other row were a push-pull
//! output at idle HIGH, the two outputs would drive against each other. So a row is driven only
//! while it is selected; at every other time it is an input (high impedance).
//!
//! # The sequence (`RowPin`, `OutputPin` for `calc_device::Keypad`)
//!
//! * `new`: release (input). A row never starts as an output.
//! * `set_low()`: set the output level LOW, then turn the output on (`RowDrive::drive_low`).
//! * `set_high()`: set the output level HIGH (the output is still on, so the row goes from LOW to
//!   HIGH at once), hold it for `HIGH_PULSE_NS`, then turn the output off (`release_with_pulse`).
//!
//! The level is always written before the output is enabled, so a pin never drives a level that
//! an earlier user (the other scan path, `CScan` in `fwsvc.rs`) left in the output register.
//!
//! # Why a HIGH pulse, and how long
//!
//! `Keypad::scan` calls `set_high()` on row r and then at once `set_low()` on row r+1, and reads
//! the columns with no delay. If row r were only released, a held key (r,c) would leave row r and
//! column c LOW until the pull-ups (internal, about 50 kOhm, so tau = 50 kOhm x 30 pF = 1.5 us)
//! charge them again. Column c would read LOW during the row r+1 pass: a false key (r+1,c) on
//! every scan (hold SHIFT, get `7`). The push-pull HIGH charges row r and, through the held key,
//! column c in nanoseconds. During the pulse no other row is driven: row r was the only driven
//! row, and the scan selects row r+1 only after `set_high()` returns.
//!
//! Length: the pads run at the reset drive strength, 2 mA (`Flex::new` writes the pad register
//! from 0). The RP2350 datasheet gives VOH >= 2.62 V at the rated current, so the output
//! resistance is at most about (3.3 - 2.62) V / 2 mA = 340 Ohm. The node is two GPIO pads
//! (about 5 pF each), a switch and some perfboard wire: estimate <= 50 pF. Then tau <= 17 ns,
//! and 5 tau (> 99 %) is under 100 ns. `HIGH_PULSE_NS` = 500 ns gives a margin of five or more over
//! that, and also covers the two-cycle input synchronizer before the next column read. The cost is
//! 5 x 0.5 us = 2.5 us per 5 ms scan. To measure at FW-1: the real node capacitance (scope the
//! column of a held key at the end of the pulse).
//!
//! A row also has its pad pull-up on. That is not driving (it cannot fight a LOW row: about 66 uA
//! through the held keys), it keeps a released row at a defined level (no floating input, see
//! RP2350-E9), and it helps the column pull-up recharge.
//!
//! # Host tests
//!
//! The sequencing is generic over `RowDrive`, so the tests below drive the real
//! `calc_device::Keypad::scan` against a simulated diode-less matrix. Only the `Flex` and raw SIO
//! implementations (`#[cfg(target_os = "none")]`) are target code.
use core::convert::Infallible;
use embedded_hal::digital::{ErrorType, OutputPin};

/// How long `set_high()` drives the row HIGH before it releases it (see the module doc).
pub const HIGH_PULSE_NS: u32 = 500;
/// The system clock every cycle count in this firmware assumes: embassy-rp's RP2350 default,
/// which `main` keeps (`embassy_rp::init(Default::default())`). `main` asserts it at boot, so a
/// build that changes the clock stops at once instead of shortening the pulse below.
pub const SYS_CLK_HZ: u32 = 150_000_000;
/// `HIGH_PULSE_NS` in CPU cycles at `SYS_CLK_HZ`. `cortex_m::asm::delay` waits at least this many
/// cycles.
pub const HIGH_PULSE_CYCLES: u32 = (HIGH_PULSE_NS as u64 * SYS_CLK_HZ as u64 / 1_000_000_000) as u32;

/// The four things a row pin does. Each `drive_*` sets the output level first, then turns the
/// output on.
pub trait RowDrive {
    /// Output level LOW, then output enable on.
    fn drive_low(&mut self);
    /// Output level HIGH, then output enable on.
    fn drive_high(&mut self);
    /// Wait `HIGH_PULSE_NS` (the HIGH charges the row and any column joined to it).
    fn hold_high(&mut self);
    /// Output enable off: the pin is an input (high impedance).
    fn release(&mut self);
}

/// Deselect a row: drive it HIGH for `HIGH_PULSE_NS`, then release it.
pub fn release_with_pulse<D: RowDrive>(d: &mut D) {
    d.drive_high();
    d.hold_high();
    d.release();
}

/// Select a row, take one reading, deselect it (`release_with_pulse`). `CScan` uses this; the
/// caller makes sure no other row is driven meanwhile.
pub fn sample_row<D: RowDrive, T>(d: &mut D, read: impl FnOnce() -> T) -> T {
    d.drive_low();
    let v = read();
    release_with_pulse(d);
    v
}

/// A matrix row as `Keypad` sees it: an `OutputPin` whose HIGH is "released".
pub struct RowPin<D> {
    d: D,
}

impl<D: RowDrive> RowPin<D> {
    /// Wraps `d` and releases it: the row starts as an input.
    pub fn new(mut d: D) -> Self {
        d.release();
        RowPin { d }
    }

    pub fn inner(&self) -> &D {
        &self.d
    }
}

impl<D> ErrorType for RowPin<D> {
    type Error = Infallible;
}

impl<D: RowDrive> OutputPin for RowPin<D> {
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.d.drive_low();
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        release_with_pulse(&mut self.d);
        Ok(())
    }
}

/// The SIO GPIO set/clear registers a row uses (RP2350 datasheet, SIO, base 0xd0000000:
/// GPIO_OUT_SET 0x018, GPIO_OUT_CLR 0x020, GPIO_OE_SET 0x038, GPIO_OE_CLR 0x040; rp-pac 7
/// `sio.gpio_out(0)` / `gpio_oe(0)` + `value_set` 0x08 / `value_clr` 0x10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SioReg {
    OutSet,
    OutClr,
    OeSet,
    OeClr,
}

impl SioReg {
    pub const fn offset(self) -> usize {
        match self {
            SioReg::OutSet => 0x018,
            SioReg::OutClr => 0x020,
            SioReg::OeSet => 0x038,
            SioReg::OeClr => 0x040,
        }
    }
}

/// Register writes and a cycle delay: what a row needs from the SIO. A trait so the register order
/// is host-testable.
pub trait Sio {
    fn write(&mut self, reg: SioReg, bits: u32);
    fn delay_cycles(&mut self, cycles: u32);
}

/// A row driven through the SIO set/clear registers (for `CScan`, which runs in an interrupt and
/// does not own the pin). The set/clear registers are atomic, so these writes never race the main
/// loop's `Flex` writes on other bits.
pub struct SioRow<S> {
    pub sio: S,
    pub bit: u32,
}

impl<S: Sio> RowDrive for SioRow<S> {
    fn drive_low(&mut self) {
        self.sio.write(SioReg::OutClr, self.bit);
        self.sio.write(SioReg::OeSet, self.bit);
    }
    fn drive_high(&mut self) {
        self.sio.write(SioReg::OutSet, self.bit);
        self.sio.write(SioReg::OeSet, self.bit);
    }
    fn hold_high(&mut self) {
        self.sio.delay_cycles(HIGH_PULSE_CYCLES);
    }
    fn release(&mut self) {
        self.sio.write(SioReg::OeClr, self.bit);
    }
}

/// The real SIO (GPIO0..31).
#[cfg(target_os = "none")]
pub struct RawSio;

#[cfg(target_os = "none")]
impl RawSio {
    pub const BASE: usize = 0xd000_0000;
    /// GPIO_IN.
    pub const GPIO_IN: usize = Self::BASE + 0x004;

    /// GPIO0..31 input levels.
    pub fn gpio_in() -> u32 {
        // SAFETY: a single-word read of a read-only SIO register.
        unsafe { (Self::GPIO_IN as *const u32).read_volatile() }
    }
}

#[cfg(target_os = "none")]
impl Sio for RawSio {
    fn write(&mut self, reg: SioReg, bits: u32) {
        // SAFETY: a single-word write to an atomic SIO set/clear register; it changes only `bits`.
        unsafe { ((Self::BASE + reg.offset()) as *mut u32).write_volatile(bits) }
    }
    fn delay_cycles(&mut self, cycles: u32) {
        cortex_m::asm::delay(cycles);
    }
}

#[cfg(target_os = "none")]
impl RowDrive for embassy_rp::gpio::Flex<'_> {
    fn drive_low(&mut self) {
        self.set_low();
        self.set_as_output();
    }
    fn drive_high(&mut self) {
        self.set_high();
        self.set_as_output();
    }
    fn hold_high(&mut self) {
        cortex_m::asm::delay(HIGH_PULSE_CYCLES);
    }
    fn release(&mut self) {
        self.set_as_input();
    }
}

/// A matrix row on `pin`: pull-up on, released (input).
#[cfg(target_os = "none")]
pub fn row<'d>(
    pin: embassy_rp::Peri<'d, impl embassy_rp::gpio::Pin>,
) -> RowPin<embassy_rp::gpio::Flex<'d>> {
    let mut f = embassy_rp::gpio::Flex::new(pin);
    f.set_pull(embassy_rp::gpio::Pull::Up);
    RowPin::new(f)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use calc_device::keypad::{COLS, DEBOUNCE_SCANS, KEYMAP, Keypad, ROWS};
    use calc_core::Key;
    use embedded_hal::digital::InputPin;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::string::String;
    use std::vec::Vec;
    use std::format;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Ev {
        Low(usize),
        High(usize),
        Hold(usize),
        Release(usize),
    }

    /// A diode-less 5x6 matrix. Nodes 0..ROWS are rows, ROWS.. are columns. A held key joins its
    /// row and column. A group of joined nodes with a driver takes the driver's level; with no
    /// driver it keeps its charge (pessimistic: any LOW node pulls the group LOW, and the pull-ups
    /// recharge it only in `elapse`, between scans, because `Keypad::scan` has no delays).
    struct Sim {
        oe: [bool; ROWS],
        out: [bool; ROWS],
        level: [bool; ROWS + COLS],
        held: Vec<(usize, usize)>,
        log: Vec<Ev>,
        violations: Vec<String>,
    }

    impl Sim {
        fn new(held: &[(usize, usize)]) -> Rc<RefCell<Sim>> {
            Rc::new(RefCell::new(Sim {
                oe: [false; ROWS],
                out: [true; ROWS],
                level: [true; ROWS + COLS],
                held: held.to_vec(),
                log: Vec::new(),
                violations: Vec::new(),
            }))
        }

        fn groups(&self) -> Vec<Vec<usize>> {
            let mut parent: Vec<usize> = (0..ROWS + COLS).collect();
            fn find(p: &mut [usize], x: usize) -> usize {
                if p[x] == x { x } else { let r = find(p, p[x]); p[x] = r; r }
            }
            for &(r, c) in &self.held {
                let (a, b) = (find(&mut parent, r), find(&mut parent, ROWS + c));
                parent[a] = b;
            }
            let mut out: Vec<(usize, Vec<usize>)> = Vec::new();
            for n in 0..ROWS + COLS {
                let root = find(&mut parent, n);
                match out.iter_mut().find(|(r, _)| *r == root) {
                    Some((_, g)) => g.push(n),
                    None => out.push((root, std::vec![n])),
                }
            }
            out.into_iter().map(|(_, g)| g).collect()
        }

        /// Recompute every node after a pin change, and check the rules.
        fn settle(&mut self, step: Ev) {
            let driving: Vec<usize> = (0..ROWS).filter(|&r| self.oe[r]).collect();
            if driving.len() > 1 {
                self.violations.push(format!("{step:?}: rows {driving:?} driven at once"));
            }
            for g in self.groups() {
                let drivers: Vec<bool> =
                    g.iter().filter(|&&n| n < ROWS && self.oe[n]).map(|&n| self.out[n]).collect();
                let lvl = if drivers.is_empty() {
                    g.iter().all(|&n| self.level[n])
                } else {
                    if drivers.iter().any(|&l| l != drivers[0]) {
                        self.violations.push(format!("{step:?}: drivers fight in {g:?}"));
                    }
                    drivers.iter().all(|&l| l)
                };
                for &n in &g {
                    self.level[n] = lvl;
                }
            }
        }

        /// Time between scans: the pull-ups recharge every undriven node.
        fn elapse(&mut self) {
            for g in self.groups() {
                if !g.iter().any(|&n| n < ROWS && self.oe[n]) {
                    for &n in &g {
                        self.level[n] = true;
                    }
                }
            }
        }
    }

    struct FakeRow(Rc<RefCell<Sim>>, usize);

    impl RowDrive for FakeRow {
        fn drive_low(&mut self) {
            let mut s = self.0.borrow_mut();
            s.out[self.1] = false;
            s.oe[self.1] = true;
            s.log.push(Ev::Low(self.1));
            s.settle(Ev::Low(self.1));
        }
        fn drive_high(&mut self) {
            let mut s = self.0.borrow_mut();
            s.out[self.1] = true;
            s.oe[self.1] = true;
            s.log.push(Ev::High(self.1));
            s.settle(Ev::High(self.1));
        }
        fn hold_high(&mut self) {
            self.0.borrow_mut().log.push(Ev::Hold(self.1));
        }
        fn release(&mut self) {
            let mut s = self.0.borrow_mut();
            s.oe[self.1] = false;
            s.log.push(Ev::Release(self.1));
            s.settle(Ev::Release(self.1));
        }
    }

    struct FakeCol(Rc<RefCell<Sim>>, usize);
    impl ErrorType for FakeCol {
        type Error = Infallible;
    }
    impl InputPin for FakeCol {
        fn is_high(&mut self) -> Result<bool, Infallible> {
            Ok(self.0.borrow().level[ROWS + self.1])
        }
        fn is_low(&mut self) -> Result<bool, Infallible> {
            self.is_high().map(|h| !h)
        }
    }

    fn keypad(sim: &Rc<RefCell<Sim>>) -> Keypad<RowPin<FakeRow>, FakeCol> {
        let rows = core::array::from_fn(|r| RowPin::new(FakeRow(sim.clone(), r)));
        let cols = core::array::from_fn(|c| FakeCol(sim.clone(), c));
        Keypad::new(rows, cols)
    }

    fn scans<R: OutputPin>(sim: &Rc<RefCell<Sim>>, kp: &mut Keypad<R, FakeCol>, n: usize) -> Vec<Key> {
        let mut got = Vec::new();
        for _ in 0..n {
            got.extend(kp.scan());
            sim.borrow_mut().elapse();
        }
        got
    }

    /// Every HIGH is the pulse: `High(r)` is followed at once by `Hold(r)` and `Release(r)`, and a
    /// row is LOW only between its own `Low(r)` and `High(r)`.
    fn assert_pulses_only(log: &[Ev]) {
        for (i, e) in log.iter().enumerate() {
            if let Ev::High(r) = *e {
                assert_eq!(log.get(i + 1), Some(&Ev::Hold(r)), "at {i}: {log:?}");
                assert_eq!(log.get(i + 2), Some(&Ev::Release(r)), "at {i}");
            }
            if let Ev::Low(r) = *e {
                assert_eq!(log.get(i + 1), Some(&Ev::High(r)), "Low({r}) not ended by its pulse");
            }
        }
    }

    const N: usize = DEBOUNCE_SCANS as usize;

    #[test]
    fn a_row_is_an_input_after_construction() {
        let sim = Sim::new(&[]);
        let p = RowPin::new(FakeRow(sim.clone(), 2));
        assert!(!sim.borrow().oe[2]);
        assert_eq!(sim.borrow().log, [Ev::Release(2)]);
        assert_eq!(p.inner().1, 2);
    }

    #[test]
    fn set_low_drives_low() {
        let sim = Sim::new(&[]);
        let mut p = RowPin::new(FakeRow(sim.clone(), 0));
        p.set_low().unwrap();
        let s = sim.borrow();
        assert!(s.oe[0] && !s.out[0] && !s.level[0]);
    }

    #[test]
    fn set_high_pulses_high_then_releases() {
        let sim = Sim::new(&[]);
        let mut p = RowPin::new(FakeRow(sim.clone(), 3));
        p.set_low().unwrap();
        p.set_high().unwrap();
        let s = sim.borrow();
        assert_eq!(
            s.log,
            [Ev::Release(3), Ev::Low(3), Ev::High(3), Ev::Hold(3), Ev::Release(3)]
        );
        assert!(!s.oe[3], "released (high impedance)");
        assert!(s.out[3] && s.level[3], "left charged HIGH");
    }

    #[test]
    fn hold_is_about_half_a_microsecond_at_150_mhz() {
        assert_eq!(HIGH_PULSE_CYCLES, 75);
    }

    /// The checks of WS-FW-4 over the real `Keypad::scan`: at most one row driven at any step, no
    /// drivers fight, a row is HIGH only for its pulse, and the keys read are the keys held.
    fn run_case(held: &[(usize, usize)], want: &[Key]) {
        let sim = Sim::new(held);
        let mut kp = keypad(&sim);
        let got = scans(&sim, &mut kp, N + 20);
        let s = sim.borrow();
        assert!(s.violations.is_empty(), "{held:?}: {:?}", s.violations);
        assert_pulses_only(&s.log);
        assert!(s.oe.iter().all(|o| !o), "every row released after a scan");
        assert_eq!(got, want, "{held:?}");
    }

    #[test]
    fn hold_shift_gives_shift_only() {
        run_case(&[(0, 0)], &[Key::Shift]);
    }

    #[test]
    fn two_keys_in_one_column_never_fight() {
        // `7` and `4`: rows 1 and 2 joined through column 0.
        run_case(&[(1, 0), (2, 0)], &[Key::Digit(7), Key::Digit(4)]);
        run_case(&[(0, 1), (4, 1)], &[Key::C, Key::Dot]);
    }

    #[test]
    fn every_single_key_reads_as_itself() {
        for r in 0..ROWS {
            for c in 0..COLS {
                run_case(&[(r, c)], &KEYMAP[r][c].into_iter().collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn every_held_key_with_every_other_key_has_no_conflict() {
        for a in 0..ROWS * COLS {
            for b in a + 1..ROWS * COLS {
                let held = [(a / COLS, a % COLS), (b / COLS, b % COLS)];
                let sim = Sim::new(&held);
                let mut kp = keypad(&sim);
                let got = scans(&sim, &mut kp, N + 5);
                let s = sim.borrow();
                assert!(s.violations.is_empty(), "{held:?}: {:?}", s.violations);
                assert_pulses_only(&s.log);
                // Two keys never make a third (a ghost needs three keys in a diode-less matrix).
                let want: Vec<Key> = held.iter().filter_map(|&(r, c)| KEYMAP[r][c]).collect();
                assert_eq!(got, want, "{held:?}");
            }
        }
    }

    /// Controls: the simulation does see both faults WS-FW-4 names.
    struct PlainRelease(FakeRow);
    impl ErrorType for PlainRelease {
        type Error = Infallible;
    }
    impl OutputPin for PlainRelease {
        fn set_low(&mut self) -> Result<(), Infallible> {
            self.0.drive_low();
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Infallible> {
            self.0.release();
            Ok(())
        }
    }

    struct PushPull(FakeRow);
    impl ErrorType for PushPull {
        type Error = Infallible;
    }
    impl OutputPin for PushPull {
        fn set_low(&mut self) -> Result<(), Infallible> {
            self.0.drive_low();
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Infallible> {
            self.0.drive_high();
            Ok(())
        }
    }

    #[test]
    fn control_plain_open_drain_gives_a_false_key() {
        let sim = Sim::new(&[(0, 0)]);
        let rows = core::array::from_fn(|r| PlainRelease(FakeRow(sim.clone(), r)));
        let cols = core::array::from_fn(|c| FakeCol(sim.clone(), c));
        let mut kp = Keypad::new(rows, cols);
        let got = scans(&sim, &mut kp, N + 5);
        assert!(got.contains(&Key::Digit(7)), "hold SHIFT gives a false 7: {got:?}");
    }

    #[test]
    fn control_push_pull_idle_high_fights() {
        let sim = Sim::new(&[(1, 0), (2, 0)]);
        let rows = core::array::from_fn(|r| {
            let mut f = FakeRow(sim.clone(), r);
            f.drive_high(); // the old `Output::new(.., Level::High)`
            PushPull(f)
        });
        let cols = core::array::from_fn(|c| FakeCol(sim.clone(), c));
        let mut kp = Keypad::new(rows, cols);
        scans(&sim, &mut kp, 1);
        let v = &sim.borrow().violations;
        assert!(v.iter().any(|s| s.contains("fight")), "{v:?}");
    }

    /// `CScan`'s register order (`sample_row` over `SioRow`).
    #[derive(Default)]
    struct FakeSio {
        log: Vec<(Option<SioReg>, u32)>,
    }
    impl Sio for &mut FakeSio {
        fn write(&mut self, reg: SioReg, bits: u32) {
            self.log.push((Some(reg), bits));
        }
        fn delay_cycles(&mut self, cycles: u32) {
            self.log.push((None, cycles));
        }
    }

    #[test]
    fn cscan_register_sequence() {
        let mut sio = FakeSio::default();
        let bit = 1 << 6;
        let mut row = SioRow { sio: &mut sio, bit };
        let v = sample_row(&mut row, || 42);
        assert_eq!(v, 42);
        use SioReg::*;
        assert_eq!(
            sio.log,
            [
                (Some(OutClr), bit), // level LOW before the output is on: never a HIGH first
                (Some(OeSet), bit),
                // (settle and read: the closure)
                (Some(OutSet), bit), // the pulse: LOW -> HIGH while still enabled
                (Some(OeSet), bit),
                (None, HIGH_PULSE_CYCLES),
                (Some(OeClr), bit), // released
            ]
        );
    }

    #[test]
    fn sio_offsets_match_the_datasheet() {
        // rp-pac 7: gpio_out(0) at 0x10, gpio_oe(0) at 0x30; value_set +0x08, value_clr +0x10.
        assert_eq!(SioReg::OutSet.offset(), 0x10 + 0x08);
        assert_eq!(SioReg::OutClr.offset(), 0x10 + 0x10);
        assert_eq!(SioReg::OeSet.offset(), 0x30 + 0x08);
        assert_eq!(SioReg::OeClr.offset(), 0x30 + 0x10);
    }
}
