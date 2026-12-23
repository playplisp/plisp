//! The FRANKENPLISP board's screen (WS-FW-24): the shell, drawn at 200 × 120, doubled onto the
//! Sharp LS027B7DH01A through [`crate::ls027`]. Target-independent and host-tested. The screen
//! has not been seen working on hardware.
//!
//! The panel has one DISP pin, a 5 V rail that is always on, no EN and no EXTCOMIN (EXTMODE is
//! tied low, so VCOM is the M1 bit of each SPI command). DISP stays high while the shell is off:
//! the shell's off view is a blank screen, and VCOM keeps moving.
//!
//! **SCS frame rate (20 Hz or less, [`crate::ls027`] "Rules the caller keeps").** Every frame this
//! module sends (full writes, partial writes and holds, so animations too) starts
//! [`MIN_FRAME_US`] or more after the one before it. A frame that would come sooner is not
//! dropped: the call waits (through its `delay`), 50 ms at most. [`FrankenScreen::power_on`]
//! ends with the same wait, after the driver's own two frames.
//!
//! **First frame.** Until the first [`FrankenScreen::render_shell`] has written the panel,
//! [`FrankenScreen::keep_alive`] sends holds only. So no blank data write follows the power-on
//! clear: the first data write is the first real screen.
//!
//! **VCOM bound.** M1 toggles on the first frame that comes [`VCOM_TOGGLE_US`] (0.5 s) or more
//! after the last toggle. A data write that would end past that point waits for it first and
//! carries the toggle, so every frame ends with a toggle younger than 0.5 s (one that carries
//! the toggle takes 0.1 s at most). If the caller then polls `keep_alive` again within
//! [`MAX_UNPOLLED_US`] (400 ms: one slow 4 KB sector erase), M1 is never held longer than
//! [`WORST_VCOM_GAP_US`] = 0.5 s + 50 ms (frame spacing) + 400 ms = **0.95 s**.
//!
//! The bound is the caller's to keep: any stretch of more than 450 ms without a poll (two sector
//! erases back to back, for example) can take it past 1 s. The firmware must poll between
//! erases; nothing in this module can check that.

use calc_board::{DisplayPins, FRANKENPLISP, Keys, SharpControl};
use calc_core::view::{ShellView, StatusView};
use calc_device::{DisplayCaps, render_shell_status_caps};
use embedded_hal::delay::DelayNs;
use embedded_hal::digital::OutputPin;
use embedded_hal::spi::SpiBus;

use crate::ls027::{
    self, Error, FrameBuf200x120, FrameBuf400x240, KeepAlive, LinesIdleLow, Ls027, NoPin,
    VCOM_DEADLINE_US, VCOM_TOGGLE_US,
};

/// UART0 TX.
pub const UART_TX: u8 = 28;
/// UART0 RX.
pub const UART_RX: u8 = 29;
/// SPI0 SCK to the panel's SCLK.
pub const SHARP_SCLK: u8 = 22;
/// SPI0 TX to the panel's SI.
pub const SHARP_SI: u8 = 23;
/// The panel's SCS, active high.
pub const SHARP_SCS: u8 = 21;
/// The panel's DISP.
pub const SHARP_DISP: u8 = 9;
/// The amp's shutdown: held low (no sound in this build).
pub const AMP_SD: u8 = 11;
/// The SPI clock.
pub const SPI_HZ: u32 = ls027::SPI_HZ;
/// The pitch of one logical pixel on the glass: two panel pixels, micrometres.
pub const SHARP_PITCH_UM: u32 = 294;
/// What the shell's renderer is told about this screen.
pub const DISPLAY_CAPS: DisplayCaps = DisplayCaps::with_pitch_um(SHARP_PITCH_UM);

/// The shortest time between the starts of two SCS frames: 20 Hz.
pub const MIN_FRAME_US: u64 = 50_000;
/// The longest stretch between two `keep_alive` polls that the VCOM bound allows for: a slow
/// 4 KB flash sector erase.
pub const MAX_UNPOLLED_US: u64 = 400_000;
/// The longest M1 is held, given [`MAX_UNPOLLED_US`] (module doc, "VCOM bound").
pub const WORST_VCOM_GAP_US: u64 = VCOM_TOGGLE_US + MIN_FRAME_US + MAX_UNPOLLED_US;

// The constants above are the board profile's, and the panel file's.
const _: () = {
    use calc_board::panel_data::ls027b7dh01a as panel;
    let b = FRANKENPLISP;
    assert!(b.uart_tx == UART_TX && b.uart_rx == UART_RX);
    let DisplayPins::Sharp(p) = b.display else {
        panic!("FRANKENPLISP has a Sharp panel")
    };
    assert!(p.sclk == SHARP_SCLK && p.si == SHARP_SI && p.scs == SHARP_SCS);
    assert!(matches!(p.control, SharpControl::Disp(SHARP_DISP)));
    assert!(b.sound.amp_sd == AMP_SD);
    assert!(matches!(
        b.keys,
        Keys::Matrix {
            rows: [0, 1, 2, 3, 4],
            cols: [5, 6, 7, 8, 10, 15]
        }
    ));
    assert!(matches!(b.key_c, Some(16)));
    assert!(b.right.a == 17 && b.right.b == 19 && b.right.sw == 18 && b.right.buttons);
    assert!(b.left.is_none());
    assert!(SPI_HZ == 1_000_000);
    assert!(SHARP_PITCH_UM == panel::PITCH_UM.1 * ls027::SCALE as u32);
    assert!(WORST_VCOM_GAP_US <= 1_000_000);
};

/// The time `lines` lines take on the wire at `spi_hz`, microseconds, rounded up.
fn write_us(lines: usize, spi_hz: u32) -> u64 {
    let bits = 8 * (2 + lines * (ls027::LINE_BYTES + 2)) as u64;
    (bits * 1_000_000).div_ceil(spi_hz as u64)
}

/// The panel and its three frames (about 18 KB: keep it in a static, not on a task's stack).
pub struct FrankenScreen<SPI, SCS, DISP> {
    driver: Ls027<SPI, SCS, DISP, NoPin, NoPin, LinesIdleLow>,
    /// The next picture.
    logical: FrameBuf200x120,
    /// The last picture that reached the panel.
    shown: FrameBuf200x120,
    /// What the panel holds, or is about to (its dirty lines).
    panel: FrameBuf400x240,
    spi_hz: u32,
    /// A shell screen has reached the panel since power-on.
    rendered_once: bool,
    /// When the last SCS frame of this module started.
    last_frame_us: Option<u64>,
}

impl<SPI, SCS, DISP> FrankenScreen<SPI, SCS, DISP>
where
    SPI: SpiBus<u8>,
    SCS: OutputPin,
    DISP: OutputPin,
{
    /// Takes SPI0 (mode 0, MSB first, at `spi_hz`) and SCS and DISP, both already low. Sends
    /// nothing. SCLK and SI must idle low ([`LinesIdleLow`]).
    pub fn new(spi: SPI, scs: SCS, disp: DISP, spi_hz: u32) -> Self {
        FrankenScreen {
            driver: Ls027::new(spi, scs, disp, NoPin, None, LinesIdleLow, spi_hz),
            logical: FrameBuf200x120::default(),
            shown: FrameBuf200x120::default(),
            panel: FrameBuf400x240::default(),
            spi_hz,
            rendered_once: false,
            last_frame_us: None,
        }
    }

    /// DISP is high.
    pub fn is_on(&self) -> bool {
        self.driver.is_on()
    }

    /// The last picture that reached the panel.
    pub fn shown(&self) -> &FrameBuf200x120 {
        &self.shown
    }

    /// The M1 level of the last command.
    pub fn vcom(&self) -> bool {
        self.driver.vcom()
    }

    /// The driver's power-on (clear, DISP high, first toggle), then [`MIN_FRAME_US`] so the next
    /// frame keeps the SCS rate. Render the first screen next. Does nothing if already on.
    pub fn power_on(&mut self, now_us: u64, delay: &mut impl DelayNs) -> Result<(), Error> {
        if self.driver.is_on() {
            return Ok(());
        }
        self.driver.power_on(now_us, delay)?;
        delay.delay_us(MIN_FRAME_US as u32);
        Ok(())
    }

    /// Waits until a frame may start (the SCS rate) and, for a data write of `write_us` that
    /// would run past the next VCOM toggle, until that toggle is due, so the write carries it.
    /// Returns the time the frame starts, and records it.
    fn pace(&mut self, now_us: u64, write_us: u64, delay: &mut impl DelayNs) -> u64 {
        let mut t = self
            .last_frame_us
            .map_or(now_us, |last| now_us.max(last + MIN_FRAME_US));
        if !self.driver.vcom_due(t)
            && self.driver.vcom_due(t + write_us)
            && let Some(deadline) = self.driver.vcom_deadline_us()
        {
            t = t.max(deadline - VCOM_DEADLINE_US + VCOM_TOGGLE_US);
        }
        delay.delay_us((t - now_us) as u32);
        self.last_frame_us = Some(t);
        t
    }

    /// The lines the next flush sends.
    fn pending_lines(&self, now_us: u64) -> usize {
        if self.driver.full_refresh_due(now_us) {
            ls027::H
        } else {
            self.panel.dirty_count()
        }
    }

    /// Draws `view` and sends the panel lines that changed; every line the first time and when
    /// the hourly refresh is due. Returns the lines sent; 0 sends nothing. May wait up to about
    /// 0.1 s first (module doc: SCS rate, VCOM bound). An off view is a blank screen: DISP stays
    /// high. After an SPI error the next call sends the lines again. `clock_us` is read once the
    /// picture is drawn: a time from before that would make each wait longer by the drawing.
    pub fn render_shell(
        &mut self,
        view: &ShellView<'_>,
        status: &StatusView,
        clock_us: impl FnOnce() -> u64,
        delay: &mut impl DelayNs,
    ) -> Result<usize, Error> {
        if !self.driver.is_on() {
            return Err(Error::Off);
        }
        // Drawing into a frame buffer cannot fail.
        let _ = render_shell_status_caps(view, status, DISPLAY_CAPS, &mut self.logical);
        self.send(clock_us(), delay)
    }

    /// [`render_shell`](Self::render_shell) for any picture: `draw` fills the whole screen.
    pub fn render(
        &mut self,
        draw: impl FnOnce(&mut FrameBuf200x120),
        clock_us: impl FnOnce() -> u64,
        delay: &mut impl DelayNs,
    ) -> Result<usize, Error> {
        if !self.driver.is_on() {
            return Err(Error::Off);
        }
        draw(&mut self.logical);
        self.send(clock_us(), delay)
    }

    fn send(&mut self, now_us: u64, delay: &mut impl DelayNs) -> Result<usize, Error> {
        if self.rendered_once
            && self.logical == self.shown
            && self.panel.dirty_count() == 0
            && !self.driver.full_refresh_due(now_us)
        {
            return Ok(0);
        }
        self.panel.show_doubled(&self.logical);
        let lines = self.pending_lines(now_us);
        let sent = if lines == 0 {
            0
        } else {
            let t = self.pace(now_us, write_us(lines, self.spi_hz), delay);
            self.driver.flush(&mut self.panel, t, delay)?
        };
        self.shown.clone_from(&self.logical);
        self.rendered_once = true;
        Ok(sent)
    }

    /// The periodic duty: poll it often (module doc, "VCOM bound"). Sends a hold when VCOM is
    /// due, or every line when the hourly refresh is due ([`KeepAlive::FullWrite`]); before the
    /// first screen, holds only.
    pub fn keep_alive(
        &mut self,
        now_us: u64,
        delay: &mut impl DelayNs,
    ) -> Result<KeepAlive, Error> {
        if !self.driver.is_on() {
            return Err(Error::Off);
        }
        let full = self.rendered_once && self.driver.full_refresh_due(now_us);
        if full {
            let t = self.pace(now_us, write_us(ls027::H, self.spi_hz), delay);
            self.driver.keep_alive(&mut self.panel, t, delay)
        } else if self.driver.vcom_due(now_us) {
            let t = self.pace(now_us, 0, delay);
            self.driver.hold(t, delay)?;
            Ok(KeepAlive::Hold)
        } else {
            Ok(KeepAlive::Nothing)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc_core::eval_service::Evaluator;
    use calc_core::services::MemoryServices;
    use calc_core::shell::Shell;
    use core::convert::Infallible;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::vec::Vec;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Ev {
        Scs(bool),
        Disp(bool),
        Byte(u8),
    }

    /// The pin and wire events, with the fake clock's time in ns.
    #[derive(Clone, Default)]
    struct Rec {
        log: Rc<RefCell<Vec<(u64, Ev)>>>,
        ns: Rc<Cell<u64>>,
        fail: Rc<Cell<bool>>,
    }
    impl Rec {
        fn push(&self, e: Ev) {
            self.log.borrow_mut().push((self.ns.get(), e));
        }
        fn now_us(&self) -> u64 {
            self.ns.get() / 1_000
        }
        fn advance_us(&self, us: u64) {
            self.ns.set(self.ns.get() + us * 1_000);
        }
    }

    /// Each byte takes 8 µs (1 MHz).
    struct FakeSpi(Rec);
    struct FakePin(Rec, fn(bool) -> Ev);
    struct FakeDelay(Rec);

    impl embedded_hal::spi::ErrorType for FakeSpi {
        type Error = embedded_hal::spi::ErrorKind;
    }
    impl SpiBus<u8> for FakeSpi {
        fn read(&mut self, _: &mut [u8]) -> Result<(), Self::Error> {
            panic!("the panel is never read")
        }
        fn write(&mut self, words: &[u8]) -> Result<(), Self::Error> {
            if self.0.fail.replace(false) {
                return Err(embedded_hal::spi::ErrorKind::Other);
            }
            for &b in words {
                self.0.push(Ev::Byte(b));
                self.0.advance_us(8);
            }
            Ok(())
        }
        fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> Result<(), Self::Error> {
            panic!("the panel is never read")
        }
        fn transfer_in_place(&mut self, _: &mut [u8]) -> Result<(), Self::Error> {
            panic!("the panel is never read")
        }
        fn flush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }
    impl embedded_hal::digital::ErrorType for FakePin {
        type Error = Infallible;
    }
    impl OutputPin for FakePin {
        fn set_low(&mut self) -> Result<(), Infallible> {
            self.0.push((self.1)(false));
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Infallible> {
            self.0.push((self.1)(true));
            Ok(())
        }
    }
    impl DelayNs for FakeDelay {
        fn delay_ns(&mut self, ns: u32) {
            self.0.ns.set(self.0.ns.get() + ns as u64);
        }
    }

    type Screen = FrankenScreen<FakeSpi, FakePin, FakePin>;

    fn screen() -> (Screen, FakeDelay, Rec) {
        let r = Rec::default();
        let s = FrankenScreen::new(
            FakeSpi(r.clone()),
            FakePin(r.clone(), Ev::Scs),
            FakePin(r.clone(), Ev::Disp),
            SPI_HZ,
        );
        (s, FakeDelay(r.clone()), r)
    }

    /// One SCS-high transfer: its rise time (µs) and bytes.
    fn frames(r: &Rec) -> Vec<(u64, Vec<u8>)> {
        let mut out = Vec::new();
        let mut open: Option<(u64, Vec<u8>)> = None;
        for &(t, e) in r.log.borrow().iter() {
            match e {
                Ev::Scs(true) => open = Some((t / 1_000, Vec::new())),
                Ev::Scs(false) => out.extend(open.take()),
                Ev::Byte(b) => open.as_mut().expect("byte with SCS low").1.push(b),
                Ev::Disp(_) => {}
            }
        }
        out
    }

    type Glass = [[u8; 50]; 240];

    /// The panel memory the wire bytes leave, and the line counts of the data writes.
    fn glass(r: &Rec) -> (Glass, Vec<usize>) {
        let mut g: Glass = [[0xFF; 50]; 240];
        let mut writes = Vec::new();
        for (_, f) in frames(r).into_iter().filter(|f| !f.1.is_empty()) {
            if f[0] & ls027::mode::CLEAR != 0 {
                g = [[0xFF; 50]; 240];
            } else if f[0] & ls027::mode::WRITE != 0 {
                let body = &f[1..f.len() - 1];
                assert_eq!(body.len() % 52, 0);
                for line in body.chunks(52) {
                    let y = line[0].reverse_bits() as usize - 1;
                    assert_eq!(line[0], (y as u8 + 1).reverse_bits());
                    g[y].copy_from_slice(&line[1..51]);
                    assert_eq!(line[51], 0);
                }
                writes.push(body.len() / 52);
            }
        }
        (g, writes)
    }

    /// The 400 × 240 wire image of a 200 × 120 frame, worked out here, pixel by pixel: ink is a
    /// 0 bit, MSB first, each pixel 2 × 2.
    fn doubled(f: &FrameBuf200x120) -> Glass {
        let mut g: Glass = [[0xFF; 50]; 240];
        for (y, line) in g.iter_mut().enumerate() {
            for x in 0..400 {
                if f.page(y / 2 / 8)[x / 2] & (1 << (y / 2 % 8)) != 0 {
                    line[x / 8] &= !(0x80 >> (x % 8));
                }
            }
        }
        g
    }

    fn has_ink(f: &FrameBuf200x120) -> bool {
        (0..15).any(|p| f.page(p).iter().any(|&b| b != 0))
    }

    fn drawn(shell: &Shell) -> FrameBuf200x120 {
        let mut f = FrameBuf200x120::default();
        render_shell_status_caps(&shell.view(), &shell.status(), DISPLAY_CAPS, &mut f).unwrap();
        f
    }

    fn render(s: &mut Screen, d: &mut FakeDelay, r: &Rec, shell: &Shell) -> usize {
        s.render_shell(&shell.view(), &shell.status(), || r.now_us(), d)
            .unwrap()
    }

    /// The calls of the firmware's `clojure_shell` and boot path, on a `MemoryServices`:
    /// `set_keepalive`, `calc_app::bring_over`, `Shell::with_calculator`, `set_evaluator`,
    /// `set_calculator_factory`, `start_calculator`, `set_boot_art`, `boot`.
    ///
    /// Left out, out of the lib's reach: `Shared<FlashServices>` (flash store, saved state and
    /// preferences, the real cancel and busy signals), `fwsvc`'s watchdog feed and keep-alive
    /// (an empty function here), and the random boot picture (picture 0 here).
    fn booted() -> (Shell, MemoryServices) {
        fn feed() {}
        calc_core::clojure_app::set_keepalive(Some(feed));
        let mut svc = MemoryServices::default();
        calc_device::calc_app::bring_over(&mut svc);
        let make = calc_device::calc_app::make;
        let mut shell = Shell::with_calculator(make());
        shell.set_evaluator(
            Evaluator::new(calc_core::Gc::new(|| false), calc_core::Gc::new(|| ())),
            &mut svc,
        );
        shell.set_calculator_factory(make);
        shell.start_calculator(&mut svc);
        shell.set_boot_art(0);
        shell.boot(&mut svc);
        (shell, svc)
    }

    /// Runs the boot animation out, to the Calculator's first screen.
    fn finish_boot(shell: &mut Shell, svc: &mut MemoryServices) {
        for _ in 0..200 {
            svc.tick(50);
            shell.tick(svc);
        }
        assert!(!shell.is_off());
    }

    fn off_shell() -> Shell {
        let (mut shell, mut svc) = booted();
        shell.power_off(&mut svc);
        assert!(shell.is_off());
        shell
    }

    /// Every interval between M1 changes from DISP rising to `now` is `max_us` or less. Returns
    /// the longest.
    fn assert_vcom(r: &Rec, max_us: u64) -> u64 {
        let disp = r
            .log
            .borrow()
            .iter()
            .find(|e| e.1 == Ev::Disp(true))
            .map(|e| e.0 / 1_000)
            .expect("DISP rose");
        assert!(
            !r.log
                .borrow()
                .iter()
                .any(|e| e.1 == Ev::Disp(false) && e.0 / 1_000 > disp)
        );
        let (mut last, mut level, mut longest) = (disp, 0, 0);
        for (t, f) in frames(r).into_iter().filter(|f| !f.1.is_empty()) {
            let m1 = f[0] & ls027::mode::VCOM;
            if t >= disp && m1 != level {
                longest = longest.max(t - last);
                (last, level) = (t, m1);
            }
        }
        longest = longest.max(r.now_us() - last);
        assert!(longest <= max_us, "M1 held {longest} us");
        longest
    }

    fn assert_scs_rate(r: &Rec) {
        for w in frames(r).windows(2) {
            assert!(
                w[1].0 - w[0].0 >= MIN_FRAME_US,
                "SCS {} us apart",
                w[1].0 - w[0].0
            );
        }
    }

    #[test]
    fn pins_and_caps() {
        assert_eq!((UART_TX, UART_RX, AMP_SD), (28, 29, 11));
        assert_eq!(
            (SHARP_SCLK, SHARP_SI, SHARP_SCS, SHARP_DISP),
            (22, 23, 21, 9)
        );
        assert_eq!(FRANKENPLISP.key_c, Some(16));
        assert_eq!(SPI_HZ, 1_000_000);
        use calc_board::panel_data::ls027b7dh01a as p;
        assert_eq!(
            (p::PITCH_UM.1 as f32 * p::SCALE).round() as u32,
            SHARP_PITCH_UM
        );
        assert_eq!(DISPLAY_CAPS, DisplayCaps::with_pitch_um(294));
    }

    #[test]
    fn first_shell_screens_reach_the_wire_doubled() {
        for poll_first in [false, true] {
            for calculator in [false, true] {
                let (mut shell, mut svc) = booted();
                if calculator {
                    finish_boot(&mut shell, &mut svc);
                }
                let expected = drawn(&shell);
                assert!(has_ink(&expected), "calculator: {calculator}");
                let (mut s, mut d, r) = screen();
                s.power_on(r.now_us(), &mut d).unwrap();
                if poll_first {
                    // As long as a slow boot: holds, and no data write before the screen.
                    for _ in 0..300 {
                        r.advance_us(5_000);
                        let k = s.keep_alive(r.now_us(), &mut d).unwrap();
                        assert_ne!(k, KeepAlive::FullWrite);
                    }
                    assert!(glass(&r).1.is_empty());
                }
                assert_eq!(render(&mut s, &mut d, &r, &shell), 240);
                let (g, writes) = glass(&r);
                assert_eq!(writes, [240]);
                assert!(g == doubled(&expected), "poll first: {poll_first}");
                // Nothing changed: nothing sent.
                assert_eq!(render(&mut s, &mut d, &r, &shell), 0);
                assert_scs_rate(&r);
                assert_vcom(&r, 1_000_000);
            }
        }
    }

    #[test]
    fn a_change_sends_its_lines_and_a_failed_write_is_sent_again() {
        let (mut shell, mut svc) = booted();
        let off = off_shell();
        finish_boot(&mut shell, &mut svc);
        let (mut s, mut d, r) = screen();
        s.power_on(r.now_us(), &mut d).unwrap();
        render(&mut s, &mut d, &r, &shell);
        r.fail.set(true);
        let now = r.now_us();
        assert_eq!(
            s.render_shell(&off.view(), &off.status(), || now, &mut d),
            Err(Error::Spi)
        );
        let n = render(&mut s, &mut d, &r, &off);
        assert!(n > 0 && n <= 240);
        assert!(s.is_on());
        assert!(glass(&r).0 == doubled(&drawn(&off)));
        assert!(glass(&r).0 == [[0xFF; 50]; 240], "the off view is blank");
    }

    #[test]
    fn animation_keeps_the_scs_rate_and_vcom() {
        let (mut shell, mut svc) = booted();
        let off = off_shell();
        finish_boot(&mut shell, &mut svc);
        let (mut s, mut d, r) = screen();
        s.power_on(r.now_us(), &mut d).unwrap();
        for i in 0..100 {
            r.advance_us(5_000);
            s.keep_alive(r.now_us(), &mut d).unwrap();
            render(&mut s, &mut d, &r, if i % 2 == 0 { &shell } else { &off });
        }
        assert!(glass(&r).1.len() == 100);
        assert_scs_rate(&r);
        assert_vcom(&r, WORST_VCOM_GAP_US);
    }

    #[test]
    fn vcom_moves_through_a_long_evaluation_and_while_off() {
        let (mut shell, mut svc) = booted();
        finish_boot(&mut shell, &mut svc);
        let (mut s, mut d, r) = screen();
        s.power_on(r.now_us(), &mut d).unwrap();
        render(&mut s, &mut d, &r, &shell);
        // 5 s of evaluation: its step budget polls every millisecond.
        for _ in 0..5_000 {
            r.advance_us(1_000);
            s.keep_alive(r.now_us(), &mut d).unwrap();
        }
        shell.power_off(&mut svc);
        render(&mut s, &mut d, &r, &shell);
        for _ in 0..600 {
            r.advance_us(5_000);
            s.keep_alive(r.now_us(), &mut d).unwrap();
        }
        assert!(s.is_on());
        assert!(r.now_us() > 8_000_000);
        assert_scs_rate(&r);
        assert_vcom(&r, 1_000_000);
    }

    /// 5 s of blocking flash steps with a poll between them only: 50 ms steps and slow 400 ms
    /// erases, the first step starting at many points around the toggle, after a hold and after a
    /// screen write.
    #[test]
    fn vcom_moves_between_blocking_flash_steps() {
        let (mut shell, mut svc) = booted();
        let off = off_shell();
        finish_boot(&mut shell, &mut svc);
        let mut longest = 0;
        for step in [50_000, MAX_UNPOLLED_US] {
            let starts = (0..600).step_by(10).map(|ms| ms * 1_000);
            for start in starts.chain([490_000, 498_000, 499_999, 500_000]) {
                for write in [false, true] {
                    let (mut s, mut d, r) = screen();
                    s.power_on(r.now_us(), &mut d).unwrap();
                    render(&mut s, &mut d, &r, &shell);
                    // To a fresh toggle, then `start` after it.
                    r.advance_us(600_000);
                    assert_eq!(s.keep_alive(r.now_us(), &mut d), Ok(KeepAlive::Hold));
                    r.advance_us(start);
                    if write {
                        render(&mut s, &mut d, &r, &off);
                    } else {
                        s.keep_alive(r.now_us(), &mut d).unwrap();
                    }
                    for _ in 0..5_000_000 / step {
                        r.advance_us(step);
                        s.keep_alive(r.now_us(), &mut d).unwrap();
                    }
                    assert_scs_rate(&r);
                    longest = longest.max(assert_vcom(&r, WORST_VCOM_GAP_US));
                }
            }
        }
        std::println!("longest M1 hold: {longest} us");
    }

    #[test]
    fn the_hourly_refresh_writes_every_line() {
        let (mut shell, mut svc) = booted();
        finish_boot(&mut shell, &mut svc);
        let (mut s, mut d, r) = screen();
        s.power_on(r.now_us(), &mut d).unwrap();
        render(&mut s, &mut d, &r, &shell);
        r.advance_us(ls027::FULL_REFRESH_US);
        assert_eq!(s.keep_alive(r.now_us(), &mut d), Ok(KeepAlive::FullWrite));
        assert_eq!(glass(&r).1, [240, 240]);
        assert!(glass(&r).0 == doubled(&drawn(&shell)));
    }
}
