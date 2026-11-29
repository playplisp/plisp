//! The owner pads on the RP2350B (CADR-0137), on `embassy-rp` drivers: GPIO, ADC, PWM,
//! I2C1, and SPI over PIO2. `FlashServices::io` (`Services` v5) calls `Pads::io`. UART and edges
//! wait for the calc board's `main`, which owns the console.
use crate::io::{self, IoError, IoOp, PinMode};
use embassy_futures::block_on;
use embassy_rp::adc::{self, Adc};
use embassy_rp::clocks::clk_sys_freq;
use embassy_rp::gpio::{AnyPin, Flex, Pull};
use embassy_rp::i2c::{self, AbortReason, I2c};
use embassy_rp::peripherals::{
    ADC, I2C1, PIN_35, PIN_36, PIN_37, PIN_38, PIN_39, PIN_42, PIN_43, PIO2, PWM_SLICE9, PWM_SLICE10,
};
use embassy_rp::pio::{self, Pio};
use embassy_rp::pio_programs::spi::Spi;
use embassy_rp::pwm::{self, Pwm};
use embassy_rp::spi;
use embassy_rp::{Peri, bind_interrupts};
use embassy_time::{Duration, with_timeout};

bind_interrupts!(struct Irqs {
    I2C1_IRQ => i2c::InterruptHandler<I2C1>;
    PIO2_IRQ_0 => pio::InterruptHandler<PIO2>;
});

enum Slot {
    /// An input with no pull.
    Safe,
    Gpio(Flex<'static>),
    Adc(adc::Channel<'static>),
    Pwm(Pwm<'static>),
}

/// The SPI bus, kept between transfers so that its clock line stays driven.
struct SpiBus {
    hz: u32,
    mode: u8,
    spi: Spi<'static, PIO2, 0, spi::Blocking>,
    /// The PIO's shared half: it must live as long as the program in it.
    _common: pio::Common<'static, PIO2>,
}

/// The peripherals and pins of the pads; `Pads` is their only owner.
pub struct PadPeris {
    pub i2c: Peri<'static, I2C1>,
    pub sda: Peri<'static, PIN_38>,
    pub scl: Peri<'static, PIN_39>,
    pub adc: Peri<'static, ADC>,
    pub pio: Peri<'static, PIO2>,
    pub pwm9: Peri<'static, PWM_SLICE9>,
    pub pwm10: Peri<'static, PWM_SLICE10>,
    pub p35: Peri<'static, PIN_35>,
    pub p36: Peri<'static, PIN_36>,
    pub p37: Peri<'static, PIN_37>,
    pub p42: Peri<'static, PIN_42>,
    pub p43: Peri<'static, PIN_43>,
}

pub struct Pads {
    /// Held, so that no other code can have these pins.
    p: PadPeris,
    adc: Option<Adc<'static, adc::Blocking>>,
    spi: Option<SpiBus>,
    slots: [Slot; 5],
    /// Pads that are outputs now.
    outputs: [bool; 5],
}

impl Pads {
    pub fn new(p: PadPeris) -> Self {
        let slots = [const { Slot::Safe }; 5];
        let mut pads = Pads { p, adc: None, spi: None, slots, outputs: [false; 5] };
        pads.reset();
        pads
    }

    /// One operation. `out`: the bytes read; the result is their number.
    pub fn io(&mut self, op: IoOp<'_>, out: &mut [u8]) -> Result<usize, IoError> {
        // No UART yet: the same answer whatever the bytes.
        if matches!(op, IoOp::Uart { .. }) {
            return Err(IoError::Unsupported);
        }
        io::check(&op, out.len())?;
        match op {
            IoOp::Pin { pin, mode } => self.set_mode(pin, mode).map(|()| 0),
            IoOp::Write { pin, high } => {
                let s = io::slot(pin)?;
                match &mut self.slots[s] {
                    Slot::Gpio(f) if self.outputs[s] => {
                        f.set_level(high.into());
                        Ok(0)
                    }
                    // Not set up for this (CONTRACTS §20.7): `BadPin`.
                    _ => Err(IoError::BadPin),
                }
            }
            IoOp::Read { pin } => {
                let v = match &mut self.slots[io::slot(pin)?] {
                    Slot::Gpio(f) => f.is_high() as u16,
                    Slot::Adc(ch) => match &mut self.adc {
                        Some(adc) => adc.blocking_read(ch).map_err(|_| IoError::Busy)?,
                        None => return Err(IoError::BadPin),
                    },
                    Slot::Safe | Slot::Pwm(_) => return Err(IoError::BadPin),
                };
                out.copy_from_slice(&v.to_le_bytes());
                Ok(2)
            }
            IoOp::I2c { addr, out: sent } => self.i2c(addr, sent, out),
            IoOp::Reset => {
                self.reset();
                Ok(0)
            }
            IoOp::Pwm { pin, hz, permille } => self.pwm(pin, hz, permille).map(|()| 0),
            IoOp::Spi { out: sent, hz, mode } => self.spi(sent, hz, mode, out),
            IoOp::Uart { .. } => Err(IoError::Unsupported),
        }
    }

    /// A pad back to an input with no pull; a pad of the SPI bus takes the bus down with it.
    /// The old driver drops first: its drop writes the pin, so it must not run after a new one starts.
    fn release(&mut self, pin: u8) {
        if matches!(pin, io::SPI_MISO | io::SPI_SCK | io::SPI_MOSI) && self.spi.take().is_some() {
            for p in [io::SPI_MISO, io::SPI_SCK, io::SPI_MOSI] {
                clear(p);
            }
        }
        if let Ok(s) = io::slot(pin) {
            // The drop does not clear the output enable, and the next `Flex` would drive the pin.
            if let Slot::Gpio(f) = &mut self.slots[s] {
                f.set_as_input();
            }
            self.slots[s] = Slot::Safe;
            self.outputs[s] = false;
        }
        clear(pin);
    }

    fn set_mode(&mut self, pin: u8, mode: PinMode) -> Result<(), IoError> {
        let s = io::slot(pin)?;
        // An output that is asked to be an output again keeps its level: no glitch on a relay line.
        if mode == PinMode::Out && self.outputs[s] && matches!(self.slots[s], Slot::Gpio(_)) {
            return Ok(());
        }
        self.release(pin);
        self.outputs[s] = mode == PinMode::Out;
        // SAFETY (the steals): `self.p` owns the pin and the ADC for good, and the slot, now empty,
        // is the only place a driver for the pin lives.
        self.slots[s] = if mode == PinMode::Adc {
            if self.adc.is_none() {
                let adc = unsafe { ADC::steal() };
                self.adc = Some(Adc::new_blocking(adc, adc::Config::default()));
            }
            Slot::Adc(match pin {
                42 => adc::Channel::new_pin(unsafe { PIN_42::steal() }, Pull::None),
                43 => adc::Channel::new_pin(unsafe { PIN_43::steal() }, Pull::None),
                _ => return Err(IoError::BadArg),
            })
        } else {
            let mut f = Flex::new(unsafe { AnyPin::steal(pin) });
            if mode == PinMode::Out {
                f.set_low();
                f.set_as_output();
            } else {
                f.set_pull(match mode {
                    PinMode::Up => Pull::Up,
                    PinMode::Down => Pull::Down,
                    _ => Pull::None,
                });
                f.set_as_input();
            }
            Slot::Gpio(f)
        };
        Ok(())
    }

    /// One transaction on the Qwiic bus. The driver is new each time: `new_async` resets I2C1, so a
    /// transfer that was cut off leaves nothing behind.
    fn i2c(&mut self, addr: u8, sent: &[u8], read: &mut [u8]) -> Result<usize, IoError> {
        let mut cfg = i2c::Config::default();
        cfg.frequency = io::I2C_HZ;
        let p = &mut self.p;
        let mut bus =
            I2c::new_async(p.i2c.reborrow(), p.scl.reborrow(), p.sda.reborrow(), Irqs, cfg);
        let (addr, n) = (addr as u16, read.len());
        let bytes = sent.iter().copied();
        // `block_on` polls: the timer and I2C1 interrupts make progress while the main loop waits.
        let r = block_on(with_timeout(Duration::from_millis(io::TIMEOUT_MS), async {
            match (sent.is_empty(), n) {
                (_, 0) => bus.write_async(addr, bytes).await,
                (true, _) => bus.read_async(addr, read).await,
                _ => bus.write_read_async(addr, bytes, read).await,
            }
        }));
        match r {
            Ok(Ok(())) => Ok(n),
            Err(_) => {
                // I2C1 may still have queued commands: take it off the bus.
                clear(io::I2C_SDA);
                clear(io::I2C_SCL);
                Err(IoError::Timeout)
            }
            Ok(Err(i2c::Error::Abort(AbortReason::NoAcknowledge))) => Err(IoError::NoAck),
            Ok(Err(i2c::Error::Abort(_))) => Err(IoError::Busy),
            Ok(Err(_)) => Err(IoError::BadArg),
        }
    }

    fn pwm(&mut self, pin: u8, hz: u32, permille: u16) -> Result<(), IoError> {
        let s = io::slot(pin)?;
        let (div, top) = io::pwm_timing(clk_sys_freq(), hz).ok_or(IoError::BadArg)?;
        let mut cfg = pwm::Config::default();
        cfg.divider = div.into();
        cfg.top = top;
        // One pad per slice, so both channels can hold the same value.
        cfg.compare_a = io::pwm_compare(top, permille);
        cfg.compare_b = cfg.compare_a;
        // A new duty on a running pad does not stop the wave.
        if let Slot::Pwm(w) = &mut self.slots[s] {
            w.set_config(&cfg);
            return Ok(());
        }
        let slice = io::pwm_slice(pin);
        for (other, slot) in io::GPIO.iter().zip(&self.slots) {
            if matches!(slot, Slot::Pwm(_)) && io::pwm_slice(*other) == slice {
                return Err(IoError::Busy);
            }
        }
        self.release(pin);
        // SAFETY: `self.p` owns the pins and the slices; the loop above found the slice unused.
        self.slots[s] = Slot::Pwm(unsafe {
            match pin {
                35 => Pwm::new_output_b(PWM_SLICE9::steal(), PIN_35::steal(), cfg),
                36 => Pwm::new_output_a(PWM_SLICE10::steal(), PIN_36::steal(), cfg),
                37 => Pwm::new_output_b(PWM_SLICE10::steal(), PIN_37::steal(), cfg),
                42 => Pwm::new_output_a(PWM_SLICE9::steal(), PIN_42::steal(), cfg),
                43 => Pwm::new_output_b(PWM_SLICE9::steal(), PIN_43::steal(), cfg),
                _ => return Err(IoError::BadPin),
            }
        });
        Ok(())
    }

    fn spi(&mut self, sent: &[u8], hz: u32, mode: u8, read: &mut [u8]) -> Result<usize, IoError> {
        // The PIO divider cannot go below 1 (4 instructions per bit).
        if hz > clk_sys_freq() / 4 {
            return Err(IoError::BadArg);
        }
        if !matches!(&self.spi, Some(b) if b.hz == hz && b.mode == mode) {
            // The bus never takes a pad from a pin, PWM or ADC that the app set up: a servo keeps running.
            for pin in [io::SPI_MISO, io::SPI_SCK, io::SPI_MOSI] {
                if !matches!(self.slots[io::slot(pin)?], Slot::Safe) {
                    return Err(IoError::Busy);
                }
            }
            for pin in [io::SPI_MISO, io::SPI_SCK, io::SPI_MOSI] {
                self.release(pin);
            }
            let mut cfg = spi::Config::default();
            cfg.frequency = hz;
            if mode & 2 != 0 {
                cfg.polarity = spi::Polarity::IdleHigh;
            }
            if mode & 1 != 0 {
                cfg.phase = spi::Phase::CaptureOnSecondTransition;
            }
            // SAFETY: `self.p` owns PIO2 and the pins; the bus that had them was dropped above.
            let bus = unsafe {
                let Pio { mut common, sm0, .. } = Pio::new(PIO2::steal(), Irqs);
                let (clk, mosi, miso) = (PIN_42::steal(), PIN_43::steal(), PIN_35::steal());
                let spi = Spi::new_blocking(&mut common, sm0, clk, mosi, miso, cfg);
                SpiBus { hz, mode, spi, _common: common }
            };
            self.spi = Some(bus);
        }
        let Some(bus) = &mut self.spi else { return Err(IoError::Busy) };
        // The state machine makes the clock, so this always ends; `io::check` bounds how long.
        bus.spi.blocking_transfer(read, sent).map_err(|_| IoError::Busy)?;
        Ok(read.len())
    }

    /// Every pad back to an input with no pull.
    fn reset(&mut self) {
        for pin in io::GPIO.into_iter().chain([io::I2C_SDA, io::I2C_SCL]) {
            self.release(pin);
        }
        // Its drop turns the ADC off (about 150 uA).
        self.adc = None;
    }
}

/// Leave a pin with no function, no pull and no driver. Not every driver's drop does: an I2C pin
/// keeps its function and an ADC channel its pad, and a PWM pin gets a pull-down.
fn clear(pin: u8) {
    // SAFETY: only `Pads` calls this, for a pin it owns and whose driver it has dropped.
    drop(Flex::new(unsafe { AnyPin::steal(pin) }));
}
