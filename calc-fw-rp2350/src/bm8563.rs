//! BM8563 clock chip over I2C (CADR-0132; the calc board, I2C0 on GPIO 32 and 33). Not used by a
//! board yet.
//!
//! - The chip keeps **UTC**, in whole seconds, from 2000 to 2099 (two digits).
//! - **No time is better than a wrong one** (decision 4): `read` gives `None` when the chip's VL flag
//!   says that its supply dropped, when it is stopped, or when a register holds no valid date.
//! - `init` turns CLKOUT off (it is on at power-up and costs about 0.3 uA, WS-HW) and the alarm and
//!   timer interrupts off: only C or 5 V turns the device on (CADR-0112).
//! - A whole set or read is one I2C transfer, so the chip's registers cannot roll over inside it.
//!
//! Register numbers are those of the PCF8563, which the BM8563 copies: from memory, to check on the
//! bench and against the datasheet.
use embedded_hal::i2c::I2c;

pub const ADDRESS: u8 = 0x51;
/// The times that may be set (CADR-0132 decision 3): 2025-01-01 up to 2100-01-01, in seconds since 1970.
pub const MIN_UTC: i64 = 1_735_689_600;
pub const END_UTC: i64 = 4_102_444_800;
/// A set that differs by less than this is not written.
pub const NEAR_S: u64 = 2;

pub mod reg {
    /// Bit 5: the clock is stopped.
    pub const CONTROL1: u8 = 0x00;
    /// Bits 4..0: alarm and timer flags and interrupt enables.
    pub const CONTROL2: u8 = 0x01;
    /// Bit 7 (VL): the time is not reliable. Then minutes, hours, day, weekday, month, year.
    pub const SECONDS: u8 = 0x02;
    /// Minute, hour, day and weekday alarm; bit 7 = off. Then `CLKOUT`, then the timer's control.
    pub const ALARM: u8 = 0x09;
    /// Bit 7: CLKOUT on.
    pub const CLKOUT: u8 = 0x0D;
    /// Bit 7: timer on.
    pub const TIMER: u8 = 0x0E;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetError<E> {
    Bus(E),
    /// Outside `MIN_UTC..END_UTC`; nothing was written.
    Range,
}

fn bcd(n: u8) -> u8 {
    (n / 10) << 4 | n % 10
}

fn from_bcd(b: u8, min: u8, max: u8) -> Option<u8> {
    let n = (b >> 4) * 10 + (b & 0x0F);
    ((b & 0x0F) < 10 && (min..=max).contains(&n)).then_some(n)
}

/// Days since 1970-01-01 of a date (Howard Hinnant's days_from_civil).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = y - (m <= 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// The date of a day since 1970-01-01.
fn date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}

/// The seven time registers, seconds first, for a time in `MIN_UTC..END_UTC`.
fn encode(utc: i64) -> [u8; 7] {
    let (day, s) = (utc.div_euclid(86_400), utc.rem_euclid(86_400));
    let (y, m, d) = date(day);
    [
        bcd((s % 60) as u8), // VL = 0: the time is reliable from here
        bcd((s / 60 % 60) as u8),
        bcd((s / 3600) as u8),
        bcd(d as u8),
        (day + 4).rem_euclid(7) as u8, // 1970-01-01 was a Thursday; 0 = Sunday
        bcd(m as u8),                  // century bit 0 = 20xx
        bcd((y - 2000) as u8),
    ]
}

/// The time in the registers, or `None` (VL, not a date, or not a time that `set` allows).
fn decode(r: &[u8; 7]) -> Option<i64> {
    if r[0] & 0x80 != 0 || r[5] & 0x80 != 0 {
        return None;
    }
    let s = from_bcd(r[0] & 0x7F, 0, 59)? as i64;
    let min = from_bcd(r[1] & 0x7F, 0, 59)? as i64;
    let h = from_bcd(r[2] & 0x3F, 0, 23)? as i64;
    let d = from_bcd(r[3] & 0x3F, 1, 31)? as i64;
    let m = from_bcd(r[5] & 0x1F, 1, 12)? as i64;
    let y = 2000 + from_bcd(r[6], 0, 99)? as i64;
    let day = days(y, m, d);
    // 31 February is not a date.
    let t = day * 86_400 + h * 3600 + min * 60 + s;
    (date(day) == (y, m, d) && (MIN_UTC..END_UTC).contains(&t)).then_some(t)
}

pub struct Bm8563<I> {
    i2c: I,
}

impl<I: I2c> Bm8563<I> {
    pub fn new(i2c: I) -> Self {
        Bm8563 { i2c }
    }

    /// At boot: CLKOUT, the alarm, the timer and their interrupts off. Keeps the time, and keeps a
    /// stopped clock stopped (its time is old): only `set` starts it.
    pub fn init(&mut self) -> Result<(), I::Error> {
        self.i2c.write(ADDRESS, &[reg::CONTROL2, 0])?;
        // Four alarm registers off, CLKOUT off, timer off.
        self.i2c.write(ADDRESS, &[reg::ALARM, 0x80, 0x80, 0x80, 0x80, 0, 0])
    }

    /// Seconds since 1970 in UTC, or `None` when the clock is not valid.
    pub fn read(&mut self) -> Result<Option<i64>, I::Error> {
        let mut r = [0u8; 9];
        self.i2c.write_read(ADDRESS, &[reg::CONTROL1], &mut r)?;
        if r[0] & 0x20 != 0 {
            return Ok(None);
        }
        let mut t = [0; 7];
        t.copy_from_slice(&r[2..]);
        Ok(decode(&t))
    }

    /// Set the clock (decision 3). Gives the time before, and whether it was written: not when it was
    /// already within `NEAR_S`.
    pub fn set(&mut self, utc: i64) -> Result<(Option<i64>, bool), SetError<I::Error>> {
        if !(MIN_UTC..END_UTC).contains(&utc) {
            return Err(SetError::Range);
        }
        let now = self.read().map_err(SetError::Bus)?;
        if now.is_some_and(|t| t.abs_diff(utc) < NEAR_S) {
            return Ok((now, false));
        }
        // Control 1 and 2 = 0 (running, no interrupts), then the time, in one transfer.
        let mut w = [reg::CONTROL1; 10];
        w[1..3].fill(0);
        w[3..].copy_from_slice(&encode(utc));
        self.i2c.write(ADDRESS, &w).map_err(SetError::Bus)?;
        Ok((now, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal::i2c::{ErrorKind, ErrorType, Operation};

    /// The chip's registers; `down` = the bus does not answer.
    #[derive(Default)]
    struct Chip {
        r: [u8; 16],
        writes: u32,
        down: bool,
    }

    impl ErrorType for &mut Chip {
        type Error = ErrorKind;
    }

    impl I2c for &mut Chip {
        fn transaction(&mut self, a: u8, ops: &mut [Operation<'_>]) -> Result<(), ErrorKind> {
            assert_eq!(a, ADDRESS);
            if self.down {
                return Err(ErrorKind::Other);
            }
            let mut at = 0;
            for op in ops {
                match op {
                    Operation::Write(b) => {
                        at = b[0] as usize;
                        for (i, v) in b[1..].iter().enumerate() {
                            self.r[at + i] = *v;
                        }
                        self.writes += (b.len() > 1) as u32;
                    }
                    Operation::Read(b) => {
                        for (i, v) in b.iter_mut().enumerate() {
                            *v = self.r[at + i];
                        }
                    }
                }
            }
            Ok(())
        }
    }

    /// 2026-11-25 02:20:40 UTC, a Wednesday.
    const T: i64 = 1_795_573_240;

    #[test]
    fn a_known_time_has_the_known_registers() {
        assert_eq!(encode(T), [0x40, 0x20, 0x02, 0x25, 3, 0x11, 0x26]);
        assert_eq!(decode(&encode(T)), Some(T));
        assert_eq!(encode(MIN_UTC), [0, 0, 0, 0x01, 3, 0x01, 0x25], "2025-01-01, Wednesday");
        assert_eq!(encode(END_UTC - 1), [0x59, 0x59, 0x23, 0x31, 4, 0x12, 0x99]);
    }

    #[test]
    fn every_day_round_trips_and_the_weekday_counts_on() {
        for (i, t) in (MIN_UTC..END_UTC).step_by(86_400).enumerate() {
            let t = t + (i as i64 * 7919) % 86_400;
            let r = encode(t);
            assert_eq!(decode(&r), Some(t), "day {i}");
            assert_eq!(r[4] as usize, (i + 3) % 7);
        }
    }

    #[test]
    fn what_is_not_a_time_is_no_time() {
        for (at, v) in [
            (0, 0x80 | 0x40), // VL
            (0, 0x60),
            (0, 0x4A),
            (1, 0x60),
            (2, 0x24),
            (3, 0x00),
            (3, 0x31), // 31 November
            (3, 0x32),
            (5, 0x00),
            (5, 0x13),
            (5, 0x80 | 0x11), // the other century
            (6, 0xA0),
            (6, 0x24), // 2024: never set by us
        ] {
            let mut r = encode(T);
            r[at] = v;
            assert_eq!(decode(&r), None, "register {at} = {v:#x}");
        }
    }

    #[test]
    fn a_chip_that_lost_power_has_no_time_until_it_is_set() {
        let mut c = Chip::default();
        c.r[2] = 0x80;
        c.r[reg::CLKOUT as usize] = 0x80;
        c.r[1] = 0x1F;
        c.r[reg::TIMER as usize] = 0x80;
        let mut b = Bm8563::new(&mut c);
        b.init().unwrap();
        assert_eq!(b.read(), Ok(None));
        assert_eq!(b.set(T), Ok((None, true)));
        assert_eq!(b.read(), Ok(Some(T)));
        assert_eq!((c.r[0], c.r[1], c.r[reg::CLKOUT as usize], c.r[reg::TIMER as usize]), (0, 0, 0, 0));
        assert_eq!(c.r[9..13], [0x80; 4], "alarms off");
    }

    #[test]
    fn init_keeps_the_time() {
        let mut c = Chip::default();
        c.r[2..9].copy_from_slice(&encode(T));
        let mut b = Bm8563::new(&mut c);
        b.init().unwrap();
        assert_eq!(b.read(), Ok(Some(T)));
    }

    #[test]
    fn a_near_time_is_not_written() {
        for (by, wrote) in [(-2, true), (-1, false), (0, false), (1, false), (2, true)] {
            let mut c = Chip::default();
            c.r[2..9].copy_from_slice(&encode(T));
            assert_eq!(Bm8563::new(&mut c).set(T + by), Ok((Some(T), wrote)), "{by} s");
            assert_eq!(c.writes, wrote as u32);
        }
    }

    #[test]
    fn a_time_out_of_range_changes_nothing() {
        for t in [i64::MIN, -1, 0, MIN_UTC - 1, END_UTC, i64::MAX] {
            let mut c = Chip::default();
            assert_eq!(Bm8563::new(&mut c).set(t), Err(SetError::Range));
            assert_eq!(c.writes, 0);
        }
    }

    #[test]
    fn a_stopped_clock_has_no_time_and_a_set_starts_it() {
        let mut c = Chip::default();
        c.r[2..9].copy_from_slice(&encode(T));
        c.r[0] = 0x20;
        let mut b = Bm8563::new(&mut c);
        b.init().unwrap();
        assert_eq!(b.read(), Ok(None), "init does not start it");
        assert_eq!(b.set(T), Ok((None, true)));
        assert_eq!(b.read(), Ok(Some(T)));
    }

    #[test]
    fn a_bus_error_is_an_error_not_a_time() {
        let mut c = Chip { down: true, ..Default::default() };
        let mut b = Bm8563::new(&mut c);
        assert_eq!(b.read(), Err(ErrorKind::Other));
        assert_eq!(b.set(T), Err(SetError::Bus(ErrorKind::Other)));
        assert!(b.init().is_err());
    }
}
