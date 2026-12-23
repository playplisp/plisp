//! Sharp LS027B7DH01A memory LCD driver (WS-FW-5 part (a)): 400 × 240, 1 bit per pixel, SPI
//! write only. Target-independent (embedded-hal 1 traits only) and host-tested with a fake bus
//! that records every byte and pin edge with a time stamp. No board uses it yet: the p'lisp
//! graph has no board, so there are no pins and no feature in `main.rs`.
//!
//! **The logical screen at 2 ×** (CADR-0197, SCR1-T8). The code draws a 200 × 120 frame
//! ([`FrameBuf200x120`], the panel file's logical size) and [`FrameBuf400x240::show_doubled`]
//! makes each of its pixels a 2 × 2 block; nothing draws at 400 × 240. A const check ties the
//! sizes to `calc_board::panel_data`. The Sharp's 2-hour still-image limit is
//! [`FULL_REFRESH_US`] (every line again each hour) through [`Ls027::keep_alive`].
//!
//! Sources, unless a comment says otherwise:
//! - "Sharp spec": the LS027B7DH01A specification, as the board design notes (private for now) §3.1 and §3.2
//!   cite it (WS-HW's reading, 2026-11-20). This driver did not read the sheet again.
//! - "TI datasheet": TPS61099x SLVSD88M, as the board design notes (private for now) §4.1 cites it.
//! - "WS-FW-5 Answer": `docs/plans/contract-requests/WS-FW-5.md`, (d) VCOM option 1: EXTMODE
//!   low, so VCOM is the M1 bit of each SPI command, and the firmware wakes at least every 0.9 s.
//!
//! **Wire bit order.** The panel takes, per command, the mode bits first (M0, M1, M2, then 5
//! unused bits), and per line an 8-bit address with its *lowest* bit first, then 400 pixel bits
//! with pixel 1 (the left one) first (Sharp spec §6-5, §6-6; the board design notes (private for now) §3.2). This driver
//! hands bytes to an **MSB-first** `SpiBus` (the RP2350's PL022 in Motorola SPI format shifts
//! the MSB first; embedded-hal leaves the bit order to the bus). So:
//! - mode byte: M0 = bit 7 (0x80), M1 = bit 6 (0x40), M2 = bit 5 (0x20);
//! - line address: `line.reverse_bits()` (line 1 = 0x80, line 2 = 0x40, line 240 = 0x0F);
//! - data: pixel 1 of each group of 8 is **bit 7** of its byte (MSB-first within the byte).
//!
//! An LSB-first bus would need the mode byte 0x01/0x02/0x04, the address as it is and pixel 1 at
//! bit 0 (that is the byte layout of Adafruit's Sharp memory LCD library, which sets its bus
//! LSB-first; WS-FW's memory, not read in this work). Same bits on the wire.
//!
//! **Pixel polarity.** A data bit 1 is white and 0 is black ("normally white"; the M2 clear sets
//! the memory to white, the board design notes (private for now) §3.2). The 1 = white part is WS-FW's memory of the
//! Sharp sheet, not in the board design notes (private for now): to confirm on the part (the bench panel). The frame
//! buffer stores the bits as the panel takes them, so `BinaryColor::On` (ink) is a 0 bit.
//!
//! **SPI mode.** Mode 0 (CPOL 0, CPHA 0: SCLK idles low, SI is latched on the rising edge).
//! WS-FW's reading of the setup/hold times (Sharp spec Table 6-3-2: SI setup 120 ns and hold
//! 190 ns around SCLK); check it on the Sharp timing chart with the panel.
//!
//! **Pins.** SCS is active HIGH. The caller builds every output at its idle level (SCS LOW, DISP
//! LOW, EN LOW, EXTCOMIN LOW) before the output is enabled (the WS-FW-4 lesson). SCLK and SI
//! belong to the SPI peripheral, so the driver cannot drive them as `OutputPin`s: the caller
//! gives a [`BusLines`] that parks them low (as GPIO outputs) and gives them back to the SPI.
//!
//! **No timers inside.** Every call that sends takes `now_us`, the caller's monotonic time in
//! microseconds. The caller asks [`Ls027::vcom_due`], [`Ls027::vcom_deadline_us`] and
//! [`Ls027::full_refresh_due`] (or calls [`Ls027::keep_alive`]) and schedules its own wakes.
//!
//! **Rules the caller keeps (the driver does not enforce them):**
//! - Writes, partial ones included, at 20 Hz or less: the SCS frame rate is 1 to 20 Hz
//!   (the board design notes (private for now) §3.2, "Clock"). Holds count as frames too.
//! - A toggle at least every 0.9 s while DISP is high ([`Ls027::vcom_deadline_us`]).
//!
//! **Open for the bench: two toggle periods.** Awake, M1 toggles about every 0.5 s (the first
//! command after `VCOM_TOGGLE_US`); in sleep, at each 0.9 s wake. Both give a COM frequency
//! inside 0.5–10 Hz, but §6-5-5 asks for nearly equal polarity times, and a change between
//! the two periods makes one polarity last longer once. The bench decides whether to use one
//! period everywhere (for example 0.9 s awake too, by setting `VCOM_TOGGLE_US` to 900,000 and
//! waking a little before the deadline).
use embedded_graphics::Pixel;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_hal::delay::DelayNs;
use embedded_hal::digital::OutputPin;
use embedded_hal::spi::SpiBus;

/// Pixels per line.
pub const W: usize = 400;
/// Lines.
pub const H: usize = 240;
/// Data bytes per line.
pub const LINE_BYTES: usize = W / 8;
/// Bytes of a write of every line: mode byte, 240 × (address + 50 data + 1 dummy), 1 trailing
/// dummy = 12,482 (the board design notes (private for now) §3.2, "Frame time").
pub const FULL_WRITE_BYTES: usize = 1 + H * (1 + LINE_BYTES + 1) + 1;

/// Mode bits as bits of the first byte on an MSB-first bus (module doc, "Wire bit order").
pub mod mode {
    /// M0: data write.
    pub const WRITE: u8 = 0x80;
    /// M1: the VCOM (COM polarity) bit, read when EXTMODE is low.
    pub const VCOM: u8 = 0x40;
    /// M2: clear all the pixel memory to white.
    pub const CLEAR: u8 = 0x20;
}

/// The highest SPI clock: 2 MHz (Sharp spec Tables 6-3-1, 6-3-2; SCLK high and low 200 ns min).
pub const SPI_MAX_HZ: u32 = 2_000_000;
/// The clock this driver is meant to run at: 1 MHz, the Sharp spec's typical value (Table 6-3-1),
/// half the maximum for margin on a flex tail. A full write is then 100 ms; a one-line write
/// 432 µs, so the 220 µs SCS rule needs no padding. 2 MHz works too (the pad covers it).
pub const SPI_HZ: u32 = 1_000_000;

/// SCS high before the first SCLK edge: 3 µs (Sharp spec Table 6-3-2).
pub const SCS_SETUP_US: u32 = 3;
/// SCS high after the last SCLK edge: 1 µs (Sharp spec Table 6-3-2).
pub const SCS_HOLD_US: u32 = 1;
/// SCS low between two transfers: 1 µs or more (Sharp spec Table 6-3-2).
pub const SCS_LOW_US: u32 = 1;
/// SCS high time of a data write: 220 µs or more (Sharp spec Table 6-3-2).
pub const SCS_HIGH_WRITE_US: u32 = 220;
/// SCS high time of the hold (display) command: 12 µs or more (Sharp spec §6-5-3, Table 6-3-2).
pub const SCS_HIGH_HOLD_US: u32 = 12;
/// SCS high time of the clear command. the board design notes (private for now) §3.2 gives no figure for it; WS-FW uses
/// the write's 220 µs (an assumption on the safe side, to check on the Sharp sheet).
pub const SCS_HIGH_CLEAR_US: u32 = 220;

/// DISP high to the VCOM start, and the VCOM start to normal transfers: 30 µs or more each
/// (Sharp spec §6-2, power-on sequence).
pub const DISP_VCOM_US: u32 = 30;

/// EN of the TPS610997 stays low for 400 µs or more before it goes high again (the fixed-voltage
/// versions load their setting again; TI datasheet §7.3.4, the board design notes (private for now) §4.1).
pub const EN_LOW_MIN_US: u32 = 400;
/// Added to `EN_LOW_MIN_US` when EN went low in a `power_off`: the driver stamps that edge from
/// the caller's `now_us` plus its own delays and transfer times, which runs behind the real time
/// by the code's own run time (a few GPIO writes). 100 µs covers it.
pub const EN_LOW_MARGIN_US: u32 = 100;
/// Wait after EN goes high before the first command: **to measure** on the first board (the
/// 5 V rail at the panel within 4.8–5.5 V). Neither the board design notes (private for now) §4.1 nor §3.2 gives the
/// TPS610997's start-up time; 10 ms is WS-FW's margin.
pub const RAIL_SETTLE_US: u32 = 10_000;

/// A command toggles M1 when this long has passed since the last toggle: 0.5 s, so COM runs at
/// about 1 Hz while the device is awake. Why not on every command: the COM frequency must be
/// 0.5 to 10 Hz and the two polarities must last nearly the same time (Sharp spec Table 6-3-1,
/// §6-5-5; the board design notes (private for now) §3.2 "VCOM"). A toggle on each write would go above 10 Hz while the
/// user types (writes come at up to 20 Hz) and make the polarity times unequal.
pub const VCOM_TOGGLE_US: u64 = 500_000;
/// M1 must toggle at least this often while DISP is high: 0.9 s (WS-FW-5 Answer; one toggle a
/// second is the 0.5 Hz minimum with no margin, the board design notes (private for now) §3.2). The caller's wake.
pub const VCOM_DEADLINE_US: u64 = 900_000;

/// Every line is written again at least this often: 1 h, half the Sharp limit ("a still image
/// must be written again within two hours", operating notice 3, the board design notes (private for now) §3.1).
pub const FULL_REFRESH_US: u64 = 3_600_000_000;

/// The time of one full frame at `spi_hz`, rounded up: WS-FW's reading of "1V" in the Sharp
/// power sequence (§6-2; the board design notes (private for now) §3.2 reads it as one frame time). 99,856 µs at 1 MHz.
pub fn frame_time_us(spi_hz: u32) -> u32 {
    let bits = FULL_WRITE_BYTES as u64 * 8;
    (bits * 1_000_000).div_ceil(spi_hz as u64) as u32
}

/// A frame buffer in the panel's own layout: 240 lines top to bottom (line 1 = row 0), 50 bytes
/// each, pixel 1 (column 0) at bit 7 of byte 0, a 1 bit = white. It keeps one dirty bit per
/// line, set only when a drawn pixel really changes, so a flush sends the changed lines only.
#[derive(Clone, PartialEq, Eq)]
pub struct FrameBuf400x240 {
    lines: [[u8; LINE_BYTES]; H],
    dirty: [u8; H / 8],
}

impl Default for FrameBuf400x240 {
    /// All white, no line dirty (the panel after the power-on clear is also white).
    fn default() -> Self {
        FrameBuf400x240 { lines: [[0xFF; LINE_BYTES]; H], dirty: [0; H / 8] }
    }
}

impl FrameBuf400x240 {
    /// The pixel at (`x`, `y`): `true` = ink (black); `false` outside the buffer.
    pub fn get(&self, x: u32, y: u32) -> bool {
        let (x, y) = (x as usize, y as usize);
        if x >= W || y >= H {
            return false;
        }
        self.lines[y][x / 8] & (0x80 >> (x % 8)) == 0
    }

    /// Row `y` (panel line `y + 1`) as the 50 data bytes a write sends.
    pub fn line(&self, y: usize) -> &[u8; LINE_BYTES] {
        &self.lines[y]
    }

    /// Whether row `y` changed since the last [`Self::clear_dirty`].
    pub fn is_dirty(&self, y: usize) -> bool {
        self.dirty[y / 8] & (1 << (y % 8)) != 0
    }

    /// The number of dirty rows.
    pub fn dirty_count(&self) -> usize {
        self.dirty.iter().map(|b| b.count_ones() as usize).sum()
    }

    /// Marks no row dirty (the driver calls it after a flush).
    pub fn clear_dirty(&mut self) {
        self.dirty = [0; H / 8];
    }

    /// All white; every row that had ink becomes dirty.
    pub fn clear(&mut self) {
        for y in 0..H {
            if self.lines[y].iter().any(|&b| b != 0xFF) {
                self.lines[y] = [0xFF; LINE_BYTES];
                self.dirty[y / 8] |= 1 << (y % 8);
            }
        }
    }
}

/// The logical screen this panel shows: 200 × 120, each pixel drawn as a 2 × 2 block
/// (CADR-0197; `hw/screen/panel.json` "ls027b7dh01a"). Nothing draws at 400 × 240.
pub const LOGICAL_W: usize = W / SCALE;
/// Logical lines.
pub const LOGICAL_H: usize = H / SCALE;
/// Panel pixels per logical pixel, on each axis.
pub const SCALE: usize = 2;

/// The frame the code draws into: the logical screen, page-packed like every other frame buffer
/// of the firmware (`crate::framebuf`; a 1 bit = ink). [`FrameBuf400x240::show_doubled`] puts it
/// on the panel.
pub type FrameBuf200x120 = crate::framebuf::FrameBuf<LOGICAL_W, { LOGICAL_H / 8 }>;

// The panel file is the one source (CADR-0197; `panel_data` is made from `panel.json`): if `panel.json` changes this panel's pixels,
// logical size or scale, this driver stops compiling until it follows.
const _: () = {
    use calc_board::panel_data::ls027b7dh01a as p;
    assert!(p::PIXELS.0 as usize == W && p::PIXELS.1 as usize == H);
    assert!(p::LOGICAL.0 as usize == LOGICAL_W && p::LOGICAL.1 as usize == LOGICAL_H);
    assert!(p::SCALE == SCALE as f32 && !p::BLEND);
    assert!(LOGICAL_W * SCALE == W && LOGICAL_H * SCALE == H && LOGICAL_H % 8 == 0);
};

/// One logical row as panel bytes: each logical pixel becomes two panel bits (bit 7 first),
/// ink a 0 bit. 25 logical bytes' worth of pixels make 50 panel bytes.
fn doubled_line(src: &FrameBuf200x120, y: usize) -> [u8; LINE_BYTES] {
    // Four logical pixels at a time, one in each byte of `four`. The product brings them together
    // in its top byte, each one twice, the first in bits 7 and 6.
    const GATHER: u32 = 3 << 30 | 3 << 20 | 3 << 10 | 3;
    let mut out = [0xFFu8; LINE_BYTES];
    for (byte, cols) in out.iter_mut().zip(src.page(y / 8).chunks_exact(4)) {
        let four = u32::from_le_bytes([cols[0], cols[1], cols[2], cols[3]]) >> (y % 8) & 0x0101_0101;
        *byte = !((four.wrapping_mul(GATHER) >> 24) as u8);
    }
    out
}

impl FrameBuf400x240 {
    /// Shows the logical frame `src` at 2 ×: logical pixel (x, y) fills panel pixels (2x, 2y) to
    /// (2x + 1, 2y + 1). Only panel lines whose bytes really change become dirty, so a flush
    /// after a small change sends two lines per changed logical row, not the whole panel.
    pub fn show_doubled(&mut self, src: &FrameBuf200x120) {
        for y in 0..LOGICAL_H {
            let line = doubled_line(src, y);
            for py in [SCALE * y, SCALE * y + 1] {
                if self.lines[py] != line {
                    self.lines[py] = line;
                    self.dirty[py / 8] |= 1 << (py % 8);
                }
            }
        }
    }
}

impl OriginDimensions for FrameBuf400x240 {
    fn size(&self) -> Size {
        Size::new(W as u32, H as u32)
    }
}

impl DrawTarget for FrameBuf400x240 {
    type Color = BinaryColor;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        for Pixel(p, c) in pixels {
            if p.x < 0 || p.y < 0 || p.x as usize >= W || p.y as usize >= H {
                continue;
            }
            let (x, y) = (p.x as usize, p.y as usize);
            let byte = &mut self.lines[y][x / 8];
            let bit = 0x80 >> (x % 8);
            // Ink is a 0 bit (module doc, "Pixel polarity").
            let new = if c == BinaryColor::On { *byte & !bit } else { *byte | bit };
            if new != *byte {
                *byte = new;
                self.dirty[y / 8] |= 1 << (y % 8);
            }
        }
        Ok(())
    }
}

/// SCLK and SI, which the SPI peripheral owns. The panel's inputs must be low whenever its 5 V
/// rail is off (an input above VDD is outside Table 5-1; the board design notes (private for now) §3.2, "Logic levels").
pub trait BusLines {
    /// Takes SCLK and SI from the SPI and drives both low.
    fn park_low(&mut self) -> Result<(), ()>;
    /// Gives SCLK and SI back to the SPI.
    fn unpark(&mut self) -> Result<(), ()>;
}

/// For a bus whose SCLK and SI already idle low with the SPI peripheral still connected. Mode 0
/// idles SCLK low; every command of this driver ends with a 0x00 dummy byte, so SI's last bit is
/// low, but whether the peripheral then holds SI at that level is the caller's to confirm.
pub struct LinesIdleLow;

impl BusLines for LinesIdleLow {
    fn park_low(&mut self) -> Result<(), ()> {
        Ok(())
    }
    fn unpark(&mut self) -> Result<(), ()> {
        Ok(())
    }
}

/// The EXTCOMIN type when no pin is given (`None`): with EXTMODE low the board ties EXTCOMIN to
/// VSS (the board design notes (private for now) §3.2, VCOM bullet).
pub struct NoPin;

impl embedded_hal::digital::ErrorType for NoPin {
    type Error = core::convert::Infallible;
}
impl OutputPin for NoPin {
    fn set_low(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// A bus or pin error, or a command while the panel is off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Spi,
    Pin,
    /// `flush`, `hold` or `keep_alive` before `power_on`.
    Off,
}

/// What [`Ls027::keep_alive`] sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepAlive {
    /// Nothing was due.
    Nothing,
    /// The hold command (a VCOM toggle).
    Hold,
    /// Every line (the 2 h refresh), which also carries the toggle when it is due.
    FullWrite,
}

/// The LS027B7DH01A, its DISP pin and its 5 V rail enable (TPS610997 EN).
pub struct Ls027<SPI, SCS, DISP, EN, EXT, L> {
    spi: SPI,
    scs: SCS,
    disp: DISP,
    en: EN,
    extcomin: Option<EXT>,
    lines: L,
    spi_hz: u32,
    on: bool,
    vcom: bool,
    last_toggle_us: u64,
    last_full_us: u64,
    full_pending: bool,
    en_low_at_us: Option<u64>,
}

impl<SPI, SCS, DISP, EN, EXT, L> Ls027<SPI, SCS, DISP, EN, EXT, L>
where
    SPI: SpiBus<u8>,
    SCS: OutputPin,
    DISP: OutputPin,
    EN: OutputPin,
    EXT: OutputPin,
    L: BusLines,
{
    /// Takes the bus (mode 0, MSB first, at `spi_hz`) and outputs that already sit LOW. Sends
    /// nothing. `spi_hz` must be the real clock or above it: the SCS pad is computed from it, and
    /// a real clock faster than `spi_hz` would make the pad too short.
    pub fn new(spi: SPI, scs: SCS, disp: DISP, en: EN, extcomin: Option<EXT>, lines: L, spi_hz: u32) -> Self {
        debug_assert!(spi_hz > 0 && spi_hz <= SPI_MAX_HZ, "spi_hz {spi_hz} outside 1..=2 MHz");
        Ls027 {
            spi,
            scs,
            disp,
            en,
            extcomin,
            lines,
            spi_hz,
            on: false,
            vcom: false,
            last_toggle_us: 0,
            last_full_us: 0,
            full_pending: true,
            en_low_at_us: None,
        }
    }

    /// Whether the panel is powered and DISP is high.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// The M1 level of the last command.
    pub fn vcom(&self) -> bool {
        self.vcom
    }

    /// Power on (Sharp spec §6-2, TI datasheet §7.3.4): every panel input low; EN low for at
    /// least `EN_LOW_MIN_US` since it last went low (the whole time if this driver never saw it
    /// go low); EN high; `RAIL_SETTLE_US`; SCLK and SI back to the SPI; the M2 clear; one frame
    /// time ("1V"); DISP high; 30 µs; the first VCOM toggle (a hold command); 30 µs. The next
    /// flush then writes every line.
    ///
    /// If the panel is already on, it does nothing (a second power-on would drop DISP and pulse
    /// EN without the clear and the waits). If a step fails after DISP went high, the driver
    /// counts the panel as on, so a `power_off` runs the whole off order (clear, DISP low,
    /// inputs low, EN low).
    pub fn power_on(&mut self, now_us: u64, delay: &mut impl DelayNs) -> Result<(), Error> {
        if self.on {
            return Ok(());
        }
        let mut t = now_us;
        self.inputs_low()?;
        let since_low = match self.en_low_at_us {
            Some(at) => now_us.saturating_sub(at),
            None => {
                self.en.set_low().map_err(|_| Error::Pin)?;
                self.en_low_at_us = Some(now_us);
                0
            }
        };
        let wait = ((EN_LOW_MIN_US + EN_LOW_MARGIN_US) as u64).saturating_sub(since_low) as u32;
        self.wait(delay, &mut t, wait);
        self.en.set_high().map_err(|_| Error::Pin)?;
        self.en_low_at_us = None;
        self.wait(delay, &mut t, RAIL_SETTLE_US);
        self.lines.unpark().map_err(|_| Error::Pin)?;
        // VCOM has not started: the clear carries the current M1 unchanged.
        self.frame(mode::CLEAR | self.m1(), &[0x00], SCS_HIGH_CLEAR_US, delay, &mut t)?;
        self.wait(delay, &mut t, frame_time_us(self.spi_hz));
        self.full_pending = true;
        // From here DISP may be high: count the panel as on, so that power_off clears it.
        self.on = true;
        self.disp.set_high().map_err(|_| Error::Pin)?;
        self.wait(delay, &mut t, DISP_VCOM_US);
        self.toggle(t);
        self.frame(self.m1(), &[0x00], SCS_HIGH_HOLD_US, delay, &mut t)?;
        self.wait(delay, &mut t, DISP_VCOM_US);
        Ok(())
    }

    /// Power off (Sharp spec §6-2; the board design notes (private for now) §4): the M2 clear; one frame time; DISP low
    /// (VCOM stops: no command follows); one frame time; SCS, EXTCOMIN, SCLK and SI low; then EN
    /// low. Records when EN went low, for the next `power_on`. If the panel is already off, only
    /// the last two steps run.
    ///
    /// If the clear fails (an SPI error), the off order still runs to the end, so the rail goes
    /// off with the inputs low, and the clear's error is returned after it.
    pub fn power_off(&mut self, now_us: u64, delay: &mut impl DelayNs) -> Result<(), Error> {
        let mut t = now_us;
        let mut cleared = Ok(());
        if self.on {
            self.maybe_toggle(t);
            cleared = self.frame(mode::CLEAR | self.m1(), &[0x00], SCS_HIGH_CLEAR_US, delay, &mut t);
            self.wait(delay, &mut t, frame_time_us(self.spi_hz));
            self.disp.set_low().map_err(|_| Error::Pin)?;
            self.on = false;
            self.wait(delay, &mut t, frame_time_us(self.spi_hz));
        }
        self.inputs_low()?;
        self.en.set_low().map_err(|_| Error::Pin)?;
        self.en_low_at_us = Some(t);
        cleared
    }

    /// Writes the dirty lines of `fb` in one multi-line write (every line after `power_on` or
    /// when the 2 h refresh is due), then clears `fb`'s dirty bits. Returns the number of lines
    /// sent; 0 sends nothing (use [`Self::keep_alive`] for VCOM).
    pub fn flush(&mut self, fb: &mut FrameBuf400x240, now_us: u64, delay: &mut impl DelayNs) -> Result<usize, Error> {
        if !self.on {
            return Err(Error::Off);
        }
        let full = self.full_pending || self.full_refresh_due(now_us);
        let n = if full { H } else { fb.dirty_count() };
        if n == 0 {
            return Ok(0);
        }
        let mut t = now_us;
        self.maybe_toggle(t);
        let bits = 8 * (1 + n * (1 + LINE_BYTES + 1) + 1) as u64;
        self.select(delay, &mut t)?;
        let first = mode::WRITE | self.m1();
        if write_lines(&mut self.spi, first, fb, full).is_err() {
            // The dirty bits stay, so the next flush sends the same lines again.
            return Err(self.abort(delay, &mut t));
        }
        self.deselect(bits, SCS_HIGH_WRITE_US, delay, &mut t)?;
        fb.clear_dirty();
        if full {
            self.full_pending = false;
            self.last_full_us = now_us;
        }
        Ok(n)
    }

    /// The hold command (M0 low, M2 low: the image stays), 2 bytes, with M1 toggled when
    /// `VCOM_TOGGLE_US` has passed. This is what the sleep wake sends.
    pub fn hold(&mut self, now_us: u64, delay: &mut impl DelayNs) -> Result<(), Error> {
        if !self.on {
            return Err(Error::Off);
        }
        let mut t = now_us;
        self.maybe_toggle(t);
        self.frame(self.m1(), &[0x00], SCS_HIGH_HOLD_US, delay, &mut t)
    }

    /// True when the next command would toggle M1 (`VCOM_TOGGLE_US` since the last toggle) and
    /// DISP is high. An awake caller polls it and sends [`Self::hold`] when nothing else is sent.
    pub fn vcom_due(&self, now_us: u64) -> bool {
        self.on && now_us.saturating_sub(self.last_toggle_us) >= VCOM_TOGGLE_US
    }

    /// The latest time the next M1 toggle may be sent (`VCOM_DEADLINE_US` after the last); the
    /// caller wakes from sleep at or before it. `None` while the panel is off.
    pub fn vcom_deadline_us(&self) -> Option<u64> {
        self.on.then_some(self.last_toggle_us + VCOM_DEADLINE_US)
    }

    /// True when every line must be written again (`FULL_REFRESH_US` since the last full write).
    pub fn full_refresh_due(&self, now_us: u64) -> bool {
        self.full_pending || now_us.saturating_sub(self.last_full_us) >= FULL_REFRESH_US
    }

    /// The whole periodic duty in one call for the caller's wake: a full write when it is due,
    /// else a hold when VCOM is due, else nothing.
    pub fn keep_alive(&mut self, fb: &mut FrameBuf400x240, now_us: u64, delay: &mut impl DelayNs) -> Result<KeepAlive, Error> {
        if !self.on {
            return Err(Error::Off);
        }
        if self.full_refresh_due(now_us) {
            self.flush(fb, now_us, delay)?;
            Ok(KeepAlive::FullWrite)
        } else if self.vcom_due(now_us) {
            self.hold(now_us, delay)?;
            Ok(KeepAlive::Hold)
        } else {
            Ok(KeepAlive::Nothing)
        }
    }

    /// Gives the bus and pins back.
    pub fn release(self) -> (SPI, SCS, DISP, EN, Option<EXT>, L) {
        (self.spi, self.scs, self.disp, self.en, self.extcomin, self.lines)
    }

    fn m1(&self) -> u8 {
        if self.vcom { mode::VCOM } else { 0 }
    }

    fn toggle(&mut self, now_us: u64) {
        self.vcom = !self.vcom;
        self.last_toggle_us = now_us;
    }

    fn maybe_toggle(&mut self, now_us: u64) {
        if now_us.saturating_sub(self.last_toggle_us) >= VCOM_TOGGLE_US {
            self.toggle(now_us);
        }
    }

    fn wait(&self, delay: &mut impl DelayNs, t: &mut u64, us: u32) {
        delay.delay_us(us);
        *t += us as u64;
    }

    /// SCS, DISP and EXTCOMIN low, SCLK and SI parked low. EN is not touched.
    fn inputs_low(&mut self) -> Result<(), Error> {
        self.scs.set_low().map_err(|_| Error::Pin)?;
        self.disp.set_low().map_err(|_| Error::Pin)?;
        if let Some(p) = self.extcomin.as_mut() {
            p.set_low().map_err(|_| Error::Pin)?;
        }
        self.lines.park_low().map_err(|_| Error::Pin)
    }

    /// One whole transfer of `first` then `rest` with SCS high for at least `min_high_us`.
    fn frame(&mut self, first: u8, rest: &[u8], min_high_us: u32, delay: &mut impl DelayNs, t: &mut u64) -> Result<(), Error> {
        self.select(delay, t)?;
        if self.spi.write(&[first]).and_then(|_| self.spi.write(rest)).is_err() {
            return Err(self.abort(delay, t));
        }
        self.deselect(8 * (1 + rest.len() as u64), min_high_us, delay, t)
    }

    /// After an SPI error inside a transfer: SCS low (and kept low `SCS_LOW_US`), so the next
    /// command starts a new transfer and does not continue the broken one. Returns `Error::Spi`.
    fn abort(&mut self, delay: &mut impl DelayNs, t: &mut u64) -> Error {
        let _ = self.spi.flush();
        let _ = self.scs.set_low();
        self.wait(delay, t, SCS_LOW_US);
        Error::Spi
    }

    fn select(&mut self, delay: &mut impl DelayNs, t: &mut u64) -> Result<(), Error> {
        self.scs.set_high().map_err(|_| Error::Pin)?;
        self.wait(delay, t, SCS_SETUP_US);
        Ok(())
    }

    /// Waits until the last bit is out, pads SCS high to `min_high_us` (the transfer time is
    /// counted at `spi_hz`, rounded down, so the pad is never short), drops SCS, keeps it low
    /// `SCS_LOW_US`.
    fn deselect(&mut self, bits: u64, min_high_us: u32, delay: &mut impl DelayNs, t: &mut u64) -> Result<(), Error> {
        if self.spi.flush().is_err() {
            return Err(self.abort(delay, t));
        }
        let transfer_us = (bits * 1_000_000 / self.spi_hz as u64) as u32;
        *t += transfer_us as u64;
        let pad = min_high_us.saturating_sub(SCS_SETUP_US + transfer_us).max(SCS_HOLD_US);
        self.wait(delay, t, pad);
        self.scs.set_low().map_err(|_| Error::Pin)?;
        self.wait(delay, t, SCS_LOW_US);
        Ok(())
    }
}

/// The bytes of a multi-line write after SCS rose: the mode byte `first`, then for each sent line
/// its address (line y + 1, 1 to 240, lowest bit first on the wire), its 50 data bytes and one
/// dummy byte; then the trailing dummy byte. Stops at the first error.
fn write_lines<SPI: SpiBus<u8>>(spi: &mut SPI, first: u8, fb: &FrameBuf400x240, full: bool) -> Result<(), SPI::Error> {
    spi.write(&[first])?;
    for y in (0..H).filter(|&y| full || fb.is_dirty(y)) {
        spi.write(&[(y as u8 + 1).reverse_bits()])?;
        spi.write(fb.line(y))?;
        spi.write(&[0x00])?;
    }
    spi.write(&[0x00])
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::convert::Infallible;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::vec::Vec;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Ev {
        Scs(bool),
        Disp(bool),
        En(bool),
        Ext(bool),
        /// SCLK and SI: `true` = parked low, `false` = given to the SPI.
        Parked(bool),
        Byte(u8),
        Flush,
    }

    /// Every event with the fake clock's time in ns when it happened.
    #[derive(Clone, Default)]
    struct Rec {
        log: Rc<RefCell<Vec<(u64, Ev)>>>,
        ns: Rc<Cell<u64>>,
        /// The SPI write call number (1 = the next one) that fails, once; 0 = none.
        fail_in: Rc<Cell<u32>>,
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
        fn take(&self) -> Vec<(u64, Ev)> {
            core::mem::take(&mut *self.log.borrow_mut())
        }
    }

    /// A bus at `hz`: each byte advances the clock by its 8 bit times.
    struct FakeSpi(Rec, u32);
    struct FakePin(Rec, fn(bool) -> Ev);
    struct FakeLines(Rec);
    struct FakeDelay(Rec);

    type SpiErr = embedded_hal::spi::ErrorKind;
    impl embedded_hal::spi::ErrorType for FakeSpi {
        type Error = SpiErr;
    }
    impl SpiBus<u8> for FakeSpi {
        fn read(&mut self, _: &mut [u8]) -> Result<(), SpiErr> {
            panic!("the driver never reads")
        }
        fn write(&mut self, words: &[u8]) -> Result<(), SpiErr> {
            let f = &self.0.fail_in;
            if f.get() > 0 {
                f.set(f.get() - 1);
                if f.get() == 0 {
                    return Err(SpiErr::Other);
                }
            }
            for &b in words {
                self.0.push(Ev::Byte(b));
                self.0.ns.set(self.0.ns.get() + 8_000_000_000 / self.1 as u64);
            }
            Ok(())
        }
        fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> Result<(), SpiErr> {
            panic!("the driver never reads")
        }
        fn transfer_in_place(&mut self, _: &mut [u8]) -> Result<(), SpiErr> {
            panic!("the driver never reads")
        }
        fn flush(&mut self) -> Result<(), SpiErr> {
            self.0.push(Ev::Flush);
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
    impl BusLines for FakeLines {
        fn park_low(&mut self) -> Result<(), ()> {
            self.0.push(Ev::Parked(true));
            Ok(())
        }
        fn unpark(&mut self) -> Result<(), ()> {
            self.0.push(Ev::Parked(false));
            Ok(())
        }
    }
    impl DelayNs for FakeDelay {
        fn delay_ns(&mut self, ns: u32) {
            self.0.ns.set(self.0.ns.get() + ns as u64);
        }
    }

    type Drv = Ls027<FakeSpi, FakePin, FakePin, FakePin, FakePin, FakeLines>;

    fn driver(hz: u32) -> (Drv, FakeDelay, Rec) {
        let r = Rec::default();
        let d = Ls027::new(
            FakeSpi(r.clone(), hz),
            FakePin(r.clone(), Ev::Scs),
            FakePin(r.clone(), Ev::Disp),
            FakePin(r.clone(), Ev::En),
            Some(FakePin(r.clone(), Ev::Ext)),
            FakeLines(r.clone()),
            hz,
        );
        (d, FakeDelay(r.clone()), r)
    }

    /// A powered driver with an empty log, 10 s after power-on (no VCOM toggle pending from it).
    fn powered(hz: u32) -> (Drv, FakeDelay, Rec, FrameBuf400x240) {
        let (mut d, mut delay, r) = driver(hz);
        d.power_on(r.now_us(), &mut delay).unwrap();
        let mut fb = FrameBuf400x240::default();
        d.flush(&mut fb, r.now_us(), &mut delay).unwrap();
        r.advance_us(10_000_000);
        r.take();
        (d, delay, r, fb)
    }

    /// The bytes of each SCS-high transfer, with SCS's rise and fall times (ns). Panics if a byte
    /// goes out with SCS low, or SCS falls before a bus flush.
    fn transfers(log: &[(u64, Ev)]) -> Vec<(u64, u64, Vec<u8>)> {
        let (mut high, mut pending, mut out) = (false, false, Vec::new());
        let (mut rise, mut bytes) = (0, Vec::new());
        for &(t, e) in log {
            match e {
                Ev::Scs(true) => {
                    (high, rise) = (true, t);
                    bytes = Vec::new();
                }
                Ev::Scs(false) => {
                    assert!(!pending, "SCS fell before the bus was flushed");
                    if high {
                        out.push((rise, t, core::mem::take(&mut bytes)));
                    }
                    high = false;
                }
                Ev::Byte(b) => {
                    assert!(high, "byte 0x{b:02X} sent with SCS low");
                    pending = true;
                    bytes.push(b);
                }
                Ev::Flush => pending = false,
                _ => {}
            }
        }
        out
    }

    fn pos(log: &[(u64, Ev)], e: Ev) -> usize {
        log.iter().position(|&(_, x)| x == e).unwrap_or_else(|| panic!("{e:?} not in the log"))
    }
    fn rpos(log: &[(u64, Ev)], e: Ev) -> usize {
        log.iter().rposition(|&(_, x)| x == e).unwrap_or_else(|| panic!("{e:?} not in the log"))
    }

    fn ink(fb: &mut FrameBuf400x240, x: i32, y: i32) {
        Pixel(Point::new(x, y), BinaryColor::On).draw(fb).unwrap();
    }

    #[test]
    fn line_addresses_are_lsb_first() {
        assert_eq!(1u8.reverse_bits(), 0x80);
        assert_eq!(2u8.reverse_bits(), 0x40);
        assert_eq!(240u8.reverse_bits(), 0x0F);
        assert_eq!(FULL_WRITE_BYTES, 12_482);
        assert_eq!(frame_time_us(1_000_000), 99_856);
    }

    #[test]
    fn corners_map_to_the_panel_bits() {
        let mut fb = FrameBuf400x240::default();
        for (x, y) in [(0, 0), (399, 0), (0, 239), (399, 239)] {
            ink(&mut fb, x, y);
        }
        assert_eq!(fb.line(0)[0], 0x7F, "top-left = pixel 1 of line 1 = bit 7 of byte 0, ink 0");
        assert_eq!(fb.line(0)[49], 0xFE, "top-right = pixel 400 = bit 0 of byte 49");
        assert_eq!(fb.line(239)[0], 0x7F, "bottom-left = line 240, bit 7 of byte 0");
        assert_eq!(fb.line(239)[49], 0xFE, "bottom-right = line 240, bit 0 of byte 49");
        let clear: usize = (0..H).map(|y| fb.line(y).iter().map(|b| b.count_zeros() as usize).sum::<usize>()).sum();
        assert_eq!(clear, 4);
        assert!(fb.get(0, 0) && fb.get(399, 239) && !fb.get(1, 0) && !fb.get(400, 0));
        assert_eq!(fb.size(), Size::new(400, 240));
        // Off pixels set their bit again; off-screen pixels are ignored.
        Pixel(Point::new(0, 0), BinaryColor::Off).draw(&mut fb).unwrap();
        Pixel(Point::new(-1, 3), BinaryColor::On).draw(&mut fb).unwrap();
        assert_eq!(fb.line(0)[0], 0xFF);
        assert_eq!(fb.dirty_count(), 2);
    }

    #[test]
    fn one_line_write_exact_bytes() {
        let (mut d, mut delay, r, mut fb) = powered(SPI_HZ);
        ink(&mut fb, 0, 0);
        ink(&mut fb, 399, 0);
        let m1 = if d.vcom() { 0 } else { mode::VCOM }; // 10 s since the last toggle: toggles
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), 1);
        let t = transfers(&r.take());
        assert_eq!(t.len(), 1);
        let mut want = vec![mode::WRITE | m1, 0x80, 0x7F];
        want.extend([0xFF; 48]);
        want.extend([0xFE, 0x00, 0x00]);
        assert_eq!(t[0].2, want);
        assert_eq!(t[0].2.len(), 1 + 1 + 50 + 1 + 1);
        assert_eq!(d.vcom(), m1 != 0);
    }

    #[test]
    fn three_line_write_lines_1_2_240() {
        let (mut d, mut delay, r, mut fb) = powered(SPI_HZ);
        ink(&mut fb, 7, 0);
        ink(&mut fb, 8, 1);
        ink(&mut fb, 200, 239);
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), 3);
        let t = transfers(&r.take());
        assert_eq!(t.len(), 1, "one SCS frame for the three lines");
        let b = &t[0].2;
        assert_eq!(b.len(), 1 + 3 * 52 + 1);
        assert_eq!(b[0] & (mode::WRITE | mode::CLEAR), mode::WRITE, "M0 high, M2 low");
        assert_eq!(b[0] & 0x1F, 0, "the 5 unused mode bits are 0");
        let lines: Vec<&[u8]> = b[1..b.len() - 1].chunks(52).collect();
        assert_eq!(lines[0][0], 0x80, "line 1");
        assert_eq!(lines[0][1], 0xFE, "pixel 8 = bit 0 of byte 0");
        assert_eq!(lines[1][0], 0x40, "line 2");
        assert_eq!(lines[1][2], 0x7F, "pixel 9 = bit 7 of byte 1");
        assert_eq!(lines[2][0], 0x0F, "line 240");
        assert_eq!(lines[2][1 + 25], 0x7F, "pixel 201 = bit 7 of byte 25");
        for l in &lines {
            assert_eq!(l[51], 0x00, "8 dummy bits after each line");
        }
        assert_eq!(*b.last().unwrap(), 0x00, "8 trailing dummy bits");
    }

    #[test]
    fn only_dirty_lines_are_sent() {
        let (mut d, mut delay, r, mut fb) = powered(SPI_HZ);
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), 0, "nothing changed");
        assert!(r.take().is_empty(), "nothing sent");
        ink(&mut fb, 5, 10);
        ink(&mut fb, 6, 10);
        ink(&mut fb, 5, 100);
        assert_eq!(fb.dirty_count(), 2);
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), 2);
        let t = transfers(&r.take());
        assert_eq!((t[0].2[1], t[0].2[53]), (11u8.reverse_bits(), 101u8.reverse_bits()));
        assert_eq!(fb.dirty_count(), 0);
        // Drawing a pixel that is already ink changes nothing.
        ink(&mut fb, 5, 10);
        assert_eq!(fb.dirty_count(), 0);
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), 0);
        // `clear` dirties only the lines that had ink.
        fb.clear();
        assert_eq!(fb.dirty_count(), 2);
    }

    #[test]
    fn hold_command_bytes_and_vcom_alternation() {
        let (mut d, mut delay, r, _fb) = powered(SPI_HZ);
        let mut levels = Vec::new();
        for _ in 0..4 {
            d.hold(r.now_us(), &mut delay).unwrap();
            levels.push(d.vcom());
            r.advance_us(VCOM_DEADLINE_US);
        }
        let t = transfers(&r.take());
        assert_eq!(t.len(), 4);
        for (i, (_, _, b)) in t.iter().enumerate() {
            let m1 = if levels[i] { mode::VCOM } else { 0 };
            assert_eq!(b, &vec![m1, 0x00], "hold: M0 low, M2 low, M1, 13+ clocks (16)");
        }
        assert!(levels.windows(2).all(|w| w[0] != w[1]), "M1 alternates: {levels:?}");
    }

    #[test]
    fn vcom_toggles_by_time_across_writes_and_holds() {
        let (mut d, mut delay, r, mut fb) = powered(SPI_HZ);
        let v0 = d.vcom();
        assert!(d.vcom_due(r.now_us()));
        ink(&mut fb, 1, 1);
        let toggled_at = r.now_us();
        d.flush(&mut fb, toggled_at, &mut delay).unwrap();
        assert_eq!(d.vcom(), !v0, "a write toggles when due");
        assert!(!d.vcom_due(r.now_us()));
        // A fast second write (100 ms later) keeps M1: COM stays below 10 Hz.
        r.advance_us(100_000);
        ink(&mut fb, 2, 1);
        d.flush(&mut fb, r.now_us(), &mut delay).unwrap();
        assert_eq!(d.vcom(), !v0);
        assert_eq!(d.vcom_deadline_us(), Some(toggled_at + VCOM_DEADLINE_US));
        // 0.5 s after the toggle, VCOM is due; a hold toggles it back.
        r.advance_us(VCOM_TOGGLE_US - 100_000);
        assert!(d.vcom_due(r.now_us()));
        assert_eq!(d.keep_alive(&mut fb, r.now_us(), &mut delay).unwrap(), KeepAlive::Hold);
        assert_eq!(d.vcom(), v0);
        assert_eq!(d.keep_alive(&mut fb, r.now_us(), &mut delay).unwrap(), KeepAlive::Nothing);
        let modes: Vec<u8> = transfers(&r.take()).iter().map(|t| t.2[0] & mode::VCOM).collect();
        assert_eq!(modes.len(), 3);
        assert_eq!(modes[0], modes[1]);
        assert_ne!(modes[1], modes[2]);
    }

    #[test]
    fn scs_timing_per_transfer() {
        for hz in [SPI_MAX_HZ, SPI_HZ] {
            let (mut d, mut delay, r, mut fb) = powered(hz);
            ink(&mut fb, 0, 0);
            d.flush(&mut fb, r.now_us(), &mut delay).unwrap();
            d.hold(r.now_us(), &mut delay).unwrap();
            ink(&mut fb, 0, 5);
            ink(&mut fb, 0, 6);
            d.flush(&mut fb, r.now_us(), &mut delay).unwrap();
            let log = r.take();
            let t = transfers(&log);
            assert_eq!(t.len(), 3);
            for (i, (rise, fall, bytes)) in t.iter().enumerate() {
                let min = if bytes.len() == 2 { SCS_HIGH_HOLD_US } else { SCS_HIGH_WRITE_US };
                assert!(fall - rise >= min as u64 * 1_000, "{hz} Hz transfer {i}: SCS high {} ns", fall - rise);
            }
            // At 2 MHz a one-line write (432 clocks = 216 µs) needs the pad.
            if hz == SPI_MAX_HZ {
                assert!(t[0].1 - t[0].0 >= 220_000 && t[0].1 - t[0].0 < 225_000);
            }
            // Setup ≥ 3 µs before the first byte, hold ≥ 1 µs after the last, low ≥ 1 µs between.
            let mut last_fall = None;
            let mut first_byte = None;
            let mut last_byte_end = 0;
            for &(ts, e) in &log {
                match e {
                    Ev::Scs(true) => {
                        if let Some(f) = last_fall {
                            assert!(ts - f >= SCS_LOW_US as u64 * 1_000);
                        }
                        first_byte = Some(ts);
                    }
                    Ev::Byte(_) => {
                        if let Some(rise) = first_byte.take() {
                            assert!(ts - rise >= SCS_SETUP_US as u64 * 1_000);
                        }
                        last_byte_end = ts + 8_000_000_000 / hz as u64;
                    }
                    Ev::Scs(false) => {
                        assert!(ts - last_byte_end >= SCS_HOLD_US as u64 * 1_000);
                        last_fall = Some(ts);
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn power_on_order_and_timing() {
        let (mut d, mut delay, r) = driver(SPI_HZ);
        d.power_on(r.now_us(), &mut delay).unwrap();
        let log = r.take();
        let at = |i: usize| log[i].0;
        // Every input low first, before EN goes high.
        let en_high = pos(&log, Ev::En(true));
        for e in [Ev::Scs(false), Ev::Disp(false), Ev::Ext(false), Ev::Parked(true), Ev::En(false)] {
            assert!(pos(&log, e) < en_high, "{e:?} before EN high");
        }
        // No EN low seen before: EN low, then 400 µs, then high.
        assert!(at(en_high) - at(pos(&log, Ev::En(false))) >= EN_LOW_MIN_US as u64 * 1_000);
        // The rail settles before SCLK/SI come back and before the first transfer.
        let unpark = pos(&log, Ev::Parked(false));
        assert!(unpark > en_high && at(unpark) - at(en_high) >= RAIL_SETTLE_US as u64 * 1_000);
        let t = transfers(&log);
        assert_eq!(t.len(), 2, "the clear, then the VCOM start");
        assert!(t[0].0 >= at(unpark) && pos(&log, Ev::Scs(true)) > unpark);
        assert_eq!(t[0].2[0] & !mode::VCOM, mode::CLEAR, "M2 clear, M0 low");
        assert_eq!(t[0].2.len(), 2);
        // DISP high after the clear and one frame time; 30 µs; the hold toggles M1 (VCOM start).
        let disp = pos(&log, Ev::Disp(true));
        assert!(at(disp) >= t[0].1 + frame_time_us(SPI_HZ) as u64 * 1_000);
        assert!(t[1].0 >= at(disp) + DISP_VCOM_US as u64 * 1_000);
        assert_eq!(t[1].2[0] & !mode::VCOM, 0, "the hold command");
        assert_ne!(t[0].2[0] & mode::VCOM, t[1].2[0] & mode::VCOM, "VCOM starts");
        assert!(r.ns.get() >= t[1].1 + DISP_VCOM_US as u64 * 1_000, "30 µs before normal transfers");
        assert!(d.is_on());
        // The first flush writes every line (the panel was cleared).
        let mut fb = FrameBuf400x240::default();
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), H);
        let t = transfers(&r.take());
        assert_eq!(t[0].2.len(), FULL_WRITE_BYTES);
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), 0);
    }

    #[test]
    fn power_off_order_then_en_low_400us_before_on() {
        let (mut d, mut delay, r, _fb) = powered(SPI_HZ);
        d.power_off(r.now_us(), &mut delay).unwrap();
        let log = r.take();
        let t = transfers(&log);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].2[0] & !mode::VCOM, mode::CLEAR, "clear first");
        let disp_low = pos(&log, Ev::Disp(false));
        assert!(log[disp_low].0 >= t[0].1 + frame_time_us(SPI_HZ) as u64 * 1_000);
        let en_low = rpos(&log, Ev::En(false));
        assert_eq!(en_low, log.len() - 1, "EN low last");
        for e in [Ev::Scs(false), Ev::Ext(false), Ev::Parked(true)] {
            let i = rpos(&log, e);
            assert!(i > disp_low && i < en_low, "{e:?} after DISP low, before EN low");
        }
        assert!(log[en_low].0 >= log[disp_low].0 + frame_time_us(SPI_HZ) as u64 * 1_000);
        assert!(!d.is_on());
        let mut fb = FrameBuf400x240::default();
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay), Err(Error::Off));
        assert_eq!(d.hold(r.now_us(), &mut delay), Err(Error::Off));
        assert_eq!(d.vcom_deadline_us(), None);
        // Power on again 100 µs later: EN high only 400 µs after it went low.
        let en_low_ns = log[en_low].0;
        r.advance_us(100);
        d.power_on(r.now_us(), &mut delay).unwrap();
        let log = r.take();
        let en_high = pos(&log, Ev::En(true));
        assert!(log[en_high].0 - en_low_ns >= EN_LOW_MIN_US as u64 * 1_000);
        assert!(
            log[en_high].0 - en_low_ns <= (EN_LOW_MIN_US + EN_LOW_MARGIN_US) as u64 * 1_000 + 1_000,
            "no more than needed"
        );
        assert!(!log[..en_high].iter().any(|&(_, e)| e == Ev::En(false)), "EN not pulsed again");
        // Power on long after: no extra wait.
        d.power_off(r.now_us(), &mut delay).unwrap();
        r.advance_us(1_000_000);
        r.take();
        let before = r.ns.get();
        d.power_on(r.now_us(), &mut delay).unwrap();
        let log = r.take();
        assert_eq!(log[pos(&log, Ev::En(true))].0, before);
    }

    #[test]
    fn full_refresh_within_two_hours() {
        let (mut d, mut delay, r, mut fb) = powered(SPI_HZ);
        assert!(!d.full_refresh_due(r.now_us()));
        assert!(FULL_REFRESH_US * 2 <= 7_200_000_000, "within the 2 h limit");
        r.advance_us(FULL_REFRESH_US);
        assert!(d.full_refresh_due(r.now_us()));
        assert_eq!(d.keep_alive(&mut fb, r.now_us(), &mut delay).unwrap(), KeepAlive::FullWrite);
        let t = transfers(&r.take());
        assert_eq!(t[0].2.len(), FULL_WRITE_BYTES);
        assert!(!d.full_refresh_due(r.now_us()));
        assert_eq!(d.keep_alive(&mut fb, r.now_us(), &mut delay).unwrap(), KeepAlive::Nothing);
    }

    #[test]
    fn extcomin_is_optional() {
        let r = Rec::default();
        let mut d: Ls027<FakeSpi, FakePin, FakePin, FakePin, NoPin, LinesIdleLow> = Ls027::new(
            FakeSpi(r.clone(), SPI_HZ),
            FakePin(r.clone(), Ev::Scs),
            FakePin(r.clone(), Ev::Disp),
            FakePin(r.clone(), Ev::En),
            None,
            LinesIdleLow,
            SPI_HZ,
        );
        let mut delay = FakeDelay(r.clone());
        d.power_on(r.now_us(), &mut delay).unwrap();
        d.power_off(r.now_us(), &mut delay).unwrap();
        assert_eq!(transfers(&r.take()).len(), 3);
    }

    #[test]
    fn a_second_power_on_does_nothing() {
        let (mut d, mut delay, r, _fb) = powered(SPI_HZ);
        d.power_on(r.now_us(), &mut delay).unwrap();
        assert!(r.take().is_empty(), "no DISP drop, no EN pulse, no transfer");
        assert!(d.is_on());
    }

    #[test]
    fn an_spi_error_drops_scs_and_the_next_write_starts_clean() {
        let (mut d, mut delay, r, mut fb) = powered(SPI_HZ);
        ink(&mut fb, 0, 0);
        ink(&mut fb, 0, 5);
        // Write calls of a flush: 1 the mode byte, 2 line 1's address, 3 its data.
        r.fail_in.set(3);
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay), Err(Error::Spi));
        let log = r.take();
        assert_eq!(log.last().unwrap().1, Ev::Scs(false), "SCS low after the error");
        assert_eq!(fb.dirty_count(), 2, "the lines stay dirty");
        d.flush(&mut fb, r.now_us(), &mut delay).unwrap();
        let log = r.take();
        let t = transfers(&log);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].2.len(), 1 + 2 * 52 + 1, "a whole new write of both lines");
        assert_eq!((t[0].2[0] & mode::WRITE, t[0].2[1], t[0].2[53]), (mode::WRITE, 0x80, 6u8.reverse_bits()));
        assert_eq!(fb.dirty_count(), 0);
        // The same for a hold (frame) with its first write failing.
        r.fail_in.set(1);
        assert_eq!(d.hold(r.now_us(), &mut delay), Err(Error::Spi));
        let log = r.take();
        assert_eq!(log.last().unwrap().1, Ev::Scs(false));
        assert!(!log.iter().any(|&(_, e)| matches!(e, Ev::Byte(_))));
        d.hold(r.now_us(), &mut delay).unwrap();
        assert_eq!(transfers(&r.take())[0].2.len(), 2);
    }

    #[test]
    fn a_failed_vcom_start_leaves_the_panel_on_for_the_off_order() {
        let (mut d, mut delay, r) = driver(SPI_HZ);
        // Write calls of power_on: 1, 2 the clear; 3, 4 the VCOM-start hold.
        r.fail_in.set(3);
        assert_eq!(d.power_on(r.now_us(), &mut delay), Err(Error::Spi));
        assert!(d.is_on(), "DISP went high: counted as on");
        r.take();
        d.power_off(r.now_us(), &mut delay).unwrap();
        let log = r.take();
        let t = transfers(&log);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].2[0] & !mode::VCOM, mode::CLEAR, "the off order starts with the clear");
        let (disp, en) = (pos(&log, Ev::Disp(false)), rpos(&log, Ev::En(false)));
        assert!(disp < en && en == log.len() - 1);
        assert!(!d.is_on());
    }

    #[test]
    fn a_failed_clear_at_power_off_still_turns_the_rail_off_in_order() {
        let (mut d, mut delay, r, _fb) = powered(SPI_HZ);
        r.fail_in.set(1);
        assert_eq!(d.power_off(r.now_us(), &mut delay), Err(Error::Spi));
        let log = r.take();
        let disp = pos(&log, Ev::Disp(false));
        let en = rpos(&log, Ev::En(false));
        for e in [Ev::Scs(false), Ev::Ext(false), Ev::Parked(true)] {
            let i = rpos(&log, e);
            assert!(i > disp && i < en, "{e:?} between DISP low and EN low");
        }
        assert_eq!(en, log.len() - 1);
        assert!(!d.is_on());
    }

    #[test]
    #[should_panic(expected = "spi_hz")]
    fn a_zero_spi_clock_is_refused() {
        let r = Rec::default();
        let _ = Ls027::new(
            FakeSpi(r.clone(), 1),
            FakePin(r.clone(), Ev::Scs),
            FakePin(r.clone(), Ev::Disp),
            FakePin(r.clone(), Ev::En),
            None::<NoPin>,
            LinesIdleLow,
            0,
        );
    }

    #[test]
    fn the_spi_clock_is_inside_the_sharp_limit() {
        assert!(SPI_HZ <= SPI_MAX_HZ);
        // SCLK high and low 200 ns minimum each (Table 6-3-2): a 2 MHz clock is 250 ns each.
        assert!(1_000_000_000 / SPI_MAX_HZ / 2 >= 200);
    }

    #[test]
    fn a_200x120_frame_is_doubled_to_400x240() {
        let mut src = FrameBuf200x120::default();
        // Four corners, one pixel in from each, and a 3-pixel run that crosses a panel byte.
        let ink = [(0, 0), (199, 0), (0, 119), (199, 119), (1, 1), (3, 5), (4, 5), (5, 5)];
        for &(x, y) in &ink {
            Pixel(Point::new(x, y), BinaryColor::On).draw(&mut src).unwrap();
        }
        let mut fb = FrameBuf400x240::default();
        fb.show_doubled(&src);
        for py in 0..H as u32 {
            for px in 0..W as u32 {
                assert_eq!(fb.get(px, py), src.get(px / 2, py / 2), "panel ({px}, {py})");
            }
        }
        // Logical (3..=5, 5): panel columns 6..=11 of lines 10 and 11, bytes 0 and 1.
        assert_eq!(fb.line(10)[0], 0b1111_1100);
        assert_eq!(fb.line(10)[1], 0b0000_1111);
        assert_eq!(fb.line(11), fb.line(10));
        // Lines 0, 1, 2, 3 (rows 0 and 1), 10, 11 and 238, 239 changed; nothing else.
        let dirty: Vec<usize> = (0..H).filter(|&y| fb.is_dirty(y)).collect();
        assert_eq!(dirty, [0, 1, 2, 3, 10, 11, 238, 239]);
    }

    #[test]
    fn showing_the_same_frame_again_dirties_nothing_and_a_change_dirties_two_lines() {
        let mut src = FrameBuf200x120::default();
        Pixel(Point::new(100, 60), BinaryColor::On).draw(&mut src).unwrap();
        let mut fb = FrameBuf400x240::default();
        fb.show_doubled(&src);
        fb.clear_dirty();
        fb.show_doubled(&src);
        assert_eq!(fb.dirty_count(), 0);
        Pixel(Point::new(7, 30), BinaryColor::On).draw(&mut src).unwrap();
        fb.show_doubled(&src);
        let dirty: Vec<usize> = (0..H).filter(|&y| fb.is_dirty(y)).collect();
        assert_eq!(dirty, [60, 61]);
    }

    #[test]
    fn a_doubled_frame_flushes_as_two_panel_lines_per_logical_row() {
        let (mut d, mut delay, r, mut fb) = powered(SPI_HZ);
        let mut src = FrameBuf200x120::default();
        Pixel(Point::new(0, 0), BinaryColor::On).draw(&mut src).unwrap();
        fb.show_doubled(&src);
        assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), 2);
        let t = transfers(&r.take());
        let b = &t[0].2;
        // Mode, then line 1 (address 0x80), its data (two ink bits first), a dummy; then line 2.
        assert_eq!(b.len(), 1 + 2 * (1 + LINE_BYTES + 1) + 1);
        assert_eq!(b[1], 0x80);
        assert_eq!(b[2], 0b0011_1111);
        assert_eq!(b[2 + LINE_BYTES + 1], 0x40);
        assert_eq!(b[2 + LINE_BYTES + 2], 0b0011_1111);
    }

    /// The plan's "measure a full frame and a dirty row" (SCR1-T8), on the fake bus's clock: SCS
    /// high time of a full write and of one changed logical row (two panel lines), at 1 and 2 MHz.
    #[test]
    fn a_full_frame_and_one_dirty_logical_row_take_these_times() {
        for (hz, full_max, row_max) in [(SPI_HZ, 100_000, 900), (SPI_MAX_HZ, 50_000, 450)] {
            let (mut d, mut delay, r, mut fb) = powered(hz);
            let mut src = FrameBuf200x120::default();
            Pixel(Point::new(50, 60), BinaryColor::On).draw(&mut src).unwrap();
            fb.show_doubled(&src);
            assert_eq!(d.flush(&mut fb, r.now_us(), &mut delay).unwrap(), 2);
            let row = transfers(&r.take());
            let row_us = (row[0].1 - row[0].0) / 1_000; // the fake bus stamps in ns
            r.advance_us(FULL_REFRESH_US);
            assert_eq!(d.keep_alive(&mut fb, r.now_us(), &mut delay).unwrap(), KeepAlive::FullWrite);
            let full = transfers(&r.take());
            let full_us = (full[0].1 - full[0].0) / 1_000;
            std::println!("SCR1-T8 {hz} Hz: full frame {full_us} us, one logical row {row_us} us");
            assert!(full_us <= full_max, "full frame {full_us} us at {hz} Hz");
            assert!(row_us <= row_max, "one logical row {row_us} us at {hz} Hz");
            // A frame at 20 Hz has 50 ms: a typical change (a few logical rows) fits many times
            // over; a full write fits only at 2 MHz, so the hourly refresh is the one slow frame.
            assert!(row_us * 50 <= 50_000);
        }
    }
}
