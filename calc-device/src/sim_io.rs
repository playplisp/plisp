//! The owner pads in the simulator (CADR-0137 decision 4, WS-CL-21): an app author tries a pad app
//! before they solder. The same checks as the calc board's firmware (`calc-fw-rp2350/src/io.rs`):
//! the pads of `calc_board::CALC_RP2350B`, 256 bytes a transfer, the same PWM and SPI limits.
//!
//! What it does: each pad keeps its mode and level. A `Read` of an `Out` pad gives the level the
//! app wrote, a pull-up reads 1, every other input 0, and an `Adc` pad half scale (2048). As on the
//! board (`calc-fw-rp2350/src/io_hw.rs`): a `Write` to a pad that is not an output, and a `Read` of a
//! pad not set up or running PWM, are `BadArg`; one PWM pad a slice, else `Busy`; UART is
//! `Unsupported`. I2C answers from one scripted sensor, an SHT4x-style temperature and humidity part
//! at 0x44: command 0xFD, then 6 bytes (22.5 °C, 45 %RH, with their CRCs). Any other address is
//! `NoAck`. SPI reads 0xFF (nothing on MISO).

use calc_core::services::{IoError, IoOp, PinMode};

/// Bytes in one transfer (`calc_core::services::IO_MAX_TRANSFER`).
const MAX_TRANSFER: usize = calc_core::services::IO_MAX_TRANSFER;
/// The firmware's SPI clock limits.
const SPI_HZ: core::ops::RangeInclusive<u32> = 1_000..=10_000_000;
/// clk_sys of the RP2350, for the PWM range.
const PWM_CLOCK: u32 = 150_000_000;

const PADS: calc_board::PadPins = match calc_board::CALC_RP2350B.pads {
    Some(p) => p,
    None => panic!("the calc board has pads"),
};
/// Pads an app may drive, in the firmware's slot order; the last two can also be `Adc`.
pub const GPIO: [u8; 5] = [
    PADS.gpio[0],
    PADS.gpio[1],
    PADS.gpio[2],
    PADS.adc[0],
    PADS.adc[1],
];

/// The scripted I2C sensor.
pub const SENSOR_ADDR: u8 = 0x44;
/// Its "measure, high precision" command.
pub const SENSOR_MEASURE: u8 = 0xFD;
/// 22.5 °C: T = -45 + 175 * raw / 65535.
pub const SENSOR_T_RAW: u16 = 25_278;
/// 45 %RH: RH = -6 + 125 * raw / 65535.
pub const SENSOR_RH_RAW: u16 = 26_738;

/// One pad as an app set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pad {
    /// `None`: reset, an input with no pull.
    pub mode: Option<PinMode>,
    /// The level an `Out` pad drives.
    pub high: bool,
    /// `(hz, permille)` while PWM runs.
    pub pwm: Option<(u32, u16)>,
}

/// The pads and the bus devices of one simulated calculator.
#[derive(Debug, Default)]
pub struct SimIo {
    pads: [Pad; 5],
    /// The sensor's last measurement is ready to read.
    measured: bool,
    /// The add-on parts plugged in (PART1, `crate::sim_parts`). They answer before the pretend
    /// sensor at 0x44, and stay plugged when an app ends.
    parts: crate::sim_parts::Bus,
}

impl SimIo {
    /// The pad on `pin`, if it is one an app may use.
    pub fn pad(&self, pin: u8) -> Option<Pad> {
        slot(pin).ok().map(|i| self.pads[i])
    }

    /// The add-on parts on the bus (PART1): plug, unplug, feed the world, draw the cards.
    pub fn parts(&mut self) -> &mut crate::sim_parts::Bus {
        &mut self.parts
    }

    pub fn io(&mut self, op: IoOp<'_>, out: &mut [u8]) -> Result<usize, IoError> {
        check(&op, out.len())?;
        match op {
            IoOp::Pin { pin, mode } => {
                self.pads[slot(pin)?] = Pad {
                    mode: Some(mode),
                    high: false,
                    pwm: None,
                };
                Ok(0)
            }
            IoOp::Write { pin, high } => {
                // As `io_hw`: only an output takes a level; a PWM pad does not.
                let p = &mut self.pads[slot(pin)?];
                if p.mode != Some(PinMode::Out) || p.pwm.is_some() {
                    return Err(IoError::BadArg);
                }
                p.high = high;
                Ok(0)
            }
            IoOp::Pwm { pin, hz, permille } => {
                let s = slot(pin)?;
                // One PWM pad a slice (35, 42 and 43 share slice 9; 36 and 37 slice 10).
                let busy = GPIO
                    .iter()
                    .zip(&self.pads)
                    .enumerate()
                    .any(|(i, (&other, p))| {
                        i != s && p.pwm.is_some() && pwm_slice(other) == pwm_slice(pin)
                    });
                if busy {
                    return Err(IoError::Busy);
                }
                let p = &mut self.pads[s];
                *p = Pad {
                    mode: Some(PinMode::Out),
                    high: permille >= 500,
                    pwm: Some((hz, permille)),
                };
                Ok(0)
            }
            IoOp::Read { pin } => {
                let p = self.pads[slot(pin)?];
                // As `io_hw`: a pad not set up, or running PWM, cannot be read.
                let v: u16 = match (p.mode, p.pwm) {
                    (None, _) | (_, Some(_)) => return Err(IoError::BadArg),
                    (Some(PinMode::Out), None) => p.high.into(),
                    (Some(PinMode::Up), None) => 1,
                    (Some(PinMode::Adc), None) => 2048,
                    (Some(PinMode::In | PinMode::Down), None) => 0,
                };
                out[..2].copy_from_slice(&v.to_le_bytes());
                Ok(2)
            }
            IoOp::I2c { addr, out: sent } if self.parts.at(addr).is_some() => {
                self.parts.xfer(addr, sent, out)?;
                Ok(out.len())
            }
            IoOp::I2c { addr, out: sent } => {
                if addr != SENSOR_ADDR {
                    return Err(IoError::NoAck);
                }
                match sent {
                    [] => {}
                    [SENSOR_MEASURE] => self.measured = true,
                    // An unknown command: the part does not acknowledge it.
                    _ => return Err(IoError::NoAck),
                }
                if out.is_empty() {
                    return Ok(0);
                }
                if !self.measured {
                    return Err(IoError::NoAck);
                }
                let [t0, t1] = SENSOR_T_RAW.to_be_bytes();
                let [h0, h1] = SENSOR_RH_RAW.to_be_bytes();
                let frame = [t0, t1, crc8(&[t0, t1]), h0, h1, crc8(&[h0, h1])];
                let n = out.len().min(frame.len());
                out[..n].copy_from_slice(&frame[..n]);
                out[n..].fill(0xFF);
                Ok(out.len())
            }
            IoOp::Spi { .. } => {
                out.fill(0xFF);
                Ok(out.len())
            }
            // The board has no UART for apps yet (`io_hw`).
            IoOp::Uart { .. } => Err(IoError::Unsupported),
            IoOp::Reset => {
                // The app ended: pads and chips to reset, but the parts stay plugged (TB-21-F3).
                let mut parts = core::mem::take(&mut self.parts);
                parts.reset();
                *self = SimIo {
                    parts,
                    ..SimIo::default()
                };
                Ok(0)
            }
        }
    }
}

/// The PWM slice of a pad (`calc-fw-rp2350/src/io.rs` `pwm_slice`).
fn pwm_slice(pin: u8) -> u8 {
    8 + (pin - 32) / 2 % 4
}

/// The slot of a pad, or `BadPin`.
fn slot(pin: u8) -> Result<usize, IoError> {
    GPIO.iter().position(|&p| p == pin).ok_or(IoError::BadPin)
}

/// The firmware's PWM timing: at least 1000 duty steps, so 9 Hz to 150 kHz.
fn pwm_ok(hz: u32) -> bool {
    let div = (PWM_CLOCK as u64)
        .div_ceil((hz as u64 * 65_535).max(1))
        .max(1);
    let Some(counts) = (PWM_CLOCK as u64).checked_div(hz as u64 * div) else {
        return false;
    };
    (1000..=65_535).contains(&counts) && u8::try_from(div).is_ok()
}

/// The firmware's argument checks (`calc-fw-rp2350/src/io.rs` `check`), before anything changes.
fn check(op: &IoOp<'_>, n_read: usize) -> Result<(), IoError> {
    let len = |sent: usize| match sent.saturating_add(n_read) {
        1..=MAX_TRANSFER => Ok(()),
        _ => Err(IoError::BadArg),
    };
    let arg = |ok: bool| if ok { Ok(()) } else { Err(IoError::BadArg) };
    match *op {
        IoOp::Pin { pin, mode } => {
            slot(pin)?;
            arg(mode != PinMode::Adc || PADS.adc.contains(&pin))
        }
        IoOp::Write { pin, .. } => slot(pin).map(drop),
        IoOp::Pwm { pin, hz, permille } => {
            slot(pin)?;
            arg(permille <= 1000 && pwm_ok(hz))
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
            arg(out.len() as u64 * 8 * 1000 <= hz as u64 * calc_core::services::IO_TIMEOUT_MS)
        }
        IoOp::Uart { out } => {
            arg(n_read == 0)?;
            len(out.len())
        }
        IoOp::Reset => Ok(()),
    }
}

/// The Sensirion CRC-8: polynomial 0x31, start 0xFF.
pub fn crc8(bytes: &[u8]) -> u8 {
    let mut c = 0xFFu8;
    for &b in bytes {
        c ^= b;
        for _ in 0..8 {
            c = if c & 0x80 != 0 {
                (c << 1) ^ 0x31
            } else {
                c << 1
            };
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(io: &mut SimIo, pin: u8) -> Result<u16, IoError> {
        let mut b = [0u8; 2];
        io.io(IoOp::Read { pin }, &mut b)
            .map(|_| u16::from_le_bytes(b))
    }

    #[test]
    fn the_pads_are_the_boards() {
        assert_eq!(GPIO, [35, 36, 37, 42, 43]);
        let mut io = SimIo::default();
        for pin in 0..=255u8 {
            let ok = GPIO.contains(&pin);
            assert_eq!(
                io.io(
                    IoOp::Pin {
                        pin,
                        mode: PinMode::Out
                    },
                    &mut []
                )
                .is_ok(),
                ok,
                "{pin}"
            );
            let adc = io.io(
                IoOp::Pin {
                    pin,
                    mode: PinMode::Adc,
                },
                &mut [],
            );
            assert_eq!(adc.is_ok(), pin == 42 || pin == 43, "{pin}");
        }
        assert_eq!(
            io.io(
                IoOp::Pin {
                    pin: 35,
                    mode: PinMode::Adc
                },
                &mut []
            ),
            Err(IoError::BadArg)
        );
        assert_eq!(
            io.io(IoOp::Read { pin: 35 }, &mut [0]),
            Err(IoError::BadArg)
        );
    }

    #[test]
    fn an_out_pad_reads_back() {
        let mut io = SimIo::default();
        assert_eq!(
            io.io(
                IoOp::Write {
                    pin: 35,
                    high: true
                },
                &mut []
            ),
            Err(IoError::BadArg),
            "not an output"
        );
        io.io(
            IoOp::Pin {
                pin: 35,
                mode: PinMode::Out,
            },
            &mut [],
        )
        .unwrap();
        assert_eq!(read(&mut io, 35), Ok(0), "low until written");
        io.io(
            IoOp::Write {
                pin: 35,
                high: true,
            },
            &mut [],
        )
        .unwrap();
        assert_eq!(read(&mut io, 35), Ok(1));
        io.io(
            IoOp::Pin {
                pin: 36,
                mode: PinMode::Up,
            },
            &mut [],
        )
        .unwrap();
        io.io(
            IoOp::Pin {
                pin: 42,
                mode: PinMode::Adc,
            },
            &mut [],
        )
        .unwrap();
        assert_eq!(
            (read(&mut io, 36), read(&mut io, 37), read(&mut io, 42)),
            (Ok(1), Err(IoError::BadArg), Ok(2048)),
            "37 is not set up"
        );
        io.io(
            IoOp::Pwm {
                pin: 43,
                hz: 50,
                permille: 750,
            },
            &mut [],
        )
        .unwrap();
        assert_eq!(io.pad(43).unwrap().pwm, Some((50, 750)));
        assert_eq!(read(&mut io, 43), Err(IoError::BadArg), "a PWM pad");
        let pwm = |io: &mut SimIo, pin| {
            io.io(
                IoOp::Pwm {
                    pin,
                    hz: 50,
                    permille: 10,
                },
                &mut [],
            )
        };
        assert_eq!(pwm(&mut io, 35), Err(IoError::Busy), "slice 9 runs on 43");
        assert_eq!(pwm(&mut io, 43), Ok(0), "a new duty on the same pad");
        assert_eq!(pwm(&mut io, 36), Ok(0), "slice 10");
        assert_eq!(
            io.io(
                IoOp::Pwm {
                    pin: 43,
                    hz: 8,
                    permille: 500
                },
                &mut []
            ),
            Err(IoError::BadArg)
        );
        io.io(IoOp::Reset, &mut []).unwrap();
        assert_eq!(io.pad(35), Some(Pad::default()));
        assert_eq!(read(&mut io, 35), Err(IoError::BadArg));
    }

    #[test]
    fn a_plugged_part_answers_first_and_stays_plugged_when_the_app_ends() {
        let mut io = SimIo::default();
        let measure = |io: &mut SimIo| {
            io.io(
                IoOp::I2c {
                    addr: SENSOR_ADDR,
                    out: &[SENSOR_MEASURE],
                },
                &mut [],
            )
        };
        assert_eq!(measure(&mut io), Ok(0), "the pretend sensor");
        // A part at the same address takes over (a stub until PART1-BUS: it does not acknowledge).
        assert_eq!(io.parts().plug("sht40", None), Ok(SENSOR_ADDR));
        assert_eq!(measure(&mut io), Err(IoError::NoAck));
        assert_eq!(io.io(IoOp::Reset, &mut []), Ok(0));
        assert!(io.parts().at(SENSOR_ADDR).is_some());
        assert!(io.parts().unplug(SENSOR_ADDR));
        assert_eq!(measure(&mut io), Ok(0));
    }

    #[test]
    fn the_scripted_sensor_answers() {
        let mut io = SimIo::default();
        let mut b = [0u8; 6];
        assert_eq!(
            io.io(
                IoOp::I2c {
                    addr: 0x45,
                    out: &[SENSOR_MEASURE]
                },
                &mut b
            ),
            Err(IoError::NoAck)
        );
        assert_eq!(
            io.io(
                IoOp::I2c {
                    addr: SENSOR_ADDR,
                    out: &[]
                },
                &mut b
            ),
            Err(IoError::NoAck),
            "nothing measured"
        );
        assert_eq!(
            io.io(
                IoOp::I2c {
                    addr: SENSOR_ADDR,
                    out: &[SENSOR_MEASURE]
                },
                &mut b
            ),
            Ok(6)
        );
        // Sensirion's datasheet example: CRC of 0xBEEF is 0x92.
        assert_eq!(crc8(&[0xBE, 0xEF]), 0x92);
        assert_eq!(
            b,
            [
                0x62,
                0xBE,
                crc8(&[0x62, 0xBE]),
                0x68,
                0x72,
                crc8(&[0x68, 0x72])
            ]
        );
        let t = -45.0 + 175.0 * f64::from(u16::from_be_bytes([b[0], b[1]])) / 65535.0;
        let rh = -6.0 + 125.0 * f64::from(u16::from_be_bytes([b[3], b[4]])) / 65535.0;
        assert!(
            (t - 22.5).abs() < 0.01 && (rh - 45.0).abs() < 0.01,
            "{t} {rh}"
        );
        assert_eq!(
            io.io(
                IoOp::I2c {
                    addr: SENSOR_ADDR,
                    out: &[SENSOR_MEASURE]
                },
                &mut []
            ),
            Ok(0),
            "a write only"
        );
        assert_eq!(
            io.io(
                IoOp::I2c {
                    addr: 0x07,
                    out: &[1]
                },
                &mut b
            ),
            Err(IoError::BadArg),
            "reserved"
        );
        let big = [0u8; 257];
        assert_eq!(
            io.io(
                IoOp::I2c {
                    addr: SENSOR_ADDR,
                    out: &big
                },
                &mut []
            ),
            Err(IoError::BadArg)
        );
        let mut s = [0u8; 2];
        assert_eq!(
            io.io(
                IoOp::Spi {
                    out: &[1, 2],
                    hz: 1_000_000,
                    mode: 0
                },
                &mut s
            ),
            Ok(2)
        );
        assert_eq!(s, [0xFF, 0xFF]);
        assert_eq!(
            io.io(IoOp::Uart { out: b"hi" }, &mut []),
            Err(IoError::Unsupported)
        );
    }
}
