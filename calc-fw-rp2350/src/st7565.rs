//! ST7565R display driver over 4-wire SPI (WS-FW-2): SCL, SI, A0 (data/command), CS1B and /RES.
//! Target-independent (embedded-hal 1 traits only) and host-tested with a fake bus that records
//! every byte and pin edge.
//!
//! Source for every value, unless a comment says otherwise: Newhaven NHD-C12864FA-RN-FTW-3V
//! product specification, initial release 2025-03-06 ("the datasheet" below), read 2026-11-20:
//! p.3 (driving mode "1/65 Duty, 1/9 Bias"), p.4 (pins: A0=1 data, A0=0 command; CS1B active
//! LOW; /RES active LOW), p.8 (4-wire SPI timing), p.9 (reset timing), p.10 ("Example
//! Initialization Program").
//!
//! The bus is an `SpiBus` plus a chip-select `OutputPin` (no `SpiDevice`: that needs
//! `embedded-hal-bus`, which is not in Cargo.lock). The driver holds CS1B LOW for one whole
//! command or flush and calls `SpiBus::flush` before it changes A0 or CS1B, so the last bit has
//! left the wire first (datasheet p.8: tSAH 10 ns, tCSH 40 ns).
//!
//! Pin levels: the caller builds every output with its idle level already written (CS1B HIGH,
//! /RES HIGH, A0 LOW) before the output is enabled, the WS-FW-4 lesson; embassy-rp's
//! `Output::new(pin, level)` does it in that order.
use crate::framebuf::FrameBuf128x64;
use embedded_hal::delay::DelayNs;
use embedded_hal::digital::OutputPin;
use embedded_hal::spi::SpiBus;

/// Columns of display RAM in the ST7565R (132 segment outputs); the glass shows 128 of them.
pub const RAM_COLUMNS: u8 = 132;
/// Pages of display RAM that hold the picture (page 8, the icon row, is not used).
pub const PAGES: u8 = 8;

/// Command bytes (A0 LOW). The ST7565R command set; the datasheet p.10 uses each of these.
pub mod cmd {
    /// Display OFF.
    pub const DISPLAY_OFF: u8 = 0xAE;
    /// Display ON.
    pub const DISPLAY_ON: u8 = 0xAF;
    /// Display start line 0 (0x40 | line). ST7565R reset default; sent so the state is known.
    pub const START_LINE_0: u8 = 0x40;
    /// Page address (0xB0 | page).
    pub const PAGE: u8 = 0xB0;
    /// Column address, high nibble (0x10 | high).
    pub const COL_HIGH: u8 = 0x10;
    /// Column address, low nibble (0x00 | low).
    pub const COL_LOW: u8 = 0x00;
    /// ADC select normal: RAM column 0 drives SEG0. Datasheet p.10 (0xA0).
    pub const ADC_NORMAL: u8 = 0xA0;
    /// ADC select reverse: RAM column 0 drives SEG131 (mirrors left-right).
    pub const ADC_REVERSE: u8 = 0xA1;
    /// LCD bias 1/9. Datasheet p.3 ("1/9 Bias") and p.10 (0xA2).
    pub const BIAS_1_9: u8 = 0xA2;
    /// Normal display (RAM bit 1 = dark pixel). ST7565R reset default; sent so the state is known.
    pub const NORMAL: u8 = 0xA6;
    /// Display all points on. With the display off this is the ST7565R's power save (sleep) mode:
    /// the booster and the LCD drivers stop, the RAM is kept (controller datasheet, from memory; checked in FW-1). The static indicator is off
    /// from reset, so this is sleep, not standby.
    pub const ALL_POINTS_ON: u8 = 0xA5;
    /// Display all points normal (not forced on). ST7565R reset default; sent so it is known.
    pub const ALL_POINTS_NORMAL: u8 = 0xA4;
    /// COM output scan direction normal: COM0 at the top. Datasheet p.10 (0xC0).
    pub const COM_NORMAL: u8 = 0xC0;
    /// COM output scan direction reverse (flips top-bottom).
    pub const COM_REVERSE: u8 = 0xC8;
    /// Power control: booster, regulator and follower all on. Datasheet p.10 (0x2F).
    pub const POWER_ALL_ON: u8 = 0x2F;
    /// V0 regulator internal resistor ratio (0x20 | ratio, ratio 0..=7).
    pub const RESISTOR_RATIO: u8 = 0x20;
    /// Electronic volume (contrast) mode set; the next byte is the level, 0..=63.
    pub const VOLUME: u8 = 0x81;
}

/// The facts of one panel that the controller cannot know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelConfig {
    /// The RAM column that the panel's left-most visible pixel is wired to.
    pub col_offset: u8,
    /// ADC (segment) direction: `false` = normal (0xA0).
    pub adc_reverse: bool,
    /// COM (row) direction: `false` = normal (0xC0).
    pub com_reverse: bool,
    /// V0 regulator resistor ratio, 0..=7.
    pub resistor_ratio: u8,
    /// Electronic volume (contrast) after init, 0..=63.
    pub contrast: u8,
}

/// NHD-C12864FA-RN-FTW-3V (PB1-02).
///
/// ADC normal, COM normal, ratio 1 (0x21) and volume 0x3F are the datasheet's p.10 values.
/// `col_offset` 0 is NOT in the datasheet: it is our reading of ADC normal (column 0 drives SEG0,
/// and with 132 columns of RAM the 128 visible ones are either 0..=127 or 4..=131). The panel
/// test image checks it: its 1-pixel border must show on all four edges (PANEL-TEST.md). If the
/// left edge is missing, set it to 4.
pub const NHD_C12864FA: PanelConfig = PanelConfig {
    col_offset: 0,
    adc_reverse: false,
    com_reverse: false,
    resistor_ratio: 1,
    contrast: 0x3F,
};

/// Reset LOW pulse, microseconds. Datasheet p.9: tRW 1.0 µs minimum; 10 µs for margin.
pub const RESET_LOW_US: u32 = 10;
/// Wait after reset goes HIGH, microseconds. Datasheet p.9: tR 1.0 µs maximum; 10 µs for margin.
pub const RESET_WAIT_US: u32 = 10;
/// Wait after the power control command, milliseconds, before the RAM is cleared and the display
/// turned on. Not in the datasheet's p.10 example (it has no waits); the ST7565R's internal
/// booster needs time to charge the capacitors on pins 16–27. 5 ms is our margin, to check on
/// the panel: a picture that comes up faint, then darkens, means it is too short (harmless).
pub const POWER_SETTLE_MS: u32 = 5;

/// The highest SPI clock the datasheet allows: p.8, tSCYC 50 ns minimum = 20 MHz.
pub const SPI_MAX_HZ: u32 = 20_000_000;

/// A bus or pin error. The inner errors are dropped: the firmware cannot act on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Spi,
    Pin,
}

/// The init sequence for `cfg`, every byte with A0 LOW, in order. The first eight bytes are
/// the datasheet's p.10 sequence (with `cfg`'s values); the last three are ST7565R reset
/// defaults, sent so that the state does not depend on the reset.
pub fn init_commands(cfg: &PanelConfig) -> [u8; 11] {
    [
        if cfg.adc_reverse { cmd::ADC_REVERSE } else { cmd::ADC_NORMAL },
        cmd::DISPLAY_OFF,
        if cfg.com_reverse { cmd::COM_REVERSE } else { cmd::COM_NORMAL },
        cmd::BIAS_1_9,
        cmd::POWER_ALL_ON,
        cmd::RESISTOR_RATIO | (cfg.resistor_ratio & 0x07),
        cmd::VOLUME,
        cfg.contrast & 0x3F,
        cmd::START_LINE_0,
        cmd::NORMAL,
        cmd::ALL_POINTS_NORMAL,
    ]
}

/// The three command bytes that put the RAM address at `page`, `column`.
pub fn address(page: u8, column: u8) -> [u8; 3] {
    [
        cmd::PAGE | (page & 0x0F),
        cmd::COL_HIGH | (column >> 4),
        cmd::COL_LOW | (column & 0x0F),
    ]
}

/// The ST7565R on 4-wire SPI.
pub struct St7565<SPI, CS, A0, RST> {
    spi: SPI,
    cs: CS,
    a0: A0,
    rst: RST,
    cfg: PanelConfig,
}

impl<SPI, CS, A0, RST> St7565<SPI, CS, A0, RST>
where
    SPI: SpiBus<u8>,
    CS: OutputPin,
    A0: OutputPin,
    RST: OutputPin,
{
    /// Takes the bus and three outputs that already sit at CS1B HIGH, A0 LOW, /RES HIGH.
    /// Sends nothing.
    pub fn new(spi: SPI, cs: CS, a0: A0, rst: RST, cfg: PanelConfig) -> Self {
        St7565 { spi, cs, a0, rst, cfg }
    }

    /// The panel facts this driver was built with.
    pub fn config(&self) -> PanelConfig {
        self.cfg
    }

    /// Hardware reset (/RES LOW for `RESET_LOW_US`, then wait `RESET_WAIT_US`), the init
    /// sequence, `POWER_SETTLE_MS`, all 132 × 8 RAM bytes cleared, display ON.
    pub fn init(&mut self, delay: &mut impl DelayNs) -> Result<(), Error> {
        self.cs.set_high().map_err(|_| Error::Pin)?;
        self.rst.set_low().map_err(|_| Error::Pin)?;
        delay.delay_us(RESET_LOW_US);
        self.rst.set_high().map_err(|_| Error::Pin)?;
        delay.delay_us(RESET_WAIT_US);
        self.command(&init_commands(&self.cfg))?;
        delay.delay_ms(POWER_SETTLE_MS);
        self.clear_ram()?;
        self.command(&[cmd::DISPLAY_ON])
    }

    /// Writes 0 to every RAM column (all 132, so the 4 columns outside the glass are also known).
    pub fn clear_ram(&mut self) -> Result<(), Error> {
        let zeros = [0u8; RAM_COLUMNS as usize];
        self.select()?;
        for page in 0..PAGES {
            self.send(false, &address(page, 0))?;
            self.send(true, &zeros)?;
        }
        self.deselect()
    }

    /// Electronic volume (contrast), 0..=63; higher is darker.
    pub fn set_contrast(&mut self, level: u8) -> Result<(), Error> {
        self.cfg.contrast = level & 0x3F;
        self.command(&[cmd::VOLUME, level & 0x3F])
    }

    /// Display ON (0xAF) or OFF (0xAE). OFF keeps the RAM; ON shows it again.
    pub fn set_display_on(&mut self, on: bool) -> Result<(), Error> {
        self.command(&[if on { cmd::DISPLAY_ON } else { cmd::DISPLAY_OFF }])
    }

    /// Power save (sleep) on or off. The RAM is kept. Off also turns the display on.
    pub fn set_power_save(&mut self, on: bool) -> Result<(), Error> {
        if on {
            self.command(&[cmd::DISPLAY_OFF, cmd::ALL_POINTS_ON])
        } else {
            self.command(&[cmd::ALL_POINTS_NORMAL, cmd::DISPLAY_ON])
        }
    }

    /// Sends the frame buffer: for each of the 8 pages, the page and column address (with the
    /// panel's column offset, A0 LOW), then 128 data bytes (A0 HIGH). 8 × (3 + 128) = 1,048
    /// bytes (WS-FW README, display flush budget).
    pub fn flush(&mut self, fb: &FrameBuf128x64) -> Result<(), Error> {
        self.select()?;
        for page in 0..PAGES {
            self.send(false, &address(page, self.cfg.col_offset))?;
            self.send(true, fb.page(page as usize))?;
        }
        self.deselect()
    }

    /// Command bytes (A0 LOW) in one CS1B frame.
    pub fn command(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.select()?;
        self.send(false, bytes)?;
        self.deselect()
    }

    /// Gives the bus and pins back.
    pub fn release(self) -> (SPI, CS, A0, RST) {
        (self.spi, self.cs, self.a0, self.rst)
    }

    fn select(&mut self) -> Result<(), Error> {
        self.cs.set_low().map_err(|_| Error::Pin)
    }

    fn deselect(&mut self) -> Result<(), Error> {
        self.spi.flush().map_err(|_| Error::Spi)?;
        self.cs.set_high().map_err(|_| Error::Pin)
    }

    fn send(&mut self, data: bool, bytes: &[u8]) -> Result<(), Error> {
        // The previous bytes must be out before A0 changes (tSAH).
        self.spi.flush().map_err(|_| Error::Spi)?;
        if data {
            self.a0.set_high().map_err(|_| Error::Pin)?;
        } else {
            self.a0.set_low().map_err(|_| Error::Pin)?;
        }
        self.spi.write(bytes).map_err(|_| Error::Spi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::convert::Infallible;
    use embedded_graphics::Pixel;
    use embedded_graphics::pixelcolor::BinaryColor;
    use embedded_graphics::prelude::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::vec::Vec;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Ev {
        Cs(bool),
        A0(bool),
        Rst(bool),
        Byte(u8),
        Flush,
        DelayNs(u32),
    }

    type Log = Rc<RefCell<Vec<Ev>>>;

    struct FakeSpi(Log);
    struct FakePin(Log, fn(bool) -> Ev);
    struct FakeDelay(Log);

    impl embedded_hal::spi::ErrorType for FakeSpi {
        type Error = Infallible;
    }
    impl SpiBus<u8> for FakeSpi {
        fn read(&mut self, _: &mut [u8]) -> Result<(), Infallible> {
            panic!("the driver never reads")
        }
        fn write(&mut self, words: &[u8]) -> Result<(), Infallible> {
            self.0.borrow_mut().extend(words.iter().map(|&b| Ev::Byte(b)));
            Ok(())
        }
        fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> Result<(), Infallible> {
            panic!("the driver never reads")
        }
        fn transfer_in_place(&mut self, _: &mut [u8]) -> Result<(), Infallible> {
            panic!("the driver never reads")
        }
        fn flush(&mut self) -> Result<(), Infallible> {
            self.0.borrow_mut().push(Ev::Flush);
            Ok(())
        }
    }
    impl embedded_hal::digital::ErrorType for FakePin {
        type Error = Infallible;
    }
    impl OutputPin for FakePin {
        fn set_low(&mut self) -> Result<(), Infallible> {
            self.0.borrow_mut().push((self.1)(false));
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Infallible> {
            self.0.borrow_mut().push((self.1)(true));
            Ok(())
        }
    }
    impl DelayNs for FakeDelay {
        fn delay_ns(&mut self, ns: u32) {
            self.0.borrow_mut().push(Ev::DelayNs(ns));
        }
    }

    fn driver() -> (St7565<FakeSpi, FakePin, FakePin, FakePin>, FakeDelay, Log) {
        let log: Log = Rc::default();
        let d = St7565::new(
            FakeSpi(log.clone()),
            FakePin(log.clone(), Ev::Cs),
            FakePin(log.clone(), Ev::A0),
            FakePin(log.clone(), Ev::Rst),
            NHD_C12864FA,
        );
        (d, FakeDelay(log.clone()), log)
    }

    /// Every byte with the A0 level it was sent at. Panics if a byte goes out with CS1B HIGH,
    /// or if A0 or CS1B changes while bytes may still be on the wire (no `flush` since).
    fn bytes(log: &[Ev]) -> Vec<(bool, u8)> {
        let (mut cs_low, mut a0, mut pending) = (false, false, false);
        let mut out = Vec::new();
        for e in log {
            match *e {
                Ev::Cs(level) => {
                    assert!(!pending, "CS1B changed before the bus was flushed");
                    cs_low = !level;
                }
                Ev::A0(level) => {
                    assert!(!pending, "A0 changed before the bus was flushed");
                    a0 = level;
                }
                Ev::Byte(b) => {
                    assert!(cs_low, "byte 0x{b:02X} sent with CS1B HIGH");
                    pending = true;
                    out.push((a0, b));
                }
                Ev::Flush => pending = false,
                Ev::Rst(_) | Ev::DelayNs(_) => {}
            }
        }
        assert!(!pending, "bytes left unflushed at the end");
        out
    }

    fn commands(b: &[(bool, u8)]) -> Vec<u8> {
        b.iter().filter(|(a0, _)| !a0).map(|&(_, x)| x).collect()
    }

    #[test]
    fn init_sequence_is_the_datasheet_one_plus_known_defaults() {
        assert_eq!(
            init_commands(&NHD_C12864FA),
            [0xA0, 0xAE, 0xC0, 0xA2, 0x2F, 0x21, 0x81, 0x3F, 0x40, 0xA6, 0xA4]
        );
        let flipped = PanelConfig { adc_reverse: true, com_reverse: true, ..NHD_C12864FA };
        let c = init_commands(&flipped);
        assert_eq!((c[0], c[2]), (0xA1, 0xC8));
    }

    #[test]
    fn reset_comes_first_with_its_timing() {
        let (mut d, mut delay, log) = driver();
        d.init(&mut delay).unwrap();
        let log = log.borrow();
        // CS1B HIGH, /RES LOW, ≥ 1 µs (p.9 tRW), /RES HIGH, ≥ 1 µs (p.9 tR), then the first byte.
        assert_eq!(log[0], Ev::Cs(true));
        assert_eq!(log[1], Ev::Rst(false));
        assert_eq!(log[2], Ev::DelayNs(RESET_LOW_US * 1_000));
        assert_eq!(log[3], Ev::Rst(true));
        assert_eq!(log[4], Ev::DelayNs(RESET_WAIT_US * 1_000));
        assert!(RESET_LOW_US >= 1 && RESET_WAIT_US >= 1);
        assert!(log[..5].iter().all(|e| !matches!(e, Ev::Byte(_))));
        // /RES is touched only there.
        assert_eq!(log.iter().filter(|e| matches!(e, Ev::Rst(_))).count(), 2);
    }

    #[test]
    fn init_bytes_in_order_with_a0_low_then_clear_then_on() {
        let (mut d, mut delay, log) = driver();
        d.init(&mut delay).unwrap();
        let log = log.borrow();
        let b = bytes(&log);
        let init = init_commands(&NHD_C12864FA);
        assert!(b[..11].iter().all(|(a0, _)| !a0), "init bytes go with A0 LOW");
        assert_eq!(b[..11].iter().map(|&(_, x)| x).collect::<Vec<_>>(), init);
        // The power settle wait sits between the init bytes and the RAM clear.
        let settle = log.iter().position(|e| *e == Ev::DelayNs(POWER_SETTLE_MS * 1_000_000));
        let last_init = log.iter().position(|e| *e == Ev::Byte(0xA4)).unwrap();
        assert!(settle.unwrap() > last_init);
        // RAM clear: 8 pages × (address at column 0, 132 zeros), then display ON last.
        let mut i = 11;
        for page in 0..8u8 {
            assert_eq!(&b[i..i + 3], &[(false, 0xB0 | page), (false, 0x10), (false, 0x00)]);
            i += 3;
            assert!(b[i..i + 132].iter().all(|&e| e == (true, 0)));
            i += 132;
        }
        assert_eq!(&b[i..], &[(false, 0xAF)]);
        assert_eq!(*log.last().unwrap(), Ev::Cs(true));
    }

    #[test]
    fn flush_sends_8_pages_of_address_then_128_data_bytes() {
        let (mut d, _delay, log) = driver();
        let mut fb = FrameBuf128x64::default();
        Pixel(Point::new(0, 0), BinaryColor::On).draw(&mut fb).unwrap();
        Pixel(Point::new(127, 63), BinaryColor::On).draw(&mut fb).unwrap();
        d.flush(&fb).unwrap();
        let log = log.borrow();
        let b = bytes(&log);
        assert_eq!(b.len(), 1_048, "the WS-FW-3 byte count");
        for page in 0..8usize {
            let at = page * 131;
            assert_eq!(
                &b[at..at + 3],
                &[(false, 0xB0 | page as u8), (false, 0x10), (false, 0x00)],
                "page {page}: page address, column high, column low, A0 LOW"
            );
            let data: Vec<u8> = b[at + 3..at + 131]
                .iter()
                .map(|&(a0, x)| {
                    assert!(a0, "data bytes go with A0 HIGH");
                    x
                })
                .collect();
            assert_eq!(data.as_slice(), fb.page(page).as_slice());
        }
        assert_eq!(b[3], (true, 0x01), "top-left pixel = bit 0 of the first data byte");
        assert_eq!(b[7 * 131 + 3 + 127], (true, 0x80), "bottom-right = bit 7 of the last byte");
        // One CS1B frame for the whole flush.
        assert_eq!(log.iter().filter(|e| **e == Ev::Cs(false)).count(), 1);
        assert_eq!(*log.last().unwrap(), Ev::Cs(true));
    }

    #[test]
    fn column_offset_moves_the_column_address_only() {
        let log: Log = Rc::default();
        let mut d = St7565::new(
            FakeSpi(log.clone()),
            FakePin(log.clone(), Ev::Cs),
            FakePin(log.clone(), Ev::A0),
            FakePin(log.clone(), Ev::Rst),
            PanelConfig { col_offset: 4, ..NHD_C12864FA },
        );
        d.flush(&FrameBuf128x64::default()).unwrap();
        let b = bytes(&log.borrow());
        assert_eq!(&b[..3], &[(false, 0xB0), (false, 0x10), (false, 0x04)]);
        assert_eq!(address(7, 0x83), [0xB7, 0x18, 0x03]);
        assert_eq!(b.len(), 1_048);
    }

    #[test]
    fn power_save_on_and_off() {
        let (mut d, _delay, log) = driver();
        let n = commands(&bytes(&log.borrow())).len();
        d.set_power_save(true).unwrap();
        d.set_power_save(false).unwrap();
        let b = bytes(&log.borrow());
        assert_eq!(commands(&b)[n..], [0xAE, 0xA5, 0xA4, 0xAF]);
    }

    #[test]
    fn contrast_and_display_on_off() {
        let (mut d, _delay, log) = driver();
        d.set_contrast(0x20).unwrap();
        d.set_contrast(0xFF).unwrap();
        d.set_display_on(false).unwrap();
        d.set_display_on(true).unwrap();
        let b = bytes(&log.borrow());
        assert_eq!(commands(&b), [0x81, 0x20, 0x81, 0x3F, 0xAE, 0xAF]);
        assert_eq!(commands(&b).len(), b.len(), "all commands, A0 LOW");
        assert_eq!(d.config().contrast, 0x3F);
    }

    #[test]
    fn the_spi_clock_limit_is_the_datasheets() {
        // p.8: tSCYC ≥ 50 ns.
        assert_eq!(1_000_000_000 / SPI_MAX_HZ, 50);
    }
}
