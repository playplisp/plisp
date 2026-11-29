//! The owner pads (CADR-0137, ASK-0109): what an app may ask for, and the argument checks.
//! `io_hw` does the work on the RP2350B; a build for the RP2350A answers `Unsupported`.
//!
//! `IoOp`, `IoError` and `PinMode` are calc-core's (`Services` v5, CONTRACTS §20.7). An app never
//! sees them: it returns `[:io/...]` effects, and the host turns each into one `IoOp`.
pub use calc_core::services::{IoError, IoOp, PinMode};

/// Bytes in one transfer: sent plus received for I2C; each way for SPI, which is full duplex.
pub const MAX_TRANSFER: usize = calc_core::services::IO_MAX_TRANSFER;
/// One I2C transaction is aborted after this long (CADR-0137 decision 2). 256 bytes at
/// `I2C_HZ` take 6 ms. To be measured on the board.
pub const TIMEOUT_MS: u64 = calc_core::services::IO_TIMEOUT_MS;
/// Qwiic parts run at 400 kHz.
pub const I2C_HZ: u32 = 400_000;

/// SPI clock limits.
pub const SPI_HZ: core::ops::RangeInclusive<u32> = 1_000..=10_000_000;

/// The pads' GPIO come from the board table, never from numbers here (the calc board's pins may move).
pub const PADS: calc_board::PadPins = match calc_board::CALC_RP2350B.pads {
    Some(p) => p,
    None => panic!("the calc board has pads"),
};
pub const I2C_SDA: u8 = PADS.sda;
pub const I2C_SCL: u8 = PADS.scl;
/// Pads an app may drive, in `Pads` slot order; the last two can also be `Adc`.
pub const GPIO: [u8; 5] = [PADS.gpio[0], PADS.gpio[1], PADS.gpio[2], PADS.adc[0], PADS.adc[1]];
/// SPI over PIO, the app drives its own chip select: 44 (SPI1 RX) is not on a pad.
pub const SPI_MISO: u8 = 35;
pub const SPI_SCK: u8 = 42;
pub const SPI_MOSI: u8 = 43;

/// The slot of a pad, or `BadPin`.
pub fn slot(pin: u8) -> Result<usize, IoError> {
    GPIO.iter().position(|&p| p == pin).ok_or(IoError::BadPin)
}

/// Can this pad be an analog input?
pub fn is_adc(pin: u8) -> bool {
    PADS.adc.contains(&pin)
}

/// clk_sys of the RP2350 (embassy-rp's default).
pub const PWM_CLOCK: u32 = 150_000_000;

/// The PWM slice of a pad. Pads on one slice share its frequency, and 35 and 43 are the same output,
/// so only one pad of a slice can run PWM.
pub fn pwm_slice(pin: u8) -> u8 {
    8 + (pin - 32) / 2 % 4
}

/// The divider and the counter's top for `hz`, with at least 1000 duty steps: 9 Hz to 150 kHz.
pub fn pwm_timing(clock: u32, hz: u32) -> Option<(u8, u16)> {
    // `top` stays below 65535, so that a compare of `top + 1` (always high) fits.
    let div = (clock as u64).div_ceil((hz as u64 * 65_535).max(1)).max(1);
    let counts = (clock as u64).checked_div(hz as u64 * div)?;
    if !(1000..=65_535).contains(&counts) {
        return None;
    }
    Some((u8::try_from(div).ok()?, (counts - 1) as u16))
}

/// The compare value for a duty in permille.
pub fn pwm_compare(top: u16, permille: u16) -> u16 {
    ((top as u32 + 1) * permille as u32 / 1000) as u16
}

/// Refuse bad arguments before any hardware is touched. `n_read`: the length of the caller's buffer.
pub fn check(op: &IoOp<'_>, n_read: usize) -> Result<(), IoError> {
    let len = |sent: usize| match sent.saturating_add(n_read) {
        1..=MAX_TRANSFER => Ok(()),
        _ => Err(IoError::BadArg),
    };
    let arg = |ok: bool| if ok { Ok(()) } else { Err(IoError::BadArg) };
    match *op {
        IoOp::Pin { pin, mode } => {
            slot(pin)?;
            arg(mode != PinMode::Adc || is_adc(pin))
        }
        IoOp::Write { pin, .. } => slot(pin).map(drop),
        IoOp::Pwm { pin, hz, permille } => {
            slot(pin)?;
            arg(permille <= 1000 && pwm_timing(PWM_CLOCK, hz).is_some())
        }
        IoOp::Read { pin } => {
            slot(pin)?;
            arg(n_read == 2)
        }
        // 0x00-0x07 and 0x78-0x7F are reserved addresses.
        IoOp::I2c { addr, out } => {
            arg((0x08..=0x77).contains(&addr))?;
            len(out.len())
        }
        IoOp::Spi { out, hz, mode } => {
            arg(SPI_HZ.contains(&hz) && mode <= 3 && n_read == out.len())?;
            len(0)?;
            arg(out.len() as u64 * 8 * 1000 <= hz as u64 * TIMEOUT_MS)
        }
        IoOp::Uart { out } => {
            arg(n_read == 0)?;
            len(out.len())
        }
        IoOp::Reset => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pads() {
        for pin in 0..=255 {
            let ok = [35, 36, 37, 42, 43].contains(&pin);
            assert_eq!(check(&IoOp::Write { pin, high: true }, 0).is_ok(), ok, "{pin}");
            assert_eq!(check(&IoOp::Read { pin }, 2).is_ok(), ok, "{pin}");
            let adc = IoOp::Pin { pin, mode: PinMode::Adc };
            assert_eq!(check(&adc, 0).is_ok(), pin == 42 || pin == 43, "{pin}");
        }
        assert_eq!(check(&IoOp::Pin { pin: 0, mode: PinMode::Out }, 0), Err(IoError::BadPin));
        let adc = IoOp::Pin { pin: 35, mode: PinMode::Adc };
        assert_eq!(check(&adc, 0), Err(IoError::BadArg));
        assert_eq!(check(&IoOp::Read { pin: 35 }, 1), Err(IoError::BadArg));
    }

    #[test]
    fn the_drivers_cover_the_board_pads() {
        // `io_hw` names each pad's embassy-rp pin type; a moved pad needs a new arm there.
        // SPI and PWM below assume today's pads: change them with the board table.
        assert_eq!((I2C_SDA, I2C_SCL), (38, 39));
        assert_eq!(GPIO, [35, 36, 37, 42, 43]);
        assert_eq!((SPI_MISO, SPI_SCK, SPI_MOSI), (GPIO[0], GPIO[3], GPIO[4]));
    }

    #[test]
    fn i2c_limits() {
        let b = [0u8; 257];
        let go = |addr, sent: usize, n| check(&IoOp::I2c { addr, out: &b[..sent] }, n);
        assert_eq!(go(0x44, 1, 6), Ok(()));
        assert_eq!(go(0x44, 0, 1), Ok(()));
        assert_eq!(go(0x44, 100, 156), Ok(()));
        assert_eq!(go(0x44, 100, 157), Err(IoError::BadArg));
        assert_eq!(go(0x44, 257, 0), Err(IoError::BadArg));
        assert_eq!(go(0x44, 0, 0), Err(IoError::BadArg));
        for addr in [0x00, 0x07, 0x78, 0x7F, 0x80, 0xFF] {
            assert_eq!(go(addr, 1, 1), Err(IoError::BadArg), "{addr}");
        }
        assert_eq!(go(0x08, 1, 1), Ok(()));
        assert_eq!(go(0x77, 1, 1), Ok(()));
    }

    #[test]
    fn spi_uart_and_pwm_limits() {
        let b = [0u8; 257];
        let spi = |n: usize, r, hz, mode| check(&IoOp::Spi { out: &b[..n], hz, mode }, r);
        assert_eq!(spi(256, 256, 1_000_000, 3), Ok(()));
        assert_eq!(spi(2, 2, 1000, 0), Ok(()));
        let bad = [
            spi(0, 0, 1_000_000, 0),
            spi(257, 257, 1_000_000, 0),
            spi(2, 1, 1_000_000, 0),
            spi(1, 1, 999, 0),
            spi(1, 1, 10_000_001, 0),
            spi(1, 1, 1_000_000, 4),
            // Longer than TIMEOUT_MS on the wire.
            spi(3, 3, 1000, 0),
        ];
        assert!(bad.iter().all(|r| *r == Err(IoError::BadArg)), "{bad:?}");
        assert_eq!(check(&IoOp::Uart { out: &b[..256] }, 0), Ok(()));
        assert_eq!(check(&IoOp::Uart { out: &[] }, 0), Err(IoError::BadArg));
        let pwm = |hz, permille| check(&IoOp::Pwm { pin: 43, hz, permille }, 0);
        assert_eq!(pwm(50, 1000), Ok(()));
        assert_eq!(pwm(0, 500), Err(IoError::BadArg));
        assert_eq!(pwm(50, 1001), Err(IoError::BadArg));
        assert_eq!(pwm(8, 500), Err(IoError::BadArg));
        assert_eq!(pwm(9, 500), Ok(()));
        assert_eq!(pwm(150_000, 500), Ok(()));
        assert_eq!(pwm(150_001, 500), Err(IoError::BadArg));
        assert_eq!(pwm(u32::MAX, 500), Err(IoError::BadArg));
    }

    #[test]
    fn pwm_hits_its_frequency() {
        for hz in 9..=150_000 {
            let (div, top) = pwm_timing(PWM_CLOCK, hz).unwrap();
            let got = PWM_CLOCK as f64 / (div as f64 * (top as f64 + 1.0));
            assert!((got / hz as f64 - 1.0).abs() < 0.002, "{hz}: {got}");
            assert_eq!(pwm_compare(top, 0), 0);
            assert_eq!(pwm_compare(top, 1000), top + 1);
        }
        // Datasheet: GPIO 32 to 47 use slices 8 to 11.
        assert_eq!([35, 36, 37, 42, 43].map(pwm_slice), [9, 10, 10, 9, 9]);
    }
}
