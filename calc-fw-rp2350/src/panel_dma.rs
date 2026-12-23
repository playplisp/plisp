//! The Sharp panel's bus for the demo image (feature `demo-reel`): long writes go out by DMA while
//! the CPU works on the next picture. The driver (`ls027`) does not change: it sees an SPI bus and
//! an SCS pin. [`PanelSpi`] collects a write's bytes and [`SpiBus::flush`] starts them; the DMA
//! interrupt drops SCS after the last bit; [`PanelScs`] waits for that before it rises again.
//!
//! The bus is a PIO1 state machine, not SPI0: in mode 0 with 8-bit frames SPI0 rests one clock
//! after each byte and cannot divide 150 MHz to 2 MHz, so a whole picture took 57 ms, more than the
//! 50 ms of one frame. Here it takes 49.9 ms, at 2 MHz exactly.
use core::convert::Infallible;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use embassy_rp::gpio::Output;
use embassy_rp::pac::dma::vals::{DataSize, TreqSel};
use embassy_rp::peripherals::{PIN_22, PIN_23, PIO1};
use embassy_rp::pio::program::pio_asm;
use embassy_rp::pio::{self, Direction, Pio, ShiftDirection};
use embassy_rp::pio_programs::clock_divider::calculate_pio_clock_divider;
use embassy_rp::{Peri, bind_interrupts, interrupt, pac};
use embassy_time::Instant;
use embedded_hal::delay::DelayNs;
use embedded_hal::digital::OutputPin;
use embedded_hal::spi::SpiBus;

/// The DMA channel (channel 0 is the sound's). Nothing else in the image uses it.
const CH: usize = 1;
const SCS: usize = calc_fw_rp2350::frankenplisp::SHARP_SCS as usize;
/// Shorter writes block: they are over in 2 ms, and SCS must stay high for 220 µs, which the driver
/// counts from its own clock.
const MIN_DMA: usize = 512;

static mut BYTES: [u8; calc_fw_rp2350::ls027::FULL_WRITE_BYTES] =
    [0; calc_fw_rp2350::ls027::FULL_WRITE_BYTES];
/// A DMA write is on its way, or SCS is not down yet.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Off: every write blocks, as without this module (to measure the difference).
pub static ON: AtomicBool = AtomicBool::new(true);
/// Microseconds the CPU spent sending, and waiting (the driver's delays, and a write before).
pub static SEND_US: AtomicU32 = AtomicU32::new(0);
pub static WAIT_US: AtomicU32 = AtomicU32::new(0);

fn add_since(a: &AtomicU32, from: Instant) {
    a.fetch_add(from.elapsed().as_micros() as u32, Ordering::Relaxed);
}

fn wait_idle() {
    if BUSY.load(Ordering::Acquire) {
        let from = Instant::now();
        while BUSY.load(Ordering::Acquire) {}
        add_since(&WAIT_US, from);
    }
}

bind_interrupts!(struct Irqs {
    PIO1_IRQ_0 => pio::InterruptHandler<PIO1>;
});

/// The state machine of PIO1 that shifts the bytes out.
const SM: usize = 0;

/// A PIO1 state machine that sends bytes, mode 0, most significant bit first.
pub struct PanelSpi {
    len: usize,
}

/// Waits until the last bit has had its whole clock pulse. The stall flag stays up while the state
/// machine waits for data (SCLK low), so clearing it late cannot miss the end.
fn wait_sent() {
    while pac::PIO1.fstat().read().txempty() & 1 << SM == 0 {}
    // Two steps of the state machine: past the stall that the first byte ended.
    cortex_m::asm::delay(80);
    pac::PIO1.fdebug().write(|w| w.set_txstall(1 << SM));
    while pac::PIO1.fdebug().read().txstall() & 1 << SM == 0 {}
}

impl PanelSpi {
    /// At 150 MHz and 2 MHz the divider is 37.5: each bit takes 75 cycles exactly.
    pub fn new(pio: Peri<'static, PIO1>, sclk: Peri<'static, PIN_22>, si: Peri<'static, PIN_23>, hz: u32) -> Self {
        let Pio { mut common, mut sm0, .. } = Pio::new(pio, Irqs);
        let program = pio_asm!(
            ".side_set 1",
            ".wrap_target",
            "out pins, 1 side 0", // waits here, SCLK low, when there is no data
            "nop         side 1",
            ".wrap",
        );
        let program = common.load_program(&program.program);
        let (sclk, si) = (common.make_pio_pin(sclk), common.make_pio_pin(si));
        let mut cfg = pio::Config::default();
        cfg.use_program(&program, &[&sclk]);
        cfg.set_out_pins(&[&si]);
        cfg.shift_out.auto_fill = true;
        cfg.shift_out.direction = ShiftDirection::Left;
        cfg.shift_out.threshold = 8;
        cfg.clock_divider = calculate_pio_clock_divider(2 * hz);
        sm0.set_config(&cfg);
        sm0.set_pin_dirs(Direction::Out, &[&sclk, &si]);
        sm0.set_enable(true);
        // Dropping them would give the pins and the program's memory back.
        core::mem::forget((common, sm0, program, sclk, si));
        pac::DMA.inte(1).write(|w| *w = 1 << CH);
        // SAFETY: the handler is below, and touches only this module's channel, flag and pin.
        unsafe { cortex_m::peripheral::NVIC::unmask(pac::Interrupt::DMA_IRQ_1) };
        PanelSpi { len: 0 }
    }
}

impl embedded_hal::spi::ErrorType for PanelSpi {
    type Error = Infallible;
}

impl SpiBus<u8> for PanelSpi {
    fn write(&mut self, words: &[u8]) -> Result<(), Self::Error> {
        wait_idle();
        // SAFETY: thread mode only (`ThreadSlot`), and the DMA is idle. A frame never exceeds the
        // buffer (`FULL_WRITE_BYTES`); the slice would panic.
        let bytes = unsafe { &mut *(&raw mut BYTES) };
        bytes[self.len..self.len + words.len()].copy_from_slice(words);
        self.len += words.len();
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        let n = core::mem::take(&mut self.len);
        // SAFETY: as in `write`.
        let bytes: &[u8] = unsafe { &*(&raw const BYTES) };
        let bytes = &bytes[..n];
        if n < MIN_DMA || !ON.load(Ordering::Relaxed) {
            let from = Instant::now();
            for b in bytes {
                while pac::PIO1.fstat().read().txfull() & 1 << SM != 0 {}
                pac::PIO1.txf(SM).write_value((*b as u32) << 24);
            }
            wait_sent();
            add_since(&SEND_US, from);
            return Ok(());
        }
        BUSY.store(true, Ordering::Release);
        cortex_m::asm::dsb();
        let ch = pac::DMA.ch(CH);
        ch.read_addr().write_value(bytes.as_ptr() as u32);
        ch.write_addr().write_value(pac::PIO1.txf(SM).as_ptr() as u32);
        ch.trans_count().write(|w| w.set_count(n as u32));
        ch.ctrl_trig().write(|w| {
            w.set_treq_sel(TreqSel::PIO1_TX0);
            w.set_data_size(DataSize::SIZE_BYTE);
            w.set_incr_read(true);
            w.set_incr_write(false);
            w.set_chain_to(CH as u8);
            w.set_en(true);
        });
        Ok(())
    }

    fn read(&mut self, _: &mut [u8]) -> Result<(), Self::Error> {
        unreachable!("the panel is never read")
    }
    fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> Result<(), Self::Error> {
        unreachable!("the panel is never read")
    }
    fn transfer_in_place(&mut self, _: &mut [u8]) -> Result<(), Self::Error> {
        unreachable!("the panel is never read")
    }
}

#[interrupt]
fn DMA_IRQ_1() {
    pac::DMA.ints(1).write_value(1 << CH);
    // The last 5 bytes are still on their way: 20 µs at 2 MHz.
    wait_sent();
    // SCS stays high 1 µs or more after the last clock edge.
    cortex_m::asm::delay(300);
    pac::SIO.gpio_out(SCS / 32).value_clr().write_value(1 << (SCS % 32));
    BUSY.store(false, Ordering::Release);
}

pub struct PanelScs(pub Output<'static>);

impl embedded_hal::digital::ErrorType for PanelScs {
    type Error = Infallible;
}

impl OutputPin for PanelScs {
    fn set_high(&mut self) -> Result<(), Infallible> {
        wait_idle();
        // The driver keeps SCS low 1 µs from its own clock; after a DMA write that was earlier.
        cortex_m::asm::delay(300);
        self.0.set_high();
        Ok(())
    }
    /// After a DMA write the interrupt does it.
    fn set_low(&mut self) -> Result<(), Infallible> {
        critical_section::with(|_| {
            if !BUSY.load(Ordering::Acquire) {
                self.0.set_low();
            }
        });
        Ok(())
    }
}

/// `embassy_time::Delay`, counted in [`WAIT_US`].
pub struct CountedDelay;

impl DelayNs for CountedDelay {
    fn delay_ns(&mut self, ns: u32) {
        let from = Instant::now();
        DelayNs::delay_ns(&mut embassy_time::Delay, ns);
        add_since(&WAIT_US, from);
    }
}
