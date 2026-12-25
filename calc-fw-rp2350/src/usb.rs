//! USB for the demo image (feature `demo-reel`): a CDC serial port with a text log, and the
//! 1200-baud touch into the ROM loader, so nobody has to press BOOT. It runs on an interrupt
//! executor: it answers while the main loop is busy with an app.
//!
//! The same ids and serial number as `ports/rp2350`, so the same host tools find the board.
//! One-byte commands: `n` next app, `m` sound off or on (saved), `s` the screen as hex, `b` the speed comparison of `main.rs`,
//! `p` the profiles (feature `profile`).
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use embassy_executor::InterruptExecutor;
use embassy_futures::join::join4;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::peripherals::USB;
use embassy_rp::usb::{Driver, InterruptHandler};
use embassy_rp::{Peri, bind_interrupts, interrupt};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::pipe::Pipe;
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::{Builder, Config, Handler};
use static_cell::StaticCell;

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => InterruptHandler<USB>;
});

static EXECUTOR: InterruptExecutor = InterruptExecutor::new();
/// The log, until the host takes it. Room for one screen in hex.
static LOG: Pipe<CriticalSectionRawMutex, 8192> = Pipe::new();
/// The last command byte; 0 = none.
static COMMAND: AtomicU8 = AtomicU8::new(0);
/// A host reset the bus since power-on, and it configured the device.
static HOST: AtomicBool = AtomicBool::new(false);
static CONFIGURED: AtomicBool = AtomicBool::new(false);

/// A host that is there gets this long to configure the device, else the board goes to the ROM
/// loader. With no host (a charger, a battery) nothing happens.
const CONFIGURE_BY: Duration = Duration::from_secs(30);

#[interrupt]
unsafe fn SWI_IRQ_1() {
    unsafe { EXECUTOR.on_interrupt() }
}

struct Watch;
impl Handler for Watch {
    fn reset(&mut self) {
        HOST.store(true, Ordering::Relaxed);
    }
    fn configured(&mut self, on: bool) {
        if on {
            CONFIGURED.store(true, Ordering::Relaxed);
        }
    }
}

/// Restart into the ROM loader (USB drive and PICOBOOT).
pub fn to_bootsel() -> ! {
    cortex_m::interrupt::disable();
    // Else a later image could read the old count as its own crash loop.
    crate::fwsvc::clear_watchdog_boots();
    crate::crash::clear_starts();
    embassy_rp::rom_data::reset_to_usb_boot(0, 0);
    loop {
        cortex_m::asm::nop();
    }
}

/// One log line. Dropped, whole or in part, when no host reads and the log is full.
pub fn log(line: &str) {
    // The board's own clock on each line: the host may read them late.
    let ms = Instant::now().as_millis();
    let mut stamp = heapless::String::<24>::new();
    write!(stamp, "[{}.{:03}] ", ms / 1000, ms % 1000).ok();
    for part in [stamp.as_bytes(), line.as_bytes(), b"\r\n"] {
        let mut rest = part;
        while !rest.is_empty() {
            match LOG.try_write(rest) {
                Ok(n) => rest = &rest[n..],
                Err(_) => return,
            }
        }
    }
}

/// As [`log`], but waits for the host: nothing is lost while one reads. False when none does (nothing
/// was taken for half a second).
#[cfg(feature = "profile")]
pub fn log_all(line: &str) -> bool {
    let from = Instant::now();
    while LOG.free_capacity() < line.len() + 32 {
        if from.elapsed() > Duration::from_millis(500) {
            return false;
        }
        crate::fwsvc::alive();
    }
    log(line);
    true
}

/// The command the host sent since the last call.
pub fn command() -> Option<u8> {
    let c = COMMAND.load(Ordering::Relaxed);
    COMMAND.store(0, Ordering::Relaxed);
    (c != 0).then_some(c)
}

pub fn start(usb: Peri<'static, USB>) {
    interrupt::SWI_IRQ_1.set_priority(Priority::P2);
    EXECUTOR
        .start(interrupt::SWI_IRQ_1)
        .spawn(run(usb).unwrap());
}

#[embassy_executor::task]
async fn run(usb: Peri<'static, USB>) {
    static SERIAL: StaticCell<heapless::String<16>> = StaticCell::new();
    static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 64]> = StaticCell::new();
    static CONTROL: StaticCell<[u8; 64]> = StaticCell::new();
    static STATE: StaticCell<State<'static>> = StaticCell::new();
    static WATCH: StaticCell<Watch> = StaticCell::new();

    let serial = SERIAL.init(heapless::String::new());
    // As `ports/rp2350` writes it: OTP rows 0 to 3, the lowest row first.
    let id = embassy_rp::otp::get_chipid().unwrap_or(0);
    for row in 0..4 {
        write!(serial, "{:04x}", (id >> (16 * row)) as u16).ok();
    }
    let mut config = Config::new(0x1209, 0x0001);
    // The unbranded build (PLI-75) names itself by what it is. The ids stay, so host tools still find it.
    config.manufacturer = Some(if cfg!(feature = "unbranded") {
        "DIY"
    } else {
        "p'lisp"
    });
    config.product = Some(if cfg!(feature = "unbranded") {
        "Calculator RP2350"
    } else {
        "p'lisp RP2350"
    });
    config.serial_number = Some(serial.as_str());
    config.max_power = 250;
    let mut b = Builder::new(
        Driver::new(usb, Irqs),
        config,
        CONFIG_DESC.init([0; 256]),
        BOS_DESC.init([0; 64]),
        &mut [],
        CONTROL.init([0; 64]),
    );
    b.handler(WATCH.init(Watch));
    let cdc = CdcAcmClass::new(&mut b, STATE.init(State::new()), 64);
    let mut dev = b.build();
    let (mut tx, mut rx) = cdc.split();

    let send = async {
        let mut buf = [0u8; 63]; // never a full packet, so no zero-length packet is needed
        loop {
            tx.wait_connection().await;
            if !tx.dtr() {
                Timer::after_millis(20).await;
                continue;
            }
            let n = LOG.read(&mut buf).await;
            tx.write_packet(&buf[..n]).await.ok();
        }
    };
    let touched = &AtomicBool::new(false);
    let receive = async {
        let mut buf = [0u8; 64];
        loop {
            rx.wait_connection().await;
            // A read ends early every 20 ms to look at the line coding: a touch sends no data.
            match embassy_time::with_timeout(Duration::from_millis(20), rx.read_packet(&mut buf))
                .await
            {
                Ok(Ok(n)) => {
                    // 0x80 + a contact (`deck`) closes that contact or opens it again, 0xff opens all.
                    for &b in &buf[..n] {
                        match b {
                            0xff => crate::keys::test::host_release(),
                            0x80.. => crate::keys::test::host_toggle(b & 0x7f),
                            _ => COMMAND.store(b, Ordering::Relaxed),
                        }
                    }
                }
                Ok(Err(_)) => Timer::after_millis(20).await,
                _ => {}
            }
            if rx.line_coding().data_rate() == 1200 {
                touched.store(true, Ordering::Relaxed);
            }
        }
    };
    let guard = async {
        let mut beat = Instant::now();
        loop {
            Timer::after_millis(20).await;
            // A line from here, not from the main loop: it tells a stuck app from a stuck log.
            if beat.elapsed() > Duration::from_secs(5) {
                beat = Instant::now();
                let mut line = heapless::String::<48>::new();
                match crate::TICK_FROM.load(Ordering::Relaxed) {
                    // The key test or a person has the screen.
                    0 => write!(line, "BEAT no demo"),
                    from => write!(line, "BEAT last tick {} ms ago", (beat.as_millis() as u32).wrapping_sub(from)),
                }
                .ok();
                log(&line);
            }
            let lost = HOST.load(Ordering::Relaxed)
                && !CONFIGURED.load(Ordering::Relaxed)
                && Instant::now() > Instant::from_ticks(0) + CONFIGURE_BY;
            if touched.load(Ordering::Relaxed) || lost {
                Timer::after_millis(50).await; // the host's request gets its answer first
                to_bootsel();
            }
        }
    };
    join4(dev.run(), send, receive, guard).await;
}
